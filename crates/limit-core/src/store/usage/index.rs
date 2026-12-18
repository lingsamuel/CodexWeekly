use super::{
    events::{LogEntry, LogState},
    Store, UsageError,
};
use rusqlite::params;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
    time::UNIX_EPOCH,
};

struct Checkpoint {
    id: i64,
    modified: i64,
    position: u64,
    guard: Vec<u8>,
    state: LogState,
}

impl Store {
    pub(in crate::store) fn initialize_usage(&self) -> rusqlite::Result<()> {
        let db = &self.connection;
        let version = db.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
        if version >= 3 {
            return Ok(());
        }
        let tx = db.unchecked_transaction()?;
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS usage_logs (
                    id INTEGER PRIMARY KEY, source_key TEXT NOT NULL, filename TEXT NOT NULL,
                    modified INTEGER NOT NULL, position INTEGER NOT NULL, guard BLOB NOT NULL,
                    state TEXT NOT NULL, UNIQUE(source_key,filename)
                 );
                 CREATE TABLE IF NOT EXISTS usage_events (
                    log_id INTEGER NOT NULL, event_key TEXT NOT NULL, at_ms INTEGER NOT NULL,
                    message INTEGER NOT NULL, missing INTEGER NOT NULL, total INTEGER NOT NULL, input INTEGER NOT NULL,
                    cached INTEGER NOT NULL, output INTEGER NOT NULL, reasoning INTEGER NOT NULL,
                    PRIMARY KEY(log_id,event_key)
                 ) WITHOUT ROWID;
                 CREATE INDEX IF NOT EXISTS usage_time ON usage_events(at_ms);
                 ALTER TABLE usage_events ADD COLUMN turn_id TEXT;
                 ALTER TABLE usage_events ADD COLUMN reported_model TEXT;
                 CREATE TABLE usage_turns (
                    log_id INTEGER NOT NULL, turn_id TEXT NOT NULL, at_ms INTEGER NOT NULL,
                    model TEXT, effort TEXT, PRIMARY KEY(log_id,turn_id)
                 ) WITHOUT ROWID;
                 CREATE INDEX usage_turn_time ON usage_turns(at_ms);",
            )?;
        }
        tx.execute_batch(
            "CREATE TABLE usage_boundaries(
                id INTEGER PRIMARY KEY, log_id INTEGER NOT NULL, at_ms INTEGER NOT NULL,
                kind TEXT NOT NULL, event_key TEXT
             );
             CREATE INDEX usage_boundary_log ON usage_boundaries(log_id);",
        )?;
        // 旧断点没有轮次边界。0.1.25 还要补模型，之后的版本只需回读可能参与续聊的主线程。
        tx.execute(
            "UPDATE usage_logs SET position=0 WHERE ?1<2 OR (
                source_key!='windows' AND json_extract(state,'$.account') IS NOT NULL AND
                json_extract(state,'$.parent') IS NULL AND NOT json_extract(state,'$.forked')
            )",
            [version],
        )?;
        tx.pragma_update(None, "user_version", 3)?;
        tx.commit()
    }

    /// 归档前后文件名不变。每次只枚举目录与文件元数据，内容仅在有变化时读取。
    pub(super) fn index_logs(
        &self,
        home: &Path,
        source: &str,
        cutoff: i64,
        agy: bool,
    ) -> Result<(HashMap<i64, LogState>, bool), UsageError> {
        let mut logs = self.checkpoints(source)?;
        let mut active = HashMap::new();
        let mut dirs = Vec::new();
        if home.as_os_str().is_empty() {
            return Err(UsageError::Unavailable);
        }
        let folders: &[&str] = if agy {
            &["brain"]
        } else {
            &["sessions", "archived_sessions"]
        };
        for name in folders {
            let dir = home.join(name);
            if dir.try_exists()? {
                dirs.push(dir);
            }
        }
        if dirs.is_empty() {
            return Err(UsageError::Unavailable);
        }
        let mut incomplete = false;
        let mut readable = false;
        while let Some(dir) = dirs.pop() {
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(_) => {
                    incomplete = true;
                    continue;
                }
            };
            readable = true;
            for entry in entries {
                let Ok((mut path, mut meta)) = entry.and_then(|e| Ok((e.path(), e.metadata()?)))
                else {
                    incomplete = true;
                    continue;
                };
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                if agy {
                    // 每个会话只读一份 transcript，跳过 brain 下的其他产物。
                    if !meta.is_dir() {
                        continue;
                    }
                    match super::antigravity::transcript(&path) {
                        Ok(Some((file, info))) => {
                            path = file;
                            meta = info;
                        }
                        Ok(None) => continue,
                        Err(_) => {
                            incomplete = true;
                            continue;
                        }
                    }
                } else if meta.is_dir() {
                    dirs.push(path);
                    continue;
                } else if !meta.is_file() || path.extension().is_none_or(|s| s != "jsonl") {
                    continue;
                }
                let modified = meta
                    .modified()?
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos() as i64;
                let checkpoint = match logs.remove(&name) {
                    Some(c)
                        if c.position > 0 && c.modified == modified && c.position == meta.len() =>
                    {
                        active.insert(c.id, c.state);
                        continue;
                    }
                    previous => previous,
                };
                // 先独立读完增量再开短事务，避免跨文件 I/O 阻塞其他额度采集。
                match read_changes(
                    &path,
                    source,
                    checkpoint,
                    modified,
                    meta.len(),
                    cutoff,
                    agy.then_some(name.as_str()),
                ) {
                    Ok((mut next, events, replace)) => {
                        let id = self.write_log(source, &name, &mut next, events, replace)?;
                        active.insert(id, next.state);
                    }
                    Err(_) => incomplete = true,
                }
            }
        }
        if !readable {
            return Err(UsageError::Unavailable);
        }
        // 枚举失败时保留旧索引，防止离线目录被当成删除。成功时清除已经消失的文件。
        if !incomplete && !logs.is_empty() {
            let tx = self.connection.unchecked_transaction()?;
            for stale in logs.values() {
                clear_log(&tx, stale.id)?;
                tx.execute("DELETE FROM usage_logs WHERE id=?1", [stale.id])?;
            }
            tx.commit()?;
        }
        self.prune_usage_turns(cutoff)?;
        Ok((active, incomplete))
    }

    /// 一轮执行可能跨过历史保留期边界。仍有事件引用或尚在执行时，保留同一来源同一会话的轮次信息。
    pub(in crate::store) fn prune_usage_turns(&self, before_ms: i64) -> rusqlite::Result<()> {
        self.connection.execute(
            "DELETE FROM usage_turns WHERE at_ms<?1 AND NOT EXISTS (
                SELECT 1 FROM usage_logs origin JOIN usage_logs copy
                ON copy.source_key=origin.source_key
                  AND json_extract(copy.state,'$.thread')=json_extract(origin.state,'$.thread')
                WHERE origin.id=usage_turns.log_id AND (
                  json_extract(copy.state,'$.active_turn')=usage_turns.turn_id OR EXISTS (
                    SELECT 1 FROM usage_events e WHERE e.log_id=copy.id AND e.turn_id=usage_turns.turn_id
                  )
                )
            )",[before_ms])?;
        Ok(())
    }

    fn checkpoints(&self, source: &str) -> Result<HashMap<String, Checkpoint>, UsageError> {
        let mut stmt = self.connection.prepare(
            "SELECT filename,id,modified,position,guard,state FROM usage_logs WHERE source_key=?1",
        )?;
        let mut rows = stmt.query([source])?;
        let mut logs = HashMap::new();
        while let Some(row) = rows.next()? {
            logs.insert(
                row.get(0)?,
                Checkpoint {
                    id: row.get(1)?,
                    modified: row.get(2)?,
                    position: row.get::<_, i64>(3)? as u64,
                    guard: row.get(4)?,
                    state: serde_json::from_str(&row.get::<_, String>(5)?)?,
                },
            );
        }
        Ok(logs)
    }

    fn write_log(
        &self,
        source: &str,
        name: &str,
        next: &mut Checkpoint,
        events: Vec<LogEntry>,
        replace: bool,
    ) -> Result<i64, UsageError> {
        let tx = self.connection.unchecked_transaction()?;
        let id: i64 = tx.query_row(
            "INSERT INTO usage_logs(source_key,filename,modified,position,guard,state)
             VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(source_key,filename) DO UPDATE SET
             modified=excluded.modified,position=excluded.position,guard=excluded.guard,state=excluded.state RETURNING id",
            params![source,name,next.modified,next.position as i64,next.guard,serde_json::to_string(&next.state)?],
            |row|row.get(0))?;
        if replace {
            clear_log(&tx, id)?;
        }
        {
            let mut boundary = tx.prepare_cached(
                "INSERT INTO usage_boundaries(log_id,at_ms,kind,event_key) VALUES(?1,?2,?3,?4)",
            )?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO usage_events(log_id,event_key,at_ms,message,missing,total,input,cached,output,reasoning,turn_id,reported_model)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(log_id,event_key) DO NOTHING")?;
            let mut turn = tx.prepare_cached(
                "INSERT INTO usage_turns(log_id,turn_id,at_ms,model,effort)
                 VALUES(?1,?2,?3,?4,?5) ON CONFLICT(log_id,turn_id) DO UPDATE SET
                 model=coalesce(model,excluded.model),effort=coalesce(effort,excluded.effort)",
            )?;
            for entry in events {
                let e = match entry {
                    LogEntry::Turn {
                        id: turn_id,
                        time,
                        model,
                        effort,
                    } => {
                        turn.execute(params![id, turn_id, time, model, effort])?;
                        continue;
                    }
                    LogEntry::Boundary(time, signal) => {
                        if let Some((kind, key)) =
                            next.state.resume.as_mut().and_then(|r| r.signal(signal))
                        {
                            boundary.execute(params![id, time, kind, key])?;
                        }
                        continue;
                    }
                    LogEntry::Activity(e) => e,
                };
                let token = &e.usage;
                let added = insert.execute(params![
                    id,
                    e.key,
                    e.time,
                    e.message,
                    e.missing,
                    token.total_tokens,
                    token.input_tokens,
                    token.cached_input_tokens.unwrap_or_default(),
                    token.output_tokens.unwrap_or_default(),
                    token.reasoning_output_tokens,
                    e.turn,
                    e.reported_model
                ])?;
                if added != 0 && next.state.resume.as_mut().is_some_and(|r| !r.observe(&e)) {
                    boundary.execute(params![id, e.time, "break", None::<String>])?;
                }
            }
        }
        // 写入成功的响应才推进首末记录。与文件断点同一事务提交。
        if next.state.resume.is_some() {
            tx.execute(
                "UPDATE usage_logs SET state=?1 WHERE id=?2",
                params![serde_json::to_string(&next.state)?, id],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }
}

fn clear_log(tx: &rusqlite::Transaction<'_>, id: i64) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM usage_boundaries WHERE log_id=?1", [id])?;
    tx.execute("DELETE FROM usage_events WHERE log_id=?1", [id])?;
    tx.execute("DELETE FROM usage_turns WHERE log_id=?1", [id])?;
    Ok(())
}

// 文件变长也可能是截断后重写。校验上次断点之前的一小段，避免直接跳进新日志中间。
fn guard(file: &mut File, position: u64) -> io::Result<Vec<u8>> {
    let size = position.min(4096);
    file.seek(SeekFrom::Start(position - size))?;
    let mut bytes = [0u8; 4096];
    file.read_exact(&mut bytes[..size as usize])?;
    Ok(Sha256::digest(&bytes[..size as usize]).to_vec())
}

fn read_changes(
    path: &Path,
    source: &str,
    previous: Option<Checkpoint>,
    modified: i64,
    len: u64,
    cutoff: i64,
    agy_thread: Option<&str>,
) -> io::Result<(Checkpoint, Vec<LogEntry>, bool)> {
    let mut file = File::open(path)?;
    let mut position = 0;
    let mut state = None;
    if let Some(old) = previous {
        if old.position > 0 && old.position < len && old.guard == guard(&mut file, old.position)? {
            position = old.position;
            state = Some(old.state);
        }
    }
    let replace = state.is_none();
    if let Some(thread) = agy_thread {
        state.get_or_insert_with(|| LogState::antigravity(thread.to_owned()));
    }
    file.seek(SeekFrom::Start(position))?;
    let mut reader = BufReader::with_capacity(256 * 1024, (&mut file).take(len - position));
    let mut events = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") {
            break;
        }
        position += n as u64;
        if let Some(meta) = state.as_mut() {
            // 跨过保留期边界的轮次仍可能在选区内产生消耗，先保留上下文。
            if let Some(entry) = meta.entry(&line, position) {
                if match &entry {
                    LogEntry::Activity(event) => event.time >= cutoff,
                    LogEntry::Boundary(time, _) => *time >= cutoff && meta.resume.is_some(),
                    LogEntry::Turn { .. } => true,
                } {
                    events.push(entry);
                }
            }
        } else {
            let header = LogState::header(&line, source).ok_or(io::ErrorKind::InvalidData)?;
            // 很早停止写入的父会话仍可能被近期子代理引用，保留归属信息即可。
            let skip = !header.included || modified / 1_000_000 < cutoff;
            state = Some(header);
            if skip {
                position = len;
                break;
            }
        }
    }
    let state = state.ok_or(io::ErrorKind::UnexpectedEof)?;
    Ok((
        Checkpoint {
            id: 0,
            modified,
            position,
            guard: guard(&mut file, position)?,
            state,
        },
        events,
        replace,
    ))
}

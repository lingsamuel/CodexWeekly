use super::{
    events::{Event, LogState},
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
        self.connection.execute_batch(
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
             CREATE INDEX IF NOT EXISTS usage_time ON usage_events(at_ms);",
        )
    }

    /// 归档前后文件名不变。每次只枚举目录与文件元数据，内容仅在有变化时读取。
    pub(super) fn index_logs(
        &self,
        home: &Path,
        source: &str,
        cutoff: i64,
    ) -> Result<(HashMap<i64, LogState>, bool), UsageError> {
        let mut logs = self.checkpoints(source)?;
        let mut active = HashMap::new();
        let mut dirs = Vec::new();
        for name in ["sessions", "archived_sessions"] {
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
                let Ok((path, meta)) = entry.and_then(|e| Ok((e.path(), e.metadata()?))) else {
                    incomplete = true;
                    continue;
                };
                if meta.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if !meta.is_file() || path.extension().is_none_or(|s| s != "jsonl") {
                    continue;
                }
                let name = path.file_name().unwrap().to_string_lossy();
                let modified = meta
                    .modified()?
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos() as i64;
                let checkpoint = match logs.remove(name.as_ref()) {
                    Some(c) if c.modified == modified && c.position == meta.len() => {
                        active.insert(c.id, c.state);
                        continue;
                    }
                    previous => previous,
                };
                // 先独立读完增量再开短事务，避免跨文件 I/O 阻塞其他额度采集。
                match read_changes(&path, checkpoint, modified, meta.len(), cutoff) {
                    Ok((next, events, replace)) => {
                        let id = self.write_log(source, &name, &next, events, replace)?;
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
                tx.execute("DELETE FROM usage_events WHERE log_id=?1", [stale.id])?;
                tx.execute("DELETE FROM usage_logs WHERE id=?1", [stale.id])?;
            }
            tx.commit()?;
        }
        Ok((active, incomplete))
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
        next: &Checkpoint,
        events: Vec<Event>,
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
            tx.execute("DELETE FROM usage_events WHERE log_id=?1", [id])?;
        }
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO usage_events(log_id,event_key,at_ms,message,missing,total,input,cached,output,reasoning)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(log_id,event_key) DO NOTHING")?;
            for e in events {
                let token = e.usage;
                insert.execute(params![
                    id,
                    e.key,
                    e.time,
                    e.message,
                    e.missing,
                    token.total_tokens,
                    token.input_tokens,
                    token.cached_input_tokens,
                    token.output_tokens,
                    token.reasoning_output_tokens
                ])?;
            }
        }
        tx.commit()?;
        Ok(id)
    }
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
    previous: Option<Checkpoint>,
    modified: i64,
    len: u64,
    cutoff: i64,
) -> io::Result<(Checkpoint, Vec<Event>, bool)> {
    let mut file = File::open(path)?;
    let mut position = 0;
    let mut state = None;
    if let Some(old) = previous {
        if old.position < len && old.guard == guard(&mut file, old.position)? {
            position = old.position;
            state = Some(old.state);
        }
    }
    let replace = state.is_none();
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
            if let Some(event) = meta.event(&line, position).filter(|e| e.time >= cutoff) {
                events.push(event);
            }
        } else {
            let header = LogState::header(&line).ok_or(io::ErrorKind::InvalidData)?;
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

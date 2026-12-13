use crate::{
    daemon::Daemon,
    source::CodexSource,
    state::{broadcast, now, AppState},
};
use limit_core::activity::{
    latest_completed_turn_id, parse_thread_page, summarize_threads, CompletionKey, SessionCounts,
    SessionDetail, SessionThread,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Media::Audio::{PlaySoundA, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

static COMPLETION_CHIME: &[u8] = include_bytes!("../sounds/completion-chime.wav");

struct Activity {
    started_at: i64,
    completed: HashMap<CompletionKey, Option<String>>,
}

impl Activity {
    fn new(started_at: i64) -> Self {
        Self {
            started_at,
            completed: HashMap::new(),
        }
    }

    async fn fetch_counts(
        &mut self,
        daemon: &Daemon,
        source: &CodexSource,
        revision: u64,
    ) -> Result<SessionCounts, String> {
        let (threads, receipts_available) =
            Self::list_threads(daemon, source, revision, false, None).await?;
        let keys: HashSet<_> = threads
            .iter()
            .filter_map(SessionThread::completion_key)
            .collect();
        self.completed.retain(|key, _| keys.contains(key));
        for key in keys {
            if self.completed.contains_key(&key) {
                continue;
            }
            // 只取最后一轮的元数据，不加载聊天内容，也不修改官方已读回执。
            match daemon
                .rpc(
                    source,
                    revision,
                    json!({
                        "method": "thread/turns/list",
                        "params": {
                            "threadId": key.thread_id,
                            "limit": 1,
                            "sortDirection": "desc",
                            "itemsView": "notLoaded",
                        },
                    }),
                )
                .await
            {
                Ok(response) => {
                    if let Ok(completed) = latest_completed_turn_id(&response, self.started_at) {
                        self.completed.insert(key, completed);
                    }
                }
                // 未读详情不可用不应抹去已经完整读取的工作中数量。
                Err(_) => break,
            }
        }
        Ok(summarize_threads(
            &threads,
            receipts_available,
            &self.completed,
            now(),
        ))
    }

    async fn list_threads(
        daemon: &Daemon,
        source: &CodexSource,
        revision: u64,
        archived: bool,
        wanted: Option<&HashSet<String>>,
    ) -> Result<(Vec<SessionThread>, bool), String> {
        let mut cursor = None::<String>;
        let mut receipts_available = true;
        let mut threads = HashMap::<String, SessionThread>::new();
        let mut cursors = HashSet::new();
        loop {
            let response = daemon
                .rpc(
                    source,
                    revision,
                    json!({
                        "method": "thread/list",
                        "params": {
                            "limit": 100,
                            "sortKey": "updated_at",
                            "sourceKinds": ["cli", "vscode", "appServer"],
                            "archived": archived,
                            "useStateDbOnly": true,
                            "cursor": cursor,
                        },
                    }),
                )
                .await?;
            let page = parse_thread_page(&response)?;
            receipts_available &= page.read_states_available;
            for thread in page.threads {
                if wanted.is_none_or(|ids| ids.contains(&thread.id)) {
                    threads.entry(thread.id.clone()).or_insert(thread);
                }
            }
            if wanted.is_some_and(|ids| ids.len() == threads.len()) {
                break;
            }
            cursor = page.next_cursor;
            let Some(next) = &cursor else {
                break;
            };
            if !cursors.insert(next.clone()) || cursors.len() >= 256 {
                return Err("Codex 会话分页未完成，已隐藏不完整的计数。".into());
            }
        }
        let threads: Vec<_> = threads.into_values().collect();
        Ok((threads, receipts_available))
    }

    async fn fill_projects<'a>(
        daemon: &Daemon,
        source: &CodexSource,
        revision: u64,
        details: impl Iterator<Item = &'a mut SessionDetail>,
    ) {
        let mut projects = HashMap::<String, Vec<&mut SessionDetail>>::new();
        for detail in details {
            if let Some(project_id) = detail.project_id.take() {
                projects.entry(project_id).or_default().push(detail);
            }
        }

        let mut cursor = None::<String>;
        let mut cursors = HashSet::new();
        while !projects.is_empty() {
            let Ok(response) = daemon
                .rpc(
                    source,
                    revision,
                    json!({"method":"project/list","params":{"limit":100,"cursor":cursor}}),
                )
                .await
            else {
                return;
            };
            let Some(rows) = response.get("data").and_then(Value::as_array) else {
                return;
            };
            for row in rows {
                let Some(id) = row.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(name) = row
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                else {
                    continue;
                };
                if let Some(details) = projects.remove(id) {
                    for detail in details {
                        detail.project = Some(name.to_owned());
                    }
                }
            }
            let Some(next) = response
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|next| !next.is_empty())
            else {
                break;
            };
            if !cursors.insert(next.to_owned()) {
                break;
            }
            cursor = Some(next.to_owned());
        }
    }
}

/// 用量分析只补全名称和项目，不查询轮次，不改变未读回执或正在运行的气泡状态。
pub(crate) async fn describe_usage(
    daemon: &Daemon,
    source: &CodexSource,
    revision: u64,
    report: &mut limit_core::store::usage::UsageReport,
) {
    let mut wanted: HashSet<_> = report
        .sessions
        .iter()
        .chain(&report.unknown)
        .map(|row| row.detail.id.clone())
        .collect();
    for archived in [false, true] {
        if wanted.is_empty() {
            break;
        }
        let Ok((threads, _)) =
            Activity::list_threads(daemon, source, revision, archived, Some(&wanted)).await
        else {
            break;
        };
        let names = threads
            .into_iter()
            .map(|thread| {
                wanted.remove(&thread.id);
                (thread.id.clone(), thread.detail(None))
            })
            .collect::<HashMap<_, _>>();
        for row in report.sessions.iter_mut().chain(&mut report.unknown) {
            let detail = &mut row.detail;
            if let Some(live) = names.get(&detail.id) {
                if live.title.is_some() {
                    detail.title.clone_from(&live.title);
                }
                if live.project_group_key.is_some() {
                    detail.project_id.clone_from(&live.project_id);
                    detail.project_group_key.clone_from(&live.project_group_key);
                    detail.working_directory.clone_from(&live.working_directory);
                }
            }
        }
    }
    Activity::fill_projects(
        daemon,
        source,
        revision,
        report
            .sessions
            .iter_mut()
            .chain(&mut report.unknown)
            .map(|row| &mut row.detail),
    )
    .await;
}

pub fn start(app: AppHandle, started_at: i64) {
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let mut source_changed = state.source_changed.subscribe();
        let mut activity = Activity::new(started_at);
        let mut activity_revision = 0;
        let mut seen_completions = HashMap::<CodexSource, HashSet<_>>::new();
        loop {
            let (source, revision) = {
                let Ok(data) = state.lock() else {
                    return;
                };
                source_changed.borrow_and_update();
                (data.source.clone(), data.source_revision)
            };
            if activity_revision != revision {
                state.daemon.discard_before(revision).await;
                activity.completed.clear();
                activity_revision = revision;
            }
            if let Some(source) = source {
                let result = tokio::select! {
                    result = refresh_counts(&mut activity, &state.daemon, &source, revision) => result,
                    _ = source_changed.changed() => continue,
                    _ = state.shutdown.notified() => return,
                };
                if result.is_err() {
                    activity.completed.clear();
                }
                if let Ok(mut data) = state.lock() {
                    if data.source_revision == revision {
                        match result {
                            Ok(counts) => {
                                let seen = seen_completions.entry(source).or_default();
                                if counts.record_unread_completions(seen)
                                    && data.preferences.completion_sound
                                {
                                    // 异步播放结束前 Windows 仍可能读取音频，内置数据在进程退出前一直有效。
                                    unsafe {
                                        PlaySoundA(
                                            COMPLETION_CHIME.as_ptr(),
                                            std::ptr::null_mut(),
                                            SND_ASYNC | SND_MEMORY | SND_NODEFAULT,
                                        );
                                    }
                                }
                                data.session_error = counts.unread_completed.is_none().then(|| {
                                    "Codex 完成时间或未读状态暂不可用，红色气泡已隐藏。".into()
                                });
                                data.sessions = Some(counts);
                            }
                            Err(error) => {
                                data.sessions = None;
                                data.session_error = Some(error);
                            }
                        }
                    }
                }
                broadcast(&app);
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(15)) => {},
                _ = state.activity_refresh.notified() => {},
                _ = source_changed.changed() => {},
                _ = state.shutdown.notified() => return,
            }
        }
    });
}

async fn refresh_counts(
    activity: &mut Activity,
    daemon: &Daemon,
    source: &CodexSource,
    revision: u64,
) -> Result<SessionCounts, String> {
    let mut counts = tokio::time::timeout(
        Duration::from_secs(35),
        activity.fetch_counts(daemon, source, revision),
    )
    .await
    .unwrap_or_else(|_| Err("读取 Codex 会话统计超时。".into()))?;
    // 项目名称可独立降级为工作目录。查询失败时保留计数和标题。
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        Activity::fill_projects(
            daemon,
            source,
            revision,
            counts
                .working_details
                .iter_mut()
                .chain(counts.unread_completed_details.iter_mut().flatten()),
        ),
    )
    .await;
    Ok(counts)
}

pub(crate) async fn diagnose(
    source: &CodexSource,
    started_at: i64,
) -> Result<SessionCounts, String> {
    tokio::time::timeout(
        Duration::from_secs(35),
        Activity::new(started_at).fetch_counts(&Daemon::default(), source, 0),
    )
    .await
    .unwrap_or_else(|_| Err("读取 Codex 会话统计超时。".into()))
}

use crate::{activity::SessionDetail, quota::hash_account_id};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 断点处需恢复的信息。特意不保存原始会话头、提示词和消息内容。
#[derive(Serialize, Deserialize)]
pub(super) struct LogState {
    pub thread: String,
    pub account: Option<String>,
    pub parent: Option<String>,
    pub created: Option<i64>,
    directory: Option<String>,
    group: Option<String>,
    forked: bool,
    pub included: bool,
    last_ms: Option<i64>,
    has_responses: bool,
    previous: Option<i64>,
}

#[derive(Default, Deserialize)]
pub(super) struct Tokens {
    pub total_tokens: i64,
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub cached_input_tokens: i64,
    #[serde(default)]
    pub output_tokens: i64,
    #[serde(default)]
    pub reasoning_output_tokens: i64,
}

pub(super) struct Event {
    pub key: String,
    pub time: i64,
    pub message: bool,
    pub missing: bool,
    pub usage: Tokens,
}

// 只反序列化参与统计的字段，忽略工具结果、图片和正文。
#[derive(Deserialize)]
struct Record<'a> {
    timestamp: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    payload: Payload<'a>,
}

#[derive(Deserialize)]
struct Payload<'a> {
    #[serde(rename = "type")]
    kind: Option<&'a str>,
    thread_id: Option<&'a str>,
    response_id: Option<&'a str>,
    message_id: Option<&'a str>,
    usage: Option<Tokens>,
    #[serde(borrow)]
    item: Option<Item<'a>>,
    info: Option<Counts>,
}

#[derive(Deserialize)]
struct Item<'a> {
    #[serde(rename = "type")]
    kind: Option<&'a str>,
    id: Option<&'a str>,
}

#[derive(Deserialize)]
struct Counts {
    total_token_usage: Option<Tokens>,
    last_token_usage: Option<Tokens>,
}

fn millis(time: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(time)
        .ok()
        .map(|t| t.timestamp_millis())
}

impl LogState {
    pub fn header(line: &[u8]) -> Option<Self> {
        let record: Value = serde_json::from_slice(line).ok()?;
        if record["type"] != "session_meta" {
            return None;
        }
        let meta = &record["payload"];
        let thread = meta["id"].as_str()?.to_owned();
        let source = &meta["source"];
        let parent = meta["parent_thread_id"]
            .as_str()
            .or_else(|| {
                source
                    .pointer("/subagent/thread_spawn/parent_thread_id")
                    .and_then(Value::as_str)
            })
            .map(String::from);
        let included = parent.is_some()
            || matches!(
                source.as_str(),
                Some("cli" | "vscode" | "appServer" | "app_server")
            );
        let detail = SessionDetail::from_directory(thread.clone(), meta["cwd"].as_str());
        Some(Self {
            thread,
            account: meta["creator_account_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(hash_account_id),
            parent,
            created: meta["timestamp"].as_str().and_then(millis),
            directory: detail.working_directory,
            group: detail.project_group_key,
            forked: meta["forked_from_id"].is_string(),
            included,
            last_ms: None,
            has_responses: false,
            previous: None,
        })
    }

    pub fn detail(&self) -> SessionDetail {
        let mut detail = SessionDetail::from_directory(self.thread.clone(), None);
        detail.project_group_key = self.group.clone();
        detail.working_directory = self.directory.clone();
        detail
    }

    /// 只对缺失记录附近的区间提示不完整，避免一次坏行污染其他日期的统计。
    pub fn event(&mut self, line: &[u8], position: u64) -> Option<Event> {
        match self.parse_event(line, position) {
            Ok(event) => event,
            Err(()) => {
                let time = self.last_ms.or(self.created)?;
                Some(Event {
                    key: format!("gap:{time}"),
                    time,
                    message: false,
                    missing: true,
                    usage: Tokens::default(),
                })
            }
        }
    }

    /// 新协议每次响应还会发出累计快照，两种记录不可叠加。
    fn parse_event(&mut self, line: &[u8], position: u64) -> Result<Option<Event>, ()> {
        let row: Record = serde_json::from_slice(line).map_err(|_| {
            // 字段损坏但外层时间可读时，仍能把缺失提示限定在对应时间段。
            if let Ok(value) = serde_json::from_slice::<Value>(line) {
                if let Some(time) = value["timestamp"].as_str().and_then(millis) {
                    self.last_ms = Some(time);
                }
            }
        })?;
        let p = row.payload;
        let is_response = row.kind == "token_usage_record";
        if row.kind != "event_msg" && !is_response
            || p.thread_id.is_some_and(|id| id != self.thread)
        {
            return Ok(None);
        }
        let time = millis(row.timestamp).ok_or(())?;
        if self.forked && self.created.is_some_and(|created| time < created) {
            return Ok(None);
        }
        self.last_ms = Some(time);
        let (key, usage) = if is_response {
            self.has_responses = true;
            (
                format!("r:{}", p.response_id.ok_or(())?),
                Some(p.usage.ok_or(())?),
            )
        } else {
            match p.kind {
                Some("item_completed") if self.parent.is_none() => {
                    let item = p.item.ok_or(())?;
                    if item.kind != Some("UserMessage") {
                        return Ok(None);
                    }
                    (format!("m:{}", item.id.ok_or(())?), None)
                }
                Some("user_message") if self.parent.is_none() => {
                    let key = p.message_id.map_or_else(
                        || format!("legacy:{time}:{position}"),
                        |id| format!("m:{id}"),
                    );
                    (key, None)
                }
                Some("token_count") if !self.has_responses && p.info.is_some() => {
                    let info = p.info.unwrap();
                    let total = info.total_token_usage.ok_or(())?.total_tokens;
                    let previous = self.previous.replace(total).unwrap_or(0);
                    if previous == total {
                        return Ok(None);
                    }
                    // 跳过压缩、重置以及无法通过相邻累计值印证的单次用量。
                    let last = info.last_token_usage.ok_or(())?;
                    if total.checked_sub(previous) != Some(last.total_tokens) {
                        return Err(());
                    }
                    (format!("l:{time}:{total}"), Some(last))
                }
                _ => return Ok(None),
            }
        };
        if usage.as_ref().is_some_and(|usage| usage.total_tokens <= 0) {
            return Ok(None);
        }
        Ok(Some(Event {
            key,
            time,
            message: usage.is_none(),
            missing: false,
            usage: usage.unwrap_or_default(),
        }))
    }
}

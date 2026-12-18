use super::resume::{Resume, Signal};
use crate::{activity::SessionDetail, quota::hash_account_id};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 断点处需恢复的信息。特意不保存原始会话头、提示词和消息内容。
#[derive(Default, Serialize, Deserialize)]
pub(super) struct LogState {
    pub thread: String,
    pub account: Option<String>,
    pub parent: Option<String>,
    pub created: Option<i64>,
    directory: Option<String>,
    group: Option<String>,
    forked: bool,
    pub included: bool,
    pub last_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agy_steps: Option<u64>,
    // 旧版断点没有记录索引下界，曾跳过 90 天前的事件，首次使用时需要重读。
    pub indexed_from: Option<i64>,
    has_responses: bool,
    // 计量响应与额度快照可能分两次写入。只保留同一文件内尚未配对的最后一笔。
    #[serde(skip_serializing_if = "Option::is_none")]
    pending_response: Option<(String, Tokens)>,
    previous: Option<i64>,
    // 旧协议的消息和累计快照只有轮次边界，没有自己的 turn_id。
    active_turn: Option<String>,
    pub resume: Option<Resume>,
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq)]
pub(super) struct Tokens {
    pub total_tokens: i64,
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub cached_input_tokens: Option<i64>,
    #[serde(default)]
    pub output_tokens: Option<i64>,
    #[serde(default)]
    pub reasoning_output_tokens: i64,
}

impl Tokens {
    // 缺报缓存量与明确报告零命中不能混为一谈。
    pub fn complete(&self) -> bool {
        self.input_tokens > 0
            && self.output_tokens.is_some_and(|output| {
                output >= 0 && self.input_tokens.checked_add(output) == Some(self.total_tokens)
            })
            && self
                .cached_input_tokens
                .is_some_and(|cached| (0..=self.input_tokens).contains(&cached))
    }
}

// 轮次配置与计量事件独立入库。配置可能晚于响应写入，也可能在上次分析时就已读到。
pub(super) enum LogEntry {
    Turn {
        id: String,
        time: i64,
        model: Option<String>,
        effort: Option<String>,
    },
    Activity(Event),
    Boundary(i64, Signal),
}

pub(super) struct Event {
    pub turn: Option<String>,
    pub reported_model: Option<String>,
    pub plan_type: Option<String>,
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
    #[serde(default)]
    turn_id: Value,
    #[serde(default)]
    model: Value,
    #[serde(default)]
    effort: Value,
    response_id: Option<&'a str>,
    message_id: Option<&'a str>,
    usage: Option<Tokens>,
    #[serde(borrow)]
    item: Option<Item<'a>>,
    info: Option<Counts>,
    #[serde(default)]
    rate_limits: Value,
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

// 模型、档位等可选元数据独立读取，字段缺失或结构变化不应使整条用量失效。
fn label(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn millis(time: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(time)
        .ok()
        .map(|t| t.timestamp_millis())
}

impl LogState {
    pub fn subscription(thread: String, agy: bool) -> Self {
        Self {
            thread,
            included: true,
            agy_steps: agy.then_some(0),
            ..Self::default()
        }
    }

    pub fn header(line: &[u8], source_key: &str) -> Option<Self> {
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
        let forked = meta["forked_from_id"].is_string();
        let account = meta["creator_account_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(hash_account_id);
        // 本机来源使用固定键 windows，WSL 来源使用发行版 ID。
        let resume = (source_key != "windows"
            && account.is_some()
            && !forked
            && parent.is_none()
            && meta["originator"] == "codex-tui")
            .then(Resume::default);
        let detail = SessionDetail::from_directory(thread.clone(), meta["cwd"].as_str());
        Some(Self {
            thread,
            account,
            parent,
            created: meta["timestamp"].as_str().and_then(millis),
            directory: detail.working_directory,
            group: detail.project_group_key,
            forked,
            resume,
            included,
            ..Self::default()
        })
    }

    pub fn detail(&self) -> SessionDetail {
        let mut detail = SessionDetail::from_directory(self.thread.clone(), None);
        detail.project_group_key = self.group.clone();
        detail.working_directory = self.directory.clone();
        detail
    }

    /// 只对缺失记录附近的区间提示不完整，避免一次坏行污染其他日期的统计。
    pub fn entry(&mut self, line: &[u8], position: u64) -> Option<LogEntry> {
        let parsed = if self.agy_steps.is_some() {
            super::antigravity::parse_step(self, line)
        } else {
            self.parse_event(line, position)
        };
        let entry = parsed.unwrap_or_else(|()| self.gap())?;
        match &entry {
            LogEntry::Activity(e) if e.key.starts_with("r:") => {
                self.pending_response = Some((e.key.clone(), e.usage.clone()));
            }
            LogEntry::Activity(_) | LogEntry::Boundary(..) => self.pending_response = None,
            LogEntry::Turn { .. } => {}
        }
        Some(entry)
    }

    pub fn gap(&self) -> Option<LogEntry> {
        let time = self.last_ms.or(self.created)?;
        Some(LogEntry::Activity(Event {
            turn: None,
            reported_model: None,
            plan_type: None,
            key: format!("gap:{time}"),
            time,
            message: false,
            missing: true,
            usage: Tokens::default(),
        }))
    }

    /// 新协议每次响应还会发出累计快照，两种记录不可叠加。
    fn parse_event(&mut self, line: &[u8], position: u64) -> Result<Option<LogEntry>, ()> {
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
        if !matches!(
            row.kind,
            "turn_context" | "event_msg" | "token_usage_record" | "compacted"
        ) || p.thread_id.is_some_and(|id| id != self.thread)
        {
            return Ok(None);
        }
        let time = millis(row.timestamp).ok_or(())?;
        if self.forked && self.created.is_some_and(|created| time < created) {
            return Ok(None);
        }
        if row.kind == "compacted" || p.kind == Some("context_compacted") {
            return Ok(Some(LogEntry::Boundary(time, Signal::Compacted)));
        }
        if row.kind == "turn_context" {
            let Some(id) = label(p.turn_id.as_str()) else {
                return Ok(None);
            };
            return Ok(Some(LogEntry::Turn {
                id,
                time,
                model: label(p.model.as_str()),
                effort: label(p.effort.as_str()),
            }));
        }
        self.last_ms = Some(time);
        let plan_type = || {
            let limits = &p.rate_limits;
            if limits["limit_id"].as_str().is_some_and(|id| id != "codex") {
                return None;
            }
            label(limits["plan_type"].as_str())
        };
        let (key, usage) = if is_response {
            self.has_responses = true;
            (
                format!("r:{}", p.response_id.ok_or(())?),
                Some(p.usage.ok_or(())?),
            )
        } else {
            match p.kind {
                Some("task_started") => {
                    self.active_turn = label(p.turn_id.as_str());
                    return Ok(Some(LogEntry::Boundary(
                        time,
                        Signal::Start(self.active_turn.clone()),
                    )));
                }
                Some("task_complete" | "turn_aborted") => {
                    if p.turn_id.as_str().is_none()
                        || p.turn_id.as_str() == self.active_turn.as_deref()
                    {
                        self.active_turn = None;
                    }
                    let signal = if p.kind == Some("task_complete") {
                        Signal::Complete(label(p.turn_id.as_str()))
                    } else {
                        Signal::Break
                    };
                    return Ok(Some(LogEntry::Boundary(time, signal)));
                }
                Some("thread_rolled_back") => {
                    return Ok(Some(LogEntry::Boundary(time, Signal::Break)))
                }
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
                Some("token_count") => {
                    // 同一快照同时作为套餐和续聊修正的证据，不让计数不符的快照认领响应。
                    let Some((key, usage)) = self.pending_response.take() else {
                        return Ok(None);
                    };
                    let last = p.info.and_then(|info| info.last_token_usage);
                    return Ok(plan_type()
                        .filter(|_| last.as_ref() == Some(&usage))
                        .map(|plan| LogEntry::Boundary(time, Signal::Plan(key, plan))));
                }
                _ => return Ok(None),
            }
        };
        if usage.as_ref().is_some_and(|usage| usage.total_tokens <= 0) {
            return Ok(Some(LogEntry::Boundary(time, Signal::Break)));
        }
        let turn = match p.kind {
            Some("user_message" | "token_count") => {
                p.turn_id.as_str().or(self.active_turn.as_deref())
            }
            _ => p.turn_id.as_str(),
        };
        Ok(Some(LogEntry::Activity(Event {
            turn: label(turn),
            plan_type: if p.kind == Some("token_count") {
                plan_type()
            } else {
                None
            },
            reported_model: if is_response {
                label(p.model.as_str())
            } else {
                None
            },
            key,
            time,
            message: usage.is_none(),
            missing: false,
            usage: usage.unwrap_or_default(),
        })))
    }
}

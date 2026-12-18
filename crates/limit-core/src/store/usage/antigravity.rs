//! AGY 的 transcript 步骤计量和文件选择。
use super::events::{Event, LogEntry, LogState, Tokens};
use chrono::DateTime;
use serde::Deserialize;
use std::{
    fs::{self, Metadata},
    io,
    path::{Path, PathBuf},
};

// 两份日志的计量字段相同，优先读体积较小的版本。
pub(super) fn transcript(dir: &Path) -> io::Result<Option<(PathBuf, Metadata)>> {
    let logs = dir.join(".system_generated/logs");
    for name in ["transcript.jsonl", "transcript_full.jsonl"] {
        let path = logs.join(name);
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() > 0 => return Ok(Some((path, meta))),
            Ok(_) => (),
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

#[derive(Deserialize)]
struct Step<'a> {
    step_index: u64,
    created_at: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    source: Option<&'a str>,
    status: Option<&'a str>,
    model: Option<String>,
    input_tokens: Option<i64>,
    cache_read_tokens: Option<i64>,
    output_tokens: Option<i64>,
}

impl Step<'_> {
    // AGY 的 input_tokens 只含未缓存输入，转换到面板统一的含缓存输入口径。
    fn tokens(&self) -> Option<Tokens> {
        let cached = self.cache_read_tokens.filter(|v| *v >= 0)?;
        let input = self.input_tokens.filter(|v| *v >= 0)?.checked_add(cached)?;
        let output = self.output_tokens.filter(|v| *v >= 0)?;
        Some(Tokens {
            total_tokens: input.checked_add(output)?,
            input_tokens: input,
            cached_input_tokens: Some(cached),
            output_tokens: Some(output),
            reasoning_output_tokens: 0,
        })
    }
}

/// 用户输入和响应分别按各自的步骤时间归属。检查点等非回复步骤也可能报告消耗。
pub(super) fn parse_step(state: &mut LogState, line: &[u8]) -> Result<Option<LogEntry>, ()> {
    let step: Step = serde_json::from_slice(line).map_err(|_| ())?;
    let time = DateTime::parse_from_rfc3339(step.created_at)
        .map_err(|_| ())?
        .timestamp_millis();
    // 重复步骤按索引去重，缺少整份日志或尾部步骤时与摘要比对提示记录不全。
    if state.agy_steps == Some(step.step_index) {
        state.agy_steps = step.step_index.checked_add(1);
    }
    state.last_ms = Some(time);
    if step.step_index == 0 {
        state.created = Some(time);
    }
    let message = step.kind == "USER_INPUT"
        && matches!(step.source, Some("USER_EXPLICIT" | "USER" | "") | None);
    let metered = step.input_tokens.is_some()
        || step.output_tokens.is_some()
        || step.cache_read_tokens.is_some()
        || (step.kind == "PLANNER_RESPONSE" && step.status == Some("DONE"));
    if !message && !metered {
        return Ok(None);
    }
    let usage = step.tokens();
    Ok(Some(LogEntry::Activity(Event {
        key: format!("step:{}", step.step_index),
        time,
        message,
        missing: metered && usage.is_none(),
        usage: usage.unwrap_or_default(),
        turn: None,
        plan_type: None,
        reported_model: step.model.filter(|s| !s.trim().is_empty()),
    })))
}

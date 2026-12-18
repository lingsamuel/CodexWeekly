//! Unified 的会话汇总可能把取消的轮次合入下一轮。按原始更新事件计量，避免跨选区移动消耗。
use super::events::{Event, LogEntry, LogState, Tokens};
use serde::Deserialize;
use std::collections::BTreeMap;

// 只反序列化事件标识、时间和计数。正文和工具参数不进入索引。
#[derive(Deserialize)]
struct Record {
    timestamp: i64,
    params: Params,
}

#[derive(Deserialize)]
struct Params {
    #[serde(rename = "_meta", default)]
    meta: Metadata,
    update: Update,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    agent_timestamp_ms: Option<i64>,
    event_id: Option<String>,
    model_id: Option<String>,
    prompt_index: Option<u64>,
    prompt_id: Option<String>,
}

#[derive(Deserialize)]
struct Update {
    #[serde(rename = "sessionUpdate")]
    kind: String,
    #[serde(rename = "_meta")]
    meta: Option<Metadata>,
    prompt_id: Option<String>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Usage {
    #[serde(flatten)]
    totals: Counts,
    #[serde(default)]
    model_usage: BTreeMap<String, Counts>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    total_tokens: i64,
    input_tokens: i64,
    output_tokens: i64,
    cached_read_tokens: Option<i64>,
    reasoning_tokens: Option<i64>,
}

impl Counts {
    fn tokens(&self) -> Tokens {
        Tokens {
            total_tokens: self.total_tokens,
            input_tokens: self.input_tokens,
            cached_input_tokens: self.cached_read_tokens,
            output_tokens: Some(self.output_tokens),
            reasoning_output_tokens: self.reasoning_tokens.unwrap_or_default(),
        }
    }
}

/// 分支继承的行会重写外层时间。用原始事件毫秒过滤，只累计该分支的新活动。
pub(super) fn parse_update(
    state: &mut LogState,
    line: &[u8],
    fork: Option<i64>,
    events: &mut Vec<LogEntry>,
) -> Result<(), ()> {
    let record: Record = serde_json::from_slice(line).map_err(|_| ())?;
    let Params { meta, update } = record.params;
    if !matches!(
        update.kind.as_str(),
        "user_message_chunk" | "turn_completed"
    ) {
        return Ok(());
    }
    let time = match meta.agent_timestamp_ms {
        Some(at) => at,
        None if fork.is_some() => return Err(()),
        None => record.timestamp.checked_mul(1000).ok_or(())?,
    };
    if fork.is_some_and(|at| time < at) {
        return Ok(());
    }
    state.last_ms = Some(time);
    let mut add = |key, message, reported_model, usage| {
        events.push(LogEntry::Activity(Event {
            key,
            time,
            message,
            reported_model,
            plan_type: None,
            usage,
            missing: false,
            turn: None,
        }));
    };
    if update.kind == "user_message_chunk" {
        let info = update.meta.unwrap_or_default();
        let id = info
            .prompt_index
            .map(|i| format!("index:{i}"))
            .or(meta.prompt_id)
            .or(meta.event_id)
            .ok_or(())?;
        add(format!("m:{id}"), true, info.model_id, Tokens::default());
        return Ok(());
    }
    let id = update.prompt_id.or(meta.event_id).ok_or(())?;
    let usage = update.usage.ok_or(())?;
    let total = usage.totals.tokens();
    if total.total_tokens == 0 {
        return Ok(());
    }
    // 模型明细只是总数的拆分。缺少可核对的明细时保留总数并归入未知模型。
    if !total.complete() {
        return Err(());
    }
    let mut sum = [0i64; 4];
    let mut complete = true;
    for counts in usage.model_usage.values() {
        let tokens = counts.tokens();
        if !tokens.complete() {
            complete = false;
            break;
        }
        for (value, delta) in sum.iter_mut().zip([
            counts.total_tokens,
            counts.input_tokens,
            counts.output_tokens,
            counts.cached_read_tokens.unwrap_or_default(),
        ]) {
            *value = value.checked_add(delta).ok_or(())?;
        }
    }
    if complete
        && sum
            == [
                total.total_tokens,
                total.input_tokens,
                total.output_tokens.unwrap_or_default(),
                total.cached_input_tokens.unwrap_or_default(),
            ]
    {
        for (model, counts) in usage.model_usage {
            if counts.total_tokens > 0 {
                add(
                    format!("t:{id}:{model}"),
                    false,
                    (!model.trim().is_empty()).then_some(model),
                    counts.tokens(),
                );
            }
        }
    } else {
        add(format!("t:{id}"), false, None, total);
    }
    Ok(())
}

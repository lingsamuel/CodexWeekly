//! 只索引主会话的轮次边界与响应引用。模型和档位可能迟到，在查询时再解析。
use super::events::{Event, Tokens};
use serde::{Deserialize, Serialize};

pub(super) const ANNOUNCED_MS: i64 = 1_792_545_002_505; // 2026-10-21 01:10:02.505 UTC

pub(super) enum Signal {
    Start(Option<String>),
    Complete(Option<String>),
    Compacted,
    Break,
    Snapshot(Option<Tokens>),
}

/// 断点可能落在首响应与随后的额度快照之间。仅保留匹配所需的计数。
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Resume {
    turn: Option<String>,
    user: bool,
    last: Option<String>,
    pending: Option<Tokens>,
}

impl Resume {
    /// 调用方先按响应标识去重。中途追加的消息不会重新开启首响应资格。
    pub fn observe(&mut self, event: &Event) -> bool {
        if event.missing || self.turn.is_none() || event.turn != self.turn {
            *self = Self::default();
            return false;
        }
        if event.message {
            self.user = true;
            return true;
        }
        let usage = &event.usage;
        if !self.user || !event.key.starts_with("r:") || !usage.complete() {
            *self = Self::default();
            return false;
        }
        self.pending = self.last.is_none().then(|| usage.clone());
        self.last = Some(event.key.clone());
        true
    }

    /// 只有连续的 complete → start → first 可以衔接。任何无法证实的结束都要留下中断标记。
    pub fn signal(&mut self, signal: Signal) -> Option<(&'static str, Option<String>)> {
        match signal {
            Signal::Start(turn) => {
                *self = Self {
                    turn,
                    ..Default::default()
                };
                Some(("start", self.turn.clone()))
            }
            Signal::Compacted => {
                // 压缩后的响应不能续用旧前缀，但它能成为下一轮的末次输入。
                self.pending = None;
                self.last = None;
                Some(("break", None))
            }
            Signal::Snapshot(snapshot) => {
                let pending = self.pending.take()?;
                if snapshot.as_ref() != Some(&pending) {
                    return None;
                }
                Some(("first", self.last.clone()))
            }
            Signal::Complete(turn)
                if turn.is_some() && self.turn == turn && self.last.is_some() =>
            {
                let last = self.last.take();
                *self = Self::default();
                Some(("complete", last))
            }
            _ => {
                *self = Self::default();
                Some(("break", None))
            }
        }
    }
}

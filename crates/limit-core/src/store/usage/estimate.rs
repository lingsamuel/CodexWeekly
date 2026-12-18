//! 仅估算当前账号和实例的会话贡献。账号余量仍取自原始采样。
use super::UsageBreakdown;
use crate::store::HistoryPoint;
use serde::Serialize;
use std::ops::Range;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Calibration {
    pub samples: usize,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub rates: [Rate; RATES.len()],
    plans: &'static [Plan],
}

/// 以 Plus 为基准的本地估算假设。界面直接展示此表，避免和实际换算分叉。
#[derive(Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Plan {
    #[serde(skip)]
    id: &'static str,
    name: &'static str,
    multiplier: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    until_ms: Option<i64>,
}

// 2026-10-29 17:05 UTC，取自扩容公告与同一周窗口内的余量跳变，属于估算分界。
pub(super) const PRO_100_CHANGE_MS: i64 = 1_793_293_500_000;

// 同一套餐按截止时间升序匹配，无截止时间的条目放在最后。
const PLANS: &[Plan] = &[
    Plan {
        id: "plus",
        name: "Plus",
        multiplier: 1,
        until_ms: None,
    },
    Plan {
        id: "prolite",
        name: "Pro 100",
        multiplier: 5,
        until_ms: Some(PRO_100_CHANGE_MS),
    },
    Plan {
        id: "prolite",
        name: "Pro 100",
        multiplier: 10,
        until_ms: None,
    },
    Plan {
        id: "pro",
        name: "Pro 200",
        multiplier: 20,
        until_ms: None,
    },
    Plan {
        id: "promax",
        name: "Pro 500",
        multiplier: 50,
        until_ms: None,
    },
];

pub(super) fn plan_at(id: Option<&str>, at_ms: i64) -> Option<&'static Plan> {
    let id = id?;
    PLANS
        .iter()
        .find(|p| p.id == id && p.until_ms.is_none_or(|end| at_ms < end))
}

#[derive(Serialize, Clone, Copy)]
pub struct Rate {
    pub model: &'static str,
    pub input: f64,
    pub cached: f64,
    pub output: f64,
    pub coefficient: Option<f64>,
    // 只有 Astra 共用该系列的拟合权重。校准和单笔估算使用同一折算比例。
    #[serde(skip)]
    astra_allowance: Option<f64>,
}

// 2026-12-18 官方标准价，每百万 Token 美元数。订阅换算与价格来源见周额度估算设计。
const ASTRA: Rate = Rate {
    model: "gpt-6.2-astra",
    input: 8.,
    cached: 0.4,
    output: 40.,
    coefficient: None,
    astra_allowance: Some(1.),
};
const SOL: Rate = Rate {
    model: "gpt-6.2-sol",
    input: 2.,
    cached: 0.1,
    output: 10.,
    coefficient: None,
    astra_allowance: None,
};
const ASTRA_63: Rate = Rate {
    model: "gpt-6.3-astra",
    astra_allowance: Some(3.),
    ..ASTRA
};
const SOL_61: Rate = Rate {
    model: "gpt-6.1-sol",
    ..SOL
};
const TERRA_61: Rate = Rate {
    model: "gpt-6.1-terra",
    input: 1.,
    cached: 0.05,
    output: 5.,
    ..SOL
};
const RATES: [Rate; 5] = [ASTRA, ASTRA_63, SOL, SOL_61, TERRA_61];

impl UsageBreakdown {
    // 旧日志可能只有 total。此时保留原始计数，不能把未上报的分项作为免费用量。
    fn priced<'a>(&self, rates: &'a [Rate]) -> Option<(&'a Rate, f64)> {
        if self.total <= 0 || self.input + self.output != self.total || self.cached > self.input {
            return None;
        }
        let plan = self.plan?;
        let rate = rates
            .iter()
            .find(|r| Some(r.model) == self.model.as_deref())?;
        // 仅在已有验证的模型上推断续聊优惠。校准和选区走同一公式，报告缓存仍原样展示。
        let cached = if rate.model == SOL.model || rate.model == ASTRA.model {
            self.cached + self.resumed
        } else {
            self.cached
        };
        let weight = ((self.input - cached) as f64 * rate.input
            + cached as f64 * rate.cached
            + self.output as f64 * rate.output)
            / 1e6;
        Some((rate, weight / f64::from(plan.multiplier)))
    }

    pub(super) fn estimate(&mut self, calibration: &Calibration) {
        if let Some((rate, weight)) = self.priced(&calibration.rates) {
            if let Some(coefficient) = rate.coefficient {
                self.estimated_quota = Some(weight * coefficient);
                self.estimated_tokens = self.total;
            }
        }
    }
}

/// 每个样本对应一段连续的实测下降，范围和选区一样左闭右开。
pub(super) struct Sample {
    pub range: Range<i64>,
    drop: f64,
    astra: f64,
    sol: f64,
    plan: Option<&'static Plan>,
    invalid: bool,
}

impl Sample {
    pub fn include(&mut self, part: &UsageBreakdown, assigned: bool) {
        if part.total == 0 {
            return;
        }
        let Some((rate, weight)) = part.priced(&RATES).filter(|_| assigned) else {
            self.invalid = true;
            return;
        };
        // 旧采样由首笔可估响应确定套餐。同名套餐跨扩容前后的倍率也不能混合。
        if self.plan.is_none() {
            self.plan = part.plan;
        } else if self.plan != part.plan {
            self.invalid = true;
            return;
        }
        if let Some(allowance) = rate.astra_allowance {
            self.astra += weight / allowance;
        } else {
            // Terra 的半价已体现在单价中，与两种 Sol 共用同一基础系数。
            self.sol += weight;
        }
    }

    pub fn invalidate(&mut self) {
        self.invalid = true;
    }
}

/// 断采、重置、套餐变化或保留期截断都会重新选取基准。
pub(super) fn samples(history: &[HistoryPoint], cutoff: i64) -> Vec<Sample> {
    let mut windows = Vec::new();
    let mut base: Option<&HistoryPoint> = None;
    let mut plan = None;
    for point in history
        .iter()
        .filter(|p| p.sample.recorded_at * 1000 >= cutoff)
    {
        // 偶尔漏报套餐不等于切换。记住本段已有的证据，仍要求每笔用量有独立归属。
        let observed = point.plan_type.as_deref();
        let switched = plan.zip(observed).is_some_and(|(a, b)| a != b);
        let Some(start) = base.filter(|p| {
            p.segment == point.segment
                && !switched
                && point.sample.remaining_percent <= p.sample.remaining_percent
        }) else {
            base = Some(point);
            plan = observed;
            continue;
        };
        plan = plan.or(observed);
        let drop = start.sample.remaining_percent - point.sample.remaining_percent;
        if drop >= 10. {
            let sampled = plan_at(plan, start.sample.recorded_at * 1000);
            windows.push(Sample {
                range: start.sample.recorded_at * 1000..point.sample.recorded_at * 1000,
                drop,
                astra: 0.,
                sol: 0.,
                plan: sampled,
                invalid: plan.is_some() && sampled.is_none(),
            });
            base = Some(point);
            plan = observed;
        }
    }
    windows.drain(..windows.len().saturating_sub(30));
    windows
}

/// 选区（编号 0）和校准段共用采样证据。仅在同一连续段的相邻同套餐端点之间补缺，
/// 不向两端外推。先切分查询范围再聚合，避免对每笔响应遍历采样或合并不同套餐。
pub(super) fn intervals<'a>(
    range: &Range<i64>,
    samples: &[Sample],
    history: &'a [HistoryPoint],
) -> Vec<(usize, i64, i64, Option<&'a str>)> {
    let mut spans: Vec<(Range<i64>, &str)> = Vec::new();
    let mut known = history
        .iter()
        .enumerate()
        .filter_map(|(i, point)| Some((i, point, point.plan_type.as_deref()?)))
        .peekable();
    while let Some((i, a, before)) = known.next() {
        let Some(&(j, b, after)) = known.peek() else {
            break;
        };
        // 中间漏报或断采不能证明套餐连续，但两端不同仍能证明发生过切换。
        if before == after && (j != i + 1 || a.segment != b.segment) {
            continue;
        }
        let plan = if before == after { before } else { "unknown" };
        let start = a.sample.recorded_at * 1000;
        let end = b.sample.recorded_at * 1000;
        if let Some((last, _)) = spans
            .last_mut()
            .filter(|(last, p)| last.end == start && *p == plan)
        {
            last.end = end;
        } else {
            spans.push((start..end, plan));
        }
    }
    let mut intervals = Vec::new();
    for (bucket, r) in std::iter::once(range)
        .chain(samples.iter().map(|s| &s.range))
        .enumerate()
    {
        let mut from = r.start;
        for (span, plan) in &spans {
            if span.end <= from {
                continue;
            }
            if span.start >= r.end {
                break;
            }
            if from < span.start {
                intervals.push((bucket, from, span.start, None));
                from = span.start;
            }
            let until = span.end.min(r.end);
            intervals.push((bucket, from, until, Some(*plan)));
            from = until;
        }
        if from < r.end {
            intervals.push((bucket, from, r.end, None));
        }
    }
    intervals
}

impl Calibration {
    /// 对两种模型系列的价格权重做无截距最小二乘拟合。样本必须多于待求系数；
    /// 比例相同的混合样本无法区分两者，不能把一方的消耗归给另一方。
    pub(super) fn fit(mut samples: Vec<Sample>) -> Self {
        samples.retain(|s| !s.invalid && s.astra + s.sol > 0.);
        let (mut aa, mut ab, mut bb, mut ay, mut by) = (0., 0., 0., 0., 0.);
        for s in &samples {
            aa += s.astra * s.astra;
            ab += s.astra * s.sol;
            bb += s.sol * s.sol;
            ay += s.astra * s.drop;
            by += s.sol * s.drop;
        }
        let n = samples.len();
        let det = aa * bb - ab * ab;
        let (astra, sol) = if n >= 3 && det > 1e-8 * aa * bb {
            (
                Some((ay * bb - by * ab) / det),
                Some((by * aa - ay * ab) / det),
            )
        } else if n >= 2 && bb == 0. {
            (Some(ay / aa), None)
        } else if n >= 2 && aa == 0. {
            (None, Some(by / bb))
        } else {
            (None, None)
        };
        let valid = |v: &f64| v.is_finite() && *v > 0.;
        let rates = RATES.map(|mut rate| {
            rate.coefficient = match rate.astra_allowance {
                Some(allowance) => astra.filter(valid).map(|k| k / allowance),
                None => sol.filter(valid),
            };
            rate
        });
        Self {
            samples: n,
            plans: PLANS,
            start_ms: samples.first().map(|s| s.range.start),
            end_ms: samples.last().map(|s| s.range.end),
            rates,
        }
    }
}

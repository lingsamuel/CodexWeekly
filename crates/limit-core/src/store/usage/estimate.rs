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
    pub rates: [Rate; 3],
}

#[derive(Serialize)]
pub struct Rate {
    pub model: &'static str,
    pub input: f64,
    pub cached: f64,
    pub output: f64,
    pub coefficient: Option<f64>,
}

// 2026-12-14 官方标准价，每百万 Token 美元数。订阅换算与价格来源见周额度估算设计。
const ASTRA: Rate = Rate {
    model: "gpt-6.2-astra",
    input: 8.,
    cached: 0.4,
    output: 40.,
    coefficient: None,
};
const SOL: Rate = Rate {
    model: "gpt-6.2-sol",
    input: 2.,
    cached: 0.1,
    output: 10.,
    coefficient: None,
};
const ASTRA_63: Rate = Rate {
    model: "gpt-6.3-astra",
    ..ASTRA
};
const RATES: [Rate; 3] = [ASTRA, ASTRA_63, SOL];
// 适用订阅中 6.3 Astra 在相同速度下约有 6.2 Astra 三倍的可用量。
const ASTRA_63_ALLOWANCE: f64 = 3.;

impl UsageBreakdown {
    // 旧日志可能只有 total。此时保留原始计数，不能把未上报的分项作为免费用量。
    fn weight(&self, rate: &Rate) -> f64 {
        // 仅在已有验证的模型上推断续聊优惠。校准和选区走同一公式，报告缓存仍原样展示。
        let cached = if rate.model == SOL.model || rate.model == ASTRA.model {
            self.cached + self.resumed
        } else {
            self.cached
        };
        ((self.input - cached) as f64 * rate.input
            + cached as f64 * rate.cached
            + self.output as f64 * rate.output)
            / 1e6
    }

    fn rate<'a>(&self, rates: &'a [Rate]) -> Option<&'a Rate> {
        if self.total <= 0 || self.input + self.output != self.total || self.cached > self.input {
            return None;
        }
        rates
            .iter()
            .find(|r| Some(r.model) == self.model.as_deref())
    }

    pub(super) fn estimate(&mut self, calibration: &Calibration) {
        if let Some(rate) = self.rate(&calibration.rates) {
            if let Some(coefficient) = rate.coefficient {
                self.estimated_quota = Some(self.weight(rate) * coefficient);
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
    invalid: bool,
}

impl Sample {
    pub fn include(&mut self, part: &UsageBreakdown, assigned: bool) {
        if part.total == 0 {
            return;
        }
        let Some(rate) = part.rate(&RATES).filter(|_| assigned) else {
            self.invalid = true;
            return;
        };
        let weight = part.weight(rate);
        if rate.model == SOL.model {
            self.sol += weight;
        } else if rate.model == ASTRA_63.model {
            self.astra += weight / ASTRA_63_ALLOWANCE;
        } else {
            self.astra += weight;
        }
    }

    pub fn invalidate(&mut self) {
        self.invalid = true;
    }
}

/// 断采、重置或保留期截断都会重新选取基准。使用近期样本，减少旧套餐的影响。
pub(super) fn samples(history: &[HistoryPoint], cutoff: i64) -> Vec<Sample> {
    let mut windows = Vec::new();
    let mut base: Option<&HistoryPoint> = None;
    for point in history
        .iter()
        .filter(|p| p.sample.recorded_at * 1000 >= cutoff)
    {
        let Some(start) = base.filter(|p| {
            p.segment == point.segment
                && point.sample.remaining_percent <= p.sample.remaining_percent
        }) else {
            base = Some(point);
            continue;
        };
        let drop = start.sample.remaining_percent - point.sample.remaining_percent;
        if drop >= 10. {
            windows.push(Sample {
                range: start.sample.recorded_at * 1000..point.sample.recorded_at * 1000,
                drop,
                astra: 0.,
                sol: 0.,
                invalid: false,
            });
            base = Some(point);
        }
    }
    windows.drain(..windows.len().saturating_sub(30));
    windows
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
        let rates = [
            Rate {
                coefficient: astra.filter(valid),
                ..ASTRA
            },
            Rate {
                coefficient: astra.filter(valid).map(|k| k / ASTRA_63_ALLOWANCE),
                ..ASTRA_63
            },
            Rate {
                coefficient: sol.filter(valid),
                ..SOL
            },
        ];
        Self {
            samples: n,
            start_ms: samples.first().map(|s| s.range.start),
            end_ms: samples.last().map(|s| s.range.end),
            rates,
        }
    }
}

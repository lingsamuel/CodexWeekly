import { dateTime, percent } from '../lib/format';
import type { QuotaEstimate, UsageResult } from '../lib/types';

const points = (value: number | null) =>
  value == null ? '—' : value < .01 ? '< 0.01' : `≈ ${value.toFixed(2)}`;

type EstimatedRow = QuotaEstimate & { total: number | null; incomplete?: boolean };

function coverage(row: EstimatedRow) {
  if (!row.total) return row.total === 0 && !row.incomplete ? '未见用量' : '用量未知';
  if (!row.estimatedTokens) return '暂无可用估值';
  if (row.estimatedTokens === row.total) return '覆盖已统计的全部 Token';
  const ratio = row.estimatedTokens / row.total * 100;
  return `覆盖 ${ratio > 99.9 ? '> 99.9' : ratio < .1 ? '< 0.1' : percent(ratio)}% Token`;
}

/** 使用当前账号选区内所有可估用量作分母。仅有消息的行没有可分摊的额度。 */
export function EstimateValues({ row, total }: { row: EstimatedRow; total: number | null }) {
  const share = total && row.estimatedQuota != null ? row.estimatedQuota / total * 100 : null;
  const partial = row.estimatedQuota != null && row.estimatedTokens < (row.total ?? 0);
  return <span className="usage-estimate" title={coverage(row)}>
    <span className="usage-points" data-partial={partial}>
      {row.total === 0 && !row.incomplete ? '未见用量' : points(row.estimatedQuota)}
    </span>
    <span className="usage-quota-share">{share === null ? '—' : share < .1 ? '< 0.1%' : `${percent(share)}%`}</span>
  </span>;
}

export function EstimateOverview({ row }: { row: EstimatedRow }) {
  return <div><span>预估周额度 · 当前实例</span>
    <strong>{points(row.estimatedQuota)}{row.estimatedQuota != null && <small> 个百分点</small>}</strong>
    <small>{coverage(row)}</small>
  </div>;
}

/** 展示本次查询实际采用的单价及校准区间，避免用户把本地估算当作官方扣量。 */
export function CalibrationDetails({ calibration }: { calibration: UsageResult['calibration'] }) {
  const { startMs, endMs, samples, rates, plans } = calibration;
  return <details className="usage-calibration">
    <summary>估算依据</summary>
    <p>本账号与实例有 {samples} 段可用样本{startMs != null && endMs != null &&
      `（${dateTime(startMs / 1000, true)} 至 ${dateTime(endMs / 1000, true)}）`}。选区变化不会重新分摊账号消耗。</p>
    <p>套餐倍率按 {plans.filter(p => p.untilMs == null).map(p => `${p.name} ${p.multiplier}×`).join('、')} 估算。
      {plans.map(p => p.untilMs != null &&
        <span key={p.untilMs}>{p.name} 在本地时间 {dateTime(p.untilMs / 1000, true)} 前按 {p.multiplier}× 估算。</span>)}
      每笔响应按当时的倍率换算后相加。</p>
    <p>按每百万 Token 的美元单价计算输入、缓存和输出的权重，乘以模型的 Plus 基础系数，再除以套餐倍率，得到周额度百分点。推理已含在输出中。</p>
    <table>
      <thead><tr><th>模型</th><th>非缓存输入</th><th>缓存</th><th>输出</th><th>Plus 基础系数</th></tr></thead>
      <tbody>{rates.map(rate => <tr key={rate.model}>
        <th scope="row">{rate.model}</th><td>{rate.input}</td><td>{rate.cached}</td><td>{rate.output}</td>
        <td>{rate.coefficient == null ? '—' : Number(rate.coefficient.toPrecision(5))}</td>
      </tr>)}</tbody>
    </table>
    <p>6.3 Astra 系数按 6.2 Astra 的三分之一折算。6.1 Terra 和两款 Sol 共用基础系数，Terra 的单价为 Sol 的一半。</p>
    <p>WSL 中使用 Pro 200 的 Codex CLI 主会话，在同一 6.2 Sol 或 Astra 和同档位下续聊时，首笔可复用的旧输入按缓存价估算。命中率仍按原始记录显示。</p>
    <p>响应和连续采样缺少套餐时，若同轮紧邻的前后两笔响应直接确认同一套餐，按该套餐估算中间一笔。</p>
    <p>每段样本需在同一套餐下连续下降至少 10 个百分点。样本不足、模型或套餐无法确认时，相应用量只计 Token。全部不可估时显示「—」，* 表示仅覆盖部分 Token。其他客户端、速度、工具和日志缺失均可能影响结果。</p>
  </details>;
}

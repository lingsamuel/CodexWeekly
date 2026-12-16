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
  const { startMs, endMs, samples, rates } = calibration;
  return <details className="usage-calibration">
    <summary>估算依据</summary>
    <p>本账号与实例有 {samples} 段可用样本{startMs != null && endMs != null &&
      `（${dateTime(startMs / 1000, true)} 至 ${dateTime(endMs / 1000, true)}）`}。选区变化不会重新分摊账号消耗。</p>
    <p>按每百万 Token 的美元单价分别计算非缓存输入、缓存输入和输出，再乘以对应系数得到周额度百分点。推理已含在输出中。</p>
    <p>WSL 中使用 Pro 的 Codex CLI 主会话，连续使用同一 6.2 Sol 或 Astra 和相同档位时，续聊首笔可复用的旧输入按缓存价估算。已报告的缓存只算一次，命中率仍按原始记录显示。</p>
    <table>
      <thead><tr><th>模型</th><th>非缓存输入</th><th>缓存</th><th>输出</th><th>换算系数</th></tr></thead>
      <tbody>{rates.map(rate => <tr key={rate.model}>
        <th scope="row">{rate.model}</th><td>{rate.input}</td><td>{rate.cached}</td><td>{rate.output}</td>
        <td>{rate.coefficient == null ? '—' : Number(rate.coefficient.toPrecision(5))}</td>
      </tr>)}</tbody>
    </table>
    <p>按标准速度估算，6.3 Astra 暂按 6.2 Astra 的三分之一折算。其他客户端、套餐、速度、工具和日志缺失均可能影响结果。</p>
    <p>每段需连续观测到至少 10 个百分点的下降。样本不足、模型无法区分或缺少单价时显示「—」。预估占比只统计本选区可估部分，* 表示仅覆盖部分 Token。</p>
  </details>;
}

import { memo, useMemo, useState } from 'react';
import { dateTime, percent } from '../lib/format';
import { projectLabel, sessionTitle } from '../lib/sessionDetails';
import { providerNames } from '../lib/subscriptions';
import type { Provider, UsageResult } from '../lib/types';
import { byUsage, groupUsage, summarizeUsage, usageDimension, type UsageSort } from '../lib/usage';
import { Icon } from './Icon';
import { CalibrationDetails, EstimateOverview, EstimateValues } from './UsageEstimate';

export interface UsageSelection {
  startMs: number;
  endMs: number;
  result?: UsageResult;
  error?: string;
}

const count = new Intl.NumberFormat('zh-CN').format;
const tokens = (value: number | null) => value === null ? '—' : count(value);
const rate = (value: number | null) => value === null ? '—' : `${percent(value)}%`;
const views = [
  { id: 'session', label: '按会话', column: '会话 / 项目' },
  { id: 'project', label: '按项目', column: '项目' },
  { id: 'model', label: '按模型', column: '模型' },
  { id: 'effort', label: '按档位', column: '推理档位' },
  { id: 'combination', label: '模型 × 档位', column: '模型 × 档位' },
] as const;
type View = typeof views[number];
type Summary = ReturnType<typeof summarizeUsage> & { subscription?: boolean };
type UsageRow = Summary['sessions'][number] | ReturnType<typeof groupUsage>[number];
const subscriptionAttribution = '模型按用量记录统计。未标明模型的消息和 Token 归入「未知」。';
const attribution = '消息和推理档位按本轮配置统计。Token 优先采用响应上报的模型，未上报时沿用本轮配置。消息和 Token 可能分属不同模型。';

/** 记录缺失且没有可确认的消耗时，合计和子项一起显示为未知。 */
function tokenDisplay({ total, incomplete }: { total: number | null; incomplete?: boolean }) {
  const amount = incomplete && !total ? null : total;
  const note = incomplete && <small>{amount === null ? 'Token 未知' : '仅统计部分用量'}</small>;
  const format = (value: number) => tokens(amount === null ? null : value);
  return { amount, note, format };
}

// 各层沿用同一账号范围的选区总量，展开后子项的份额才能与父行直接比较。
function tokenShare(amount: number | null, total: number | null) {
  const share = total && amount !== null ? amount / total * 100 : null;
  return <span className="usage-share">
    {share !== null && <span aria-hidden="true" className="usage-track"><span style={{ width: `${share}%` }} /></span>}
    {rate(share)}
  </span>;
}

/** 拖动预览和查询结果共用同一时间精度，短选区的边界也需能相互区分。 */
export function UsageTimes({ startMs, endMs, activity = false }: { startMs: number; endMs: number; activity?: boolean }) {
  const precision = endMs - startMs < 1000 ? 'millisecond' : 'second';
  return <span className="usage-times" title={activity ? '本地时间' : '本地时间，包含起点，不含终点'}>
    <time dateTime={new Date(startMs).toISOString()}>{dateTime(startMs / 1000, true, precision)}</time>
    {endMs !== startMs && <> – <time dateTime={new Date(endMs).toISOString()}>{dateTime(endMs / 1000, true, precision)}</time></>}
  </span>;
}

/** 会话展开看模型与档位，分组展开看主会话。两者都只展示该行范围内的用量。 */
function UsageDetails({ row, summary }: { row: UsageRow; summary: Summary }) {
  if ('sessions' in row && row.mode === 'project') {
    return <div className="usage-project">
      {row.sessions.map(session => <UsageItem key={session.detail.id} row={session} summary={summary} project />)}
    </div>;
  }
  const { format: rowTokens } = tokenDisplay(row);
  const grouped = 'sessions' in row;
  const parts = grouped ? row.sessions : [...row.breakdown].sort(byUsage(summary.sort));
  return <div className="usage-breakdown">
    {!grouped && <>
      <p>首末活动 <UsageTimes startMs={row.firstMs} endMs={row.lastMs} activity /></p>
      <dl>
        <div><dt>输入</dt><dd>{rowTokens(row.input)}</dd></div>
        <div><dt>其中缓存输入</dt><dd>{rowTokens(row.cached)}</dd></div>
        <div><dt>输出</dt><dd>{rowTokens(row.output)}</dd></div>
        {!summary.subscription && <div><dt>其中推理输出</dt><dd>{rowTokens(row.reasoning)}</dd></div>}
        <div><dt>含子代理</dt><dd>{rowTokens(row.agentTokens)}</dd></div>
      </dl>
    </>}
    <table>
      <thead><tr>
        <th scope="col" title={summary.subscription ? subscriptionAttribution : attribution}>{grouped ? '会话 / 项目' : summary.subscription ? '模型' : '模型 × 档位'}</th>
        <th scope="col">用户消息</th><th scope="col">Token</th><th scope="col">含子代理</th><th scope="col">Token 占比</th>
        {!summary.subscription && <th scope="col"><span className="usage-estimate"><span>预估周额度（百分点）</span><span>预估占比</span></span></th>}
      </tr></thead>
      <tbody>{parts.map(part => {
        const { key, name } = 'detail' in part ? { key: part.detail.id, name: sessionTitle(part.detail) }
          : usageDimension(part, summary.subscription ? 'model' : 'combination');
        const { amount, note, format } = tokenDisplay(part);
        return <tr key={key}>
          <th scope="row">{name}{'detail' in part && <small>{projectLabel(part.detail)}</small>}{note}</th>
          <td>{count(part.messages)}</td><td>{tokens(amount)}</td><td>{format(part.agentTokens)}</td>
          <td>{tokenShare(amount, summary.total)}</td>
          {!summary.subscription && <td><EstimateValues row={part} total={summary.estimatedQuota} /></td>}
        </tr>;
      })}</tbody>
    </table>
  </div>;
}

function UsageItem({ row, summary, project }: { row: UsageRow; summary: Summary; project?: boolean }) {
  const [open, setOpen] = useState(false);
  const { amount, note } = tokenDisplay(row);
  return <details className="usage-session" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary className="usage-columns">
      <span className="usage-title">
        {'sessions' in row
          ? <><span>{row.name}</span><small>{count(row.sessions.length)} 个会话</small></>
          : <><span>{sessionTitle(row.detail)}</span>{!project && <small>{projectLabel(row.detail)}</small>}</>}
        {note}
      </span>
      <span>{count(row.messages)}</span>
      <strong>{tokens(amount)}</strong>
      {tokenShare(amount, summary.total)}
      {!summary.subscription && <EstimateValues row={row} total={summary.estimatedQuota} />}
    </summary>
    {open && <UsageDetails row={row} summary={summary} />}
  </details>;
}

function UsageList({ summary, view, onSort }: { summary: Summary; view: View; onSort?: (sort: UsageSort) => void }) {
  const { sessions, sort } = summary;
  const heading = (key: UsageSort, label: string) => onSort
    ? <button aria-label={key === 'tokens' ? '按 Token 排序' : '按预估周额度排序'} aria-pressed={sort === key}
        onClick={() => onSort(key)}>{label}<span aria-hidden="true">{sort === key ? '↓' : '↕'}</span></button>
    : <span>{label}</span>;
  return <div className="usage-list" key={view.id}>
    <div className="usage-columns usage-labels">
      <span>{view.column}</span><span>用户消息</span>{heading('tokens', 'Token')}<span>Token 占比</span>
      {!summary.subscription && <span className="usage-estimate">{heading('quota', '预估周额度（百分点）')}<span>预估占比</span></span>}
    </div>
    {view.id === 'session' ? sessions.map(row => <UsageItem key={row.detail.id} row={row} summary={summary} />)
      : groupUsage(sessions, view.id, sort).map(group => <UsageItem key={group.key} row={group} summary={summary} />)}
  </div>;
}

// 让图表游标独立于大量会话行，移动鼠标时无需再次排序和渲染列表。
const UsageReport = memo(function UsageReport({ result, startMs, endMs, provider, poolName }: {
  result: UsageResult; startMs: number; endMs: number; provider?: Provider; poolName?: string;
}) {
  const subscription = provider !== undefined;
  const label = provider === 'antigravity' ? 'AGY' : provider && providerNames[provider];
  const [view, setView] = useState<View>(views[0]);
  const [sort, setSort] = useState<UsageSort>('tokens');
  const current = useMemo(() => ({ ...summarizeUsage(result.sessions, startMs, endMs, sort), subscription }),
    [result.sessions, startMs, endMs, sort, subscription]);
  const unknown = useMemo(() => summarizeUsage(result.unknown, startMs, endMs), [result.unknown, startMs, endMs]);
  const unclassified = current.sessions.length - current.created - current.continued;
  const missing = result.incomplete && !current.sessions.length;
  const incomplete = result.incomplete || current.incomplete || unknown.incomplete;
  const unknownUnassigned = result.unknownUnassignedTokens ?? 0;
  const observed = <div><span>{provider === 'antigravity' ? '所选组实测周消耗' : subscription ? `${poolName}实测消耗` : '账号周额度消耗 · 跨实例'}</span>
    <strong>{result.quotaUsed === null ? '—' : <>{percent(result.quotaUsed)} <small>个百分点</small></>}</strong>
    <small>{result.quotaUsed === null ? '采样不足' : result.quotaPartial ? '仅覆盖部分时段' : '按区间采样累计'}</small>
  </div>;
  if (result.quotaOnly) return <div className="usage-overview">{observed}</div>;
  return <>
    {subscription && <p className="usage-scope">会话、消息和 Token 统计此发行版的全部 {label} 模型。{provider === 'antigravity' ? `实测周消耗仅统计 ${poolName}。` : '实测消耗来自订阅额度采样。'}</p>}
    <div className="usage-overview">
      <div><span>参与会话</span><strong>{missing ? '—' : count(current.sessions.length)}</strong>
        {!missing && <small>新建 {current.created} · 续聊 {current.continued}{unclassified > 0 && ` · 创建时间未知 ${unclassified}`}</small>}
      </div>
      <div><span>用户消息</span><strong>{missing ? '—' : count(current.messages)}</strong>
        <small>平均 {current.average === null ? '—' : percent(current.average)} Token / 条</small>
      </div>
      <div><span>总 Token · {subscription ? '全部模型' : '仅当前实例'}</span><strong>{missing ? '—' : tokens(current.total)}</strong>
        {!missing && <small>输入 {tokens(current.input)} · 输出 {tokens(current.output)} · <span>缓存命中率 {rate(current.cacheRate)}</span></small>}
      </div>
      {observed}
      {!subscription && <EstimateOverview row={current} />}
    </div>
    {!subscription && <CalibrationDetails calibration={result.calibration} />}
    {(incomplete || result.unassignedTokens > 0 || unknownUnassigned > 0) && <div className="usage-warning" role="status">
      <Icon name="info" size={14} />
      <div>{incomplete && <p>记录不完整，合计、平均值和占比仅统计可确认的用量。</p>}
        {result.unassignedTokens > 0 && <p>另有 {count(result.unassignedTokens)} Token 来自{subscription ? '' : '当前账号'}未归属主会话的子代理，未计入合计。</p>}
        {unknownUnassigned > 0 && <p>另有 {count(unknownUnassigned)} Token 来自账号和主会话均未确认的子代理，未计入合计。</p>}
      </div>
    </div>}
    {(current.sessions.length > 0 || unknown.sessions.length > 0) && <div className="panel-heading usage-list-heading">
      <h3>会话明细</h3>
      <div className="range-control" role="group" aria-label="会话展示方式">
        {views.filter(item => !subscription || (item.id !== 'effort' && item.id !== 'combination')).map(item => <button key={item.id} aria-pressed={view === item} onClick={() => setView(item)}>{item.label}</button>)}
      </div>
    </div>}
    {view.id !== 'session' && view.id !== 'project' && <p className="usage-attribution">{subscription ? subscriptionAttribution : attribution}</p>}
    {current.sessions.length > 0 ? <UsageList summary={current} onSort={subscription ? undefined : setSort} view={view} />
      : <p className="usage-state" role="status">{subscription
        ? missing ? `未读到可确认的 ${label} 会话记录。` : `所选时段没有 ${label} 会话活动。`
        : missing ? '没有可确认的当前账号记录。' : '当前账号在所选时段没有会话活动。'}</p>}
    {unknown.sessions.length > 0 && <details className="usage-unknown">
      <summary>账号未确认 · {unknown.sessions.length} 个会话 · {tokens(unknown.total)} Token</summary>
      <p>这些记录未计入当前账号，以下占比仅按账号未确认的 Token 计算，不估算周额度。</p>
      <UsageList summary={unknown} view={view} />
    </details>}
  </>;
});

/** 选区及其请求状态一同展示，读取失败时仍可按原始起止时间重试。 */
export function UsageAnalysis({ selection, onClear, onRetry, provider, poolName }: { provider?: Provider; poolName?: string; selection: UsageSelection; onClear: () => void; onRetry: () => void }) {
  const { result, error, startMs, endMs } = selection;
  return <section className="usage-analysis" data-subscription={provider} aria-label="选区用量">
    <div className="usage-heading">
      <h3>选区用量</h3>
      {result && <span className="usage-source">{result.source}</span>}
      <UsageTimes startMs={startMs} endMs={endMs} />
      <button className="usage-clear" onClick={onClear} title="Esc">清除选区</button>
    </div>
    {result ? <UsageReport provider={provider} poolName={poolName} result={result} startMs={startMs} endMs={endMs} />
      : error !== undefined ? <div className="alert" role="alert">
        <Icon name="info" /><div><strong>无法读取会话用量</strong><p>{error}</p></div>
        <button className="button button-secondary" onClick={onRetry}>重试</button>
      </div>
      : <p className="usage-state" role="status"><Icon name="refresh" size={15} />正在更新本地会话索引，首次读取可能需要一些时间。</p>}
  </section>;
}

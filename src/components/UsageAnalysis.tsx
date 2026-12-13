import { memo, useMemo, useState } from 'react';
import { dateTime, percent } from '../lib/format';
import { groupProjects, projectLabel, sessionTitle } from '../lib/sessionDetails';
import type { UsageResult, UsageSession } from '../lib/types';
import { byTokens, groupUsage, summarizeUsage, sumTokens, usageDimension } from '../lib/usage';
import { Icon } from './Icon';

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
  { id: 'project', label: '按项目', column: '项目 / 会话' },
  { id: 'model', label: '按模型', column: '模型' },
  { id: 'effort', label: '按档位', column: '推理档位' },
  { id: 'combination', label: '模型 × 档位', column: '模型 × 档位' },
] as const;
type View = typeof views[number];
type UsageRow = UsageSession | ReturnType<typeof groupUsage>[number];
const attribution = '消息和推理档位按本轮配置统计。Token 优先采用响应上报的模型，未上报时沿用本轮配置。消息和 Token 可能分属不同模型。';

/** 记录缺失且没有可确认的消耗时，合计和子项一起显示为未知。 */
function tokenDisplay({ total, incomplete }: { total: number | null; incomplete?: boolean }) {
  const amount = incomplete && !total ? null : total;
  const note = incomplete && <small>{amount === null ? 'Token 未知' : '仅统计部分用量'}</small>;
  const format = (value: number) => tokens(amount === null ? null : value);
  return { amount, note, format };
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
function UsageDetails({ row }: { row: UsageRow }) {
  const { format: rowTokens } = tokenDisplay(row);
  const grouped = 'sessions' in row;
  const parts = grouped ? row.sessions : [...row.breakdown].sort(byTokens);
  return <div className="usage-breakdown">
    {!grouped && <>
      <p>首末活动 <UsageTimes startMs={row.firstMs} endMs={row.lastMs} activity /></p>
      <dl>
        <div><dt>输入</dt><dd>{rowTokens(row.input)}</dd></div>
        <div><dt>其中缓存输入</dt><dd>{rowTokens(row.cached)}</dd></div>
        <div><dt>输出</dt><dd>{rowTokens(row.output)}</dd></div>
        <div><dt>其中推理输出</dt><dd>{rowTokens(row.reasoning)}</dd></div>
        <div><dt>含子代理</dt><dd>{rowTokens(row.agentTokens)}</dd></div>
      </dl>
    </>}
    <table>
      <thead><tr>
        <th scope="col" title={attribution}>{grouped ? '会话 / 项目' : '模型 × 档位'}</th>
        <th scope="col">用户消息</th><th scope="col">Token</th><th scope="col">含子代理</th>
      </tr></thead>
      <tbody>{parts.map(part => {
        const { key, name } = 'detail' in part ? { key: part.detail.id, name: sessionTitle(part.detail) }
          : usageDimension(part, 'combination');
        const { amount, note, format } = tokenDisplay(part);
        return <tr key={key}>
          <th scope="row">{name}{'detail' in part && <small>{projectLabel(part.detail)}</small>}{note}</th>
          <td>{count(part.messages)}</td><td>{tokens(amount)}</td><td>{format(part.agentTokens)}</td>
        </tr>;
      })}</tbody>
    </table>
  </div>;
}

function UsageItem({ row, total, project }: { row: UsageRow; total: number | null; project?: boolean }) {
  const [open, setOpen] = useState(false);
  const { amount, note } = tokenDisplay(row);
  const share = total && amount !== null ? amount / total * 100 : null;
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
      <span className="usage-share">
        {share !== null && <span className="usage-track"><span style={{ width: `${share}%` }} /></span>}
        {rate(share)}
      </span>
    </summary>
    {open && <UsageDetails row={row} />}
  </details>;
}

function UsageList({ sessions, total, view }: { sessions: UsageSession[]; total: number | null; view: View }) {
  const renderRow = (row: UsageSession) => <UsageItem key={row.detail.id} row={row} total={total} project={view.id === 'project'} />;
  return <div className="usage-list" key={view.id}>
    <div className="usage-columns usage-labels">
      <span>{view.column}</span><span>用户消息</span><span>Token</span><span>Token 占比</span>
    </div>
    {view.id === 'project' ? groupProjects(sessions).map(([key, project]) => {
      const subtotal = sumTokens(project.sessions);
      return <section key={key ?? 'unassigned'} className="usage-project">
        <h4><span>{project.name}</span><span>{project.sessions.length} 个会话 · {tokens(subtotal.total)} Token{subtotal.incomplete && subtotal.total !== null && '（部分）'}</span></h4>
        {project.sessions.map(renderRow)}
      </section>;
    }) : view.id === 'session' ? sessions.map(renderRow)
      : groupUsage(sessions, view.id).map(group => <UsageItem key={group.key} row={group} total={total} />)}
  </div>;
}

// 让图表游标独立于大量会话行，移动鼠标时无需再次排序和渲染列表。
const UsageReport = memo(function UsageReport({ result, startMs, endMs }: { result: UsageResult; startMs: number; endMs: number }) {
  const [view, setView] = useState<View>(views[0]);
  const current = useMemo(() => summarizeUsage(result.sessions, startMs, endMs), [result.sessions, startMs, endMs]);
  const unknown = useMemo(() => summarizeUsage(result.unknown, startMs, endMs), [result.unknown, startMs, endMs]);
  const unclassified = current.sessions.length - current.created - current.continued;
  const missing = result.incomplete && !current.sessions.length;
  const incomplete = result.incomplete || current.incomplete || unknown.incomplete;
  const unknownUnassigned = result.unknownUnassignedTokens ?? 0;
  return <>
    <div className="usage-overview">
      <div><span>参与会话</span><strong>{missing ? '—' : count(current.sessions.length)}</strong>
        {!missing && <small>新建 {current.created} · 续聊 {current.continued}{unclassified > 0 && ` · 创建时间未知 ${unclassified}`}</small>}
      </div>
      <div><span>用户消息</span><strong>{missing ? '—' : count(current.messages)}</strong>
        <small>平均 {current.average === null ? '—' : percent(current.average)} Token / 条</small>
      </div>
      <div><span>总 Token · 仅当前实例</span><strong>{missing ? '—' : tokens(current.total)}</strong>
        {!missing && <small>输入 {tokens(current.input)} · 输出 {tokens(current.output)} · <span>缓存命中率 {rate(current.cacheRate)}</span></small>}
      </div>
      <div><span>账号周额度消耗 · 跨实例</span><strong>{result.quotaUsed === null ? '—' : <>{percent(result.quotaUsed)} <small>个百分点</small></>}</strong>
        <small>{result.quotaUsed === null ? '采样不足' : result.quotaPartial ? '仅覆盖部分时段' : '按区间采样累计'}</small>
      </div>
    </div>
    {(incomplete || result.unassignedTokens > 0 || unknownUnassigned > 0) && <div className="usage-warning" role="status">
      <Icon name="info" size={14} />
      <div>{incomplete && <p>记录不完整，合计、平均值和占比仅统计可确认的用量。</p>}
        {result.unassignedTokens > 0 && <p>另有 {count(result.unassignedTokens)} Token 来自当前账号未归属主会话的子代理，未计入合计。</p>}
        {unknownUnassigned > 0 && <p>另有 {count(unknownUnassigned)} Token 来自账号和主会话均未确认的子代理，未计入合计。</p>}
      </div>
    </div>}
    {(current.sessions.length > 0 || unknown.sessions.length > 0) && <div className="panel-heading usage-list-heading">
      <h3>会话明细</h3>
      <div className="range-control" role="group" aria-label="会话展示方式">
        {views.map(item => <button key={item.id} aria-pressed={view === item} onClick={() => setView(item)}>{item.label}</button>)}
      </div>
    </div>}
    {view.id !== 'session' && view.id !== 'project' && <p className="usage-attribution">{attribution}</p>}
    {current.sessions.length > 0 ? <UsageList sessions={current.sessions} total={current.total} view={view} />
      : <p className="usage-state" role="status">{missing ? '没有可确认的当前账号记录。' : '当前账号在所选时段没有会话活动。'}</p>}
    {unknown.sessions.length > 0 && <details className="usage-unknown">
      <summary>账号未确认 · {unknown.sessions.length} 个会话 · {tokens(unknown.total)} Token</summary>
      <p>这些记录未计入当前账号，以下占比仅按账号未确认的 Token 计算。</p>
      <UsageList sessions={unknown.sessions} total={unknown.total} view={view} />
    </details>}
  </>;
});

/** 选区及其请求状态一同展示，读取失败时仍可按原始起止时间重试。 */
export function UsageAnalysis({ selection, onClear, onRetry }: { selection: UsageSelection; onClear: () => void; onRetry: () => void }) {
  const { result, error, startMs, endMs } = selection;
  return <section className="usage-analysis" aria-label="选区用量">
    <div className="usage-heading">
      <h3>选区用量</h3>
      {result && <span className="usage-source">{result.source}</span>}
      <UsageTimes startMs={startMs} endMs={endMs} />
      <button className="usage-clear" onClick={onClear} title="Esc">清除选区</button>
    </div>
    {result ? <UsageReport result={result} startMs={startMs} endMs={endMs} />
      : error !== undefined ? <div className="alert" role="alert">
        <Icon name="info" /><div><strong>无法读取会话用量</strong><p>{error}</p></div>
        <button className="button button-secondary" onClick={onRetry}>重试</button>
      </div>
      : <p className="usage-state" role="status"><Icon name="refresh" size={15} />正在更新本地会话索引，首次读取可能需要一些时间。</p>}
  </section>;
}

import { memo, useState } from 'react';
import { dateTime, percent } from '../lib/format';
import { groupProjects, projectLabel, sessionTitle } from '../lib/sessionDetails';
import type { UsageResult, UsageSession } from '../lib/types';
import { summarizeUsage, sumTokens } from '../lib/usage';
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

/** 拖动预览和查询结果共用同一时间精度，短选区的边界也需能相互区分。 */
export function UsageTimes({ startMs, endMs, activity = false }: { startMs: number; endMs: number; activity?: boolean }) {
  const precision = endMs - startMs < 1000 ? 'millisecond' : 'second';
  return <span className="usage-times" title={activity ? '本地时间' : '本地时间，包含起点，不含终点'}>
    <time dateTime={new Date(startMs).toISOString()}>{dateTime(startMs / 1000, true, precision)}</time>
    {endMs !== startMs && <> – <time dateTime={new Date(endMs).toISOString()}>{dateTime(endMs / 1000, true, precision)}</time></>}
  </span>;
}

function SessionRow({ row, total, grouped }: { row: UsageSession; total: number | null; grouped: boolean }) {
  const [open, setOpen] = useState(false);
  const missing = row.incomplete && row.total === 0;
  const rowTokens = (value: number) => tokens(missing ? null : value);
  const share = total && !missing ? row.total / total * 100 : null;
  return <details className="usage-session" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary className="usage-columns">
      <span className="usage-title"><span>{sessionTitle(row.detail)}</span>
        {!grouped && <small>{projectLabel(row.detail)}</small>}
        {row.incomplete && <small>{missing ? 'Token 未知' : '仅统计部分用量'}</small>}
      </span>
      <span>{count(row.messages)}</span>
      <strong>{rowTokens(row.total)}</strong>
      <span className="usage-share">
        {share !== null && <span className="usage-track"><span style={{ width: `${share}%` }} /></span>}
        {rate(share)}
      </span>
    </summary>
    {open && <div className="usage-breakdown">
      <p>首末活动 <UsageTimes startMs={row.firstMs} endMs={row.lastMs} activity /></p>
      <dl>
        <div><dt>输入</dt><dd>{rowTokens(row.input)}</dd></div>
        <div><dt>其中缓存输入</dt><dd>{rowTokens(row.cached)}</dd></div>
        <div><dt>输出</dt><dd>{rowTokens(row.output)}</dd></div>
        <div><dt>其中推理输出</dt><dd>{rowTokens(row.reasoning)}</dd></div>
        <div><dt>含子代理</dt><dd>{rowTokens(row.agentTokens)}</dd></div>
      </dl>
    </div>}
  </details>;
}

function SessionList({ sessions, total, grouped }: { sessions: UsageSession[]; total: number | null; grouped: boolean }) {
  const renderRow = (row: UsageSession) => <SessionRow key={row.detail.id} row={row} total={total} grouped={grouped} />;
  return <div className="usage-list">
    <div className="usage-columns usage-labels">
      <span>{grouped ? '项目 / 会话' : '会话 / 项目'}</span><span>用户消息</span><span>Token</span><span>Token 占比</span>
    </div>
    {grouped ? groupProjects(sessions).map(([key, project]) => {
      const subtotal = sumTokens(project.sessions);
      return <section key={key ?? 'unassigned'} className="usage-project">
        <h4><span>{project.name}</span><span>{project.sessions.length} 个会话 · {tokens(subtotal.total)} Token{subtotal.incomplete && subtotal.total !== null && '（部分）'}</span></h4>
        {project.sessions.map(renderRow)}
      </section>;
    }) : sessions.map(renderRow)}
  </div>;
}

// 让图表游标独立于大量会话行，移动鼠标时无需再次排序和渲染列表。
const UsageReport = memo(function UsageReport({ result, startMs, endMs }: { result: UsageResult; startMs: number; endMs: number }) {
  const [grouped, setGrouped] = useState(false);
  const current = summarizeUsage(result.sessions, startMs, endMs);
  const unknown = summarizeUsage(result.unknown, startMs, endMs);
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
        <button aria-pressed={!grouped} onClick={() => setGrouped(false)}>按会话</button>
        <button aria-pressed={grouped} onClick={() => setGrouped(true)}>按项目</button>
      </div>
    </div>}
    {current.sessions.length > 0 ? <SessionList sessions={current.sessions} total={current.total} grouped={grouped} />
      : <p className="usage-state" role="status">{missing ? '没有可确认的当前账号记录。' : '当前账号在所选时段没有会话活动。'}</p>}
    {unknown.sessions.length > 0 && <details className="usage-unknown">
      <summary>账号未确认 · {unknown.sessions.length} 个会话 · {tokens(unknown.total)} Token</summary>
      <p>这些记录未计入当前账号，以下占比仅按账号未确认的 Token 计算。</p>
      <SessionList sessions={unknown.sessions} total={unknown.total} grouped={grouped} />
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

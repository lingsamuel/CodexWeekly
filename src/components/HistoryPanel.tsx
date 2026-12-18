import { useEffect, useMemo, useState } from 'react';
import { demoMode, desktopMode, getUsage } from '../lib/api';
import { errorMessage } from '../lib/format';
import { historySpanHours, historyWindow } from '../lib/history';
import { selectedQuotaGroup, providerNames, primaryQuota } from '../lib/subscriptions';
import type { AppSnapshot, HistoryPoint, Provider, QuotaGroup, SubscriptionSnapshot } from '../lib/types';
import { useHistoryPreview } from '../lib/useHistoryPreview';
import { HistoryChart } from './HistoryChart';
import { HistoryTimeline } from './HistoryTimeline';
import { Icon } from './Icon';
import { UsageAnalysis } from './UsageAnalysis';
import type { UsageSelection } from './UsageAnalysis';

function groupLabel(provider: Provider, group: QuotaGroup) {
  if (provider === 'grok') return primaryQuota(group)?.windowMinutes === 0 ? '月额度' : '周额度';
  return group.name;
}

const presets = [24, 72, 168, 720];
const emptyHistory: HistoryPoint[] = [];

type View = { hours: number; until: number | null } | null;

/** 时间范围在 Tab 间共享。切换来源或模型组时只重建查询区，旧预览和选区随之失效。 */
export function HistoryPanel({ snapshot }: { snapshot: AppSnapshot }) {
  const [view, setView] = useState<View>(null);
  const [tab, setTab] = useState<Provider>('codex');
  const [pool, setPool] = useState<{ provider: Provider; revision?: number; id: string }>();
  const subscriptions = snapshot.subscriptions ?? [];
  const tabs: Provider[] = ['codex', ...subscriptions.map(s => s.provider)];
  const subscription = subscriptions.find(s => s.provider === tab);
  const id = subscription?.provider ?? 'codex';
  const groups = subscription?.historyGroups ?? subscription?.groups.filter(primaryQuota) ?? [];
  const preference = id === 'antigravity' ? snapshot.settings.antigravityPool : subscription?.groups.find(primaryQuota)?.id;
  const chosen = pool?.provider === id && pool.revision === subscription?.revision ? pool.id : preference;
  const selected = selectedQuotaGroup(groups, chosen);
  const hasTabs = tabs.length > 1;
  useEffect(() => { if (!subscription) setTab('codex'); }, [subscription]);
  useEffect(() => { setPool(undefined); }, [id, subscription?.revision, snapshot.settings.antigravityPool]);

  return <section className="panel trend-panel" aria-label="额度变化趋势">
    {hasTabs && <div className="history-nav">
      <div role="tablist" aria-label="额度趋势来源" onKeyDown={event => {
        if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
        event.preventDefault();
        const step = event.key === 'ArrowLeft' ? -1 : 1;
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1
          : (tabs.indexOf(id) + step + tabs.length) % tabs.length;
        setTab(tabs[next]);
        event.currentTarget.querySelectorAll('button')[next].focus();
      }}>
        {tabs.map(item => <button key={item} id={`history-${item}`} role="tab"
          aria-selected={item === id} aria-controls="history-content" tabIndex={item === id ? 0 : -1}
          onClick={() => setTab(item)}>{item === 'antigravity' ? 'AGY' : providerNames[item]}</button>)}
      </div>
      {selected && groups.length > 1 && <select aria-label={id === 'grok' ? '趋势周期' : '趋势模型组'} value={selected.id} onChange={event => setPool({ provider: id, revision: subscription?.revision, id: event.target.value })}>
        {groups.map(group => <option key={group.id} value={group.id}>{groupLabel(id, group)}</option>)}
      </select>}
    </div>}
    <div id="history-content" role={hasTabs ? 'tabpanel' : undefined} aria-labelledby={hasTabs ? `history-${id}` : undefined}>
      <HistoryContent key={subscription ? `${id}:${subscription.revision}:${selected?.id}` : `codex:${snapshot.sourceRevision}:${snapshot.historyRevision}`}
        snapshot={snapshot} subscription={subscription} group={selected} view={view} setView={setView} />
    </div>
  </section>;
}

function HistoryContent({ snapshot, subscription, group, view, setView }: {
  snapshot: AppSnapshot; subscription?: SubscriptionSnapshot; group?: QuotaGroup; view: View; setView: (next: View) => void;
}) {
  const revision = subscription ? subscription.revision ?? 0 : snapshot.historyRevision;
  const quota = subscription ? group && primaryQuota(group) : snapshot.quota;
  const status = subscription?.status ?? snapshot.status;
  const provider = subscription?.provider;
  const pool = group?.id;
  const poolName = provider && group ? groupLabel(provider, group) : undefined;
  const { recordedAt, remainingPercent, resetsAt } = quota ?? {};
  // 首次进入时自动展开短记录。手动设定宽度后，即使只有一次采样也保留整段时间。
  const days = snapshot.settings.historyRetentionDays;
  const following = view?.until == null;
  const [selection, setSelection] = useState<UsageSelection | null>(null);
  const { preview, previewWindow, commitPreview, readWindow, finishRead } = useHistoryPreview(revision, provider, pool);
  // 只有采样或窗口变化时更新时钟，其他面板状态刷新不移动横轴。
  const request = useMemo(() => {
    const at = Date.now() / 1000;
    const now = Math.floor(at);
    const span = historySpanHours(now, snapshot.historyStart, days);
    const range = historyWindow(view?.hours ?? 24, view?.until ?? null, now, span);
    // 查询按秒读取，跟随最新的横轴延伸到当前毫秒，防止左闭右开的分析漏掉当前秒。
    return { view, now, span, range, chartEnd: following ? at : range.end };
  }, [view, snapshot.historyStart, days, following, recordedAt, remainingPercent, resetsAt]);
  const [result, setResult] = useState<{
    request: typeof request;
    displayed: typeof request;
    points: HistoryPoint[];
    error?: string;
  } | null>(null);
  const current = result?.request.view === view ? result : null;
  const displayed = current?.displayed ?? request;
  const points = current?.points ?? emptyHistory;
  const loading = (desktopMode || demoMode) && (recordedAt === undefined ? status === 'connecting' : current?.request !== request);
  const error = loading || preview ? null : current?.error;
  const hours = (displayed.range.end - displayed.range.start) / 3600;
  const chartHours = preview ? (preview.range.end - preview.range.start) / 3600 : hours;

  useEffect(() => {
    if ((!desktopMode && !demoMode) || recordedAt === undefined) return;
    let active = true;
    void readWindow(request.range).then(
      data => {
        if (!active) return;
        finishRead();
        setResult({ request, displayed: request, points: data });
      },
      reason => {
        // 同窗刷新失败时一起保留此前的读数与时间轴，不能把旧点套在新横轴上。
        if (!active) return;
        finishRead();
        setResult({ request, displayed, points, error: errorMessage(reason) });
      },
    );
    return () => { active = false; };
  }, [request, revision, recordedAt]);

  useEffect(() => {
    if (!selection) return;
    function escape(event: KeyboardEvent) {
      if (event.key === 'Escape') setSelection(null);
    }
    window.addEventListener('keydown', escape);
    return () => window.removeEventListener('keydown', escape);
  }, [selection]);

  function showWindow(hours: number, until: number | null) {
    commitPreview();
    setSelection(null);
    setView({ hours, until });
  }

  function query(startMs: number, endMs: number) {
    const pending = { startMs, endMs };
    setSelection(pending);
    // 重选同一区间或切换窗口时，迟到的结果不能覆盖新选择。
    void getUsage(startMs, endMs, revision, points, provider, pool).then(
      result => setSelection(current => current === pending ? { ...pending, result } : current),
      error => setSelection(current => current === pending ? { ...pending, error: errorMessage(error) } : current),
    );
  }

  return <div className={preview ? 'is-previewing' : undefined}>
    <div className="panel-heading">
      <div className="section-title">
        <h2>额度趋势</h2><span className="legend"><span />剩余额度</span>
        {loading && points.length > 0 && <span className="loading-label" role="status">更新中</span>}
      </div>
      <div className="range-control" role="group" aria-label="历史时间范围">
        {presets.filter(value => value <= displayed.span).map(value => <button key={value} aria-pressed={following && hours === value}
          onClick={() => showWindow(value, null)}>{value === 24 ? '24 小时' : `${value / 24} 天`}</button>)}
      </div>
    </div>
    {subscription && <p className="history-scope">默认 WSL · {provider === 'antigravity' ? '按模型组记录周余量' : poolName ?? '订阅额度'}，同一发行版换号可能混合历史。
      {status === 'offline' ? ' 同步失败，仅显示本地记录。' : group && !subscription.groups.some(g => g.id === pool && primaryQuota(g))
        ? ' 当前额度池暂无新读数。' : null}</p>}
    {subscription?.historyError && <div className="alert" role="alert"><Icon name="info" /><p>{subscription.historyError}</p></div>}
    {error && points.length === 0
      ? <div className="chart-empty" role="alert"><Icon name="info" size={24} /><strong>历史记录暂时不可用</strong><p>{error}</p></div>
      : <HistoryChart key={`${hours}:${view?.until}`} points={preview?.points ?? points} hours={chartHours}
          until={preview?.range.end ?? displayed.chartEnd} autoFit={!preview && !view} following={!preview && following}
          loading={!preview && loading} selection={preview ? null : selection} onSelect={preview ? undefined : query} />}
    {error && points.length > 0 && <div className="alert" role="alert"><Icon name="info" /><p>额度趋势更新失败，保留上次读数。{error}</p></div>}
    <HistoryTimeline span={displayed.span} range={displayed.range} now={displayed.now} onChange={showWindow} onPreview={previewWindow} />
    {selection && <UsageAnalysis provider={provider} poolName={poolName} selection={selection} onClear={() => setSelection(null)} onRetry={() => query(selection.startMs, selection.endMs)} />}
    <div className="chart-footer">
      <span><span className="tiny-dot" />{demoMode ? '演示数据' : '真实采样'} · 本地时间</span>
      <span>{points.length > 0 && '主图拖选查看用量 · '}拖动时间轴平移，两端调宽</span>
    </div>
  </div>;
}

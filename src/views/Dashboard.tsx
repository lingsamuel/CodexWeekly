import { useEffect, useState } from 'react';
import type { FormEvent } from 'react';
import { demoMode, desktopMode, getHistory, listDistros, openExternal, refresh, setLocked, setOverlayVisible, updateSettings } from '../lib/api';
import { resetTypeLabel, scheduledTimeLabel } from '../lib/codexResets';
import { dateTime, errorMessage, resetLabel } from '../lib/format';
import type { HistoryPoint, Settings } from '../lib/types';
import { codexResetsPollMinutes, useCodexResets } from '../lib/useCodexResets';
import { useSnapshot } from '../lib/useSnapshot';
import { displayedQuotas, providerNames, quotaReadout, quotaStatus } from '../lib/subscriptions';
import { Icon } from '../components/Icon';
import { QuotaRing } from '../components/QuotaRing';
import { HistoryChart } from '../components/HistoryChart';

interface HistoryResult {
  sourceRevision: number;
  revision: number;
  hours: number;
  points: HistoryPoint[];
  error?: string;
}

const emptyHistory: HistoryPoint[] = [];

export function Dashboard() {
  const snapshot = useSnapshot();
  const resets = useCodexResets(snapshot.earlyWeeklyResetAt);
  const { scheduled, confirmedAt } = resets;
  const resetSourceUrl = scheduled?.sourceUrl ?? null;
  const resetState = resets.fetchedAt === null ? (resets.failed ? '暂时不可用' : '读取中')
    : confirmedAt !== null ? '本账号已重置' : scheduled ? '已安排' : '未安排';
  const [hours, setHours] = useState(24);
  const [historyResult, setHistoryResult] = useState<HistoryResult | null>(null);
  const [historyPending, setHistoryPending] = useState(false);
  const [distros, setDistros] = useState<string[]>([]);
  const [settings, setSettings] = useState<Settings>(snapshot.settings);
  const [busy, setBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [distroError, setDistroError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const available = desktopMode || demoMode;
  const dirty = settings.source !== snapshot.settings.source
    || (settings.source === 'wsl' && settings.distro !== snapshot.settings.distro)
    || settings.pollIntervalSecs !== snapshot.settings.pollIntervalSecs
    || settings.autoStartWeeklyWindow !== snapshot.settings.autoStartWeeklyWindow
    || settings.antigravityEnabled !== snapshot.settings.antigravityEnabled
    || settings.antigravityPool !== snapshot.settings.antigravityPool
    || settings.grokEnabled !== snapshot.settings.grokEnabled;
  const subscriptions = displayedQuotas(snapshot).slice(1);
  const antigravityGroups = snapshot.subscriptions?.find(item => item.provider === 'antigravity')?.groups ?? [];
  const activation = snapshot.settings.autoStartWeeklyWindow ? snapshot.activation : null;
  const activationMessage = activation?.state === 'checking' ? '正在确认周额度重置时间是否仍在后移。'
    : activation?.state === 'ready' ? '周额度窗口已启动。'
    : activation?.state === 'attempted' ? activation.detail
    : activation?.state === 'unavailable' ? `暂时无法启动周额度窗口。${activation.detail}`
    : null;
  const statusLabel = snapshot.status === 'online' ? '连接正常' : snapshot.status === 'connecting' ? '正在连接' : '连接已断开';
  const revision = snapshot.historyRevision;
  const sourceRevision = snapshot.sourceRevision;
  const recordedAt = snapshot.quota?.recordedAt;
  const remainingPercent = snapshot.quota?.remainingPercent;
  const resetsAt = snapshot.quota?.resetsAt;
  // 响应携带发出请求时的历史序号，渲染阶段就撤下其他来源或账号的曲线。
  const currentHistory = historyResult?.sourceRevision === sourceRevision && historyResult.revision === revision && historyResult.hours === hours ? historyResult : null;
  const history = currentHistory?.points ?? emptyHistory;
  const historyLoading = available && (recordedAt === undefined
    ? snapshot.status === 'connecting'
    : historyPending || !currentHistory);
  const historyError = historyLoading ? null : currentHistory?.error;
  const connectingHint = snapshot.settings.source === 'windows'
    ? '请确认 Windows 本机 Codex 已登录，再点击“立即刷新”。'
    : '请确认所选 WSL 发行版可启动，且其中的 Codex 已登录，再点击“立即刷新”。';

  useEffect(() => { setSettings(snapshot.settings); }, [snapshot.settings.source, snapshot.settings.distro,
    snapshot.settings.pollIntervalSecs, snapshot.settings.autoStartWeeklyWindow,
    snapshot.settings.antigravityEnabled, snapshot.settings.antigravityPool, snapshot.settings.grokEnabled]);
  useEffect(() => {
    if (!available || recordedAt === undefined) { setHistoryPending(false); return; }
    let active = true;
    setHistoryPending(true);
    void getHistory(hours, revision).then(points => {
      if (active) setHistoryResult({ sourceRevision, revision, hours, points });
    }).catch(error => {
      // 仅保留同一来源、账号和范围上次成功读取的点，避免短暂失败卸载已选中的曲线。
      if (active) setHistoryResult({ sourceRevision, revision, hours, points: history, error: errorMessage(error) });
    }).finally(() => { if (active) setHistoryPending(false); });
    return () => { active = false; };
  }, [hours, revision, sourceRevision, recordedAt, remainingPercent, resetsAt, available]);
  useEffect(() => {
    if (!available) return;
    let active = true;
    void listDistros().then(values => { if (active) setDistros(values); }).catch(error => { if (active) setDistroError(errorMessage(error)); });
    return () => { active = false; };
  }, [available]);
  async function act(name: string, action: () => Promise<unknown>, success?: string) {
    if (busy) return;
    setBusy(name); setActionError(null); setNotice(null);
    try { await action(); if (success) setNotice(success); }
    catch (error) { setActionError(errorMessage(error)); }
    finally { setBusy(null); }
  }
  function save(event: FormEvent) {
    event.preventDefault();
    if (!Number.isInteger(settings.pollIntervalSecs) || settings.pollIntervalSecs < 30 || settings.pollIntervalSecs > 3600) { setActionError('刷新间隔应为 30～3600 秒的整数。'); return; }
    void act('save', () => updateSettings(settings), '设置已保存，正在刷新。');
  }
  function selectSource(value: string) {
    setSettings(current => value === 'windows'
      ? { ...current, source: 'windows' }
      : { ...current, source: 'wsl', distro: value.slice('wsl:'.length) });
  }
  const selectedDistroMissing = settings.distro && !distros.includes(settings.distro);
  function openLink(url: string) {
    void openExternal(url).catch(error => setActionError(errorMessage(error)));
  }
  return <main className="dashboard">
    <header className="app-header">
      <a className="brand" href={demoMode ? '?demo=1' : '?'} aria-label="Codex Weekly 首页"><span className="brand-mark"><Icon name="leaf" size={22} /></span><span>Codex <span className="brand-light">Weekly</span></span></a>
      <div className="header-right">{demoMode && <span className="demo-badge">演示模式</span>}<span className={`connection-pill status-${snapshot.status}`}><span className="status-dot" />{statusLabel}</span></div>
    </header>

    <section className="page-heading"><div><p className="eyebrow">YOUR WEEK, IN VIEW</p><h1>本周额度概览<span className="heading-dot">.</span></h1><p className="subtitle">让每一次专注，都心中有数。</p></div><button className="button button-secondary refresh-button" disabled={!available || busy !== null || snapshot.status === 'connecting'} onClick={() => void act('refresh', refresh, '已请求刷新，连接完成后会自动更新。')}><Icon name="refresh" />{busy === 'refresh' ? '正在刷新' : '立即刷新'}</button></section>

    {(!available || snapshot.error || actionError) && <div className="alert" role="alert"><Icon name="info" /><div><strong>{!available ? '请在桌面应用中打开' : actionError ? '操作未完成' : '暂时无法同步额度'}</strong><p>{actionError ?? snapshot.error ?? '请启动 Codex Weekly 桌面程序来读取本地 Codex 额度。'}</p>{available && snapshot.error && <p>{connectingHint}{snapshot.quota ? ' 当前显示该实例上次成功同步的读数。' : ''}</p>}</div></div>}
    {notice && <div className="notice" role="status"><Icon name="check" size={15} />{notice}<button aria-label="关闭提示" onClick={() => setNotice(null)}>×</button></div>}
    {activation?.state === 'warning' && <div className="alert" role="alert"><Icon name="info" />
      <div><strong>周窗口未启动</strong><p>已自动尝试 3 次，周额度重置时间仍在后移。</p></div>
    </div>}

    <section className="overview-card" aria-label="本周额度与同步摘要">
      <div className="quota-summary"><QuotaRing value={snapshot.quota?.remainingPercent} stale={snapshot.status !== 'online'} /><div><span className="card-eyebrow">WEEKLY LIMIT</span><h2>本周剩余额度</h2><p>{snapshot.quota ? '7 天额度窗口' : '等待第一次成功同步'}</p><span className={`soft-label ${snapshot.status !== 'online' ? 'soft-label--muted' : ''}`}><span className="status-dot" />{snapshot.status === 'online' ? '已与 Codex 同步' : snapshot.quota ? '上次有效读数' : '尚无有效读数'}</span></div></div>
      <div className="overview-stat"><span className="stat-icon"><Icon name="clock" /></span><span className="stat-label">下一次重置</span><strong>{resetLabel(snapshot.quota?.resetsAt)}</strong><span className="stat-note">以 Codex 返回时间为准</span></div>
      <div className="overview-stat"><span className="stat-icon"><Icon name="refresh" /></span><span className="stat-label">最近同步</span><strong>{dateTime(snapshot.quota?.recordedAt, true)}</strong><span className="stat-note">每 {snapshot.settings.pollIntervalSecs} 秒自动检查</span></div>
    </section>

    <section className="panel extra-reset-panel" aria-labelledby="extra-reset-title">
      <div className="extra-reset-head">
        <span className="extra-reset-mark"><Icon name="refresh" size={18} /></span>
        <div className="extra-reset-heading"><h2 id="extra-reset-title">社区追踪的额外重置</h2><p>Codex Resets 跟踪 @thsottiaux 的重置公告</p></div>
        <span className={`extra-reset-pill ${scheduled && confirmedAt === null ? 'is-scheduled' : ''}`}>{resetState}</span>
      </div>
      {scheduled ? <div className="extra-reset-body">
        <div className="extra-reset-stat"><span>类型</span><strong>{resetTypeLabel(scheduled.type)}</strong></div>
        <div className="extra-reset-stat">{confirmedAt === null
          ? <><span>预计时间</span><strong>{scheduledTimeLabel(scheduled, Date.now())}</strong></>
          : <><span>新窗口起点</span><strong>{dateTime(confirmedAt, true)}</strong></>}</div>
        <div className="extra-reset-announcement">
          <span>公告 · {dateTime(scheduled.announcedAt, true)}</span>
          <p title={scheduled.text}>{scheduled.text || '公告未包含正文。'}</p>
          {resetSourceUrl && <a href={resetSourceUrl} target="_blank" rel="noreferrer" onClick={event => { event.preventDefault(); openLink(resetSourceUrl); }}>查看公告<Icon name="arrow" size={11} /></a>}
        </div>
      </div> : <p className="extra-reset-empty">{resets.fetchedAt === null
        ? resets.failed ? '暂时读取不到社区数据，稍后自动重试，不影响额度记录。' : '正在读取社区数据…'
        : '未追踪到已安排的重置。'}</p>}
      <footer className="extra-reset-footer">
        <span>数据来自 <a href="https://codex-resets.com" target="_blank" rel="noreferrer" onClick={event => { event.preventDefault(); openLink('https://codex-resets.com'); }}>Codex Resets</a>{resets.failed && resets.fetchedAt !== null && <em> · 上次读取失败，显示上次结果</em>}</span>
        <span>每 {codexResetsPollMinutes} 分钟自动检查</span>
      </footer>
    </section>

    <section className="panel trend-panel" aria-label="额度变化趋势">
      <div className="panel-heading"><div className="section-title"><h2>额度趋势</h2><span className="legend"><span />剩余额度</span>{historyLoading && history.length > 0 && <span className="loading-label" role="status">更新中</span>}</div><div className="range-control" role="group" aria-label="历史时间范围">{[{ hours: 24, label: '24 小时' }, { hours: 168, label: '7 天' }, { hours: 720, label: '30 天' }].map(range => <button key={range.hours} aria-pressed={hours === range.hours} onClick={() => setHours(range.hours)}>{range.label}</button>)}</div></div>
      {historyError && history.length === 0
        ? <div className="chart-empty" role="alert"><Icon name="info" size={24} /><strong>历史记录暂时不可用</strong><p>{historyError}</p></div>
        : <HistoryChart key={`${sourceRevision}:${revision}:${hours}`} points={history} hours={hours} revision={revision} loading={historyLoading} />}
      {historyError && history.length > 0 && <div className="alert" role="alert"><Icon name="info" /><p>额度趋势更新失败，保留上次读数。{historyError}</p></div>}
      <div className="chart-footer"><span><span className="tiny-dot" />{demoMode ? '演示数据 · 平滑趋势曲线' : '真实采样 · 平滑趋势曲线'}</span><span>{history.length > 0 && '拖选查看用量 · '}本地时间</span></div>
    </section>

    {subscriptions.length > 0 && <section className="panel subscriptions-panel" aria-labelledby="subscriptions-title">
      <h2 id="subscriptions-title">其他订阅额度</h2>
      {subscriptions.map(quota => <div className="subscription-row" key={quota.provider}>
        <div><strong>{providerNames[quota.provider]}</strong>{quota.groupName && <span>{quota.groupName}</span>}</div>
        <div>{quota.short && <span>{quotaReadout(quota.short)}</span>}{quota.primary && <span>{quotaReadout(quota.primary)}</span>}</div>
        <div><strong>{quotaStatus(quota.status)}</strong>{quota.error && <span>{quota.error}</span>}</div>
      </div>)}
    </section>}

    <section className="panel settings-panel" aria-labelledby="settings-title">
      <div className="settings-intro"><span className="settings-icon"><Icon name="settings" size={19} /></span><div><h2 id="settings-title">连接设置</h2><p>{settings.source === 'wsl' && distroError ? distroError : '复用所选实例中的 Codex 登录'}</p></div></div>
      <form className="settings-form" onSubmit={save}>
        <div className="settings-fields">
        <label className="field distro-field"><span>Codex 来源</span>
          <select value={settings.source === 'windows' ? 'windows' : 'wsl:' + settings.distro} disabled={!available || busy === 'save'} onChange={event => selectSource(event.target.value)}>
            <option value="windows">Windows 本机</option>
            <option value="wsl:">WSL · 系统默认发行版</option>
            {selectedDistroMissing && <option value={'wsl:' + settings.distro}>WSL · {settings.distro}（当前配置）</option>}
            {distros.map(distro => <option key={distro} value={'wsl:' + distro}>WSL · {distro}</option>)}
          </select>
        </label>
        <label className="field interval-field"><span>刷新间隔</span><div className="input-with-unit"><input type="number" min="30" max="3600" step="1" required value={settings.pollIntervalSecs || ''} disabled={!available || busy === 'save'} onChange={event => setSettings(current => ({ ...current, pollIntervalSecs: event.target.valueAsNumber }))} /><span>秒</span></div></label>
        <button className="button button-primary save-button" disabled={!available || !dirty || busy !== null} type="submit">{busy === 'save' ? '保存中…' : '保存设置'}<Icon name="arrow" size={16} /></button>
        </div>
        <label className="activation-setting"><input type="checkbox" checked={settings.autoStartWeeklyWindow}
          disabled={!available || busy === 'save'} onChange={event => setSettings(current => ({ ...current, autoStartWeeklyWindow: event.target.checked }))} />
          <span>重置后自动启动周额度窗口</span>
        </label>
        {activationMessage && <p className="activation-message" role="status">{activationMessage}</p>}
        <fieldset className="subscription-settings">
          <legend>悬浮窗轮播 · 系统默认 WSL</legend>
          <label className="activation-setting"><input type="checkbox" checked={settings.antigravityEnabled ?? false}
            disabled={!available || busy === 'save'} onChange={event => setSettings(current => ({ ...current, antigravityEnabled: event.target.checked }))} />
            <span>显示 Antigravity 额度</span>
          </label>
          {settings.antigravityEnabled && (antigravityGroups.length > 1 || settings.antigravityPool) && <label className="field quota-pool-field">
            <span>Antigravity 模型组</span>
            <select value={settings.antigravityPool} disabled={!available || busy === 'save'}
              onChange={event => setSettings(current => ({ ...current, antigravityPool: event.target.value }))}>
              <option value="">默认（优先 Gemini Models）</option>
              {settings.antigravityPool && !antigravityGroups.some(group => group.id === settings.antigravityPool)
                && <option value={settings.antigravityPool}>{settings.antigravityPool}（当前不可用）</option>}
              {antigravityGroups.map(group => <option key={group.id} value={group.id}>{group.name}</option>)}
            </select>
          </label>}
          <label className="activation-setting"><input type="checkbox" checked={settings.grokEnabled ?? false}
            disabled={!available || busy === 'save'} onChange={event => setSettings(current => ({ ...current, grokEnabled: event.target.checked }))} />
            <span>显示 Grok 额度</span>
          </label>
        </fieldset>
      </form>
    </section>

    <footer className="app-footer"><div className="overlay-actions"><span className="footer-label">悬浮窗</span><button disabled={!available || busy !== null} aria-pressed={snapshot.locked} onClick={() => void act('lock', () => setLocked(!snapshot.locked), snapshot.locked ? '悬浮窗已解锁，可以拖动。' : '悬浮窗已锁定并穿透鼠标，可从托盘解锁。')}><Icon name={snapshot.locked ? 'lock' : 'unlock'} size={15} />{snapshot.locked ? '已锁定' : '未锁定'}</button><button disabled={!available || busy !== null} aria-pressed={snapshot.overlayVisible} onClick={() => void act('visible', () => setOverlayVisible(!snapshot.overlayVisible))}><Icon name={snapshot.overlayVisible ? 'eye' : 'hidden'} size={16} />{snapshot.overlayVisible ? '已显示' : '已隐藏'}</button></div><span className="version">本地记录，安心专注 <span>v{snapshot.version}</span></span></footer>
  </main>;
}

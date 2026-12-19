import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from 'react';
import type { PointerEvent } from 'react';
import { beginDrag, demoMode, desktopMode, openDashboard, setOverlayHitRegions, setTrayImage, subscribeOverlayEvent } from '../lib/api';
import { extraResetCaption, extraResetDeadline, isExtraReset } from '../lib/codexResets';
import { errorMessage, percent, quotaPace, resetLabel } from '../lib/format';
import { useCodexResets } from '../lib/useCodexResets';
import { useOverlayDetailsWindow } from '../lib/useOverlayDetailsWindow';
import { useSessionDetails } from '../lib/useSessionDetails';
import type { SessionGroup } from '../lib/useSessionDetails';
import { useSnapshot } from '../lib/useSnapshot';
import { QuotaRing } from '../components/QuotaRing';
import { QuotaBadge } from '../components/QuotaBadge';
import { SessionBadge } from '../components/SessionBadge';
import { SessionDetails } from '../components/SessionDetails';
import { renderTrayImage, trayPercent } from '../lib/trayImage';
import { displayedQuotas, FIVE_HOUR_MINUTES, providerNames, quotaReadout, quotaStatus } from '../lib/subscriptions';
import type { QuotaDisplay } from '../lib/subscriptions';
import type { OverlayTarget, Provider, SessionTarget } from '../lib/types';

const nativeInput = desktopMode && !demoMode;
const ROTATION_MS = 12_000;

export function Overlay() {
  const snapshot = useSnapshot();
  const resets = useCodexResets(snapshot.earlyWeeklyResetAt);
  const ringHost = useRef<HTMLDivElement>(null);
  const workingBadge = useRef<HTMLSpanElement>(null);
  const completedBadge = useRef<HTMLSpanElement>(null);
  const quotaBadges = useRef<HTMLDivElement>(null);
  const detailsRegion = useRef<HTMLElement>(null);
  const detailsScroll = useRef<HTMLDivElement>(null);
  const lastHitRegions = useRef('');
  const [selection, setSelection] = useState<{ provider: Provider; manual: boolean }>({ provider: 'codex', manual: false });
  const [hoveredBadge, setHoveredBadge] = useState<Provider | null>(null);
  const quotas = displayedQuotas(snapshot);
  const { showFiveHourQuota, showWeeklyQuota, fiveHourShare } = snapshot.settings;
  // 仅对双窗口应用偏好，保留订阅原始读数供轮播与托盘使用。
  function visibleQuota(quota: QuotaDisplay): QuotaDisplay {
    if (!quota.short || (showFiveHourQuota && showWeeklyQuota)) return quota;
    return { ...quota, primary: showWeeklyQuota ? quota.primary : quota.short, short: null };
  }
  const rotation = quotas.filter(quota => quota.status === 'online' && quota.primary !== null);
  const front = (selection.manual ? quotas : rotation).find(quota => quota.provider === selection.provider)
    ?? rotation[0] ?? quotas[0];
  const rotationKey = rotation.map(quota => quota.provider).join(',');
  const frontReady = rotation.includes(front);
  const canRotate = rotation.length > 1 || (rotation.length === 1 && !frontReady);
  const { primary, short } = visibleQuota(front);
  const back = quotas.filter(quota => quota.provider !== front.provider).map(visibleQuota);
  const backgroundKey = back.map(quota => quota.provider).join(',');
  const paused = back.some(quota => quota.provider === hoveredBadge);
  const isCodex = front.provider === 'codex';
  const showingCodexWeek = isCodex && primary?.windowMinutes !== FIVE_HOUR_MINUTES;
  const frontName = providerNames[front.provider];
  const trayValue = front.primary?.remainingPercent;
  const stale = front.status !== 'online';
  const syncFailed = front.status === 'offline';
  const activationWarning = showingCodexWeek && snapshot.settings.autoStartWeeklyWindow && snapshot.activation?.state === 'warning';
  const [actionError, setActionError] = useState<string | null>(null);
  const showError = (error: unknown) => setActionError(errorMessage(error));
  const { groups, hover } = useSessionDetails(snapshot.sessions, snapshot.overlayVisible, snapshot.sourceRevision);
  const wantsDetails = groups.length > 0;
  const { expanded, side, setSide } = useOverlayDetailsWindow(wantsDetails, snapshot.overlayVisible, showError);
  const panelVisible = expanded && wantsDetails;
  const [lastGroups, setLastGroups] = useState<SessionGroup[]>([]);
  const workingCount = snapshot.sessions?.working;
  const completedCount = snapshot.sessions?.unreadCompleted;
  const [now, setNow] = useState(Date.now);
  const rotate = useEffectEvent(() => {
    if (!canRotate) return;
    const index = rotation.indexOf(front);
    setSelection({ provider: rotation[(index + 1) % rotation.length].provider, manual: false });
  });
  useEffect(() => {
    if (front.provider !== selection.provider || (selection.manual && frontReady)) {
      // 当前来源失联时记住实际显示的来源，恢复同步后从下一轮重新加入。
      setSelection({ provider: front.provider, manual: false });
      return;
    }
    if (!snapshot.overlayVisible || !canRotate || paused) return;
    const clock = window.setTimeout(rotate, ROTATION_MS);
    return () => window.clearTimeout(clock);
  }, [front.provider, selection, frontReady, rotationKey, canRotate, paused, snapshot.overlayVisible]);
  function selectBadge(provider: Provider) {
    setHoveredBadge(null);
    setSelection({ provider, manual: true });
  }
  const nativeHover = useEffectEvent((target: OverlayTarget | null) => {
    // 原生区域可能先于锁定状态广播更新，直接采用命中结果。
    if (target === 'codex' || target === 'antigravity' || target === 'grok') {
      setHoveredBadge(target);
      hover(null, side === 'left');
    } else {
      setHoveredBadge(null);
      hover(target, side === 'left');
    }
  });
  const nativeScroll = useEffectEvent(({ deltaY }: { deltaY: number }) => {
    if (panelVisible && detailsScroll.current) detailsScroll.current.scrollTop += deltaY;
  });
  useEffect(() => {
    if (groups.length > 0) setLastGroups(groups);
  }, [groups]);
  useEffect(() => {
    if (!nativeInput) return;
    let active = true;
    const releases: (() => void)[] = [];
    const subscriptions = [
      subscribeOverlayEvent('overlay-details-side', side => { if (active) setSide(side); }),
      subscribeOverlayEvent('overlay-region-hover', target => { if (active) nativeHover(target); }),
      subscribeOverlayEvent('overlay-region-scroll', payload => { if (active) nativeScroll(payload); }),
      subscribeOverlayEvent('overlay-provider-select', provider => { if (active) selectBadge(provider); }),
    ];
    for (const subscription of subscriptions) {
      void subscription.then(release => {
        if (active) releases.push(release);
        else release();
      }).catch(error => { if (active) setActionError(errorMessage(error)); });
    }
    return () => { active = false; releases.forEach(release => release()); };
  }, [setSide]);
  useLayoutEffect(() => {
    if (!nativeInput) return;
    const targets: [OverlayTarget, HTMLElement | null][] = snapshot.overlayVisible ? [
      ['working', workingBadge.current],
      ['completed', completedBadge.current],
      ['details', panelVisible ? detailsRegion.current : null],
    ] : [];
    if (snapshot.overlayVisible && quotaBadges.current) {
      for (const badge of quotaBadges.current.querySelectorAll<HTMLElement>('[data-provider]')) {
        targets.push([badge.dataset.provider as Provider, badge]);
      }
    }
    const publish = () => {
      const regions = targets.flatMap(([target, element]) => {
        if (!element) return [];
        const { x, y, width, height } = element.getBoundingClientRect();
        return [{ target, x, y, width, height }];
      });
      const serialized = JSON.stringify(regions);
      if (serialized === lastHitRegions.current) return;
      lastHitRegions.current = serialized;
      void setOverlayHitRegions(regions).catch(error => {
        if (lastHitRegions.current === serialized) lastHitRegions.current = '';
        setActionError(errorMessage(error));
      });
    };
    publish();
    const observer = new ResizeObserver(publish);
    for (const [, element] of targets) if (element) observer.observe(element);
    window.addEventListener('resize', publish);
    return () => { observer.disconnect(); window.removeEventListener('resize', publish); };
  }, [snapshot.overlayVisible, side, panelVisible, workingCount, completedCount, groups, backgroundKey]);
  useEffect(() => {
    // 离线时也按真实时间更新，避免倒计时依赖额度采集成功。
    const timer = window.setInterval(() => setNow(Date.now()), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  useEffect(() => {
    const svg = ringHost.current?.querySelector<SVGSVGElement>('.quota-ring > svg');
    if (!svg) return;
    const controller = new AbortController();
    const trayName = isCodex ? 'Codex Weekly' : frontName;
    const roundedQuota = trayPercent(trayValue);
    const tooltip = roundedQuota === undefined ? `${trayName} · 等待额度数据`
      : `${trayName} · 剩余 ${roundedQuota}%${stale ? ' · 数据待更新' : ''}`;
    void renderTrayImage(svg, trayValue, stale, controller.signal).then(rgba => {
      if (!controller.signal.aborted) return setTrayImage(rgba, snapshot.historyRevision, tooltip);
    }).catch(error => {
      if (!controller.signal.aborted) setActionError(errorMessage(error));
    });
    return () => controller.abort();
  }, [trayValue, stale, syncFailed, isCodex, frontName, snapshot.historyRevision]);
  const scheduledReset = showingCodexWeek && resets.confirmedAt === null ? resets.scheduled : null;
  const extraResetAt = isExtraReset(scheduledReset) ? scheduledReset.scheduledFor : undefined;
  const pace = quotaPace(primary, now, extraResetAt);
  const ringLabel = quotas.length > 1 || short || primary?.windowMinutes === FIVE_HOUR_MINUTES ? frontName : undefined;
  const status = syncFailed ? '同步失败' : stale ? '正在连接' : (pace?.extra?.label ?? pace?.label);
  // 社区追踪到即时生效的额外重置时，优先提示它；备用重置券不影响额度窗口倒计时。
  const extraCaption = extraResetCaption(scheduledReset, now);
  const caption = extraCaption ?? resetLabel(primary?.resetsAt, 'countdown', now);
  const dragHint = snapshot.locked ? '已锁定，可从会话气泡拖动' : '拖动调整位置，双击打开面板';
  const widgetTitle = [ringLabel, front.groupName,
    short && quotaReadout(short), primary && quotaReadout(primary),
    actionError ?? front.error ?? (status ? `${dragHint} · ${status}` : dragHint)].filter(Boolean).join(' · ');
  const activationTitle = activationWarning ? ' · 已自动尝试 3 次，周额度重置时间仍在后移' : '';
  const hourlyBudget = pace?.extraHourlyBudget;
  const budgetTitle = hourlyBudget === undefined ? '' : ` · 按当前余量折算每小时可用约 ${percent(hourlyBudget)} 个百分点`;
  const title = extraCaption && scheduledReset
    ? `${widgetTitle}${activationTitle} · 额外重置（即时生效）· ${extraResetDeadline(scheduledReset)}${budgetTitle} · 数据来自 codex-resets.com`
    : widgetTitle + activationTitle;
  function startDrag(event: PointerEvent) {
    if (snapshot.locked || event.button !== 0 || event.detail > 1) return;
    void beginDrag().catch(showError);
  }
  function startBadgeDrag(event: PointerEvent) {
    event.stopPropagation();
    startDrag(event);
  }
  function hoverFromDom(target: SessionTarget | null) {
    if (!nativeInput || !snapshot.locked) hover(target, side === 'left');
  }
  function hoverBadgeFromDom(provider: Provider | null) {
    if (!nativeInput || !snapshot.locked) setHoveredBadge(provider);
  }
  return <main className={`overlay-window overlay-window--${side}`} hidden={!snapshot.overlayVisible} onContextMenu={event => event.preventDefault()}>
    <div ref={ringHost} className={`overlay-widget ${snapshot.locked ? 'is-locked' : ''}`}
      title={title}
      onPointerDown={startDrag} onDoubleClick={() => { if (!snapshot.locked) void openDashboard().catch(showError); }}>
      <QuotaRing value={primary?.remainingPercent} variant="overlay" stale={stale} syncFailed={syncFailed}
        label={ringLabel} windowMinutes={primary?.windowMinutes}
        short={short ? {
          value: short.remainingPercent, share: fiveHourShare, caption: resetLabel(short.resetsAt, 'countdown', now),
          elapsedFraction: quotaPace(short, now)?.elapsedFraction,
        } : undefined}
        caption={caption} captionTone={extraCaption ? 'extra' : 'default'} elapsedFraction={pace?.elapsedFraction}
        extraResetFraction={pace?.extra?.elapsedFraction} />
      {back.length > 0 && <div className="quota-badges" ref={quotaBadges}>
        {back.map(quota => <div className="quota-badge-row" key={quota.provider}>
          <QuotaBadge quota={quota} fiveHourShare={fiveHourShare} now={now} onPointerEnter={() => hoverBadgeFromDom(quota.provider)}
            onPointerLeave={() => hoverBadgeFromDom(null)} onClick={() => selectBadge(quota.provider)} />
          {hoveredBadge === quota.provider && <div className="quota-badge-tooltip" role="tooltip">
            <strong>{providerNames[quota.provider]}</strong>
            {quota.groupName && <span>{quota.groupName}</span>}
            {quota.short && <span>{quotaReadout(quota.short)}</span>}
            {quota.primary && <span>{quotaReadout(quota.primary)}</span>}
            {quota.status !== 'online' && <span>{quotaStatus(quota.status)}{quota.primary && ' · 上次读数'}</span>}
          </div>}
        </div>)}
      </div>}
      <SessionBadge ref={workingBadge} count={workingCount} kind="working" onPointerDown={startBadgeDrag}
        onPointerEnter={() => hoverFromDom('working')} onPointerLeave={() => hoverFromDom(null)} />
      <SessionBadge ref={completedBadge} count={completedCount} kind="completed" onPointerDown={startBadgeDrag}
        onPointerEnter={() => hoverFromDom('completed')} onPointerLeave={() => hoverFromDom(null)} />
      <div className={`overlay-status status-${front.status}`} aria-live="polite">
        <span className="status-dot" role="img" aria-label="已同步" aria-hidden={stale} />{status && <span>{status}</span>}
        {activationWarning && <span className="overlay-activation-warning">周窗口未启动</span>}
      </div>
    </div>
    {expanded && <SessionDetails groups={wantsDetails ? groups : lastGroups} visible={panelVisible} regionRef={detailsRegion} scrollRef={detailsScroll}
      onPointerEnter={() => hoverFromDom('details')} onPointerLeave={() => hoverFromDom(null)} />}
  </main>;
}

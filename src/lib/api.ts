import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type { AppSnapshot, HistoryPoint, OverlayHitRegion, OverlaySide, OverlayTarget, Provider, SessionDetail, Settings, UsageResult } from './types';

const params = new URLSearchParams(window.location.search);
export const demoMode = params.get('demo') === '1';
export const desktopMode = isTauri();
export const initialSnapshot: AppSnapshot = {
  sourceRevision: 0, historyRevision: 0, historyStart: null,
  sessions: null, sessionError: null, quota: null, status: 'connecting', error: null, locked: false, overlayVisible: true,
  activation: null, earlyWeeklyResetAt: null, codexShort: null, subscriptions: [],
  settings: { source: 'wsl', distro: '', pollIntervalSecs: 60, historyRetentionDays: null, autoStartWeeklyWindow: true,
    antigravityEnabled: false, antigravityPool: '', grokEnabled: false,
    showFiveHourQuota: true, showWeeklyQuota: true, fiveHourShare: 40 }, version: '0.1.39',
};
const now = Math.floor(Date.now() / 1000);
const demoSession = (id: string, title: string, project: string, completionId: string | null = null): SessionDetail =>
  ({ id, title, project, projectGroupKey: project, completionId, workingDirectory: null });
const workingDetails = [
  demoSession('demo-1', '核对额度采样记录', 'Codex Weekly Overlay'),
  demoSession('demo-2', '梳理异常处理流程', '应用文档'),
  demoSession('demo-3', '检查回归测试', 'Codex Weekly Overlay'),
  demoSession('demo-4', '整理发布说明', '应用文档'),
];
const unreadCompletedDetails = [
  demoSession('demo-5', '更新面板交互', 'Codex Weekly Overlay', 'turn-5'),
  demoSession('demo-6', '补充使用手册', '应用文档', 'turn-6'),
];
let demoSnapshot: AppSnapshot = {
  ...initialSnapshot, status: 'online',
  sessions: { working: workingDetails.length, unreadCompleted: unreadCompletedDetails.length, observedAt: now, workingDetails, unreadCompletedDetails },
  quota: { recordedAt: now, remainingPercent: 73, resetsAt: now + 60 * 60 * 24 * 3, windowMinutes: 10080 },
};
if (demoMode && params.get('subscriptions') === '1') {
  const weekly = demoSnapshot.quota!;
  const short = { ...weekly, remainingPercent: 61, resetsAt: now + 2 * 3600, windowMinutes: 300 };
  demoSnapshot = { ...demoSnapshot, codexShort: short, settings: { ...demoSnapshot.settings,
    antigravityEnabled: true, grokEnabled: true }, subscriptions: [
    { provider: 'antigravity', status: 'online', error: null, groups: [{ id: 'gemini', name: 'Gemini Models',
      windows: [{ ...weekly, remainingPercent: 95 }, { ...short, remainingPercent: 39 }] },
      { id: '3p', name: 'Claude and GPT models', windows: [{ ...weekly, remainingPercent: 68 }] }] },
    { provider: 'grok', status: 'online', error: null, groups: [{ id: 'weekly', name: '周额度',
      windows: [{ ...weekly, remainingPercent: 82 }] }] },
  ] };
}
const demoSubscriptions = demoSnapshot.subscriptions;
const demoListeners = new Set<(snapshot: AppSnapshot) => void>();
function publishDemo(): AppSnapshot {
  demoListeners.forEach(listener => listener(demoSnapshot));
  return demoSnapshot;
}

async function command<T>(name: string, args?: Record<string, unknown>): Promise<T> {
  if (!desktopMode) throw new Error('请在桌面应用中运行，才能连接本地 Codex 并读取额度记录。');
  return invoke<T>(name, args);
}
export async function getSnapshot(): Promise<AppSnapshot> {
  return demoMode ? demoSnapshot : command('get_snapshot');
}
export async function subscribeState(callback: (snapshot: AppSnapshot) => void): Promise<() => void> {
  if (demoMode) {
    demoListeners.add(callback);
    return () => { demoListeners.delete(callback); };
  }
  if (!desktopMode) return () => {};
  return listen<AppSnapshot>('state-changed', event => callback(event.payload));
}
/** 图表与本地数据库共用绝对秒数，切换窗口不改变同一时刻的历史读数。 */
export async function getHistory(start: number, end: number, revision: number, provider?: Exclude<Provider, 'codex'>, pool?: string): Promise<HistoryPoint[]> {
  if (!demoMode) return command('get_history', { start, end, revision, provider, pool });
  // 演示曲线按固定的 15 分钟间隔生成，平移时相邻窗口有相同的重叠部分。
  const step = 900;
  const first = now + Math.ceil((start - now) / step) * step;
  const count = Math.floor((end - first) / step) + 1;
  return Array.from({ length: count }, (_, index) => {
    const recordedAt = first + index * step;
    const week = 7 * 86400;
    const reset = demoSnapshot.quota!.resetsAt!;
    const resetsAt = reset + Math.ceil((recordedAt - reset + 1) / week) * week;
    const days = (recordedAt - resetsAt + week) / 86400;
    const daily = provider === 'grok' ? 3 : pool === 'gemini' ? 1.25 : pool ? 8 : 6.75;
    return {
      recordedAt, remainingPercent: Math.round((100 - daily * days + Math.sin(days * Math.PI * 2)) * 10) / 10,
      resetsAt, windowMinutes: 10080, segment: String(resetsAt),
    };
  });
}

/** 选区按左闭右开的 Unix 毫秒查询。演示从已提交的曲线取样，取消预览不会改变分析数据。 */
export async function getUsage(startMs: number, endMs: number, revision: number, demoHistory: HistoryPoint[], provider?: Exclude<Provider, 'codex'>, pool?: string): Promise<UsageResult> {
  if (!demoMode) return command('get_usage', { startMs, endMs, revision, provider, pool });
  // 在演示曲线上放置独立的会话活动，移动边界时同一条活动只落在一个区间里。
  const details = [...workingDetails, ...unreadCompletedDetails];
  const sessions = details.map((detail, i) => {
    const point = demoHistory[Math.floor((i + .5) * demoHistory.length / details.length)];
    const time = Math.round(point.recordedAt * 1000);
    const input = 3274 * (i + 1), output = 810 + i * 244;
    const total = input + output, agentTokens = i * 702;
    const model = i % 2 ? 'gpt-6.2-sol' : 'gpt-6.3-astra';
    const highMessages = i > 1 ? 1 : 0;
    const highTokens = highMessages * 2300;
    const mainTokens = total - agentTokens - highTokens;
    const breakdown = [
      { model, effort: 'xhigh', messages: i - highMessages, total: mainTokens, agentTokens: 0,
        estimatedQuota: .18 + i * .07, estimatedTokens: mainTokens, incomplete: false },
    ];
    if (highMessages) breakdown.push({ model, effort: 'high', messages: highMessages, total: highTokens, agentTokens: 0,
      estimatedQuota: .04, estimatedTokens: highTokens, incomplete: false });
    if (agentTokens) breakdown.push({ model: 'gpt-6.2-sol', effort: 'medium', messages: 0, total: agentTokens, agentTokens,
      estimatedQuota: .01 * i, estimatedTokens: agentTokens, incomplete: false });
    return {
      detail, createdMs: i % 2 ? time : time - 31 * 86400_000, firstMs: time, lastMs: time, messages: i,
      total, input, cached: 1900 * (i + 1), output, reasoning: 360, agentTokens,
      breakdown: pool ? [{ model: provider === 'grok' ? 'grok-4.7-build' : i % 2 ? 'gemini-4-neon-high' : 'gemini-4-hydrogen-tiered-high',
        effort: null, messages: i, total, agentTokens, estimatedQuota: null, estimatedTokens: 0, incomplete: false }] : breakdown,
    };
  }).filter(item => item.firstMs >= startMs && item.firstMs < endMs);
  let quotaUsed = null;
  for (let i = 1; i < demoHistory.length; i++) {
    const point = demoHistory[i], before = demoHistory[i - 1];
    if (point.recordedAt * 1000 < startMs || point.recordedAt * 1000 >= endMs || point.segment !== before.segment) continue;
    quotaUsed = (quotaUsed ?? 0) + Math.max(0, before.remainingPercent - point.remainingPercent);
  }
  const { source, distro } = demoSnapshot.settings;
  return {
    source: pool ? 'WSL · Ubuntu' : source === 'windows' ? 'Windows 本机' : `WSL · ${distro || 'Ubuntu'}`,
    calibration: {
      samples: 12, startMs: (now - 604800) * 1000, endMs: now * 1000,
      plans: [
        { name: 'Plus', multiplier: 1 }, { name: 'Pro 100', multiplier: 5, untilMs: Date.UTC(2026, 9, 29, 17, 5) },
        { name: 'Pro 100', multiplier: 10 },
        { name: 'Pro 200', multiplier: 20 }, { name: 'Pro 500', multiplier: 50 },
      ],
      rates: [
        { model: 'gpt-6.2-astra', input: 8, cached: .4, output: 40, coefficient: .12 },
        { model: 'gpt-6.3-astra', input: 8, cached: .4, output: 40, coefficient: .04 },
        { model: 'gpt-6.2-sol', input: 2, cached: .1, output: 10, coefficient: .1 },
        { model: 'gpt-6.1-sol', input: 2, cached: .1, output: 10, coefficient: .1 },
        { model: 'gpt-6.1-terra', input: 1, cached: .05, output: 5, coefficient: .1 },
      ],
    },
    sessions, unknown: [], unassignedTokens: 0, incomplete: false, quotaUsed, quotaPartial: quotaUsed === null,
  };
}
export async function updateSettings(settings: Settings): Promise<AppSnapshot> {
  if (!demoMode) return command('update_settings', { settings });
  const source = demoSnapshot.settings;
  const changed = settings.source !== source.source || (settings.source === 'wsl' && settings.distro !== source.distro);
  demoSnapshot = { ...demoSnapshot, settings,
    subscriptions: demoSubscriptions.filter(item => item.provider === 'antigravity' ? settings.antigravityEnabled : settings.grokEnabled),
    sourceRevision: demoSnapshot.sourceRevision + Number(changed),
    historyRevision: demoSnapshot.historyRevision + Number(changed || source.historyRetentionDays !== settings.historyRetentionDays),
  };
  return publishDemo();
}
export async function refresh(): Promise<void> {
  if (!demoMode) return command('refresh');
  demoSnapshot = { ...demoSnapshot, quota: { ...demoSnapshot.quota!, recordedAt: Math.floor(Date.now() / 1000) } };
  publishDemo();
}
export async function setLocked(locked: boolean): Promise<AppSnapshot> {
  if (!demoMode) return command('set_locked', { locked });
  demoSnapshot = { ...demoSnapshot, locked };
  return publishDemo();
}
export async function setOverlayVisible(visible: boolean): Promise<AppSnapshot> {
  if (!demoMode) return command('set_overlay_visible', { visible });
  demoSnapshot = { ...demoSnapshot, overlayVisible: visible };
  return publishDemo();
}
export async function listDistros(): Promise<string[]> {
  return demoMode ? ['Ubuntu', 'Debian'] : command('list_distros');
}
export async function beginDrag(): Promise<void> {
  if (!demoMode) return command('begin_drag');
}
export async function openDashboard(): Promise<void> {
  if (!demoMode) return command('open_dashboard');
}
/** 桌面应用没有可用的窗口打开处理器，外部链接交给系统默认浏览器。 */
export async function openExternal(url: string): Promise<void> {
  if (demoMode || !desktopMode) { window.open(url, '_blank', 'noopener'); return; }
  await command('open_external', { url });
}
export async function setOverlayDetails(expanded: boolean): Promise<OverlaySide> {
  return demoMode || !desktopMode ? 'right' : command('set_overlay_details', { expanded });
}
export async function setOverlayHitRegions(regions: OverlayHitRegion[]): Promise<void> {
  await command('set_overlay_hit_regions', { regions });
}

type OverlayEvents = {
  'overlay-details-side': OverlaySide;
  'overlay-region-hover': OverlayTarget | null;
  'overlay-region-scroll': { deltaY: number };
  'overlay-provider-select': Provider;
};
export function subscribeOverlayEvent<K extends keyof OverlayEvents>(name: K, callback: (payload: OverlayEvents[K]) => void) {
  return listen<OverlayEvents[K]>(name, event => callback(event.payload));
}

/** 浏览器与演示模式只做离屏验证，不向桌面托盘写入。 */
export async function setTrayImage(rgba: Uint8ClampedArray, revision: number, tooltip: string): Promise<void> {
  if (demoMode || !desktopMode) return;
  await command('set_tray_image', { rgba: Array.from(rgba), revision, tooltip });
}

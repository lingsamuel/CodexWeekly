import { dateTime, percent } from './format';
import type { AppSnapshot, Provider, QuotaGroup, QuotaSample } from './types';

export const FIVE_HOUR_MINUTES = 300;
export const WEEK_MINUTES = 10_080;
export const providerNames: Record<Provider, string> = {
  codex: 'Codex',
  antigravity: 'Antigravity',
  grok: 'Grok',
};

export interface QuotaDisplay {
  provider: Provider;
  primary: QuotaSample | null;
  short: QuotaSample | null;
  groupName: string | null;
  status: AppSnapshot['status'];
  error: string | null;
}

export function selectedQuotaGroup(groups: QuotaGroup[], preference = ''): QuotaGroup | undefined {
  return groups.find(group => preference && group.id === preference)
    ?? groups.find(group => group.id === 'gemini')
    ?? groups[0];
}

/** 历史仅记录主周期，短窗独立显示，不接续周或月趋势。 */
export function primaryQuota(group: QuotaGroup) {
  return group.windows.find(window => window.windowMinutes === WEEK_MINUTES)
    ?? group.windows.find(window => window.windowMinutes !== FIVE_HOUR_MINUTES);
}

export function displayedQuotas(snapshot: AppSnapshot): QuotaDisplay[] {
  return [{
    provider: 'codex',
    primary: snapshot.quota ?? snapshot.codexShort ?? null,
    short: snapshot.quota ? snapshot.codexShort ?? null : null,
    groupName: null,
    status: snapshot.status,
    error: snapshot.error,
  }, ...(snapshot.subscriptions ?? []).map(({ provider, groups, status, error }) => {
    const selected = selectedQuotaGroup(groups, provider === 'antigravity' ? snapshot.settings.antigravityPool : undefined);
    const windows = selected?.windows ?? [];
    const primary = (selected && primaryQuota(selected)) ?? windows[0] ?? null;
    const short = primary?.windowMinutes === WEEK_MINUTES
      ? windows.find(window => window.windowMinutes === FIVE_HOUR_MINUTES) ?? null
      : null;
    return { provider, primary, short, groupName: selected?.name ?? null, status, error };
  })];
}

/** 单窗口始终占整圈。双窗口以 12 点和 6 点为中心，扣除两处间隙再分配弧长。 */
export function quotaArc(top: boolean, fiveHourShare: number | undefined, gap: number) {
  const sweep = fiveHourShare === undefined ? 360 : (360 - 2 * gap) * (top ? fiveHourShare : 100 - fiveHourShare) / 100;
  const start = fiveHourShare === undefined ? 0 : (top ? 0 : 180) - sweep / 2;
  // 每段可见弧归一为 100，百分比和时间指针都沿顺时针方向增长。
  return { pathLength: 360 * 100 / sweep, angleAt: (fraction: number) => start + fraction * sweep };
}

export function quotaStatus(status: AppSnapshot['status']) {
  return status === 'online' ? '已同步' : status === 'offline' ? '同步失败' : '正在连接';
}

export function quotaReadout(sample: QuotaSample): string {
  const window = sample.windowMinutes === FIVE_HOUR_MINUTES ? '5 小时'
    : sample.windowMinutes === WEEK_MINUTES ? '7 天' : '月额度';
  const reset = sample.resetsAt == null ? '等待重置时间' : `${dateTime(sample.resetsAt, true)} 重置`;
  return `${window} ${percent(sample.remainingPercent)}% · ${reset}`;
}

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

export function displayedQuotas(snapshot: AppSnapshot): QuotaDisplay[] {
  return [{
    provider: 'codex',
    primary: snapshot.quota,
    short: snapshot.codexShort ?? null,
    groupName: null,
    status: snapshot.status,
    error: snapshot.error,
  }, ...(snapshot.subscriptions ?? []).map(({ provider, groups, status, error }) => {
    const selected = selectedQuotaGroup(groups, provider === 'antigravity' ? snapshot.settings.antigravityPool : undefined);
    const windows = selected?.windows ?? [];
    const primary = windows.find(window => window.windowMinutes === WEEK_MINUTES)
      ?? windows.find(window => window.windowMinutes !== FIVE_HOUR_MINUTES)
      ?? windows[0] ?? null;
    const short = primary?.windowMinutes === WEEK_MINUTES
      ? windows.find(window => window.windowMinutes === FIVE_HOUR_MINUTES) ?? null
      : null;
    return { provider, primary, short, groupName: selected?.name ?? null, status, error };
  })];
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

import type { QuotaSample } from './types';

export function percent(value: number | undefined): string {
  return value === undefined || !Number.isFinite(value) ? '—' : new Intl.NumberFormat('en-US', { maximumFractionDigits: 1 }).format(value);
}
export function dateTime(seconds: number | null | undefined, includeDate = false, precision: 'minute' | 'second' | 'millisecond' = 'minute'): string {
  if (seconds == null || !Number.isFinite(seconds)) return '等待首次同步';
  return new Intl.DateTimeFormat('zh-CN', {
    ...(includeDate ? { month: '2-digit', day: '2-digit' } as const : {}),
    year: includeDate && new Date(seconds * 1000).getFullYear() !== new Date().getFullYear() ? 'numeric' : undefined,
    hour: '2-digit', minute: '2-digit', hour12: false,
    second: precision === 'minute' ? undefined : '2-digit',
    fractionalSecondDigits: precision === 'millisecond' ? 3 : undefined,
  }).format(new Date(seconds * 1000));
}

function resetRemainingMs(seconds: number | null | undefined, now: number) {
  return seconds == null || !Number.isFinite(seconds) ? undefined : seconds * 1000 - now;
}

/** 普通与额外重置共用。调用方先处理到期状态，最后六小时按完整分钟显示。 */
export function countdownText(remainingMs: number): string {
  const hours = Math.floor(remainingMs / 3600_000);
  if (remainingMs <= 6 * 3600_000) {
    const minutes = Math.floor(remainingMs / 60_000);
    if (minutes < 1) return '不到1分钟';
    return hours === 0 ? `${minutes}分钟` : `${hours}时${minutes % 60}分`;
  }
  if (hours < 24) return `${hours}小时`;
  const days = Math.floor(hours / 24);
  const rest = hours % 24;
  return rest === 0 ? `${days}天` : `${days}天${rest}小时`;
}

/** 日期和倒计时共用服务时间和到期规则，到时等待服务确认。 */
export function resetLabel(seconds: number | null | undefined, format: 'date' | 'countdown' = 'date', now = Date.now()): string {
  const remainingMs = resetRemainingMs(seconds, now);
  if (remainingMs === undefined) return '等待服务返回';
  if (remainingMs <= 0) return '等待新的额度窗口';
  if (format === 'countdown') return `${countdownText(remainingMs)}后重置`;
  return dateTime(seconds, true);
}

interface WindowPace {
  elapsedFraction: number;
  label: string;
}

interface QuotaPace extends Partial<WindowPace> {
  extra?: WindowPace;
  extraHourlyBudget?: number;
}

/** 以同一额度窗口起点判断正常与提前重置时的消耗节奏。 */
export function quotaPace(quota: QuotaSample | null, now: number, extraResetAt?: number | null): QuotaPace | undefined {
  if (!quota) return;
  const remainingMs = resetRemainingMs(quota.resetsAt, now);
  const extraRemainingMs = resetRemainingMs(extraResetAt, now);
  const endsEarly = extraRemainingMs !== undefined && extraRemainingMs > 0
    && (remainingMs === undefined || extraRemainingMs < remainingMs);
  const windowMs = quota.windowMinutes * 60_000;
  if (remainingMs === undefined || remainingMs <= 0 || windowMs <= 0) {
    return endsEarly ? { extraHourlyBudget: quota.remainingPercent * 3600_000 / extraRemainingMs } : undefined;
  }

  const elapsedMs = Math.max(0, windowMs - remainingMs);
  // 两种节奏共用周窗口起点，提前重置只缩短可用额度的总时长。
  const extra = endsEarly && remainingMs <= windowMs
    ? paceForWindow(quota.remainingPercent, elapsedMs, elapsedMs + extraRemainingMs) : undefined;
  return { ...paceForWindow(quota.remainingPercent, elapsedMs, windowMs), extra };
}

function paceForWindow(remainingPercent: number, elapsedMs: number, windowMs: number): WindowPace {
  const difference = remainingPercent - (windowMs - elapsedMs) * 100 / windowMs;
  // 额度和时间占比各自换算时可能产生浮点误差，保留平稳区间的端点。
  const tolerance = 5 + 100 * Number.EPSILON;
  const label = difference < -tolerance ? '用量稍快' : difference > tolerance ? '用量稍慢' : '用量平稳';
  return { elapsedFraction: elapsedMs / windowMs, label };
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : typeof error === 'string' ? error : '连接遇到问题，请稍后重试。';
}

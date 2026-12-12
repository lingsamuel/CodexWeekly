import { countdownText, dateTime } from './format.ts';

/** 站点把 `banked` 称为备用重置券，`regular` 是立即生效的常规重置。 */
export type ResetType = 'regular' | 'banked';

/** 站点公告过、但尚未观察到执行证据的重置。 */
export interface ScheduledReset {
  id: string;
  type: ResetType;
  /** 社区预估时刻（Unix 秒）。站点无法确定时为 null，不代表没有安排。 */
  scheduledFor: number | null;
  announcedAt: number;
  text: string;
  sourceUrl: string | null;
}

const apiStatusUrl = 'https://codex-resets.com/api/v1/status';

/** 请求地址带时间戳，避开 CDN 对固定地址的长缓存。 */
export function statusRequestUrl(now: number): string {
  return `${apiStatusUrl}?ts=${now}`;
}

function timestamp(value: unknown): number | null {
  if (typeof value !== 'string') return null;
  const milliseconds = Date.parse(value);
  return Number.isFinite(milliseconds) ? Math.floor(milliseconds / 1000) : null;
}

/**
 * 解析 `/api/v1/status` 响应中的已安排重置。
 * 结构合法但没有安排时返回 null；结构非法时抛出，调用方据此保留上一次成功结果。
 */
export function parseScheduledReset(payload: unknown): ScheduledReset | null {
  const data = (payload as { data?: unknown } | null)?.data;
  if (!data || typeof data !== 'object') throw new Error('Codex Resets 响应缺少数据。');
  const raw = (data as { scheduled_reset?: unknown }).scheduled_reset;
  if (raw === null || raw === undefined) return null;
  if (typeof raw !== 'object') throw new Error('Codex Resets 已安排重置格式不正确。');
  const fields = raw as Record<string, unknown>;
  const type = fields.reset_type;
  if (type !== 'regular' && type !== 'banked') throw new Error('Codex Resets 重置类型无法识别。');
  if (typeof fields.id !== 'string' || !fields.id) throw new Error('Codex Resets 已安排重置缺少标识。');
  const announcedAt = timestamp(fields.announced_at);
  if (announcedAt === null) throw new Error('Codex Resets 公告时间无法识别。');
  const scheduledFor = fields.scheduled_for == null ? null : timestamp(fields.scheduled_for);
  if (fields.scheduled_for != null && scheduledFor === null) throw new Error('Codex Resets 预期时间无法识别。');
  const source = fields.source as { url?: unknown } | null;
  return {
    id: fields.id,
    type,
    scheduledFor,
    announcedAt,
    text: typeof fields.text === 'string' ? fields.text : '',
    sourceUrl: typeof source?.url === 'string' ? source.url : null,
  };
}

export function resetTypeLabel(type: ResetType): string {
  return type === 'regular' ? '即时生效' : '备用重置券';
}

/** 只把即时生效的重置视为额外重置；备用重置券不覆盖当前额度窗口的倒计时。 */
export function isExtraReset(reset: ScheduledReset | null | undefined): reset is ScheduledReset {
  return reset?.type === 'regular';
}

/** 仅用公告发布后本账号实际提前恢复的周窗口确认这条即时重置。 */
export function confirmedExtraResetAt(reset: ScheduledReset | null, earlyWeeklyResetAt: number | null): number | null {
  return isExtraReset(reset) && earlyWeeklyResetAt != null && earlyWeeklyResetAt >= reset.announcedAt
    ? earlyWeeklyResetAt : null;
}

/** 预期时刻按本地时区显示；站点没有给出时刻时不换算、不猜测。 */
export function scheduledTimeLabel(reset: ScheduledReset, now: number): string {
  if (reset.scheduledFor === null) return '时间待公布';
  return reset.scheduledFor * 1000 <= now ? '等待生效' : dateTime(reset.scheduledFor, true);
}

/** 悬停提示展示站点预估的本地时刻，实际重置可能更晚。 */
export function extraResetDeadline(reset: ScheduledReset): string {
  return reset.scheduledFor === null ? '时间待公布' : `预计 ${dateTime(reset.scheduledFor, true)}`;
}

/** 已安排即时重置时替换圆环倒计时，并保持倒计时形态便于一眼判断还剩多久。 */
export function extraResetCaption(reset: ScheduledReset | null | undefined, now: number): string | undefined {
  if (!isExtraReset(reset)) return undefined;
  if (reset.scheduledFor === null) return '额外重置时间待公布';
  const remainingMs = reset.scheduledFor * 1000 - now;
  // 与额度窗口倒计时共用同一换算，保持样式一致。
  return remainingMs <= 0 ? '等待额外重置生效' : `${countdownText(remainingMs)}后额外重置`;
}

/** 演示模式固定展示一条已安排的即时重置，不发外部请求。 */
export function demoScheduledReset(): ScheduledReset {
  const now = Math.floor(Date.now() / 1000);
  return {
    id: 'demo-regular',
    type: 'regular',
    scheduledFor: now + 26 * 3600,
    announcedAt: now - 2 * 3600,
    text: 'Took a while longer to propagate, but all done. Tomorrow, we reset again. Will just say that it will by by EOD and not a specific time to give a little more flexibility.',
    sourceUrl: 'https://x.com/thsottiaux',
  };
}

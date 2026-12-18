import type { HistoryPoint } from './types.ts';

/** 覆盖全部历史及常用预设，按整天向外对齐。设置期限比预设短时以期限为准。 */
export function historySpanHours(now: number, earliest: number | null, days: number | null) {
  const recorded = Math.ceil((now - (earliest ?? now)) / 86400);
  return Math.min(days ?? Infinity, Math.max(30, recorded)) * 24;
}
export type WindowPart = 'start' | 'move' | 'end';

/** 秒级查询范围。截止时间为空时跟随最新，历史窗口仅在超出保留期时向前移动。 */
export function historyWindow(hours: number, until: number | null, now: number, historyHours: number) {
  hours = Math.min(hours, historyHours);
  const end = Math.min(now, Math.max(now - (historyHours - hours) * 3600, until ?? now));
  return { start: end - hours * 3600, end };
}

/** 拖动和键盘共用边界规则，平移保持宽度，缩放固定另一端，最短一小时。 */
export function adjustHistoryWindow(range: ReturnType<typeof historyWindow>, part: WindowPart, deltaHours: number, now: number, historyHours: number) {
  const { start, end } = range;
  const hours = (end - start) / 3600;
  if (part === 'move') return historyWindow(hours, end + deltaHours * 3600, now, historyHours);
  const left = part === 'start';
  const first = now - historyHours * 3600;
  const seconds = Math.max(1, hours + (left ? -deltaHours : deltaHours)) * 3600;
  const limit = left ? end - first : now - start;
  if (seconds >= limit) {
    // 刷新后边界可能偏移几分钟。拉到尽头时贴齐边界，另一端随整小时宽度对齐。
    const span = Math.round(limit / 3600) * 3600;
    return left ? { start: first, end: first + span } : { start: now - span, end: now };
  }
  return left ? { start: end - seconds, end } : { start, end: start + seconds };
}

/** 首次浏览时展开真实采样跨度，手动选择后保持指定宽度。 */
export function historyDomain(points: HistoryPoint[], hours: number, now: number, autoFit = true) {
  if (!autoFit || points.length === 0) return historyWindow(hours, null, now, hours);
  const first = points.reduce((time, point) => Math.min(time, point.recordedAt), Infinity);
  const end = points.reduce((time, point) => Math.max(time, point.recordedAt), now);
  return { start: Math.min(end - 120, Math.max(end - hours * 3600, first)), end };
}

/** 展示按时间连续拟合，采集分段不再拆开曲线和面积。 */
export function orderedHistory(points: HistoryPoint[]): HistoryPoint[] {
  return points.filter(point =>
    Number.isFinite(point.recordedAt) && Number.isFinite(point.remainingPercent)
    && point.remainingPercent >= 0 && point.remainingPercent <= 100,
  ).sort((a, b) => a.recordedAt - b.recordedAt);
}

/** 在按时间升序排列的历史中找截至指定时刻的最后一条读数，首条之前返回 -1。 */
export function historyIndexAt(points: HistoryPoint[], time: number): number {
  let low = 0;
  let high = points.length;
  // 找到第一条更晚的记录，使余量恰好从变化时刻起生效。
  while (low < high) {
    const mid = Math.floor((low + high) / 2);
    if (points[mid].recordedAt <= time) low = mid + 1;
    else high = mid;
  }
  return low - 1;
}

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { adjustHistoryWindow, historyDomain, historyIndexAt, historySpanHours, historyWindow, orderedHistory } from './history.ts';
import type { HistoryPoint } from './types.ts';
const point = (recordedAt: number, remainingPercent = 73, segment = 'a'): HistoryPoint => ({ recordedAt, remainingPercent, segment, resetsAt: null, windowMinutes: 10080 });

test('空历史不生成假点', () => assert.deepEqual(orderedHistory([]), []));
test('时间乱序时依时间排列，且不修改原数组', () => {
  const points = [point(120), point(60)];
  assert.deepEqual(orderedHistory(points).map(p => p.recordedAt), [60, 120]);
  assert.equal(points[0].recordedAt, 120);
});
test('采集分段和额度变化不拆开展示数据', () => assert.deepEqual(orderedHistory([point(0, 20), point(60, 100, 'b')]).map(p => p.recordedAt), [0, 60]));
test('采样间隔不丢弃中间点', () => assert.equal(orderedHistory([point(0), point(60), point(600)]).length, 3));
test('悬停沿用上一条余量，消耗和重置都在新读数出现时才生效', () => {
  const points = [point(3600, 90), point(23400, 89), point(25200, 100, 'b')];
  const remaining = (time: number) => points[historyIndexAt(points, time)]?.remainingPercent;
  assert.equal(remaining(3599), undefined);
  assert.equal(remaining(3600), 90);
  assert.equal(remaining(23399), 90);
  assert.equal(remaining(23400), 89);
  assert.equal(remaining(25199), 89);
  assert.equal(remaining(25200), 100);
});
test('非法时间与额度不进入图表', () => {
  const points = orderedHistory([point(NaN), point(0, Infinity), point(1, -1), point(2, 101), point(3, 0)]);
  assert.deepEqual(points.map(p => p.remainingPercent), [0]);
});

test('少量历史按真实记录范围展开，不压缩到整天横轴的末端', () => {
  assert.deepEqual(historyDomain([point(99400), point(99940)], 24, 100000), { start: 99400, end: 100000 });
});
test('单点保留最少两分钟横轴跨度', () => {
  assert.deepEqual(historyDomain([point(99990)], 24, 100000), { start: 99880, end: 100000 });
});
test('空数据仍使用所选时间范围', () => {
  assert.deepEqual(historyDomain([], 24, 100000), { start: 13600, end: 100000 });
});
test('实际横轴不超出所选历史范围', () => {
  assert.deepEqual(historyDomain([point(1), point(99940)], 24, 100000), { start: 13600, end: 100000 });
});

test('截图中的多段平台与单点按时间进入同一条曲线', () => {
  const points = [point(0, 65, 'a'), point(180, 65, 'a'), point(240, 65, 'b'), point(300, 65, 'b'), point(360, 64, 'c'), point(420, 64, 'd'), point(540, 64, 'd'), point(600, 62, 'e'), point(900, 60, 'e')];
  const ordered = orderedHistory(points);
  assert.deepEqual(ordered.map(p => p.recordedAt), [0, 180, 240, 300, 360, 420, 540, 600, 900]);
  assert.equal(ordered.length, points.length);
  assert.equal(ordered[2], points[2]);
});

const now = 1_800_000_123;
const day = 86400;
const span = 90 * 24;

test('保留期限可短于预设，不限时可浏览跨年记录', () => {
  assert.equal(historySpanHours(now, null, null), 30 * 24);
  const all = historySpanHours(now, now - 400 * day - 1, null);
  assert.equal(all, 401 * 24);
  assert.equal(adjustHistoryWindow(historyWindow(24, null, now, all), 'move', -all, now, all).start, now - 401 * day);
  const limited = historySpanHours(now, now - 400 * day, 2);
  assert.equal(limited, 48);
  assert.deepEqual(historyWindow(720, now - day * 100, now, limited), { start: now - 2 * day, end: now });
});
test('3 天窗口向左平移 5 天，保持 72 小时，普通刷新只推动最新窗口', () => {
  const latest = historyWindow(72, null, now, span);
  const earlier = adjustHistoryWindow(latest, 'move', -120, now, span);
  assert.deepEqual(earlier, { start: now - 8 * day, end: now - 5 * day });
  assert.deepEqual(historyWindow(72, earlier.end, now + 61, span), earlier);
  assert.deepEqual(historyWindow(72, null, now + 61, span), { start: latest.start + 61, end: latest.end + 61 });
});

test('拖动两端仅改变对应边界，保留期设为 90 天，最少 1 小时', () => {
  const range = historyWindow(72, now - 5 * day, now, span);
  assert.deepEqual(adjustHistoryWindow(range, 'start', 100, now, span), { start: range.end - 3600, end: range.end });
  assert.deepEqual(adjustHistoryWindow(range, 'end', -100, now, span), { start: range.start, end: range.start + 3600 });
  const expanded = adjustHistoryWindow(range, 'end', 500, now, span);
  assert.deepEqual(expanded, { start: range.start, end: now });
  assert.deepEqual(adjustHistoryWindow(expanded, 'start', -3000, now, span), { start: now - 90 * day, end: now });
});

test('平移到保留期边界仍保持宽度，边界随时间前进', () => {
  const range = historyWindow(72, null, now, span);
  const first = adjustHistoryWindow(range, 'move', -2400, now, span);
  assert.deepEqual(first, { start: now - 90 * day, end: now - 87 * day });
  assert.deepEqual(adjustHistoryWindow(first, 'move', 2400, now, span), range);
  assert.deepEqual(historyWindow(72, first.end, now + 61, span), { start: first.start + 61, end: first.end + 61 });
});

test('刷新后时钟有分钟偏差，缩放至两端仍能贴边并保留整小时宽度', () => {
  const range = historyWindow(72, now - 5 * day, now, span);
  const later = now + 61;
  assert.deepEqual(adjustHistoryWindow(range, 'end', 2160, later, span), historyWindow(8 * 24, null, later, span));
  assert.deepEqual(adjustHistoryWindow(range, 'start', -2160, later, span), { start: later - 90 * day, end: later - 5 * day });
  assert.deepEqual(adjustHistoryWindow(range, 'end', 0, later, span), range);
});

test('指定窗口不按当前采样的跨度收缩，首尾裁切点仍能悬停', () => {
  const range = historyWindow(72, now - 5 * day, now, span);
  const points = [point(range.start + 100, 60), point(range.start + 500, 50)];
  assert.deepEqual(historyDomain(points, 72, range.end, false), range);
  const plateau = [range.start, range.end].map(at => ({ ...point(at, 80), clipped: true }));
  assert.equal(plateau[historyIndexAt(plateau, range.start + 200)].remainingPercent, 80);
});

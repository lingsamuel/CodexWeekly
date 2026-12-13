import { test } from 'node:test';
import assert from 'node:assert/strict';
import { dateTime, quotaPace, resetLabel } from './format.ts';

const now = 1_800_000_000_000;
const resetAfter = (seconds: number) => now / 1000 + seconds;

test('超过六小时的重置倒计时仍按完整小时拆为天和小时', () => {
  assert.equal(resetLabel(resetAfter(2 * 86400 + 3 * 3600 + 3599), 'countdown', now), '2天3小时后重置');
  assert.equal(resetLabel(resetAfter(86400), 'countdown', now), '1天后重置');
  assert.equal(resetLabel(resetAfter(23 * 3600), 'countdown', now), '23小时后重置');
  assert.equal(resetLabel(resetAfter(6 * 3600 + 1), 'countdown', now), '6小时后重置');
});

test('六小时内的重置倒计时按完整分钟显示，最后一分钟不提前报到期', () => {
  const resetsAt = resetAfter(6 * 3600);
  assert.equal(resetLabel(resetsAt, 'countdown', now), '6时0分后重置');
  assert.equal(resetLabel(resetsAt, 'countdown', now + 60_000), '5时59分后重置');
  assert.equal(resetLabel(resetAfter(3600 + 5 * 60 + 59), 'countdown', now), '1时5分后重置');
  assert.equal(resetLabel(resetAfter(3599), 'countdown', now), '59分钟后重置');
  assert.equal(resetLabel(resetAfter(60), 'countdown', now), '1分钟后重置');
  assert.equal(resetLabel(resetAfter(59), 'countdown', now), '不到1分钟后重置');
});

test('重置倒计时随当前时间减少，到期后等待服务确认', () => {
  const resetsAt = resetAfter(86400 + 3600);
  assert.equal(resetLabel(resetsAt, 'countdown', now + 3600_000), '1天后重置');
  assert.equal(resetLabel(resetsAt, 'countdown', resetsAt * 1000), '等待新的额度窗口');
  assert.equal(resetLabel(resetsAt, 'countdown', resetsAt * 1000 + 1), '等待新的额度窗口');
});

test('缺失重置时间时保留等待提示', () => {
  assert.equal(resetLabel(null, 'countdown', now), '等待服务返回');
  assert.equal(resetLabel(undefined, 'countdown', now), '等待服务返回');
});

test('默认重置标签继续显示主面板的日期和时间', () => {
  assert.equal(resetLabel(resetAfter(86400), 'date', now), dateTime(resetAfter(86400), true));
});

test('用量平稳包含与剩余时间占比相差正负五个百分点的边界', () => {
  const sample = { recordedAt: now / 1000, windowMinutes: 10080, resetsAt: resetAfter(7 * 86400 * .7) };
  for (const [remainingPercent, label] of [
    [64.9, '用量稍快'], [65, '用量平稳'], [70, '用量平稳'], [75, '用量平稳'], [75.1, '用量稍慢'],
  ] as const) {
    assert.equal(quotaPace({ ...sample, remainingPercent }, now)?.label, label);
  }
});

test('已用额度换算产生的浮点误差不影响平稳边界', () => {
  for (const [seconds, nowOffset, usedPercent] of [[121565, 200, 84.9], [91930, 400, 79.8]]) {
    const sample = { recordedAt: now / 1000, windowMinutes: 10080, resetsAt: resetAfter(seconds), remainingPercent: 100 - usedPercent };
    assert.equal(quotaPace(sample, now + nowOffset)?.label, '用量平稳');
  }
});

test('均匀用量指针按已过时间移动，窗口到期后等待有效重置时间', () => {
  const sample = { recordedAt: now / 1000, remainingPercent: 70, windowMinutes: 10080, resetsAt: resetAfter(7 * 86400) };
  assert.equal(quotaPace(sample, now)?.elapsedFraction, 0);
  assert.equal(quotaPace(sample, now + 86400_000)?.elapsedFraction, 1 / 7);
  assert.equal(quotaPace(sample, now + 7 * 86400_000), undefined);
  assert.equal(quotaPace({ ...sample, resetsAt: null }, now), undefined);
  assert.equal(quotaPace(null, now), undefined);
});

test('提前重置的节奏与周节奏共用起点，各自按剩余周期移动和判断用量', () => {
  const day = 86400;
  const sample = { recordedAt: now / 1000, remainingPercent: 50, windowMinutes: 10080, resetsAt: resetAfter(5 * day) };
  const extraReset = resetAfter(day);
  const pace = quotaPace(sample, now, extraReset);
  assert.equal(pace?.elapsedFraction, 2 / 7);
  assert.equal(pace?.label, '用量稍快');
  assert.deepEqual(pace?.extra, { elapsedFraction: 2 / 3, label: '用量稍慢' });
  assert.equal(quotaPace(sample, now + day * 1000 / 2, extraReset)?.extra?.elapsedFraction, 5 / 6);
  assert.equal(quotaPace(sample, (sample.resetsAt - 7 * day) * 1000, extraReset)?.extra?.elapsedFraction, 0);
  assert.equal(quotaPace(sample, now + day * 1000, extraReset)?.extra, undefined);
  assert.equal(quotaPace(sample, now, sample.resetsAt)?.extra, undefined);
  assert.equal(quotaPace(sample, now, sample.resetsAt + 1)?.extra, undefined);
});

test('缺少周窗口时间时从余量和额外重置倒计时换算每小时额度', () => {
  const sample = { recordedAt: now / 1000, remainingPercent: 48, windowMinutes: 10080, resetsAt: null };
  const extraReset = resetAfter(24 * 3600);
  assert.deepEqual(quotaPace(sample, now, extraReset), { extraHourlyBudget: 2 });
  assert.deepEqual(quotaPace(sample, now + 12 * 3600_000, extraReset), { extraHourlyBudget: 4 });
  assert.equal(quotaPace(sample, extraReset * 1000, extraReset), undefined);
});

test('同一秒内的两个选区边界能按本地毫秒区分', () => {
  const point = new Date(2026, 11, 14, 12, 0, 9, 123).getTime() / 1000;
  assert.match(dateTime(point, true, 'millisecond'), /12:00:09\.123$/);
  assert.match(dateTime(point + .4, true, 'millisecond'), /12:00:09\.523$/);
});

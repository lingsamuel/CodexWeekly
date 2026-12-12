import { test } from 'node:test';
import assert from 'node:assert/strict';
import { dateTime } from './format.ts';
import {
  confirmedExtraResetAt,
  extraResetCaption,
  extraResetDeadline,
  isExtraReset,
  parseScheduledReset,
  resetTypeLabel,
  scheduledTimeLabel,
  statusRequestUrl,
} from './codexResets.ts';
import type { ScheduledReset } from './codexResets.ts';

const now = 1_800_000_000_000;
const later = Math.floor(now / 1000) + 14 * 3600;
const payload = (scheduled: unknown) => ({
  data: { latest_reset: null, scheduled_reset: scheduled, active_watch: null, stats: {} },
  meta: { api_version: 'v1', generated_at: new Date(now).toISOString() },
});
const reset = (overrides: Partial<ScheduledReset> = {}): ScheduledReset => ({
  id: '2127987172976529572',
  type: 'regular',
  scheduledFor: later,
  announcedAt: Math.floor(now / 1000),
  text: 'Tomorrow, we reset again.',
  sourceUrl: 'https://x.com/thsottiaux/status/2127987172976529572',
  ...overrides,
});

test('解析已安排的即时重置并按 UTC 转成本地时刻', () => {
  const parsed = parseScheduledReset(payload({
    id: '2127987172976529572',
    status: 'scheduled',
    reset_type: 'regular',
    announced_at: '2026-12-02T04:44:12.000Z',
    scheduled_for: '2026-12-03T08:00:00.000Z',
    text: 'Tomorrow, we reset again.',
    source: { type: 'x_post', author: 'thsottiaux', url: 'https://x.com/thsottiaux/status/2127987172976529572' },
  }));
  assert.deepEqual(parsed, {
    id: '2127987172976529572',
    type: 'regular',
    scheduledFor: Date.parse('2026-12-03T08:00:00.000Z') / 1000,
    announcedAt: Date.parse('2026-12-02T04:44:12.000Z') / 1000,
    text: 'Tomorrow, we reset again.',
    sourceUrl: 'https://x.com/thsottiaux/status/2127987172976529572',
  });
});

test('未安排重置时返回空，缺失来源链接不影响解析', () => {
  assert.equal(parseScheduledReset(payload(null)), null);
  assert.equal(parseScheduledReset(payload(undefined)), null);
  const parsed = parseScheduledReset(payload({
    id: 'observed-1', status: 'scheduled', reset_type: 'banked',
    announced_at: '2026-11-26T07:26:16.000Z', scheduled_for: null, text: 'Banked reset is online',
    source: { type: 'observed' },
  }));
  assert.equal(parsed?.type, 'banked');
  assert.equal(parsed?.scheduledFor, null);
  assert.equal(parsed?.sourceUrl, null);
});

test('响应结构异常时抛出，交给调用方保留上一次结果', () => {
  assert.throws(() => parseScheduledReset({}));
  assert.throws(() => parseScheduledReset({ data: { scheduled_reset: { reset_type: 'regular' } } }));
  assert.throws(() => parseScheduledReset(payload({ id: 'x', reset_type: 'weekly', announced_at: '2026-12-02T04:44:12.000Z', scheduled_for: null, text: '', source: {} })));
  assert.throws(() => parseScheduledReset(payload({ id: 'x', reset_type: 'regular', announced_at: 'not-a-date', scheduled_for: null, text: '', source: {} })));
  assert.throws(() => parseScheduledReset(payload({ id: 'x', reset_type: 'regular', announced_at: '2026-12-02T04:44:12.000Z', scheduled_for: 'not-a-date', text: '', source: {} })));
});

test('只有即时生效的重置覆盖倒计时，备用重置券不覆盖', () => {
  assert.equal(isExtraReset(reset()), true);
  assert.equal(isExtraReset(reset({ type: 'banked' })), false);
  assert.equal(isExtraReset(null), false);
  assert.equal(resetTypeLabel('regular'), '即时生效');
  assert.equal(resetTypeLabel('banked'), '备用重置券');
  assert.equal(extraResetCaption(reset(), now), '14小时后额外重置');
  assert.equal(extraResetCaption(reset({ scheduledFor: Math.floor(now / 1000) + 2 * 86400 + 3 * 3600 + 3599 }), now), '2天3小时后额外重置');
  assert.equal(extraResetCaption(reset({ scheduledFor: Math.floor(now / 1000) + 2 * 86400 }), now), '2天后额外重置');
  assert.equal(extraResetCaption(reset({ type: 'banked' }), now), undefined);
  assert.equal(extraResetCaption(null, now), undefined);
});

test('额外重置按分钟倒计时，预估时间到了仍保留等待提示', () => {
  const scheduled = reset({ scheduledFor: now / 1000 + 2 * 3600 + 15 * 60 });
  const due = scheduled.scheduledFor! * 1000;
  assert.equal(extraResetCaption(scheduled, now), '2时15分后额外重置');
  assert.equal(extraResetCaption(scheduled, due - 60_000), '1分钟后额外重置');
  assert.equal(extraResetCaption(scheduled, due - 1), '不到1分钟后额外重置');
  assert.equal(extraResetCaption(scheduled, due), '等待额外重置生效');
});

test('预期时刻缺失或已过时给出等待提示，不自行推算执行', () => {
  assert.equal(scheduledTimeLabel(reset({ scheduledFor: null }), now), '时间待公布');
  assert.equal(scheduledTimeLabel(reset({ scheduledFor: Math.floor(now / 1000) }), now), '等待生效');
  assert.equal(scheduledTimeLabel(reset({ scheduledFor: later }), now), dateTime(later, true));
  assert.equal(extraResetCaption(reset({ scheduledFor: null }), now), '额外重置时间待公布');
  assert.equal(extraResetCaption(reset({ scheduledFor: Math.floor(now / 1000) - 1 }), now), '等待额外重置生效');
  assert.equal(extraResetDeadline(reset()), `预计 ${dateTime(later, true)}`);
  assert.equal(extraResetDeadline(reset({ scheduledFor: null })), '时间待公布');
});

test('实际重置可以早于或晚于预估时间，旧周期不能消除新公告或备用券', () => {
  const scheduled = reset();
  assert.equal(confirmedExtraResetAt(scheduled, null), null);
  assert.equal(confirmedExtraResetAt(scheduled, scheduled.announcedAt - 1), null);
  assert.equal(confirmedExtraResetAt(scheduled, later - 60), later - 60);
  assert.equal(confirmedExtraResetAt(scheduled, later + 60), later + 60);
  assert.equal(confirmedExtraResetAt(reset({ scheduledFor: null }), later), later);
  assert.equal(confirmedExtraResetAt(reset({ type: 'banked' }), later), null);
  assert.equal(confirmedExtraResetAt(null, later), null);
});

test('请求地址携带时间戳以避开 CDN 长缓存', () => {
  assert.equal(statusRequestUrl(1234), 'https://codex-resets.com/api/v1/status?ts=1234');
});

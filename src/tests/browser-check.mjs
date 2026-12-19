import { chromium } from '@playwright/test';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { existsSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createServer } from 'node:http';
import { fileURLToPath } from 'node:url';

// 仅运行 Linux headless；不连接 Windows CDP，也不产生系统输入。
const cached = path.join(os.homedir(), '.cache/ms-playwright/chromium-1148/chrome-linux/chrome');
const executablePath = process.env.CHROMIUM_EXECUTABLE ?? (existsSync(cached) ? cached : undefined);
const output = process.env.BROWSER_CHECK_OUTPUT ?? fileURLToPath(new URL('../../artifacts/browser-check/', import.meta.url));
await fs.mkdir(output, { recursive: true });

async function verifySessionDetails(browser) {
  const page = await browser.newPage({ viewport: { width: 176, height: 176 } });
  await page.exposeBinding('__resizeOverlay', async ({ page }, expanded) => {
    await page.setViewportSize({ width: expanded ? 464 : 176, height: 176 });
  });
  const detail = (id, title, project = null, workingDirectory = null, completionId = null, groupKey = null) =>
    ({ id, title, project, workingDirectory, completionId,
      projectGroupKey: groupKey ?? (project ? `project:${project}` : workingDirectory ? `directory:${workingDirectory}` : null) });
  const longTitle = '确认所有会话状态变更后更新部署交接记录'.repeat(8);
  const working = [detail('w0', '同步部署状态', 'Codex'), detail('w1', null, null, 'work\\overlay'),
    detail('long', longTitle, 'Codex'),
    detail('same-1', '检查前端配置', '同名项目', null, null, 'project:frontend'),
    detail('same-2', '检查后端配置', '同名项目', null, null, 'project:backend'),
    ...Array.from({ length: 5 }, (_, index) => detail(`extra-${index}`, `编写文档 ${index}`, '文档'))];
  const completed = [detail('c0', '检查旧日志', '运维', null, 'turn-0')];
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.addInitScript(({ working, completed }) => {
    const listeners = new Map();
    const callbacks = new Map();
    let callbackId = 0;
    let snapshot = {
      sourceRevision: 1, historyRevision: 1, earlyWeeklyResetAt: null,
      sessions: { working: working.length, unreadCompleted: completed.length, workingDetails: working, unreadCompletedDetails: completed, observedAt: 1 },
      sessionError: null, quota: null, status: 'online', error: null, locked: false, overlayVisible: true,
      settings: { source: 'wsl', distro: '', pollIntervalSecs: 60, autoStartWeeklyWindow: true,
        showFiveHourQuota: true, showWeeklyQuota: true, fiveHourShare: 40 },
      activation: null, version: 'test',
    };
    const calls = [];
    const historyRequests = [];
    const usageRequests = [];
    const emit = (event, payload) => {
      for (const id of listeners.get(event) ?? []) callbacks.get(id)?.({ event, id, payload });
    };
    window.isTauri = true;
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
    window.__TAURI_INTERNALS__ = {
      transformCallback(callback) { callbacks.set(++callbackId, callback); return callbackId; },
      async invoke(command, args) {
        if (command === 'plugin:event|listen') {
          if (!listeners.has(args.event)) listeners.set(args.event, new Set());
          listeners.get(args.event).add(args.handler);
          return args.handler;
        }
        if (command === 'plugin:event|unlisten') {
          listeners.get(args.event)?.delete(args.eventId);
          callbacks.delete(args.eventId);
          return;
        }
        calls.push({ command, args });
        if (command === 'get_snapshot') return snapshot;
        if (command === 'list_distros') return [];
        if (command === 'get_history') return new Promise((resolve, reject) => { historyRequests.push({ ...args, resolve, reject }); });
        if (command === 'get_usage') return new Promise((resolve, reject) => { usageRequests.push({ args, resolve, reject }); });
        if (command === 'update_settings') {
          snapshot = { ...snapshot, settings: args.settings, sourceRevision: 2, historyRevision: snapshot.historyRevision + 1, quota: null, sessions: null, status: 'connecting' };
          emit('state-changed', snapshot);
          return snapshot;
        }
        if (command === 'set_overlay_details') {
          await window.__resizeOverlay(args.expanded);
          return 'right';
        }
      },
    };
    // 松手时旧预览可以还在读，按起点区分同一账号下需要逆序完成的两个请求。
    const matchesHistory = (request, revision, start) => request.revision === revision && (start === undefined || request.start === start);
    window.__sessionFixture = {
      calls, emit, usageRequests,
      hasPendingHistory: (revision, start) => historyRequests.some(request => matchesHistory(request, revision, start)),
      completeHistory(revision, points, start) {
        for (let i = historyRequests.length - 1; i >= 0; i--) {
          if (!matchesHistory(historyRequests[i], revision, start)) continue;
          const request = historyRequests.splice(i, 1)[0];
          if (typeof points === 'string') request.reject(points);
          else request.resolve(points);
        }
      },
      publish({ working, completed, sessions, settings, ...state }) {
        const current = snapshot.sessions;
        snapshot = {
          ...snapshot, ...state, settings: { ...snapshot.settings, ...settings },
          sessions: sessions === null ? null : {
            working: working?.length ?? current?.working ?? 0,
            unreadCompleted: completed === undefined ? current?.unreadCompleted ?? null : completed?.length ?? null,
            workingDetails: working ?? current?.workingDetails ?? [],
            unreadCompletedDetails: completed === undefined ? current?.unreadCompletedDetails ?? null : completed,
            observedAt: (current?.observedAt ?? 0) + 1,
          },
        };
        emit('state-changed', snapshot);
      },
    };
  }, { working, completed });
  const publish = state => page.evaluate(state => window.__sessionFixture.publish(state), state);
  const emit = (name, payload) => page.evaluate(([name, payload]) => window.__sessionFixture.emit(name, payload), [name, payload]);
  const panel = page.getByRole('region', { name: '会话详情' });
  const badge = kind => page.getByRole('img', { name: kind === 'working' ? /正在工作中/ : /回执未读/ });
  const regions = () => page.evaluate(() => window.__sessionFixture.calls.findLast(call => call.command === 'set_overlay_hit_regions')?.args.regions);
  const clockStart = new Date('2026-11-14T00:00:00Z');
  await page.clock.install({ time: clockStart });
  await page.clock.pauseAt(new Date(clockStart.getTime() + 1000));
  // 社区重置数据固定用本地响应替换，回归不依赖真实网络。
  let scheduledReset = null;
  let resetFailure = false;
  await page.route('https://codex-resets.com/**', route => resetFailure
    ? route.fulfill({ status: 503, contentType: 'application/json', body: '{}' })
    : route.fulfill({
      status: 200,
      contentType: 'application/json',
      body: JSON.stringify({
        data: { latest_reset: null, scheduled_reset: scheduledReset, active_watch: null, stats: {} },
        meta: { api_version: 'v1', generated_at: clockStart.toISOString() },
      }),
    }));
  await page.goto('http://127.0.0.1:1420/?view=overlay');
  await badge('working').waitFor();
  assert.equal(await panel.count(), 0, '首个快照只建立基准');
  assert.deepEqual((await regions())?.map(region => region.target), ['working', 'completed']);

  const paceQuota = { recordedAt: clockStart.getTime() / 1000, remainingPercent: 70, resetsAt: clockStart.getTime() / 1000 + 6 * 86400, windowMinutes: 10080 };
  const paceStatus = page.locator('.overlay-status');
  const pointer = page.locator('.ring-pace-pointer');
  const ringStop = page.locator('.ring-value-gradient stop').first();
  await publish({ quota: paceQuota });
  await paceStatus.getByText('用量稍快', { exact: true }).waitFor({ timeout: 2000 });
  await publish({ activation: { state: 'warning' } });
  const overlayWarning = paceStatus.getByText('周窗口未启动');
  await overlayWarning.waitFor();
  assert.ok((await overlayWarning.boundingBox()).x + (await overlayWarning.boundingBox()).width < 176);
  await publish({ activation: { state: 'ready' } });
  await overlayWarning.waitFor({ state: 'detached' });
  assert.equal(await page.locator('.ring-day-tick').count(), 7);
  const rotation = Number((await pointer.getAttribute('transform')).match(/rotate\(([^ ]+)/)[1]);
  assert.ok(Math.abs(rotation - 360 / 7) < .01);
  const onlineRingColor = await ringStop.evaluate(stop => getComputedStyle(stop).stopColor);
  await page.screenshot({ path: path.join(output, 'overlay-quota-pace.png'), omitBackground: true });
  await verifySplitRing(page, publish, paceQuota);
  await publish({ status: 'offline' });
  await paceStatus.getByText('同步失败', { exact: true }).waitFor();
  const failedRingColor = await ringStop.evaluate(stop => getComputedStyle(stop).stopColor);
  const [red, green, blue] = failedRingColor.match(/\d+/g).map(Number);
  assert.ok(red > green && red > blue, '同步失败时，实际余量弧使用红色渐变');
  await page.screenshot({ path: path.join(output, 'overlay-quota-sync-failed.png'), omitBackground: true });
  await publish({ status: 'online', quota: { ...paceQuota, remainingPercent: 85 } });
  await paceStatus.getByText('用量平稳', { exact: true }).waitFor();
  assert.equal(await ringStop.evaluate(stop => getComputedStyle(stop).stopColor), onlineRingColor);
  await publish({ status: 'offline', quota: null });
  await paceStatus.getByText('同步失败', { exact: true }).waitFor();
  await pointer.waitFor({ state: 'detached' });
  assert.equal(await page.locator('.ring-value').count(), 0);
  await publish({ status: 'online' });
  await paceStatus.locator('span:not(.status-dot)').waitFor({ state: 'detached' });
  assert.equal(await paceStatus.textContent(), '');

  const caption = page.locator('.ring-caption');
  const extraPointer = page.locator('.ring-extra-reset-pointer');
  await publish({ status: 'online', quota: paceQuota });
  assert.match(await caption.textContent(), /^(\d+天)?\d+小时后重置$/, '没有已安排重置时显示额度窗口倒计时');
  assert.equal(await extraPointer.count(), 0);
  const scheduled = {
    id: 'scheduled-1', status: 'scheduled', reset_type: 'regular',
    announced_at: '2026-11-13T20:00:00.000Z', scheduled_for: '2026-11-14T08:00:00.000Z',
    text: 'Tomorrow, we reset again by EOD.',
    source: { type: 'x_post', author: 'thsottiaux', url: 'https://x.com/thsottiaux/status/1' },
  };
  scheduledReset = scheduled;
  await page.clock.fastForward(600_000);
  await page.waitForFunction(() => document.querySelector('.ring-caption')?.classList.contains('ring-caption--extra'));
  const extraTransform = await extraPointer.getAttribute('transform');
  const extraRotation = Number(extraTransform.match(/rotate\(([^ ]+)/)[1]);
  const hoursIntoWeek = 24 + (await page.evaluate(() => Date.now()) - clockStart.getTime()) / 3600_000;
  assert.ok(Math.abs(extraRotation - hoursIntoWeek * 360 / (24 + 8)) < .01, '琥珀色指针按提前重置后的窗口推进');
  await paceStatus.getByText('用量稍慢', { exact: true }).waitFor();
  const paceTransform = await pointer.getAttribute('transform');
  assert.match(await caption.textContent(), /^(\d+天)?\d+小时后额外重置$/, '覆盖时保持倒计时形态');
  assert.notEqual(await caption.evaluate(element => getComputedStyle(element).backgroundColor), 'rgba(0, 0, 0, 0)', '额外重置使用独立底色');
  assert.ok((await caption.boundingBox()).width < 150, '覆盖文案不超出悬浮窗');
  const extraTitle = await page.locator('.overlay-widget').getAttribute('title');
  assert.match(extraTitle, /预计 \d{2}\/\d{2} \d{2}:\d{2}/, '悬停提示说明时间是社区预估');
  assert.match(extraTitle, /数据来自 codex-resets\.com/);
  await page.screenshot({ path: path.join(output, 'overlay-extra-reset.png'), omitBackground: true });
  const extraText = await caption.textContent();
  resetFailure = true;
  const failedResponse = page.waitForResponse(response => response.url().includes('codex-resets.com'));
  await page.clock.fastForward(600_000);
  await failedResponse;
  await page.waitForTimeout(150);
  assert.equal(await caption.textContent(), extraText, '读取失败时保留上一次成功的额外重置提示');
  assert.ok((await caption.getAttribute('class')).includes('ring-caption--extra'));
  const movedExtraRotation = Number((await extraPointer.getAttribute('transform')).match(/rotate\(([^ ]+)/)[1]);
  assert.ok(Math.abs(movedExtraRotation - extraRotation - (10 / 60) * 360 / (24 + 8)) < .01, '读取失败时琥珀色指针沿用公告时间并继续移动');
  assert.notEqual(await pointer.getAttribute('transform'), paceTransform, '绿色指针继续随当前时间移动');
  await publish({ quota: { ...paceQuota, resetsAt: null } });
  await extraPointer.waitFor({ state: 'detached' });
  assert.match(await page.locator('.overlay-widget').getAttribute('title'), /每小时可用约 9\.1 个百分点/);
  await publish({ quota: paceQuota });
  await extraPointer.waitFor();
  resetFailure = false;
  scheduledReset = { ...scheduled, scheduled_for: null };
  await page.clock.fastForward(600_000);
  await page.getByText('额外重置时间待公布', { exact: true }).waitFor();
  assert.equal(await extraPointer.count(), 0);
  const pendingWidth = (await caption.boundingBox()).width;
  const delayed = { ...scheduled, scheduled_for: '2026-11-14T00:38:00.000Z' };
  scheduledReset = delayed;
  await page.clock.fastForward(600_000);
  await page.getByText('等待额外重置生效', { exact: true }).waitFor();
  assert.equal(await extraPointer.count(), 0);
  assert.equal(await paceStatus.textContent(), '用量稍快', '预估时间已过时恢复正常周节奏');
  assert.equal(await page.locator('.ring-number').textContent(), '70%', '预估时间已过不改变实际额度');
  assert.ok(pendingWidth < 150 && (await caption.boundingBox()).width < 150, '缺失时间与等待生效也不超出悬浮窗');
  await page.screenshot({ path: path.join(output, 'overlay-extra-reset-waiting.png'), omitBackground: true });

  // 社区安排仍在。当前账号的重置证据应立即生效，切换账号后不能沿用。
  const recordedAt = await page.evaluate(() => Math.floor(Date.now() / 1000));
  const earlyWeeklyResetAt = recordedAt - 31;
  const restored = { ...paceQuota, recordedAt, remainingPercent: 100, resetsAt: earlyWeeklyResetAt + 7 * 86400 };
  await publish({ quota: restored, earlyWeeklyResetAt });
  await page.getByText('6天23小时后重置', { exact: true }).waitFor();
  assert.equal(await page.locator('.ring-number').textContent(), '100%');
  assert.doesNotMatch(await page.locator('.overlay-widget').getAttribute('title'), /codex-resets/);
  await page.screenshot({ path: path.join(output, 'overlay-extra-reset-confirmed.png'), omitBackground: true });
  await page.clock.fastForward(600_000);
  await publish({ quota: { ...restored, recordedAt: recordedAt + 600, remainingPercent: 97 } });
  await page.getByRole('img', { name: 'Weekly 剩余 97%' }).waitFor();
  assert.equal(await caption.textContent(), '6天23小时后重置');
  await publish({ quota: paceQuota, earlyWeeklyResetAt: null, historyRevision: 2 });
  await page.getByText('等待额外重置生效', { exact: true }).waitFor();
  scheduledReset = { ...scheduled, reset_type: 'banked' };
  await page.clock.fastForward(600_000);
  await page.waitForFunction(() => !document.querySelector('.ring-caption')?.classList.contains('ring-caption--extra'));
  assert.match(await caption.textContent(), /^(\d+天)?\d+小时后重置$/, '备用重置券不覆盖额度窗口倒计时');
  assert.equal(await extraPointer.count(), 0);
  assert.doesNotMatch(await page.locator('.overlay-widget').getAttribute('title'), /codex-resets/);

  await badge('working').hover({ force: true });
  await panel.getByText('同步部署状态').waitFor({ timeout: 2000 });
  assert.equal(page.viewportSize().width, 464);
  const codexProject = panel.getByRole('region', { name: 'Codex', exact: true });
  assert.equal(await panel.getByRole('heading', { name: 'Codex', exact: true }).count(), 1);
  assert.equal(await codexProject.getByRole('listitem').count(), 2);
  assert.equal(await panel.getByRole('heading', { name: '同名项目', exact: true }).count(), 2);
  assert.equal(await panel.getByText('未命名会话', { exact: true }).count(), 1);
  assert.equal(await panel.getByText('工作目录 · work\\overlay', { exact: true }).count(), 1);
  assert.ok((await panel.getByText(longTitle, { exact: true }).boundingBox()).height > 15);
  await panel.hover({ force: true });
  await page.clock.fastForward(500);
  assert.equal(await panel.count(), 1, '从气泡移入详情后保持展开');
  await emit('overlay-details-side', 'left');
  await page.waitForFunction(() => document.querySelector('.overlay-widget').getBoundingClientRect().x === 292);
  assert.ok((await panel.boundingBox()).x < (await badge('working').boundingBox()).x);
  await panel.hover({ force: true });
  await page.mouse.move(0, 0);
  await page.clock.fastForward(500);
  assert.equal(await panel.count(), 1, '左侧列表留出跨越圆环的时间');
  await panel.hover({ force: true });
  await emit('overlay-details-side', 'right');
  await page.waitForFunction(() => document.querySelector('.overlay-widget').getBoundingClientRect().x === 4);
  await panel.hover({ force: true });
  await page.mouse.move(0, 0);
  await page.clock.fastForward(260);
  await panel.waitFor({ state: 'hidden' });
  assert.equal(page.viewportSize().width, 464, '退场动画结束后才还原原生窗口尺寸');
  await page.clock.fastForward(500);
  await page.waitForFunction(() => window.innerWidth === 176);
  assert.deepEqual((await regions())?.map(region => region.target), ['working', 'completed']);

  for (const kind of ['working', 'completed']) {
    const box = await badge(kind).boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.up();
  }
  const mouseActions = await page.evaluate(() => window.__sessionFixture.calls.filter(
    call => ['begin_drag', 'open_dashboard'].includes(call.command)).map(call => call.command));
  assert.deepEqual(mouseActions, ['begin_drag', 'begin_drag']);
  await page.mouse.move(0, 0);
  await page.clock.fastForward(500);
  await page.clock.fastForward(500);

  await emit('overlay-region-hover', 'completed');
  await publish({ locked: true });
  await panel.getByText('检查旧日志').waitFor();
  assert.equal(await panel.getByText('同步部署状态').count(), 0);
  await emit('overlay-region-hover', null);
  await page.clock.fastForward(500);
  await page.clock.fastForward(500);
  await panel.waitFor({ state: 'hidden' });
  assert.equal(await badge('completed').textContent(), '1', '悬停和收起只改变详情显示');

  const replacement = [detail('w2', '验证新会话', 'Codex'), ...working.slice(1)];
  await publish({ working: replacement, completed: [detail('c0', '检查完成回执', 'Codex', null, 'turn-1')] });
  await panel.getByText('验证新会话').waitFor();
  assert.equal(await codexProject.getByText('检查完成回执').count(), 1, '同一项目中的两种状态共用一组');
  assert.ok((await regions())?.some(region => region.target === 'details'));
  await emit('overlay-region-scroll', { deltaY: 150 });
  assert.ok(await panel.evaluate(element => [...element.querySelectorAll('*')].some(child => child.scrollTop > 0)));
  await page.clock.fastForward(7900);
  await publish({ completed: [detail('c0', '检查第二个回执', '运维', null, 'turn-2')] });
  await panel.getByText('检查第二个回执').waitFor();
  await page.clock.fastForward(7900);
  assert.equal(await panel.count(), 1, '新增条目重新开始 8 秒计时');
  await emit('overlay-region-hover', 'details');
  await page.clock.fastForward(200);
  assert.equal(await panel.getByText('检查第二个回执').count(), 1, '计时结束后悬停仍保留详情');
  await emit('overlay-region-hover', null);
  await page.clock.fastForward(500);
  await panel.waitFor({ state: 'hidden' });
  await page.clock.fastForward(500);

  await publish({ working, overlayVisible: false });
  await badge('working').waitFor({ state: 'hidden' });
  assert.deepEqual(await regions(), []);
  await publish({ overlayVisible: true });
  await badge('working').waitFor();
  assert.equal(await panel.count(), 0, '隐藏期间的新增不会在再次显示时弹出');
  await publish({ working: replacement });
  await panel.getByText('验证新会话').waitFor();
  await page.clock.fastForward(7999);
  assert.equal(await panel.count(), 1);
  await page.clock.fastForward(1);
  await panel.waitFor({ state: 'hidden' });
  await page.clock.fastForward(500);
  await page.waitForFunction(() => window.innerWidth === 176);

  await publish({ working: replacement.slice(0, 1) });
  await emit('overlay-region-hover', 'working');
  await panel.getByText('验证新会话').waitFor();
  const priorRegion = (await regions()).find(region => region.target === 'details');
  await emit('overlay-region-hover', 'completed');
  await panel.getByText('检查第二个回执').waitFor();
  const nextRegion = (await regions()).find(region => region.target === 'details');
  assert.equal(nextRegion.height, priorRegion.height);
  assert.ok(nextRegion.y > priorRegion.y, '列表等高时，锁定模式仍同步切换气泡造成的位置变化');

  await emit('overlay-region-hover', null);
  await page.clock.fastForward(500);
  await page.clock.fastForward(500);
  await publish({ sessions: null });
  await badge('working').waitFor({ state: 'hidden' });
  await publish({ working: replacement.slice(0, 1), completed: [detail('c0', '检查第二个回执', '运维', null, 'turn-2')] });
  await badge('working').waitFor();
  assert.equal(await panel.count(), 0, '恢复连接后，同一批会话不会再次弹出');
  await publish({ sessions: null, sourceRevision: 2, settings: { source: 'windows', distro: '', pollIntervalSecs: 60, autoStartWeeklyWindow: true } });
  await badge('working').waitFor({ state: 'hidden' });
  await publish({ working, completed });
  await badge('working').waitFor();
  assert.equal(await panel.count(), 0, '切换到 Windows 后，现有会话只建立新基准');

  await publish({ working: replacement });
  await panel.getByText('验证新会话').waitFor();
  await emit('overlay-region-hover', 'details');
  await publish({ completed: [detail('c0', '悬停时新增回执', '运维', null, 'turn-3')] });
  await panel.getByText('悬停时新增回执').waitFor();
  await page.clock.fastForward(8100);
  assert.equal(await panel.getByText('验证新会话').count(), 1);
  assert.equal(await panel.getByText('悬停时新增回执').count(), 1, '悬停过程中新增的分类在计时结束后仍保持展开');

  const antigravity = {
    provider: 'antigravity', groups: [{ id: 'gemini', name: 'Gemini Models', windows: [paceQuota] }],
    status: 'offline', error: '连接失败',
  };
  await emit('overlay-region-hover', null);
  const quotaBadge = page.locator('.quota-badge--antigravity');
  const badgePointers = quotaBadge.locator('.quota-badge-pointer');
  const short = { ...paceQuota, windowMinutes: 300, resetsAt: paceQuota.recordedAt };
  await publish({ subscriptions: [{ ...antigravity, groups: [{ ...antigravity.groups[0], windows: [short, paceQuota] }] }] });
  await badgePointers.waitFor();
  assert.equal(await quotaBadge.locator('.quota-badge-track').count(), 2);
  assert.equal(await quotaBadge.locator('g').first().locator('.quota-badge-pointer').count(), 0, '离线时短窗过期只隐藏上弧指针');
  await publish({ subscriptions: [{ ...antigravity, groups: [{ ...antigravity.groups[0], windows: [{ ...paceQuota, resetsAt: null }] }] }] });
  await badgePointers.waitFor({ state: 'detached' });
  assert.equal(await quotaBadge.locator('.quota-badge-value').count(), 1, '缺少重置时间仍保留额度弧');
  await publish({ subscriptions: [antigravity] });
  await badgePointers.waitFor();
  assert.ok((await regions()).some(region => region.target === 'antigravity'));
  await emit('overlay-region-hover', 'antigravity');
  await page.getByRole('tooltip').getByText('同步失败 · 上次读数').waitFor();
  await emit('overlay-region-hover', null);
  await page.getByRole('tooltip').waitFor({ state: 'detached' });

  const grok = {
    provider: 'grok', groups: [{ id: 'plan', name: '周额度', windows: [paceQuota] }],
    status: 'online', error: null,
  };
  const front = page.locator('.overlay-widget .ring-eyebrow');
  await page.clock.fastForward(12_100);
  assert.equal(await front.textContent(), 'Codex', '有离线缓存的订阅仍留在后台');
  await publish({ subscriptions: [antigravity, { ...grok, status: 'connecting' }] });
  await page.locator('.quota-badge--grok').waitFor();
  await page.clock.fastForward(12_100);
  assert.equal(await front.textContent(), 'Codex', '连接中的订阅还未加入轮播');
  await publish({ subscriptions: [antigravity, grok] });
  await page.locator('.quota-badge--grok.quota-badge--online').waitFor();
  await page.clock.fastForward(12_100);
  await page.getByRole('img', { name: 'Grok 剩余 70%' }).waitFor();

  await publish({ subscriptions: [antigravity, { ...grok, status: 'offline' }] });
  await page.getByRole('img', { name: 'Codex 剩余 70%' }).waitFor();
  await publish({ status: 'offline' });
  await paceStatus.getByText('同步失败', { exact: true }).waitFor();
  await page.clock.fastForward(25_000);
  assert.equal(await front.textContent(), 'Codex', '全部失联时显示 Codex 缓存');
  await publish({ status: 'online', subscriptions: [antigravity, grok] });
  await page.locator('.quota-badge--grok.quota-badge--online').waitFor();
  assert.equal(await front.textContent(), 'Codex', '恢复的来源从下一轮重新加入');
  await page.clock.fastForward(12_100);
  await page.getByRole('img', { name: 'Grok 剩余 70%' }).waitFor();
  await emit('overlay-provider-select', 'antigravity');
  await page.getByRole('img', { name: 'Antigravity 剩余 70%' }).waitFor();
  await paceStatus.getByText('同步失败', { exact: true }).waitFor();
  await page.clock.fastForward(12_100);
  await page.getByRole('img', { name: 'Codex 剩余 70%' }).waitFor();
  await publish({ subscriptions: [] });

  scheduledReset = delayed;
  await page.setViewportSize({ width: 1040, height: 760 });
  await page.goto('http://127.0.0.1:1420/');
  const source = page.getByLabel('Codex 来源');
  await source.waitFor();
  const autoStart = page.getByRole('checkbox', { name: '重置后自动启动周额度窗口' });
  assert.equal(await autoStart.isChecked(), true);
  await publish({ activation: { state: 'warning' } });
  const dashboardWarning = page.getByRole('alert').filter({ hasText: '已自动尝试 3 次' });
  await dashboardWarning.waitFor();
  await publish({ activation: { state: 'ready' } });
  await dashboardWarning.waitFor({ state: 'detached' });
  const quota = { recordedAt: Math.floor(clockStart.getTime() / 1000), remainingPercent: 73, resetsAt: null, windowMinutes: 10080 };
  const points = [{ ...quota, recordedAt: quota.recordedAt - 60, segment: 'test' }, { ...quota, segment: 'test' }];
  const waitHistory = (revision, start) => page.waitForFunction(([revision, start]) =>
    window.__sessionFixture.hasPendingHistory(revision, start), [revision, start], { polling: 50 });
  const completeHistory = (revision, data = points, start) => page.evaluate(([revision, points, start]) =>
    window.__sessionFixture.completeHistory(revision, points, start), [revision, data, start]);
  await publish({ quota, historyStart: quota.recordedAt - 89.5 * 86400 });
  await waitHistory(1);
  await completeHistory(1);
  const chart = page.getByRole('img', { name: /最近 24 小时/ });
  await chart.waitFor();
  const finishAfterSwitch = await verifyUsageSelection(page, chart, working, quota, publish, waitHistory, completeHistory);
  await publish({ quota: { ...quota, recordedAt: quota.recordedAt + 1 } });
  await waitHistory(2);

  await source.selectOption('windows');
  await autoStart.uncheck();
  const shortToggle = page.getByRole('checkbox', { name: '5 小时' });
  const weekToggle = page.getByRole('checkbox', { name: '7 天' });
  const slider = page.getByRole('slider', { name: '5 小时占比' });
  assert.ok(await shortToggle.isChecked() && await weekToggle.isChecked());
  assert.equal(await slider.inputValue(), '40');
  await shortToggle.uncheck();
  assert.ok(await weekToggle.isDisabled() && await slider.isDisabled());
  await shortToggle.check();
  await slider.press('End');
  assert.equal(await slider.inputValue(), '80');
  await slider.press('Home');
  assert.equal(await slider.inputValue(), '20');
  await slider.press('ArrowRight');
  await weekToggle.uncheck();
  assert.ok(await shortToggle.isDisabled() && await slider.isDisabled());
  await page.getByRole('button', { name: '保存设置' }).click();
  await chart.waitFor({ state: 'hidden' });
  await completeHistory(2);
  assert.equal(await chart.count(), 0, '切换后不显示旧请求返回的历史');
  // 给拖动期间推进的动画帧预留整秒，同时保留非零毫秒以验证最新端的用量范围。
  await page.clock.fastForward(1100 - await page.evaluate(() => Date.now() % 1000));
  await publish({ quota, historyRevision: 3, status: 'online' });
  await waitHistory(3);
  await completeHistory(3);
  await chart.waitFor();
  await finishAfterSwitch();
  assert.equal(await page.getByRole('region', { name: '选区用量' }).count(), 0, '实际来源变化后不恢复旧选区');
  const saved = await page.evaluate(() => window.__sessionFixture.calls.find(call => call.command === 'update_settings'));
  assert.equal(saved.args.settings.source, 'windows', '没有 WSL 发行版时也可以保存 Windows 本机来源');
  assert.equal(saved.args.settings.autoStartWeeklyWindow, false);
  assert.equal(saved.args.settings.showFiveHourQuota, true);
  assert.equal(saved.args.settings.showWeeklyQuota, false);
  assert.equal(saved.args.settings.fiveHourShare, 21);
  await verifyHistoryWindow(page, quota, publish, waitHistory, completeHistory);
  await verifyAntigravityHistory(page, quota, publish, waitHistory, completeHistory);
  await verifyGrokHistory(page, quota, publish, waitHistory, completeHistory);

  const resetPanel = page.getByRole('region', { name: '社区追踪的额外重置' });
  await resetPanel.getByText('等待生效', { exact: true }).waitFor();
  await publish({ quota: restored, earlyWeeklyResetAt });
  await resetPanel.getByText('本账号已重置', { exact: true }).waitFor();
  assert.equal(await resetPanel.getByText('等待生效', { exact: true }).count(), 0);
  assert.equal(await resetPanel.getByText('新窗口起点').count(), 1);
  await resetPanel.screenshot({ path: path.join(output, 'dashboard-extra-reset-confirmed.png') });

  const retention = page.getByLabel('历史保留期限');
  assert.equal(await retention.inputValue(), 'unlimited');
  await retention.selectOption('limited');
  const days = page.getByRole('spinbutton', { name: /保留天数/ });
  await days.fill('0');
  assert.equal(await days.evaluate(input => input.validity.valid), false);
  await days.fill('2');
  await page.getByRole('alert').filter({ hasText: /清理所有提供商 2 天前.*无法恢复/ }).waitFor();
  await page.locator('.settings-panel').screenshot({ path: path.join(output, 'retention.png') });
  await page.getByRole('button', { name: '保存设置' }).click();
  await page.getByRole('group', { name: '浏览最近 2 天' }).waitFor();
  assert.equal(await page.getByRole('button', { name: '3 天', exact: true }).count(), 0);
  assert.equal(await page.evaluate(() => window.__sessionFixture.calls.findLast(c => c.command === 'update_settings').args.settings.historyRetentionDays), 2);
  await retention.selectOption('unlimited');
  await page.getByRole('button', { name: '保存设置' }).click();
  await days.waitFor({ state: 'detached' });
  assert.equal(await page.evaluate(() => window.__sessionFixture.calls.findLast(c => c.command === 'update_settings').args.settings.historyRetentionDays), null);
  assert.deepEqual(errors, []);
  await page.close();
}

const groupValues = row => row.locator('.usage-title > *, :scope > :not(.usage-title, .usage-estimate), .usage-estimate > *').allTextContents();

// 使用网格线的实际跨度定位，保留按下状态，以便在松手前测试预览、刷新与取消。
async function dragChart(page, chart, from, to) {
  await chart.scrollIntoViewIfNeeded();
  const plot = await chart.locator('line').first().boundingBox();
  const move = fraction => page.mouse.move(plot.x + plot.width * fraction, plot.y + 40);
  await move(from);
  await page.mouse.down();
  await move(to);
}

async function verifyAntigravityHistory(page, quota, publish, waitHistory, completeHistory) {
  const panel = page.locator('.trend-panel');
  const chart = panel.locator('.history-chart');
  const usage = panel.getByRole('region', { name: '选区用量' });
  const codex = panel.getByRole('tab', { name: 'Codex' });
  const agy = panel.getByRole('tab', { name: 'AGY' });
  const select = panel.getByLabel('趋势模型组');
  const last = name => page.evaluate(name => window.__sessionFixture.calls.findLast(c => c.command === name)?.args, name);
  const now = await page.evaluate(() => Math.floor(Date.now() / 1000));
  const groups = ['gemini', '3p'].map((id, i) => ({ id, name: i ? 'Claude and GPT models' : 'Gemini Models',
    windows: [{ ...quota, recordedAt: now, remainingPercent: i ? 53 : 87 }] }));
  const subscription = { provider: 'antigravity', revision: 10, groups, historyGroups: groups, status: 'online' };
  const points = groups.map(g => [86400, 3600, 0].map((delta, i) => ({ ...g.windows[0], segment: g.id,
    recordedAt: now - delta, remainingPercent: g.windows[0].remainingPercent + 4 - i * 2 })));
  assert.equal(await agy.count(), 0);
  await publish({ subscriptions: [subscription], settings: { antigravityEnabled: true, antigravityPool: '3p' } });
  await panel.getByRole('button', { name: '3 天' }).click();
  await waitHistory(3);
  await codex.press('ArrowRight');
  await waitHistory(10);
  assert.equal(await agy.getAttribute('aria-selected'), 'true');
  assert.equal(await select.inputValue(), '3p');
  const range = await last('get_history');
  assert.equal(range.pool, '3p');
  assert.equal(range.end - range.start, 72 * 3600);
  await completeHistory(10, points[1]);
  await completeHistory(3, []);
  await chart.waitFor();
  await chart.press('End');
  await panel.getByText('剩余 53%', { exact: true }).waitFor();
  await dragChart(page, chart, .2, .9);
  await page.mouse.up();
  await usage.waitFor();
  assert.equal((await last('get_usage')).pool, '3p');
  await select.selectOption('gemini');
  await waitHistory(10);
  await completeHistory(10, points[0]);
  await page.evaluate(() => window.__sessionFixture.usageRequests.at(-1).reject('旧组响应'));
  assert.equal(await usage.count(), 0);
  assert.equal((await last('get_history')).pool, 'gemini');
  await dragChart(page, chart, .3, .95);
  await page.mouse.up();
  await usage.waitFor();
  const request = await last('get_usage');
  assert.equal(request.revision, 10);
  assert.equal(request.pool, 'gemini');
  await page.evaluate(() => {
    const { args, resolve } = window.__sessionFixture.usageRequests.at(-1);
    resolve({ source: 'WSL · Ubuntu', sessions: [{
      detail: { id: 'a', title: '整理测试记录', project: 'AGY 项目', projectGroupKey: 'p' },
      createdMs: args.startMs, firstMs: args.startMs, lastMs: args.endMs - 1, messages: 1,
      input: 600, cached: 500, output: 100, total: 700, agentTokens: 80,
      breakdown: [{ model: 'gemini-4-neon-high', effort: null, messages: 1, total: 700, agentTokens: 80 }],
    }], unknown: [], incomplete: false, quotaUsed: 2.5, quotaPartial: true, unassignedTokens: 0 });
  });
  await usage.getByText('整理测试记录', { exact: true }).waitFor();
  assert.match(await usage.innerText(), /Gemini Models/);
  assert.match(await usage.innerText(), /2.5 个百分点/);
  assert.doesNotMatch(await usage.innerText(), /预估|校准|档位|当前账号/);
  await usage.getByRole('button', { name: '按项目' }).click();
  await usage.getByText('AGY 项目', { exact: true }).click();
  await usage.getByText('整理测试记录', { exact: true }).click();
  await usage.locator('tbody').waitFor();
  assert.doesNotMatch(await usage.innerText(), /其中推理输出|档位|预估/);
  await usage.getByRole('button', { name: '按模型' }).click();
  await usage.getByText('gemini-4-neon-high', { exact: true }).click();
  await usage.locator('tbody').waitFor();
  for (const [width, zoom] of [[1040, 1], [1040, 1.5], [410, 1]]) {
    await page.setViewportSize({ width, height: 850 });
    await panel.evaluate((el, zoom) => { el.style.zoom = zoom; }, zoom);
    assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth + 1), 'AGY 面板不横向溢出');
    await panel.screenshot({ path: path.join(output, `agy-${width}-${zoom}.png`) });
  }
  await page.setViewportSize({ width: 1040, height: 760 });
  await publish({ subscriptions: [{ ...subscription, status: 'offline', groups: [] }] });
  await panel.getByText(/同步失败，仅显示本地记录/).waitFor();
  assert.equal(await usage.count(), 1);
  await publish({ subscriptions: [{ ...subscription, revision: 11, status: 'offline', groups: [], historyGroups: [] }] });
  await panel.getByText('这个时间范围还没有记录').waitFor();
  assert.equal(await usage.count(), 0);
  await agy.press('Home');
  await waitHistory(3);
  assert.equal((await last('get_history')).pool, undefined);
  await completeHistory(3);
  await publish({ subscriptions: [], settings: { antigravityEnabled: false } });
  await agy.waitFor({ state: 'detached' });
  await chart.waitFor();
}

async function verifyGrokHistory(page, quota, publish, waitHistory, completeHistory) {
  const panel = page.locator('.trend-panel');
  const now = await page.evaluate(() => Math.floor(Date.now() / 1000));
  const agy = { provider: 'antigravity', revision: 17, status: 'online', groups: [{ id: 'weekly', name: 'Group', windows: [quota] }] };
  const monthly = { id: 'monthly', name: 'monthly', windows: [{ ...quota, recordedAt: now, windowMinutes: 0 }] };
  const weekly = { id: 'weekly', name: 'weekly', windows: [quota] };
  const grok = { provider: 'grok', revision: 17, status: 'online', groups: [monthly], historyGroups: [weekly, monthly] };
  await publish({ subscriptions: [agy, grok], historyStart: now - 400.5 * 86400, settings: { grokEnabled: true, antigravityEnabled: true } });
  const last = name => page.evaluate(name => window.__sessionFixture.calls.findLast(c => c.command === name)?.args, name);
  const chart = panel.locator('.history-chart');
  const usage = panel.getByRole('region', { name: '选区用量' });
  const tab = panel.getByRole('tab', { name: 'Grok' });
  await panel.getByRole('tab', { name: 'Codex' }).press('End');
  await waitHistory(17);
  assert.equal(await tab.getAttribute('aria-selected'), 'true');
  assert.equal((await last('get_history')).provider, 'grok');
  assert.equal((await last('get_history')).pool, 'monthly');
  const points = [7200, 3600, 0].map((delta, i) => ({ ...monthly.windows[0], segment: 'plan', recordedAt: now - delta, remainingPercent: 93 - i }));
  await completeHistory(17, points);
  await chart.waitFor();
  await panel.getByRole('slider', { name: '调整窗口起点' }).press('Home');
  await waitHistory(17);
  const range = await last('get_history');
  assert.equal(range.end - range.start, 401 * 86400);
  await completeHistory(17, [{ ...points[0], recordedAt: range.start }, ...points]);
  await panel.getByRole('group', { name: '浏览最近 401 天' }).waitFor();
  await dragChart(page, chart, .2, .94);
  await page.mouse.up();
  await usage.waitFor();
  assert.equal((await last('get_usage')).provider, 'grok');
  assert.equal((await last('get_usage')).pool, 'monthly');
  await page.evaluate(() => {
    const { args, resolve } = window.__sessionFixture.usageRequests.at(-1);
    resolve({ source: 'WSL · Ubuntu', sessions: [{
      detail: { id: 'm', title: '测试月额度', project: 'Grok 项目', projectGroupKey: 'p' },
      createdMs: args.startMs, firstMs: args.startMs, lastMs: args.endMs - 1, messages: 2,
      input: 750, cached: 250, output: 100, total: 850, agentTokens: 50,
      breakdown: [{ model: 'grok-4.7-build', effort: null, messages: 2, total: 850, agentTokens: 50 }],
    }], unknown: [], incomplete: false, quotaUsed: 4.5, quotaPartial: false, unassignedTokens: 0 });
  });
  await usage.getByText('测试月额度', { exact: true }).waitFor();
  await usage.getByRole('button', { name: '按模型' }).click();
  await usage.getByText('grok-4.7-build', { exact: true }).waitFor();
  assert.match(await usage.innerText(), /月额度实测消耗/);
  assert.doesNotMatch(await usage.innerText(), /AGY|周额度|档位|校准|预估/);
  for (const width of [1040, 410]) {
    await page.setViewportSize({ width, height: 850 });
    assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth + 1), 'Grok 跨年面板不横向溢出');
    await panel.screenshot({ path: path.join(output, `grok-${width}.png`) });
  }
  await page.setViewportSize({ width: 1040, height: 760 });
  await panel.getByLabel('趋势周期').selectOption('weekly');
  await waitHistory(17);
  assert.equal((await last('get_history')).pool, 'weekly');
  assert.equal(await usage.count(), 0);
  await completeHistory(17, points);
  await dragChart(page, chart, .1, .8);
  await page.mouse.up();
  await usage.waitFor();
  await page.evaluate(() => window.__sessionFixture.usageRequests.at(-1).resolve({
    source: 'WSL · Ubuntu', quotaOnly: true, quotaUsed: 3, quotaPartial: true, sessions: [], unknown: [], unassignedTokens: 0,
  }));
  await usage.getByText('周额度实测消耗').waitFor();
  assert.doesNotMatch(await usage.innerText(), /参与会话|用户消息|Token/);
  await dragChart(page, chart, .2, .7);
  await page.mouse.up();
  await usage.getByText(/正在更新本地会话索引/).waitFor();
  await tab.press('ArrowLeft');
  await waitHistory(17);
  assert.equal((await last('get_history')).provider, 'antigravity');
  await page.evaluate(() => window.__sessionFixture.usageRequests.at(-1).reject('旧 Grok 响应'));
  assert.equal(await usage.count(), 0);
  await publish({ subscriptions: [], settings: { grokEnabled: false, antigravityEnabled: false } });
  await tab.waitFor({ state: 'detached' });
  await completeHistory(17, []);
  await waitHistory(3);
  await completeHistory(3, points);
  await chart.waitFor();
}

async function verifyHistoryWindow(page, quota, publish, waitHistory, completeHistory) {
  const panel = page.locator('.trend-panel');
  const chart = panel.locator('.history-chart');
  const left = panel.getByRole('slider', { name: '调整窗口起点' });
  const middle = panel.getByRole('slider', { name: '平移时间窗口' });
  const right = panel.getByRole('slider', { name: '调整窗口终点' });
  const usage = panel.getByRole('region', { name: '选区用量' });
  const calls = command => page.evaluate(command =>
    window.__sessionFixture.calls.filter(call => call.command === command).map(call => call.args), command);
  const usageCount = (await calls('get_usage')).length;
  let historyCount = (await calls('get_history')).length;
  const now = await page.evaluate(() => Math.floor(Date.now() / 1000));
  const day = 86400;
  const ago = days => now - days * day;

  async function checkTrack(daysStart, daysEnd) {
    const track = await panel.locator('.timeline-track').boundingBox();
    const band = await panel.locator('.timeline-window').boundingBox();
    const grips = await Promise.all([left, middle, right].map(handle => handle.boundingBox()));
    const x = days => track.x + track.width * (1 - days / 90);
    assert.ok(Math.abs(band.x - x(daysStart)) < 0.1, '色带起点必须对准时间刻度');
    assert.ok(Math.abs(band.x + band.width - x(daysEnd)) < 0.1, '色带终点必须对准时间刻度');
    assert.ok(grips[0].x >= track.x - 0.1 && grips[2].x + grips[2].width <= track.x + track.width + 0.1,
      '两侧手柄不能伸出底轨');
    for (const grip of grips) {
      assert.ok(grip.width >= 14 && grip.y + grip.height < track.y + track.height, '窄时段也能抓取，底轨刻度保留可见高度');
    }
    if (daysStart === 90) assert.ok(Math.abs(grips[0].x - track.x) < 0.1, '最早端左手柄贴齐底轨');
    if (daysEnd === 0) assert.ok(Math.abs(grips[2].x + grips[2].width - x(0)) < 0.1, '最新端右手柄贴齐底轨');
  }

  async function expectRequest(start, end) {
    await waitHistory(3, start);
    const history = await calls('get_history');
    assert.equal(history.length, ++historyCount, '合并连续移动，松手复用相同范围的预览');
    assert.deepEqual([history.at(-1).start, history.at(-1).end], [start, end], '读取指定的绝对时段');
  }

  // 在窗口中段给出两个同值采样，用实际绘制位置同时检查主图的横轴和余量。
  const readings = (start, end, remainingPercent) => [.25, .75].map(fraction =>
    ({ ...quota, segment: 'test', recordedAt: start + fraction * (end - start), remainingPercent }));
  const axis = () => chart.locator(':scope > text.chart-axis').allTextContents();
  async function checkCurve(remainingPercent) {
    await page.waitForFunction(percent => {
      const path = document.querySelector('.history-chart .history-line');
      if (!path) return false;
      const box = path.getBBox();
      const grid = path.ownerSVGElement.querySelectorAll('g line');
      const top = grid[0].getBBox();
      const bottom = grid[4].getBBox();
      return Math.abs((box.x - top.x) / top.width - .25) < .001
        && Math.abs(box.width / top.width - .5) < .001
        && Math.abs(100 * (bottom.y - box.y) / (bottom.y - top.y) - percent) < .01;
    }, remainingPercent, { polling: 30, timeout: 2000 });
  }

  async function loadWindow(start, end, percent = quota.remainingPercent) {
    await expectRequest(start, end);
    await completeHistory(3, percent === null ? [] : readings(start, end, percent), start);
    if (percent === null) await panel.locator('.chart-empty').filter({ hasText: /没有记录/ }).waitFor();
    else await checkCurve(percent);
  }

  async function dragTimeline(handle, days, steps = 1) {
    await handle.scrollIntoViewIfNeeded();
    const { x, y, width, height } = await handle.boundingBox();
    const track = await panel.locator('.timeline-track').boundingBox();
    await page.mouse.move(x + width / 2, y + height / 2);
    await page.mouse.down();
    async function move(offset, steps = 1) {
      await page.mouse.move(x + width / 2 + offset * track.width / 90, y + height / 2, { steps });
      await page.clock.runFor(32);
    }
    await move(days, steps);
    return move;
  }

  async function checkDates(start, end) {
    await page.waitForFunction(([start, end]) => {
      const times = document.querySelectorAll('.history-timeline time');
      return Date.parse(times[0].dateTime) === start * 1000 && Date.parse(times[1].dateTime) === end * 1000;
    }, [start, end], { polling: 50, timeout: 2000 });
    assert.equal((await calls('get_history')).length, historyCount, '当前窗口不重复读取历史');
  }

  async function previewAndCommit(handle, days, start, end, percent) {
    const previousAxis = await axis();
    await dragTimeline(handle, days, 4);
    assert.deepEqual(await axis(), previousAxis, '预览未返回时保留旧图和原横轴');
    await loadWindow(start, end, percent);
    await checkDates(start, end);
    assert.notDeepEqual(await axis(), previousAxis, '松手前横轴随读数一起更新');
    await page.mouse.up();
    await checkDates(start, end);
    await checkCurve(percent);
  }

  await left.press('Home');
  await loadWindow(ago(90), now);
  await checkTrack(90, 0);
  await left.press('Shift+ArrowRight');
  await loadWindow(ago(89), now);
  await checkTrack(89, 0);
  await panel.getByRole('button', { name: '3 天' }).click();
  await loadWindow(ago(3), now);
  await previewAndCommit(middle, -5, ago(8), ago(5), 61);
  await checkTrack(8, 5);
  assert.equal((await calls('get_usage')).length, usageCount, '平移时间窗口不扫描会话日志');

  // 从绘图区左侧留白拖到右侧留白，避免像素取整影响两端的毫秒值。
  await dragChart(page, chart, -.01, 1.01);
  await page.mouse.up();
  await usage.waitFor();
  const selection = (await calls('get_usage')).at(-1);
  assert.deepEqual([selection.startMs, selection.endMs], [ago(8) * 1000, ago(5) * 1000], '拖选使用历史窗口的时间轴');

  // 读取期间反复移动，只需补读最后停留的窗口。后续预览失败应保留刚画好的曲线。
  const selectedAxis = await axis();
  const move = await dragTimeline(middle, -1);
  await expectRequest(ago(9), ago(6));
  await move(-4);
  await move(-2);
  await checkDates(ago(10), ago(7));
  await checkCurve(61);
  await completeHistory(3, readings(ago(9), ago(6), 15));
  await page.clock.runFor(32);
  await loadWindow(ago(10), ago(7), 24);
  const previewAxis = await axis();
  await move(-4);
  await expectRequest(ago(12), ago(9));
  await completeHistory(3, '预览读取失败');
  await checkCurve(24);
  assert.deepEqual(await axis(), previewAxis, '预览失败保留此前完整的曲线');
  const gripY = async () => (await middle.boundingBox()).y;
  const originalY = await gripY();
  await move(-3);
  await loadWindow(ago(11), ago(8), null);
  assert.equal(await gripY(), originalY, '经过空白时段，时间轴不能跳离指针');
  await move(-6);
  await expectRequest(ago(14), ago(11));
  await completeHistory(3, [{ ...quota, recordedAt: ago(13), segment: 'test' }]);
  await panel.locator('.chart-hint').waitFor();
  assert.equal(await gripY(), originalY, '单个读数的提示不能改变时间轴位置');
  await move(-4);
  await loadWindow(ago(12), ago(9), 42);
  await move(-5);
  await expectRequest(ago(13), ago(10));
  // 即使焦点已离开手柄，Esc 也应先取消正在进行的时间轴拖动，保留原分析。
  await chart.focus();
  await page.keyboard.press('Escape');
  await page.mouse.up();
  await completeHistory(3, readings(ago(13), ago(10), 8));
  await checkDates(ago(8), ago(5));
  await checkCurve(61);
  assert.deepEqual(await axis(), selectedAxis, '取消后迟到的预览不能覆盖原图');
  await chart.locator('.chart-selection').waitFor();
  await usage.waitFor();
  assert.deepEqual(await usage.locator('time').evaluateAll(times => times.map(el => Date.parse(el.dateTime))),
    [selection.startMs, selection.endMs], '取消时间轴拖动后恢复原分析区间');
  assert.equal((await calls('get_usage')).length, usageCount + 1, '恢复选区不重复查询会话');

  await previewAndCommit(left, -1, ago(9), ago(5), 53);
  await usage.waitFor({ state: 'detached' });
  await previewAndCommit(right, 1, ago(9), ago(4), 47);
  await middle.press('Shift+ArrowLeft');
  await loadWindow(ago(10), ago(5));
  await middle.press('ArrowRight');
  await loadWindow(ago(10) + 3600, ago(5) + 3600);

  await page.clock.fastForward(60_000);
  await publish({ quota: { ...quota, recordedAt: now + 60 } });
  await loadWindow(ago(10) + 3600, ago(5) + 3600);
  await panel.getByRole('button', { name: '回到最新' }).click();
  await loadWindow(ago(5) + 60, now + 60);
  await page.clock.fastForward(60_000);
  await publish({ quota: { ...quota, recordedAt: now + 120 } });
  const latest = now + 120;
  await loadWindow(latest - 5 * day, latest);

  await page.setViewportSize({ width: 360, height: 660 });
  await left.press('End');
  await loadWindow(latest - 3600, latest);
  await checkTrack(1 / 24, 0);
  const atRight = await right.boundingBox();
  await middle.press('Shift+ArrowLeft');
  await loadWindow(latest - day - 3600, latest - day);
  await checkTrack(1 + 1 / 24, 1);
  assert.ok((await right.boundingBox()).x < atRight.x, '短窗口离开最新端，手柄也应立即移动');
  await middle.press('Home');
  await loadWindow(latest - 90 * day, latest - 90 * day + 3600, null);
  await checkTrack(90, 90 - 1 / 24);
  assert.ok(await panel.evaluate(el => el.scrollWidth <= el.clientWidth), '窄屏空白时段的时间轴不横向溢出');
  await dragTimeline(middle, 5);
  await expectRequest(latest - 85 * day, latest - 85 * day + 3600);
  await page.mouse.up();
  await completeHistory(3, readings(latest - 85 * day, latest - 85 * day + 3600, 39));
  await checkCurve(39);
  await checkDates(latest - 85 * day, latest - 85 * day + 3600);
  await middle.press('End');
  await loadWindow(latest - 3600, latest);

  // 刷新失败时，旧读数仍应使用原横轴。只缓存点会把它们画到视图之外。
  const previousPlot = await chart.locator('.history-line').boundingBox();
  await page.clock.fastForward(3600_000);
  await publish({ quota: { ...quota, recordedAt: latest + 3600 } });
  await expectRequest(latest, latest + 3600);
  await completeHistory(3, '同步时读取失败');
  await panel.getByRole('alert').filter({ hasText: '同步时读取失败' }).waitFor();
  await checkDates(latest - 3600, latest);
  const retainedPlot = await chart.locator('.history-line').boundingBox();
  assert.equal(retainedPlot.x, previousPlot.x);
  assert.equal(retainedPlot.width, previousPlot.width);
  const recovered = latest + 3660;
  await page.clock.fastForward(60_000);
  await publish({ quota: { ...quota, recordedAt: recovered } });
  await loadWindow(recovered - 3600, recovered);

  await page.setViewportSize({ width: 1040, height: 760 });
  await panel.evaluate(el => { el.style.zoom = '1.25'; });
  // 旧预览未返回就松手，最终范围应能立即提交，之后再返回的旧数据必须失效。
  const moveZoomed = await dragTimeline(middle, -1);
  await loadWindow(recovered - day - 3600, recovered - day, 57);
  await moveZoomed(-2);
  await expectRequest(recovered - 2 * day - 3600, recovered - 2 * day);
  await moveZoomed(-5);
  await checkDates(recovered - 5 * day - 3600, recovered - 5 * day);
  await page.mouse.up();
  await checkCurve(57);
  await dragChart(page, chart, .1, .9);
  await page.mouse.up();
  assert.equal((await calls('get_usage')).length, usageCount + 1, '等待最终窗口时不能用旧预览的时间轴拖选分析');
  await loadWindow(recovered - 5 * day - 3600, recovered - 5 * day, 32);
  await completeHistory(3, readings(recovered - 2 * day - 3600, recovered - 2 * day, 6));
  await checkDates(recovered - 5 * day - 3600, recovered - 5 * day);
  await checkCurve(32);
  // 刷新之后最新端比整天多出 61 秒，拖到最右应越过整天吸附，重新跟随。
  await page.clock.fastForward(61_000);
  const advanced = recovered + 61;
  await publish({ quota: { ...quota, recordedAt: advanced } });
  await loadWindow(recovered - 5 * day - 3600, recovered - 5 * day);
  await dragTimeline(right, 5 + 61 / day);
  await page.mouse.up();
  await loadWindow(advanced - 5 * day - 3600, advanced);
  assert.ok(await panel.getByRole('button', { name: '回到最新' }).isDisabled());
  await panel.evaluate(el => { el.style.removeProperty('zoom'); });
  assert.equal((await calls('get_usage')).length, usageCount + 1, '只有主图拖选会读取用量');
  await dragChart(page, chart, .5, 1.01);
  await page.mouse.up();
  await usage.waitFor();
  assert.equal((await calls('get_usage')).at(-1).endMs, await page.evaluate(() => Date.now()),
    '重新跟随最新后，选到最右端应包含当前秒内已发生的活动');
  await page.keyboard.press('Escape');
}

async function verifyUsageSelection(page, chart, working, quota, publish, waitHistory, completeHistory) {
  const usage = page.getByRole('region', { name: '选区用量' });
  const requests = () => page.evaluate(() => window.__sessionFixture.usageRequests.map(item => item.args));
  const finish = (index, result) => page.evaluate(([index, result]) => {
    const request = window.__sessionFixture.usageRequests[index];
    if (typeof result === 'string') request.reject(result);
    else request.resolve(result);
  }, [index, result]);
  const drag = (from, to) => dragChart(page, chart, from, to);
  await page.setViewportSize({ width: 1040, height: 620 });
  await drag(.4, .4);
  await page.mouse.up();
  await page.locator('.chart-tooltip').waitFor();
  assert.deepEqual(await requests(), [], '悬停和单击不扫描日志');
  await drag(.25, 1.2);
  await page.locator('.chart-selection-time').waitFor({ timeout: 2000 });
  assert.deepEqual(await requests(), [], '拖出右侧也要等到松手再读');
  const now = await page.evaluate(() => Date.now());
  const refreshed = { ...quota, recordedAt: now / 1000 };
  await publish({ quota: refreshed });
  await waitHistory(1);
  await completeHistory(1, [{ ...refreshed, recordedAt: refreshed.recordedAt - 600 }, refreshed]);
  await page.mouse.up();
  await usage.getByText(/索引/).waitFor();
  const [first] = await requests();
  assert.equal(first.revision, 1);
  assert.equal(first.endMs, now);
  const initialStart = Math.min(now - 120000, quota.recordedAt * 1000 - 60000);
  assert.ok(Math.abs(first.startMs - (initialStart + (now - initialStart) / 4)) < (now - initialStart) / 500,
    '矮窗口按实际绘图区而非 SVG 外框定位，拖选中同步不能改变坐标范围');

  await drag(.75, -.2);
  await page.mouse.up();
  const second = (await requests())[1];
  assert.equal(second.startMs, now - 600000, '反向拖出画布取起点');
  assert.ok(Number.isInteger(second.endMs) && Math.abs(second.endMs - (now - 150000)) < 1200);
  const row = { detail: working[0], createdMs: second.startMs, firstMs: second.startMs, lastMs: second.endMs - 1,
    messages: 2, input: 600, output: 100, total: 700, cached: 300, reasoning: 60, agentTokens: 200,
    breakdown: [
      { model: 'gpt-5', effort: 'high', messages: 1, total: 100, estimatedTokens: 100, estimatedQuota: .5, agentTokens: 0, incomplete: false },
      { model: 'gpt-5', effort: 'xhigh', messages: 1, total: 400, estimatedTokens: 400, estimatedQuota: .25, agentTokens: 0, incomplete: false },
      { model: 'mini', effort: null, messages: 0, total: 200, estimatedTokens: 200, estimatedQuota: .004, agentTokens: 200, incomplete: false },
    ] };
  const result = {
    calibration: { samples: 8, startMs: now - 86400000, endMs: now,
      plans: [{ name: 'Plus', multiplier: 1 }, { name: 'Pro 100', multiplier: 5, untilMs: Date.UTC(2026, 9, 29, 17, 5) },
        { name: 'Pro 100', multiplier: 10 }, { name: 'Pro 200', multiplier: 20 }, { name: 'Pro 500', multiplier: 50 }],
      rates: [{model: 'gpt-5', input: 2, cached: .2, output: 10, coefficient: .125},
        {model: 'gpt-6.1-sol', input: 2, cached: .1, output: 10, coefficient: .11},
        {model: 'gpt-6.1-terra', input: 1, cached: .05, output: 5, coefficient: .11}] },
    source: 'WSL · Ubuntu', quotaUsed: 1.5, quotaPartial: true, incomplete: true, unassignedTokens: 123, unknownUnassignedTokens: 77,
    sessions: [row, { ...row, detail: working[1], createdMs: second.startMs - 1, input: 900, total: 1000, messages: 0,
      breakdown: [
        { model: null, effort: 'high', estimatedQuota: null, estimatedTokens: 0, messages: 0, total: 200, agentTokens: 200, incomplete: false },
        { model: 'gpt-5', effort: 'xhigh', messages: 0, total: 800, estimatedTokens: 800, estimatedQuota: .25, agentTokens: 0, incomplete: false },
      ] }],
    unknown: [{ ...row, detail: working[3], input: 1200000000, total: 1200000100,
      breakdown: [{ model: 'gpt-5', effort: 'high', messages: 2, total: 1200000100, agentTokens: 200, incomplete: false, estimatedQuota: null, estimatedTokens: 0 }] }],
  };
  await finish(1, result);
  await usage.getByText('WSL · Ubuntu').waitFor();
  await finish(0, '旧查询失败');
  await usage.getByText('1,700', { exact: true }).waitFor();
  assert.equal(await usage.getByText('旧查询失败').count(), 0);
  const rows = usage.locator('.usage-list > .usage-session:visible');
  assert.equal(await rows.count(), 2, '账号不明的会话单列，不合并到当前账号');
  assert.match(await rows.first().textContent(), /未命名会话.*1,000.*58\.8%/);
  const current = usage.locator(':scope > .usage-list');
  assert.match(await usage.locator('.usage-overview').innerText(), /≈ 1.00.*个百分点/);
  assert.match(await usage.locator('.usage-overview').innerText(), /88.2%/);
  await usage.getByText('估算依据').click();
  const basis = await usage.locator('.usage-calibration').innerText();
  assert.match(basis, /8 段[\s\S]*Plus 1×、Pro 100 10×、Pro 200 20×、Pro 500 50×/);
  assert.match(basis, /Plus 基础系数[\s\S]*0\.125/);
  assert.match(basis, /Pro 100 在本地时间 .+ 前按 5× 估算/);
  assert.deepEqual(await usage.locator('.usage-calibration tr').filter({ hasText: 'gpt-6.1-terra' })
    .locator('td').allTextContents(), ['1', '0.05', '5', '0.11']);
  await usage.getByText('估算依据').click();
  const sort = name => current.getByRole('button', { name }).click();
  await sort('按预估周额度排序');
  assert.match(await rows.first().textContent(), /同步部署状态/);
  assert.deepEqual(await current.locator('summary .usage-points').allTextContents(), ['≈ 0.75', '≈ 0.25']);
  assert.deepEqual(await current.locator('summary .usage-quota-share').allTextContents(), ['75.1%', '24.9%']);
  await sort('按 Token 排序');
  await rows.first().locator('summary').click();
  await rows.first().locator('dl').waitFor();
  assert.match(await rows.first().innerText(), /子代理\s*200/);
  assert.deepEqual(await rows.first().locator('tbody tr').last().locator('th, td:not(:last-child), .usage-estimate > *').allTextContents(),
    ['未知 × high', '0', '200', '200', '11.8%', '—', '—'], '会话展开保留子代理模型缺失时的档位、消耗与选区占比');
  await usage.getByRole('button', { name: '按项目' }).click();
  assert.equal(await rows.count(), 2);
  const project = rows.first();
  const heading = project.locator(':scope > summary');
  const child = project.locator('.usage-session');
  assert.deepEqual(await groupValues(heading), ['工作目录 · work\\overlay', '1 个会话', '0', '1,000', '58.8%', '≈ 0.25', '24.9%']);
  assert.deepEqual(await groupValues(rows.nth(1).locator('summary')), ['Codex', '1 个会话', '2', '700', '41.2%', '≈ 0.75', '75.1%']);
  assert.equal(await child.isVisible(), false, '按项目默认收起');
  await heading.click();
  await child.waitFor();
  assert.equal(await child.locator('.usage-share').innerText(), '58.8%');
  await heading.press('Enter');
  await child.waitFor({ state: 'hidden' });
  assert.equal(await usage.getByText('1,700', { exact: true }).count(), 1);
  await usage.getByText(/^账号未确认/).click();
  assert.equal(await rows.count(), 3);
  assert.match(await usage.innerText(), /记录不完整/);
  assert.match(await usage.innerText(), /123.*Token/);
  assert.match(await usage.innerText(), /77 Token.*账号和主会话均未确认/);
  assert.match(await usage.innerText(), /1\.5\s*个百分点/);
  await page.setViewportSize({ width: 360, height: 660 });
  await heading.click();
  await child.locator('summary').click();
  await child.locator('dl').waitFor();
  assert.deepEqual(await child.locator('tbody .usage-share').allTextContents(), ['47.1%', '11.8%']);
  assert.ok(await usage.evaluate(el => el.scrollWidth <= el.clientWidth), '窄面板展开时不横向溢出');
  await usage.screenshot({ path: path.join(output, 'usage-narrow.png') });
  await verifyUsageGroups(page, usage);
  assert.equal((await requests()).length, 2, '切换分组、展开明细不重复扫描日志');
  await page.keyboard.press('Escape');
  await usage.waitFor({ state: 'detached' });

  await drag(.2, .6);
  await page.keyboard.press('Escape');
  await page.mouse.up();
  assert.equal((await requests()).length, 2, '取消拖选不查询');
  await drag(.1, .7);
  await page.mouse.up();
  await finish(2, '日志目录不可用');
  await usage.getByRole('alert').filter({ hasText: '日志目录不可用' }).waitFor();
  assert.equal(await usage.getByText('0', { exact: true }).count(), 0);
  await usage.getByRole('button', { name: '重试' }).click();
  assert.deepEqual((await requests())[3], (await requests())[2]);
  await finish(3, { ...result, sessions: [], unknown: [], incomplete: false, quotaUsed: null, unassignedTokens: 0, unknownUnassignedTokens: 0 });
  await usage.getByText(/没有会话活动/).waitFor();
  await usage.getByRole('button', { name: '清除选区' }).click();
  await usage.waitFor({ state: 'detached' });
  await page.setViewportSize({ width: 1040, height: 760 });
  await chart.evaluate(element => { element.closest('.trend-panel').style.zoom = '1.25'; });
  await drag(.1, .7);
  await page.mouse.up();
  const zoomed = (await requests())[4];
  assert.ok(Math.abs(zoomed.endMs - zoomed.startMs - 360000) < 1400, '缩放后按同一时间轴换算');
  const interval = await usage.locator('time').evaluateAll(times => times.map(el => Date.parse(el.dateTime)));
  assert.deepEqual(interval, [zoomed.startMs, zoomed.endMs]);
  await publish({ quota: { ...refreshed, recordedAt: refreshed.recordedAt + 1 } });
  await waitHistory(1);
  await completeHistory(1);
  const missing = { ...row, incomplete: true, input: 0, output: 0, total: 0, reasoning: 0, cached: 0, agentTokens: 0,
    breakdown: [{ model: null, effort: null, messages: 2, total: 0, agentTokens: 0, incomplete: true, estimatedQuota: null, estimatedTokens: 0 }] };
  await finish(4, { ...result, sessions: [missing], unknown: [] });
  await usage.getByText('WSL · Ubuntu').waitFor();
  assert.deepEqual(await usage.locator('time').evaluateAll(times => times.map(el => Date.parse(el.dateTime))),
    interval, '同步后保留所选的绝对时间');
  assert.equal((await requests()).length, 5, '普通刷新不重复扫描日志');
  await chart.evaluate(element => { element.closest('.trend-panel').style.removeProperty('zoom'); });
  await publish({ quota: { ...refreshed, recordedAt: refreshed.recordedAt + 2 } });
  await waitHistory(1);
  await completeHistory(1, '历史暂不可读');
  await page.getByRole('alert').filter({ hasText: '历史暂不可读' }).waitFor();
  assert.equal(await chart.count(), 1, '同账号同步失败时保留旧读数');
  assert.deepEqual(await usage.locator('time').evaluateAll(times => times.map(el => Date.parse(el.dateTime))), interval);
  assert.deepEqual(await usage.locator('.usage-overview strong').allTextContents().then(values => values.slice(0, 3)),
    ['1', '2', '—'], '缺失 Token 不影响可确认的会话和消息数');
  assert.match(await usage.innerText(), /平均 — Token/);
  await usage.getByRole('button', { name: '按项目' }).click();
  assert.match(await heading.innerText(), /Token 未知/);
  assert.equal(await rows.locator('strong').innerText(), '—');
  assert.equal(await rows.locator('.usage-share').innerText(), '—');
  await heading.click();
  await child.locator('summary').click();
  await child.locator('dl').waitFor();
  assert.deepEqual(await child.locator('dd').allTextContents(), Array(5).fill('—'));
  assert.equal(await child.locator('tbody .usage-share').innerText(), '—');
  await usage.getByRole('button', { name: '模型 × 档位' }).click();
  const missingGroup = usage.locator('.usage-list summary');
  assert.match(await missingGroup.locator('.usage-title').textContent(), /未知 × 未知.*Token 未知/);
  assert.deepEqual(await missingGroup.locator(':scope > :not(.usage-title, .usage-estimate), .usage-estimate > *').allTextContents(), ['2', '—', '—', '—', '—']);
  await page.getByRole('button', { name: '7 天' }).click();
  await usage.waitFor({ state: 'detached' });
  await waitHistory(1);
  await completeHistory(1, '首次读取失败');
  await page.getByRole('alert').filter({ hasText: '首次读取失败' }).waitFor();
  assert.equal(await page.locator('.history-chart').count(), 0, '新范围首次失败时不展示旧范围数据');
  await page.getByRole('button', { name: '24 小时' }).click();
  await waitHistory(1);
  await completeHistory(1);
  await drag(.1, .8);
  await page.mouse.up();
  await usage.waitFor();
  await publish({ historyRevision: 2 });
  await waitHistory(2);
  await completeHistory(2);
  await chart.waitFor();
  await finish(5, result);
  assert.equal(await usage.count(), 0, '相同来源切换账号不显示上个账号的会话');
  await drag(.2, .6);
  await page.mouse.up();
  assert.equal((await requests())[6].revision, 2);
  return () => finish(6, result);
}

async function verifyUsageGroups(page, usage) {
  const current = usage.locator(':scope > .usage-list');
  const unknown = usage.locator('.usage-unknown');
  const summary = current.locator('summary');
  const overview = usage.locator('.usage-overview');
  const original = await overview.innerText();
  await usage.getByRole('button', { name: '按模型' }).click();
  assert.equal(await summary.count(), 3);
  assert.deepEqual(await groupValues(summary.first()), ['gpt-5', '2 个会话', '2', '1,300', '76.5%', '≈ 1.00', '99.6%']);
  assert.equal(await summary.nth(2).locator('.usage-points').innerText(), '< 0.01');
  await current.getByRole('button', { name: '按预估周额度排序' }).click();
  assert.deepEqual(await summary.locator('.usage-title > span').allTextContents(), ['gpt-5', 'mini', '未知']);
  await current.getByRole('button', { name: '按 Token 排序' }).click();
  const unknownGroup = unknown.locator('.usage-list summary');
  assert.deepEqual(await groupValues(unknownGroup), ['gpt-5', '1 个会话', '2', '1,200,000,100', '100%', '—', '—'],
    '账号未确认组单独计算占比');
  await unknownGroup.click();
  await unknown.locator('tbody').waitFor();
  assert.equal(await unknown.locator('tbody .usage-share').innerText(), '100%');
  await summary.first().click();
  await current.locator('tbody').waitFor();
  const contributions = current.locator('tbody tr');
  assert.equal(await contributions.count(), 2);
  assert.match(await contributions.first().textContent(), /未命名会话.*800.*47\.1%/);
  assert.deepEqual(await contributions.last().locator('td:not(:last-child), .usage-estimate > *').allTextContents(), ['2', '500', '0', '29.4%', '≈ 0.75', '74.7%'],
    '跨档位只合并该模型内的贡献，分母仍为选区总量 1,700');
  for (const width of [1040, 760, 360]) {
    await page.setViewportSize({ width, height: 660 });
    if (width === 1040) await usage.screenshot({ path: path.join(output, 'usage-estimates.png') });
    assert.ok(await usage.evaluate(el => el.scrollWidth <= el.clientWidth), `分组在 ${width}px 展开时不横向溢出`);
  }
  await usage.screenshot({ path: path.join(output, 'usage-models-narrow.png') });
  await usage.getByRole('button', { name: '按档位' }).click();
  assert.deepEqual(await groupValues(summary.first()), ['xhigh', '2 个会话', '1', '1,200', '70.6%', '≈ 0.50', '49.8%']);
  await summary.first().click();
  await current.locator('tbody').waitFor();
  assert.deepEqual(await current.locator('tbody .usage-share').allTextContents(), ['47.1%', '23.5%']);
  await usage.getByRole('button', { name: '模型 × 档位' }).click();
  assert.deepEqual(await summary.locator('.usage-title > span').allTextContents(),
    ['gpt-5 × xhigh', '未知 × high', 'mini × 未知', 'gpt-5 × high']);
  await summary.last().click();
  assert.equal(await current.locator('tbody .usage-share').innerText(), '5.9%');
  assert.equal(await overview.innerText(), original, '分组不重复计入跨模型、跨档位的会话');
}

// 演示模式覆盖额外重置的展示，不访问真实 API。
async function verifyExtraReset(browser) {
  const page = await browser.newPage({ viewport: { width: 176, height: 176 } });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.clock.install({ time: new Date('2026-12-02T06:00:00Z') });
  await page.clock.pauseAt(new Date('2026-12-02T06:00:01Z'));
  await page.goto('http://127.0.0.1:1420/?view=overlay&demo=1&extra=1');
  const caption = page.locator('.ring-caption');
  await page.waitForFunction(() => document.querySelector('.ring-caption')?.classList.contains('ring-caption--extra'));
  assert.match(await caption.textContent(), /^(\d+天)?\d+小时后额外重置$/, '覆盖时保持倒计时形态');
  await page.screenshot({ path: path.join(output, 'overlay-extra-reset-demo.png'), omitBackground: true });

  await page.setViewportSize({ width: 1040, height: 900 });
  await page.goto('http://127.0.0.1:1420/?demo=1&extra=1');
  const panel = page.getByRole('region', { name: '社区追踪的额外重置' });
  await panel.waitFor();
  assert.equal(await page.getByText('下一次重置', { exact: true }).count(), 1, '主面板继续显示额度窗口重置');
  await panel.getByText('即时生效', { exact: true }).waitFor();
  assert.match(await panel.getByText(/^\d{2}\/\d{2} \d{2}:\d{2}$/).textContent(), /^\d{2}\/\d{2} \d{2}:\d{2}$/);
  assert.equal(await panel.getByRole('link', { name: 'Codex Resets' }).getAttribute('href'), 'https://codex-resets.com');
  assert.equal(await panel.getByRole('link', { name: /查看公告/ }).getAttribute('href'), 'https://x.com/thsottiaux');
  assert.match(await panel.textContent(), /Took a while longer to propagate/);
  await page.screenshot({ path: path.join(output, 'dashboard-extra-reset.png'), fullPage: true });

  await page.goto('http://127.0.0.1:1420/?demo=1');
  await page.getByText('未追踪到已安排的重置。').waitFor();
  assert.equal(await page.getByText('已安排', { exact: true }).count(), 0);
  assert.deepEqual(errors, []);
  await page.close();
}

/** 单订阅同样能提供两个窗口，使用固定时钟分别核对弧段、时间指针和到期状态。 */
async function verifySplitRing(page, publish, quota) {
  const tray = () => page.locator('.quota-ring svg').evaluate(async svg => {
    const { renderTrayImage } = await import('/src/lib/trayImage.ts');
    const pixels = await renderTrayImage(svg, 70, false);
    return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', pixels)));
  });
  const weeklyTray = await tray();
  const short = { ...quota, windowMinutes: 300, remainingPercent: 25, resetsAt: quota.recordedAt + 150 * 60 };
  const upper = page.locator('.ring-arc--short');
  const lower = page.locator('.ring-arc--primary');
  const pointers = page.locator('.ring-pace-pointer');
  const captions = page.locator('.ring-caption');
  await publish({ codexShort: short });
  await page.getByRole('img', { name: 'Codex 5 小时剩余 25%，7 天剩余 70%' }).waitFor();
  assert.deepEqual(await page.locator('.ring-number').allTextContents(), ['25%', '70%']);
  assert.deepEqual(await captions.allTextContents(), ['2时29分后重置', '5天23小时后重置']);
  assert.equal(await upper.locator('.ring-hour-tick').count(), 5);
  assert.equal(await lower.locator('.ring-day-tick').count(), 7);
  const angles = await pointers.evaluateAll(paths => paths.map(path => path.transform.baseVal.getItem(0).angle));
  assert.equal(angles.length, 2);
  assert.ok(Math.abs(angles[0]) < .02, '五小时过半，指向上弧中央');
  assert.ok(Math.abs(angles[1] - 108) < .01, '一周过了一天，指向下弧第一天');
  // 按表盘方向采样实际描边，上弧最后四分之一有余量，下弧从已用三成之后开始。
  const coverage = await page.locator('.ring-value').evaluateAll(circles => circles.map(circle =>
    [0, 60, 120, 180, 240, 300].map(angle => {
      const point = circle.ownerSVGElement.createSVGPoint();
      point.x = 84 + 68 * Math.sin(angle * Math.PI / 180);
      point.y = 84 - 68 * Math.cos(angle * Math.PI / 180);
      return circle.isPointInStroke(point.matrixTransform(circle.getCTM().inverse()));
    })));
  assert.deepEqual(coverage, [[false, true, false, false, false, false], [false, false, false, true, true, false]]);
  assert.deepEqual(await tray(), weeklyTray, '双弧模式不改变周额度托盘图像');
  await page.screenshot({ path: path.join(output, 'overlay-dual-quota.png'), omitBackground: true });
  for (const fiveHourShare of [20, 80]) {
    await publish({ settings: { fiveHourShare } });
    const sweeps = await page.locator('.ring-track').evaluateAll(tracks => tracks.map(track => 36000 / track.pathLength.baseVal));
    assert.ok(Math.abs(sweeps[0] / (sweeps[0] + sweeps[1]) - fiveHourShare / 100) < .001);
    assert.ok(Math.abs(sweeps[0] + sweeps[1] - 336) < .01, '比例改变时保留两侧间隙');
  }
  await publish({ settings: { showWeeklyQuota: false }, activation: { state: 'warning' } });
  await upper.waitFor({ state: 'detached' });
  assert.deepEqual(await page.locator('.ring-number').allTextContents(), ['25%']);
  assert.equal(await lower.locator('.ring-track').getAttribute('pathLength'), '100');
  assert.equal(await lower.locator('.ring-hour-tick').count(), 5);
  assert.equal(await page.locator('.ring-day-tick, .overlay-activation-warning').count(), 0);
  assert.equal(await captions.textContent(), '2时29分后重置');
  assert.ok(Math.abs(await pointers.evaluate(path => path.transform.baseVal.getItem(0).angle) - 180) < .03);
  assert.deepEqual(await tray(), weeklyTray, '浮窗只显示短窗时保留周额度托盘');
  await publish({ codexShort: { ...short, remainingPercent: 0 } });
  await page.locator('.ring-value').waitFor({ state: 'detached' });
  assert.deepEqual(await tray(), weeklyTray, '短窗耗尽时托盘周额度弧仍存在');
  await publish({ settings: { showWeeklyQuota: true, showFiveHourQuota: false }, codexShort: short, activation: null });
  await page.locator('.ring-day-tick').first().waitFor({ state: 'attached' });
  assert.equal(await page.locator('.ring-number').textContent(), '70%');
  assert.equal(await lower.locator('.ring-track').getAttribute('pathLength'), '100');
  await publish({ quota: null });
  await page.locator('.ring-hour-tick').first().waitFor({ state: 'attached' });
  assert.equal(await page.locator('.ring-number').textContent(), '25%', '只有短窗时，即使只勾选周额度也用整圈显示');
  await publish({ quota, settings: { showFiveHourQuota: true, fiveHourShare: 40 } });
  await upper.waitFor();
  await publish({ status: 'offline', codexShort: { ...short, resetsAt: quota.recordedAt, remainingPercent: 0 } });
  await page.getByText('同步失败', { exact: true }).waitFor();
  assert.equal(await upper.locator('.ring-value, .ring-pace-pointer').count(), 0, '短窗到期且耗尽时只保留底轨');
  assert.equal(await captions.first().textContent(), '等待新的额度窗口');
  assert.equal(await lower.locator('.ring-pace-pointer').count(), 1);
  await publish({ status: 'online', codexShort: { ...short, remainingPercent: 100 }, quota: { ...quota, resetsAt: null } });
  await page.getByText('等待服务返回', { exact: true }).waitFor();
  assert.equal(await upper.locator('.ring-pace-pointer').count(), 1);
  assert.equal(await lower.locator('.ring-pace-pointer').count(), 0);
  assert.equal(await page.locator('.overlay-status').textContent(), '');
  await publish({ codexShort: null, quota });
  await upper.waitFor({ state: 'detached' });
  assert.equal(await pointers.count(), 1);
}

async function verifySubscriptionRotation(browser) {
  const page = await browser.newPage({ viewport: { width: 176, height: 176 }, deviceScaleFactor: 1 });
  try {
    await page.route('https://codex-resets.com/**', route => route.abort());
    await page.clock.install();
    await page.goto('http://127.0.0.1:1420/?view=overlay&demo=1&subscriptions=1&extra=1');
    const front = page.locator('.ring-eyebrow');
    const extraPointer = page.locator('.ring-extra-reset-pointer');
    const agy = page.locator('.quota-badge--antigravity');
    const grok = page.locator('.quota-badge--grok');
    await agy.waitFor();
    assert.equal(await front.textContent(), 'Codex');
    await extraPointer.waitFor();
    assert.equal(await page.locator('.ring-pace-pointer').count(), 2);
    assert.equal(await page.locator('.ring-arc--primary .ring-extra-reset-pointer').count(), 1);
    assert.match(await page.locator('.ring-caption').first().textContent(), /^\d+时\d+分后重置$/);
    assert.match(await page.locator('.ring-caption').last().textContent(), /后额外重置$/);
    assert.equal(await agy.locator('.quota-badge-track').count(), 2);
    assert.equal(await grok.locator('.quota-badge-track').count(), 1);
    const agyBox = await agy.boundingBox();
    const grokBox = await grok.boundingBox();
    assert.equal(agyBox.width, 28);
    assert.equal(agyBox.x, grokBox.x);
    // 以三角形最远的底角和描边计算整圈旋转所需的空间。
    const pointerRadius = await agy.locator('.quota-badge-pointer').first().evaluate(pointer => {
      const svg = pointer.ownerSVGElement;
      if (getComputedStyle(svg).overflow !== 'visible') return 0;
      const center = svg.viewBox.baseVal.width / 2;
      const { x, y } = pointer.getBBox();
      return Math.hypot(center - x, center - y) + parseFloat(getComputedStyle(pointer).strokeWidth) / 2;
    });
    assert.ok(pointerRadius > agyBox.width / 2, '指针应显示在角标外侧');
    for (const box of [agyBox, grokBox]) {
      const x = box.x + box.width / 2, y = box.y + box.height / 2;
      assert.ok(Math.min(x, y, 176 - x, 176 - y) >= pointerRadius, '圈外指针不得被窗口裁切');
      assert.ok(Math.hypot(x - 88, y - 88) - pointerRadius > 77, '角标和指针不得覆盖主圆盘');
    }
    assert.ok(agyBox.y < 88 && grokBox.y > 88);
    assert.equal(await page.locator('.overlay-widget').evaluate(element => element.getBoundingClientRect().width), 168);
    assert.ok(await page.locator('.quota-badge img').evaluateAll(images => images.every(image => image.complete && image.naturalWidth > 0)));
    await page.screenshot({ path: path.join(output, 'subscription-overlay-100-percent.png'), omitBackground: true });
    await grok.hover();
    const tooltip = await page.getByRole('tooltip').boundingBox();
    assert.ok(tooltip.y >= 0 && tooltip.y + tooltip.height <= 176, '下角标的提示完全可见');
    await agy.hover();
    await page.getByRole('tooltip').getByText(/5 小时 39%/).waitFor();
    const pointerAngles = locator => locator.evaluateAll(paths => paths.map(path => path.transform.baseVal.getItem(0).angle));
    const mainPointers = page.locator('.ring-pace-pointer');
    const agyPointers = agy.locator('.quota-badge-pointer');
    const before = await pointerAngles(mainPointers);
    const badgeBefore = await pointerAngles(agyPointers);
    // 演示短窗已过 3 小时，周窗已过 4 天。两侧间隙为圈外指针预留空间。
    const topSweep = (360 - 2 * 28) * .4;
    const bottomSweep = (360 - 2 * 28) * .6;
    assert.equal(badgeBefore.length, 2);
    assert.ok(Math.abs(badgeBefore[0] - topSweep * (3 / 5 - .5)) < .05);
    assert.ok(Math.abs(badgeBefore[1] - (180 + bottomSweep * (4 / 7 - .5))) < .01);
    const grokAngles = await pointerAngles(grok.locator('.quota-badge-pointer'));
    assert.equal(grokAngles.length, 1);
    assert.ok(Math.abs(grokAngles[0] - 360 * 4 / 7) < .01, '单窗口角标按整圈计算时间');
    await page.clock.fastForward(60_000);
    assert.equal(await front.textContent(), 'Codex', '查看角标详情时暂停轮播');
    const after = await pointerAngles(mainPointers);
    const badgeAfter = await pointerAngles(agyPointers);
    assert.ok(Math.abs(badgeAfter[0] - badgeBefore[0] - topSweep / 300) < .02, '悬停时角标短窗指针继续前进');
    assert.ok(Math.abs(badgeAfter[1] - badgeBefore[1] - bottomSweep / 10080) < .005, '角标周窗指针独立推进');
    assert.ok(Math.abs(after[0] - before[0] - 134.4 / 300) < .02, '五小时指针按分钟推进');
    assert.ok(Math.abs(after[1] - before[1] - 201.6 / 10080) < .005, '周指针保持自己的速度');
    await page.mouse.move(123, 78);
    await page.getByRole('tooltip').waitFor({ state: 'detached' });
    await page.clock.fastForward(12_100);
    await page.getByRole('img', { name: 'Antigravity 5 小时剩余 39%，7 天剩余 95%' }).waitFor();
    assert.equal(await page.locator('.ring-pace-pointer').count(), 2);
    assert.equal(await extraPointer.count(), 0);
    assert.equal(await page.locator('.quota-badge--codex .quota-badge-track').count(), 2);
    await page.clock.fastForward(12_100);
    await page.getByRole('img', { name: 'Grok 剩余 82%' }).waitFor();
    assert.equal(await extraPointer.count(), 0);
    assert.equal(await page.locator('.ring-pace-pointer').count(), 1);
    assert.equal(await page.locator('.ring-track').count(), 1);
    assert.equal(await page.locator('.session-badge').count(), 2);
    await page.clock.fastForward(12_100);
    await page.getByRole('img', { name: 'Codex 5 小时剩余 61%，7 天剩余 73%' }).waitFor();
    await extraPointer.waitFor();
    await page.getByRole('button', { name: /Grok.*82%/ }).click();
    await page.getByRole('img', { name: 'Grok 剩余 82%' }).waitFor();
    assert.equal(await grok.count(), 0, '点击的品牌已从后台进入主圆环');
    assert.equal(await page.locator('.quota-badge--codex').count(), 1);
    assert.equal(await extraPointer.count(), 0, '切到其他订阅时移除 Codex 的额外重置指针');
    await agy.click();
    await page.getByRole('img', { name: 'Antigravity 5 小时剩余 39%，7 天剩余 95%' }).waitFor();
    assert.equal(await page.locator('.ring-pace-pointer').count(), 2, '手动选择同样切回双指针');
    await page.evaluate(async () => {
      const api = await import('/src/lib/api.ts');
      const { settings } = await api.getSnapshot();
      await api.updateSettings({ ...settings, fiveHourShare: 65 });
    });
    for (const selector of ['.ring-track', '.quota-badge--codex .quota-badge-track']) {
      const [top, bottom] = await page.locator(selector).evaluateAll(arcs => arcs.map(arc => 36000 / arc.pathLength.baseVal));
      assert.ok(Math.abs(top / (top + bottom) - .65) < .001, '主环与角标使用相同的五小时占比');
    }
    await page.evaluate(async () => {
      const api = await import('/src/lib/api.ts');
      const { settings } = await api.getSnapshot();
      await api.updateSettings({ ...settings, showWeeklyQuota: false });
    });
    const codex = page.locator('.quota-badge--codex');
    assert.equal(await codex.locator('.quota-badge-track').getAttribute('pathLength'), '100');
    const [shortAngle] = await pointerAngles(codex.locator('.quota-badge-pointer'));
    assert.equal(await codex.locator('.quota-badge-pointer').count(), 1);
    assert.ok(Math.abs(shortAngle - 360 * 181 / 300) < .05, '只显示短窗时指针改用整圈');
    assert.doesNotMatch(await codex.getAttribute('aria-label'), /7 天/);
    await codex.click();
    await page.getByRole('img', { name: 'Codex 剩余 61%' }).waitFor();
    assert.equal(await extraPointer.count(), 0);
    assert.doesNotMatch(await page.locator('.overlay-widget').getAttribute('title'), /额外重置|7 天/);
    await grok.click();
    await page.getByRole('img', { name: 'Grok 剩余 82%' }).waitFor();
    assert.equal(await page.locator('.ring-track').getAttribute('pathLength'), '100');
  } finally {
    await page.close();
  }
}

// 发布页只从 dist 加载，响应头使用当前 Tauri CSP，覆盖 Vite 开发模式看不到的限制。
async function verifyProductionCsp(browser) {  const repo = fileURLToPath(new URL('../../', import.meta.url));
  const config = JSON.parse(await fs.readFile(path.join(repo, 'src-tauri/tauri.conf.json'), 'utf8'));
  const csp = config.app.security.csp;
  assert.equal(typeof csp, 'string');
  const dist = path.resolve(repo, 'src-tauri', config.build.frontendDist);
  await fs.access(path.join(dist, 'index.html'));
  const mime = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8', '.svg': 'image/svg+xml', '.png': 'image/png' };
  const server = createServer(async (request, response) => {
    try {
      const pathname = decodeURIComponent(new URL(request.url, 'http://127.0.0.1').pathname);
      const file = path.resolve(dist, `.${pathname === '/' ? '/index.html' : pathname}`);
      if (!file.startsWith(`${dist}${path.sep}`)) { response.writeHead(403); response.end(); return; }
      const content = await fs.readFile(file);
      response.writeHead(200, { 'Content-Type': mime[path.extname(file)] ?? 'application/octet-stream', 'Content-Security-Policy': csp, 'Cache-Control': 'no-store' });
      response.end(content);
    } catch {
      response.writeHead(404, { 'Content-Security-Policy': csp });
      response.end();
    }
  });
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(0, '127.0.0.1', resolve); });
  const context = await browser.newContext({ viewport: { width: 176, height: 176 } });
  try {
    await context.addInitScript(() => {
      const probe = { violations: [], renders: [], blobsCreated: 0, blobsRevoked: 0 };
      window.__trayCspProbe = probe;
      document.addEventListener('securitypolicyviolation', event => {
        probe.violations.push({ directive: event.effectiveDirective, blockedURI: event.blockedURI });
      });
      const create = URL.createObjectURL, revoke = URL.revokeObjectURL;
      URL.createObjectURL = function (blob) { probe.blobsCreated++; return create.call(this, blob); };
      URL.revokeObjectURL = function (url) { probe.blobsRevoked++; return revoke.call(this, url); };
      const read = CanvasRenderingContext2D.prototype.getImageData;
      CanvasRenderingContext2D.prototype.getImageData = function (...args) {
        const image = read.apply(this, args);
        if (this.canvas.width === 64 && this.canvas.height === 64) {
          let opaque = 0, darkCenter = 0;
          for (let index = 0; index < image.data.length; index += 4) {
            if (image.data[index + 3] > 0) opaque++;
            if (image.data[index + 3] > 0 && image.data[index] < 110 && image.data[index + 1] < 150) darkCenter++;
          }
          probe.renders.push({ bytes: image.data.length, transparentCorner: image.data[3] === 0, typed: image.data instanceof Uint8ClampedArray, opaque, darkCenter });
        }
        return image;
      };
    });
    const productionPage = await context.newPage();
    await productionPage.clock.install({ time: new Date('2026-11-14T00:00:00Z') });
    await productionPage.clock.pauseAt(new Date('2026-11-14T00:00:01Z'));
    const runtimeErrors = [];
    productionPage.on('pageerror', error => runtimeErrors.push(error.message));
    const address = server.address();
    const response = await productionPage.goto(`http://127.0.0.1:${address.port}/?view=overlay&demo=1`);
    assert.equal(response.headers()['content-security-policy'], csp);
    await productionPage.getByRole('img', { name: '4 个正在工作中的会话' }).waitFor();
    // 不手动调用渲染 helper，必须由发布包 Overlay 自己生成真实 RGBA。
    await productionPage.waitForFunction(() => window.__trayCspProbe.renders.some(render => render.bytes === 16384 && render.darkCenter > 100));
    const probe = await productionPage.evaluate(() => window.__trayCspProbe);
    assert.deepEqual(probe.violations, []);
    assert.deepEqual(runtimeErrors, []);
    assert.ok(probe.blobsCreated > 0);
    assert.equal(probe.blobsCreated, probe.blobsRevoked);
    assert.ok(probe.renders.some(render => render.typed && render.transparentCorner && render.opaque > 1000));
    await productionPage.screenshot({ path: path.join(output, 'production-csp-overlay.png'), omitBackground: true });
    assert.equal(await productionPage.locator('.ring-caption').textContent(), '3天后重置');
    const pointer = productionPage.locator('.ring-pace-pointer');
    const pointerBefore = await pointer.getAttribute('transform');
    await productionPage.clock.fastForward(3600_000);
    await productionPage.getByText('2天23小时后重置', { exact: true }).waitFor();
    assert.notEqual(await pointer.getAttribute('transform'), pointerBefore);
    assert.equal(await productionPage.evaluate(() => window.__trayCspProbe.renders.length), probe.renders.length);
    await productionPage.clock.fastForward(65 * 3600_000);
    await productionPage.getByText('6时0分后重置', { exact: true }).waitFor();
    await productionPage.clock.fastForward(6 * 3600_000);
    await productionPage.getByText('等待新的额度窗口', { exact: true }).waitFor();
    assert.equal(await productionPage.locator('.ring-pace-pointer').count(), 0);
    assert.equal(await productionPage.locator('.overlay-status').textContent(), '');
    // 演示模式下的额外重置不发起请求，同时确认发布 CSP 允许该功能正常渲染。
    const extraPage = await context.newPage();
    await extraPage.clock.install({ time: new Date('2026-12-02T06:00:00Z') });
    await extraPage.clock.pauseAt(new Date('2026-12-02T06:00:01Z'));
    const extraErrors = [];
    extraPage.on('pageerror', error => extraErrors.push(error.message));
    await extraPage.goto(`http://127.0.0.1:${address.port}/?view=overlay&demo=1&extra=1`);
    await extraPage.waitForFunction(() => document.querySelector('.ring-caption')?.classList.contains('ring-caption--extra'));
    assert.match(await extraPage.locator('.ring-caption').textContent(), /^(\d+天)?\d+小时后额外重置$/);
    await extraPage.locator('.ring-extra-reset-pointer').waitFor();
    await extraPage.clock.fastForward(20 * 3600_000 + 60_000);
    await extraPage.getByText('5时59分后额外重置', { exact: true }).waitFor();
    await extraPage.screenshot({ path: path.join(output, 'production-csp-overlay-extra.png'), omitBackground: true });
    await extraPage.clock.fastForward(60_000);
    await extraPage.getByText('5时58分后额外重置', { exact: true }).waitFor();
    await extraPage.clock.fastForward(358 * 60_000);
    await extraPage.getByText('等待额外重置生效', { exact: true }).waitFor();
    assert.equal(await extraPage.locator('.ring-extra-reset-pointer').count(), 0);
    assert.deepEqual((await extraPage.evaluate(() => window.__trayCspProbe)).violations, []);
    assert.deepEqual(extraErrors, []);
    return { cspViolations: probe.violations.length, automaticRgbaBytes: probe.renders.at(-1).bytes, blobsRevoked: probe.blobsRevoked };
  } finally {
    await context.close();
    await new Promise(resolve => { server.close(resolve); server.closeAllConnections(); });
  }
}

const browser = await chromium.launch({ executablePath, headless: true, args: ['--no-sandbox'] });
try {
  await verifySessionDetails(browser);
  await verifySubscriptionRotation(browser);
  await verifyExtraReset(browser);
  const page = await browser.newPage({ viewport: { width: 1040, height: 760 }, deviceScaleFactor: 1 });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.goto('http://127.0.0.1:1420/?demo=1');
  await page.getByRole('img', { name: /最近 24 小时/ }).waitFor();
  const slider = page.getByRole('slider', { name: '5 小时占比' });
  await slider.scrollIntoViewIfNeeded();
  const bounds = await slider.boundingBox();
  const sliderY = bounds.y + bounds.height / 2;
  await page.mouse.move(bounds.x + bounds.width / 3, sliderY);
  await page.mouse.down();
  await page.mouse.move(bounds.x + bounds.width * .75, sliderY, { steps: 6 });
  await page.mouse.up();
  assert.ok(Number(await slider.inputValue()) > 50);
  await page.getByRole('button', { name: '保存设置' }).click();
  await page.getByText('悬浮窗设置已保存。').waitFor();
  const share = await page.evaluate(async () => (await (await import('/src/lib/api.ts')).getSnapshot()).settings.fiveHourShare);
  assert.equal(share, Number(await slider.inputValue()));
  await page.evaluate(() => window.scrollTo(0, 0));
  assert.equal(await page.locator('.legend-gap').count(), 0);
  assert.equal(await page.getByText('采样间隙', { exact: true }).count(), 0);
  const historyFixture = process.env.BROWSER_HISTORY_FIXTURE ? JSON.parse(await fs.readFile(process.env.BROWSER_HISTORY_FIXTURE, 'utf8')) : null;
  await page.clock.setFixedTime(new Date(2026, 11, 12, 9));
  await page.evaluate(async historyFixture => {
    const reactModule = await import('/node_modules/.vite/deps/react.js');
    const React = reactModule.default ?? reactModule;
    const clientModule = await import('/node_modules/.vite/deps/react-dom_client.js');
    const { createRoot } = clientModule.default ?? clientModule;
    const { HistoryChart } = await import('/src/components/HistoryChart.tsx');
    document.querySelector('.dashboard').style.display = 'none';
    function drawHistory(id, points) {
      const container = document.createElement('section');
      container.id = id;
      container.style.cssText = 'padding:30px;background:#fffefa;width:1040px';
      document.body.append(container);
      createRoot(container).render(React.createElement(HistoryChart, { points, hours: 24, until: now, loading: false, selection: null }));
    }
    const now = Math.floor(Date.now() / 1000);
    const offsets = [[0, 65, 'a'], [180, 65, 'a'], [240, 65, 'b'], [300, 65, 'b'], [360, 64, 'c'], [420, 64, 'd'], [540, 64, 'd'], [600, 64, 'e'], [780, 64, 'e'], [840, 64, 'f'], [960, 64, 'f'], [1200, 62, 'f'], [1440, 61, 'f'], [1500, 60, 'f'], [1560, 60, 'g'], [1740, 60, 'g']];
    const points = historyFixture ?? offsets.map(([offset, remainingPercent, segment]) => ({ recordedAt: now - 1740 + offset, remainingPercent, segment, resetsAt: now + 86400, windowMinutes: 10080 }));
    drawHistory('gap-fixture', points);
    drawHistory('flat-fixture', [[86400, 100], [3600, 100], [3540, 20], [60, 20]].map(([ago, remainingPercent], index) =>
      ({ recordedAt: now - ago, remainingPercent, clipped: index === 0, segment: 'a', resetsAt: null, windowMinutes: 10080 })));
    drawHistory('usage-fixture', [[8, 90], [2.5, 89], [0, 89]].map(([ago, remainingPercent]) =>
      ({ recordedAt: now - ago * 3600, remainingPercent, segment: 'a', resetsAt: null, windowMinutes: 10080 })));
  }, historyFixture);
  await page.locator('#gap-fixture .history-line').waitFor({ state: 'attached' });
  assert.equal(await page.locator('#gap-fixture .history-line').count(), 1);
  assert.equal(await page.locator('#gap-fixture .history-area').count(), 1);
  assert.equal(await page.locator('#gap-fixture .history-gap').count(), 0);
  assert.equal(await page.locator('#gap-fixture [stroke-dasharray]').count(), 0);
  const continuousCheck = await page.locator('#gap-fixture .history-line').evaluate(path => {
    const d = path.getAttribute('d');
    return { moves: (d.match(/M/g) ?? []).length, cubic: d.includes('C'), solid: getComputedStyle(path).strokeDasharray === 'none' };
  });
  assert.deepEqual(continuousCheck, { moves: 1, cubic: true, solid: true });
  await page.locator('#gap-fixture').screenshot({ path: path.join(output, 'history-continuous.png') });

  // 按实际渲染位置检查，避免提示框盖住选中点及其附近的水平线。
  async function checkChartTooltip(chart) {
    const bounds = await chart.boundingBox();
    const marker = await chart.locator('g circle').boundingBox();
    const box = await chart.locator('..').locator('.chart-tooltip').boundingBox();
    assert.ok(box.y + box.height < marker.y || box.y > marker.y + marker.height, '提示框须避开选中余量所在的高度');
    const cursorX = marker.x + marker.width / 2;
    assert.ok(box.x <= cursorX && cursorX <= box.x + box.width, '提示框须对准游标');
    assert.ok(box.x >= bounds.x && box.x + box.width <= bounds.x + bounds.width
      && box.y >= bounds.y && box.y + box.height <= bounds.y + bounds.height, '提示框须完整留在图内');
  }

  // 长平台从范围左端延伸到最后一次确认。绘图裁切点不应被当成一次同步。
  const flat = page.locator('#flat-fixture .history-chart');
  await flat.waitFor();
  const level = await flat.locator('.history-line').evaluate(path =>
    [0, 400, 800].map(distance => path.getPointAtLength(distance).y));
  assert.ok(level.every(y => Math.abs(y - level[0]) < 0.01));
  await flat.press('Home');
  const selected = flat.locator('g circle');
  assert.ok(Number(await selected.getAttribute('cx')) > 800, 'Home 跳到首个真实采样');
  await checkChartTooltip(flat);
  const flatTime = page.locator('#flat-fixture .chart-tooltip span');
  await flat.hover({ position: { x: 120, y: 30 } });
  const earlyTime = await flatTime.textContent();
  assert.ok(Number(await selected.getAttribute('cx')) < 150, '跨过左边界的水平段也能悬停');
  await flat.hover({ position: { x: 480, y: 30 } });
  assert.notEqual(await flatTime.textContent(), earlyTime);
  assert.match(await page.locator('#flat-fixture .chart-tooltip').textContent(), /剩余 100%/);
  await checkChartTooltip(flat);
  await flat.press('End');
  await checkChartTooltip(flat);

  // 矮窗口的 SVG 有水平留白。按曲线的实际跨度在 01:00～09:00 内移动鼠标。
  await page.setViewportSize({ width: 1040, height: 620 });
  const usage = page.locator('#usage-fixture .history-chart');
  const tooltip = page.locator('#usage-fixture .chart-tooltip');
  await usage.scrollIntoViewIfNeeded();
  const plot = await usage.locator('.history-line').boundingBox();
  const hoverHour = hour => page.mouse.move(plot.x + plot.width * (hour - 1) / 8, plot.y + 10);
  // 鼠标移动返回时，React 可能还没把这次悬停的读数绘制出来。
  await hoverHour(6.1);
  await tooltip.filter({ hasText: /06:0\d剩余 90%/ }).waitFor();
  await checkChartTooltip(usage);
  await hoverHour(6.6);
  await tooltip.filter({ hasText: /06:3\d剩余 89%/ }).waitFor();
  await usage.press('ArrowLeft');
  assert.match(await tooltip.textContent(), /06:30剩余 89%/);
  await usage.press('ArrowRight');
  assert.match(await tooltip.textContent(), /09:00剩余 89%/);
  await checkChartTooltip(usage);
  await usage.press('Escape');
  assert.ok(await tooltip.isHidden());

  await page.setViewportSize({ width: 176, height: 176 });
  await page.goto('http://127.0.0.1:1420/?view=overlay&demo=1');
  await page.getByRole('img', { name: '4 个正在工作中的会话' }).waitFor();
  await page.getByRole('img', { name: '2 个本次启动后完成且回执未读的会话' }).waitFor();
  await page.screenshot({ path: path.join(output, 'overlay-badges.png'), omitBackground: true });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 176);
  assert.equal(await page.evaluate(() => document.documentElement.scrollHeight), 176);
  const unrelatedRenders = await page.evaluate(async () => {
    await document.fonts.ready;
    await new Promise(resolve => setTimeout(resolve, 40));
    const originalCreate = URL.createObjectURL;
    let created = 0;
    URL.createObjectURL = blob => { created++; return originalCreate.call(URL, blob); };
    try {
      const api = await import('/src/lib/api.ts');
      await api.setLocked(true);
      await api.setLocked(false);
      await new Promise(resolve => setTimeout(resolve, 40));
      return created;
    } finally { URL.createObjectURL = originalCreate; }
  });
  assert.equal(unrelatedRenders, 0);
  const tray = await page.evaluate(async () => {
    const { renderTrayImage, serializeTraySvg } = await import('/src/lib/trayImage.ts');
    const source = document.querySelector('.quota-ring > svg');
    const svg = serializeTraySvg(source, 73, false);
    const rgba = await renderTrayImage(source, 73, false);
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 64;
    canvas.id = 'tray-preview';
    canvas.style.cssText = 'position:fixed;top:0;left:0;width:64px;height:64px;z-index:10';
    const context = canvas.getContext('2d');
    context.putImageData(new ImageData(rgba, 64, 64), 0, 0);
    document.body.append(canvas);
    let darkCenter = 0, greenRing = 0;
    for (let y = 0; y < 64; y++) for (let x = 0; x < 64; x++) {
      const offset = (y * 64 + x) * 4;
      if (rgba[offset + 3] === 0) continue;
      if (x > 10 && x < 54 && y > 15 && y < 49 && rgba[offset] < 110 && rgba[offset + 1] < 150) darkCenter++;
      if (rgba[offset + 1] > rgba[offset] + 25 && rgba[offset + 1] > rgba[offset + 2]) greenRing++;
    }
    const originalCreate = URL.createObjectURL, originalRevoke = URL.revokeObjectURL;
    let created = 0, revoked = 0, abortName = '';
    const controller = new AbortController();
    URL.createObjectURL = blob => { created++; const url = originalCreate.call(URL, blob); queueMicrotask(() => controller.abort()); return url; };
    URL.revokeObjectURL = url => { revoked++; return originalRevoke.call(URL, url); };
    try { await renderTrayImage(source, 73, false, controller.signal); }
    catch (error) { abortName = error.name; }
    finally { URL.createObjectURL = originalCreate; URL.revokeObjectURL = originalRevoke; }
    const trayScale = new DOMParser().parseFromString(svg, 'image/svg+xml').querySelector('.ring-window-scale');
    return { length: rgba.length, typed: rgba instanceof Uint8ClampedArray, alphaCorner: rgba[3], darkCenter, greenRing, svg, hasScale: trayScale !== null, fontAvailable: document.fonts.check('700 82px Arial'), created, revoked, abortName };
  });
  assert.equal(tray.length, 64 * 64 * 4);
  assert.equal(tray.typed, true);
  assert.equal(tray.alphaCorner, 0);
  assert.ok(tray.darkCenter > 100);
  assert.ok(tray.greenRing > 100);
  assert.equal(tray.hasScale, false);
  assert.equal(tray.fontAvailable, true);
  assert.match(tray.svg, /url\(#/);
  assert.doesNotMatch(tray.svg, /url\(["']?https?:/);
  assert.match(tray.svg, />73<\/text>/);
  assert.equal(tray.created, 1);
  assert.equal(tray.revoked, 1);
  assert.equal(tray.abortName, 'AbortError');
  await page.locator('#tray-preview').screenshot({ path: path.join(output, 'tray-64.png'), omitBackground: true });
  await page.locator('#tray-preview').evaluate(element => element.remove());

  await page.evaluate(async () => {
    const reactModule = await import('/node_modules/.vite/deps/react.js');
    const React = reactModule.default ?? reactModule;
    const clientModule = await import('/node_modules/.vite/deps/react-dom_client.js');
    const { createRoot } = clientModule.default ?? clientModule;
    const { SessionBadge } = await import('/src/components/SessionBadge.tsx');
    const fixture = document.createElement('div');
    fixture.id = 'badge-fixture';
    document.body.append(fixture);
    createRoot(fixture).render(React.createElement(React.Fragment, null,
      React.createElement(SessionBadge, { count: 0, kind: 'working' }),
      React.createElement(SessionBadge, { count: null, kind: 'completed' }),
      React.createElement(SessionBadge, { count: 100, kind: 'working' })));
  });
  await page.locator('#badge-fixture .session-badge').waitFor();
  assert.equal(await page.locator('#badge-fixture .session-badge').count(), 1);
  assert.equal(await page.locator('#badge-fixture .session-badge').textContent(), '99+');
  await page.route('https://codex-resets.com/**', route => route.fulfill({
    status: 200,
    contentType: 'application/json',
    body: JSON.stringify({ data: { latest_reset: null, scheduled_reset: null, active_watch: null, stats: {} }, meta: { api_version: 'v1', generated_at: '' } }),
  }));
  await page.goto('http://127.0.0.1:1420/?view=overlay');
  await page.getByRole('img', { name: 'Weekly 额度尚未同步' }).waitFor();
  assert.equal(await page.locator('.session-badge').count(), 0);
  assert.deepEqual(errors, []);
  const productionCsp = await verifyProductionCsp(browser);
  console.log(JSON.stringify({ status: 'passed', productionCsp, continuousPaths: 1, trayBytes: tray.length, darkCenter: tray.darkCenter, greenRing: tray.greenRing, abortedBlobRevoked: true, output }));
} finally { await browser.close(); }

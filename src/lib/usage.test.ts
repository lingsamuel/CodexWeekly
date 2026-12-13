import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { UsageSession } from './types.ts';
import * as usage from './usage.ts';
import * as details from './sessionDetails.ts';

function session(id: string, createdMs: number | null, projectGroupKey = 'web'): UsageSession {
  return {
    detail: { id, title: null, project: '工作区', projectGroupKey, workingDirectory: null, completionId: null },
    createdMs, firstMs: 100, lastMs: 110, messages: 1,
    input: 30, cached: 10, output: 20, reasoning: 5, agentTokens: 30, total: 50,
  };
}

test('选区内有活动的会话全部参与，创建时间缺失不归类，起点算新建', () => {
  const rows = [session('A', 100), session('B', null), { ...session('C', 99), messages: 0 }];
  const summary = usage.summarizeUsage(rows, 100, 200);
  assert.equal(summary.created, 1);
  assert.equal(summary.continued, 1);
  assert.equal(summary.messages, 2);
  assert.equal(summary.total, 150);
  assert.equal(summary.average, 75);
});

test('输入和输出已经包含缓存、推理和子代理，缓存率按合计计算，排序不改变原始数据', () => {
  const rows = [session('A', 100), { ...session('B', 99), total: 100, input: 70, cached: 70, output: 30 }];
  const summary = usage.summarizeUsage(rows, 100, 200);
  assert.equal(summary.total, 150);
  assert.equal(summary.input, 100);
  assert.equal(summary.output, 50);
  assert.equal(summary.cacheRate, 80);
  assert.deepEqual(summary.sessions.map(row => row.detail.id), ['B', 'A']);
  assert.equal(rows[0].detail.id, 'A');
});

test('只有跨日执行的输出时保留用量，没有输入和消息时两个比率均无值', () => {
  const summary = usage.summarizeUsage([
    { ...session('A', 99), messages: 0, total: 20, input: 0, cached: 0, agentTokens: 0 },
  ], 100, 200);
  assert.equal(summary.total, 20);
  assert.equal(summary.cacheRate, null);
  assert.equal(summary.average, null);
});

test('按项目标识分组，保留同名项目、未命名和工作目录回退规则', () => {
  const a = session('A', 100);
  const b = session('B', 100, 'backend');
  const c = session('C', 100);
  const d = session('D', 100, 'directory');
  d.detail.project = null;
  d.detail.workingDirectory = '/home/dev';
  assert.deepEqual(details.groupProjects([a, b, c, d]).map(([key, project]) => [
    key, project.name, project.sessions.map(item => item.detail.id),
  ]), [['web', '工作区', ['A', 'C']], ['backend', '工作区', ['B']], ['directory', '工作目录 · /home/dev', ['D']]]);
  assert.equal(details.sessionTitle(a.detail), '未命名会话');
});

const noTokens = { ...session('A', 110), total: 0, input: 0, cached: 0, output: 0, reasoning: 0, agentTokens: 0 };

test('日志缺失的会话仍有消息，选区和项目不能将待确认的用量算作零', () => {
  const rows = [{ ...noTokens, incomplete: true }];
  const report = usage.summarizeUsage(rows, 100, 200);
  assert.equal(report.created, 1);
  assert.equal(report.messages, 1);
  assert.equal(report.total, null);
  assert.equal(report.input, null);
  assert.equal(report.output, null);
  assert.equal(report.average, null);
  assert.equal(usage.sumTokens(rows).total, null);
});

test('可确认的部分用量正常合计，完整的纯消息会话保留真实零消耗', () => {
  const complete = usage.summarizeUsage([noTokens], 100, 200);
  assert.equal(complete.total, 0);
  assert.equal(complete.average, 0);
  const mixed = usage.summarizeUsage([{ ...noTokens, incomplete: true }, session('B', 100)], 100, 200);
  assert.equal(mixed.total, 50);
  assert.equal(mixed.incomplete, true);
  assert.equal(mixed.messages, 2);
  assert.equal(mixed.average, 25);
  assert.deepEqual(usage.sumTokens([{ ...session('B', 100), incomplete: true }]), { total: 50, incomplete: true });
});

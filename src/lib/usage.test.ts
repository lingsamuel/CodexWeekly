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
    breakdown: [{ model: 'gpt-5', effort: 'high', messages: 1, total: 50, agentTokens: 30, incomplete: false, estimatedQuota: null, estimatedTokens: 0 }],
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

const switched = {
  ...session('B', 100), messages: 3,
  breakdown: [
    { estimatedQuota: null, estimatedTokens: 0, model: 'gpt-5', effort: 'high', messages: 1, total: 5, agentTokens: 0, incomplete: false },
    { estimatedQuota: null, estimatedTokens: 0, model: 'gpt-5', effort: 'xhigh', messages: 2, total: 15, agentTokens: 0, incomplete: false },
    { estimatedQuota: null, estimatedTokens: 0, model: 'mini', effort: 'high', messages: 0, total: 30, agentTokens: 30, incomplete: false },
  ],
};

test('同一会话切换档位后在模型组内只计一次，按组内贡献排序，子代理保留自己的模型', () => {
  const groups = usage.groupUsage([switched, session('A', 99)], 'model');
  assert.deepEqual(groups.map(g => [g.name, g.sessions.length, g.messages, g.total]), [
    ['gpt-5', 2, 4, 70], ['mini', 1, 0, 30],
  ]);
  assert.deepEqual(groups[0].sessions.map(row => [row.detail.id, row.messages, row.total, row.agentTokens]), [
    ['A', 1, 50, 30], ['B', 3, 20, 0],
  ]);
  assert.equal(groups[1].sessions[0].agentTokens, 30);
});

test('项目按合计排序，同名项目单列，组内仍可展开原会话详情', () => {
  const largest = session('C', 99, 'backend');
  largest.input = 60;
  largest.total = largest.breakdown[0].total = 80;
  const first = session('A', 98);
  first.input = 20;
  first.total = first.breakdown[0].total = 40;
  const rows = [largest, first, switched];
  const groups = usage.groupUsage(rows, 'project');
  assert.deepEqual(groups.map(g => [g.key, g.sessions.length, g.messages, g.total]), [
    ['web', 2, 4, 90], ['backend', 1, 1, 80],
  ]);
  assert.equal(groups[0].mode, 'project');
  assert.deepEqual(groups[0].sessions.map(s => s.breakdown), [switched.breakdown, first.breakdown]);
  assert.deepEqual(rows, [largest, first, switched]);
});

test('模型、档位及其组合按用量降序排列，跨组会话不增加概览，切换分组不改变明细', () => {
  const rows = [switched, session('A', 99)];
  const original = structuredClone(rows);
  const expected = {
    model: [70, 30],
    effort: [85, 15],
    combination: [55, 30, 15],
  };
  for (const mode of ['model', 'effort', 'combination'] as const) {
    const groups = usage.groupUsage(rows, mode);
    assert.deepEqual(groups.map(group => group.total), expected[mode]);
    assert.equal(groups.reduce((sum, group) => sum + group.messages, 0), 4);
    assert.equal(groups[0].sessions.length, 2);
  }
  assert.deepEqual(rows, original);
  assert.equal(usage.summarizeUsage(rows, 100, 200).sessions.length, 2);
});

test('未知模型与未知档位分别归组，缺失用量不抹去已确认的值或纯消息组的零消耗', () => {
  const rows = [{ ...noTokens, incomplete: true, messages: 2, breakdown: [
    { estimatedQuota: null, estimatedTokens: 0, model: null, effort: 'high', messages: 1, total: 0, agentTokens: 0, incomplete: true },
    { estimatedQuota: null, estimatedTokens: 0, model: 'gpt-5', effort: null, messages: 1, total: 0, agentTokens: 0, incomplete: false },
  ] }, session('B', 99)];
  assert.deepEqual(usage.groupUsage(rows, 'combination').map(g => [g.name, g.total]), [
    ['gpt-5 × high', 50], ['未知 × high', null], ['gpt-5 × 未知', 0],
  ]);
  assert.deepEqual(usage.groupUsage(rows, 'effort').map(g => [g.name, g.total, g.incomplete]), [
    ['high', 50, true], ['未知', 0, false],
  ]);
  assert.deepEqual(usage.groupUsage(rows, 'model').map(g => [g.name, g.messages, g.total]), [
    ['gpt-5', 2, 50], ['未知', 1, null],
  ]);
});

test('预估按组合加总，跨档位只合计当前模型，额度和 Token 可分别排序，部分覆盖不补齐', () => {
  const first = session('A', 100, 'second');
  first.breakdown[0] = { ...first.breakdown[0], estimatedQuota: 4, estimatedTokens: 50 };
  const mixed = { ...switched, breakdown: switched.breakdown.map((part, i) => ({
    ...part, estimatedQuota: [1, 2, null][i], estimatedTokens: i === 2 ? 0 : part.total,
  })) };
  const summary = usage.summarizeUsage([mixed, first], 100, 200);
  assert.equal(summary.estimatedQuota, 7);
  assert.equal(summary.estimatedTokens, 70);
  assert.deepEqual(summary.sessions.map(s => s.estimatedQuota), [3, 4]);
  for (const mode of ['project', 'model', 'effort', 'combination'] as const) {
    const groups = usage.groupUsage(summary.sessions, mode, 'quota');
    assert.equal(groups.reduce((sum, g) => sum + (g.estimatedQuota ?? 0), 0), 7);
    assert.equal(groups.reduce((sum, g) => sum + g.estimatedTokens, 0), 70);
  }
  const groups = usage.groupUsage(summary.sessions, 'model', 'quota');
  assert.deepEqual(groups[0].sessions.map(s => s.estimatedQuota), [4, 3]);
  assert.equal(groups[1].estimatedQuota, null);
  assert.equal(usage.groupUsage(summary.sessions, 'project', 'quota')[0].key, 'second');
  assert.equal(usage.summarizeUsage([noTokens], 100, 200).estimatedQuota, null);
});

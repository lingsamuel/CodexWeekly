import type { UsageSession } from './types.ts';

/** 同时用于项目和账号合计。缺失事件且没有可确认的用量时，不能把未读到的 Token 当成零。 */
export function sumTokens(rows: UsageSession[]) {
  const incomplete = rows.some(row => row.incomplete);
  const total = rows.reduce((sum, row) => sum + row.total, 0);
  return { total: incomplete && total === 0 ? null : total, incomplete };
}

/** 分别汇总当前账号和账号未确认的会话。子代理及缓存、推理均已包含在各项总量中。 */
export function summarizeUsage(rows: UsageSession[], startMs: number, endMs: number) {
  const { total, incomplete } = sumTokens(rows);
  let created = 0, continued = 0, messages = 0, input = 0, cached = 0, output = 0;
  for (const row of rows) {
    if (row.createdMs !== null) {
      if (row.createdMs < startMs) continued++;
      else if (row.createdMs < endMs) created++;
    }
    messages += row.messages;
    input += row.input;
    cached += row.cached;
    output += row.output;
  }
  return {
    sessions: [...rows].sort((a, b) => b.total - a.total),
    created, continued, messages, total, incomplete,
    input: total === null ? null : input,
    output: total === null ? null : output,
    cacheRate: input ? cached / input * 100 : null,
    average: messages && total !== null ? total / messages : null,
  };
}

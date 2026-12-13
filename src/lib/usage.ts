import type { UsageBreakdown, UsageSession } from './types.ts';
import { groupProjects } from './sessionDetails.ts';

/** 各级合计共用。缺失事件且没有可确认的用量时，不能把未读到的 Token 当成零。 */
export function sumTokens(rows: Pick<UsageSession, 'total' | 'incomplete'>[]) {
  const incomplete = rows.some(row => row.incomplete);
  const total = rows.reduce((sum, row) => sum + row.total, 0);
  return { total: incomplete && total === 0 ? null : total, incomplete };
}

type UsageGrouping = 'model' | 'effort' | 'combination';
type SessionContribution = Pick<UsageSession, 'detail' | 'messages' | 'total' | 'agentTokens' | 'incomplete'>;

/** 标识保留空值，只有展示时才把缺失的字段替换为「未知」。 */
export function usageDimension(part: UsageBreakdown, mode: UsageGrouping) {
  const fields = mode === 'combination' ? [part.model, part.effort] : [part[mode]];
  return { key: JSON.stringify(fields), name: fields.map(value => value ?? '未知').join(' × ') };
}

/** 会话、分组及展开明细均按已确认的用量降序排列，未知与零用量保留原有相对顺序。 */
export function byTokens(a: { total: number | null }, b: { total: number | null }) {
  return (b.total ?? 0) - (a.total ?? 0);
}

// 分组列表由本次查询新建，可就地排序。项目保留完整会话，其他分组只含该组内的贡献。
function groupTotals<T extends SessionContribution>(sessions: T[]) {
  const messages = sessions.reduce((sum, row) => sum + row.messages, 0);
  return { sessions: sessions.sort(byTokens), messages, ...sumTokens(sessions) };
}

/** 每次只传入同一账号范围的会话。先合并同组内的主会话，再按其在该组内的实际贡献排序。 */
export function groupUsage(rows: UsageSession[], mode: UsageGrouping | 'project') {
  if (mode === 'project') {
    return groupProjects(rows).map(([key, project]) => ({
      mode, key: key ?? 'unassigned', name: project.name, ...groupTotals(project.sessions),
    })).sort(byTokens);
  }
  const groups = new Map<string, { name: string; sessions: Map<string, SessionContribution> }>();
  for (const { detail, breakdown } of rows) {
    for (const part of breakdown) {
      const { key, name } = usageDimension(part, mode);
      let group = groups.get(key);
      if (!group) {
        group = { name, sessions: new Map() };
        groups.set(key, group);
      }
      let row = group.sessions.get(detail.id);
      if (!row) {
        row = { detail, messages: 0, total: 0, agentTokens: 0, incomplete: false };
        group.sessions.set(detail.id, row);
      }
      row.messages += part.messages;
      row.total += part.total;
      row.agentTokens += part.agentTokens;
      row.incomplete ||= part.incomplete;
    }
  }
  return [...groups].map(([key, group]) => ({
    mode, key, name: group.name, ...groupTotals([...group.sessions.values()]),
  })).sort(byTokens);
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
    sessions: [...rows].sort(byTokens),
    created, continued, messages, total, incomplete,
    input: total === null ? null : input,
    output: total === null ? null : output,
    cacheRate: input ? cached / input * 100 : null,
    average: messages && total !== null ? total / messages : null,
  };
}

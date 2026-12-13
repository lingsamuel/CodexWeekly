import type { SessionDetail } from './types.ts';

/** 气泡和用量列表只展示现有标题，缺失时不回退到消息正文。 */
export function sessionTitle(session: SessionDetail) {
  return session.title?.trim() || '未命名会话';
}

export function projectLabel(session: SessionDetail) {
  const project = session.project?.trim();
  if (project) return project;
  const directory = session.workingDirectory;
  return directory ? `工作目录 · ${directory}` : '未归属';
}

/** 按实际项目标识分组。同名项目可能来自不同目录，组内保持原来的展示顺序。 */
export function groupProjects<T extends { detail: SessionDetail }>(sessions: T[]) {
  const projects = new Map<string | null, { name: string; sessions: T[] }>();
  for (const item of sessions) {
    const key = item.detail.projectGroupKey;
    let project = projects.get(key);
    if (!project) {
      project = { name: projectLabel(item.detail), sessions: [] };
      projects.set(key, project);
    }
    project.sessions.push(item);
  }
  return [...projects.entries()];
}

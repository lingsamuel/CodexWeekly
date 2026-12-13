import type { PointerEventHandler, Ref } from 'react';
import type { SessionGroup } from '../lib/useSessionDetails';
import { groupProjects, sessionTitle } from '../lib/sessionDetails';
import type { SessionKind } from '../lib/types';

const labels: Record<SessionKind, string> = { working: '工作中', completed: '未读' };

export function SessionDetails({ groups, visible, regionRef, scrollRef, onPointerEnter, onPointerLeave }: {
  groups: SessionGroup[];
  visible: boolean;
  regionRef: Ref<HTMLElement>;
  scrollRef: Ref<HTMLDivElement>;
  onPointerEnter: PointerEventHandler<HTMLElement>;
  onPointerLeave: PointerEventHandler<HTMLElement>;
}) {
  const anchoredToCompleted = groups.length === 1 && groups[0].kind === 'completed';
  const showRowStatus = groups.length > 1;
  const sessions = groups.flatMap(({ kind, sessions }) => sessions.map(detail => ({ detail, kind })));
  return <aside ref={regionRef} role="region" aria-label="会话详情" aria-hidden={!visible} inert={!visible}
    className={`session-details${anchoredToCompleted ? ' session-details--completed' : ''}`}
    onPointerEnter={onPointerEnter} onPointerLeave={onPointerLeave}>
    <div ref={scrollRef} className="session-details-scroll">
      <div className="session-details-legend">
        {groups.map(({ kind }) => <span key={kind}><i aria-hidden="true" className={`session-detail-dot session-detail-dot--${kind}`} />{labels[kind]}</span>)}
      </div>
      {groupProjects(sessions).map(([key, project]) => <section key={key ?? 'unassigned'} aria-label={project.name} className="session-details-project">
        <h2>{project.name}</h2>
        <ul>{project.sessions.map(({ detail, kind }) => <li key={detail.id}>
          {showRowStatus && <i role="img" aria-label={labels[kind]} className={`session-detail-dot session-detail-dot--${kind}`} />}
          <span className="session-detail-title">{sessionTitle(detail)}</span>
        </li>)}</ul>
      </section>)}
    </div>
  </aside>;
}

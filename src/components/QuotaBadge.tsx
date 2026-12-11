import type { ComponentPropsWithRef } from 'react';
import codex from '../assets/providers/codex.svg';
import antigravity from '../assets/providers/antigravity.svg';
import grok from '../assets/providers/grok.svg';
import { providerNames, quotaReadout, quotaStatus } from '../lib/subscriptions';
import type { QuotaDisplay } from '../lib/subscriptions';
import type { QuotaSample } from '../lib/types';

const providerIcons = { codex, antigravity, grok };
const topArc = 'M2.8 12 A11.4 11.4 0 0 1 25.2 12';
const bottomArc = 'M25.2 16 A11.4 11.4 0 0 1 2.8 16';

function BadgeArc({ shape, sample }: { shape: string; sample: QuotaSample | null }) {
  const value = sample?.remainingPercent ?? 0;
  return <g>
    <path className="quota-badge-track" d={shape} />
    {value > 0 && <path className="quota-badge-value" d={shape} pathLength="100" strokeDasharray={`${value} 100`} />}
  </g>;
}

export function QuotaBadge({ quota, ...interaction }: { quota: QuotaDisplay } & Pick<ComponentPropsWithRef<'button'>, 'onClick' | 'onPointerEnter' | 'onPointerLeave'>) {
  const label = [providerNames[quota.provider], quota.short && quotaReadout(quota.short),
    quota.primary && quotaReadout(quota.primary), quotaStatus(quota.status)].filter(Boolean).join(' · ');
  return <button {...interaction} type="button" className={`quota-badge quota-badge--${quota.provider} quota-badge--${quota.status}`}
    aria-label={label} data-provider={quota.provider}
    onPointerDown={event => event.stopPropagation()} onDoubleClick={event => event.stopPropagation()}>
    <svg viewBox="0 0 28 28" aria-hidden="true" className="quota-badge-ring">
      {quota.short ? <>
        <BadgeArc shape={topArc} sample={quota.short} />
        <BadgeArc shape={bottomArc} sample={quota.primary} />
      </> : <BadgeArc shape="M14 2.6 A11.4 11.4 0 1 1 14 25.4 A11.4 11.4 0 1 1 14 2.6" sample={quota.primary} />}
    </svg>
    <img src={providerIcons[quota.provider]} alt="" draggable={false} />
  </button>;
}

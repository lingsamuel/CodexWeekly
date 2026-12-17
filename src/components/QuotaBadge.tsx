import type { ComponentPropsWithRef } from 'react';
import codex from '../assets/providers/codex.svg';
import antigravity from '../assets/providers/antigravity.svg';
import grok from '../assets/providers/grok.svg';
import { providerNames, quotaArc, quotaReadout, quotaStatus } from '../lib/subscriptions';
import type { QuotaDisplay } from '../lib/subscriptions';
import type { QuotaSample } from '../lib/types';

const providerIcons = { codex, antigravity, grok };

function BadgeArc({ top = false, share, sample }: { top?: boolean; share?: number; sample: QuotaSample | null }) {
  const { start, pathLength } = quotaArc(top, share, 20);
  const circle = { cx: 14, cy: 14, r: 11.4, pathLength, transform: `rotate(${start - 90} 14 14)` };
  const value = sample?.remainingPercent ?? 0;
  return <g>
    <circle {...circle} className="quota-badge-track" strokeDasharray={`100 ${pathLength}`} />
    {value > 0 && <circle {...circle} className="quota-badge-value" strokeDasharray={`${value} ${pathLength}`} strokeDashoffset={value - 100} />}
  </g>;
}

export function QuotaBadge({ quota, fiveHourShare, ...interaction }: { quota: QuotaDisplay; fiveHourShare: number } & Pick<ComponentPropsWithRef<'button'>, 'onClick' | 'onPointerEnter' | 'onPointerLeave'>) {
  const label = [providerNames[quota.provider], quota.short && quotaReadout(quota.short),
    quota.primary && quotaReadout(quota.primary), quotaStatus(quota.status)].filter(Boolean).join(' · ');
  return <button {...interaction} type="button" className={`quota-badge quota-badge--${quota.provider} quota-badge--${quota.status}`}
    aria-label={label} data-provider={quota.provider}
    onPointerDown={event => event.stopPropagation()} onDoubleClick={event => event.stopPropagation()}>
    <svg viewBox="0 0 28 28" aria-hidden="true" className="quota-badge-ring">
      {quota.short && <BadgeArc top share={fiveHourShare} sample={quota.short} />}
      <BadgeArc share={quota.short ? fiveHourShare : undefined} sample={quota.primary} />
    </svg>
    <img src={providerIcons[quota.provider]} alt="" draggable={false} />
  </button>;
}

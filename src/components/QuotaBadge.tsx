import type { ComponentPropsWithRef } from 'react';
import codex from '../assets/providers/codex.svg';
import antigravity from '../assets/providers/antigravity.svg';
import grok from '../assets/providers/grok.svg';
import { quotaPace } from '../lib/format';
import { providerNames, quotaArc, quotaReadout, quotaStatus } from '../lib/subscriptions';
import type { QuotaDisplay } from '../lib/subscriptions';
import type { QuotaSample } from '../lib/types';

const providerIcons = { codex, antigravity, grok };

function BadgeArc({ top = false, share, sample, now }: { top?: boolean; share?: number; sample: QuotaSample | null; now: number }) {
  // 圈外指针的底边宽 7px，留足间隙，避免两枚指针同时接近弧端时重叠。
  const { angleAt, pathLength } = quotaArc(top, share, 28);
  const circle = { cx: 14, cy: 14, r: 11.4, pathLength, transform: `rotate(${angleAt(0) - 90} 14 14)` };
  const value = sample?.remainingPercent ?? 0;
  const elapsed = quotaPace(sample, now)?.elapsedFraction;
  return <g>
    <circle {...circle} className="quota-badge-track" strokeDasharray={`100 ${pathLength}`} />
    {value > 0 && <circle {...circle} className="quota-badge-value" strokeDasharray={`${value} ${pathLength}`} strokeDashoffset={value - 100} />}
    {elapsed !== undefined && <path className="quota-badge-pointer" d="M14 3 L10.5 -2.8 H17.5 Z" transform={`rotate(${angleAt(elapsed)} 14 14)`} />}
  </g>;
}

export function QuotaBadge({ quota, fiveHourShare, now, ...interaction }: {
  quota: QuotaDisplay; fiveHourShare: number; now: number;
} & Pick<ComponentPropsWithRef<'button'>, 'onClick' | 'onPointerEnter' | 'onPointerLeave'>) {
  const label = [providerNames[quota.provider], quota.short && quotaReadout(quota.short),
    quota.primary && quotaReadout(quota.primary), quotaStatus(quota.status)].filter(Boolean).join(' · ');
  return <button {...interaction} type="button" className={`quota-badge quota-badge--${quota.provider} quota-badge--${quota.status}`}
    aria-label={label} data-provider={quota.provider}
    onPointerDown={event => event.stopPropagation()} onDoubleClick={event => event.stopPropagation()}>
    <svg viewBox="0 0 28 28" aria-hidden="true" className="quota-badge-ring">
      {quota.short && <BadgeArc top share={fiveHourShare} sample={quota.short} now={now} />}
      <BadgeArc share={quota.short ? fiveHourShare : undefined} sample={quota.primary} now={now} />
    </svg>
    <img src={providerIcons[quota.provider]} alt="" draggable={false} />
  </button>;
}

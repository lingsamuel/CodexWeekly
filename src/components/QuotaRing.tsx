import { useId } from 'react';
import { percent } from '../lib/format';

// 两侧各留出弧端和指针之间的空隙，角度从 12 点起顺时针计算。
const inset = 6;
const halfSweep = 180 - 2 * inset;

function boundedPercent(value?: number) {
  return value !== undefined && Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : undefined;
}

export function QuotaRing({
  value, variant = 'dashboard', stale = false, syncFailed = false, caption = '可用额度',
  captionTone = 'default', elapsedFraction, extraResetFraction, label = 'WEEKLY', showWeekScale = true, short,
}: {
  value?: number;
  variant?: 'overlay' | 'dashboard';
  stale?: boolean;
  syncFailed?: boolean;
  caption?: string;
  /** extra 用于额外重置提示，与额度窗口倒计时区分。 */
  captionTone?: 'default' | 'extra';
  elapsedFraction?: number;
  extraResetFraction?: number;
  label?: string;
  showWeekScale?: boolean;
  short?: { value: number; caption: string; elapsedFraction?: number };
}) {
  const id = useId().replaceAll(':', '');
  const safeValue = boundedPercent(value);
  const shortValue = boundedPercent(short?.value);
  const syncLabel = variant === 'overlay' ? '' : stale ? '，上次有效读数' : '，已同步';
  const accessibleLabel = label === 'WEEKLY' ? 'Weekly' : label;
  const description = short ? `5 小时剩余 ${percent(shortValue)}%，7 天剩余 ${percent(safeValue)}%`
    : safeValue === undefined ? '额度尚未同步' : `剩余 ${percent(safeValue)}%${syncLabel}`;

  function arc(position: 'full' | 'top' | 'bottom', remaining?: number, elapsed?: number, extra?: number) {
    const top = position === 'top';
    const start = position === 'full' ? 0 : (top ? -90 : 90) + inset;
    const sweep = position === 'full' ? 360 : halfSweep;
    const divisions = top ? 5 : showWeekScale ? 7 : 0;
    const rotate = (fraction: number) => `rotate(${start + fraction * sweep} 84 84)`;
    // 将可见弧归一为 100，余量固定在末端，弧与指针共用时间方向。
    const pathLength = 360 * 100 / sweep;
    const circle = { cx: 84, cy: 84, r: 68, pathLength, transform: `rotate(${start - 90} 84 84)` };
    return <g className={top ? 'ring-arc--short' : 'ring-arc--primary'}>
      <circle {...circle} className="ring-track" strokeDasharray={`100 ${pathLength}`} />
      {remaining !== undefined && remaining > 0 && <circle {...circle} className="ring-value" stroke={`url(#${id}-ring)`}
        strokeDasharray={`${remaining} ${pathLength}`} strokeDashoffset={remaining - 100} />}
      {variant === 'overlay' && <g className="ring-window-scale">
        {Array.from({ length: divisions }, (_, index) => <line key={index} className={top ? 'ring-hour-tick' : 'ring-day-tick'}
          x1="84" x2="84" y1="21.5" y2="24" transform={rotate(index / divisions)} />)}
        {elapsed !== undefined && <path className="ring-pace-pointer" d={short ? 'M84 17 L88 22 L84 26 L80 22 Z' : 'M84 16 L88 24 L84 29 L80 24 Z'} transform={rotate(elapsed)} />}
        {/* 双行读数占用内圈，附加标记从外侧指向周额度弧。 */}
        {extra !== undefined && <path className="ring-extra-reset-pointer" d={short ? 'M84 16 L89 9 H79 Z' : 'M84 24.5 L89 31 H79 Z'} transform={rotate(extra)} />}
      </g>}
    </g>;
  }

  function reading(remaining: number | undefined, text: string, windowLabel?: string, tone = 'default') {
    return <div className="ring-reading">
      <div className="ring-number">{windowLabel && <small>{windowLabel}</small>}{percent(remaining)}{remaining !== undefined && <span>%</span>}</div>
      <span className={`ring-caption ring-caption--${tone}`}>{text}</span>
    </div>;
  }

  return <div className={`quota-ring quota-ring--${variant} ${short ? 'quota-ring--split' : ''} ${stale ? 'is-stale' : ''} ${syncFailed ? 'is-sync-failed' : ''}`}
    role="img" aria-label={`${accessibleLabel} ${description}`}>
    <svg viewBox="0 0 168 168" aria-hidden="true">
      <defs>
        <linearGradient id={`${id}-ring`} className="ring-value-gradient" x1="0" y1="1" x2="1" y2="0"><stop stopColor="#52b59e" /><stop offset=".55" stopColor="#80d6b3" /><stop offset="1" stopColor="#b8e7ad" /></linearGradient>
        <radialGradient id={`${id}-fill`}><stop stopColor="#ffffff" /><stop offset="1" stopColor="#f0f8ed" /></radialGradient>
      </defs>
      <circle cx="84" cy="84" r="77" fill={`url(#${id}-fill)`} />
      {short && arc('top', shortValue, short.elapsedFraction)}
      {arc(short ? 'bottom' : 'full', safeValue, elapsedFraction, extraResetFraction)}
    </svg>
    <div className="ring-copy">
      <span className="ring-eyebrow">{label}</span>
      {short && reading(shortValue, short.caption, '5 小时')}
      {reading(safeValue, caption, short ? '7 天' : undefined, captionTone)}
    </div>
  </div>;
}

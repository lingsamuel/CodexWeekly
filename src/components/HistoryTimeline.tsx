import { useEffect, useEffectEvent, useRef, useState } from 'react';
import type { CSSProperties, KeyboardEvent, PointerEvent } from 'react';
import { dateTime } from '../lib/format';
import { adjustHistoryWindow } from '../lib/history';
import type { historyWindow, WindowPart } from '../lib/history';
import { Icon } from './Icon';

type Range = ReturnType<typeof historyWindow>;
const labels = { start: '调整窗口起点', move: '平移时间窗口', end: '调整窗口终点' };

interface Drag {
  pointerId: number;
  part: WindowPart;
  x: number;
  historyHours: number;
  hoursPerPixel: number;
  now: number;
  original: Range;
  preview: Range;
}

function duration(hours: number) {
  const days = Math.floor(hours / 24);
  const rest = hours % 24;
  return [days && `${days} 天`, rest && `${rest} 小时`].filter(Boolean).join(' ');
}

// 长时间范围压入窄屏时，一个像素可能跨过数小时。靠近整天的拖动吸附到整天，键盘不吸附。
function previewAt(drag: Drag, x: number) {
  const { original, part, hoursPerPixel, historyHours, now } = drag;
  const delta = (x - drag.x) * hoursPerPixel;
  // 先按指针实际位置判断是否已到轨道边界，避免整天吸附吞掉最后几分钟。
  const gap = delta < 0 ? historyHours - (now - original.start) / 3600 : (now - original.end) / 3600;
  const movingOut = delta < 0 ? part !== 'end' : part !== 'start';
  if (delta && movingOut && Math.abs(delta) + hoursPerPixel / 2 >= gap) {
    return adjustHistoryWindow(original, part, Math.sign(delta) * historyHours, now, historyHours);
  }
  const dayStep = Math.round(delta / 24) * 24;
  const hours = Math.abs(dayStep - delta) <= Math.min(8, hoursPerPixel) ? dayStep : Math.round(delta);
  return adjustHistoryWindow(original, part, hours, now, historyHours);
}

/** 只负责浏览历史，不发起用量查询。拖动时锁定时间基准和轨道像素比例。 */
export function HistoryTimeline({ range, now, span, onChange, onPreview }: {
  span: number;
  range: Range;
  now: number;
  onChange: (hours: number, until: number | null) => void;
  onPreview: (range: Range | null) => void;
}) {
  const track = useRef<HTMLDivElement>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  const { start, end } = drag?.preview ?? range;
  const latest = drag?.now ?? now;
  const historyHours = drag?.historyHours ?? span;
  const first = latest - historyHours * 3600;
  const width = (end - start) / 3600;
  const offset = Math.round((latest - end) / 3600);
  const interval = `${dateTime(start, true)} 至 ${dateTime(end, true)}`;
  // 色带和抓取区各自按可移动距离定位，短时段靠近两端时手柄也能同步移动。
  const travel = historyHours - width;
  const position = travel === 0 ? 0 : (start - first) / 3600 / travel;

  function commit(next: Range) {
    const original = drag?.original ?? range;
    if (original.start === next.start && original.end === next.end) {
      if (drag) onPreview(null);
      return;
    }
    onChange((next.end - next.start) / 3600, next.end === latest ? null : next.end);
  }

  function cancel() {
    setDrag(null);
    onPreview(null);
  }

  // 指针捕获不锁定键盘焦点。先取消正在进行的拖动，避免 Esc 同时清除原分析选区。
  const cancelDrag = useEffectEvent(cancel);
  const dragging = drag !== null;
  useEffect(() => {
    if (!dragging) return;
    function escape(event: globalThis.KeyboardEvent) {
      if (event.key !== 'Escape') return;
      event.stopPropagation();
      cancelDrag();
    }
    window.addEventListener('keydown', escape, true);
    return () => window.removeEventListener('keydown', escape, true);
  }, [dragging]);

  function begin(event: PointerEvent<HTMLButtonElement>, part: WindowPart) {
    if (!event.isPrimary || event.button !== 0 || drag || !track.current) return;
    const pixels = track.current.getBoundingClientRect().width;
    event.currentTarget.setPointerCapture(event.pointerId);
    setDrag({ pointerId: event.pointerId, part, x: event.clientX, historyHours, hoursPerPixel: historyHours / pixels,
      now, original: range, preview: range });
  }

  function navigate(event: KeyboardEvent<HTMLButtonElement>, part: WindowPart) {
    if (drag) return;
    const step = event.shiftKey ? 24 : 1;
    let delta: number;
    switch (event.key) {
      case 'ArrowLeft': case 'ArrowDown': delta = -step; break;
      case 'ArrowRight': case 'ArrowUp': delta = step; break;
      case 'Home': delta = -historyHours; break;
      case 'End': delta = historyHours; break;
      default: return;
    }
    event.preventDefault();
    commit(adjustHistoryWindow(range, part, delta, now, historyHours));
  }

  function slider(part: WindowPart) {
    const at = part === 'end' ? end : start;
    const max = part === 'start' ? end - 3600 : part === 'move' ? latest - width * 3600 : latest;
    return <button type="button" role="slider" className={`timeline-${part}`}
      aria-label={labels[part]} aria-valuemin={part === 'end' ? start + 3600 : first}
      aria-valuemax={max} aria-valuenow={at} aria-valuetext={part === 'move' ? interval : dateTime(at, true)}
      title={`${labels[part]} · ← → 每次 1 小时，Shift + ← → 每次 1 天`}
      onKeyDown={event => navigate(event, part)}
      onPointerDown={event => begin(event, part)}
      onPointerMove={event => {
        if (drag?.pointerId !== event.pointerId) return;
        const preview = previewAt(drag, event.clientX);
        if (preview.start === start && preview.end === end) return;
        setDrag({ ...drag, preview });
        onPreview(preview);
      }}
      onPointerUp={event => {
        if (drag?.pointerId !== event.pointerId) return;
        commit(previewAt(drag, event.clientX));
        setDrag(null);
      }}
      onPointerCancel={event => { if (drag?.pointerId === event.pointerId) cancel(); }}
      onLostPointerCapture={event => { if (drag?.pointerId === event.pointerId) cancel(); }} />;
  }

  return <div className="history-timeline" role="group" aria-label={`浏览最近 ${duration(historyHours)}`}>
    <div className="timeline-caption">
      <span className="timeline-dates"><Icon name="clock" size={13} />
        <time dateTime={new Date(start * 1000).toISOString()}>{dateTime(start, true)}</time> – <time dateTime={new Date(end * 1000).toISOString()}>{dateTime(end, true)}</time>
      </span>
      <span className="timeline-duration">{duration(width)}</span>
      <span className="timeline-offset">{end === latest ? '跟随最新' : `截至${offset ? ` ${duration(offset)}前` : '不到 1 小时前'}`}</span>
      <button className="timeline-latest" disabled={end === latest || !!drag} onClick={() => onChange(width, null)}>回到最新</button>
    </div>
    <div className="timeline-track" ref={track} style={{ '--position': `${position * 100}%`, '--span': `${width / historyHours * 100}%` } as CSSProperties}>
      <div className="timeline-window" aria-hidden="true" />
      <div className="timeline-controls">
        {slider('start')}{slider('move')}{slider('end')}
      </div>
    </div>
    <div className="timeline-ticks" aria-hidden="true">{[3, 2, 1].map(i => <span key={i}>{duration(historyHours >= 3 * 24 ? Math.round(historyHours * i / 72) * 24 : historyHours * i / 3)}前</span>)}<span>现在</span></div>
  </div>;
}

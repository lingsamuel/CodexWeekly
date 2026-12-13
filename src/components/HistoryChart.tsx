import { useEffect, useId, useMemo, useState } from 'react';
import type { KeyboardEvent, PointerEvent } from 'react';
import { area, curveMonotoneX, line } from 'd3-shape';
import type { HistoryPoint } from '../lib/types';
import { getUsage } from '../lib/api';
import { historyDomain, historyIndexAt, orderedHistory } from '../lib/history';
import { dateTime, errorMessage, percent } from '../lib/format';
import { Icon } from './Icon';
import { UsageAnalysis, UsageTimes } from './UsageAnalysis';
import type { UsageSelection } from './UsageAnalysis';

const width = 900;
const height = 168;
const left = 40;
const right = 12;
const top = 12;
const bottom = 30;
const tooltipWidth = 100;

interface Drag {
  pointerId: number;
  anchorMs: number;
  domain: ReturnType<typeof historyDomain>;
  points: HistoryPoint[];
}

function interval(anchorMs: number, cursorTime: number) {
  const cursorMs = Math.round(cursorTime * 1000);
  if (anchorMs === cursorMs) return null;
  return { startMs: Math.min(anchorMs, cursorMs), endMs: Math.max(anchorMs, cursorMs) };
}

/** 仅在松手时查询选区。切换实例、账号或时间范围由 Dashboard 重建图表。 */
export function HistoryChart({ points, hours, revision, loading }: { points: HistoryPoint[]; hours: number; revision: number; loading: boolean }) {
  const id = useId().replaceAll(':', '');
  const [drag, setDrag] = useState<Drag | null>(null);
  const [selection, setSelection] = useState<UsageSelection | null>(null);
  // 冻结拖动开始时的读数和时间轴，期间收到的采样在松手后才加入图表。
  const latest = useMemo(() => orderedHistory(points), [points]);
  const domain = useMemo(() => historyDomain(latest, hours, Date.now() / 1000), [latest, hours]);
  const validPoints = drag?.points ?? latest;
  // 跨过范围起点的余量仍可供悬停查询，键盘和计数只用实际读数。
  const readings = useMemo(() => validPoints.filter(point => !point.clipped), [validPoints]);
  const [cursorTime, setCursorTime] = useState<number | null>(null);
  const { start, end } = drag?.domain ?? domain;
  const x = (time: number) => left + (time - start) / (end - start) * (width - left - right);
  const y = (value: number) => top + (100 - value) / 100 * (height - top - bottom);
  const curves = useMemo(() => {
    // 单调插值经过真实首尾点，长时间不变的余量不会因相邻的消耗或重置提前倾斜。
    const stroke = line<HistoryPoint>().x(point => x(point.recordedAt)).y(point => y(point.remainingPercent)).curve(curveMonotoneX);
    const fill = area<HistoryPoint>().x(point => x(point.recordedAt)).y0(y(0)).y1(point => y(point.remainingPercent)).curve(curveMonotoneX);
    return {
      stroke: stroke(validPoints) ?? '',
      fill: fill(validPoints) ?? '',
    };
  }, [validPoints, start, end]);
  const timeLabel = (time: number) => end - start > 86400
    ? new Intl.DateTimeFormat('zh-CN', { month: 'numeric', day: 'numeric' }).format(time * 1000)
    : end - start <= 300
      ? dateTime(time, false, 'second')
      : dateTime(time);
  useEffect(() => {
    if (!drag && !selection) return;
    // 展开会话或切换分组后，焦点不一定仍在 SVG 上。
    function escape(event: globalThis.KeyboardEvent) {
      if (event.key === 'Escape') {
        setDrag(null);
        setSelection(null);
        setCursorTime(null);
      }
    }
    window.addEventListener('keydown', escape);
    return () => window.removeEventListener('keydown', escape);
  }, [drag, selection]);
  if (validPoints.length === 0) return <div className="chart-empty" role="status"><div className="empty-icon"><Icon name="chart" size={24} /></div><strong>{loading ? '正在读取额度记录' : '从第一次同步开始，记录你的节奏'}</strong><p>{loading ? '稍等片刻，历史记录即将呈现。' : '这个时间范围还没有记录。成功同步后，真实额度变化会显示在这里。'}</p></div>;

  // 游标在曲线首尾之间连续移动，余量只在新读数出现时改变。
  const time = cursorTime === null ? null : Math.max(validPoints[0].recordedAt, Math.min(cursorTime, validPoints.at(-1)!.recordedAt));
  const preview = drag && cursorTime !== null ? interval(drag.anchorMs, cursorTime) : null;
  const range = preview ?? selection;
  const rangeStart = range ? x(Math.max(start, range.startMs / 1000)) : 0;
  const rangeEnd = range ? x(Math.min(end, range.endMs / 1000)) : 0;
  const selected = time === null || preview ? null : validPoints[historyIndexAt(validPoints, time)];
  const cursorX = time === null ? width / 2 : x(time);
  const cursorY = selected ? y(selected.remainingPercent) : height / 2;
  function pointerTime(event: PointerEvent<SVGSVGElement>) {
    // 矮窗口下 SVG 会在两侧留白，按实际视图变换还原横坐标。
    const matrix = event.currentTarget.getScreenCTM();
    if (!matrix) return;
    const position = new DOMPoint(event.clientX, event.clientY).matrixTransform(matrix.inverse());
    const fraction = Math.max(0, Math.min(1, (position.x - left) / (width - left - right)));
    return start + fraction * (end - start);
  }
  function beginDrag(event: PointerEvent<SVGSVGElement>) {
    if (event.button !== 0 || drag || !event.isPrimary) return;
    const time = pointerTime(event);
    if (time === undefined) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    setDrag({ pointerId: event.pointerId, anchorMs: Math.round(time * 1000), domain, points: validPoints });
    setCursorTime(time);
  }
  function query(startMs: number, endMs: number) {
    const pending = { startMs, endMs };
    setSelection(pending);
    // 每次提交都有独立标识，即使重选完全相同的区间，旧结果也不能覆盖它。
    void getUsage(startMs, endMs, revision).then(
      result => setSelection(current => current === pending ? { ...pending, result } : current),
      error => setSelection(current => current === pending ? { ...pending, error: errorMessage(error) } : current),
    );
  }
  function endDrag(event: PointerEvent<SVGSVGElement>) {
    if (drag?.pointerId !== event.pointerId) return;
    setDrag(null);
    const time = pointerTime(event);
    if (time === undefined) return;
    const range = interval(drag.anchorMs, time);
    if (!range) { setCursorTime(time); return; }
    setCursorTime(null);
    query(range.startMs, range.endMs);
  }
  function cancelDrag(event: PointerEvent<SVGSVGElement>) {
    if (drag?.pointerId !== event.pointerId) return;
    setDrag(null);
    setCursorTime(null);
  }
  function navigate(event: KeyboardEvent<SVGSVGElement>) {
    if (event.key === 'Escape') { setCursorTime(null); return; }
    if (!readings.length) return;
    if (event.key === 'ArrowRight' || event.key === 'ArrowLeft') {
      event.preventDefault();
      const forward = event.key === 'ArrowRight';
      let index = historyIndexAt(readings, time ?? (forward ? -Infinity : Infinity));
      // 从两次采样之间向左移动时，先落到当前余量的来源，避免跳过它。
      if (forward) index++;
      else if (readings[index]?.recordedAt === time) index--;
      setCursorTime(readings[Math.max(0, Math.min(readings.length - 1, index))].recordedAt);
    } else if (event.key === 'Home' || event.key === 'End') {
      event.preventDefault();
      setCursorTime(readings[event.key === 'Home' ? 0 : readings.length - 1].recordedAt);
    }
  }
  return <div className="chart-wrap">
    <svg className="history-chart" viewBox={`0 0 ${width} ${height}`} role="img" tabIndex={0} aria-label={`最近 ${hours} 小时的额度曲线，共 ${readings.length} 个读数。使用左右方向键逐点查看，拖选分析用量，按 Esc 清除。`} aria-describedby={`${id}-detail`}
      onPointerDown={beginDrag} onPointerUp={endDrag}
      onPointerMove={event => { if (!drag || event.pointerId === drag.pointerId) setCursorTime(pointerTime(event) ?? null); }}
      onPointerLeave={() => { if (!drag) setCursorTime(null); }}
      onPointerCancel={cancelDrag} onLostPointerCapture={cancelDrag}
      onKeyDown={navigate} onBlur={() => setCursorTime(null)}>
      <defs><linearGradient id={`${id}-area`} x1="0" y1="0" x2="0" y2="1"><stop stopColor="#80cfad" stopOpacity=".23" /><stop offset="1" stopColor="#a8ddbb" stopOpacity=".015" /></linearGradient></defs>
      {[100, 75, 50, 25, 0].map(value => <g key={value}><line x1={left} y1={y(value)} x2={width - right} y2={y(value)} stroke="#e8eee6" /><text className="chart-axis" x={left - 12} y={y(value) + 4} textAnchor="end">{value}</text></g>)}
      {validPoints.length > 1 && <path className="history-area" d={curves.fill} fill={`url(#${id}-area)`} />}
      {rangeEnd > rangeStart && <g className="chart-selection">
        <rect x={rangeStart} y={top} width={rangeEnd - rangeStart} height={y(0) - top} fill="#63b997" fillOpacity=".16" />
        {[rangeStart, rangeEnd].map(edge => <line key={edge} x1={edge} x2={edge} y1={top} y2={y(0)} stroke="#438968" strokeWidth="1.5" />)}
      </g>}
      {validPoints.length > 1 && <path className="history-line" d={curves.stroke} fill="none" stroke="#56ad8e" strokeWidth="2.4" strokeLinejoin="round" strokeLinecap="round" />}
      <circle cx={x(validPoints.at(-1)!.recordedAt)} cy={y(validPoints.at(-1)!.remainingPercent)} r="3.8" fill="#58b18f" stroke="white" strokeWidth="2" />
      {[0, 1, 2, 3, 4].map(index => {
        const time = start + (end - start) * index / 4;
        return <text key={index} className="chart-axis" x={x(time)} y={height - 6} textAnchor={index === 0 ? 'start' : index === 4 ? 'end' : 'middle'}>{timeLabel(time)}</text>;
      })}
      {selected && <g><line x1={cursorX} x2={cursorX} y1={top} y2={y(0)} stroke="#8cb6a1" /><circle cx={cursorX} cy={cursorY} r="5" fill="#459b7a" stroke="white" strokeWidth="2" /></g>}
    </svg>
    {validPoints.length === 1 && <p className="chart-hint" role="status">已有 1 次采样，下一次成功同步后会绘制连续曲线。</p>}
    <div id={`${id}-detail`} role="status" aria-live="polite" className="chart-detail" style={{ aspectRatio: `${width} / ${height}` }}>
      {preview && <div className="chart-selection-time"><UsageTimes {...preview} /></div>}
      {selected && <div className={`chart-tooltip${cursorY < height / 2 ? ' is-below' : ''}`}
        style={{
          width: tooltipWidth,
          left: `clamp(${tooltipWidth / 2}px, ${cursorX / width * 100}%, 100% - ${tooltipWidth / 2}px)`,
          top: `${cursorY / height * 100}%`,
        }}>
        <span>{dateTime(time, true)}</span><strong>剩余 {percent(selected.remainingPercent)}%</strong>
      </div>}
    </div>
    {selection && <UsageAnalysis selection={selection} onClear={() => setSelection(null)} onRetry={() => query(selection.startMs, selection.endMs)} />}
  </div>;
}

import { useEffect, useRef, useState } from 'react';
import { getHistory } from './api';
import type { historyWindow } from './history';
import type { HistoryPoint, SubscriptionSnapshot } from './types';

type Range = ReturnType<typeof historyWindow>;

interface PreviewDrag {
  target: Range;
  frame: number | null;
  last: { range: Range; data: Promise<HistoryPoint[]> } | null;
}

function matches(a: Range, b: Range) {
  return a.start === b.start && a.end === b.end;
}

/** 每次拖动只允许一个预览请求在途。松手可复用同一范围的读取，取消则直接丢弃。 */
export function useHistoryPreview(revision: number, provider?: SubscriptionSnapshot['provider'], pool?: string) {
  const [preview, setPreview] = useState<{ range: Range; points: HistoryPoint[] } | null>(null);
  const drag = useRef<PreviewDrag | null>(null);
  const committed = useRef<PreviewDrag['last']>(null);

  function stop() {
    const session = drag.current;
    drag.current = null;
    if (session && session.frame !== null) cancelAnimationFrame(session.frame);
    return session?.last ?? null;
  }

  useEffect(() => () => { stop(); }, []);

  function schedule(session: PreviewDrag) {
    // 同一帧或同一次读取期间只更新目标。持续移动时逐次展示读完的曲线，不等待鼠标停下。
    session.frame = requestAnimationFrame(async () => {
      const range = session.target;
      const data = getHistory(range.start, range.end, revision, provider, pool);
      session.last = { range, data };
      try {
        const points = await data;
        if (drag.current === session) setPreview({ range, points });
      } catch {
        // 暂时读不到时保留上一张完整图。松手后走正常查询并显示错误。
        session.last = null;
      }
      session.frame = null;
      if (drag.current === session && !matches(range, session.target)) schedule(session);
    });
  }

  function previewWindow(target: Range | null) {
    if (!target) {
      stop();
      setPreview(null);
      return;
    }
    const session = drag.current ??= { target, frame: null, last: null };
    session.target = target;
    if (session.frame === null) schedule(session);
  }

  function commitPreview() {
    committed.current = stop();
    if (!committed.current) setPreview(null);
  }

  // 仅提交后的第一次查询可以接手预览。普通刷新必须重新读取，即使时间边界相同。
  function readWindow(range: Range) {
    const last = committed.current;
    committed.current = null;
    return last && matches(last.range, range) ? last.data : getHistory(range.start, range.end, revision, provider, pool);
  }

  function finishRead() {
    if (!drag.current) setPreview(null);
  }

  return { preview, previewWindow, commitPreview, readWindow, finishRead };
}

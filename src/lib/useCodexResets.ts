import { useEffect, useState } from 'react';
import { demoMode } from './api';
import { confirmedExtraResetAt, demoScheduledReset, parseScheduledReset, statusRequestUrl } from './codexResets';
import type { ScheduledReset } from './codexResets';

export interface CodexResetsState {
  /** 站点追踪到的已安排重置；没有安排时为 null。 */
  scheduled: ScheduledReset | null;
  /** 最后一次成功读取的时刻（Unix 毫秒），尚未成功时为 null。 */
  fetchedAt: number | null;
  /** 最后一次请求是否失败；失败时保留上一次成功结果。 */
  failed: boolean;
}

const requestTimeoutMs = 8_000;
/** 主面板提示与轮询共用同一个周期。 */
export const codexResetsPollMinutes = 10;
const pollIntervalMs = codexResetsPollMinutes * 60 * 1000;

/** 演示模式只在显式 `extra=1` 时展示已安排重置，避免预览依赖真实网络。 */
const demoExtra = demoMode && new URLSearchParams(window.location.search).get('extra') === '1';

/**
 * 读取 codex-resets.com 的已安排重置并每 10 分钟刷新一次。
 * 外部数据用于重置提示，失败时静默保留上一次结果，不干扰额度与会话采集。
 */
export function useCodexResets(earlyWeeklyResetAt: number | null) {
  const [state, setState] = useState<CodexResetsState>(() => demoMode
    ? { scheduled: demoExtra ? demoScheduledReset() : null, fetchedAt: Date.now(), failed: false }
    : { scheduled: null, fetchedAt: null, failed: false });
  useEffect(() => {
    if (demoMode) return;
    let active = true;
    let timer = 0;
    async function load() {
      try {
        const response = await fetch(statusRequestUrl(Date.now()), {
          cache: 'no-store',
          signal: AbortSignal.timeout(requestTimeoutMs),
        });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const scheduled = parseScheduledReset(await response.json());
        if (active) setState({ scheduled, fetchedAt: Date.now(), failed: false });
      } catch {
        if (active) setState(current => ({ ...current, failed: true }));
      }
    }
    void load();
    timer = window.setInterval(() => void load(), pollIntervalMs);
    return () => { active = false; window.clearInterval(timer); };
  }, []);
  // 每次额度快照变化都重新匹配公告，无需等下一次社区轮询，也不改写其他账号的公告。
  return { ...state, confirmedAt: confirmedExtraResetAt(state.scheduled, earlyWeeklyResetAt) };
}

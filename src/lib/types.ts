export interface Settings {
  source: 'wsl' | 'windows';
  distro: string;
  pollIntervalSecs: number;
  historyRetentionDays: number | null;
  autoStartWeeklyWindow: boolean;
  antigravityEnabled: boolean;
  antigravityPool: string;
  grokEnabled: boolean;
  showFiveHourQuota: boolean;
  showWeeklyQuota: boolean;
  fiveHourShare: number;
}
export interface QuotaSample {
  recordedAt: number;
  remainingPercent: number;
  resetsAt: number | null;
  windowMinutes: number;
}
export interface HistoryPoint extends QuotaSample {
  segment: string;
  clipped?: boolean;
}
export type Provider = 'codex' | 'antigravity' | 'grok';
export interface QuotaGroup {
  id: string;
  name: string;
  windows: QuotaSample[];
}
export interface SubscriptionSnapshot {
  provider: Exclude<Provider, 'codex'>;
  groups: QuotaGroup[];
  revision?: number;
  historyGroups?: QuotaGroup[];
  historyError?: string;
  status: AppSnapshot['status'];
  error: string | null;
}
export type SessionKind = 'working' | 'completed';
export interface SessionDetail {
  id: string;
  completionId: string | null;
  title: string | null;
  project: string | null;
  projectGroupKey: string | null;
  workingDirectory: string | null;
}
export interface QuotaEstimate {
  estimatedQuota: number | null;
  estimatedTokens: number;
}
export interface UsageBreakdown extends QuotaEstimate {
  model: string | null;
  effort: string | null;
  messages: number;
  total: number;
  agentTokens: number;
  incomplete: boolean;
}
export interface UsageSession {
  detail: SessionDetail;
  breakdown: UsageBreakdown[];
  incomplete?: boolean;
  createdMs: number | null;
  firstMs: number;
  lastMs: number;
  messages: number;
  total: number;
  input: number;
  cached: number;
  output: number;
  reasoning: number;
  agentTokens: number;
}
export interface UsageResult {
  calibration: {
    samples: number;
    startMs: number | null;
    endMs: number | null;
    plans: { name: string; multiplier: number; untilMs?: number }[];
    rates: { model: string; input: number; cached: number; output: number; coefficient: number | null }[];
  };
  source: string;
  sessions: UsageSession[];
  unknown: UsageSession[];
  unassignedTokens: number;
  unknownUnassignedTokens?: number;
  incomplete: boolean;
  quotaOnly?: boolean;
  quotaUsed: number | null;
  quotaPartial: boolean;
}
export interface SessionCounts {
  working: number;
  unreadCompleted: number | null;
  observedAt: number;
  workingDetails: SessionDetail[];
  unreadCompletedDetails: SessionDetail[] | null;
}
export type OverlaySide = 'left' | 'right';
export type SessionTarget = SessionKind | 'details';
export type OverlayTarget = SessionTarget | Provider;
export interface OverlayHitRegion {
  target: OverlayTarget;
  x: number;
  y: number;
  width: number;
  height: number;
}
export interface AppSnapshot {
  sourceRevision: number;
  historyRevision: number;
  historyStart: number | null;
  sessions: SessionCounts | null;
  sessionError: string | null;
  quota: QuotaSample | null;
  earlyWeeklyResetAt: number | null;
  codexShort: QuotaSample | null;
  subscriptions: SubscriptionSnapshot[];
  status: 'connecting' | 'online' | 'offline';
  error: string | null;
  locked: boolean;
  overlayVisible: boolean;
  activation: { state: 'checking' | 'ready' | 'warning' } | { state: 'attempted' | 'unavailable'; detail: string } | null;
  settings: Settings;
  version: string;
}

import { api } from "../../api/client";

/** One reliability-table row (`Bin` in sidecar/src/monitoring/metrics.rs). */
export type Bin = {
  lo: number;
  hi: number;
  n: number;
  mean_p: number | null;
  observed: number | null;
};

export type Scores = {
  n: number;
  accuracy: number;
  log_loss: number;
  brier: number;
  ece: number;
  reliability: Bin[];
};

export type Interval = { low: number; high: number };

export type Versus = {
  paired: number;
  accuracy_diff: number;
  log_loss_diff: number;
  accuracy_diff_interval: Interval | null;
  log_loss_diff_interval: Interval | null;
};

export type VersionMetrics = {
  variant: string;
  model_version: string;
  forecasts: number;
  scored: number;
  fallbacks: { total: number; rate: number; by_reason: Record<string, number> };
  model: Scores | null;
  anchor: Scores | null;
  versus: Versus | null;
};

export type CollectorHealth = {
  name: string;
  label: string;
  state: "ok" | "stale" | "stopped" | "never" | "not_configured";
  last_success_at: string | null;
  lag_seconds: number | null;
  max_lag_seconds: number;
  stop_reason: string | null;
};

export type DayRequests = { day: string; spent: number };

export type Hltv = {
  enabled: boolean;
  state: "off" | "active" | "stopped";
  stop: { stopped_at: string; status: number; reason: string; path: string } | null;
  daily_budget: number;
  today: DayRequests;
  recent: DayRequests[];
};

export type MonitoringReport = {
  generated_at: string;
  forecaster: { rolling_30d: VersionMetrics[]; all_time: VersionMetrics[] };
  health: {
    hltv: Hltv;
    collectors: CollectorHealth[];
    feature_store: { table: string; rows: number; newest_finished_at: string | null }[];
  };
};

/** `GET /api/admin/monitoring`: both fields are `null` before the first push. */
export type Monitoring = { received_at: string | null; report: MonitoringReport | null };

export const getMonitoring = () => api<Monitoring>("/admin/monitoring");

import { apiFetch } from "../api";

export type AlertSeverity = "info" | "warning" | "critical";
export type ChannelKind = "discord" | "ntfy" | "gotify" | "telegram" | "slack" | "webhook";

export interface NotificationChannelView {
  id: string;
  name: string;
  kind: ChannelKind;
  target_hint: string;
  min_severity: AlertSeverity;
  enabled: boolean;
  has_secret: boolean;
  last_sent_ms: number | null;
  last_ok: boolean | null;
  last_error: string | null;
}

export interface UpsertChannelRequest {
  id: string;
  name: string;
  kind: ChannelKind;
  url?: string;
  token?: string;
  chat_id?: string;
  min_severity: AlertSeverity;
  enabled: boolean;
}

export interface AlertRulesConfig {
  enabled: boolean;
  cooldown_minutes: number;
  quiet_hours_enabled: boolean;
  quiet_start_hour: number;
  quiet_end_hour: number;
  temp_warn_c: number;
  disk_usage_warn_pct: number;
  ups_alerts: boolean;
  storage_health_alerts: boolean;
  backup_failure_alerts: boolean;
  workload_crash_alerts: boolean;
  budget_alerts: boolean;
}

export interface AlertEvent {
  id: string;
  ts_ms: number;
  severity: AlertSeverity;
  category: string;
  dedup_key: string;
  title: string;
  message: string;
  delivered_count: number;
  failed_count: number;
  suppressed_reason?: string | null;
}

export interface AlertsOverview {
  rules: AlertRulesConfig;
  channels: NotificationChannelView[];
  history: AlertEvent[];
}

export const alertsApi = {
  overview: () => apiFetch<AlertsOverview>("/v1/alerts"),
  updateRules: (rules: AlertRulesConfig) =>
    apiFetch<{ ok: boolean; rules: AlertRulesConfig }>("/v1/alerts/rules", {
      method: "PUT",
      body: JSON.stringify(rules)
    }),
  upsertChannel: (req: UpsertChannelRequest) =>
    apiFetch<{ ok: boolean; channel: NotificationChannelView }>("/v1/alerts/channels", {
      method: "POST",
      body: JSON.stringify(req)
    }),
  deleteChannel: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(`/v1/alerts/channels/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  testChannel: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/alerts/channels/${encodeURIComponent(id)}/test`,
      { method: "POST" }
    ),
  clearHistory: () => apiFetch<{ ok: boolean }>("/v1/alerts/history", { method: "DELETE" })
};

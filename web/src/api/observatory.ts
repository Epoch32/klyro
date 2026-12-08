import { apiFetch } from "../api";

export interface SensorReading {
  chip: string;
  label: string;
  kind: "temp" | "fan" | "power" | "voltage";
  value: number;
  unit: string;
  high: number | null;
  crit: number | null;
}

export interface PowerPricingConfig {
  currency_symbol: string;
  rate_per_kwh: number;
  tou_enabled: boolean;
  peak_rate_per_kwh: number;
  off_peak_rate_per_kwh: number;
  peak_start_hour: number;
  peak_end_hour: number;
  base_system_offset_watts: number;
  smart_plug_url: string;
}

export interface PowerSummary {
  current_watts: number;
  measured_sensor_watts: number;
  source: "ups" | "smart_plug" | "sensors" | "estimate";
  source_label: string;
  effective_rate_per_kwh: number;
  is_peak_tou: boolean;
  currency_symbol: string;
  daily_kwh: number;
  daily_cost: number;
  monthly_kwh: number;
  monthly_cost: number;
  yearly_cost: number;
}

export interface UpsConfig {
  enabled: boolean;
  ups_name: string;
  auto_shutdown_enabled: boolean;
  shutdown_battery_pct: number;
  shutdown_runtime_secs: number;
  stop_workloads_first: boolean;
  sync_filesystems: boolean;
}

export interface UpsStatusSnapshot {
  enabled: boolean;
  nut_installed: boolean;
  connected: boolean;
  state: "disabled" | "nut_missing" | "online" | "on_battery" | "low_battery" | "unreachable";
  ups_name: string;
  model: string;
  status_flags: string;
  battery_charge_pct: number | null;
  runtime_secs: number | null;
  load_pct: number | null;
  realpower_watts: number | null;
  nominal_watts: number | null;
  input_voltage: number | null;
  note: string;
}

export interface UpsDetectResult {
  nut_installed: boolean;
  nut_devices: string[];
  usb_candidates: string[];
}

export interface MetricPoint {
  ts_ms: number;
  cpu_pct: number;
  mem_pct: number;
  load_1m: number;
  net_rx_bps: number;
  net_tx_bps: number;
  disk_read_bps: number;
  disk_write_bps: number;
  temp_max_c: number | null;
  watts: number;
}

export interface SyslogConfig {
  enabled: boolean;
  bind_addr: string;
  udp_port: number;
  max_entries: number;
}

export interface SyslogEntry {
  ts_ms: number;
  source_ip: string;
  facility: number;
  severity: number;
  severity_label: string;
  hostname: string;
  app: string;
  message: string;
}

export interface SyslogStatus {
  config: SyslogConfig;
  listening: boolean;
  listen_error: string | null;
  buffered_count: number;
  hosts: string[];
}

export interface ObservatoryOverview {
  sensors: SensorReading[];
  power: PowerSummary;
  power_config: PowerPricingConfig;
  ups: UpsStatusSnapshot;
  ups_config: UpsConfig;
  syslog: SyslogStatus;
}

export const observatoryApi = {
  overview: () => apiFetch<ObservatoryOverview>("/v1/observatory/overview"),
  updatePowerConfig: (cfg: PowerPricingConfig) =>
    apiFetch<{ ok: boolean; power_config: PowerPricingConfig }>("/v1/observatory/power-config", {
      method: "PUT",
      body: JSON.stringify(cfg)
    }),
  updateUpsConfig: (cfg: UpsConfig) =>
    apiFetch<{ ok: boolean; ups_config: UpsConfig; ups: UpsStatusSnapshot }>(
      "/v1/observatory/ups-config",
      { method: "PUT", body: JSON.stringify(cfg) }
    ),
  detectUps: () =>
    apiFetch<UpsDetectResult>("/v1/observatory/ups/detect", { method: "POST" }),
  history: (range: "1h" | "6h" | "24h" | "7d" | "30d") =>
    apiFetch<{ range: string; points: MetricPoint[] }>(
      `/v1/observatory/history?range=${encodeURIComponent(range)}`
    ),
  querySyslog: (params: {
    search?: string;
    maxSeverity?: number | null;
    host?: string;
    limit?: number;
  }) => {
    const q = new URLSearchParams();
    if (params.search?.trim()) q.set("search", params.search.trim());
    if (params.maxSeverity !== null && params.maxSeverity !== undefined) {
      q.set("max_severity", String(params.maxSeverity));
    }
    if (params.host?.trim()) q.set("host", params.host.trim());
    q.set("limit", String(params.limit ?? 200));
    return apiFetch<{ status: SyslogStatus; entries: SyslogEntry[] }>(
      `/v1/observatory/syslog?${q.toString()}`
    );
  },
  updateSyslogConfig: (cfg: SyslogConfig) =>
    apiFetch<{ ok: boolean; status: SyslogStatus }>("/v1/observatory/syslog/config", {
      method: "PUT",
      body: JSON.stringify(cfg)
    }),
  clearSyslog: () =>
    apiFetch<{ ok: boolean }>("/v1/observatory/syslog", { method: "DELETE" })
};

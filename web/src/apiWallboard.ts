import { apiFetch } from "./api";
import type { LobbySnapshot, ParticipantView } from "./api/party";

export type WallboardMode = "auto" | "homelab" | "party";

export interface WallboardConfig {
  title: string;
  display_key: string;
  default_mode: WallboardMode;
  auto_takeover: boolean;
  show_games: boolean;
  show_workloads: boolean;
  show_power: boolean;
}

export interface WallboardPoolSummary {
  name: string;
  mountpoint: string;
  used_bytes: number;
  total_bytes: number;
  used_pct: number;
}

export interface WallboardWorkloadSummary {
  id: string;
  kind: string;
  state: string;
  sleeping: boolean;
  vcpus: number;
  memory_bytes: number;
}

export interface WallboardGameSummary {
  id: string;
  name: string;
  game_name: string;
  state: string;
  primary_port: number | null;
  players: number | null;
  max_players: number | null;
  map: string;
  artwork_url: string;
}

export interface WallboardPartySummary {
  id: string;
  title: string;
  invite_secret: string;
  has_pin: boolean;
  locked: boolean;
  participant_count: number;
  participants: string[];
  media_count: number;
  queue_titles: string[];
  current_media_id: string | null;
  current_media_title: string | null;
  playback_paused: boolean;
  is_playing: boolean;
}

export interface WallboardSnapshot {
  title: string;
  default_mode: WallboardMode;
  auto_takeover: boolean;
  show_games: boolean;
  show_workloads: boolean;
  show_power: boolean;
  hostname: string;
  uptime_secs: number;
  now_unix_ms: number;
  cpu_util: number;
  ram_util: number;
  ram_used_bytes: number;
  ram_total_bytes: number;
  disk_util: number;
  gpu_util: number;
  gpu_sessions: number;
  wan_rx_mbps: number;
  wan_tx_mbps: number;
  peak_temp_c: number | null;
  power_watts: number | null;
  monthly_cost_est: number | null;
  currency: string;
  ups_charge_pct: number | null;
  ups_status: string | null;
  ups_runtime_secs: number | null;
  pools: WallboardPoolSummary[];
  workloads_running: number;
  workloads_sleeping: number;
  workloads_total: number;
  top_workloads: WallboardWorkloadSummary[];
  games: WallboardGameSummary[];
  active_party: WallboardPartySummary | null;
}

export function getWallboardConfig(): Promise<WallboardConfig> {
  return apiFetch("/v1/wallboard/config");
}

export function updateWallboardConfig(cfg: WallboardConfig): Promise<WallboardConfig> {
  return apiFetch("/v1/wallboard/config", { method: "PUT", body: JSON.stringify(cfg) });
}

export function rotateWallboardKey(): Promise<WallboardConfig> {
  return apiFetch("/v1/wallboard/rotate-key", { method: "POST" });
}

export function wallboardDisplayUrl(displayKey: string): string {
  return `${window.location.origin}/tv?key=${encodeURIComponent(displayKey)}`;
}

export function wallboardWsUrl(displayKey?: string): string {
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  const suffix = displayKey ? `?key=${encodeURIComponent(displayKey)}` : "";
  return `${proto}//${window.location.host}/v1/wallboard/ws${suffix}`;
}

export async function fetchWallboardSnapshot(displayKey?: string): Promise<WallboardSnapshot> {
  const suffix = displayKey ? `?key=${encodeURIComponent(displayKey)}` : "";
  const resp = await fetch(`/v1/wallboard/snapshot${suffix}`, { credentials: "same-origin" });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) throw new Error(data?.error || `Request failed (${resp.status})`);
  return data as WallboardSnapshot;
}

export async function openWallboardPartySession(
  lobbyId: string,
  displayKey?: string
): Promise<{ session_token: string; me: ParticipantView; snapshot: LobbySnapshot }> {
  const suffix = displayKey ? `?key=${encodeURIComponent(displayKey)}` : "";
  const resp = await fetch(`/v1/wallboard/party-session${suffix}`, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ lobby_id: lobbyId })
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) throw new Error(data?.error || `Request failed (${resp.status})`);
  return data;
}

export function wallboardBarClass(pct: number): string {
  if (pct >= 90) return "wallboard-bar-fill crit";
  if (pct >= 75) return "wallboard-bar-fill warn";
  return "wallboard-bar-fill";
}

export function formatWallboardClock(nowMs: number): { time: string; date: string } {
  const d = new Date(nowMs);
  return {
    time: d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }),
    date: d.toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" })
  };
}

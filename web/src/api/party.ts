import { signal } from "@epoch32/visage";
import { apiFetch } from "../api";

export interface PartyGlobalConfig {
  default_auto_approve_bytes: number;
  default_max_file_bytes: number;
  default_storage_dir: string | null;
  default_keep_media: boolean;
}

export interface SubtitleTrack {
  index: number;
  language: string;
  title: string;
  vtt_file: string;
}

export interface MediaResolutionInfo {
  coded_width: number;
  coded_height: number;
  display_width: number;
  display_height: number;
  sar: string;
  dar: string;
  dar_ratio: number;
  fps: number;
}

export interface PartyMediaItem {
  id: string;
  title: string;
  filename: string;
  size_bytes: number;
  uploaded_by: string;
  uploaded_by_id: string;
  uploaded_at_ms: number;
  original_file: string;
  stream_file: string;
  stream_mime: string;
  status: "probing" | "transcoding" | "ready" | "error" | string;
  status_note: string;
  prepare_pct: number;
  duration_secs: number;
  video_codec: string;
  audio_codec: string;
  resolution: MediaResolutionInfo;
  subtitles: SubtitleTrack[];
}

export interface PlaybackState {
  media_id: string | null;
  paused: boolean;
  base_position_secs: number;
  rate: number;
  updated_server_ms: number;
  target_start_server_ms: number;
  seq: number;
}

export interface ParticipantView {
  id: string;
  username: string;
  is_admin: boolean;
  connected: boolean;
  rtt_ms: number;
  clock_offset_ms: number;
  position_secs: number;
  buffering: boolean;
  ready_state: number;
  can_upload: boolean;
  upload_prompted: boolean;
  kicked: boolean;
  joined_at_ms: number;
  last_seen_ms: number;
}

export interface PendingUploadRequest {
  request_id: string;
  participant_id: string;
  username: string;
  filename: string;
  size_bytes: number;
  mime: string;
  created_ms: number;
}

export interface ActiveUploadProgress {
  upload_id: string;
  username: string;
  filename: string;
  received_bytes: number;
  total_bytes: number;
}

export interface LobbySummary {
  id: string;
  title: string;
  invite_secret: string;
  has_pin: boolean;
  locked: boolean;
  closed: boolean;
  allow_member_uploads: boolean;
  auto_approve_bytes: number;
  max_file_bytes: number;
  keep_media: boolean;
  storage_dir: string;
  created_at_ms: number;
  participant_count: number;
  media_count: number;
  pending_approvals: number;
}

export interface LobbySnapshot {
  id: string;
  title: string;
  has_pin: boolean;
  locked: boolean;
  closed: boolean;
  allow_member_uploads: boolean;
  auto_approve_bytes: number;
  max_file_bytes: number;
  keep_media: boolean;
  storage_dir: string;
  media_queue: PartyMediaItem[];
  playback: PlaybackState;
  participants: ParticipantView[];
  pending_approvals: PendingUploadRequest[];
  active_uploads: ActiveUploadProgress[];
  server_now_ms: number;
}

export interface GuestLobbyInfo {
  id: string;
  title: string;
  requires_pin: boolean;
  locked: boolean;
  participant_count: number;
  media_count: number;
}

export interface LobbySessionClaims {
  lobby_id: string;
  participant_id: string;
  username: string;
  is_admin: boolean;
  expires_ms: number;
}

export interface AdminLobbyJoinResponse {
  snapshot: LobbySnapshot;
  session_token: string;
  me: LobbySessionClaims;
  invite_secret: string;
}

export interface GuestJoinResponse {
  session_token: string;
  me: LobbySessionClaims;
  snapshot: LobbySnapshot;
}

export type ServerWsEvent =
  | { op: "pong"; client_tx_ms: number; server_rx_ms: number; server_tx_ms: number; seq: number }
  | { op: "state"; snapshot: LobbySnapshot }
  | {
      op: "upload_authorized";
      target_participant_id: string;
      request_id: string;
      upload_id: string;
      upload_token: string;
      upload_url: string;
      approved_bytes: number;
    }
  | {
      op: "upload_pending_approval";
      target_participant_id: string;
      request_id: string;
      filename: string;
      size_bytes: number;
      threshold_bytes: number;
    }
  | { op: "upload_rejected"; target_participant_id: string; request_id: string; reason: string }
  | { op: "upload_invited"; target_participant_id: string; by: string }
  | { op: "error"; target_participant_id: string | null; message: string }
  | { op: "kicked"; target_participant_id: string; reason: string }
  | { op: "closed"; reason: string };

export async function listParties(): Promise<{ lobbies: LobbySummary[]; config: PartyGlobalConfig }> {
  return apiFetch("/v1/party");
}

export async function updatePartyConfig(cfg: PartyGlobalConfig): Promise<PartyGlobalConfig> {
  return apiFetch("/v1/party/config", { method: "PUT", body: JSON.stringify(cfg) });
}

export async function createParty(payload: {
  title: string;
  pin?: string;
  allow_member_uploads: boolean;
  auto_approve_bytes?: number;
  max_file_bytes?: number;
  keep_media?: boolean;
  storage_dir?: string;
}): Promise<{ lobby: LobbySummary }> {
  return apiFetch("/v1/party", { method: "POST", body: JSON.stringify(payload) });
}

export async function fetchAdminLobby(id: string): Promise<AdminLobbyJoinResponse> {
  return apiFetch(`/v1/party/${encodeURIComponent(id)}`);
}

export async function patchLobby(
  id: string,
  payload: Partial<{
    title: string;
    pin: string;
    clear_pin: boolean;
    locked: boolean;
    allow_member_uploads: boolean;
    auto_approve_bytes: number;
    max_file_bytes: number;
    keep_media: boolean;
    regenerate_invite: boolean;
  }>
): Promise<{ snapshot: LobbySnapshot }> {
  return apiFetch(`/v1/party/${encodeURIComponent(id)}`, {
    method: "PATCH",
    body: JSON.stringify(payload)
  });
}

export async function deleteLobby(id: string, purge = false): Promise<{ ok: boolean }> {
  return apiFetch(`/v1/party/${encodeURIComponent(id)}?purge=${purge ? "true" : "false"}`, {
    method: "DELETE"
  });
}

async function publicJsonFetch<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, {
    headers: { "Content-Type": "application/json", ...(init?.headers ?? {}) },
    ...init
  });
  const txt = await res.text();
  const data = txt ? JSON.parse(txt) : {};
  if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
  return data as T;
}

export async function fetchGuestLobbyInfo(id: string, invite: string): Promise<GuestLobbyInfo> {
  return publicJsonFetch(
    `/v1/party/${encodeURIComponent(id)}/info?invite=${encodeURIComponent(invite)}`
  );
}

export async function joinGuestLobby(
  id: string,
  invite: string,
  username: string,
  pin?: string
): Promise<GuestJoinResponse> {
  return publicJsonFetch(`/v1/party/${encodeURIComponent(id)}/join`, {
    method: "POST",
    body: JSON.stringify({ invite, username, pin: pin || undefined })
  });
}

export function partyInviteUrl(id: string, inviteSecret: string): string {
  return `${window.location.origin}/party/${encodeURIComponent(id)}?invite=${encodeURIComponent(inviteSecret)}`;
}

export function partyWsUrl(id: string, token: string): string {
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  return `${proto}//${window.location.host}/v1/party/${encodeURIComponent(id)}/ws?token=${encodeURIComponent(token)}`;
}

export function partyMediaUrl(lobbyId: string, mediaId: string, token: string): string {
  return `/v1/party/${encodeURIComponent(lobbyId)}/media/${encodeURIComponent(mediaId)}?token=${encodeURIComponent(token)}`;
}

export function partySubtitleUrl(
  lobbyId: string,
  mediaId: string,
  subIdx: number,
  token: string
): string {
  return `/v1/party/${encodeURIComponent(lobbyId)}/media/${encodeURIComponent(mediaId)}/sub/${subIdx}?token=${encodeURIComponent(token)}`;
}

export { streamMovieUpload } from "../partyUpload";

/** NTP-style RTT & server-clock offset estimator filtering jitter spikes via lowest-RTT window. */
export class ClockSyncEstimator {
  private samples: Array<{ rtt: number; offset: number }> = [];
  public rttMs = 0;
  public offsetMs = 0;
  public synced = signal(false);

  reset() {
    this.samples = [];
    this.rttMs = 0;
    this.offsetMs = 0;
    this.synced.set(false);
  }

  addSample(clientTxMs: number, serverRxMs: number, serverTxMs: number, clientRxMs: number) {
    const rtt = Math.max(0, clientRxMs - clientTxMs - Math.max(0, serverTxMs - serverRxMs));
    const offset = (serverRxMs + serverTxMs) / 2 - (clientTxMs + clientRxMs) / 2;
    this.samples.push({ rtt, offset });
    if (this.samples.length > 24) {
      this.samples.shift();
    }
    const sorted = [...this.samples].sort((a, b) => a.rtt - b.rtt);
    const best = sorted.slice(0, Math.max(1, Math.ceil(sorted.length / 2)));
    const mid = Math.floor(best.length / 2);
    this.rttMs = Math.round(best[mid].rtt * 10) / 10;
    const offsets = best.map((s) => s.offset).sort((a, b) => a - b);
    this.offsetMs = Math.round(offsets[Math.floor(offsets.length / 2)]);
    this.synced.set(true);
  }

  serverNowMs(): number {
    return Date.now() + this.offsetMs;
  }
}

export type FullscreenFitMode = "auto" | "contain" | "cover" | "native";

export interface DisplayFitAnalysis {
  effectiveMode: "contain" | "cover" | "native";
  recommendedMode: "contain" | "cover" | "native";
  mediaLabel: string;
  deviceLabel: string;
  aspectDeltaPct: number;
  scaleFactor: number;
  note: string;
  videoStyle: string;
}

/** Compares media resolution & DAR against physical device pixels (screen * DPR) to choose optimal fullscreen scaling. */
export function analyzeDisplayFit(
  mediaW: number,
  mediaH: number,
  darRatio: number,
  mode: FullscreenFitMode
): DisplayFitAnalysis {
  const dpr = Math.max(1, window.devicePixelRatio || 1);
  const screenPhysW = Math.round((window.screen?.width || window.innerWidth) * dpr);
  const screenPhysH = Math.round((window.screen?.height || window.innerHeight) * dpr);
  const viewPhysW = Math.round(window.innerWidth * dpr);
  const viewPhysH = Math.round(window.innerHeight * dpr);
  const targetW = Math.max(screenPhysW, viewPhysW);
  const targetH = Math.max(screenPhysH, viewPhysH);

  const safeW = mediaW > 0 ? mediaW : 1920;
  const safeH = mediaH > 0 ? mediaH : 1080;
  const mDar = darRatio > 0 ? darRatio : safeW / safeH;
  const sDar = targetW > 0 && targetH > 0 ? targetW / targetH : 16 / 9;
  const aspectDeltaPct = Math.round((Math.abs(sDar - mDar) / Math.max(sDar, mDar)) * 1000) / 10;

  let recommended: "contain" | "cover" | "native" = "contain";
  let note = "Full picture shown with nothing cut off";
  if (safeW <= targetW && safeH <= targetH && safeW >= targetW * 0.85 && safeH >= targetH * 0.85) {
    recommended = "native";
    note = "Exact match for your screen";
  } else if (aspectDeltaPct > 0.5 && aspectDeltaPct <= 12.0) {
    recommended = "contain";
    note = "Slight edge bars — use Fill Whole Screen to zoom";
  } else if (aspectDeltaPct > 12.0) {
    note = "Widescreen movie — keeping full picture";
  }

  const effective = mode === "auto" ? recommended : mode;
  const containScale = Math.min(targetW / safeW, targetH / safeH);
  const coverScale = Math.max(targetW / safeW, targetH / safeH);
  const scaleFactor =
    effective === "native" ? 1 : effective === "cover" ? coverScale : containScale;

  let videoStyle = "width: 100%; height: 100%; object-fit: contain;";
  if (effective === "cover") {
    videoStyle = "width: 100%; height: 100%; object-fit: cover;";
  } else if (effective === "native") {
    const cssW = Math.round(safeW / dpr);
    const cssH = Math.round(safeH / dpr);
    videoStyle = `width: min(100%, ${cssW}px); height: min(100%, ${cssH}px); max-width: 100%; max-height: 100%; object-fit: contain;`;
  }

  return {
    effectiveMode: effective,
    recommendedMode: recommended,
    mediaLabel: `${safeW}×${safeH}`,
    deviceLabel: `${targetW}×${targetH}`,
    aspectDeltaPct,
    scaleFactor: Math.round(scaleFactor * 100) / 100,
    note,
    videoStyle
  };
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let val = bytes;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx++;
  }
  return idx === 0 ? `${Math.round(val)} B` : `${val.toFixed(val >= 10 ? 1 : 2)} ${units[idx]}`;
}

export function srtToVtt(srtText: string): string {
  const normalized = srtText
    .replace(/\r\n/g, "\n")
    .replace(/(\d{2}:\d{2}:\d{2}),(\d{3})/g, "$1.$2");
  return `WEBVTT\n\n${normalized}`;
}

export function formatDuration(secs: number): string {
  if (!Number.isFinite(secs) || secs <= 0) return "0:00";
  const s = Math.floor(secs);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const rem = s % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(rem)}` : `${m}:${pad(rem)}`;
}

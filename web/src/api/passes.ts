import { apiFetch } from "../api";
import { putBlobSlice } from "../partyUpload";

export type PassScope =
  | { kind: "watch_party"; lobby_id: string }
  | { kind: "wallboard" }
  | { kind: "game_server"; server_id: string; allow_wake: boolean }
  | { kind: "nas_folder"; path: string; allow_upload: boolean; max_file_bytes: number }
  | { kind: "car_device"; allow_vm_wake: boolean; allow_dashcam_upload: boolean };

export interface GuestPassSummary {
  id: string;
  label: string;
  scope: PassScope;
  secret: string;
  has_pin: boolean;
  expires_ms: number | null;
  max_uses: number | null;
  uses: number;
  revoked: boolean;
  expired: boolean;
  exhausted: boolean;
  active: boolean;
  created_at_ms: number;
  last_used_ms: number | null;
}

export interface GuestPassPublicInfo {
  id: string;
  label: string;
  kind: "watch_party" | "wallboard" | "game_server" | "nas_folder" | "car_device";
  requires_pin: boolean;
  active: boolean;
  allow_upload: boolean;
  allow_wake: boolean;
  max_file_bytes: number;
  expires_ms: number | null;
}

export interface PassGameOption {
  id: string;
  name: string;
  game_name: string;
}

export interface PassGameView {
  id: string;
  name: string;
  game_name: string;
  state: string;
  primary_port: number | null;
  players: number | null;
  max_players: number | null;
  map: string;
  artwork_url: string;
  allow_wake: boolean;
}

export interface PassFolderFile {
  name: string;
  size_bytes: number;
  modified_ms: number;
}

export function passShareUrl(pass: GuestPassSummary): string {
  const origin = window.location.origin;
  if (pass.scope.kind === "watch_party") {
    return `${origin}/party/${encodeURIComponent(pass.scope.lobby_id)}?invite=${encodeURIComponent(pass.secret)}`;
  }
  if (pass.scope.kind === "wallboard") {
    return `${origin}/tv?key=${encodeURIComponent(pass.secret)}`;
  }
  return `${origin}/pass/${encodeURIComponent(pass.id)}?key=${encodeURIComponent(pass.secret)}`;
}

export function listGuestPasses(): Promise<{
  passes: GuestPassSummary[];
  games: PassGameOption[];
  folder_suggestions: string[];
}> {
  return apiFetch("/v1/passes");
}

export function createGuestPass(payload: {
  label: string;
  scope: PassScope;
  pin?: string;
  expires_in_hours?: number;
  max_uses?: number;
}): Promise<{ pass: GuestPassSummary }> {
  return apiFetch("/v1/passes", { method: "POST", body: JSON.stringify(payload) });
}

export function updateGuestPass(
  id: string,
  payload: {
    label?: string;
    pin?: string;
    clear_pin?: boolean;
    expires_in_hours?: number;
    clear_expiry?: boolean;
    max_uses?: number;
    clear_max_uses?: boolean;
    revoked?: boolean;
  }
): Promise<{ pass: GuestPassSummary }> {
  return apiFetch(`/v1/passes/${encodeURIComponent(id)}`, {
    method: "PATCH",
    body: JSON.stringify(payload)
  });
}

export function rotateGuestPass(id: string): Promise<{ pass: GuestPassSummary }> {
  return apiFetch(`/v1/passes/${encodeURIComponent(id)}/rotate`, { method: "POST" });
}

export function deleteGuestPass(id: string): Promise<{ ok: boolean }> {
  return apiFetch(`/v1/passes/${encodeURIComponent(id)}`, { method: "DELETE" });
}

async function passPublicFetch<T>(url: string, init?: RequestInit): Promise<T> {
  const resp = await fetch(url, {
    ...init,
    headers: { "Content-Type": "application/json", ...(init?.headers || {}) }
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) throw new Error(data?.error || `Request failed (${resp.status})`);
  return data as T;
}

export function getPassPublicInfo(id: string, key: string): Promise<GuestPassPublicInfo> {
  return passPublicFetch(
    `/v1/passes/${encodeURIComponent(id)}/info?key=${encodeURIComponent(key)}`
  );
}

export function redeemGuestPass(
  id: string,
  payload: { key: string; pin?: string; display_name?: string }
): Promise<{
  session_token: string;
  pass: GuestPassPublicInfo;
  scope: PassScope;
  redirect_path: string | null;
}> {
  return passPublicFetch(`/v1/passes/${encodeURIComponent(id)}/redeem`, {
    method: "POST",
    body: JSON.stringify(payload)
  });
}

export function listPassGames(
  id: string,
  token: string
): Promise<{ games: PassGameView[]; allow_wake: boolean }> {
  return passPublicFetch(
    `/v1/passes/${encodeURIComponent(id)}/games?token=${encodeURIComponent(token)}`
  );
}

export function wakePassGame(id: string, serverId: string, token: string): Promise<{ message: string }> {
  return passPublicFetch(
    `/v1/passes/${encodeURIComponent(id)}/games/${encodeURIComponent(serverId)}/wake?token=${encodeURIComponent(token)}`,
    { method: "POST" }
  );
}

export function listPassFiles(
  id: string,
  token: string
): Promise<{ files: PassFolderFile[]; allow_upload: boolean; max_file_bytes: number }> {
  return passPublicFetch(
    `/v1/passes/${encodeURIComponent(id)}/files?token=${encodeURIComponent(token)}`
  );
}

export function passFileDownloadUrl(id: string, name: string, token: string): string {
  return `/v1/passes/${encodeURIComponent(id)}/files/download?name=${encodeURIComponent(name)}&token=${encodeURIComponent(token)}`;
}

export async function uploadFileToPassFolder(
  id: string,
  token: string,
  file: File,
  onProgress: (loaded: number, total: number) => void
): Promise<void> {
  const partBytes = 24 * 1024 * 1024;
  const activeXhrs = new Set<XMLHttpRequest>();
  const slices: Array<[number, number]> = [];
  for (let off = 0; off < file.size; off += partBytes) {
    slices.push([off, Math.min(file.size, off + partBytes)]);
  }
  const tokQ = encodeURIComponent(token);
  const nameQ = encodeURIComponent(file.name);
  let completed = 0;
  const workerProgress = new Map<number, number>();

  const updateTotal = () => {
    let inflight = 0;
    for (const v of workerProgress.values()) inflight += v;
    onProgress(Math.min(file.size, completed + inflight), file.size);
  };

  let idx = 0;
  const concurrency = Math.min(4, Math.max(1, slices.length));
  await Promise.all(
    Array.from({ length: concurrency }, async (_, workerId) => {
      while (idx < slices.length) {
        const myIdx = idx++;
        const [start, end] = slices[myIdx];
        const res = await putBlobSlice(
          `/v1/passes/${encodeURIComponent(id)}/files/part?name=${nameQ}&offset=${start}&total=${file.size}&token=${tokQ}`,
          file.slice(start, end),
          (loaded) => {
            workerProgress.set(workerId, loaded);
            updateTotal();
          },
          (x) => activeXhrs.add(x),
          (x) => activeXhrs.delete(x)
        );
        workerProgress.set(workerId, 0);
        if (!res.ok) throw new Error(res.message);
        completed += end - start;
        updateTotal();
      }
    })
  );

  await passPublicFetch(`/v1/passes/${encodeURIComponent(id)}/files/complete?token=${tokQ}`, {
    method: "POST",
    body: JSON.stringify({ name: file.name, total: file.size })
  });
}

export interface CarPairRequest {
  id: string;
  code: string;
  device_name: string;
  created_at_ms: number;
  expires_at_ms: number;
}

export function listCarPairings(): Promise<{ requests: CarPairRequest[] }> {
  return apiFetch("/v1/car/pair");
}

export function approveCarPairing(id: string): Promise<{ ok: boolean }> {
  return apiFetch(`/v1/car/pair/${encodeURIComponent(id)}/approve`, { method: "POST" });
}

export function denyCarPairing(id: string): Promise<{ ok: boolean }> {
  return apiFetch(`/v1/car/pair/${encodeURIComponent(id)}/deny`, { method: "POST" });
}

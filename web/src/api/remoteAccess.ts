import { apiFetch } from "../api";

export interface DdnsRecordView {
  id: string;
  provider: "cloudflare" | "duckdns" | "porkbun" | "namecheap" | "webhook";
  hostname: string;
  zone_id: string;
  proxied: boolean;
  interval_mins: number;
  enabled: boolean;
  webhook_url: string;
  has_token: boolean;
  last_ip: string;
  last_sync_ms: number;
  last_ok: boolean | null;
  last_message: string;
}

export interface CloudflaredStatus {
  installed: boolean;
  enabled: boolean;
  token_configured: boolean;
  running: boolean;
}

export interface TailscaleStatus {
  installed: boolean;
  backend_state: string;
  connected: boolean;
  hostname: string;
  tailscale_ips: string[];
  exit_node_advertised: boolean;
  login_url: string;
}

export interface WolDevice {
  id: string;
  name: string;
  mac: string;
  broadcast_ip: string;
  port: number;
  notes: string;
  last_woken_ms: number;
}

export interface RemoteAccessOverview {
  public_ip: string | null;
  ddns: DdnsRecordView[];
  cloudflared: CloudflaredStatus;
  tailscale: TailscaleStatus;
  wol_devices: WolDevice[];
}

export const remoteAccessApi = {
  overview: () => apiFetch<RemoteAccessOverview>("/v1/remote/overview"),
  upsertDdns: (payload: {
    id: string;
    provider: string;
    hostname: string;
    zone_id?: string;
    proxied?: boolean;
    interval_mins?: number;
    enabled?: boolean;
    webhook_url?: string;
    api_token?: string;
    api_secret?: string;
  }) =>
    apiFetch<{ ok: boolean; entry: DdnsRecordView }>("/v1/remote/ddns", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteDdns: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(`/v1/remote/ddns/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  syncDdns: (id: string) =>
    apiFetch<{ ok: boolean; entry: DdnsRecordView }>(
      `/v1/remote/ddns/${encodeURIComponent(id)}/sync`,
      { method: "POST" }
    ),
  updateTunnel: (enabled: boolean, token = "") =>
    apiFetch<{ ok: boolean; cloudflared: CloudflaredStatus }>("/v1/remote/tunnel", {
      method: "PUT",
      body: JSON.stringify({ enabled, token })
    }),
  tailscaleUp: (payload: {
    auth_key?: string;
    login_server?: string;
    advertise_routes?: string;
    advertise_exit_node?: boolean;
    accept_routes?: boolean;
  }) =>
    apiFetch<{ ok: boolean; tailscale: TailscaleStatus }>("/v1/remote/tailscale/up", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  tailscaleDown: () =>
    apiFetch<{ ok: boolean; tailscale: TailscaleStatus }>("/v1/remote/tailscale/down", {
      method: "POST"
    }),
  upsertWol: (device: Partial<WolDevice>) =>
    apiFetch<{ ok: boolean; device: WolDevice }>("/v1/remote/wol", {
      method: "POST",
      body: JSON.stringify(device)
    }),
  deleteWol: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(`/v1/remote/wol/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  wakeWol: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/remote/wol/${encodeURIComponent(id)}/wake`,
      { method: "POST" }
    )
};

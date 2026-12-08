import { apiFetch } from "../api";

export interface SandboxLeaseView {
  workload_id: string;
  source_id: string;
  created_at_ms: number;
  expires_at_ms: number;
  ttl_minutes: number;
  note: string;
  published_hostname?: string | null;
  disk_cloned: boolean;
  remaining_secs: number;
  expired: boolean;
}

export interface ForkSandboxRequest {
  sandbox_id?: string;
  ttl_minutes: number;
  note?: string;
  start_now: boolean;
  publish_route: boolean;
  route_hostname?: string;
  route_port?: number;
}

export interface ForkSandboxResult {
  lease: SandboxLeaseView;
  started: boolean;
  route_error?: string | null;
}

export const sandboxesApi = {
  list: () => apiFetch<{ sandboxes: SandboxLeaseView[] }>("/v1/sandboxes"),

  fork: (sourceId: string, req: ForkSandboxRequest) =>
    apiFetch<ForkSandboxResult>(
      `/v1/workloads/${encodeURIComponent(sourceId)}/sandbox`,
      {
        method: "POST",
        body: JSON.stringify(req)
      }
    ),

  extend: (id: string, extraMinutes = 60) =>
    apiFetch<{ lease: SandboxLeaseView }>(
      `/v1/sandboxes/${encodeURIComponent(id)}/extend`,
      {
        method: "POST",
        body: JSON.stringify({ extra_minutes: extraMinutes })
      }
    ),

  promote: (id: string) =>
    apiFetch<{ promoted: boolean; workload_id: string; source_id: string }>(
      `/v1/sandboxes/${encodeURIComponent(id)}/promote`,
      { method: "POST" }
    ),

  incinerate: (id: string) =>
    apiFetch<{ incinerated: boolean; workload_id: string; message: string }>(
      `/v1/sandboxes/${encodeURIComponent(id)}`,
      { method: "DELETE" }
    )
};

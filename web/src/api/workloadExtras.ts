import { apiFetch as jsonRequest } from "../api";
import type {
  MigrateWorkloadResponse,
  WorkloadMetricsSnapshot,
  WorkloadPortsResponse
} from "../apiExtraTypes";

export interface WorkloadFileRoot {
  id: string;
  label: string;
  kind: "rootfs" | "mount" | "logs" | string;
  host_path: string;
  writable: boolean;
  exists: boolean;
}

export interface WorkloadFileEntry {
  name: string;
  path: string;
  is_dir: boolean;
  is_symlink: boolean;
  size: number;
  modified_epoch: number;
  mode: string;
}

export interface WorkloadFileListResponse {
  root: WorkloadFileRoot;
  path: string;
  entries: WorkloadFileEntry[];
}

export interface WorkloadFileReadResponse {
  path: string;
  size: number;
  writable: boolean;
  content: string;
}

export interface CloneWorkloadResponse {
  ok: boolean;
  source_id: string;
  new_id: string;
  disk_cloned: boolean;
  started: boolean;
  message: string;
}

export interface SaveTemplateResponse {
  ok: boolean;
  template_name: string;
  size_bytes: number;
  message: string;
}

export interface QuickShareMountResponse {
  ok: boolean;
  guest_path: string;
  host_path: string;
  source: string;
  restarted: boolean;
  message: string;
}

export interface VmCheckpointInfo {
  id: string;
  workload_id: string;
  label: string;
  vmm: string;
  includes_ram: boolean;
  ram_bytes: number;
  disk_bytes: number;
  total_bytes: number;
  created_at_ms: number;
}

function fileQuery(root: string, path: string): string {
  const q = new URLSearchParams({ root });
  if (path) q.set("path", path);
  return q.toString();
}

export const workloadExtrasApi = {
  cloneWorkload: (
    id: string,
    payload: {
      new_id: string;
      network?: string;
      dns_name?: string;
      start_now?: boolean;
    }
  ) =>
    jsonRequest<CloneWorkloadResponse>(`/v1/workloads/${encodeURIComponent(id)}/clone`, {
      method: "POST",
      body: JSON.stringify(payload)
    }),

  saveTemplate: (id: string, payload: { template_name: string; overwrite?: boolean }) =>
    jsonRequest<SaveTemplateResponse>(`/v1/workloads/${encodeURIComponent(id)}/save-template`, {
      method: "POST",
      body: JSON.stringify(payload)
    }),

  quickShareMount: (id: string, payload: { guest_path?: string; restart_now?: boolean } = {}) =>
    jsonRequest<QuickShareMountResponse>(
      `/v1/workloads/${encodeURIComponent(id)}/mounts/quick-share`,
      {
        method: "POST",
        body: JSON.stringify(payload)
      }
    ),

  setVmIso: (id: string, payload: { iso: string | null; boot_order?: string }) =>
    jsonRequest<{
      ok: boolean;
      live_applied: boolean;
      cdrom_iso: string | null;
      boot_order: string;
      message: string;
    }>(`/v1/workloads/${encodeURIComponent(id)}/iso`, {
      method: "POST",
      body: JSON.stringify(payload)
    }),

  resizeVmDisk: (id: string, payload: { disk_name: string; target_gib: number }) =>
    jsonRequest<{
      ok: boolean;
      live_applied: boolean;
      disk_name: string;
      target_gib: number;
      message: string;
    }>(`/v1/workloads/${encodeURIComponent(id)}/disks/resize`, {
      method: "POST",
      body: JSON.stringify(payload)
    }),

  workloadMetrics: (id: string) =>
    jsonRequest<WorkloadMetricsSnapshot>(`/v1/workloads/${encodeURIComponent(id)}/metrics`),

  migrateWorkload: (id: string, targetNode: number, restart = false) =>
    jsonRequest<MigrateWorkloadResponse>(`/v1/workloads/${encodeURIComponent(id)}/migrate`, {
      method: "POST",
      body: JSON.stringify({ target_node: targetNode, restart })
    }),

  pullRecreateOci: (id: string) =>
    jsonRequest<{ ok: boolean; task_id: string; workload_id: string; image: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/pull-recreate`,
      { method: "POST" }
    ),

  detectPorts: (id: string) =>
    jsonRequest<WorkloadPortsResponse>(`/v1/workloads/${encodeURIComponent(id)}/ports`),

  pauseWorkload: (id: string) =>
    jsonRequest<{ ok: boolean; paused: boolean; message: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/pause`,
      { method: "POST" }
    ),

  resumeWorkload: (id: string) =>
    jsonRequest<{ ok: boolean; paused: boolean; message: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/resume`,
      { method: "POST" }
    ),

  sleepWorkload: (id: string) =>
    jsonRequest<{ id: string; state: string; sleeping: boolean; message: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/sleep`,
      { method: "POST" }
    ),

  wakeWorkload: (id: string) =>
    jsonRequest<{ id: string; state: string; sleeping: boolean; message: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/wake`,
      { method: "POST" }
    ),

  getSleepPolicy: (id: string) =>
    jsonRequest<{ wake_on_packet: boolean; idle_sleep_mins: number | null }>(
      `/v1/workloads/${encodeURIComponent(id)}/sleep-policy`
    ),

  updateSleepPolicy: (
    id: string,
    payload: { wake_on_packet: boolean; idle_sleep_mins: number | null }
  ) =>
    jsonRequest<{ wake_on_packet: boolean; idle_sleep_mins: number | null }>(
      `/v1/workloads/${encodeURIComponent(id)}/sleep-policy`,
      { method: "PUT", body: JSON.stringify(payload) }
    ),

  listCheckpoints: (id: string) =>
    jsonRequest<{ workload_id: string; paused: boolean; checkpoints: VmCheckpointInfo[] }>(
      `/v1/workloads/${encodeURIComponent(id)}/checkpoints`
    ),

  createCheckpoint: (id: string, label: string, includeRam = true) =>
    jsonRequest<VmCheckpointInfo>(`/v1/workloads/${encodeURIComponent(id)}/checkpoints`, {
      method: "POST",
      body: JSON.stringify({ label, include_ram: includeRam })
    }),

  restoreCheckpoint: (id: string, ckptId: string, restart = true) =>
    jsonRequest<{ ok: boolean }>(
      `/v1/workloads/${encodeURIComponent(id)}/checkpoints/${encodeURIComponent(ckptId)}/restore`,
      { method: "POST", body: JSON.stringify({ restart }) }
    ),

  branchCheckpoint: (
    id: string,
    ckptId: string,
    payload: { new_id: string; network?: string; dns_name?: string; start_now?: boolean }
  ) =>
    jsonRequest<{ ok: boolean; new_id: string; message: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/checkpoints/${encodeURIComponent(ckptId)}/branch`,
      { method: "POST", body: JSON.stringify(payload) }
    ),

  deleteCheckpoint: (id: string, ckptId: string) =>
    jsonRequest<{ deleted: boolean }>(
      `/v1/workloads/${encodeURIComponent(id)}/checkpoints/${encodeURIComponent(ckptId)}`,
      { method: "DELETE" }
    ),

  fileRoots: (id: string) =>
    jsonRequest<{ workload_id: string; roots: WorkloadFileRoot[] }>(
      `/v1/workloads/${encodeURIComponent(id)}/files/roots`
    ),

  listFiles: (id: string, root: string, path = "") =>
    jsonRequest<WorkloadFileListResponse>(
      `/v1/workloads/${encodeURIComponent(id)}/files?${fileQuery(root, path)}`
    ),

  readFile: (id: string, root: string, path: string) =>
    jsonRequest<WorkloadFileReadResponse>(
      `/v1/workloads/${encodeURIComponent(id)}/files/read?${fileQuery(root, path)}`
    ),

  writeFile: (id: string, root: string, path: string, content: string) =>
    jsonRequest<{ ok: boolean; path: string; size: number }>(
      `/v1/workloads/${encodeURIComponent(id)}/files/write`,
      {
        method: "PUT",
        body: JSON.stringify({ root, path, content })
      }
    ),

  mkdir: (id: string, root: string, path: string) =>
    jsonRequest<{ ok: boolean; path: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/files/mkdir`,
      {
        method: "POST",
        body: JSON.stringify({ root, path })
      }
    ),

  deleteFile: (id: string, root: string, path: string) =>
    jsonRequest<{ ok: boolean; deleted: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/files?${fileQuery(root, path)}`,
      { method: "DELETE" }
    ),

  downloadUrl: (id: string, root: string, path: string) =>
    `/v1/workloads/${encodeURIComponent(id)}/files/download?${fileQuery(root, path)}`,

  uploadFile: async (
    id: string,
    root: string,
    path: string,
    file: File
  ): Promise<{ ok: boolean; path: string; size: number }> => {
    const res = await fetch(
      `/v1/workloads/${encodeURIComponent(id)}/files/upload?${fileQuery(root, path)}`,
      {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/octet-stream" },
        body: file
      }
    );
    const text = await res.text();
    let data: any = {};
    if (text) {
      try {
        data = JSON.parse(text);
      } catch {
        data = { error: text };
      }
    }
    if (!res.ok) {
      throw new Error(data?.error || `Upload failed (HTTP ${res.status})`);
    }
    return data as { ok: boolean; path: string; size: number };
  }
};

import { apiFetch } from "../api";

export interface MergerfsPoolSpec {
  id: string;
  name: string;
  branches: string[];
  mountpoint: string;
  create_policy: string;
  min_free_space: string;
  persist_fstab: boolean;
}

export interface MergerfsPoolStatus {
  spec: MergerfsPoolSpec;
  mounted: boolean;
  total_bytes: number;
  used_bytes: number;
  avail_bytes: number;
}

export interface SnapraidDataDisk {
  name: string;
  path: string;
}

export interface SnapraidConfig {
  parity_files: string[];
  content_files: string[];
  data_disks: SnapraidDataDisk[];
  excludes: string[];
  autosave_gb: number;
}

export interface PoolingOverview {
  mergerfs_installed: boolean;
  snapraid_installed: boolean;
  pools: MergerfsPoolStatus[];
  snapraid: SnapraidConfig;
  snapraid_conf_preview: string;
}

export const nasPoolingApi = {
  overview: () => apiFetch<PoolingOverview>("/v1/nas/pooling"),
  upsertMergerfs: (payload: MergerfsPoolSpec & { mount_now?: boolean }) =>
    apiFetch<{ ok: boolean; pool: MergerfsPoolSpec }>("/v1/nas/pooling/mergerfs", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  mountMergerfs: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/nas/pooling/mergerfs/${encodeURIComponent(id)}/mount`,
      { method: "POST" }
    ),
  unmountMergerfs: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/nas/pooling/mergerfs/${encodeURIComponent(id)}/unmount`,
      { method: "POST" }
    ),
  deleteMergerfs: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/nas/pooling/mergerfs/${encodeURIComponent(id)}`,
      { method: "DELETE" }
    ),
  saveSnapraid: (cfg: SnapraidConfig) =>
    apiFetch<{ ok: boolean; conf: string }>("/v1/nas/pooling/snapraid", {
      method: "PUT",
      body: JSON.stringify(cfg)
    }),
  runSnapraid: (action: "diff" | "sync" | "scrub" | "status" | "check") =>
    apiFetch<{ ok: boolean; task_id: string }>(
      `/v1/nas/pooling/snapraid/${encodeURIComponent(action)}`,
      { method: "POST" }
    )
};

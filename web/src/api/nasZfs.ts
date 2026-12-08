import { apiFetch } from "../api";

export interface ZfsVdevRow {
  name: string;
  state: string;
  read_errors: number;
  write_errors: number;
  cksum_errors: number;
  depth: number;
}

export interface ZfsPoolInfo {
  name: string;
  size_bytes: number;
  alloc_bytes: number;
  free_bytes: number;
  capacity_pct: number;
  frag_pct: number | null;
  dedup: string;
  health: string;
  scan_summary: string;
  vdevs: ZfsVdevRow[];
}

export interface ZfsDatasetInfo {
  name: string;
  kind: string;
  used_bytes: number;
  avail_bytes: number;
  refer_bytes: number;
  mountpoint: string;
  compression: string;
  quota_bytes: number;
  volsize_bytes: number;
}

export interface ZfsSnapshotInfo {
  name: string;
  dataset: string;
  snap_name: string;
  used_bytes: number;
  refer_bytes: number;
  created_unix: number;
}

export interface ZfsOverview {
  zfs_installed: boolean;
  pools: ZfsPoolInfo[];
  datasets: ZfsDatasetInfo[];
  snapshots: ZfsSnapshotInfo[];
}

export const nasZfsApi = {
  overview: () => apiFetch<ZfsOverview>("/v1/nas/zfs"),
  createPool: (payload: {
    name: string;
    layout: string;
    devices: string[];
    ashift?: number;
    compression?: string;
    mountpoint?: string;
    force?: boolean;
  }) =>
    apiFetch<{ ok: boolean; task_id: string }>("/v1/nas/zfs/pools", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  destroyPool: (name: string) =>
    apiFetch<{ ok: boolean; message: string }>(`/v1/nas/zfs/pools/${encodeURIComponent(name)}`, {
      method: "DELETE"
    }),
  scrubPool: (name: string, stop = false) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/nas/zfs/pools/${encodeURIComponent(name)}/scrub`,
      { method: "POST", body: JSON.stringify({ stop }) }
    ),
  createDataset: (payload: {
    name: string;
    kind: "filesystem" | "volume";
    compression?: string;
    quota?: string;
    volsize?: string;
    sparse?: boolean;
    mountpoint?: string;
  }) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/nas/zfs/datasets", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  destroyDataset: (name: string) =>
    apiFetch<{ ok: boolean; message: string }>(`/v1/nas/zfs/datasets/${encodeURI(name)}`, {
      method: "DELETE"
    }),
  createSnapshot: (dataset: string, snapName: string) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/nas/zfs/snapshots", {
      method: "POST",
      body: JSON.stringify({ dataset, snap_name: snapName })
    }),
  rollbackSnapshot: (snapshot: string) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/nas/zfs/snapshots/rollback", {
      method: "POST",
      body: JSON.stringify({ snapshot })
    }),
  cloneSnapshot: (snapshot: string, targetDataset: string) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/nas/zfs/snapshots/clone", {
      method: "POST",
      body: JSON.stringify({ snapshot, target_dataset: targetDataset })
    }),
  destroySnapshot: (snapshot: string) =>
    apiFetch<{ ok: boolean; message: string }>(`/v1/nas/zfs/snapshots/${encodeURI(snapshot)}`, {
      method: "DELETE"
    })
};

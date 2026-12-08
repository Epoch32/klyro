import { apiFetch } from "../api";

export interface DiskIoEntry {
  name: string;
  read_bytes_per_sec: number;
  write_bytes_per_sec: number;
  read_iops: number;
  write_iops: number;
  io_in_progress: number;
  util_pct: number;
}

export interface DiskIoSnapshot {
  sample_interval_ms: number;
  disks: DiskIoEntry[];
}

export interface LuksVolumeInfo {
  mapper_name: string;
  mapper_path: string;
  device: string;
  unlocked: boolean;
  vault_sealed: boolean;
  filesystem: string;
  mountpoint: string;
}

export interface LuksStatusSnapshot {
  cryptsetup_installed: boolean;
  volumes: LuksVolumeInfo[];
}

export interface SmartSelfTestEntry {
  num: number;
  test_type: string;
  status: string;
  remaining_pct: number;
  lifetime_hours: number;
}

export interface SmartSelfTestLog {
  device: string;
  in_progress: boolean;
  remaining_pct: number | null;
  entries: SmartSelfTestEntry[];
}

export const diskOpsApi = {
  diskIo: () => apiFetch<DiskIoSnapshot>("/v1/host/disks/io"),
  formatDisk: (payload: {
    device: string;
    filesystem: string;
    label?: string;
    wipe_partition_table?: boolean;
    mountpoint?: string;
    persist_fstab?: boolean;
  }) =>
    apiFetch<{ ok: boolean; task_id: string }>("/v1/host/disks/format", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  triggerSmartTest: (device: string, mode: "short" | "long") =>
    apiFetch<{ ok: boolean; message: string }>("/v1/host/disks/selftest", {
      method: "POST",
      body: JSON.stringify({ device, mode })
    }),
  smartTestLog: (devName: string) =>
    apiFetch<SmartSelfTestLog>(`/v1/host/disks/selftest/${encodeURIComponent(devName)}`),
  listLuks: () => apiFetch<LuksStatusSnapshot>("/v1/host/disks/luks"),
  formatLuks: (payload: {
    device: string;
    mapper_name: string;
    filesystem: string;
    label?: string;
    passphrase?: string;
    seal_in_vault: boolean;
    mountpoint?: string;
    persist_fstab?: boolean;
  }) =>
    apiFetch<{ ok: boolean; task_id: string }>("/v1/host/disks/luks/format", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  unlockLuks: (payload: {
    device?: string;
    mapper_name: string;
    passphrase?: string;
    mountpoint?: string;
  }) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/host/disks/luks/unlock", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  lockLuks: (mapperName: string, mountpoint = "") =>
    apiFetch<{ ok: boolean; message: string }>("/v1/host/disks/luks/lock", {
      method: "POST",
      body: JSON.stringify({ mapper_name: mapperName, mountpoint })
    })
};

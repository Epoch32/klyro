export interface CloudMountStatus {
  route_id: string;
  bucket: string;
  mount_path: string;
  cache_max_size: string;
  read_only: boolean;
  auto_mount: boolean;
  created_at_ms: number;
  mounted: boolean;
  pid: number | null;
  last_error: string | null;
}

export interface CloudMountsResponse {
  rclone_installed: boolean;
  fuse_installed: boolean;
  mounts: CloudMountStatus[];
}

export interface WorkloadMount {
  guest_path: string;
  source: string;
  mode: "rw" | "ro" | string;
}

export interface LocalSnapshotRecord {
  id: string;
  workload_id: string;
  workload_kind: string;
  note: string;
  size_bytes: number;
  created_at_ms: number;
  has_disk: boolean;
}

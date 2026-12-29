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

export interface WorkloadDiskInfo {
  name: string;
  source: string;
  size?: string | null;
  bus: "virtio_blk" | "scsi" | "nvme" | string;
  actual_bytes?: number | null;
}

export interface DetectedPortInfo {
  port: number;
  protocol: string;
  scheme: "http" | "https" | string;
  source: string;
}

export interface WorkloadPortsResponse {
  workload_id: string;
  suggested_port: number | null;
  suggested_scheme: "http" | "https" | string;
  ports: DetectedPortInfo[];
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

export interface WireGuardPeerView {
  id: string;
  name: string;
  public_key: string;
  assigned_ip: string;
  tunnel_mode: "split" | "full" | string;
  allowed_ips?: string[];
  missing_cidrs?: string[];
  enabled: boolean;
  created_at_ms: number;
  latest_handshake_sec: number;
  rx_bytes: number;
  tx_bytes: number;
  remote_endpoint: string;
  online: boolean;
}

export interface WireGuardConfigView {
  enabled: boolean;
  interface: string;
  listen_port: number;
  server_ip: string;
  subnet_cidr: string;
  endpoint: string;
  dns_server: string;
  server_public_key: string;
}

export interface WireGuardSnapshot {
  wg_installed: boolean;
  qrencode_installed: boolean;
  interface_up: boolean;
  last_error: string | null;
  config: WireGuardConfigView;
  split_allowed_ips?: string[];
  peers: WireGuardPeerView[];
}

export interface CreatedWireGuardPeerBundle {
  peer: WireGuardPeerView;
  client_config: string;
  qr_rows: string[];
}

export interface RegistryItem {
  id: string;
  label: string;
  kind: "vm" | "lxc" | "oci" | string;
  description: string;
  filename: string;
  download_url: string;
  approx_size: string;
  source: string;
  stars?: number | null;
  official: boolean;
  installed: boolean;
}

export interface RegistrySearchResponse {
  kind: string;
  query: string;
  arch: string;
  items: RegistryItem[];
}

export interface Dns01TlsStatus {
  enabled: boolean;
  provider: string | null;
  wildcard_domain: string | null;
  token_configured: boolean;
  cloudflare_module_installed: boolean;
  env_file: string;
}

export interface PciDeviceInfo {
  address: string;
  vendor_id: string;
  device_id: string;
  class_code: string;
  class_name: string;
  description: string;
  driver: string | null;
  iommu_group: number | null;
  vfio_bound: boolean;
  is_gpu: boolean;
  is_usb: boolean;
}

export interface HostPciSnapshot {
  iommu_enabled: boolean;
  vfio_loaded: boolean;
  devices: PciDeviceInfo[];
}

export interface WorkloadMetricSample {
  ts_ms: number;
  cpu_pct: number;
  rss_bytes: number;
  disk_read_bytes: number;
  disk_write_bytes: number;
  net_rx_bytes: number;
  net_tx_bytes: number;
}

export interface WorkloadMetricsSnapshot {
  workload_id: string;
  running: boolean;
  pid: number;
  current: WorkloadMetricSample;
  history: WorkloadMetricSample[];
}

export interface MigrateWorkloadResponse {
  ok: boolean;
  workload_id: string;
  from_node: number;
  target_node: number;
  stopped_local: boolean;
  started_local: boolean;
  message: string;
}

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

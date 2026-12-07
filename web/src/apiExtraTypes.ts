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

export interface LldapUserView {
  id: string;
  email: string;
  display_name: string;
  groups: string[];
  creation_date: string;
}

export interface LldapGroupView {
  id: number;
  display_name: string;
}

export interface AutheliaAccessRule {
  domain: string;
  policy: "bypass" | "one_factor" | "two_factor" | "deny" | string;
  subject: string;
}

export interface AutheliaOidcClientView {
  client_id: string;
  client_name: string;
  public: boolean;
  authorization_policy: string;
  require_pkce: boolean;
  redirect_uris: string[];
  scopes: string[];
}

export interface AutheliaSnapshot {
  authelia_configured: boolean;
  authelia_active: boolean;
  lldap_installed: boolean;
  lldap_active: boolean;
  lldap_configured: boolean;
  directory_error: string | null;
  domain: string;
  portal_url: string;
  discovery_url: string;
  ldap_address: string;
  ldap_base_dn: string | null;
  latest_notification: string | null;
  config: {
    default_policy: "one_factor" | "two_factor" | string;
    totp_issuer: string;
    webauthn_display_name: string;
    regulation: {
      max_retries: number;
      find_time: string;
      ban_time: string;
    };
    notifier: {
      mode: "filesystem" | "smtp" | string;
      address: string;
      username: string;
      has_password: boolean;
      sender: string;
    };
    access_rules: AutheliaAccessRule[];
  };
  users: LldapUserView[];
  groups: LldapGroupView[];
  oidc_clients: AutheliaOidcClientView[];
}

export interface CreatedOidcClientResult {
  client_id: string;
  client_name: string;
  client_secret: string | null;
  public: boolean;
  redirect_uris: string[];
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

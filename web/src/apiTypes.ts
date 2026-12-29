export * from "./apiExtraTypes";
import type { WorkloadDiskInfo, WorkloadMount } from "./apiExtraTypes";

export interface AuthUser {
  sub: string;
  username: string;
  email: string;
  role: "viewer" | "operator" | "admin";
  groups: string[];
  auth_method: string;
}

export interface AuthMeResponse {
  authenticated: boolean;
  oidc_configured: boolean;
  native_configured?: boolean;
  enforce_auth: boolean;
  user: AuthUser | null;
}

export interface NodeStatus {
  node_id: number;
  raft_role: string;
  raft_term: number;
  last_applied_index: number;
  providers: number;
  offloads: number;
  workloads: number;
  secrets: number;
  caller: string;
  role: string;
  packs?: {
    games: boolean;
    party: boolean;
  };
  vault_sealed?: boolean;
  sealed_boot?: boolean;
}

export interface TelemetryPoint {
  time: string;
  cpu: number;
  ram: number;
  gpu: number;
}

export interface TelemetryResponse {
  cpu_util: number;
  ram_util: number;
  disk_util: number;
  gpu_util: number;
  gpu_sessions: number;
}

export interface ClusterNode {
  node_id: number;
  addr: string;
  is_voter: boolean;
  is_leader: boolean;
}

export interface WorkloadItem {
  id: string;
  kind: string;
  state: "running" | "stopped" | "sleeping" | "failed";
  pid: number;
  ip: string;
  dhcp_ip?: string | null;
  dns_name: string;
  vcpus: number;
  memory_bytes: number;
  image?: string;
  network?: string;
  command_line: string;
  log_path: string;
  message: string;
  sleeping?: boolean;
  slept_at_ms?: number | null;
  target_node?: number | null;
  cpu_pct?: number | null;
  rss_bytes?: number | null;
}

export interface CloudInitConfig {
  enabled: boolean;
  hostname: string;
  username: string;
  password: string;
  ssh_pwauth: boolean;
  ssh_authorized_keys: string[];
  packages: string[];
  runcmd: string[];
  timezone: string;
  use_dhcp: boolean;
  nameservers: string[];
  custom_user_data: string;
}

export interface WorkloadNicInfo {
  index: number;
  network: string;
  bridge: string;
  ip: string;
  dhcp_ip?: string | null;
  mac: string;
  primary: boolean;
}

export interface WorkloadInspect {
  workload: WorkloadItem;
  config_preview: string;
  image?: string | null;
  network?: string | null;
  extra_networks?: string[];
  nics?: WorkloadNicInfo[];
  disks?: WorkloadDiskInfo[];
  pci_passthrough?: string[];
  start_on_boot?: boolean;
  mounts?: WorkloadMount[];
  env?: Record<string, string>;
  restart?: string | null;
  disk_size_bytes?: number | null;
  cloud_init?: CloudInitConfig | null;
  boot_order?: "disk_first" | "cdrom_first" | "network_first" | null;
  cdrom_iso?: string | null;
  mac_address?: string | null;
}

export interface ProviderHealthInfo {
  healthy: boolean;
  circuit_open: boolean;
  consecutive_failures: number;
  ema_rtt_ms: number | null;
  tested: boolean;
}

export interface OffloadProvider {
  id: string;
  kind: string;
  target: string;
  region?: string | null;
  force_path_style?: boolean | null;
  health?: ProviderHealthInfo;
}

export interface OffloadRouteInfo {
  id: string;
  engine: string;
  bucket?: string | null;
  listen_host?: string | null;
  client_encryption?: boolean | null;
  mode: string;
  monthly_spend_usd: number;
  storage_spend_usd?: number;
  projected_monthly_storage_usd?: number;
  stored_bytes?: number;
  monthly_budget_usd: number | null;
  monthly_egress_gb: number;
  max_egress_gb_month: number | null;
  requests: number;
  on_budget_exceeded: string;
}

export interface S3CacheStats {
  used_bytes: number;
  max_bytes: number;
  entries: number;
  hits: number;
  misses: number;
}

export interface OffloadsResponse {
  month_key?: string;
  s3_gateway_endpoint?: string;
  cache?: S3CacheStats;
  providers: OffloadProvider[];
  routes: OffloadRouteInfo[];
}

export interface ProviderTestResult {
  ok: boolean;
  status_code: number;
  latency_ms: number;
  buckets_found: string[];
  message: string;
}

export interface RouteS3Credentials {
  route_id: string;
  endpoint: string;
  sdn_ip_endpoint: string;
  bucket: string;
  region: string;
  force_path_style: boolean;
  access_key_id: string;
  secret_access_key: string;
}

export interface BucketObjectEntry {
  key: string;
  size: number;
  etag: string;
  in_cache: boolean;
}

export interface BackupRecord {
  id: string;
  workload_id: string;
  workload_kind: string;
  route_id: string;
  bucket: string;
  object_prefix: string;
  chunk_count: number;
  uncompressed_bytes: number;
  stored_bytes: number;
  encrypted: boolean;
  created_at_ms: number;
  status: string;
  note: string;
}

export interface BackupSchedule {
  id: string;
  workload_id: string;
  route_id: string;
  interval_hours: number;
  keep_last: number;
  enabled: boolean;
  last_run_ms: number | null;
  next_run_ms: number;
}

export interface BackupsResponse {
  backups: BackupRecord[];
  schedules: BackupSchedule[];
}

export interface PendingPackage {
  name: string;
  current_version: string;
  candidate_version: string;
  is_klyro_package: boolean;
  requires_reboot: boolean;
}

export interface UpdateCheckResponse {
  channel: string;
  repo_url: string;
  snapshot_backend: string;
  reboot_required: boolean;
  pending: PendingPackage[];
}

export interface SnapshotItem {
  id: string;
  backend: string;
  created: string;
}

export interface ApiTokenItem {
  id: string;
  label: string;
  role: string;
  created_at: number;
}


export interface HostServiceInfo {
  name: string;
  label: string;
  state: "active" | "inactive" | "available" | "missing" | string;
  detail: string;
  installable: boolean;
  optional?: boolean;
}

export interface HostInterfaceInfo {
  name: string;
  state: string;
  mac: string;
  ipv4: string[];
  rx_bytes: number;
  tx_bytes: number;
  is_bridge: boolean;
}

export interface StoragePoolInfo {
  name: string;
  mountpoint: string;
  fstype: string;
  total_bytes: number;
  used_bytes: number;
  avail_bytes: number;
  used_pct: number;
}

export interface HostSnapshot {
  hostname: string;
  os_name: string;
  kernel: string;
  arch: string;
  uptime_secs: number;
  load_avg: [number, number, number];
  cpu_model: string;
  cpu_cores: number;
  mem_total_bytes: number;
  mem_used_bytes: number;
  mem_avail_bytes: number;
  kvm_available: boolean;
  services: HostServiceInfo[];
  interfaces: HostInterfaceInfo[];
  storage_pools: StoragePoolInfo[];
}

export interface TaskRecord {
  id: string;
  kind: string;
  title: string;
  target: string;
  status: "running" | "succeeded" | "failed" | string;
  progress_pct?: number | null;
  stage?: string | null;
  bytes_done?: number | null;
  bytes_total?: number | null;
  speed_bps?: number | null;
  eta_secs?: number | null;
  started_at_ms: number;
  finished_at_ms?: number | null;
  summary: string;
  lines: string[];
}

export interface SdnNetworkInfo {
  name: string;
  cidr: string;
  gateway: string;
  prefix_len: number;
  capacity: number;
  allocated_count: number;
  allocations: { owner: string; ip: string }[];
  builtin: boolean;
}

export interface DnsRecordInfo {
  fqdn: string;
  ip: string;
  kind: string;
  source?: "workload" | "custom" | string;
}

export interface DnsmasqStatus {
  installed: boolean;
  running: boolean;
  pid: number | null;
  bridge: string;
  listen_ip: string;
  port: number;
  domain: string;
  search_domains: string[];
  upstream_servers: string[];
  dhcp_enabled: boolean;
  hosts_path: string;
  resolv_conf_path: string;
  last_error: string | null;
}

export interface NetworksResponse {
  networks: SdnNetworkInfo[];
  dns_records: DnsRecordInfo[];
  offload_gateway: string;
  dnsmasq?: DnsmasqStatus;
  interfaces: HostInterfaceInfo[];
}

export interface LocalImageInfo {
  name: string;
  kind: string;
  size_bytes: number;
  modified_ms: number;
  path: string;
}

export interface CatalogImage {
  id: string;
  label: string;
  kind: "vm" | "lxc" | "oci" | string;
  description: string;
  filename: string;
  download_url: string;
  approx_size: string;
  installed: boolean;
}

export interface StorageResponse {
  pools: StoragePoolInfo[];
  local_images: LocalImageInfo[];
  catalog: CatalogImage[];
  images_dir: string;
}

export interface JoinTokenResponse {
  next_node_id: number;
  leader_addr: string;
  token: string;
  token_id: string;
  command: string;
}

export interface ConsoleSessionInfo {
  id: string;
  target: string;
  command: string;
  created_at_ms: number;
}

export interface PublishedRoute {
  hostname: string;
  workload_id: string | null;
  upstream_host: string;
  upstream_port: number;
  upstream_scheme: "http" | "https" | string;
  tls_insecure_skip_verify: boolean;
  protect_sso: boolean;
  tls_internal: boolean;
  enabled: boolean;
  wake_on_http?: boolean;
  idle_sleep_mins?: number | null;
  created_at_ms: number;
}

export interface CaddyRoutesStatus {
  caddy_installed: boolean;
  caddy_active: boolean;
  base_domain: string | null;
  custom_base_domain: string | null;
  klyro_domain: string | null;
  cookie_domain: string | null;
  cookie_domains: string[];
  routes_file: string;
  last_error: string | null;
  dns01?: import("./apiExtraTypes").Dns01TlsStatus;
}

export interface RoutesResponse {
  routes: PublishedRoute[];
  status: CaddyRoutesStatus;
}

export interface SystemdUnitInfo {
  unit: string;
  load_state: string;
  active_state: string;
  sub_state: string;
  enabled_state: string;
  description: string;
}

export interface AptUpgradablePkg {
  name: string;
  installed_version: string;
  candidate_version: string;
  arch: string;
  origin: string;
  security: boolean;
}

export interface AptInstalledPkg {
  name: string;
  version: string;
  arch: string;
  size_kib: number;
}

export interface HostPackagesSnapshot {
  upgradable: AptUpgradablePkg[];
  installed: AptInstalledPkg[];
  installed_count: number;
  security_count: number;
  reboot_required: boolean;
  reboot_packages: string[];
}

export interface HostProcessInfo {
  pid: number;
  ppid: number;
  user: string;
  cpu_pct: number;
  mem_pct: number;
  rss_bytes: number;
  state: string;
  elapsed: string;
  name: string;
  command: string;
}

export interface FirewallRule {
  id: string;
  direction: "input" | "forward" | string;
  action: "accept" | "drop" | "reject" | string;
  protocol: "tcp" | "udp" | "both" | "icmp" | string;
  port: string;
  source_cidr: string;
  comment: string;
  enabled: boolean;
  created_at_ms: number;
}

export interface PortForwardRule {
  id: string;
  protocol: "tcp" | "udp" | "both" | string;
  external_port: number;
  target_ip: string;
  target_port: number;
  workload_id: string | null;
  comment: string;
  enabled: boolean;
  created_at_ms: number;
}

export interface FirewallSnapshot {
  config: {
    enabled: boolean;
    default_input_policy: "accept" | "drop" | string;
    rules: FirewallRule[];
    port_forwards: PortForwardRule[];
  };
  status: {
    nft_installed: boolean;
    ufw_active: boolean;
    applied: boolean;
    last_error: string | null;
  };
}

export interface DiskPartitionInfo {
  name: string;
  path: string;
  size_bytes: number;
  fstype: string;
  mountpoint: string;
  label: string;
  uuid: string;
}

export interface NvmeSmartInfo {
  controller: string;
  pcie_address: string | null;
  pcie_link: string | null;
  firmware: string | null;
  controller_state: string | null;
  smart_healthy: boolean | null;
  critical_warning: number | null;
  temperature_c: number | null;
  percentage_used: number | null;
  available_spare: number | null;
  available_spare_threshold: number | null;
  data_read_bytes: number | null;
  data_written_bytes: number | null;
  power_on_hours: number | null;
  power_cycles: number | null;
  unsafe_shutdowns: number | null;
  media_errors: number | null;
}

export interface HostDiskInfo {
  name: string;
  path: string;
  model: string;
  serial: string;
  firmware: string;
  transport: string;
  rotational: boolean;
  is_nvme: boolean;
  size_bytes: number;
  smart_healthy: boolean | null;
  temperature_c: number | null;
  wear_pct: number | null;
  power_on_hours: number | null;
  nvme: NvmeSmartInfo | null;
  partitions: DiskPartitionInfo[];
}

export interface HostDisksSnapshot {
  disks: HostDiskInfo[];
  nvme_cli_installed: boolean;
  smartctl_installed: boolean;
}

export interface JournalEntry {
  ts_ms: number;
  priority: number;
  unit: string;
  pid: string;
  message: string;
}

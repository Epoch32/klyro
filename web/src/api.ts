import type {
  ApiTokenItem,
  AuthMeResponse,
  BackupSchedule,
  BackupsResponse,
  BucketObjectEntry,
  CaddyRoutesStatus,
  CloudInitConfig,
  ClusterNode,
  ConsoleSessionInfo,
  DnsmasqStatus,
  FirewallSnapshot,
  HostDisksSnapshot,
  HostPackagesSnapshot,
  HostProcessInfo,
  HostSnapshot,
  JoinTokenResponse,
  JournalEntry,
  NetworksResponse,
  NodeStatus,
  OffloadsResponse,
  ProviderTestResult,
  PublishedRoute,
  RouteS3Credentials,
  RoutesResponse,
  S3CacheStats,
  SnapshotItem,
  StorageResponse,
  SystemdUnitInfo,
  TaskRecord,
  TelemetryResponse,
  UpdateCheckResponse,
  WorkloadInspect,
  WorkloadItem
} from "./apiTypes";

import { createExtraApi } from "./apiExtra";

export * from "./apiTypes";

export async function apiFetch<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    credentials: "include",
    headers: {
      "Content-Type": "application/json",
      ...(init?.headers ?? {})
    },
    ...init
  });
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
    throw new Error(data?.error || `HTTP ${res.status}`);
  }
  return data as T;
}

export async function fetchAuthMe(): Promise<AuthMeResponse> {
  const res = await fetch("/auth/me", { credentials: "include" });
  const data = (await res.json()) as AuthMeResponse;
  return data;
}

export const api = {
  logout: () => apiFetch<{ logged_out: boolean }>("/auth/logout", { method: "POST" }),
  status: () => apiFetch<NodeStatus>("/v1/status"),
  telemetry: () => apiFetch<TelemetryResponse>("/v1/telemetry"),
  clusterNodes: () => apiFetch<{ leader_id: number; nodes: ClusterNode[] }>("/v1/cluster/nodes"),
  workloads: () => apiFetch<WorkloadItem[]>("/v1/workloads"),
  createWorkload: (payload: {
    id: string;
    kind: "vm" | "lxc" | "oci";
    vmm?: string;
    image?: string;
    template?: string;
    unprivileged?: boolean;
    vcpus: number;
    memory: string;
    network: string;
    extra_networks?: string[];
    dns_name?: string;
    cloud_init?: CloudInitConfig;
    pci_passthrough?: string[];
    target_node?: number | null;
  }) =>
    apiFetch<WorkloadItem>("/v1/workloads", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  updateCloudInit: (
    id: string,
    payload: { cloud_init: CloudInitConfig; reset_disk?: boolean; restart?: boolean }
  ) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/cloud-init`,
      {
        method: "PUT",
        body: JSON.stringify(payload)
      }
    ),
  deleteWorkload: (id: string) =>
    apiFetch<{ deleted: boolean }>(`/v1/workloads/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  importCompose: (yaml: string, network = "sdn.default", dryRun = false) =>
    apiFetch<{ applied: boolean; workloads: string[]; toml: string }>(
      "/v1/workloads/import-compose",
      {
        method: "POST",
        body: JSON.stringify({ yaml, network, dry_run: dryRun })
      }
    ),
  startWorkload: (id: string, dryRun = false) =>
    apiFetch<WorkloadItem>(`/v1/workloads/${encodeURIComponent(id)}/start`, {
      method: "POST",
      body: JSON.stringify({ dry_run: dryRun })
    }),
  stopWorkload: (id: string, force = false) =>
    apiFetch<WorkloadItem>(`/v1/workloads/${encodeURIComponent(id)}/stop`, {
      method: "POST",
      body: JSON.stringify({ force })
    }),
  restartWorkload: (id: string) =>
    apiFetch<WorkloadItem>(`/v1/workloads/${encodeURIComponent(id)}/restart`, {
      method: "POST"
    }),
  inspectWorkload: (id: string) =>
    apiFetch<WorkloadInspect>(`/v1/workloads/${encodeURIComponent(id)}/inspect`),
  workloadLogs: (id: string, tail = 120) =>
    apiFetch<{ id: string; logs: string }>(
      `/v1/workloads/${encodeURIComponent(id)}/logs?tail=${tail}`
    ),
  offloads: () => apiFetch<OffloadsResponse>("/v1/offloads"),
  createProvider: (payload: {
    id: string;
    endpoint: string;
    region: string;
    access_key?: string;
    secret_key?: string;
    force_path_style?: boolean;
  }) =>
    apiFetch<{ id: string; vault_uri: string }>("/v1/providers", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteProvider: (id: string) =>
    apiFetch<{ deleted: boolean }>(`/v1/providers/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  testProvider: (id: string) =>
    apiFetch<ProviderTestResult>(`/v1/providers/${encodeURIComponent(id)}/test`, {
      method: "POST"
    }),
  getOffloadCredentials: (id: string) =>
    apiFetch<RouteS3Credentials>(`/v1/offloads/${encodeURIComponent(id)}/credentials`),
  rotateOffloadCredentials: (id: string) =>
    apiFetch<RouteS3Credentials>(`/v1/offloads/${encodeURIComponent(id)}/credentials/rotate`, {
      method: "POST"
    }),
  listOffloadObjects: (id: string, prefix = "") =>
    apiFetch<{ route_id: string; bucket: string; objects: BucketObjectEntry[]; cache: S3CacheStats }>(
      `/v1/offloads/${encodeURIComponent(id)}/objects${prefix ? `?prefix=${encodeURIComponent(prefix)}` : ""}`
    ),
  uploadOffloadObject: (id: string, payload: { key: string; content_type: string; body_text: string }) =>
    apiFetch<{ ok: boolean; bucket: string; key: string; size: number; etag: string; backend: string }>(
      `/v1/offloads/${encodeURIComponent(id)}/objects`,
      {
        method: "POST",
        body: JSON.stringify(payload)
      }
    ),
  deleteOffloadObject: (id: string, key: string) =>
    apiFetch<{ deleted: boolean }>(
      `/v1/offloads/${encodeURIComponent(id)}/objects/${key.split("/").map(encodeURIComponent).join("/")}`,
      { method: "DELETE" }
    ),
  clearOffloadCache: (id: string) =>
    apiFetch<{ ok: boolean; cleared: number }>(
      `/v1/offloads/${encodeURIComponent(id)}/cache/clear`,
      { method: "POST" }
    ),
  resetOffloadSpend: (id: string) =>
    apiFetch<{ ok: boolean; id: string }>(
      `/v1/offloads/${encodeURIComponent(id)}/spend/reset`,
      { method: "POST" }
    ),
  listBackups: (workloadId?: string) =>
    apiFetch<BackupsResponse>(
      `/v1/backups${workloadId ? `?workload_id=${encodeURIComponent(workloadId)}` : ""}`
    ),
  createBackup: (payload: { workload_id: string; route_id: string; note?: string }) =>
    apiFetch<{ task_id: string }>("/v1/backups", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  restoreBackup: (id: string, targetWorkloadId?: string) =>
    apiFetch<{ task_id: string }>(`/v1/backups/${encodeURIComponent(id)}/restore`, {
      method: "POST",
      body: JSON.stringify({ target_workload_id: targetWorkloadId || null })
    }),
  deleteBackup: (id: string) =>
    apiFetch<{ deleted: boolean }>(`/v1/backups/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  createBackupSchedule: (payload: {
    workload_id: string;
    route_id: string;
    interval_hours: number;
    keep_last: number;
    enabled: boolean;
  }) =>
    apiFetch<BackupSchedule>("/v1/backups/schedules", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteBackupSchedule: (id: string) =>
    apiFetch<{ deleted: boolean }>(`/v1/backups/schedules/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  createOffload: (payload: {
    id: string;
    engine: string;
    provider_id: string;
    bucket?: string;
    listen_host?: string;
    cache_size?: string;
    mode?: string;
    monthly_budget_usd?: number | null;
    max_egress_gb_month?: number | null;
    on_budget_exceeded?: string;
  }) =>
    apiFetch<{ id: string; created: boolean }>("/v1/offloads", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteOffload: (id: string) =>
    apiFetch<{ deleted: boolean }>(`/v1/offloads/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  joinCluster: (nodeId: number, addr: string) =>
    apiFetch<{ joined: boolean; node_id: number; leader_id: number }>("/v1/cluster/join", {
      method: "POST",
      body: JSON.stringify({ node_id: nodeId, addr })
    }),
  listSecrets: () => apiFetch<{ paths: string[] }>("/v1/secrets"),
  putSecret: (path: string, value: string) =>
    apiFetch<{ vault_uri: string; raft_index: number }>("/v1/secrets", {
      method: "POST",
      body: JSON.stringify({ path, value })
    }),
  deleteSecret: (path: string) =>
    apiFetch<{ deleted: boolean }>(`/v1/secrets/${path}`, {
      method: "DELETE"
    }),
  setUpdateChannel: (channel: string, repoUrl = "") =>
    apiFetch<{ channel: string; repo_url: string }>("/v1/updates/channel", {
      method: "POST",
      body: JSON.stringify({ channel, repo_url: repoUrl })
    }),
  applyManifests: (files: { path: string; toml_content: string }[], dryRun = false) =>
    apiFetch<{
      applied: boolean;
      ok: boolean;
      raft_index?: number;
      diagnostics: { severity: string; file: string; subject: string; message: string }[];
    }>("/v1/manifests/apply", {
      method: "POST",
      body: JSON.stringify({ files, dry_run: dryRun })
    }),
  checkUpdates: () => apiFetch<UpdateCheckResponse>("/v1/updates/check"),
  applyUpdates: (klyroOnly: boolean, dryRun = false) =>
    apiFetch<{ applied: boolean; snapshot_id?: string; message: string; reboot_required: boolean }>(
      "/v1/updates/apply",
      {
        method: "POST",
        body: JSON.stringify({ klyro_only: klyroOnly, dry_run: dryRun })
      }
    ),
  snapshots: () => apiFetch<{ snapshots: SnapshotItem[] }>("/v1/updates/snapshots"),
  rollbackSnapshot: (snapshotId: string) =>
    apiFetch<{ message: string }>("/v1/updates/rollback", {
      method: "POST",
      body: JSON.stringify({ snapshot_id: snapshotId })
    }),
  listTokens: () => apiFetch<{ tokens: ApiTokenItem[] }>("/v1/tokens"),
  createToken: (label: string, role: string) =>
    apiFetch<{ token: string; record: ApiTokenItem }>("/v1/tokens", {
      method: "POST",
      body: JSON.stringify({ label, role })
    }),
  revokeToken: (id: string) =>
    apiFetch<{ revoked: boolean }>(`/v1/tokens/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  host: () => apiFetch<HostSnapshot>("/v1/host"),
  installComponent: (component: string) =>
    apiFetch<{ task_id: string }>("/v1/host/components/install", {
      method: "POST",
      body: JSON.stringify({ component })
    }),
  controlService: (name: string, action: "start" | "stop" | "restart") =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/host/services/${encodeURIComponent(name)}/${action}`,
      { method: "POST" }
    ),
  listSystemd: () => apiFetch<{ services: SystemdUnitInfo[] }>("/v1/host/systemd"),
  controlSystemd: (
    unit: string,
    action: "start" | "stop" | "restart" | "reload" | "enable" | "disable"
  ) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/host/systemd/${encodeURIComponent(unit)}/${action}`,
      { method: "POST" }
    ),
  systemdLogs: (unit: string, lines = 150) =>
    apiFetch<{ unit: string; logs: string }>(
      `/v1/host/systemd/${encodeURIComponent(unit)}/logs?lines=${lines}`
    ),
  listPackages: () => apiFetch<HostPackagesSnapshot>("/v1/host/packages"),
  refreshPackages: () =>
    apiFetch<{ task_id: string }>("/v1/host/packages/refresh", { method: "POST" }),
  upgradePackages: (packages: string[] = [], fullUpgrade = false) =>
    apiFetch<{ task_id: string }>("/v1/host/packages/upgrade", {
      method: "POST",
      body: JSON.stringify({ packages, full_upgrade: fullUpgrade })
    }),
  managePackages: (action: "install" | "remove" | "autoremove", packages: string[] = []) =>
    apiFetch<{ task_id: string }>("/v1/host/packages/manage", {
      method: "POST",
      body: JSON.stringify({ action, packages })
    }),
  listProcesses: () => apiFetch<{ processes: HostProcessInfo[] }>("/v1/host/processes"),
  signalProcess: (pid: number, signal: "TERM" | "KILL" | "HUP") =>
    apiFetch<{ ok: boolean; message: string }>(`/v1/host/processes/${pid}/signal`, {
      method: "POST",
      body: JSON.stringify({ signal })
    }),
  hostPower: (action: "reboot" | "poweroff") =>
    apiFetch<{ ok: boolean; message: string }>("/v1/host/power", {
      method: "POST",
      body: JSON.stringify({ action })
    }),
  listDisks: () => apiFetch<HostDisksSnapshot>("/v1/host/disks"),
  mountDisk: (device: string, mountpoint: string) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/host/disks/mount", {
      method: "POST",
      body: JSON.stringify({ device, mountpoint })
    }),
  unmountDisk: (mountpoint: string) =>
    apiFetch<{ ok: boolean; message: string }>("/v1/host/disks/unmount", {
      method: "POST",
      body: JSON.stringify({ mountpoint })
    }),
  hostLogs: (params: {
    boot?: string;
    priority?: number | null;
    unit?: string;
    search?: string;
    lines?: number;
  }) => {
    const qs = new URLSearchParams();
    if (params.boot) qs.set("boot", params.boot);
    if (typeof params.priority === "number") qs.set("priority", String(params.priority));
    if (params.unit) qs.set("unit", params.unit);
    if (params.search) qs.set("search", params.search);
    if (params.lines) qs.set("lines", String(params.lines));
    return apiFetch<{ entries: JournalEntry[] }>(`/v1/host/logs?${qs.toString()}`);
  },
  getFirewall: () => apiFetch<FirewallSnapshot>("/v1/firewall"),
  updateFirewallConfig: (enabled: boolean, default_input_policy: string) =>
    apiFetch<FirewallSnapshot>("/v1/firewall/config", {
      method: "PUT",
      body: JSON.stringify({ enabled, default_input_policy })
    }),
  addFirewallRule: (payload: {
    direction: string;
    action: string;
    protocol: string;
    port: string;
    source_cidr: string;
    comment: string;
  }) =>
    apiFetch<FirewallSnapshot>("/v1/firewall/rules", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteFirewallRule: (id: string) =>
    apiFetch<FirewallSnapshot>(`/v1/firewall/rules/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  addPortForward: (payload: {
    protocol: string;
    external_port: number;
    target_ip: string;
    target_port: number;
    workload_id?: string | null;
    comment: string;
  }) =>
    apiFetch<FirewallSnapshot>("/v1/firewall/forwards", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deletePortForward: (id: string) =>
    apiFetch<FirewallSnapshot>(`/v1/firewall/forwards/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  applyFirewall: () =>
    apiFetch<FirewallSnapshot>("/v1/firewall/apply", { method: "POST" }),
  bootstrapSso: (payload: {
    domain: string;
    admin_username: string;
    admin_email: string;
    admin_password: string;
  }) =>
    apiFetch<{ ok: boolean; public_url: string; message: string }>("/v1/host/bootstrap-sso", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  tasks: () => apiFetch<{ tasks: TaskRecord[] }>("/v1/tasks"),
  networks: () => apiFetch<NetworksResponse>("/v1/networks"),
  createNetwork: (name: string, cidr: string) =>
    apiFetch<{ name: string; cidr: string; gateway: string }>("/v1/networks", {
      method: "POST",
      body: JSON.stringify({ name, cidr })
    }),
  deleteNetwork: (name: string) =>
    apiFetch<{ deleted: string }>(`/v1/networks/${encodeURIComponent(name)}`, {
      method: "DELETE"
    }),
  upsertDnsRecord: (fqdn: string, ip: string) =>
    apiFetch<{ fqdn: string; ip: string; dnsmasq: DnsmasqStatus }>("/v1/networks/dns/records", {
      method: "POST",
      body: JSON.stringify({ fqdn, ip })
    }),
  deleteDnsRecord: (fqdn: string) =>
    apiFetch<{ deleted: string; dnsmasq: DnsmasqStatus }>(
      `/v1/networks/dns/records/${encodeURIComponent(fqdn)}`,
      { method: "DELETE" }
    ),
  updateDnsConfig: (payload: {
    domain?: string;
    upstream_servers?: string[];
    enable_dhcp?: boolean;
  }) =>
    apiFetch<{ dnsmasq: DnsmasqStatus }>("/v1/networks/dns/config", {
      method: "PUT",
      body: JSON.stringify(payload)
    }),
  reloadDns: () =>
    apiFetch<{ dnsmasq: DnsmasqStatus }>("/v1/networks/dns/reload", {
      method: "POST"
    }),
  routes: () => apiFetch<RoutesResponse>("/v1/routes"),
  upsertRoute: (payload: {
    hostname: string;
    workload_id?: string | null;
    upstream_host: string;
    upstream_port: number;
    upstream_scheme?: string;
    tls_insecure_skip_verify?: boolean;
    protect_sso?: boolean;
    tls_internal?: boolean;
    enabled?: boolean;
  }) =>
    apiFetch<{ route: PublishedRoute; status: CaddyRoutesStatus }>("/v1/routes", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  updateRoute: (
    hostname: string,
    payload: Partial<{
      workload_id: string | null;
      upstream_host: string;
      upstream_port: number;
      upstream_scheme: string;
      tls_insecure_skip_verify: boolean;
      protect_sso: boolean;
      tls_internal: boolean;
      enabled: boolean;
    }>
  ) =>
    apiFetch<{ route: PublishedRoute; status: CaddyRoutesStatus }>(
      `/v1/routes/${encodeURIComponent(hostname)}`,
      {
        method: "PUT",
        body: JSON.stringify(payload)
      }
    ),
  deleteRoute: (hostname: string) =>
    apiFetch<{ deleted: string; status: CaddyRoutesStatus }>(
      `/v1/routes/${encodeURIComponent(hostname)}`,
      { method: "DELETE" }
    ),
  reloadRoutes: () =>
    apiFetch<{ ok: boolean; status: CaddyRoutesStatus }>("/v1/routes/reload", {
      method: "POST"
    }),
  updateRoutesConfig: (defaultBaseDomain: string) =>
    apiFetch<{ default_base_domain: string | null; status: CaddyRoutesStatus }>(
      "/v1/routes/config",
      {
        method: "PUT",
        body: JSON.stringify({ default_base_domain: defaultBaseDomain })
      }
    ),
  storage: () => apiFetch<StorageResponse>("/v1/storage"),
  pullImage: (catalogId: string, url = "") =>
    apiFetch<{ task_id: string }>("/v1/images/pull", {
      method: "POST",
      body: JSON.stringify({ catalog_id: catalogId, url })
    }),
  deleteImage: (name: string) =>
    apiFetch<{ deleted: string }>(`/v1/images/${encodeURIComponent(name)}`, {
      method: "DELETE"
    }),
  createJoinToken: () =>
    apiFetch<JoinTokenResponse>("/v1/cluster/join-token", { method: "POST" }),
  listConsoleSessions: () => apiFetch<{ sessions: ConsoleSessionInfo[] }>("/v1/console/sessions"),
  createConsoleSession: (target = "host", cols = 100, rows = 28) =>
    apiFetch<{ session: ConsoleSessionInfo; scrollback?: string }>("/v1/console/sessions", {
      method: "POST",
      body: JSON.stringify({ target, cols, rows })
    }),
  sendConsoleInput: (id: string, payload: { data?: string; cols?: number; rows?: number }) =>
    apiFetch<{ ok: boolean }>(`/v1/console/sessions/${encodeURIComponent(id)}/input`, {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  closeConsoleSession: (id: string) =>
    apiFetch<{ closed: boolean }>(`/v1/console/sessions/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  ...createExtraApi(apiFetch)
};


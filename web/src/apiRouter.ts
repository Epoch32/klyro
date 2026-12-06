import { signal } from "@epoch32/visage";

export interface VlanBridgeConfig {
  id: string;
  name: string;
  bridge_name: string;
  parent_iface: string;
  vlan_id?: number | null;
  cidr: string;
  zone: string;
  nat_masquerade: boolean;
  dhcp_enabled?: boolean;
  dhcp_range_start?: string;
  dhcp_range_end?: string;
  dhcp_lease_time?: string;
  enabled: boolean;
}

export interface DhcpReservation {
  id: string;
  mac: string;
  ip: string;
  hostname: string;
  comment: string;
}

export interface ActiveDhcpLease {
  expires_epoch: number;
  mac: string;
  ip: string;
  hostname: string;
  client_id: string;
}

export interface QosRuleView {
  id: string;
  interface: string;
  bandwidth_mbps: number;
  diffserv: string;
  nat_aware: boolean;
  wash: boolean;
  ack_filter: boolean;
  comment: string;
  enabled: boolean;
  active: boolean;
  sent_bytes: number;
  sent_packets: number;
  dropped: number;
  ecn_marked: number;
}

export interface ConntrackFlow {
  protocol: string;
  state: string;
  ttl_secs: number;
  src_ip: string;
  src_port?: number | null;
  dst_ip: string;
  dst_port?: number | null;
  reply_src: string;
  reply_dst: string;
  nat_active: boolean;
  packets: number;
  bytes: number;
}

export interface ConntrackSnapshot {
  total_flows: number;
  conntrack_cli_installed: boolean;
  tcpdump_installed: boolean;
  flows: ConntrackFlow[];
}

export interface NetworkZone {
  id: string;
  label: string;
  description: string;
  interfaces: string[];
  builtin: boolean;
}

export interface ZonePolicyRule {
  id: string;
  from_zone: string;
  to_zone: string;
  action: "allow" | "drop" | "established_only";
  protocol: "any" | "tcp" | "udp" | "both" | "icmp";
  port: string;
  comment: string;
  enabled: boolean;
}

export interface StaticRouteEntry {
  id: string;
  destination: string;
  gateway: string;
  interface: string;
  metric?: number | null;
  comment: string;
  enabled: boolean;
}

export interface VpnGatewayView {
  id: string;
  name: string;
  interface: string;
  table_id: number;
  address: string;
  peer_public_key: string;
  endpoint: string;
  dns: string;
  mtu?: number | null;
  enabled: boolean;
  active: boolean;
  rx_bytes: number;
  tx_bytes: number;
  latest_handshake_epoch: number;
}

export interface PolicyRouteRule {
  id: string;
  name: string;
  source_cidr: string;
  gateway_id: string;
  kill_switch: boolean;
  priority: number;
  enabled: boolean;
}

export interface RouterSnapshot {
  vlans: VlanBridgeConfig[];
  zones: NetworkZone[];
  zone_policies: ZonePolicyRule[];
  static_routes: StaticRouteEntry[];
  vpn_gateways: VpnGatewayView[];
  policy_routes: PolicyRouteRule[];
  dhcp_reservations: DhcpReservation[];
  qos_rules: QosRuleView[];
  detected_wan_iface?: string | null;
  kernel_routes: string[];
  kernel_rules: string[];
  rendered_nft: string;
  last_error?: string | null;
}

export function vlanSdnName(bridgeName: string): string {
  let slug = bridgeName
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]/g, "_");
  if (!slug || !/^[a-z]/.test(slug)) slug = `v${slug}`;
  return `sdn.${slug}`;
}

export function cidrToSubnet(cidr: string): string {
  const [ip, pfxRaw] = cidr.trim().split("/");
  const pfx = Number(pfxRaw);
  if (!ip || !Number.isInteger(pfx) || pfx < 0 || pfx > 32) return cidr;
  const parts = ip.split(".").map(Number);
  if (parts.length !== 4 || parts.some((p) => !Number.isInteger(p) || p < 0 || p > 255)) {
    return cidr;
  }
  const num = ((parts[0] << 24) | (parts[1] << 16) | (parts[2] << 8) | parts[3]) >>> 0;
  const mask = pfx === 0 ? 0 : (~0 << (32 - pfx)) >>> 0;
  const net = (num & mask) >>> 0;
  return `${(net >>> 24) & 255}.${(net >>> 16) & 255}.${(net >>> 8) & 255}.${net & 255}/${pfx}`;
}

async function routerFetch<T>(path: string, init?: RequestInit): Promise<T> {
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

export const routerApi = {
  get: () => routerFetch<RouterSnapshot>("/v1/router"),
  apply: () => routerFetch<RouterSnapshot>("/v1/router/apply", { method: "POST" }),
  createVlan: (payload: {
    name: string;
    bridge_name: string;
    parent_iface: string;
    vlan_id?: number | null;
    cidr: string;
    zone: string;
    nat_masquerade: boolean;
    dhcp_enabled?: boolean;
    dhcp_range_start?: string;
    dhcp_range_end?: string;
    dhcp_lease_time?: string;
    enabled?: boolean;
  }) =>
    routerFetch<RouterSnapshot>("/v1/router/vlans", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteVlan: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/vlans/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  updateVlan: (
    id: string,
    payload: {
      name: string;
      cidr: string;
      zone: string;
      nat_masquerade: boolean;
      dhcp_enabled?: boolean;
      dhcp_range_start?: string;
      dhcp_range_end?: string;
      dhcp_lease_time?: string;
      enabled: boolean;
    }
  ) =>
    routerFetch<RouterSnapshot>(`/v1/router/vlans/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(payload)
    }),
  createZone: (payload: {
    id: string;
    label: string;
    description: string;
    interfaces: string[];
  }) =>
    routerFetch<RouterSnapshot>("/v1/router/zones", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  updateZone: (
    id: string,
    payload: { label: string; description: string; interfaces: string[] }
  ) =>
    routerFetch<RouterSnapshot>(`/v1/router/zones/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(payload)
    }),
  deleteZone: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/zones/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  createZonePolicy: (payload: {
    from_zone: string;
    to_zone: string;
    action: "allow" | "drop" | "established_only";
    protocol?: string;
    port?: string;
    comment?: string;
    enabled?: boolean;
    replace_wildcard?: boolean;
  }) =>
    routerFetch<RouterSnapshot>("/v1/router/zone-policies", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteZonePolicy: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/zone-policies/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  createStaticRoute: (payload: {
    destination: string;
    gateway: string;
    interface?: string;
    metric?: number | null;
    comment?: string;
  }) =>
    routerFetch<RouterSnapshot>("/v1/router/static-routes", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  toggleStaticRoute: (id: string) =>
    routerFetch<RouterSnapshot>(
      `/v1/router/static-routes/${encodeURIComponent(id)}/toggle`,
      { method: "POST" }
    ),
  deleteStaticRoute: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/static-routes/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  createVpnGateway: (payload: { name: string; wg_conf: string }) =>
    routerFetch<RouterSnapshot>("/v1/router/vpn-gateways", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  toggleVpnGateway: (id: string) =>
    routerFetch<RouterSnapshot>(
      `/v1/router/vpn-gateways/${encodeURIComponent(id)}/toggle`,
      { method: "POST" }
    ),
  deleteVpnGateway: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/vpn-gateways/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  createPolicyRoute: (payload: {
    name: string;
    source_cidr: string;
    gateway_id: string;
    kill_switch: boolean;
    priority: number;
  }) =>
    routerFetch<RouterSnapshot>("/v1/router/policy-routes", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  togglePolicyRoute: (id: string) =>
    routerFetch<RouterSnapshot>(
      `/v1/router/policy-routes/${encodeURIComponent(id)}/toggle`,
      { method: "POST" }
    ),
  deletePolicyRoute: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/policy-routes/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  listDhcpLeases: () =>
    routerFetch<{ leases: ActiveDhcpLease[] }>("/v1/router/dhcp/leases"),
  createDhcpReservation: (payload: {
    mac: string;
    ip: string;
    hostname?: string;
    comment?: string;
  }) =>
    routerFetch<RouterSnapshot>("/v1/router/dhcp/reservations", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteDhcpReservation: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/dhcp/reservations/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  createQos: (payload: {
    interface: string;
    bandwidth_mbps: number;
    diffserv: string;
    nat_aware: boolean;
    wash: boolean;
    ack_filter: boolean;
    comment?: string;
  }) =>
    routerFetch<RouterSnapshot>("/v1/router/qos", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  toggleQos: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/qos/${encodeURIComponent(id)}/toggle`, {
      method: "POST"
    }),
  deleteQos: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/qos/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  listConntrack: (q = "", limit = 200) =>
    routerFetch<ConntrackSnapshot>(
      `/v1/router/conntrack?q=${encodeURIComponent(q)}&limit=${limit}`
    ),
  dropConntrack: (payload: {
    protocol: string;
    src_ip: string;
    dst_ip: string;
    src_port?: number | null;
    dst_port?: number | null;
  }) =>
    routerFetch<{ dropped: boolean }>("/v1/router/conntrack/drop", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  capturePcap: async (payload: {
    interface: string;
    filter: string;
    duration_secs: number;
    max_packets: number;
  }): Promise<{ blob: Blob; filename: string }> => {
    const res = await fetch("/v1/router/pcap", {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload)
    });
    if (!res.ok) {
      const text = await res.text();
      let msg = `HTTP ${res.status}`;
      try {
        msg = JSON.parse(text)?.error || msg;
      } catch {
        if (text) msg = text;
      }
      throw new Error(msg);
    }
    const disp = res.headers.get("content-disposition") || "";
    const match = disp.match(/filename="([^"]+)"/);
    const filename = match?.[1] || `klyro-${payload.interface}.pcap`;
    return { blob: await res.blob(), filename };
  }
};

export const routerSnap = signal<RouterSnapshot | null>(null);

export async function refreshRouter(): Promise<RouterSnapshot | null> {
  try {
    const snap = await routerApi.get();
    routerSnap.set(snap);
    return snap;
  } catch {
    return null;
  }
}

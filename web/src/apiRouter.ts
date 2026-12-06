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
  enabled: boolean;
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
  detected_wan_iface?: string | null;
  kernel_routes: string[];
  last_error?: string | null;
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
  deletePolicyRoute: (id: string) =>
    routerFetch<RouterSnapshot>(`/v1/router/policy-routes/${encodeURIComponent(id)}`, {
      method: "DELETE"
    })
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

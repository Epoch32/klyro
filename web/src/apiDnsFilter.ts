export interface BlocklistSourceInfo {
  id: string;
  name: string;
  url: string;
  enabled: boolean;
  domain_count: number;
  last_synced_ms: number | null;
  last_error: string | null;
}

export interface DnsFilterConfig {
  enabled: boolean;
  log_queries: boolean;
  lists: BlocklistSourceInfo[];
  allowlist: string[];
  denylist: string[];
  total_blocked_domains: number;
  last_compiled_ms: number | null;
}

export interface DnsQueryEntry {
  ts: string;
  qtype: string;
  domain: string;
  client_ip: string;
  action: "blocked" | "allowed" | "cached" | string;
}

export interface DnsTopItem {
  key: string;
  count: number;
}

export interface DnsQueryLogSnapshot {
  total_queries: number;
  blocked_queries: number;
  block_rate_pct: number;
  top_blocked: DnsTopItem[];
  top_clients: DnsTopItem[];
  entries: DnsQueryEntry[];
}

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    credentials: "include",
    headers: { "Content-Type": "application/json", ...(init?.headers ?? {}) },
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
  if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
  return data as T;
}

export const dnsFilterApi = {
  get: () =>
    req<{ config: DnsFilterConfig; queries: DnsQueryLogSnapshot }>("/v1/networking/dns-filter"),
  updateConfig: (payload: {
    enabled?: boolean;
    log_queries?: boolean;
    allowlist?: string[];
    denylist?: string[];
  }) =>
    req<{ config: DnsFilterConfig }>("/v1/networking/dns-filter/config", {
      method: "PUT",
      body: JSON.stringify(payload)
    }),
  upsertList: (payload: { id?: string; name: string; url: string; enabled: boolean }) =>
    req<{ config: DnsFilterConfig }>("/v1/networking/dns-filter/lists", {
      method: "POST",
      body: JSON.stringify(payload)
    }),
  deleteList: (id: string) =>
    req<{ config: DnsFilterConfig }>(`/v1/networking/dns-filter/lists/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  syncLists: () =>
    req<{ config: DnsFilterConfig }>("/v1/networking/dns-filter/sync", { method: "POST" }),
  queries: (q = "", blockedOnly = false, limit = 120) => {
    const p = new URLSearchParams({ limit: String(limit) });
    if (q) p.set("q", q);
    if (blockedOnly) p.set("blocked_only", "true");
    return req<DnsQueryLogSnapshot>(`/v1/networking/dns-filter/queries?${p.toString()}`);
  }
};

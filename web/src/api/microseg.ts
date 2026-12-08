import { apiFetch } from "../api";

export type MicrosegMode = "off" | "learning" | "audit" | "enforce";
export type FlowStatus = "observed" | "allowed" | "unexpected";

export interface ObservedFlow {
  id: string;
  src_workload: string;
  dst_workload: string;
  protocol: string;
  dst_port: number;
  first_seen_ms: number;
  last_seen_ms: number;
  hits: number;
  bytes: number;
  status: FlowStatus;
}

export interface MicrosegPolicyRule {
  id: string;
  src_workload: string;
  dst_workload: string;
  protocol: string;
  dst_port: number;
  comment: string;
  enabled: boolean;
  learned: boolean;
  created_at_ms: number;
}

export interface MicrosegViolation {
  id: string;
  ts_ms: number;
  src_workload: string;
  dst_workload: string;
  protocol: string;
  dst_port: number;
  action_taken: "audited" | "blocked";
  resolved: boolean;
}

export interface WorkloadEndpoint {
  workload_id: string;
  ip: string;
  quarantined: boolean;
}

export interface MicrosegConfig {
  mode: MicrosegMode;
  alert_on_violation: boolean;
  allow_host_management: boolean;
  rules: MicrosegPolicyRule[];
  quarantined: string[];
  observed: ObservedFlow[];
  violations: MicrosegViolation[];
}

export interface MicrosegStats {
  total_endpoints: number;
  allowed_rules: number;
  observed_flows: number;
  active_violations: number;
  quarantined_count: number;
}

export interface MicrosegOverview {
  config: MicrosegConfig;
  endpoints: WorkloadEndpoint[];
  stats: MicrosegStats;
  nft_installed: boolean;
  applied: boolean;
  last_error: string | null;
  nft_preview: string;
}

export interface AddMicrosegRuleRequest {
  src_workload: string;
  dst_workload: string;
  protocol: string;
  dst_port: number;
  comment?: string;
}

export const microsegApi = {
  get: () => apiFetch<MicrosegOverview>("/v1/networking/microseg"),

  setMode: (mode: MicrosegMode, alertOnViolation?: boolean) =>
    apiFetch<{ overview: MicrosegOverview; apply_warning?: string | null }>(
      "/v1/networking/microseg/mode",
      {
        method: "PUT",
        body: JSON.stringify({
          mode,
          alert_on_violation: alertOnViolation
        })
      }
    ),

  lockdown: (enforce = true) =>
    apiFetch<{ added_rules: number; overview: MicrosegOverview; apply_warning?: string | null }>(
      "/v1/networking/microseg/lockdown",
      {
        method: "POST",
        body: JSON.stringify({ enforce })
      }
    ),

  scanNow: () =>
    apiFetch<{ new_violations: number; overview: MicrosegOverview }>(
      "/v1/networking/microseg/scan",
      { method: "POST" }
    ),

  addRule: (req: AddMicrosegRuleRequest) =>
    apiFetch<{ rule: MicrosegPolicyRule; overview: MicrosegOverview; apply_warning?: string | null }>(
      "/v1/networking/microseg/rules",
      {
        method: "POST",
        body: JSON.stringify(req)
      }
    ),

  toggleRule: (id: string, enabled: boolean) =>
    apiFetch<{ overview: MicrosegOverview; apply_warning?: string | null }>(
      `/v1/networking/microseg/rules/${encodeURIComponent(id)}`,
      {
        method: "PATCH",
        body: JSON.stringify({ enabled })
      }
    ),

  deleteRule: (id: string) =>
    apiFetch<{ overview: MicrosegOverview; apply_warning?: string | null }>(
      `/v1/networking/microseg/rules/${encodeURIComponent(id)}`,
      { method: "DELETE" }
    ),

  allowViolation: (id: string) =>
    apiFetch<{ rule: MicrosegPolicyRule; overview: MicrosegOverview; apply_warning?: string | null }>(
      `/v1/networking/microseg/violations/${encodeURIComponent(id)}/allow`,
      { method: "POST" }
    ),

  clearViolations: () =>
    apiFetch<{ overview: MicrosegOverview }>("/v1/networking/microseg/violations", {
      method: "DELETE"
    }),

  clearObserved: () =>
    apiFetch<{ overview: MicrosegOverview }>("/v1/networking/microseg/observed", {
      method: "DELETE"
    }),

  setQuarantine: (workloadId: string, quarantined: boolean) =>
    apiFetch<{ overview: MicrosegOverview; apply_warning?: string | null }>(
      `/v1/networking/microseg/quarantine/${encodeURIComponent(workloadId)}`,
      {
        method: "POST",
        body: JSON.stringify({ quarantined })
      }
    )
};

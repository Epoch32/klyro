import { apiFetch as req } from "../api";

export type ResourceKind =
  | "workload"
  | "database"
  | "route"
  | "secret"
  | "storage"
  | "game"
  | "function"
  | "host"
  | "project"
  | "rbac"
  | "any";

export type Principal =
  | { kind: "user"; id: string }
  | { kind: "group"; id: string }
  | { kind: "token"; id: string }
  | { kind: "any_authenticated" };

export type Scope =
  | { kind: "global" }
  | { kind: "project"; project_id: string }
  | { kind: "resource"; resource_kind: ResourceKind; resource_id: string };

export interface ScheduleWindow {
  days_of_week: number[];
  start_minute: number;
  end_minute: number;
  tz_offset_minutes: number;
  mode: "allow_during" | "deny_during";
}

export interface TimeGate {
  not_before_ms?: number | null;
  expires_at_ms?: number | null;
  schedule?: ScheduleWindow | null;
  label?: string;
}

export interface PermissionDef {
  id: string;
  domain: string;
  action: string;
  risk: "low" | "medium" | "high" | "critical" | string;
  description: string;
}

export interface ResourceQuota {
  max_cpus: number;
  max_mem_mib: number;
  max_workloads: number;
  max_databases: number;
  max_monthly_offload_usd?: number | null;
}

export interface ProjectResources {
  workloads: string[];
  databases: string[];
  routes: string[];
  secret_prefixes: string[];
}

export interface ProjectRecord {
  id: string;
  name: string;
  description: string;
  environment: string;
  protected: boolean;
  quota: ResourceQuota;
  resources: ProjectResources;
  default_time_gate?: TimeGate | null;
  created_at_ms: number;
}

export interface RoleDefinition {
  id: string;
  name: string;
  description: string;
  builtin: boolean;
  allow: string[];
  deny: string[];
  max_delegation_depth: number;
  created_at_ms: number;
}

export interface RoleBinding {
  id: string;
  principal: Principal;
  role_id: string;
  scope: Scope;
  time_gate?: TimeGate | null;
  allowed_cidrs: string[];
  enabled: boolean;
  reason: string;
  created_by: string;
  created_at_ms: number;
}

export interface DelegationGrant {
  id: string;
  grantor: string;
  grantee: Principal;
  permissions: string[];
  scope: Scope;
  parent_delegation_id?: string | null;
  depth: number;
  max_depth: number;
  expires_at_ms: number;
  time_gate?: TimeGate | null;
  allowed_cidrs: string[];
  max_uses?: number | null;
  uses_count: number;
  revoked: boolean;
  revoked_by?: string | null;
  revoked_at_ms?: number | null;
  reason: string;
  created_at_ms: number;
}

export interface AccessRequest {
  id: string;
  requester: string;
  permissions: string[];
  scope: Scope;
  ttl_minutes: number;
  reason: string;
  status: "pending" | "approved" | "denied" | "expired";
  decided_by?: string | null;
  decided_at_ms?: number | null;
  decision_note: string;
  grant_id?: string | null;
  created_at_ms: number;
}

export interface TraceEntry {
  source: string;
  outcome: string;
  detail: string;
}

export interface Decision {
  allowed: boolean;
  effect: string;
  reason: string;
  matched_bindings: string[];
  matched_delegations: string[];
  denied_by?: string | null;
  time_gate_blocked: boolean;
  trace: TraceEntry[];
}

export interface RbacAuditEntry {
  id: string;
  timestamp_ms: number;
  actor: string;
  action: string;
  target: string;
  decision: string;
  reason: string;
  source_ip?: string | null;
}

export interface RbacOverview {
  permissions: PermissionDef[];
  projects: ProjectRecord[];
  roles: RoleDefinition[];
  bindings: RoleBinding[];
  delegations: DelegationGrant[];
  requests: AccessRequest[];
}

export function formatPrincipal(p: Principal): string {
  if (p.kind === "any_authenticated") return "any:authenticated";
  return `${p.kind}:${p.id}`;
}

export function formatScope(s: Scope): string {
  if (s.kind === "global") return "global";
  if (s.kind === "project") return `project:${s.project_id}`;
  return `${s.resource_kind}:${s.resource_id}`;
}

export const rbacApi = {
  overview: () => req<RbacOverview>("/v1/rbac/overview"),
  me: () =>
    req<{
      effective_permissions: string[];
      projects: ProjectRecord[];
      active_delegations: DelegationGrant[];
    }>("/v1/rbac/me"),

  upsertProject: (body: Partial<ProjectRecord> & { id: string; name: string }) =>
    req<ProjectRecord>("/v1/rbac/projects", {
      method: "POST",
      body: JSON.stringify(body)
    }),
  deleteProject: (id: string) =>
    req<{ deleted: boolean }>(`/v1/rbac/projects/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),
  assignResource: (projectId: string, kind: ResourceKind, resource_id: string) =>
    req<ProjectRecord>(`/v1/rbac/projects/${encodeURIComponent(projectId)}/assign`, {
      method: "POST",
      body: JSON.stringify({ kind, resource_id })
    }),

  createRole: (body: {
    id: string;
    name: string;
    description?: string;
    allow: string[];
    deny: string[];
    max_delegation_depth?: number;
  }) =>
    req<RoleDefinition>("/v1/rbac/roles", {
      method: "POST",
      body: JSON.stringify(body)
    }),
  deleteRole: (id: string) =>
    req<{ deleted: boolean }>(`/v1/rbac/roles/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),

  createBinding: (body: {
    principal: Principal;
    role_id: string;
    scope: Scope;
    time_gate?: TimeGate | null;
    allowed_cidrs?: string[];
    reason?: string;
  }) =>
    req<RoleBinding>("/v1/rbac/bindings", {
      method: "POST",
      body: JSON.stringify(body)
    }),
  toggleBinding: (id: string, enabled: boolean) =>
    req<RoleBinding>(`/v1/rbac/bindings/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify({ enabled })
    }),
  deleteBinding: (id: string) =>
    req<{ deleted: boolean }>(`/v1/rbac/bindings/${encodeURIComponent(id)}`, {
      method: "DELETE"
    }),

  createDelegation: (body: {
    grantee: Principal;
    permissions: string[];
    scope: Scope;
    ttl_minutes?: number;
    time_gate?: TimeGate | null;
    allowed_cidrs?: string[];
    max_uses?: number | null;
    max_depth?: number;
    reason?: string;
  }) =>
    req<DelegationGrant>("/v1/rbac/delegations", {
      method: "POST",
      body: JSON.stringify(body)
    }),
  revokeDelegation: (id: string) =>
    req<{ revoked: number }>(`/v1/rbac/delegations/${encodeURIComponent(id)}/revoke`, {
      method: "POST"
    }),

  listRequests: () => req<{ requests: AccessRequest[] }>("/v1/rbac/requests"),
  createRequest: (body: {
    permissions: string[];
    scope: Scope;
    ttl_minutes: number;
    reason: string;
  }) =>
    req<AccessRequest>("/v1/rbac/requests", {
      method: "POST",
      body: JSON.stringify(body)
    }),
  approveRequest: (id: string, note = "") =>
    req<{ request: AccessRequest; grant: DelegationGrant }>(
      `/v1/rbac/requests/${encodeURIComponent(id)}/approve`,
      { method: "POST", body: JSON.stringify({ note }) }
    ),
  denyRequest: (id: string, note = "") =>
    req<AccessRequest>(`/v1/rbac/requests/${encodeURIComponent(id)}/deny`, {
      method: "POST",
      body: JSON.stringify({ note })
    }),

  simulate: (body: {
    subject: {
      username: string;
      groups: string[];
      legacy_role: "viewer" | "operator" | "admin";
      source_ip?: string;
    };
    permission: string;
    resource_kind: ResourceKind;
    resource_id?: string;
    project_id?: string;
    now_ms?: number;
  }) =>
    req<Decision>("/v1/rbac/simulate", {
      method: "POST",
      body: JSON.stringify(body)
    }),

  audit: (limit = 100) => req<{ entries: RbacAuditEntry[] }>(`/v1/rbac/audit?limit=${limit}`)
};

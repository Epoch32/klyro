import { apiFetch as req } from "../api";

export type DbEngine = "postgres" | "valkey" | "mariadb";
export type DbStorageBackend = "directory" | "zfs_dataset";

export interface DbPreset {
  engine: DbEngine;
  name: string;
  tagline: string;
  default_version: string;
  versions: string[];
  default_port: number;
  default_user: string;
  default_database: string;
  recommended_cpus: number;
  recommended_mem_mib: number;
  protocol: string;
  supports_query: boolean;
  supports_branching: boolean;
}

export interface ZfsParentOption {
  name: string;
  avail_bytes: number;
}

export interface DbHealthStatus {
  reachable: boolean;
  latency_ms: number;
  data_size_bytes: number;
}

export interface DbInstanceView {
  id: string;
  name: string;
  engine: DbEngine;
  version: string;
  oci_image: string;
  host_bind: string;
  port: number;
  username: string;
  database: string;
  vault_secret_path: string;
  cpus: number;
  mem_mib: number;
  max_connections: number;
  maxmemory_policy: string;
  tls_enabled: boolean;
  storage_backend: DbStorageBackend;
  zfs_dataset: string | null;
  parent_id: string | null;
  parent_snapshot: string | null;
  expires_at_ms: number | null;
  autostart: boolean;
  created_at_ms: number;
  last_backup_at_ms: number | null;
  last_verified_at_ms: number | null;
  state: "running" | "starting" | "stopped" | "failed" | string;
  data_dir: string;
  health: DbHealthStatus;
  backups_count: number;
  connection_uri_redacted: string;
}

export interface DbCredentialsView {
  username: string;
  password: string;
  database: string;
  host: string;
  port: number;
  tls_enabled: boolean;
  uri: string;
  cli_command: string;
  env_snippet: string;
}

export interface DbBackupRecord {
  id: string;
  db_id: string;
  filename: string;
  size_bytes: number;
  created_at_ms: number;
  verified: boolean;
  verified_at_ms: number | null;
  notes: string;
}

export interface DbQueryResult {
  ok: boolean;
  output: string;
  error: string;
  duration_ms: number;
}

export interface CreateDatabasePayload {
  id: string;
  name?: string;
  engine: DbEngine;
  version?: string;
  host_bind?: string;
  port?: number;
  username?: string;
  database?: string;
  cpus?: number;
  mem_mib?: number;
  max_connections?: number;
  maxmemory_policy?: string;
  tls_enabled?: boolean;
  zfs_parent?: string;
  autostart?: boolean;
  auto_start_now?: boolean;
}

export interface UpdateDatabasePayload {
  name?: string;
  host_bind?: string;
  cpus?: number;
  mem_mib?: number;
  max_connections?: number;
  maxmemory_policy?: string;
  tls_enabled?: boolean;
  autostart?: boolean;
}

export const databasesApi = {
  catalog: () =>
    req<{
      containerd_installed: boolean;
      zfs_installed: boolean;
      zfs_parents: ZfsParentOption[];
      presets: DbPreset[];
    }>("/v1/databases/catalog"),

  list: () =>
    req<{ containerd_installed: boolean; databases: DbInstanceView[] }>("/v1/databases"),

  get: (id: string) => req<DbInstanceView>(`/v1/databases/${encodeURIComponent(id)}`),

  create: (body: CreateDatabasePayload) =>
    req<{ database: DbInstanceView; task_id: string | null; message: string }>("/v1/databases", {
      method: "POST",
      body: JSON.stringify(body)
    }),

  update: (id: string, body: UpdateDatabasePayload) =>
    req<DbInstanceView>(`/v1/databases/${encodeURIComponent(id)}`, {
      method: "PUT",
      body: JSON.stringify(body)
    }),

  remove: (id: string, purge: boolean) =>
    req<{ deleted: boolean; id: string; purged: boolean }>(
      `/v1/databases/${encodeURIComponent(id)}?purge=${purge ? "true" : "false"}`,
      { method: "DELETE" }
    ),

  action: (id: string, action: "start" | "stop" | "restart" | "update") =>
    req<{ message: string; task_id: string | null }>(
      `/v1/databases/${encodeURIComponent(id)}/action`,
      { method: "POST", body: JSON.stringify({ action }) }
    ),

  credentials: (id: string) =>
    req<DbCredentialsView>(`/v1/databases/${encodeURIComponent(id)}/credentials`),

  rotatePassword: (id: string) =>
    req<{ rotated: boolean; message: string }>(
      `/v1/databases/${encodeURIComponent(id)}/rotate-password`,
      { method: "POST" }
    ),

  logs: (id: string, lines = 160) =>
    req<{ logs: string }>(`/v1/databases/${encodeURIComponent(id)}/logs?lines=${lines}`),

  query: (id: string, query: string) =>
    req<DbQueryResult>(`/v1/databases/${encodeURIComponent(id)}/query`, {
      method: "POST",
      body: JSON.stringify({ query })
    }),

  listBackups: (id: string) =>
    req<{ backups: DbBackupRecord[] }>(`/v1/databases/${encodeURIComponent(id)}/backups`),

  createBackup: (id: string, notes = "") =>
    req<{ task_id: string; message: string }>(`/v1/databases/${encodeURIComponent(id)}/backups`, {
      method: "POST",
      body: JSON.stringify({ notes })
    }),

  restoreBackup: (id: string, backupId: string) =>
    req<{ task_id: string; message: string }>(
      `/v1/databases/${encodeURIComponent(id)}/backups/${encodeURIComponent(backupId)}/restore`,
      { method: "POST" }
    ),

  verifyBackup: (id: string, backupId: string) =>
    req<DbBackupRecord>(
      `/v1/databases/${encodeURIComponent(id)}/backups/${encodeURIComponent(backupId)}/verify`,
      { method: "POST" }
    ),

  deleteBackup: (id: string, backupId: string) =>
    req<{ deleted: boolean; id: string }>(
      `/v1/databases/${encodeURIComponent(id)}/backups/${encodeURIComponent(backupId)}`,
      { method: "DELETE" }
    ),

  branch: (id: string, body: { id: string; name?: string; ttl_hours?: number | null }) =>
    req<{ database: DbInstanceView; task_id: string | null; message: string }>(
      `/v1/databases/${encodeURIComponent(id)}/branch`,
      { method: "POST", body: JSON.stringify(body) }
    )
};

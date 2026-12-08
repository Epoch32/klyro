import { apiFetch } from "../api";

export interface ReplicationJob {
  id: string;
  name: string;
  engine: "rsync" | "zfs" | "rclone";
  source: string;
  destination: string;
  schedule_interval_mins: number;
  enabled: boolean;
  delete_extraneous: boolean;
  compress: boolean;
  bwlimit_kbps: number;
  ssh_port: number;
  retention_snapshots: number;
  last_run_ms: number;
  last_ok: boolean | null;
  last_summary: string;
}

export interface ReplicationRunRecord {
  job_id: string;
  job_name: string;
  engine: string;
  started_ms: number;
  finished_ms: number;
  dry_run: boolean;
  ok: boolean;
  summary: string;
}

export interface ReplicationOverview {
  rsync_installed: boolean;
  rclone_installed: boolean;
  zfs_installed: boolean;
  jobs: ReplicationJob[];
  history: ReplicationRunRecord[];
}

export const nasReplicationApi = {
  overview: () => apiFetch<ReplicationOverview>("/v1/nas/replication"),
  upsertJob: (job: Partial<ReplicationJob>) =>
    apiFetch<{ ok: boolean; job: ReplicationJob }>("/v1/nas/replication/jobs", {
      method: "POST",
      body: JSON.stringify(job)
    }),
  deleteJob: (id: string) =>
    apiFetch<{ ok: boolean; message: string }>(
      `/v1/nas/replication/jobs/${encodeURIComponent(id)}`,
      { method: "DELETE" }
    ),
  runJob: (id: string, dryRun = false) =>
    apiFetch<{ ok: boolean; task_id: string }>(
      `/v1/nas/replication/jobs/${encodeURIComponent(id)}/run`,
      { method: "POST", body: JSON.stringify({ dry_run: dryRun }) }
    )
};

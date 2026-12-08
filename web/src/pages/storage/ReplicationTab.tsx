import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  ArrowLeftRight,
  Download,
  Edit3,
  FlaskConical,
  Play,
  Plus,
  RefreshCw,
  Trash2
} from "lucide-react";
import {
  nasReplicationApi,
  type ReplicationJob,
  type ReplicationOverview,
  type ReplicationRunRecord
} from "../../api/nasReplication";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { fmtAgo, installHostComponent, isAdmin, taskDrawerOpen } from "../../store";

function fmtSchedule(mins: number): string {
  if (!mins) return "Manual";
  if (mins === 60) return "Hourly";
  if (mins === 360) return "Every 6h";
  if (mins === 1440) return "Daily";
  if (mins === 10080) return "Weekly";
  return `Every ${mins}m`;
}

export function ReplicationTab() {
  const data = signal<ReplicationOverview | null>(null);
  const loading = signal(true);
  const busy = signal(false);

  // Modal fields
  const modalOpen = signal(false);
  const jId = signal("");
  const jName = signal("");
  const jEngine = signal<"rsync" | "zfs" | "rclone">("rsync");
  const jSource = signal("/srv/media/");
  const jDest = signal("/mnt/usb-backup/media/");
  const jSchedule = signal(1440);
  const jEnabled = signal(true);
  const jDelete = signal(false);
  const jCompress = signal(true);
  const jBwLimit = signal(0);
  const jSshPort = signal(22);
  const jRetention = signal(7);

  async function refresh() {
    loading.set(true);
    try {
      data.set(await nasReplicationApi.overview());
    } catch (err: any) {
      toast.error(err?.message || "Failed to load replication jobs");
    } finally {
      loading.set(false);
    }
  }

  function openEditor(job?: ReplicationJob) {
    jId.set(job?.id ?? "");
    jName.set(job?.name ?? "");
    jEngine.set(job?.engine ?? "rsync");
    jSource.set(job?.source ?? "/srv/media/");
    jDest.set(job?.destination ?? "/mnt/backup/media/");
    jSchedule.set(job?.schedule_interval_mins ?? 1440);
    jEnabled.set(job?.enabled ?? true);
    jDelete.set(job?.delete_extraneous ?? false);
    jCompress.set(job?.compress ?? true);
    jBwLimit.set(job?.bwlimit_kbps ?? 0);
    jSshPort.set(job?.ssh_port ?? 22);
    jRetention.set(job?.retention_snapshots ?? 7);
    modalOpen.set(true);
  }

  async function submitJob(e: Event) {
    e.preventDefault();
    if (!jId().trim() || !jSource().trim() || !jDest().trim()) {
      toast.error("Job ID, source, and destination are required");
      return;
    }
    busy.set(true);
    try {
      await nasReplicationApi.upsertJob({
        id: jId().trim(),
        name: jName().trim() || jId().trim(),
        engine: jEngine(),
        source: jSource().trim(),
        destination: jDest().trim(),
        schedule_interval_mins: jSchedule(),
        enabled: jEnabled(),
        delete_extraneous: jDelete(),
        compress: jCompress(),
        bwlimit_kbps: jBwLimit(),
        ssh_port: jSshPort(),
        retention_snapshots: jRetention()
      });
      modalOpen.set(false);
      toast.success(`Saved replication job '${jId().trim()}'`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save replication job");
    } finally {
      busy.set(false);
    }
  }

  async function runJob(job: ReplicationJob, dryRun: boolean) {
    busy.set(true);
    try {
      await nasReplicationApi.runJob(job.id, dryRun);
      toast.info(
        dryRun
          ? `Dry-run started for '${job.name}' — check Activity`
          : `Replication started for '${job.name}' — follow progress in Activity`
      );
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to start replication");
    } finally {
      busy.set(false);
    }
  }

  async function removeJob(job: ReplicationJob) {
    const ok = await askConfirm({
      title: `Delete replication job '${job.name}'?`,
      description: "Stops scheduled syncs for this job. Source and destination data are untouched.",
      confirmLabel: "Delete Job",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await nasReplicationApi.deleteJob(job.id);
      toast.info(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Delete failed");
    } finally {
      busy.set(false);
    }
  }

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel" style="padding: 14px 18px">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <ArrowLeftRight size={15} color="#9ed1b2" />
            <div>
              <div class="panel-title">Automated 3-2-1 Replication &amp; Sync Jobs</div>
              <div class="panel-sub">Scheduled rsync, incremental ZFS send|recv, and rclone sync to local disks, SSH peers, or S3</div>
            </div>
          </div>
          <div class="row" style="gap: 6px; flex-wrap: wrap">
            <Show when={() => isAdmin() && data() !== null && !data()!.rsync_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => void installHostComponent("rsync")}
                >
                  <Download size={12} />
                  <span>Install rsync</span>
                </button>
              )}
            </Show>
            <Show when={() => isAdmin() && data() !== null && !data()!.rclone_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => void installHostComponent("rclone")}
                >
                  <Download size={12} />
                  <span>Install rclone</span>
                </button>
              )}
            </Show>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => openEditor()}
                >
                  <Plus size={12} />
                  <span>New Sync Job</span>
                </button>
              )}
            </Show>
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
              <RefreshCw size={12} />
              <span>Refresh</span>
            </button>
          </div>
        </div>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <span class="panel-title">Replication Jobs</span>
          <span class="panel-sub mono">{() => `${data()?.jobs.length ?? 0} job(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Job</th>
              <th>Engine</th>
              <th>Source → Destination</th>
              <th>Schedule</th>
              <th>Last Run</th>
              <th style="width: 175px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<ReplicationJob>
              each={() => data()?.jobs ?? []}
              by={(j) =>
                `${j.id}:${j.engine}:${j.source}:${j.destination}:${j.schedule_interval_mins}:${j.enabled}:${j.last_run_ms}:${j.last_ok}:${isAdmin()}`
              }
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">No replication jobs configured yet.</div>
                  </td>
                </tr>
              }
            >
              {(j) => (
                <tr>
                  <td>
                    <div style="font-weight: 700">{j.name}</div>
                    <div class="panel-sub mono">{j.id}</div>
                  </td>
                  <td>
                    <span class="badge badge-accent mono">{j.engine.toUpperCase()}</span>
                  </td>
                  <td class="mono" style="font-size: 12px">
                    <div>{j.source}</div>
                    <div class="panel-sub">{`→ ${j.destination}`}</div>
                  </td>
                  <td>
                    <span class={j.enabled ? "badge badge-sage" : "badge badge-muted"}>
                      {j.enabled ? fmtSchedule(j.schedule_interval_mins) : "Paused"}
                    </span>
                    {j.bwlimit_kbps > 0 ? (
                      <div class="panel-sub mono">{`${Math.round(j.bwlimit_kbps / 1024) || 1} MB/s cap`}</div>
                    ) : null}
                  </td>
                  <td>
                    {j.last_run_ms > 0 ? (
                      <div>
                        <span class={j.last_ok ? "badge badge-sage" : "badge badge-rose"}>
                          {j.last_ok ? "OK" : "Failed"}
                        </span>
                        <div class="panel-sub mono">{fmtAgo(j.last_run_ms)}</div>
                      </div>
                    ) : (
                      <span class="panel-sub">Never</span>
                    )}
                  </td>
                  <td style="text-align: right">
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="gap: 4px; justify-content: flex-end">
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            title="Dry-run preview"
                            disabled={busy}
                            onClick={() => void runJob(j, true)}
                          >
                            <FlaskConical size={13} />
                          </button>
                          <button
                            type="button"
                            class="btn btn-sm"
                            title="Run now"
                            disabled={busy}
                            onClick={() => void runJob(j, false)}
                          >
                            <Play size={12} />
                            <span>Run</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            title="Edit job"
                            onClick={() => openEditor(j)}
                          >
                            <Edit3 size={13} />
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            style="color: var(--rose)"
                            title="Delete job"
                            disabled={busy}
                            onClick={() => void removeJob(j)}
                          >
                            <Trash2 size={13} />
                          </button>
                        </div>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      <Show when={() => (data()?.history.length ?? 0) > 0}>
        {() => (
          <section class="table-shell">
            <div class="table-bar">
              <span class="panel-title">Recent Replication Runs</span>
              <span class="panel-sub mono">{() => `${data()?.history.length ?? 0} run(s)`}</span>
            </div>
            <table>
              <thead>
                <tr>
                  <th>Job</th>
                  <th>Status</th>
                  <th>Duration</th>
                  <th>When</th>
                  <th>Summary</th>
                </tr>
              </thead>
              <tbody>
                <For<ReplicationRunRecord>
                  each={() => data()?.history ?? []}
                  by={(h) => `${h.job_id}:${h.started_ms}:${h.finished_ms}:${h.ok}`}
                >
                  {(h) => {
                    const sec = Math.max(0, Math.round((h.finished_ms - h.started_ms) / 1000));
                    return (
                      <tr>
                        <td class="mono">{h.job_name}</td>
                        <td>
                          <span class={h.ok ? "badge badge-sage" : "badge badge-rose"}>
                            {`${h.dry_run ? "DRY " : ""}${h.ok ? "OK" : "FAIL"}`}
                          </span>
                        </td>
                        <td class="mono">{`${sec}s`}</td>
                        <td class="mono panel-sub">{fmtAgo(h.finished_ms)}</td>
                        <td class="panel-sub mono">{h.summary}</td>
                      </tr>
                    );
                  }}
                </For>
              </tbody>
            </table>
          </section>
        )}
      </Show>

      <Modal open={modalOpen} onOpenChange={(v) => modalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitJob(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Configure Replication Job</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => modalOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Job ID</label>
                <input
                  class="input mono"
                  placeholder="offsite-media"
                  value={jId}
                  onInput={(e: Event) => jId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Display Name</label>
                <input
                  class="input"
                  placeholder="Nightly Offsite Sync"
                  value={jName}
                  onInput={(e: Event) => jName.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Replication Engine</label>
                <select
                  class="input"
                  value={jEngine}
                  onChange={(e: Event) =>
                    jEngine.set((e.target as HTMLSelectElement).value as "rsync" | "zfs" | "rclone")
                  }
                >
                  <option value="rsync">rsync (local, USB, or SSH)</option>
                  <option value="zfs">ZFS send | recv (incremental snapshots)</option>
                  <option value="rclone">rclone (S3, B2, R2, cloud remotes)</option>
                </select>
              </div>
              <div class="field">
                <label class="field-label">Schedule</label>
                <select
                  class="input"
                  value={() => String(jSchedule())}
                  onChange={(e: Event) =>
                    jSchedule.set(Number((e.target as HTMLSelectElement).value) || 0)
                  }
                >
                  <option value="0">Manual only</option>
                  <option value="60">Hourly</option>
                  <option value="360">Every 6 hours</option>
                  <option value="1440">Daily</option>
                  <option value="10080">Weekly</option>
                </select>
              </div>
            </div>
            <div class="field">
              <label class="field-label">
                {() => (jEngine() === "zfs" ? "Source ZFS Dataset (e.g. tank/media)" : "Source Path")}
              </label>
              <input
                class="input mono"
                value={jSource}
                onInput={(e: Event) => jSource.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">
                {() =>
                  jEngine() === "zfs"
                    ? "Destination Dataset (local backup/media or user@host:backup/media)"
                    : jEngine() === "rclone"
                      ? "Destination Remote (e.g. s3remote:my-bucket/prefix)"
                      : "Destination Path (local /mnt/usb/ or user@host:/srv/backup/)"
                }
              </label>
              <input
                class="input mono"
                value={jDest}
                onInput={(e: Event) => jDest.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Bandwidth Limit (KB/s, 0 = unlimited)</label>
                <input
                  type="number"
                  class="input mono"
                  value={() => String(jBwLimit())}
                  onInput={(e: Event) =>
                    jBwLimit.set(Number((e.target as HTMLInputElement).value) || 0)
                  }
                />
              </div>
              <div class="field">
                <label class="field-label">
                  {() => (jEngine() === "zfs" ? "Retain ZFS Snapshots" : "SSH Port")}
                </label>
                <input
                  type="number"
                  class="input mono"
                  value={() => String(jEngine() === "zfs" ? jRetention() : jSshPort())}
                  onInput={(e: Event) => {
                    const n = Number((e.target as HTMLInputElement).value) || 1;
                    if (jEngine() === "zfs") jRetention.set(n);
                    else jSshPort.set(n);
                  }}
                />
              </div>
            </div>
            <div class="row" style="gap: 14px; flex-wrap: wrap; font-size: 12px">
              <label class="row" style="gap: 5px">
                <input
                  type="checkbox"
                  checked={jEnabled}
                  onChange={(e: Event) => jEnabled.set((e.target as HTMLInputElement).checked)}
                />
                <span>Schedule enabled</span>
              </label>
              <label class="row" style="gap: 5px">
                <input
                  type="checkbox"
                  checked={jDelete}
                  onChange={(e: Event) => jDelete.set((e.target as HTMLInputElement).checked)}
                />
                <span>Mirror / delete extraneous files</span>
              </label>
              <label class="row" style="gap: 5px">
                <input
                  type="checkbox"
                  checked={jCompress}
                  onChange={(e: Event) => jCompress.set((e.target as HTMLInputElement).checked)}
                />
                <span>Compress in transit</span>
              </label>
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => modalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save Job
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Plus, RefreshCw, RotateCw, ShieldCheck, Trash2, Upload } from "lucide-react";
import {
  api,
  type BackupRecord,
  type BackupSchedule,
  type OffloadRouteInfo,
  type WorkloadItem
} from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import {
  fmtAgo,
  fmtMem,
  isAdmin,
  offloads,
  offloadsRev,
  taskDrawerOpen,
  workloads
} from "../../store";
import { bindSelectValue } from "../../utils/selectSync";

function fmtInterval(hours: number): string {
  if (hours === 168) return "Weekly (7d)";
  if (hours === 24) return "Daily (24h)";
  return `Every ${hours}h`;
}

export function BackupsPanel({ workloadId }: { workloadId?: string }) {
  const backups = signal<BackupRecord[]>([]);
  const schedules = signal<BackupSchedule[]>([]);
  const loading = signal(true);
  const busy = signal(false);

  // Back Up Now modal
  const bkpOpen = signal(false);
  const bkpWorkload = signal(workloadId ?? "");
  const bkpRoute = signal("");
  const bkpNote = signal("");

  // Schedule modal
  const schedOpen = signal(false);
  const schedWorkload = signal(workloadId ?? "*");
  const schedRoute = signal("");
  const schedInterval = signal("24");
  const schedKeep = signal("7");

  // Restore / Clone modal
  const restoreTarget = signal<BackupRecord | null>(null);
  const restoreAsId = signal("");

  const s3Routes = computed<OffloadRouteInfo[]>(() =>
    offloads().routes.filter((r) => r.engine === "s3")
  );

  async function refresh() {
    loading.set(true);
    try {
      const res = await api.listBackups(workloadId);
      backups.set(res.backups);
      schedules.set(res.schedules);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load backups");
    } finally {
      loading.set(false);
    }
  }

  let lastOffloadsRev = offloadsRev();
  effect(() => {
    const rev = offloadsRev();
    if (rev !== lastOffloadsRev) {
      lastOffloadsRev = rev;
      void refresh();
    }
  });

  function openBackupModal() {
    bkpWorkload.set(workloadId ?? workloads()[0]?.id ?? "");
    bkpRoute.set(s3Routes()[0]?.id ?? "");
    bkpNote.set("");
    bkpOpen.set(true);
  }

  function openScheduleModal() {
    schedWorkload.set(workloadId ?? "*");
    schedRoute.set(s3Routes()[0]?.id ?? "");
    schedInterval.set("24");
    schedKeep.set("7");
    schedOpen.set(true);
  }

  async function handleCreateBackup(e: Event) {
    e.preventDefault();
    const wid = (workloadId ?? bkpWorkload()).trim();
    const rid = bkpRoute().trim() || s3Routes()[0]?.id || "";
    if (!wid || !rid) {
      toast.error("Select a workload and an S3 offload route first");
      return;
    }
    busy.set(true);
    try {
      await api.createBackup({ workload_id: wid, route_id: rid, note: bkpNote().trim() });
      bkpOpen.set(false);
      toast.info(`Started encrypted backup of '${wid}' — watch progress in Activity`);
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to start backup");
    } finally {
      busy.set(false);
    }
  }

  async function handleCreateSchedule(e: Event) {
    e.preventDefault();
    const wid = (workloadId ?? schedWorkload()).trim() || "*";
    const rid = schedRoute().trim() || s3Routes()[0]?.id || "";
    if (!rid) {
      toast.error("Create an S3 offload route before scheduling cloud backups");
      return;
    }
    busy.set(true);
    try {
      await api.createBackupSchedule({
        workload_id: wid,
        route_id: rid,
        interval_hours: Number(schedInterval()) || 24,
        keep_last: Number(schedKeep()) || 7,
        enabled: true
      });
      schedOpen.set(false);
      await refresh();
      toast.success("Saved automated backup schedule");
    } catch (err: any) {
      toast.error(err?.message || "Failed to save backup schedule");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteSchedule(s: BackupSchedule) {
    const ok = await askConfirm({
      title: "Delete backup schedule?",
      description: `Stops scheduled backups for '${s.workload_id}' to '${s.route_id}'. Existing backups are kept.`,
      confirmLabel: "Delete Schedule",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteBackupSchedule(s.id);
      await refresh();
      toast.info("Deleted backup schedule");
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete schedule");
    }
  }

  async function handleRestoreSubmit(e: Event) {
    e.preventDefault();
    const b = restoreTarget();
    if (!b) return;
    const target = restoreAsId().trim() || b.workload_id;
    const ok = await askConfirm({
      title: `Restore '${b.id}' as '${target}'?`,
      description:
        target === b.workload_id
          ? `Stops '${target}' and overwrites its root disk and manifest from this encrypted cloud backup.`
          : `Creates or overwrites workload '${target}' from this encrypted cloud backup.`,
      confirmLabel: "Start Restore",
      danger: target === b.workload_id
    });
    if (!ok) return;
    busy.set(true);
    try {
      await api.restoreBackup(b.id, target);
      restoreTarget.set(null);
      toast.info(`Restoring '${target}' — watch progress in Activity`);
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Restore failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteBackup(b: BackupRecord) {
    const ok = await askConfirm({
      title: `Delete backup '${b.id}'?`,
      description: `Deletes all ${b.chunk_count} encrypted chunk(s) from bucket '${b.bucket}'.`,
      confirmLabel: "Delete Backup",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteBackup(b.id);
      await refresh();
      toast.info(`Deleted backup '${b.id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete backup");
    }
  }

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      {/* Backup History Table */}
      <section class="table-shell">
        <div class="table-bar">
          <div class="panel-title">Encrypted Cloud Backups</div>
          <div class="row" style="gap: 6px">
            <button
              type="button"
              class="btn btn-sm"
              disabled={loading}
              onClick={() => void refresh()}
            >
              <RefreshCw size={12} />
              <span>Refresh</span>
            </button>
            <Show when={isAdmin}>
              {() => (
                <>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={() => s3Routes().length === 0}
                    onClick={openScheduleModal}
                  >
                    <Plus size={12} />
                    <span>Add Schedule</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    disabled={() => s3Routes().length === 0}
                    onClick={openBackupModal}
                  >
                    <Upload size={12} />
                    <span>Back Up Now</span>
                  </button>
                </>
              )}
            </Show>
          </div>
        </div>

        <table>
          <thead>
            <tr>
              <th>Backup ID</th>
              <Show when={() => !workloadId}>{() => <th>Workload</th>}</Show>
              <th>Offload Route</th>
              <th>Compressed Size</th>
              <th>Encryption</th>
              <th>Created</th>
              <th style="width: 120px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<BackupRecord>
              each={backups}
              by={(b) => `${b.id}:${b.workload_id}:${b.route_id}:${b.stored_bytes}:${b.encrypted}:${b.created_at_ms}`}
              fallback={
                <tr>
                  <td colSpan={workloadId ? 6 : 7}>
                    <div class="empty">
                      {() =>
                        s3Routes().length === 0
                          ? "Create an S3 offload route first."
                          : loading()
                            ? "Loading backups…"
                            : "No backups recorded yet."
                      }
                    </div>
                  </td>
                </tr>
              }
            >
              {(b) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {b.id}
                  </td>
                  <Show when={() => !workloadId}>
                    {() => <td class="mono">{b.workload_id}</td>}
                  </Show>
                  <td class="mono panel-sub">{b.route_id}</td>
                  <td class="mono">{fmtMem(b.stored_bytes)}</td>
                  <td>
                    <span class={b.encrypted ? "badge badge-sage" : "badge badge-muted"}>
                      {b.encrypted ? <ShieldCheck size={11} /> : null}
                      <span>{b.encrypted ? "AES-256-GCM" : "Plain"}</span>
                    </span>
                  </td>
                  <td class="mono panel-sub">{fmtAgo(b.created_at_ms)}</td>
                  <td>
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                          <button
                            type="button"
                            class="btn btn-sm"
                            onClick={() => {
                              restoreTarget.set(b);
                              restoreAsId.set(b.workload_id);
                            }}
                          >
                            <RotateCw size={12} />
                            <span>Restore</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            title="Delete backup"
                            onClick={() => void handleDeleteBackup(b)}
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

      {/* Automated Schedules Table */}
      <section class="table-shell">
        <div class="table-bar">
          <div class="panel-title">Automated Backup Schedules</div>
          <span class="panel-sub mono">{() => `${schedules().length} schedule(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Scope</th>
              <th>S3 Route</th>
              <th>Frequency</th>
              <th>Retention</th>
              <th>Last Run</th>
              <th style="width: 72px; text-align: right">Action</th>
            </tr>
          </thead>
          <tbody>
            <For<BackupSchedule>
              each={schedules}
              by={(s) =>
                `${s.id}:${s.workload_id}:${s.route_id}:${s.interval_hours}:${s.keep_last}:${s.last_run_ms ?? 0}:${s.enabled}`
              }
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">No automated backup schedules configured.</div>
                  </td>
                </tr>
              }
            >
              {(s) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {s.workload_id === "*" ? "All Workloads" : s.workload_id}
                  </td>
                  <td class="mono">{s.route_id}</td>
                  <td>
                    <span class="badge badge-accent">{fmtInterval(s.interval_hours)}</span>
                  </td>
                  <td class="mono">{`Keep last ${s.keep_last}`}</td>
                  <td class="mono panel-sub">
                    {s.last_run_ms ? fmtAgo(s.last_run_ms) : "Scheduled"}
                  </td>
                  <td style="text-align: right">
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          style="color: var(--rose)"
                          title="Delete schedule"
                          onClick={() => void handleDeleteSchedule(s)}
                        >
                          <Trash2 size={13} />
                        </button>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      {/* Back Up Now Modal */}
      <Modal open={bkpOpen} onOpenChange={(v) => bkpOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreateBackup(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Create Encrypted Backup</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => bkpOpen.set(false)}>
                ✕
              </button>
            </div>
            <Show when={() => !workloadId}>
              {() => (
                <div class="field">
                  <label class="field-label">Workload</label>
                  <select
                    class="input mono"
                    ref={bindSelectValue(bkpWorkload, workloads)}
                    value={bkpWorkload}
                    onChange={(e: Event) =>
                      bkpWorkload.set((e.target as HTMLSelectElement).value)
                    }
                  >
                    <For<WorkloadItem> each={workloads} by={(w) => w.id}>
                      {(w) => <option value={w.id}>{w.id}</option>}
                    </For>
                  </select>
                </div>
              )}
            </Show>
            <div class="field">
              <label class="field-label">Destination S3 Offload Route</label>
              <select
                class="input mono"
                ref={bindSelectValue(bkpRoute, s3Routes)}
                value={bkpRoute}
                onChange={(e: Event) => bkpRoute.set((e.target as HTMLSelectElement).value)}
              >
                <For<OffloadRouteInfo> each={s3Routes} by={(r) => r.id}>
                  {(r) => <option value={r.id}>{r.id}</option>}
                </For>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Note (optional)</label>
              <input
                class="input"
                placeholder="Pre-upgrade checkpoint"
                value={bkpNote}
                onInput={(e: Event) => bkpNote.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => bkpOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Start Backup
              </button>
            </div>
          </form>
        )}
      </Modal>

      {/* Schedule Modal */}
      <Modal open={schedOpen} onOpenChange={(v) => schedOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreateSchedule(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Add Backup Schedule</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => schedOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <Show when={() => !workloadId}>
              {() => (
                <div class="field">
                  <label class="field-label">Target Scope</label>
                  <select
                    class="input mono"
                    ref={bindSelectValue(schedWorkload, workloads)}
                    value={schedWorkload}
                    onChange={(e: Event) =>
                      schedWorkload.set((e.target as HTMLSelectElement).value)
                    }
                  >
                    <option value="*">All Workloads (*)</option>
                    <For<WorkloadItem> each={workloads} by={(w) => w.id}>
                      {(w) => <option value={w.id}>{w.id}</option>}
                    </For>
                  </select>
                </div>
              )}
            </Show>
            <div class="field">
              <label class="field-label">Destination S3 Offload Route</label>
              <select
                class="input mono"
                ref={bindSelectValue(schedRoute, s3Routes)}
                value={schedRoute}
                onChange={(e: Event) => schedRoute.set((e.target as HTMLSelectElement).value)}
              >
                <For<OffloadRouteInfo> each={s3Routes} by={(r) => r.id}>
                  {(r) => <option value={r.id}>{r.id}</option>}
                </For>
              </select>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Frequency</label>
                <select
                  class="input"
                  ref={bindSelectValue(schedInterval)}
                  value={schedInterval}
                  onChange={(e: Event) =>
                    schedInterval.set((e.target as HTMLSelectElement).value)
                  }
                >
                  <option value="6">Every 6 hours</option>
                  <option value="12">Every 12 hours</option>
                  <option value="24">Daily (24h)</option>
                  <option value="168">Weekly (7d)</option>
                </select>
              </div>
              <div class="field">
                <label class="field-label">Keep Last N Backups</label>
                <input
                  class="input mono"
                  type="number"
                  min={1}
                  max={90}
                  value={schedKeep}
                  onInput={(e: Event) => schedKeep.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => schedOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save Schedule
              </button>
            </div>
          </form>
        )}
      </Modal>

      {/* Restore / Clone Modal */}
      <Modal
        open={() => restoreTarget() !== null}
        onOpenChange={(v) => {
          if (!v) restoreTarget.set(null);
        }}
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleRestoreSubmit(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Restore Encrypted Backup</h2>
                <p class="panel-sub mono">{() => restoreTarget()?.id ?? ""}</p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => restoreTarget.set(null)}
              >
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Target Workload ID (keep original or enter new ID to clone)</label>
              <input
                class="input mono"
                value={restoreAsId}
                onInput={(e: Event) => restoreAsId.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => restoreTarget.set(null)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Restore Workload
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

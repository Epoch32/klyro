import { effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Layers, Plus, RefreshCw, RotateCw, Trash2 } from "lucide-react";
import { api, type LocalSnapshotRecord } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { canOperate, fmtAgo, fmtMem, isAdmin, refreshCore, workloadsRev } from "../../store";
import { VmLiveStatePanel } from "./VmLiveStatePanel";

export function WorkloadSnapshotsTab({
  workloadId,
  isVm,
  isRunning,
  onMutated
}: {
  workloadId: string;
  isVm?: () => boolean;
  isRunning?: () => boolean;
  onMutated: () => Promise<void>;
}) {
  const snapshots = signal<LocalSnapshotRecord[]>([]);
  const loading = signal(true);
  const busy = signal(false);
  const addOpen = signal(false);
  const note = signal("");

  async function refresh() {
    loading.set(true);
    try {
      const res = await api.listWorkloadSnapshots(workloadId);
      snapshots.set(res.snapshots);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load local snapshots");
    } finally {
      loading.set(false);
    }
  }

  async function handleCreate(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      const rec = await api.createWorkloadSnapshot(workloadId, note().trim());
      addOpen.set(false);
      note.set("");
      await refresh();
      toast.success(`Created local snapshot '${rec.id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create snapshot");
    } finally {
      busy.set(false);
    }
  }

  async function handleRollback(s: LocalSnapshotRecord) {
    const ok = await askConfirm({
      title: `Roll back '${workloadId}' to '${s.id}'?`,
      description:
        "Stops the workload, restores its manifest and root disk/rootfs from this local snapshot, and restarts it.",
      confirmLabel: "Rollback & Restart",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      await api.rollbackWorkloadSnapshot(workloadId, s.id, true);
      await onMutated();
      await refreshCore();
      await refresh();
      toast.success(`Rolled back '${workloadId}' to '${s.id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Snapshot rollback failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleDelete(s: LocalSnapshotRecord) {
    const ok = await askConfirm({
      title: `Delete snapshot '${s.id}'?`,
      description: "Permanently deletes this local snapshot checkpoint from disk.",
      confirmLabel: "Delete Snapshot",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteWorkloadSnapshot(workloadId, s.id);
      await refresh();
      toast.info(`Deleted snapshot '${s.id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete snapshot");
    }
  }

  void refresh();
  let lastRev = workloadsRev();
  effect(() => {
    const rev = workloadsRev();
    if (rev !== lastRev) {
      lastRev = rev;
      void refresh();
    }
  });

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <Show when={() => Boolean(isVm?.())}>
        {() => (
          <VmLiveStatePanel
            workloadId={workloadId}
            isRunning={() => Boolean(isRunning?.())}
            onMutated={onMutated}
          />
        )}
      </Show>
      <section class="table-shell">
      <div class="table-bar">
        <div class="row" style="gap: 8px">
          <Layers size={15} />
          <span class="panel-title">Local Instant Snapshots</span>
        </div>
        <div class="row" style="gap: 6px">
          <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
            <RefreshCw size={12} />
            <span>Refresh</span>
          </button>
          <Show when={canOperate}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => {
                  note.set("");
                  addOpen.set(true);
                }}
              >
                <Plus size={12} />
                <span>Take Snapshot</span>
              </button>
            )}
          </Show>
        </div>
      </div>

      <table>
        <thead>
          <tr>
            <th>Snapshot ID</th>
            <th>Note</th>
            <th>Disk / Rootfs</th>
            <th>Size</th>
            <th>Created</th>
            <th style="width: 140px; text-align: right">Actions</th>
          </tr>
        </thead>
        <tbody>
          <For<LocalSnapshotRecord>
            each={snapshots}
            by={(s) => `${s.id}:${s.note}:${s.has_disk}:${s.size_bytes}:${s.created_at_ms}`}
            fallback={
              <tr>
                <td colSpan={6}>
                  <div class="empty">
                    {() =>
                      loading()
                        ? "Loading snapshots…"
                        : "No local snapshots yet."
                    }
                  </div>
                </td>
              </tr>
            }
          >
            {(s) => (
              <tr>
                <td class="mono" style="font-weight: 700">
                  {s.id}
                </td>
                <td>{s.note || "—"}</td>
                <td>
                  <span class={s.has_disk ? "badge badge-sage" : "badge badge-muted"}>
                    {s.has_disk ? "Included" : "Manifest only"}
                  </span>
                </td>
                <td class="mono">{fmtMem(s.size_bytes)}</td>
                <td class="mono panel-sub">{fmtAgo(s.created_at_ms)}</td>
                <td>
                  <Show when={isAdmin}>
                    {() => (
                      <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                        <button
                          type="button"
                          class="btn btn-sm"
                          disabled={busy}
                          onClick={() => void handleRollback(s)}
                        >
                          <RotateCw size={12} />
                          <span>Rollback</span>
                        </button>
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          style="color: var(--rose)"
                          title="Delete snapshot"
                          onClick={() => void handleDelete(s)}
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

      <Modal open={addOpen} onOpenChange={(v) => addOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreate(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Take Local Snapshot</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => addOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Checkpoint Note (optional)</label>
              <input
                class="input"
                placeholder="Before apt dist-upgrade"
                value={note}
                onInput={(e: Event) => note.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => addOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Snapshotting…" : "Create Snapshot")}
              </button>
            </div>
          </form>
        )}
      </Modal>
      </section>
    </div>
  );
}

import { effect, For, Show, signal } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { GitBranch, Pause, Play, Plus, RotateCcw, Trash2 } from "lucide-react";
import { type VmCheckpointInfo, workloadExtrasApi } from "../../apiWorkloadExtras";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { canOperate, fmtAgo, fmtMem, isAdmin, refreshCore, workloadsRev } from "../../store";

export function VmLiveStatePanel(props: {
  workloadId: string;
  isRunning: () => boolean;
  onMutated: () => Promise<void>;
}) {
  const navigate = useNavigate();
  const checkpoints = signal<VmCheckpointInfo[]>([]);
  const paused = signal(false);
  const busy = signal(false);

  const saveOpen = signal(false);
  const label = signal("");
  const includeRam = signal(true);

  const branchOpen = signal(false);
  const branchCkpt = signal<VmCheckpointInfo | null>(null);
  const branchId = signal("");
  const branchStart = signal(true);

  async function refresh() {
    try {
      const res = await workloadExtrasApi.listCheckpoints(props.workloadId);
      checkpoints.set(res.checkpoints);
      paused.set(res.paused);
    } catch {
      // ignore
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

  async function togglePause() {
    busy.set(true);
    try {
      const res = paused()
        ? await workloadExtrasApi.resumeWorkload(props.workloadId)
        : await workloadExtrasApi.pauseWorkload(props.workloadId);
      paused.set(res.paused);
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Pause/resume failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleSave(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      const rec = await workloadExtrasApi.createCheckpoint(
        props.workloadId,
        label().trim(),
        props.isRunning() && includeRam()
      );
      saveOpen.set(false);
      label.set("");
      await refresh();
      toast.success(
        `Saved ${rec.includes_ram ? "RAM + Disk" : "Disk"} checkpoint '${rec.label}'`
      );
    } catch (err: any) {
      toast.error(err?.message || "Checkpoint failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleRestore(c: VmCheckpointInfo) {
    const ok = await askConfirm({
      title: `Rewind '${props.workloadId}' to '${c.label}'?`,
      description:
        "Restores the VM disk to this checkpoint and restarts the guest.",
      confirmLabel: "Rewind VM",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      await workloadExtrasApi.restoreCheckpoint(props.workloadId, c.id, true);
      await props.onMutated();
      await refreshCore();
      await refresh();
      toast.success(`Rewound '${props.workloadId}' to '${c.label}'`);
    } catch (err: any) {
      toast.error(err?.message || "Checkpoint restore failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleBranch(e: Event) {
    e.preventDefault();
    const c = branchCkpt();
    const nid = branchId().trim();
    if (!c || !nid) return;
    busy.set(true);
    try {
      const res = await workloadExtrasApi.branchCheckpoint(props.workloadId, c.id, {
        new_id: nid,
        start_now: branchStart()
      });
      branchOpen.set(false);
      await refreshCore();
      toast.success(res.message);
      navigate(`/workloads/${encodeURIComponent(res.new_id)}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to branch VM");
    } finally {
      busy.set(false);
    }
  }

  async function handleDelete(c: VmCheckpointInfo) {
    const ok = await askConfirm({
      title: `Delete checkpoint '${c.label}'?`,
      description: "Permanently deletes this saved RAM/disk checkpoint.",
      confirmLabel: "Delete",
      danger: true
    });
    if (!ok) return;
    try {
      await workloadExtrasApi.deleteCheckpoint(props.workloadId, c.id);
      await refresh();
      toast.info(`Deleted checkpoint '${c.label}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete checkpoint");
    }
  }

  return (
    <section class="table-shell">
      <div class="table-bar">
        <div class="row" style="gap: 8px">
          <GitBranch size={15} color="#b4a7e8" />
          <span class="panel-title">Live VM Checkpoints &amp; Branching</span>
          <Show when={paused}>
            {() => <span class="badge badge-peach">RAM Frozen (Paused)</span>}
          </Show>
        </div>
        <Show when={canOperate}>
          {() => (
            <div class="row" style="gap: 6px">
              <Show when={props.isRunning}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={busy}
                    onClick={() => void togglePause()}
                  >
                    {() => (paused() ? <Play size={12} /> : <Pause size={12} />)}
                    <span>{() => (paused() ? "Resume RAM" : "Pause VM")}</span>
                  </button>
                )}
              </Show>
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => {
                  label.set("");
                  includeRam.set(props.isRunning());
                  saveOpen.set(true);
                }}
              >
                <Plus size={12} />
                <span>Save Checkpoint</span>
              </button>
            </div>
          )}
        </Show>
      </div>

      <table>
        <thead>
          <tr>
            <th>Checkpoint</th>
            <th>State</th>
            <th>Size</th>
            <th>Created</th>
            <th style="width: 220px; text-align: right">Actions</th>
          </tr>
        </thead>
        <tbody>
          <For<VmCheckpointInfo>
            each={checkpoints}
            by={(c) => `${c.id}:${c.label}:${c.includes_ram}:${c.total_bytes}:${canOperate()}:${isAdmin()}`}
            fallback={
              <tr>
                <td colSpan={5}>
                  <div class="empty">No live VM checkpoints saved yet.</div>
                </td>
              </tr>
            }
          >
            {(c) => (
              <tr>
                <td>
                  <div style="font-weight: 700">{c.label}</div>
                  <div class="mono panel-sub">{c.id}</div>
                </td>
                <td>
                  <span class={c.includes_ram ? "badge badge-accent" : "badge badge-muted"}>
                    {c.includes_ram ? "RAM + Disk" : "Disk CoW"}
                  </span>
                </td>
                <td class="mono">{fmtMem(c.total_bytes)}</td>
                <td class="mono panel-sub">{fmtAgo(c.created_at_ms)}</td>
                <td>
                  <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                    <Show when={canOperate}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-sm"
                          disabled={busy}
                          onClick={() => {
                            branchCkpt.set(c);
                            branchId.set(`${props.workloadId}_exp`);
                            branchOpen.set(true);
                          }}
                        >
                          <GitBranch size={12} />
                          <span>Branch</span>
                        </button>
                      )}
                    </Show>
                    <Show when={isAdmin}>
                      {() => (
                        <>
                          <button
                            type="button"
                            class="btn btn-sm"
                            disabled={busy}
                            onClick={() => void handleRestore(c)}
                          >
                            <RotateCcw size={12} />
                            <span>Rewind</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            title="Delete checkpoint"
                            onClick={() => void handleDelete(c)}
                          >
                            <Trash2 size={13} />
                          </button>
                        </>
                      )}
                    </Show>
                  </div>
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>

      <Modal open={saveOpen} onOpenChange={(v) => saveOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleSave(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Save VM Checkpoint</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => saveOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Checkpoint Label</label>
              <input
                class="input"
                placeholder="clean-state-before-migration"
                value={label}
                onInput={(e: Event) => label.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <Show when={props.isRunning}>
              {() => (
                <label class="row" style="gap: 8px; cursor: pointer">
                  <input
                    type="checkbox"
                    checked={includeRam}
                    onChange={(e: Event) =>
                      includeRam.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>Freeze &amp; capture live guest RAM state (Cloud Hypervisor / QEMU)</span>
                </label>
              )}
            </Show>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => saveOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Saving…" : "Save Checkpoint")}
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={branchOpen} onOpenChange={(v) => branchOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleBranch(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Branch VM from Checkpoint</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => branchOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">New Branch Workload ID</label>
              <input
                class="input mono"
                placeholder="web_vm_exp"
                value={branchId}
                onInput={(e: Event) => branchId.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                checked={branchStart}
                onChange={(e: Event) => branchStart.set((e.target as HTMLInputElement).checked)}
              />
              <span>Start branched VM immediately</span>
            </label>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => branchOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Branching…" : "Create Branch VM")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </section>
  );
}

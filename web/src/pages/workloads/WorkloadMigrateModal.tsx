import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { ArrowRightLeft } from "lucide-react";
import type { ClusterNode } from "../../api";
import { workloadExtrasApi } from "../../api/workloadExtras";
import { Modal } from "../../components/Modal";
import { nodes, refreshCore, status } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";

export function WorkloadMigrateModal(props: {
  workloadId: string;
  currentNode: () => number | null | undefined;
  onMigrated: () => Promise<void>;
}) {
  const open = signal(false);
  const targetNode = signal("");
  const startOnTarget = signal(true);
  const busy = signal(false);

  function openModal() {
    const localId = status()?.node_id ?? 1;
    const cur = props.currentNode() ?? localId;
    const alt = nodes().find((n) => n.node_id !== cur) ?? nodes()[0];
    targetNode.set(alt ? String(alt.node_id) : String(localId));
    open.set(true);
  }

  async function handleMigrate(e: Event) {
    e.preventDefault();
    const target = Number(targetNode());
    if (!target) return;
    busy.set(true);
    try {
      const res = await workloadExtrasApi.migrateWorkload(
        props.workloadId,
        target,
        startOnTarget()
      );
      open.set(false);
      await props.onMigrated();
      await refreshCore();
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Failed to migrate workload");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Show when={() => nodes().length > 1}>
      {() => (
        <>
          <button type="button" class="btn btn-sm" onClick={openModal}>
            <ArrowRightLeft size={12} />
            <span>Migrate</span>
          </button>

          <Modal open={open} onOpenChange={(v) => open.set(v)}>
            {() => (
              <form class="dialog-form" onSubmit={(e: Event) => void handleMigrate(e)}>
                <div class="dialog-head">
                  <h2 class="panel-title">{`Migrate '${props.workloadId}'`}</h2>
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onClick={() => open.set(false)}
                  >
                    ✕
                  </button>
                </div>

                <div class="field">
                  <label class="field-label">Target Cluster Node</label>
                  <select
                    class="input mono"
                    ref={bindSelectValue(targetNode, nodes)}
                    value={targetNode}
                    onChange={(e: Event) =>
                      targetNode.set((e.target as HTMLSelectElement).value)
                    }
                  >
                    <For<ClusterNode>
                      each={nodes}
                      by={(n) => `${n.node_id}:${n.addr}:${n.is_leader}`}
                    >
                      {(n) => (
                        <option value={String(n.node_id)}>
                          {`node-${n.node_id} (${n.addr})${n.is_leader ? " · Leader" : ""}`}
                        </option>
                      )}
                    </For>
                  </select>
                </div>

                <label class="row" style="gap: 8px; cursor: pointer">
                  <input
                    type="checkbox"
                    checked={startOnTarget}
                    onChange={(e: Event) =>
                      startOnTarget.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>Start workload on target node after placement update</span>
                </label>

                <div class="dialog-foot">
                  <button type="button" class="btn" onClick={() => open.set(false)}>
                    Cancel
                  </button>
                  <button type="submit" class="btn btn-primary" disabled={busy}>
                    {() => (busy() ? "Migrating…" : "Migrate Workload")}
                  </button>
                </div>
              </form>
            )}
          </Modal>
        </>
      )}
    </Show>
  );
}

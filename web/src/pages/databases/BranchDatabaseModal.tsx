import { effect, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { GitBranch } from "lucide-react";
import { databasesApi, type DbInstanceView } from "../../api/databases";
import { Modal } from "../../components/Modal";
import { taskDrawerOpen } from "../../store";

interface Props {
  open: WritableSignal<boolean>;
  parent: WritableSignal<DbInstanceView | null>;
  onBranched: (newId: string) => void;
}

export function BranchDatabaseModal(props: Props) {
  const newId = signal("");
  const name = signal("");
  const ttlHours = signal("24");
  const submitting = signal(false);

  effect(() => {
    if (props.open()) {
      const p = props.parent();
      newId.set(p ? `${p.id}-dev` : "");
      name.set("");
      ttlHours.set("24");
    }
  });

  async function submit(e: Event) {
    e.preventDefault();
    const parent = props.parent();
    if (!parent) return;
    const cleanId = newId().trim().toLowerCase();
    if (!cleanId) {
      toast.error("Enter a branch ID");
      return;
    }
    submitting.set(true);
    try {
      const parsedTtl = Number(ttlHours());
      const res = await databasesApi.branch(parent.id, {
        id: cleanId,
        name: name().trim() || undefined,
        ttl_hours: parsedTtl > 0 ? parsedTtl : null
      });
      toast.success(res.message);
      if (res.task_id) taskDrawerOpen.set(true);
      props.open.set(false);
      props.onBranched(res.database.id);
    } catch (err: any) {
      toast.error(err?.message || "Failed to branch database");
    } finally {
      submitting.set(false);
    }
  }

  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={(e) => void submit(e)}>
          <div class="dialog-head">
            <div class="row" style="gap: 8px">
              <GitBranch size={16} color="#b4a7e8" />
              <h2 class="panel-title">
                Branch Database {() => props.parent()?.id || ""}
              </h2>
            </div>
            <button type="button" class="btn btn-ghost btn-sm" onClick={() => props.open.set(false)}>
              ✕
            </button>
          </div>

          <div class="panel-sub">
            {() =>
              props.parent()?.storage_backend === "zfs_dataset"
                ? "Creates an instant zero-copy ZFS snapshot clone for testing, migrations, or preview environments."
                : "Clones the parent data directory using copy-on-write reflinks when supported by your filesystem."
            }
          </div>

          <div class="form-grid">
            <label class="field">
              <span>Branch ID</span>
              <input
                class="input mono"
                placeholder="orders-pg-pr42"
                required
                value={newId}
                onInput={(e) => newId.set((e.currentTarget as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Display Name (optional)</span>
              <input
                class="input"
                placeholder="PR #42 Preview"
                value={name}
                onInput={(e) => name.set((e.currentTarget as HTMLInputElement).value)}
              />
            </label>
          </div>

          <label class="field">
            <span>Auto-Expire TTL</span>
            <select
              class="input"
              value={ttlHours}
              onChange={(e) => ttlHours.set((e.currentTarget as HTMLSelectElement).value)}
            >
              <option value="0">No expiration</option>
              <option value="1">1 hour</option>
              <option value="6">6 hours</option>
              <option value="24">24 hours</option>
              <option value="72">72 hours</option>
            </select>
          </label>

          <div class="dialog-foot">
            <button type="button" class="btn btn-sm" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary btn-sm" disabled={submitting}>
              {() => (submitting() ? "Forking…" : "Fork Branch")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

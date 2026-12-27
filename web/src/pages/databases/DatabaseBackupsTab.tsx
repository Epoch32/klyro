import { For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { CheckCircle2, Plus, RotateCcw, ShieldCheck, Trash2 } from "lucide-react";
import { databasesApi, type DbBackupRecord, type DbInstanceView } from "../../api/databases";
import { askConfirm } from "../../components/ConfirmDialog";
import { canOperate, isAdmin, taskDrawerOpen } from "../../store";
import { fmtBytes, fmtTime } from "../../utils/format";

interface Props {
  db: WritableSignal<DbInstanceView | null>;
  backups: WritableSignal<DbBackupRecord[]>;
  onChanged: () => Promise<void>;
}

export function DatabaseBackupsTab(props: Props) {
  const notes = signal("");
  const busy = signal(false);

  async function createBackup() {
    const cur = props.db();
    if (!cur) return;
    busy.set(true);
    try {
      const res = await databasesApi.createBackup(cur.id, notes().trim());
      toast.success(res.message);
      notes.set("");
      if (res.task_id) taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to start backup");
    } finally {
      busy.set(false);
    }
  }

  async function verify(bk: DbBackupRecord) {
    const cur = props.db();
    if (!cur) return;
    busy.set(true);
    try {
      await databasesApi.verifyBackup(cur.id, bk.id);
      toast.success(`Verified ${bk.filename}`);
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Backup verification failed");
    } finally {
      busy.set(false);
    }
  }

  async function restore(bk: DbBackupRecord) {
    const cur = props.db();
    if (!cur) return;
    const ok = await askConfirm({
      title: `Restore ${cur.name}?`,
      description: `This will restore '${bk.filename}' into the running database '${cur.id}'. Existing data may be overwritten.`,
      confirmLabel: "Restore Backup",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await databasesApi.restoreBackup(cur.id, bk.id);
      toast.success(res.message);
      if (res.task_id) taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to start restore");
    } finally {
      busy.set(false);
    }
  }

  async function remove(bk: DbBackupRecord) {
    const cur = props.db();
    if (!cur) return;
    const ok = await askConfirm({
      title: `Delete ${bk.filename}?`,
      description: "This permanently removes the backup archive from disk.",
      confirmLabel: "Delete",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      await databasesApi.deleteBackup(cur.id, bk.id);
      toast.success(`Deleted ${bk.filename}`);
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete backup");
    } finally {
      busy.set(false);
    }
  }

  return (
    <section class="panel" style="gap: 14px">
      <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 10px">
        <div>
          <div class="panel-title">Backups &amp; Verification</div>
          <div class="panel-sub">
            Streamed compressed dumps saved locally. Verify checks archive integrity via gzip -t.
          </div>
        </div>
        <Show when={canOperate}>
          {() => (
            <div class="row" style="gap: 8px; flex-wrap: wrap">
              <input
                class="input"
                style="width: 200px"
                placeholder="Notes (optional)"
                value={notes}
                onInput={(e) => notes.set((e.currentTarget as HTMLInputElement).value)}
              />
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={busy}
                onClick={() => void createBackup()}
              >
                <Plus size={12} /> Create Backup
              </button>
            </div>
          )}
        </Show>
      </div>

      <Show
        when={() => props.backups().length > 0}
        fallback={<div class="panel-sub">No backups recorded yet.</div>}
      >
        {() => (
          <div style="display: grid; gap: 8px">
            <For<DbBackupRecord> each={props.backups} by={(b) => b.id}>
              {(bk) => (
                <div
                  class="row"
                  style="justify-content: space-between; align-items: center; gap: 12px; padding: 10px 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface-raised); flex-wrap: wrap"
                >
                  <div style="display: grid; gap: 4px">
                    <div class="row" style="gap: 8px; flex-wrap: wrap">
                      <span class="mono">{bk.filename}</span>
                      <Show when={() => bk.verified}>
                        {() => (
                          <span class="badge badge-sage">
                            <CheckCircle2 size={10} /> Verified
                          </span>
                        )}
                      </Show>
                    </div>
                    <div class="panel-sub mono" style="font-size: 11px">
                      {fmtBytes(bk.size_bytes)} · {fmtTime(new Date(bk.created_at_ms))}
                      {bk.notes ? ` · ${bk.notes}` : ""}
                    </div>
                  </div>
                  <div class="row" style="gap: 6px; flex-wrap: wrap">
                    <Show when={canOperate}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-sm"
                          disabled={busy}
                          onClick={() => void verify(bk)}
                        >
                          <ShieldCheck size={12} /> Verify
                        </button>
                      )}
                    </Show>
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-sm"
                          disabled={busy}
                          onClick={() => void restore(bk)}
                        >
                          <RotateCcw size={12} /> Restore
                        </button>
                      )}
                    </Show>
                    <Show when={canOperate}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          disabled={busy}
                          onClick={() => void remove(bk)}
                        >
                          <Trash2 size={12} />
                        </button>
                      )}
                    </Show>
                  </div>
                </div>
              )}
            </For>
          </div>
        )}
      </Show>
    </section>
  );
}

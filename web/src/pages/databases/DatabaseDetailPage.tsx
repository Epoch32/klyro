import { effect, Show, signal } from "@epoch32/visage";
import { Link, useNavigate, useParams } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import {
  ArrowLeft,
  Download,
  Eye,
  EyeOff,
  GitBranch,
  KeyRound,
  Lock,
  Play,
  RefreshCw,
  RotateCw,
  Save,
  Square,
  Trash2
} from "lucide-react";
import {
  databasesApi,
  type DbBackupRecord,
  type DbCredentialsView,
  type DbInstanceView
} from "../../api/databases";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { canOperate, databasesRev, isAdmin, taskDrawerOpen } from "../../store";
import { fmtBytes, fmtTime } from "../../utils/format";
import { createUrlTab } from "../../utils/urlTab";
import { BranchDatabaseModal } from "./BranchDatabaseModal";
import { DatabaseBackupsTab } from "./DatabaseBackupsTab";
import { DatabaseQueryTab } from "./DatabaseQueryTab";

function stateBadgeClass(state: string): string {
  if (state === "running") return "badge badge-sage";
  if (state === "starting") return "badge badge-peach";
  if (state === "failed") return "badge badge-rose";
  return "badge";
}

export function DatabaseDetailPage() {
  const params = useParams<{ id: string }>();
  const navigate = useNavigate();
  const dbId = () => decodeURIComponent(params().id || "");

  const db = signal<DbInstanceView | null>(null);
  const backups = signal<DbBackupRecord[]>([]);
  const creds = signal<DbCredentialsView | null>(null);
  const logs = signal("");
  const logLines = signal("160");
  const { tab, setTab } = createUrlTab("overview", [
    "overview",
    "backups",
    "query",
    "logs",
    "settings"
  ]);
  const loading = signal(true);
  const busy = signal(false);
  const branchOpen = signal(false);

  // Settings form state
  const editName = signal("");
  const editBind = signal("127.0.0.1");
  const editCpus = signal("2");
  const editMem = signal("1024");
  const editMaxConn = signal("100");
  const editPolicy = signal("allkeys-lru");
  const editTls = signal(false);
  const editAutostart = signal(true);
  const purgeOnDelete = signal(true);

  function hydrateForm(d: DbInstanceView) {
    editName.set(d.name);
    editBind.set(d.host_bind);
    editCpus.set(String(d.cpus));
    editMem.set(String(d.mem_mib));
    editMaxConn.set(String(d.max_connections || 100));
    editPolicy.set(d.maxmemory_policy || "allkeys-lru");
    editTls.set(d.tls_enabled);
    editAutostart.set(d.autostart);
  }

  async function refresh() {
    const id = dbId();
    if (!id) return;
    loading.set(true);
    try {
      const [detail, bkRes] = await Promise.all([
        databasesApi.get(id),
        databasesApi.listBackups(id)
      ]);
      db.set(detail);
      backups.set(bkRes.backups);
      hydrateForm(detail);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load database");
    } finally {
      loading.set(false);
    }
  }

  async function refreshLogs() {
    const id = dbId();
    if (!id) return;
    try {
      const res = await databasesApi.logs(id, Number(logLines()) || 160);
      logs.set(res.logs);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load logs");
    }
  }

  async function runAction(action: "start" | "stop" | "restart" | "update") {
    const cur = db();
    if (!cur) return;
    busy.set(true);
    try {
      const res = await databasesApi.action(cur.id, action);
      toast.success(res.message);
      if (res.task_id) taskDrawerOpen.set(true);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || `Failed to ${action} database`);
    } finally {
      busy.set(false);
    }
  }

  async function revealCredentials() {
    const cur = db();
    if (!cur) return;
    if (creds()) {
      creds.set(null);
      return;
    }
    busy.set(true);
    try {
      creds.set(await databasesApi.credentials(cur.id));
    } catch (err: any) {
      toast.error(err?.message || "Failed to unseal credentials from Vault");
    } finally {
      busy.set(false);
    }
  }

  async function rotatePassword() {
    const cur = db();
    if (!cur) return;
    const ok = await askConfirm({
      title: `Rotate password for ${cur.name}?`,
      description: "Updates the live database password and seals the new secret in Klyro Vault. Existing apps using the old URI will need to reconnect.",
      confirmLabel: "Rotate Password",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await databasesApi.rotatePassword(cur.id);
      toast.success(res.message);
      creds.set(null);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Password rotation failed");
    } finally {
      busy.set(false);
    }
  }

  async function saveSettings(e: Event) {
    e.preventDefault();
    const cur = db();
    if (!cur) return;
    busy.set(true);
    try {
      const updated = await databasesApi.update(cur.id, {
        name: editName().trim(),
        host_bind: editBind().trim(),
        cpus: Number(editCpus()) || cur.cpus,
        mem_mib: Number(editMem()) || cur.mem_mib,
        max_connections: Number(editMaxConn()) || cur.max_connections,
        maxmemory_policy: editPolicy().trim(),
        tls_enabled: editTls(),
        autostart: editAutostart()
      });
      db.set(updated);
      hydrateForm(updated);
      toast.success("Database settings saved (restart to apply runtime changes)");
    } catch (err: any) {
      toast.error(err?.message || "Failed to save settings");
    } finally {
      busy.set(false);
    }
  }

  async function removeDb() {
    const cur = db();
    if (!cur) return;
    const ok = await askConfirm({
      title: `Delete ${cur.name}?`,
      description: purgeOnDelete()
        ? `Stops '${cur.id}', deletes its Vault secret, and permanently purges its data directory/ZFS dataset.`
        : `Stops '${cur.id}' and deletes its Vault secret while preserving data files on disk.`,
      confirmLabel: "Delete Database",
      danger: true,
      requireText: cur.id
    });
    if (!ok) return;
    busy.set(true);
    try {
      await databasesApi.remove(cur.id, purgeOnDelete());
      toast.success(`Deleted '${cur.id}'`);
      navigate("/databases");
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete database");
    } finally {
      busy.set(false);
    }
  }

  let lastKey = `${dbId()}:${databasesRev()}`;
  void refresh();
  effect(() => {
    const k = `${dbId()}:${databasesRev()}`;
    if (k !== lastKey) {
      lastKey = k;
      creds.set(null);
      void refresh();
    }
  });
  effect(() => {
    if (tab() === "logs") {
      void refreshLogs();
    }
  });

  return (
    <>
      <header class="page-top" style="flex-wrap: wrap; gap: 10px">
        <div class="row" style="gap: 10px; flex-wrap: wrap">
          <Link href="/databases" class="btn btn-ghost btn-sm">
            <ArrowLeft size={13} /> Databases
          </Link>
          <h1 class="page-title">{() => db()?.name || dbId()}</h1>
          <Show when={db}>
            {(d: DbInstanceView) => (
              <>
                <span class={stateBadgeClass(d.state)}>{d.state}</span>
                <span class="badge mono">{d.engine} {d.version}</span>
                <Show when={() => d.tls_enabled}>
                  {() => <span class="badge badge-accent"><Lock size={10} /> TLS</span>}
                </Show>
                <Show when={() => d.storage_backend === "zfs_dataset"}>
                  {() => <span class="badge badge-sage">ZFS CoW</span>}
                </Show>
              </>
            )}
          </Show>
        </div>

        <Show when={() => Boolean(db())}>
          {() => (
            <div class="row" style="gap: 6px; flex-wrap: wrap">
              <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
                <RefreshCw size={12} /> Refresh
              </button>
              <Show when={canOperate}>
                {() => (
                  <>
                    <Show when={() => db()?.state !== "running"}>
                      {() => (
                        <button type="button" class="btn btn-primary btn-sm" disabled={busy} onClick={() => void runAction("start")}>
                          <Play size={12} /> Start
                        </button>
                      )}
                    </Show>
                    <Show when={() => db()?.state === "running"}>
                      {() => (
                        <>
                          <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void runAction("stop")}>
                            <Square size={12} /> Stop
                          </button>
                          <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void runAction("restart")}>
                            <RotateCw size={12} /> Restart
                          </button>
                        </>
                      )}
                    </Show>
                    <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void runAction("update")}>
                      <Download size={12} /> Update Image
                    </button>
                    <button type="button" class="btn btn-sm" onClick={() => branchOpen.set(true)}>
                      <GitBranch size={12} /> Fork Branch
                    </button>
                  </>
                )}
              </Show>
            </div>
          )}
        </Show>
      </header>

      <div class="v-tabs-list" role="tablist">
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "overview" ? "active" : "inactive")}
          onClick={() => setTab("overview")}
        >
          Overview &amp; Connect
        </button>
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "backups" ? "active" : "inactive")}
          onClick={() => setTab("backups")}
        >
          Backups ({() => backups().length})
        </button>
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "query" ? "active" : "inactive")}
          onClick={() => setTab("query")}
        >
          Query Console
        </button>
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "logs" ? "active" : "inactive")}
          onClick={() => setTab("logs")}
        >
          Logs
        </button>
        <button
          type="button"
          role="tab"
          class="v-tab-trigger"
          data-state={() => (tab() === "settings" ? "active" : "inactive")}
          onClick={() => setTab("settings")}
        >
          Settings
        </button>
      </div>

      <Show when={() => tab() === "overview" && db() !== null}>
        {() => {
          const d = () => db() as DbInstanceView;
          return (
            <div style="display: grid; gap: 14px">
              <section class="panel" style="gap: 12px">
                <div class="panel-title">Runtime &amp; Storage</div>
                <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px">
                  <div>
                    <div class="panel-sub">Endpoint</div>
                    <CopyChip value={() => `${d().host_bind}:${d().port}`} />
                  </div>
                  <div>
                    <div class="panel-sub">Health</div>
                    <div class="mono">{() => (d().health.reachable ? `reachable (${d().health.latency_ms}ms)` : "unreachable")}</div>
                  </div>
                  <div>
                    <div class="panel-sub">Disk Usage</div>
                    <div class="mono">{() => fmtBytes(d().health.data_size_bytes)}</div>
                  </div>
                  <div>
                    <div class="panel-sub">Resources</div>
                    <div class="mono">{() => `${d().cpus} vCPU · ${d().mem_mib} MiB`}</div>
                  </div>
                  <div>
                    <div class="panel-sub">Storage</div>
                    <div class="mono">{() => (d().zfs_dataset ? d().zfs_dataset : d().data_dir)}</div>
                  </div>
                  <div>
                    <div class="panel-sub">Last Backup</div>
                    <div class="mono">{() => (d().last_backup_at_ms ? fmtTime(new Date(d().last_backup_at_ms as number)) : "never")}</div>
                  </div>
                </div>
              </section>

              <section class="panel" style="gap: 12px">
                <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 10px">
                  <div class="row" style="gap: 8px">
                    <KeyRound size={15} color="#b4a7e8" />
                    <div>
                      <div class="panel-title">Vault Credentials</div>
                      <div class="panel-sub mono" style="font-size: 11px">
                        vault://{() => d().vault_secret_path}
                      </div>
                    </div>
                  </div>
                  <Show when={isAdmin}>
                    {() => (
                      <div class="row" style="gap: 8px">
                        <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void revealCredentials()}>
                          {() => (creds() ? <EyeOff size={12} /> : <Eye size={12} />)}
                          <span>{() => (creds() ? "Hide" : "Reveal Credentials")}</span>
                        </button>
                        <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void rotatePassword()}>
                          <RotateCw size={12} /> Rotate Password
                        </button>
                      </div>
                    )}
                  </Show>
                </div>

                <Show
                  when={creds}
                  fallback={
                    <div class="mono panel-sub">{() => d().connection_uri_redacted}</div>
                  }
                >
                  {(c: DbCredentialsView) => (
                    <div style="display: grid; gap: 10px">
                      <div>
                        <div class="panel-sub">Connection URI</div>
                        <CopyChip value={c.uri} />
                      </div>
                      <div>
                        <div class="panel-sub">CLI Command</div>
                        <CopyChip value={c.cli_command} />
                      </div>
                      <div>
                        <div class="panel-sub">.env Snippet</div>
                        <pre class="mono" style="margin: 4px 0 0; padding: 10px; border: 1px solid var(--border); border-radius: 8px; background: var(--bg); overflow: auto; font-size: 12px">
                          {c.env_snippet}
                        </pre>
                      </div>
                    </div>
                  )}
                </Show>
              </section>
            </div>
          );
        }}
      </Show>

      <Show when={() => tab() === "backups"}>
        {() => <DatabaseBackupsTab db={db} backups={backups} onChanged={refresh} />}
      </Show>

      <Show when={() => tab() === "query"}>
        {() => <DatabaseQueryTab db={db} />}
      </Show>

      <Show when={() => tab() === "logs"}>
        {() => (
          <section class="panel" style="gap: 10px">
            <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
              <div class="panel-title">Container Logs</div>
              <div class="row" style="gap: 8px">
                <select class="input mono" value={logLines} onChange={(e) => { logLines.set((e.target as HTMLSelectElement).value); void refreshLogs(); }}>
                  <option value="80">80 lines</option>
                  <option value="160">160 lines</option>
                  <option value="400">400 lines</option>
                </select>
                <button type="button" class="btn btn-sm" onClick={() => void refreshLogs()}>
                  <RefreshCw size={12} /> Refresh
                </button>
              </div>
            </div>
            <pre class="mono" style="margin: 0; padding: 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--bg); overflow: auto; max-height: 460px; font-size: 12px; white-space: pre-wrap">
              {() => logs() || "(no logs yet)"}
            </pre>
          </section>
        )}
      </Show>

      <Show when={() => tab() === "settings" && db() !== null}>
        {() => (
          <div style="display: grid; gap: 14px">
            <form class="panel" style="gap: 12px" onSubmit={(e) => void saveSettings(e)}>
              <div class="panel-title">Instance Configuration</div>
              <div class="form-grid">
                <label class="field">
                  <span>Display Name</span>
                  <input class="input" value={editName} onInput={(e) => editName.set((e.target as HTMLInputElement).value)} />
                </label>
                <label class="field">
                  <span>Bind Address</span>
                  <input class="input mono" value={editBind} onInput={(e) => editBind.set((e.target as HTMLInputElement).value)} />
                </label>
                <label class="field">
                  <span>vCPUs</span>
                  <input class="input mono" type="number" min="1" value={editCpus} onInput={(e) => editCpus.set((e.target as HTMLInputElement).value)} />
                </label>
                <label class="field">
                  <span>Memory (MiB)</span>
                  <input class="input mono" type="number" min="128" step="128" value={editMem} onInput={(e) => editMem.set((e.target as HTMLInputElement).value)} />
                </label>
                <Show when={() => db()?.engine !== "valkey"}>
                  {() => (
                    <label class="field">
                      <span>Max Connections</span>
                      <input class="input mono" type="number" min="10" value={editMaxConn} onInput={(e) => editMaxConn.set((e.target as HTMLInputElement).value)} />
                    </label>
                  )}
                </Show>
                <Show when={() => db()?.engine === "valkey"}>
                  {() => (
                    <label class="field">
                      <span>Maxmemory Policy</span>
                      <input class="input mono" value={editPolicy} onInput={(e) => editPolicy.set((e.target as HTMLInputElement).value)} />
                    </label>
                  )}
                </Show>
              </div>
              <div class="row" style="gap: 16px; flex-wrap: wrap">
                <label class="row" style="gap: 6px; cursor: pointer">
                  <input type="checkbox" checked={editTls} onChange={(e) => editTls.set((e.target as HTMLInputElement).checked)} />
                  <span>Enable Cluster PKI TLS</span>
                </label>
                <label class="row" style="gap: 6px; cursor: pointer">
                  <input type="checkbox" checked={editAutostart} onChange={(e) => editAutostart.set((e.target as HTMLInputElement).checked)} />
                  <span>Start on boot</span>
                </label>
              </div>
              <Show when={canOperate}>
                {() => (
                  <button type="submit" class="btn btn-primary btn-sm" style="align-self: flex-start" disabled={busy}>
                    <Save size={12} /> Save Settings
                  </button>
                )}
              </Show>
            </form>

            <Show when={canOperate}>
              {() => (
                <section class="panel" style="border-color: var(--rose); gap: 10px">
                  <div class="panel-title">Danger Zone</div>
                  <label class="row" style="gap: 6px; cursor: pointer">
                    <input type="checkbox" checked={purgeOnDelete} onChange={(e) => purgeOnDelete.set((e.target as HTMLInputElement).checked)} />
                    <span>Purge data directory / ZFS dataset on delete</span>
                  </label>
                  <button type="button" class="btn btn-sm" style="align-self: flex-start; border-color: var(--rose); color: var(--rose)" disabled={busy} onClick={() => void removeDb()}>
                    <Trash2 size={12} /> Delete Database
                  </button>
                </section>
              )}
            </Show>
          </div>
        )}
      </Show>

      <BranchDatabaseModal
        open={branchOpen}
        parent={db}
        onBranched={(newId) => navigate(`/databases/${encodeURIComponent(newId)}`)}
      />
    </>
  );
}

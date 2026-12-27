import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  Database,
  Download,
  GitBranch,
  Lock,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Square
} from "lucide-react";
import {
  databasesApi,
  type DbEngine,
  type DbInstanceView,
  type DbPreset,
  type ZfsParentOption
} from "../api/databases";
import { CopyChip } from "../components/CopyChip";
import {
  canOperate,
  databasesRev,
  hostRev,
  installHostComponent,
  isAdmin,
  taskDrawerOpen
} from "../store";
import { fmtBytes } from "../utils/format";
import { BranchDatabaseModal } from "./databases/BranchDatabaseModal";
import { CreateDatabaseModal } from "./databases/CreateDatabaseModal";

function stateBadgeClass(state: string): string {
  if (state === "running") return "badge badge-sage";
  if (state === "starting") return "badge badge-peach";
  if (state === "failed") return "badge badge-rose";
  return "badge";
}

function engineLabel(engine: DbEngine): string {
  if (engine === "postgres") return "PostgreSQL";
  if (engine === "valkey") return "Valkey";
  return "MariaDB";
}

function fmtTtlRemaining(expiresAtMs: number): string {
  const diffMin = Math.max(0, Math.round((expiresAtMs - Date.now()) / 60_000));
  if (diffMin >= 120) return `${Math.round(diffMin / 60)}h left`;
  if (diffMin > 0) return `${diffMin}m left`;
  return "expiring";
}

export function DatabasesPage() {
  const navigate = useNavigate();
  const presets = signal<DbPreset[]>([]);
  const databases = signal<DbInstanceView[]>([]);
  const zfsParents = signal<ZfsParentOption[]>([]);
  const containerdReady = signal(true);
  const loading = signal(true);
  const busyId = signal<string | null>(null);

  const createOpen = signal(false);
  const selectedEngine = signal<DbEngine>("postgres");
  const branchTarget = signal<DbInstanceView | null>(null);
  const branchOpen = signal(false);

  async function refresh() {
    loading.set(true);
    try {
      const [cat, list] = await Promise.all([databasesApi.catalog(), databasesApi.list()]);
      presets.set(cat.presets);
      zfsParents.set(cat.zfs_parents || []);
      databases.set(list.databases);
      containerdReady.set(cat.containerd_installed && list.containerd_installed);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load managed databases");
    } finally {
      loading.set(false);
    }
  }

  async function quickAction(db: DbInstanceView, action: "start" | "stop" | "restart") {
    busyId.set(db.id);
    try {
      const res = await databasesApi.action(db.id, action);
      toast.success(res.message);
      if (res.task_id) taskDrawerOpen.set(true);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || `Failed to ${action} ${db.name}`);
    } finally {
      busyId.set(null);
    }
  }

  function openCreate(engine: DbEngine) {
    selectedEngine.set(engine);
    createOpen.set(true);
  }

  function openBranch(db: DbInstanceView) {
    branchTarget.set(db);
    branchOpen.set(true);
  }

  const hasDatabases = computed(() => databases().length > 0);
  void refresh();

  let lastRevs = `${databasesRev()}:${hostRev()}`;
  effect(() => {
    const cur = `${databasesRev()}:${hostRev()}`;
    if (cur !== lastRevs) {
      lastRevs = cur;
      void refresh();
    }
  });

  return (
    <>
      <header class="page-top">
        <h1 class="page-title">Managed Databases</h1>
        <div class="row" style="gap: 8px">
          <button
            type="button"
            class="btn btn-sm"
            disabled={loading}
            onClick={() => void refresh()}
          >
            <RefreshCw size={12} />
            <span>Refresh</span>
          </button>
          <Show when={canOperate}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => openCreate("postgres")}
              >
                <Plus size={12} />
                <span>New Database</span>
              </button>
            )}
          </Show>
        </div>
      </header>

      <Show when={() => !loading() && !containerdReady()}>
        {() => (
          <section
            class="panel"
            style="border-color: var(--peach); display: flex; flex-direction: row; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap"
          >
            <div class="row" style="gap: 10px">
              <AlertTriangle size={16} color="#e8c49e" />
              <div>
                <div class="panel-title">containerd Required to Run Databases</div>
                <div class="panel-sub">
                  You can still create database records and seal credentials in Vault now; install
                  containerd to pull images and start instances.
                </div>
              </div>
            </div>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => {
                    void installHostComponent("containerd");
                    taskDrawerOpen.set(true);
                  }}
                >
                  <Download size={12} />
                  <span>Install containerd</span>
                </button>
              )}
            </Show>
          </section>
        )}
      </Show>

      <Show when={hasDatabases}>
        {() => (
          <section class="panel" style="gap: 12px">
            <div class="row" style="justify-content: space-between">
              <div class="panel-title">Instances</div>
              <span class="badge mono">{() => databases().length}</span>
            </div>
            <div style="display: grid; gap: 10px">
              <For<DbInstanceView> each={databases} by={(d) => d.id}>
                {(db) => (
                  <div
                    class="row"
                    style="justify-content: space-between; align-items: center; gap: 12px; padding: 12px 14px; border: 1px solid var(--border); border-radius: 10px; background: var(--surface-raised); flex-wrap: wrap"
                  >
                    <div style="display: grid; gap: 6px; min-width: 240px; flex: 1">
                      <div class="row" style="gap: 8px; flex-wrap: wrap">
                        <Link
                          href={`/databases/${encodeURIComponent(db.id)}`}
                          class="panel-title"
                          style="text-decoration: none"
                        >
                          {db.name}
                        </Link>
                        <span class={stateBadgeClass(db.state)}>{db.state}</span>
                        <span class="badge mono">
                          {engineLabel(db.engine)} {db.version}
                        </span>
                        <Show when={() => db.tls_enabled}>
                          {() => (
                            <span class="badge badge-accent" title="Cluster PKI TLS enabled">
                              <Lock size={10} /> TLS
                            </span>
                          )}
                        </Show>
                        <Show when={() => db.storage_backend === "zfs_dataset"}>
                          {() => <span class="badge badge-sage">ZFS CoW</span>}
                        </Show>
                        <Show when={() => Boolean(db.parent_id)}>
                          {() => (
                            <span class="badge">
                              <GitBranch size={10} /> {db.parent_id}
                            </span>
                          )}
                        </Show>
                        <Show when={() => db.expires_at_ms !== null}>
                          {() => (
                            <span class="badge badge-peach mono">
                              {fmtTtlRemaining(db.expires_at_ms as number)}
                            </span>
                          )}
                        </Show>
                      </div>
                      <div class="row" style="gap: 10px; flex-wrap: wrap">
                        <CopyChip value={`${db.host_bind}:${db.port}`} />
                        <span class="mono panel-sub">{db.connection_uri_redacted}</span>
                      </div>
                      <div class="panel-sub mono" style="font-size: 11px">
                        {db.health.reachable ? `reachable ${db.health.latency_ms}ms` : "offline"} ·{" "}
                        {fmtBytes(db.health.data_size_bytes)} · {db.backups_count} backups ·{" "}
                        {db.cpus} vCPU / {db.mem_mib} MiB
                      </div>
                    </div>
                    <div class="row" style="gap: 6px; flex-wrap: wrap">
                      <Show when={canOperate}>
                        {() => (
                          <>
                            <Show when={() => db.state !== "running"}>
                              {() => (
                                <button
                                  type="button"
                                  class="btn btn-sm"
                                  disabled={() => busyId() === db.id}
                                  onClick={() => void quickAction(db, "start")}
                                >
                                  <Play size={12} /> Start
                                </button>
                              )}
                            </Show>
                            <Show when={() => db.state === "running"}>
                              {() => (
                                <>
                                  <button
                                    type="button"
                                    class="btn btn-sm"
                                    disabled={() => busyId() === db.id}
                                    onClick={() => void quickAction(db, "stop")}
                                  >
                                    <Square size={12} /> Stop
                                  </button>
                                  <button
                                    type="button"
                                    class="btn btn-sm"
                                    disabled={() => busyId() === db.id}
                                    onClick={() => void quickAction(db, "restart")}
                                  >
                                    <RotateCw size={12} /> Restart
                                  </button>
                                </>
                              )}
                            </Show>
                            <button
                              type="button"
                              class="btn btn-sm"
                              onClick={() => openBranch(db)}
                            >
                              <GitBranch size={12} /> Branch
                            </button>
                          </>
                        )}
                      </Show>
                      <Link
                        href={`/databases/${encodeURIComponent(db.id)}`}
                        class="btn btn-primary btn-sm"
                      >
                        Manage
                      </Link>
                    </div>
                  </div>
                )}
              </For>
            </div>
          </section>
        )}
      </Show>

      <section class="panel" style="gap: 12px">
        <div class="row" style="justify-content: space-between">
          <div>
            <div class="panel-title">Deploy a Database Engine</div>
            <div class="panel-sub">
              Credentials are generated automatically and sealed inside Klyro Vault.
            </div>
          </div>
        </div>
        <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 12px">
          <For<DbPreset> each={presets} by={(p) => p.engine}>
            {(preset) => (
              <div
                style="display: flex; flex-direction: column; justify-content: space-between; gap: 12px; padding: 14px; border: 1px solid var(--border); border-radius: 10px; background: var(--surface-raised)"
              >
                <div style="display: grid; gap: 6px">
                  <div class="row" style="justify-content: space-between; align-items: center">
                    <div class="row" style="gap: 8px">
                      <Database size={16} color="#b4a7e8" />
                      <span class="panel-title">{preset.name}</span>
                    </div>
                    <span class="badge mono">:{preset.default_port}</span>
                  </div>
                  <div class="panel-sub">{preset.tagline}</div>
                  <div class="row" style="gap: 6px; flex-wrap: wrap">
                    <For<string> each={() => preset.versions} by={(v) => v}>
                      {(v) => <span class="badge mono">{v}</span>}
                    </For>
                  </div>
                </div>
                <Show when={canOperate}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-primary btn-sm"
                      style="align-self: flex-start"
                      onClick={() => openCreate(preset.engine)}
                    >
                      <Plus size={12} /> Deploy {preset.name}
                    </button>
                  )}
                </Show>
              </div>
            )}
          </For>
        </div>
      </section>

      <CreateDatabaseModal
        open={createOpen}
        presets={presets}
        zfsParents={zfsParents}
        initialEngine={selectedEngine}
        onCreated={(id) => {
          void refresh();
          navigate(`/databases/${encodeURIComponent(id)}`);
        }}
      />

      <BranchDatabaseModal
        open={branchOpen}
        parent={branchTarget}
        onBranched={(id) => {
          void refresh();
          navigate(`/databases/${encodeURIComponent(id)}`);
        }}
      />
    </>
  );
}

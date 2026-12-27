import { computed, effect, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Database } from "lucide-react";
import {
  databasesApi,
  type DbEngine,
  type DbPreset,
  type ZfsParentOption
} from "../../api/databases";
import { Modal } from "../../components/Modal";
import { taskDrawerOpen } from "../../store";
import { fmtBytes } from "../../utils/format";
import { bindSelectValue } from "../../utils/selectSync";

interface Props {
  open: WritableSignal<boolean>;
  presets: WritableSignal<DbPreset[]>;
  zfsParents: WritableSignal<ZfsParentOption[]>;
  initialEngine: WritableSignal<DbEngine>;
  onCreated: (id: string) => void;
}

export function CreateDatabaseModal(props: Props) {
  const engine = signal<DbEngine>("postgres");
  const version = signal("17-alpine");
  const id = signal("");
  const name = signal("");
  const username = signal("klyro");
  const database = signal("appdb");
  const hostBind = signal("127.0.0.1");
  const port = signal("");
  const cpus = signal("2");
  const memMib = signal("1024");
  const zfsParent = signal("");
  const tlsEnabled = signal(false);
  const autostart = signal(true);
  const autoStartNow = signal(true);
  const submitting = signal(false);

  const activePreset = computed<DbPreset | undefined>(() =>
    props.presets().find((p) => p.engine === engine())
  );

  function applyPresetDefaults(eng: DbEngine) {
    const p = props.presets().find((x) => x.engine === eng);
    if (!p) return;
    engine.set(eng);
    version.set(p.default_version);
    username.set(p.default_user);
    database.set(p.default_database);
    cpus.set(String(p.recommended_cpus));
    memMib.set(String(p.recommended_mem_mib));
  }

  effect(() => {
    if (props.open()) {
      applyPresetDefaults(props.initialEngine());
      id.set("");
      name.set("");
      port.set("");
      hostBind.set("127.0.0.1");
      zfsParent.set("");
      tlsEnabled.set(false);
      autostart.set(true);
      autoStartNow.set(true);
    }
  });

  async function submit(e: Event) {
    e.preventDefault();
    const cleanId = id().trim().toLowerCase();
    if (!cleanId) {
      toast.error("Enter a database ID");
      return;
    }
    submitting.set(true);
    try {
      const parsedPort = port().trim() ? Number(port().trim()) : undefined;
      const res = await databasesApi.create({
        id: cleanId,
        name: name().trim() || undefined,
        engine: engine(),
        version: version(),
        host_bind: hostBind().trim() || "127.0.0.1",
        port: parsedPort && Number.isFinite(parsedPort) ? parsedPort : undefined,
        username: engine() === "valkey" ? undefined : username().trim() || undefined,
        database: engine() === "valkey" ? undefined : database().trim() || undefined,
        cpus: Number(cpus()) || undefined,
        mem_mib: Number(memMib()) || undefined,
        tls_enabled: tlsEnabled(),
        zfs_parent: zfsParent().trim() || undefined,
        autostart: autostart(),
        auto_start_now: autoStartNow()
      });
      toast.success(res.message);
      if (res.task_id) taskDrawerOpen.set(true);
      props.open.set(false);
      props.onCreated(res.database.id);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create database");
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
              <Database size={16} color="#b4a7e8" />
              <h2 class="panel-title">Deploy Managed Database</h2>
            </div>
            <button type="button" class="btn btn-ghost btn-sm" onClick={() => props.open.set(false)}>
              ✕
            </button>
          </div>

          <div class="form-grid">
            <label class="field">
              <span>Engine</span>
              <select
                class="input"
                ref={bindSelectValue(engine, props.presets)}
                onChange={(e) => applyPresetDefaults((e.target as HTMLSelectElement).value as DbEngine)}
              >
                <For<DbPreset> each={props.presets} by={(p) => p.engine}>
                  {(p) => <option value={p.engine}>{p.name}</option>}
                </For>
              </select>
            </label>
            <label class="field">
              <span>Version</span>
              <select
                class="input"
                ref={bindSelectValue(version, () => activePreset()?.versions || [])}
                onChange={(e) => version.set((e.target as HTMLSelectElement).value)}
              >
                <For<string> each={() => activePreset()?.versions || []} by={(v) => v}>
                  {(v) => <option value={v}>{v}</option>}
                </For>
              </select>
            </label>
            <label class="field">
              <span>Database ID</span>
              <input
                class="input mono"
                placeholder="orders-pg"
                required
                value={id}
                onInput={(e) => id.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Display Name</span>
              <input
                class="input"
                placeholder="Orders Primary"
                value={name}
                onInput={(e) => name.set((e.target as HTMLInputElement).value)}
              />
            </label>

            <Show when={() => engine() !== "valkey"}>
              {() => (
                <>
                  <label class="field">
                    <span>Username</span>
                    <input
                      class="input mono"
                      value={username}
                      onInput={(e) => username.set((e.target as HTMLInputElement).value)}
                    />
                  </label>
                  <label class="field">
                    <span>Initial Database</span>
                    <input
                      class="input mono"
                      value={database}
                      onInput={(e) => database.set((e.target as HTMLInputElement).value)}
                    />
                  </label>
                </>
              )}
            </Show>

            <label class="field">
              <span>Bind Address</span>
              <input
                class="input mono"
                placeholder="127.0.0.1"
                value={hostBind}
                onInput={(e) => hostBind.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Port (blank = auto)</span>
              <input
                class="input mono"
                type="number"
                min="1024"
                max="65535"
                placeholder={() => String(activePreset()?.default_port || 5432)}
                value={port}
                onInput={(e) => port.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>vCPUs</span>
              <input
                class="input mono"
                type="number"
                min="1"
                max="64"
                value={cpus}
                onInput={(e) => cpus.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Memory (MiB)</span>
              <input
                class="input mono"
                type="number"
                min="128"
                step="128"
                value={memMib}
                onInput={(e) => memMib.set((e.target as HTMLInputElement).value)}
              />
            </label>
          </div>

          <Show when={() => props.zfsParents().length > 0}>
            {() => (
              <label class="field">
                <span>Storage Dataset (optional ZFS CoW branching)</span>
                <select
                  class="input mono"
                  ref={bindSelectValue(zfsParent, props.zfsParents)}
                  onChange={(e) => zfsParent.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="">Local directory (reflink copy on branch)</option>
                  <For<ZfsParentOption> each={props.zfsParents} by={(z) => z.name}>
                    {(z) => (
                      <option value={z.name}>
                        {z.name} ({fmtBytes(z.avail_bytes)} free)
                      </option>
                    )}
                  </For>
                </select>
              </label>
            )}
          </Show>

          <div class="row" style="gap: 16px; flex-wrap: wrap">
            <label class="row" style="gap: 6px; cursor: pointer">
              <input
                type="checkbox"
                checked={tlsEnabled}
                onChange={(e) => tlsEnabled.set((e.target as HTMLInputElement).checked)}
              />
              <span>Enable Cluster PKI TLS</span>
            </label>
            <label class="row" style="gap: 6px; cursor: pointer">
              <input
                type="checkbox"
                checked={autostart}
                onChange={(e) => autostart.set((e.target as HTMLInputElement).checked)}
              />
              <span>Start on boot</span>
            </label>
            <label class="row" style="gap: 6px; cursor: pointer">
              <input
                type="checkbox"
                checked={autoStartNow}
                onChange={(e) => autoStartNow.set((e.target as HTMLInputElement).checked)}
              />
              <span>Start immediately</span>
            </label>
          </div>

          <div class="dialog-foot">
            <button type="button" class="btn btn-sm" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary btn-sm" disabled={submitting}>
              {() => (submitting() ? "Creating…" : "Create Database")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

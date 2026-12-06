import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { KeyRound, Plus, Save, Search } from "lucide-react";
import {
  gamesApi,
  type DiscoveredEnvVar,
  type GamePreset,
  type GameServerView
} from "../../apiGames";
import { canOperate } from "../../store";

export function GameSettingsTab(props: {
  server: () => GameServerView;
  preset: () => GamePreset | null;
  discoveredEnv: () => DiscoveredEnvVar[];
  detectedLaunchers: () => string[];
  satisfactoryUnclaimed: () => boolean | null;
  onSaved: () => Promise<void>;
}) {
  const editName = signal("");
  const editCpus = signal("4");
  const editMemGb = signal("8");
  const editAutostart = signal(true);
  const editCmd = signal("");
  const editBranch = signal("");
  const editEnv = signal<Record<string, string>>({});
  const newEnvKey = signal("");
  const newEnvVal = signal("");
  const envFilter = signal("");
  const saving = signal(false);
  const syncedKey = signal("");

  // Satisfactory 1.0 Claim / Admin Password
  const claimAdminPw = signal("");
  const claimClientPw = signal("");
  const claiming = signal(false);

  function syncFromServer() {
    const s = props.server();
    const key = JSON.stringify({
      id: s.id,
      name: s.name,
      cpus: s.cpus,
      mem: s.mem_mib,
      auto: s.autostart,
      cmd: s.startup_cmd,
      br: s.steam_branch,
      env: s.env
    });
    if (syncedKey() === key) return;
    syncedKey.set(key);
    editName.set(s.name);
    editCpus.set(String(s.cpus));
    editMemGb.set(String(Math.max(1, Math.round(s.mem_mib / 1024))));
    editAutostart.set(s.autostart);
    editCmd.set(s.startup_cmd || "");
    editBranch.set(s.steam_branch || "");
    editEnv.set({ ...s.env });
  }

  const unusedDiscovered = computed<DiscoveredEnvVar[]>(() => {
    const active = editEnv();
    const q = envFilter().trim().toLowerCase();
    return props
      .discoveredEnv()
      .filter((d) => !(d.key in active))
      .filter(
        (d) =>
          !q ||
          d.key.toLowerCase().includes(q) ||
          d.default_value.toLowerCase().includes(q)
      );
  });

  function enableDiscovered(d: DiscoveredEnvVar) {
    editEnv.set({ ...editEnv(), [d.key]: d.default_value });
  }

  function addEnvRow() {
    const k = newEnvKey().trim();
    if (!k) return;
    editEnv.set({ ...editEnv(), [k]: newEnvVal() });
    newEnvKey.set("");
    newEnvVal.set("");
  }

  async function handleSave(e: Event) {
    e.preventDefault();
    const s = props.server();
    saving.set(true);
    try {
      await gamesApi.update(s.id, {
        name: editName().trim() || s.id,
        cpus: Math.max(1, Number(editCpus()) || 2),
        mem_mib: Math.max(512, Math.round((Number(editMemGb()) || 4) * 1024)),
        autostart: editAutostart(),
        startup_cmd: editCmd().trim(),
        steam_branch: editBranch().trim(),
        env: editEnv()
      });
      syncedKey.set("");
      await props.onSaved();
      toast.success("Saved settings — restart server to apply environment or resource changes");
    } catch (err: any) {
      toast.error(err?.message || "Failed to save settings");
    } finally {
      saving.set(false);
    }
  }

  async function handleClaimSatisfactory(e: Event) {
    e.preventDefault();
    if (claimAdminPw().length < 4) {
      toast.error("Admin password must be at least 4 characters");
      return;
    }
    claiming.set(true);
    try {
      const res = await gamesApi.satisfactoryClaim(props.server().id, {
        server_name: editName().trim() || props.server().name,
        admin_password: claimAdminPw(),
        client_password: claimClientPw() || undefined
      });
      claimAdminPw.set("");
      claimClientPw.set("");
      toast.success(res.message);
      await props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Failed to claim Satisfactory server");
    } finally {
      claiming.set(false);
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <span style="display: none">
        {() => {
          syncFromServer();
          return "";
        }}
      </span>

      <section class="panel">
        <div class="kv-grid">
          <div class="kv-item">
            <span class="kv-key">OCI Image</span>
            <span class="kv-val mono">{() => props.server().oci_image}</span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Data Directory</span>
            <span class="kv-val mono">{() => props.server().data_dir}</span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Exposed Ports</span>
            <span class="kv-val">
              <div class="row" style="gap: 6px; flex-wrap: wrap">
                {() =>
                  props.server().ports.map((p) => (
                    <span class="badge badge-muted mono">{`${p.port}/${p.protocol}`}</span>
                  ))
                }
              </div>
            </span>
          </div>
        </div>
      </section>

      {/* Satisfactory 1.0 In-Game Management Password / Claim API */}
      <Show when={() => props.server().preset_id === "satisfactory" && canOperate()}>
        {() => (
          <section class="panel">
            <div class="panel-header">
              <div class="row" style="gap: 8px">
                <KeyRound size={15} color="#b4a7e8" />
                <div>
                  <div class="panel-title">Satisfactory In-Game Management Password</div>
                  <div class="panel-sub">
                    {() =>
                      props.server().state !== "running"
                        ? "Start the server to claim it and set the in-game Admin Password via Satisfactory's HTTPS API."
                        : props.satisfactoryUnclaimed() === true
                          ? "Server is unclaimed — set the in-game Admin Password now without launching the client."
                          : props.satisfactoryUnclaimed() === false
                            ? "Server is already claimed. Manage saves, sessions, or password changes from the in-game Server Manager."
                            : "Satisfactory is still booting or initializing its HTTPS API on port 7777."
                    }
                  </div>
                </div>
              </div>
              <Show when={() => props.satisfactoryUnclaimed() !== null}>
                {() => (
                  <span
                    class={() =>
                      props.satisfactoryUnclaimed() ? "badge badge-peach" : "badge badge-sage"
                    }
                  >
                    {() => (props.satisfactoryUnclaimed() ? "Unclaimed" : "Claimed")}
                  </span>
                )}
              </Show>
            </div>

            <Show when={() => props.server().state === "running" && props.satisfactoryUnclaimed() !== false}>
              {() => (
                <form class="dialog-form" onSubmit={(e: Event) => void handleClaimSatisfactory(e)}>
                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">Admin / Management Password</label>
                      <input
                        class="input"
                        type="password"
                        placeholder="Required for in-game Server Manager"
                        value={claimAdminPw}
                        onInput={(e: Event) =>
                          claimAdminPw.set((e.target as HTMLInputElement).value)
                        }
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Player Join Password (optional)</label>
                      <input
                        class="input"
                        type="password"
                        placeholder="Leave blank for open join"
                        value={claimClientPw}
                        onInput={(e: Event) =>
                          claimClientPw.set((e.target as HTMLInputElement).value)
                        }
                      />
                    </div>
                  </div>
                  <div class="row" style="justify-content: flex-end">
                    <button type="submit" class="btn btn-primary btn-sm" disabled={claiming}>
                      {() => (claiming() ? "Claiming…" : "Claim Server & Set Password")}
                    </button>
                  </div>
                </form>
              )}
            </Show>
          </section>
        )}
      </Show>

      {/* Main Server Configuration & Environment */}
      <section class="panel">
        <form class="dialog-form" onSubmit={(e: Event) => void handleSave(e)}>
          <div class="panel-header">
            <div>
              <div class="panel-title">Server Configuration &amp; Resources</div>
              <div class="panel-sub">
                Written to server.env and the systemd unit. Restart to apply changes.
              </div>
            </div>
            <Show when={canOperate}>
              {() => (
                <button type="submit" class="btn btn-primary btn-sm" disabled={saving}>
                  <Save size={12} />
                  <span>{() => (saving() ? "Saving…" : "Save Changes")}</span>
                </button>
              )}
            </Show>
          </div>

          <div class="field-row">
            <div class="field">
              <label class="field-label">Display Name</label>
              <input
                class="input"
                value={editName}
                onInput={(e: Event) => editName.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">CPU Limit (vCPUs)</label>
              <input
                class="input mono"
                type="number"
                min={1}
                value={editCpus}
                onInput={(e: Event) => editCpus.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Memory Limit (GiB)</label>
              <input
                class="input mono"
                type="number"
                min={1}
                value={editMemGb}
                onInput={(e: Event) => editMemGb.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>

          <Show when={() => props.server().preset_id === "custom"}>
            {() => (
              <div style="display: flex; flex-direction: column; gap: 10px">
                <div class="field-row">
                  <div class="field">
                    <label class="field-label">Startup Command</label>
                    <input
                      class="input mono"
                      value={editCmd}
                      onInput={(e: Event) => editCmd.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                  <div class="field" style="max-width: 220px">
                    <label class="field-label">Steam Branch</label>
                    <input
                      class="input mono"
                      value={editBranch}
                      onInput={(e: Event) => editBranch.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                </div>
                <Show when={() => props.detectedLaunchers().length > 0}>
                  {() => (
                    <div class="row" style="gap: 6px; flex-wrap: wrap">
                      <span class="panel-sub">Detected launchers in /server:</span>
                      <For<string> each={props.detectedLaunchers} by={(x) => x}>
                        {(cmd) => (
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm mono"
                            onClick={() => editCmd.set(cmd)}
                          >
                            {cmd}
                          </button>
                        )}
                      </For>
                    </div>
                  )}
                </Show>
              </div>
            )}
          </Show>

          <div style="display: flex; flex-direction: column; gap: 10px; padding-top: 8px; border-top: 1px solid var(--border)">
            <div class="field-label">Active Environment Variables</div>
            <div class="form-grid">
              <For<[string, string]> each={() => Object.entries(editEnv())} by={([k]) => k}>
                {([k]) => {
                  const meta = props.preset()?.env_fields.find((f) => f.key === k);
                  const disc = props.discoveredEnv().find((d) => d.key === k);
                  const isSecret = Boolean(meta?.secret || disc?.secret);
                  return (
                    <div class="field">
                      <label class="field-label">{meta ? meta.label : k}</label>
                      <input
                        class={isSecret ? "input" : "input mono"}
                        type={isSecret ? "password" : "text"}
                        value={() => editEnv()[k] ?? ""}
                        onInput={(e: Event) => {
                          const next = { ...editEnv() };
                          next[k] = (e.target as HTMLInputElement).value;
                          editEnv.set(next);
                        }}
                      />
                    </div>
                  );
                }}
              </For>
            </div>
            <div class="row" style="gap: 8px">
              <input
                class="input mono"
                style="width: 200px"
                placeholder="ENV_KEY"
                value={newEnvKey}
                onInput={(e: Event) => newEnvKey.set((e.target as HTMLInputElement).value)}
              />
              <input
                class="input mono"
                style="flex: 1"
                placeholder="Value"
                value={newEnvVal}
                onInput={(e: Event) => newEnvVal.set((e.target as HTMLInputElement).value)}
              />
              <button type="button" class="btn btn-sm" onClick={addEnvRow}>
                <Plus size={12} />
                <span>Add Env</span>
              </button>
            </div>
          </div>

          {/* Auto-Discovered OCI Image ENV Vars */}
          <Show when={() => props.discoveredEnv().length > 0}>
            {() => (
              <div style="display: flex; flex-direction: column; gap: 10px; padding-top: 10px; border-top: 1px solid var(--border)">
                <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
                  <div>
                    <div class="field-label">Auto-Discovered Image Options</div>
                    <div class="panel-sub">
                      Read directly from the pulled OCI image config. Click any option to override
                      its default value.
                    </div>
                  </div>
                  <div class="row" style="position: relative">
                    <Search
                      size={12}
                      color="#848494"
                      style="position: absolute; left: 9px; pointer-events: none"
                    />
                    <input
                      class="input"
                      style="width: 190px; padding-left: 28px"
                      placeholder="Filter image options…"
                      value={envFilter}
                      onInput={(e: Event) =>
                        envFilter.set((e.target as HTMLInputElement).value)
                      }
                    />
                  </div>
                </div>
                <div class="row" style="gap: 6px; flex-wrap: wrap">
                  <For<DiscoveredEnvVar>
                    each={unusedDiscovered}
                    by={(d) => `${d.key}:${d.default_value}`}
                    fallback={
                      <span class="panel-sub">
                        All discovered image options are already active above (or filtered out).
                      </span>
                    }
                  >
                    {(d) => (
                      <button
                        type="button"
                        class="btn btn-sm mono"
                        title={`Default: ${d.default_value || "(empty)"}`}
                        onClick={() => enableDiscovered(d)}
                      >
                        <Plus size={11} />
                        <span>{d.key}</span>
                        {d.default_value && !d.secret ? (
                          <span class="panel-sub">{`=${d.default_value}`}</span>
                        ) : null}
                      </button>
                    )}
                  </For>
                </div>
              </div>
            )}
          </Show>

          <label class="row" style="gap: 7px; cursor: pointer; font-size: 13px">
            <input
              type="checkbox"
              checked={editAutostart}
              onChange={(e: Event) => editAutostart.set((e.target as HTMLInputElement).checked)}
            />
            <span>Auto-start on host boot</span>
          </label>
        </form>
      </section>
    </div>
  );
}

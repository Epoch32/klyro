import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Search } from "lucide-react";
import { gamesApi, type GameEnvField, type GamePreset, type SteamAppLookup } from "../../api/games";
import { Modal } from "../../components/Modal";
import { bindSelectValue } from "../../utils/selectSync";
import { taskDrawerOpen } from "../../store";

function slugify(input: string): string {
  return input
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 36);
}

export function CreateGameModal(props: {
  open: () => boolean;
  preset: () => GamePreset | null; // null => Custom SteamCMD AppID
  onClose: () => void;
  onCreated: (serverId: string) => void;
}) {
  const serverId = signal("");
  const serverName = signal("");
  const cpus = signal("4");
  const memGb = signal("8");
  const envMap = signal<Record<string, string>>({});
  const autostart = signal(true);
  const startNow = signal(true);
  const busy = signal(false);

  // Custom SteamCMD fields
  const customAppId = signal("");
  const customGameName = signal("");
  const customParentAppId = signal("");
  const customOciImage = signal("");
  const customPort = signal("27015");
  const customProto = signal("udp");
  const customBranch = signal("");
  const customCmd = signal("");
  const customLookup = signal<SteamAppLookup | null>(null);
  const lookingUp = signal(false);

  const syncedKey = signal("");

  function syncDefaults() {
    if (!props.open()) {
      if (syncedKey() !== "") syncedKey.set("");
      return;
    }
    const p = props.preset();
    const key = p ? `preset:${p.id}` : "custom";
    if (syncedKey() === key) return;
    syncedKey.set(key);

    if (p) {
      serverId.set(`${p.id}-1`);
      serverName.set(`${p.name} Server`);
      cpus.set(String(p.recommended_cpus));
      memGb.set(String(Math.max(1, Math.round(p.recommended_mem_mib / 1024))));
      const nextEnv: Record<string, string> = {};
      for (const f of p.env_fields) nextEnv[f.key] = f.default_value;
      envMap.set(nextEnv);
    } else {
      serverId.set("steam-server-1");
      serverName.set("Custom Steam Server");
      cpus.set("2");
      memGb.set("4");
      envMap.set({});
      customAppId.set("");
      customGameName.set("");
      customParentAppId.set("");
      customOciImage.set("");
      customPort.set("27015");
      customProto.set("udp");
      customBranch.set("");
      customCmd.set("");
      customLookup.set(null);
    }
    autostart.set(true);
    startNow.set(true);
  }

  async function handleSteamLookup() {
    const idNum = Number(customAppId().trim());
    if (!Number.isFinite(idNum) || idNum <= 0) {
      toast.error("Enter a valid numeric Steam Dedicated Server AppID");
      return;
    }
    lookingUp.set(true);
    try {
      const info = await gamesApi.steamLookup(idNum);
      customLookup.set(info);
      customGameName.set(info.name);
      customParentAppId.set(String(info.parent_appid));
      if (info.suggested_launch && !customCmd().trim()) {
        customCmd.set(info.suggested_launch);
      }
      if (info.branches.length > 0 && !customBranch().trim()) {
        customBranch.set(info.branches[0] === "public" ? "" : info.branches[0]);
      }
      if (!serverName().trim() || serverName() === "Custom Steam Server") {
        serverName.set(info.name.replace(/Dedicated Server/i, "").trim() || info.name);
      }
      if (!serverId().trim() || serverId() === "steam-server-1") {
        const s = slugify(info.name.replace(/Dedicated Server/i, ""));
        if (s.length >= 2) serverId.set(`${s}-1`);
      }
      toast.success(`Resolved Steam App: ${info.name}`);
    } catch (err: any) {
      toast.error(err?.message || "Steam AppID lookup failed");
    } finally {
      lookingUp.set(false);
    }
  }

  async function handleSubmit(e: Event) {
    e.preventDefault();
    const p = props.preset();
    const id = slugify(serverId());
    if (id.length < 2) {
      toast.error("Server ID must be at least 2 alphanumeric characters");
      return;
    }
    if (!p && (!customAppId().trim() || Number(customAppId()) <= 0)) {
      toast.error("Enter a valid Steam Dedicated Server AppID");
      return;
    }

    busy.set(true);
    try {
      const memMib = Math.max(512, Math.round((Number(memGb()) || 4) * 1024));
      const cpuNum = Math.max(1, Math.round(Number(cpus()) || 2));
      const res = await gamesApi.create({
        id,
        name: serverName().trim() || id,
        preset_id: p ? p.id : "custom",
        game_name: p ? p.name : customGameName().trim() || `Steam App ${customAppId().trim()}`,
        game_appid: p
          ? p.game_appid
          : Number(customParentAppId().trim()) || Number(customAppId().trim()),
        server_appid: p ? p.server_appid : Number(customAppId().trim()),
        oci_image: p ? undefined : customOciImage().trim() || undefined,
        cpus: cpuNum,
        mem_mib: memMib,
        ports: p
          ? p.ports
          : [
              {
                port: Math.max(1, Number(customPort()) || 27015),
                protocol: customProto(),
                label: "Game & Query",
                is_query: true
              }
            ],
        env: envMap(),
        startup_cmd: p ? "" : customCmd().trim(),
        steam_branch: p ? "" : customBranch().trim(),
        autostart: autostart(),
        auto_start_now: startNow()
      });
      toast.success(`Deploying ${res.server.name} — streaming OCI image pull in Activity`);
      taskDrawerOpen.set(true);
      props.onClose();
      props.onCreated(res.server.id);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create game server");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal open={props.open} onOpenChange={(v) => !v && props.onClose()} size="wide">
      {() => {
        syncDefaults();
        const p = props.preset();
        const headerImg = () =>
          p ? p.artwork.header_url : customLookup()?.artwork.header_url || "";
        return (
          <>
            <Show when={() => Boolean(headerImg())}>
              {() => (
                <div class="game-modal-banner">
                  <img
                    src={headerImg}
                    alt={() => props.preset()?.name || customGameName() || "Game"}
                  />
                  <div class="game-modal-banner-scrim" />
                  <div class="game-modal-banner-title">
                    <div class="panel-title">
                      {() =>
                        props.preset()
                          ? `Deploy ${props.preset()!.name}`
                          : customGameName() || "Custom Steam Server"
                      }
                    </div>
                    <div class="panel-sub mono">
                      {() =>
                        props.preset()
                          ? `Steam AppID ${props.preset()!.server_appid}`
                          : `Steam AppID ${customAppId() || "—"}`
                      }
                    </div>
                  </div>
                </div>
              )}
            </Show>

            <Show when={() => !headerImg()}>
              {() => (
                <div class="panel-title">Deploy Custom SteamCMD Dedicated Server</div>
              )}
            </Show>

            <form class="dialog-form" onSubmit={(e: Event) => void handleSubmit(e)}>
              <Show when={() => !p}>
                {() => (
                  <>
                    <div class="field-row" style="align-items: flex-end">
                      <div class="field">
                        <label class="field-label">Steam Dedicated Server AppID</label>
                        <input
                          class="input mono"
                          placeholder="e.g. 380870 (Project Zomboid) or 730 (CS2)"
                          value={customAppId}
                          onInput={(e: Event) =>
                            customAppId.set((e.target as HTMLInputElement).value)
                          }
                        />
                      </div>
                      <button
                        type="button"
                        class="btn btn-sm"
                        disabled={lookingUp}
                        onClick={() => void handleSteamLookup()}
                      >
                        <Search size={12} />
                        <span>{() => (lookingUp() ? "Looking up…" : "Lookup Steam App")}</span>
                      </button>
                    </div>

                    <Show when={() => customLookup() !== null}>
                      {() => (
                        <div style="display: flex; flex-direction: column; gap: 6px; padding: 10px 12px; border-radius: 10px; border: 1px solid var(--border); background: var(--bg)">
                          <div class="row" style="gap: 6px; flex-wrap: wrap">
                            <span
                              class={() =>
                                customLookup()!.windows_only
                                  ? "badge badge-peach"
                                  : "badge badge-sage"
                              }
                            >
                              {() =>
                                customLookup()!.windows_only ? "Windows-Only (Needs Wine Image)" : "Linux Supported"
                              }
                            </span>
                            <Show when={() => customLookup()!.branches.length > 0}>
                              {() => (
                                <span class="badge badge-muted mono">
                                  {() => `${customLookup()!.branches.length} branches`}
                                </span>
                              )}
                            </Show>
                          </div>
                          <Show when={() => Boolean(customLookup()!.description)}>
                            {() => (
                              <div class="panel-sub">{() => customLookup()!.description}</div>
                            )}
                          </Show>
                        </div>
                      )}
                    </Show>
                  </>
                )}
              </Show>

              <div class="field-row">
                <div class="field">
                  <label class="field-label">Display Name</label>
                  <input
                    class="input"
                    value={serverName}
                    onInput={(e: Event) => serverName.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Server ID</label>
                  <input
                    class="input mono"
                    value={serverId}
                    onInput={(e: Event) => serverId.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              </div>

              <div class="field-row">
                <div class="field">
                  <label class="field-label">CPU Limit (vCPUs)</label>
                  <input
                    class="input mono"
                    type="number"
                    min={1}
                    max={64}
                    value={cpus}
                    onInput={(e: Event) => cpus.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Memory Limit (GiB)</label>
                  <input
                    class="input mono"
                    type="number"
                    min={1}
                    max={256}
                    value={memGb}
                    onInput={(e: Event) => memGb.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              </div>

              <Show when={() => !p}>
                {() => (
                  <>
                    <div class="field-row">
                      <div class="field">
                        <label class="field-label">Primary Port</label>
                        <input
                          class="input mono"
                          type="number"
                          value={customPort}
                          onInput={(e: Event) =>
                            customPort.set((e.target as HTMLInputElement).value)
                          }
                        />
                      </div>
                      <div class="field">
                        <label class="field-label">Protocol</label>
                        <select
                          class="input"
                          value={customProto}
                          onChange={(e: Event) =>
                            customProto.set((e.target as HTMLSelectElement).value)
                          }
                        >
                          <option value="udp">UDP</option>
                          <option value="tcp">TCP</option>
                          <option value="both">TCP + UDP</option>
                        </select>
                      </div>
                      <div class="field">
                        <label class="field-label">Steam Branch</label>
                        <Show
                          when={() => (customLookup()?.branches.length ?? 0) > 0}
                          fallback={
                            <input
                              class="input mono"
                              placeholder="public"
                              value={customBranch}
                              onInput={(e: Event) =>
                                customBranch.set((e.target as HTMLInputElement).value)
                              }
                            />
                          }
                        >
                          {() => (
                            <select
                              class="input mono"
                              ref={bindSelectValue(
                                () => customBranch() || "public",
                                () => customLookup()?.branches
                              )}
                              value={() => customBranch() || "public"}
                              onChange={(e: Event) => {
                                const v = (e.target as HTMLSelectElement).value;
                                customBranch.set(v === "public" ? "" : v);
                              }}
                            >
                              <For<string> each={() => customLookup()?.branches ?? []} by={(b) => b}>
                                {(b) => <option value={b}>{b}</option>}
                              </For>
                            </select>
                          )}
                        </Show>
                      </div>
                    </div>
                    <div class="field-row">
                      <div class="field">
                        <label class="field-label">Launch Command (inside /server)</label>
                        <input
                          class="input mono"
                          placeholder="./start-server.sh"
                          value={customCmd}
                          onInput={(e: Event) => customCmd.set((e.target as HTMLInputElement).value)}
                        />
                      </div>
                      <div class="field">
                        <label class="field-label">OCI Image Override (optional)</label>
                        <input
                          class="input mono"
                          placeholder="docker.io/cm2network/steamcmd:root"
                          value={customOciImage}
                          onInput={(e: Event) =>
                            customOciImage.set((e.target as HTMLInputElement).value)
                          }
                        />
                      </div>
                    </div>
                  </>
                )}
              </Show>

              <Show when={() => Boolean(p && p.env_fields.length > 0)}>
                {() => (
                  <div class="form-grid" style="padding-top: 8px; border-top: 1px solid var(--border)">
                    <For<GameEnvField> each={() => p?.env_fields ?? []} by={(f) => f.key}>
                      {(f) => (
                        <div class="field">
                          <label class="field-label">{f.label}</label>
                          <input
                            class={f.secret ? "input" : "input mono"}
                            type={f.secret ? "password" : "text"}
                            placeholder={f.placeholder}
                            value={() => envMap()[f.key] ?? ""}
                            onInput={(e: Event) => {
                              const next = { ...envMap() };
                              next[f.key] = (e.target as HTMLInputElement).value;
                              envMap.set(next);
                            }}
                          />
                        </div>
                      )}
                    </For>
                  </div>
                )}
              </Show>

              <div class="row" style="gap: 18px; padding-top: 4px">
                <label class="row" style="gap: 7px; cursor: pointer; font-size: 13px">
                  <input
                    type="checkbox"
                    checked={startNow}
                    onChange={(e: Event) =>
                      startNow.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>Start immediately after image pull</span>
                </label>
                <label class="row" style="gap: 7px; cursor: pointer; font-size: 13px">
                  <input
                    type="checkbox"
                    checked={autostart}
                    onChange={(e: Event) =>
                      autostart.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>Auto-start on host boot</span>
                </label>
              </div>

              <div class="dialog-actions">
                <button type="button" class="btn" onClick={props.onClose}>
                  Cancel
                </button>
                <button type="submit" class="btn btn-primary" disabled={busy}>
                  {() => (busy() ? "Deploying…" : "Deploy Game Server")}
                </button>
              </div>
            </form>
          </>
        );
      }}
    </Modal>
  );
}

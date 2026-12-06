import { For, onCleanup, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  Download,
  Gamepad2,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Square,
  Users
} from "lucide-react";
import { gamesApi, type GamePreset, type GameServerView } from "../apiGames";
import { CopyChip } from "../components/CopyChip";
import { canOperate, host, installHostComponent, isAdmin, taskDrawerOpen } from "../store";
import { CreateGameModal } from "./games/CreateGameModal";

function fmtSteamBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const gib = 1024 * 1024 * 1024;
  const mib = 1024 * 1024;
  if (bytes >= gib) return `${(bytes / gib).toFixed(2)} GiB`;
  if (bytes >= mib) return `${(bytes / mib).toFixed(1)} MiB`;
  return `${Math.round(bytes / 1024)} KiB`;
}

export function GamesPage() {
  const navigate = useNavigate();
  const presets = signal<GamePreset[]>([]);
  const servers = signal<GameServerView[]>([]);
  const containerdReady = signal(true);
  const loading = signal(true);
  const busyId = signal<string | null>(null);

  const modalOpen = signal(false);
  const selectedPreset = signal<GamePreset | null>(null);

  async function refresh() {
    loading.set(true);
    try {
      const [cat, list] = await Promise.all([gamesApi.catalog(), gamesApi.list()]);
      presets.set(cat.presets);
      servers.set(list.servers);
      containerdReady.set(cat.containerd_installed && list.containerd_installed);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load game servers");
    } finally {
      loading.set(false);
    }
  }

  async function quickAction(s: GameServerView, action: "start" | "stop" | "restart") {
    busyId.set(s.id);
    try {
      const res = await gamesApi.action(s.id, action);
      toast.success(res.message);
      if (res.task_id) taskDrawerOpen.set(true);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || `Failed to ${action} ${s.name}`);
    } finally {
      busyId.set(null);
    }
  }

  function openDeploy(preset: GamePreset | null) {
    selectedPreset.set(preset);
    modalOpen.set(true);
  }

  const hostAddr = () => window.location.hostname || host()?.hostname || "localhost";

  void refresh();

  const poll = setInterval(() => {
    if (servers().some((s) => s.steam_progress !== null)) {
      void gamesApi
        .list()
        .then((list) => servers.set(list.servers))
        .catch(() => {});
    }
  }, 3000);
  onCleanup(() => clearInterval(poll));

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Game Servers</h1>
          <p class="page-subtitle">
            Dedicated SteamCMD multiplayer servers running in isolated OCI containers with live
            logs, console access, and config editing.
          </p>
        </div>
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
                onClick={() => openDeploy(null)}
              >
                <Plus size={12} />
                <span>Custom Steam AppID</span>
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
                <div class="panel-title">containerd Required for OCI Game Servers</div>
                <div class="panel-sub">
                  Install containerd so Klyro can pull and run isolated SteamCMD game server
                  containers.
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

      {/* Deployed Game Servers */}
      <Show when={() => servers().length > 0}>
        {() => (
          <section style="display: flex; flex-direction: column; gap: 12px">
            <div class="panel-title">Your Servers</div>
            <div class="game-grid">
              <For<GameServerView>
                each={servers}
                by={(s) =>
                  `${s.id}:${s.state}:${s.name}:${s.a2s?.players ?? -1}:${s.primary_port ?? 0}:${s.steam_progress ? `${s.steam_progress.phase}:${s.steam_progress.percent.toFixed(1)}:${s.steam_progress.bytes_done}` : ""}`
                }
              >
                {(s) => {
                  const running = s.state === "running";
                  const addr = s.primary_port ? `${hostAddr()}:${s.primary_port}` : hostAddr();
                  return (
                    <article class="game-card">
                      <Link href={`/games/${encodeURIComponent(s.id)}`} class="game-card-art">
                        {s.artwork.header_url ? (
                          <img src={s.artwork.header_url} alt={s.game_name} loading="lazy" />
                        ) : (
                          <div class="game-card-art-fallback">
                            <Gamepad2 size={34} color="#b4a7e8" />
                          </div>
                        )}
                      </Link>

                      <div class="game-card-body">
                        <div class="row" style="justify-content: space-between; align-items: flex-start; gap: 8px">
                          <div>
                            <Link
                              href={`/games/${encodeURIComponent(s.id)}`}
                              style="color: var(--text); text-decoration: none; font-weight: 700; font-size: 15px"
                            >
                              {s.name}
                            </Link>
                            <div class="panel-sub">{s.game_name}</div>
                          </div>
                          <div class="row" style="gap: 6px">
                            <span
                              class={
                                running
                                  ? "badge badge-sage"
                                  : s.state === "failed"
                                    ? "badge badge-rose"
                                    : "badge badge-peach"
                              }
                            >
                              <span
                                class={
                                  running
                                    ? "dot dot-sage pulse"
                                    : s.state === "failed"
                                      ? "dot dot-rose"
                                      : "dot dot-peach"
                                }
                              />
                              <span>{s.state}</span>
                            </span>
                            {s.a2s?.reachable ? (
                              <span class="badge badge-accent mono">
                                <Users size={11} />
                                <span>{`${s.a2s.players}/${s.a2s.max_players}`}</span>
                              </span>
                            ) : null}
                          </div>
                        </div>

                        {s.steam_progress ? (
                          <div style="display: flex; flex-direction: column; gap: 5px">
                            <div class="row" style="justify-content: space-between; font-size: 12px">
                              <span style="font-weight: 700; color: var(--accent)">
                                {`${s.steam_progress.phase} ${s.steam_progress.percent.toFixed(1)}%`}
                              </span>
                              <span class="mono panel-sub">
                                {s.steam_progress.bytes_total > 0
                                  ? `${fmtSteamBytes(s.steam_progress.bytes_done)} / ${fmtSteamBytes(s.steam_progress.bytes_total)}`
                                  : ""}
                              </span>
                            </div>
                            <div class="meter">
                              <div
                                class="meter-fill accent"
                                style={`width: ${Math.max(1, Math.min(100, s.steam_progress.percent))}%`}
                              />
                            </div>
                          </div>
                        ) : null}

                        <div class="row" style="justify-content: space-between; gap: 8px; flex-wrap: wrap">
                          <CopyChip value={addr} />
                          <span class="panel-sub mono">
                            {`${s.cpus} vCPU / ${Math.round(s.mem_mib / 1024)} GiB`}
                          </span>
                        </div>

                        <div class="row" style="justify-content: space-between; gap: 6px; padding-top: 8px; border-top: 1px solid var(--border)">
                          <Link
                            href={`/games/${encodeURIComponent(s.id)}`}
                            class="btn btn-sm"
                          >
                            Manage
                          </Link>
                          <Show when={canOperate}>
                            {() => (
                              <div class="row" style="gap: 4px">
                                {running ? (
                                  <>
                                    <button
                                      type="button"
                                      class="btn btn-ghost btn-icon"
                                      title="Restart"
                                      disabled={() => busyId() === s.id}
                                      onClick={() => void quickAction(s, "restart")}
                                    >
                                      <RotateCw size={13} />
                                    </button>
                                    <button
                                      type="button"
                                      class="btn btn-ghost btn-icon"
                                      title="Stop"
                                      disabled={() => busyId() === s.id}
                                      onClick={() => void quickAction(s, "stop")}
                                    >
                                      <Square size={13} />
                                    </button>
                                  </>
                                ) : (
                                  <button
                                    type="button"
                                    class="btn btn-primary btn-sm"
                                    disabled={() => busyId() === s.id}
                                    onClick={() => void quickAction(s, "start")}
                                  >
                                    <Play size={12} />
                                    <span>Start</span>
                                  </button>
                                )}
                              </div>
                            )}
                          </Show>
                        </div>
                      </div>
                    </article>
                  );
                }}
              </For>
            </div>
          </section>
        )}
      </Show>

      {/* Steam Dedicated Server Catalog */}
      <section style="display: flex; flex-direction: column; gap: 12px">
        <div>
          <div class="panel-title">Steam Dedicated Server Catalog</div>
          <div class="panel-sub">
            One-click OCI server presets with SteamCMD auto-updates and official Steam artwork.
          </div>
        </div>

        <div class="game-grid">
          <For<GamePreset> each={presets} by={(p) => p.id}>
            {(p) => (
              <article class="game-card">
                <div class="game-card-art">
                  <img src={p.artwork.header_url} alt={p.name} loading="lazy" />
                </div>
                <div class="game-card-body">
                  <div>
                    <div style="font-weight: 700; font-size: 15px">{p.name}</div>
                    <div class="panel-sub">{p.tagline}</div>
                  </div>
                  <div class="row" style="gap: 6px; flex-wrap: wrap">
                    {p.ports.map((port) => (
                      <span class="badge badge-muted mono">{`${port.port}/${port.protocol}`}</span>
                    ))}
                  </div>
                  <div
                    class="row"
                    style="justify-content: space-between; align-items: center; padding-top: 8px; border-top: 1px solid var(--border)"
                  >
                    <span class="panel-sub mono">
                      {`${p.recommended_cpus} vCPU / ${Math.round(p.recommended_mem_mib / 1024)} GiB`}
                    </span>
                    <Show when={canOperate}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-primary btn-sm"
                          onClick={() => openDeploy(p)}
                        >
                          <Plus size={12} />
                          <span>Deploy</span>
                        </button>
                      )}
                    </Show>
                  </div>
                </div>
              </article>
            )}
          </For>

          {/* Custom SteamCMD AppID Card */}
          <article class="game-card">
            <div class="game-card-art">
              <div class="game-card-art-fallback">
                <Gamepad2 size={36} color="#b4a7e8" />
                <span class="mono panel-sub">Any SteamCMD AppID</span>
              </div>
            </div>
            <div class="game-card-body">
              <div>
                <div style="font-weight: 700; font-size: 15px">Custom Steam Dedicated Server</div>
                <div class="panel-sub">
                  Run any SteamCMD dedicated server AppID with automatic Steam artwork lookup,
                  custom branch, and launch command.
                </div>
              </div>
              <div
                class="row"
                style="justify-content: flex-end; padding-top: 8px; border-top: 1px solid var(--border); margin-top: auto"
              >
                <Show when={canOperate}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-sm"
                      onClick={() => openDeploy(null)}
                    >
                      <Plus size={12} />
                      <span>Configure Custom</span>
                    </button>
                  )}
                </Show>
              </div>
            </div>
          </article>
        </div>
      </section>

      <CreateGameModal
        open={modalOpen}
        preset={selectedPreset}
        onClose={() => modalOpen.set(false)}
        onCreated={(id) => {
          void refresh();

  const poll = setInterval(() => {
    if (servers().some((s) => s.steam_progress !== null)) {
      void gamesApi
        .list()
        .then((list) => servers.set(list.servers))
        .catch(() => {});
    }
  }, 3000);
  onCleanup(() => clearInterval(poll));
          navigate(`/games/${encodeURIComponent(id)}`);
        }}
      />
    </>
  );
}

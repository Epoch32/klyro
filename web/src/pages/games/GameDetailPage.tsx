import { computed, effect, onCleanup, Show, signal } from "@epoch32/visage";
import { Link, useNavigate, useParams } from "@epoch32/visage/router";
import { Tabs, toast } from "@epoch32/visage/ui";
import {
  Download,
  Play,
  RefreshCw,
  RotateCw,
  ShieldCheck,
  Square,
  Trash2,
  Users
} from "lucide-react";
import {
  gamesApi,
  type DiscoveredEnvVar,
  type EditableFileEntry,
  type GamePreset,
  type GameServerView,
  type SteamProgress
} from "../../apiGames";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { WebTerminal } from "../../components/WebTerminal";
import { canOperate, gamesRev, host, taskDrawerOpen } from "../../store";
import { createUrlTab } from "../../utils/urlTab";
import { GameFilesTab } from "./GameFilesTab";
import { GameSettingsTab } from "./GameSettingsTab";

function fmtSteamBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const gib = 1024 * 1024 * 1024;
  const mib = 1024 * 1024;
  if (bytes >= gib) return `${(bytes / gib).toFixed(2)} GiB`;
  if (bytes >= mib) return `${(bytes / mib).toFixed(1)} MiB`;
  return `${Math.round(bytes / 1024)} KiB`;
}

export function GameDetailPage() {
  const params = useParams();
  const navigate = useNavigate();
  const id = decodeURIComponent(params().id || "");
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("settings", [
    "settings",
    "logs",
    "console",
    "files"
  ]);

  const server = signal<GameServerView | null>(null);
  const preset = signal<GamePreset | null>(null);
  const files = signal<EditableFileEntry[]>([]);
  const discoveredEnv = signal<DiscoveredEnvVar[]>([]);
  const detectedLaunchers = signal<string[]>([]);
  const satisUnclaimed = signal<boolean | null>(null);
  const steamProgress = signal<SteamProgress | null>(null);
  const logs = signal("");
  const loading = signal(true);
  const busy = signal(false);

  async function refresh() {
    try {
      const res = await gamesApi.get(id);
      server.set(res.server);
      preset.set(res.preset);
      files.set(res.files);
      discoveredEnv.set(res.discovered_env ?? []);
      detectedLaunchers.set(res.detected_launchers ?? []);
      satisUnclaimed.set(res.satisfactory_unclaimed ?? null);
      steamProgress.set(res.server.steam_progress ?? null);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load game server");
    } finally {
      loading.set(false);
    }
  }

  async function refreshLogs() {
    try {
      const wasDownloading = steamProgress() !== null;
      const res = await gamesApi.logs(id, 220);
      logs.set(res.logs || "");
      steamProgress.set(res.steam_progress ?? null);
      const stateChanged = Boolean(res.state && server() && res.state !== server()!.state);
      if ((wasDownloading && !res.steam_progress) || stateChanged) {
        void refresh();
      }
    } catch {
      /* ignore transient */
    }
  }

  async function runAction(action: "start" | "stop" | "restart" | "update" | "open_ports") {
    busy.set(true);
    try {
      const res = await gamesApi.action(id, action);
      toast.success(res.message);
      if (action === "update" || res.task_id) taskDrawerOpen.set(true);
      await refresh();
      await refreshLogs();
    } catch (err: any) {
      toast.error(err?.message || `Action '${action}' failed`);
    } finally {
      busy.set(false);
    }
  }

  async function handleDelete() {
    const s = server();
    if (!s) return;
    const ok = await askConfirm({
      title: `Delete '${s.name}'?`,
      description:
        "Stops and removes the container and systemd service. World saves on disk will also be purged.",
      confirmLabel: "Delete Server & Data",
      danger: true
    });
    if (!ok) return;
    try {
      await gamesApi.remove(id, true);
      toast.info(`Deleted game server '${s.name}'`);
      navigate("/games");
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete server");
    }
  }

  void refresh();
  void refreshLogs();

  let lastGamesRev = gamesRev();
  effect(() => {
    const rev = gamesRev();
    if (rev !== lastGamesRev) {
      lastGamesRev = rev;
      void refresh();
      void refreshLogs();
    }
  });

  const poll = setInterval(() => {
    if (activeTab() === "logs" || steamProgress() !== null || server()?.state === "running") {
      void refreshLogs();
    }
  }, 3000);
  onCleanup(() => clearInterval(poll));

  const hasServer = computed(() => server() !== null);
  const hasHero = computed(() => Boolean(server()?.artwork.hero_url));
  const hasLogo = computed(() => Boolean(server()?.artwork.logo_url));
  const hasA2s = computed(() => Boolean(server()?.a2s?.reachable));
  const hasSteamProgress = computed(() => steamProgress() !== null);

  const connectHost = () => {
    const h = window.location.hostname || host()?.hostname || "localhost";
    const port = server()?.primary_port;
    return port ? `${h}:${port}` : h;
  };

  return (
    <Show
      when={hasServer}
      fallback={
        <div class="panel">
          <div class="panel-title">{() => (loading() ? "Loading game server…" : "Server not found")}</div>
          <Link href="/games" class="btn btn-sm" style="align-self: flex-start">
            Back to Game Servers
          </Link>
        </div>
      }
    >
      {() => {
        const s = () => server()!;
        const running = computed(() => server()?.state === "running");
        return (
          <div style="display: flex; flex-direction: column; gap: 18px">
            <div class="breadcrumb">
              <Link href="/games" class="crumb-link">
                Game Servers
              </Link>
              <span>/</span>
              <span>{() => s().name}</span>
            </div>

            {/* Steam Library Hero Banner */}
            <section class="game-hero">
              <Show when={hasHero}>
                {() => (
                  <img
                    class="game-hero-bg"
                    src={() => s().artwork.hero_url}
                    alt={() => s().game_name}
                  />
                )}
              </Show>
              <div class="game-hero-scrim" />
              <div class="game-hero-content">
                <div style="display: flex; flex-direction: column; gap: 10px; min-width: 0">
                  <Show
                    when={hasLogo}
                    fallback={<h1 class="page-title">{() => s().name}</h1>}
                  >
                    {() => (
                      <img
                        class="game-hero-logo"
                        src={() => s().artwork.logo_url}
                        alt={() => s().game_name}
                        onError={(e: Event) => {
                          (e.target as HTMLImageElement).style.display = "none";
                        }}
                      />
                    )}
                  </Show>
                  <div class="row" style="gap: 8px; flex-wrap: wrap">
                    <span style="font-size: 16px; font-weight: 700">{() => s().name}</span>
                    <span
                      class={() =>
                        running()
                          ? "badge badge-sage"
                          : s().state === "failed"
                            ? "badge badge-rose"
                            : "badge badge-peach"
                      }
                    >
                      <span
                        class={() =>
                          running()
                            ? "dot dot-sage pulse"
                            : s().state === "failed"
                              ? "dot dot-rose"
                              : "dot dot-peach"
                        }
                      />
                      <span>{() => s().state}</span>
                    </span>
                    <span class="badge badge-muted">{() => s().runtime_badge}</span>
                    <Show when={hasA2s}>
                      {() => (
                        <span class="badge badge-accent mono">
                          <Users size={11} />
                          <span>{() => `${s().a2s!.players} / ${s().a2s!.max_players} Players`}</span>
                        </span>
                      )}
                    </Show>
                  </div>
                  <div class="row" style="gap: 10px; flex-wrap: wrap">
                    <CopyChip value={connectHost} />
                    <span class="panel-sub mono">{() => `AppID ${s().server_appid}`}</span>
                  </div>
                  <Show when={hasSteamProgress}>
                    {() => (
                      <div style="display: flex; flex-direction: column; gap: 5px; max-width: 420px; width: 100%; padding-top: 4px">
                        <div class="row" style="justify-content: space-between; font-size: 12.5px">
                          <span style="font-weight: 700; color: var(--accent)">
                            {() =>
                              `${steamProgress()!.phase} ${steamProgress()!.percent.toFixed(1)}%`
                            }
                          </span>
                          <span class="mono panel-sub">
                            {() =>
                              steamProgress()!.bytes_total > 0
                                ? `${fmtSteamBytes(steamProgress()!.bytes_done)} / ${fmtSteamBytes(steamProgress()!.bytes_total)}`
                                : ""
                            }
                          </span>
                        </div>
                        <div class="meter">
                          <div
                            class="meter-fill accent"
                            style={() =>
                              `width: ${Math.max(1, Math.min(100, steamProgress()!.percent))}%`
                            }
                          />
                        </div>
                      </div>
                    )}
                  </Show>
                </div>

                <Show when={canOperate}>
                  {() => (
                    <div class="row" style="gap: 8px; flex-wrap: wrap">
                      <Show
                        when={running}
                        fallback={
                          <button
                            type="button"
                            class="btn btn-primary btn-sm"
                            disabled={busy}
                            onClick={() => void runAction("start")}
                          >
                            <Play size={12} />
                            <span>Start</span>
                          </button>
                        }
                      >
                        {() => (
                          <>
                            <button
                              type="button"
                              class="btn btn-sm"
                              disabled={busy}
                              onClick={() => void runAction("restart")}
                            >
                              <RotateCw size={12} />
                              <span>Restart</span>
                            </button>
                            <button
                              type="button"
                              class="btn btn-sm"
                              disabled={busy}
                              onClick={() => void runAction("stop")}
                            >
                              <Square size={12} />
                              <span>Stop</span>
                            </button>
                          </>
                        )}
                      </Show>
                      <button
                        type="button"
                        class="btn btn-sm"
                        disabled={busy}
                        onClick={() => void runAction("update")}
                      >
                        <Download size={12} />
                        <span>Update</span>
                      </button>
                      <button
                        type="button"
                        class="btn btn-sm"
                        disabled={busy}
                        onClick={() => void runAction("open_ports")}
                      >
                        <ShieldCheck size={12} />
                        <span>Open Ports</span>
                      </button>
                      <button
                        type="button"
                        class="btn btn-ghost btn-icon"
                        style="color: var(--rose)"
                        title="Delete game server"
                        onClick={() => void handleDelete()}
                      >
                        <Trash2 size={14} />
                      </button>
                    </div>
                  )}
                </Show>
              </div>
            </section>

            <Tabs
              value={activeTab}
              onValueChange={(v) => setActiveTab(v)}
              listClass="v-tabs-list"
              triggerClass="v-tab-trigger"
              contentClass="v-tab-content"
              items={[
                {
                  value: "settings",
                  label: "Overview & Settings",
                  content: () => (
                    <GameSettingsTab
                      server={s}
                      preset={preset}
                      discoveredEnv={discoveredEnv}
                      detectedLaunchers={detectedLaunchers}
                      satisfactoryUnclaimed={satisUnclaimed}
                      onSaved={refresh}
                    />
                  )
                },
                {
                  value: "logs",
                  label: "Live Logs",
                  content: () => (
                    <section class="panel">
                      <div class="panel-header">
                        <div class="panel-title">Server &amp; SteamCMD Output</div>
                        <button
                          type="button"
                          class="btn btn-sm"
                          onClick={() => void refreshLogs()}
                        >
                          <RefreshCw size={12} />
                          <span>Refresh</span>
                        </button>
                      </div>
                      <pre class="log-viewer mono" style="max-height: 500px; min-height: 240px">
                        {() => logs() || "No log output captured yet. Start the server to see SteamCMD & game logs."}
                      </pre>
                    </section>
                  )
                },
                {
                  value: "console",
                  label: "Console",
                  content: () => (
                    <Show
                      when={() => activeTab() === "console"}
                      fallback={<div class="empty">Loading console…</div>}
                    >
                      {() => (
                        <Show
                          when={running}
                          fallback={
                            <div class="panel">
                              <div class="panel-title">Container Not Running</div>
                              <div class="panel-sub">
                                Start this game server to attach an interactive container shell.
                              </div>
                            </div>
                          }
                        >
                          {() => (
                            <WebTerminal
                              target={`game:${id}`}
                              title={`Container Shell — ${s().name}`}
                              height="460px"
                            />
                          )}
                        </Show>
                      )}
                    </Show>
                  )
                },
                {
                  value: "files",
                  label: "Config Files",
                  content: () => (
                    <GameFilesTab serverId={id} files={files} onRefresh={refresh} />
                  )
                }
              ]}
            />
          </div>
        );
      }}
    </Show>
  );
}

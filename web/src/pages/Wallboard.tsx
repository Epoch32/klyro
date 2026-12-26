import { computed, For, onCleanup, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  Activity,
  BatteryCharging,
  Cpu,
  Film,
  Gamepad2,
  HardDrive,
  Maximize2,
  Minimize2,
  Server,
  Settings,
  Thermometer,
  Tv,
  Zap
} from "lucide-react";
import { formatBytes, formatDuration } from "../api/party";
import {
  fetchWallboardSnapshot,
  formatWallboardClock,
  getWallboardConfig,
  rotateWallboardKey,
  updateWallboardConfig,
  wallboardBarClass,
  wallboardWsUrl,
  type WallboardConfig,
  type WallboardGameSummary,
  type WallboardMode,
  type WallboardPoolSummary,
  type WallboardSnapshot,
  type WallboardWorkloadSummary
} from "../api/wallboard";
import { WallboardCinemaReceiver } from "./wallboard/WallboardCinemaReceiver";
import { WallboardSettingsModal } from "./wallboard/WallboardSettingsModal";

export function WallboardAdminRoute() {
  return <WallboardPage />;
}

export function WallboardPage(props: { kioskKey?: string }) {
  const snap = signal<WallboardSnapshot | null>(null);
  const modeOverride = signal<WallboardMode | null>(null);
  const wsConnected = signal(false);
  const loadErr = signal("");
  const clockNow = signal(Date.now());
  const isFs = signal(false);
  const settingsOpen = signal(false);
  const config = signal<WallboardConfig | null>(null);
  const cfgTitle = signal("");
  const cfgMode = signal<WallboardMode>("auto");
  const cfgAutoTakeover = signal(true);
  const cfgShowGames = signal(true);
  const cfgShowWorkloads = signal(true);
  const cfgShowPower = signal(true);
  const busy = signal(false);

  let shellEl: HTMLDivElement | null = null;
  let ws: WebSocket | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let closedManually = false;

  const activeMode = computed<WallboardMode>(() => {
    const ov = modeOverride();
    if (ov) return ov;
    return snap()?.default_mode || "auto";
  });

  const effectiveView = computed<"homelab" | "party">(() => {
    const m = activeMode();
    if (m === "homelab") return "homelab";
    if (m === "party") return "party";
    const p = snap()?.active_party;
    if (p && (p.is_playing || p.media_count > 0 || p.participant_count > 0)) {
      return "party";
    }
    return "homelab";
  });

  async function loadInitial() {
    try {
      const data = await fetchWallboardSnapshot(props.kioskKey);
      snap.set(data);
      loadErr.set("");
    } catch (err: any) {
      loadErr.set(err?.message || "Could not load display data");
    }
  }

  function connectWs() {
    if (closedManually) return;
    if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) return;
    const sock = new WebSocket(wallboardWsUrl(props.kioskKey));
    ws = sock;
    sock.onopen = () => {
      wsConnected.set(true);
      loadErr.set("");
    };
    sock.onmessage = (ev) => {
      try {
        const msg = JSON.parse(String(ev.data));
        if (msg?.op === "snapshot" && msg.snapshot) {
          snap.set(msg.snapshot as WallboardSnapshot);
        }
      } catch {
        // ignore malformed frames
      }
    };
    sock.onclose = () => {
      if (ws === sock) ws = null;
      wsConnected.set(false);
      if (!closedManually) {
        reconnectTimer = setTimeout(connectWs, 3000);
      }
    };
    sock.onerror = () => {
      try {
        sock.close();
      } catch {
        // ignore
      }
    };
  }

  void loadInitial().then(() => {
    if (!closedManually) connectWs();
  });

  const fallbackPollTimer = setInterval(() => {
    if (!closedManually && !wsConnected()) {
      void loadInitial();
    }
  }, 4000);
  const clockTimer = setInterval(() => clockNow.set(Date.now()), 10_000);
  const onFsChange = () => isFs.set(Boolean(document.fullscreenElement));
  document.addEventListener("fullscreenchange", onFsChange);

  onCleanup(() => {
    closedManually = true;
    clearInterval(fallbackPollTimer);
    clearInterval(clockTimer);
    document.removeEventListener("fullscreenchange", onFsChange);
    if (reconnectTimer) clearTimeout(reconnectTimer);
    if (ws) {
      try {
        ws.close();
      } catch {
        // ignore
      }
    }
  });

  async function toggleFullscreen() {
    try {
      if (document.fullscreenElement) {
        await document.exitFullscreen();
      } else if (shellEl?.requestFullscreen) {
        await shellEl.requestFullscreen();
      }
    } catch {
      toast.error("Fullscreen blocked by browser");
    }
  }

  async function openSettings() {
    settingsOpen.set(true);
    try {
      const cfg = await getWallboardConfig();
      config.set(cfg);
      cfgTitle.set(cfg.title);
      cfgMode.set(cfg.default_mode);
      cfgAutoTakeover.set(cfg.auto_takeover);
      cfgShowGames.set(cfg.show_games);
      cfgShowWorkloads.set(cfg.show_workloads);
      cfgShowPower.set(cfg.show_power);
    } catch (err: any) {
      toast.error(err?.message || "Could not load TV settings");
    }
  }

  async function saveSettings(e: Event) {
    e.preventDefault();
    const cur = config();
    if (!cur) return;
    busy.set(true);
    try {
      const saved = await updateWallboardConfig({
        ...cur,
        title: cfgTitle().trim() || "Klyro Wallboard",
        default_mode: cfgMode(),
        auto_takeover: cfgAutoTakeover(),
        show_games: cfgShowGames(),
        show_workloads: cfgShowWorkloads(),
        show_power: cfgShowPower()
      });
      config.set(saved);
      settingsOpen.set(false);
      toast.success("Saved TV Wallboard settings");
      void loadInitial();
    } catch (err: any) {
      toast.error(err?.message || "Could not save settings");
    } finally {
      busy.set(false);
    }
  }

  async function handleRotateKey() {
    busy.set(true);
    try {
      const next = await rotateWallboardKey();
      config.set(next);
      toast.success("Generated a new TV Display Link");
    } catch (err: any) {
      toast.error(err?.message || "Could not rotate TV key");
    } finally {
      busy.set(false);
    }
  }

  const hasSnap = computed(() => Boolean(snap()));
  const showLoadErr = computed(() => Boolean(loadErr()) && !snap());
  const isPartyView = computed(() => hasSnap() && effectiveView() === "party");
  const isHomelabView = computed(() => hasSnap() && effectiveView() === "homelab");
  const hasGpu = computed(() => {
    const s = snap();
    return Boolean(s && (s.gpu_util > 0 || s.gpu_sessions > 0));
  });
  const hasPeakTemp = computed(() => {
    const t = snap()?.peak_temp_c;
    return t !== null && t !== undefined;
  });
  const showPowerCard = computed(() => {
    const s = snap();
    return Boolean(s && s.show_power && (s.power_watts !== null || s.ups_charge_pct !== null));
  });
  const hasUps = computed(() => {
    const u = snap()?.ups_charge_pct;
    return u !== null && u !== undefined;
  });
  const showGamesCard = computed(() => Boolean(snap()?.show_games));
  const hasGames = computed(() => (snap()?.games.length ?? 0) > 0);
  const showWorkloadsCard = computed(() => Boolean(snap()?.show_workloads));
  const hasWorkloads = computed(() => (snap()?.top_workloads.length ?? 0) > 0);
  const hasPools = computed(() => (snap()?.pools.length ?? 0) > 0);
  const hasActivePartyBanner = computed(() => Boolean(snap()?.active_party));
  const canEditSettings = computed(() => !props.kioskKey);
  const clockParts = computed(() => formatWallboardClock(clockNow()));

  return (
    <div
      ref={(el: HTMLDivElement) => {
        shellEl = el;
      }}
      class={() => (isFs() ? "wallboard-shell kiosk-fs" : "wallboard-shell")}
    >
      <header class="wallboard-header">
        <div class="wallboard-brand">
          <div class="wallboard-clock">{() => clockParts().time}</div>
          <div class="col" style="gap: 2px">
            <div class="row" style="gap: 8px">
              <strong style="font-size: 16px">{() => snap()?.title || "Klyro Wallboard"}</strong>
              <span class={() => (wsConnected() ? "badge badge-ok" : "badge badge-muted")}>
                {() => (wsConnected() ? "Live" : "Reconnecting")}
              </span>
            </div>
            <div class="wallboard-meta">
              {() => {
                const s = snap();
                const date = clockParts().date;
                if (!s) return date;
                return `${date} • ${s.hostname} • Up ${formatDuration(s.uptime_secs)}`;
              }}
            </div>
          </div>
        </div>

        <div class="wallboard-actions">
          <div class="wallboard-mode-switch" role="group" aria-label="Wallboard mode">
            {(["auto", "homelab", "party"] as WallboardMode[]).map((m) => (
              <button
                type="button"
                class={() => (activeMode() === m ? "wallboard-mode-btn active" : "wallboard-mode-btn")}
                onClick={() => modeOverride.set(m)}
              >
                {m === "auto" ? "Auto" : m === "homelab" ? "Server" : "Party TV"}
              </button>
            ))}
          </div>

          <Show when={canEditSettings}>
            {() => (
              <button type="button" class="btn btn-sm" onClick={openSettings}>
                <Settings size={14} />
                <span>TV Link &amp; Settings</span>
              </button>
            )}
          </Show>

          <button type="button" class="btn btn-sm" onClick={toggleFullscreen}>
            <Show when={isFs} fallback={<Maximize2 size={14} />}>
              {() => <Minimize2 size={14} />}
            </Show>
            <span>{() => (isFs() ? "Exit Fullscreen" : "Fullscreen")}</span>
          </button>
        </div>
      </header>

      <Show when={showLoadErr}>
        {() => (
          <div class="wallboard-card" style="align-items: flex-start">
            <div class="wallboard-card-title">Display Access Required</div>
            <div class="wallboard-meta">{() => loadErr()}</div>
          </div>
        )}
      </Show>

      <Show when={isPartyView}>
        {() => (
          <WallboardCinemaReceiver
            party={() => snap()?.active_party ?? null}
            games={() => snap()?.games ?? []}
            showGames={() => Boolean(snap()?.show_games)}
            autoTakeover={() => Boolean(snap()?.auto_takeover)}
            kioskKey={props.kioskKey}
            onBackToHomelab={() => modeOverride.set("homelab")}
          />
        )}
      </Show>

      <Show when={isHomelabView}>
        {() => {
          const s = () => snap()!;
          return (
            <>
                  <div class="wallboard-vitals">
                    <div class="wallboard-stat">
                      <div class="wallboard-stat-label">
                        <span>Processor</span>
                        <Cpu size={14} />
                      </div>
                      <div class="wallboard-stat-value">{() => `${Math.round(s().cpu_util)}%`}</div>
                      <div class="wallboard-bar-track">
                        <div class={() => wallboardBarClass(s().cpu_util)} style={() => `width: ${Math.min(100, s().cpu_util)}%`} />
                      </div>
                    </div>

                    <div class="wallboard-stat">
                      <div class="wallboard-stat-label">
                        <span>Memory</span>
                        <Server size={14} />
                      </div>
                      <div class="wallboard-stat-value">{() => `${Math.round(s().ram_util)}%`}</div>
                      <div class="wallboard-meta">
                        {() => `${formatBytes(s().ram_used_bytes)} / ${formatBytes(s().ram_total_bytes)}`}
                      </div>
                      <div class="wallboard-bar-track">
                        <div class={() => wallboardBarClass(s().ram_util)} style={() => `width: ${Math.min(100, s().ram_util)}%`} />
                      </div>
                    </div>

                    <div class="wallboard-stat">
                      <div class="wallboard-stat-label">
                        <span>Storage</span>
                        <HardDrive size={14} />
                      </div>
                      <div class="wallboard-stat-value">{() => `${Math.round(s().disk_util)}%`}</div>
                      <div class="wallboard-bar-track">
                        <div class={() => wallboardBarClass(s().disk_util)} style={() => `width: ${Math.min(100, s().disk_util)}%`} />
                      </div>
                    </div>

                    <div class="wallboard-stat">
                      <div class="wallboard-stat-label">
                        <span>Network</span>
                        <Activity size={14} />
                      </div>
                      <div class="wallboard-stat-value" style="font-size: clamp(18px, 2vw, 24px)">
                        {() => `↓ ${s().wan_rx_mbps.toFixed(1)} • ↑ ${s().wan_tx_mbps.toFixed(1)} Mbps`}
                      </div>
                      <Show when={hasGpu}>
                        {() => (
                          <div class="wallboard-meta">
                            {() => `Graphics: ${Math.round(s().gpu_util)}%`}
                          </div>
                        )}
                      </Show>
                    </div>

                    <Show when={hasPeakTemp}>
                      {() => (
                        <div class="wallboard-stat">
                          <div class="wallboard-stat-label">
                            <span>Peak Temp</span>
                            <Thermometer size={14} />
                          </div>
                          <div class="wallboard-stat-value">
                            {() => `${Math.round(s().peak_temp_c || 0)} °C`}
                          </div>
                        </div>
                      )}
                    </Show>

                    <Show when={showPowerCard}>
                      {() => (
                        <div class="wallboard-stat">
                          <div class="wallboard-stat-label">
                            <span>Power &amp; Backup</span>
                            <Show when={hasUps} fallback={<Zap size={14} />}>
                              {() => <BatteryCharging size={14} />}
                            </Show>
                          </div>
                          <div class="wallboard-stat-value">
                            {() =>
                              s().power_watts !== null
                                ? `${Math.round(s().power_watts || 0)} W`
                                : `${Math.round(s().ups_charge_pct || 0)}%`
                            }
                          </div>
                          <div class="wallboard-meta">
                            {() => {
                              const parts: string[] = [];
                              if (s().monthly_cost_est) {
                                parts.push(`~${s().currency}${s().monthly_cost_est?.toFixed(2)}/mo`);
                              }
                              if (s().ups_charge_pct !== null) {
                                parts.push(`Battery ${Math.round(s().ups_charge_pct || 0)}%`);
                              }
                              return parts.join(" • ") || "Live power reading";
                            }}
                          </div>
                        </div>
                      )}
                    </Show>
                  </div>

                  <div class="wallboard-sections">
                    <Show when={showGamesCard}>
                      {() => (
                        <div class="wallboard-card">
                          <div class="wallboard-card-title">
                            <span class="row" style="gap: 8px">
                              <Gamepad2 size={16} /> Game Servers
                            </span>
                            <span class="wallboard-meta">{() => `${s().games.length} total`}</span>
                          </div>
                          <Show
                            when={hasGames}
                            fallback={<div class="wallboard-meta">No game servers set up yet.</div>}
                          >
                            {() => (
                              <div class="col" style="gap: 8px">
                                <For<WallboardGameSummary> each={() => s().games} by={(g) => g.id}>
                                  {(g) => (
                                    <div class="wallboard-game-row">
                                      <Show when={() => Boolean(g.artwork_url)}>
                                        {() => <img class="wallboard-game-art" src={g.artwork_url} alt={g.game_name} />}
                                      </Show>
                                      <div class="col" style="gap: 2px; min-width: 0; flex: 1">
                                        <div class="truncate" style="font-weight: 700">{g.name}</div>
                                        <div class="wallboard-meta truncate">
                                          {g.game_name || "Game"}
                                          {g.primary_port ? ` • Port ${g.primary_port}` : ""}
                                        </div>
                                      </div>
                                      <span class={g.state === "running" ? "badge badge-ok" : "badge badge-muted"}>
                                        {g.state === "running"
                                          ? g.players !== null
                                            ? `${g.players}${g.max_players ? `/${g.max_players}` : ""} playing`
                                            : "Online"
                                          : "Off"}
                                      </span>
                                    </div>
                                  )}
                                </For>
                              </div>
                            )}
                          </Show>
                        </div>
                      )}
                    </Show>

                    <Show when={showWorkloadsCard}>
                      {() => (
                        <div class="wallboard-card">
                          <div class="wallboard-card-title">
                            <span class="row" style="gap: 8px">
                              <Server size={16} /> Running Apps &amp; VMs
                            </span>
                            <span class="wallboard-meta">
                              {() =>
                                `${s().workloads_running} active • ${s().workloads_sleeping} sleeping`
                              }
                            </span>
                          </div>
                          <Show
                            when={hasWorkloads}
                            fallback={<div class="wallboard-meta">No apps or VMs created yet.</div>}
                          >
                            {() => (
                              <div class="wallboard-workload-grid">
                                <For<WallboardWorkloadSummary>
                                  each={() => s().top_workloads}
                                  by={(w) => w.id}
                                >
                                  {(w) => (
                                    <div class="wallboard-mini-tile">
                                      <div class="row" style="justify-content: space-between; gap: 6px">
                                        <strong class="truncate" style="font-size: 13px">{w.id}</strong>
                                        <span class={w.state === "running" ? "badge badge-ok" : "badge badge-muted"}>
                                          {w.sleeping ? "Sleep" : w.state === "running" ? "On" : "Off"}
                                        </span>
                                      </div>
                                      <div class="wallboard-meta">
                                        {`${w.vcpus} CPU • ${formatBytes(w.memory_bytes)}`}
                                      </div>
                                    </div>
                                  )}
                                </For>
                              </div>
                            )}
                          </Show>

                          <Show when={hasPools}>
                            {() => (
                              <div class="col" style="gap: 6px; margin-top: 4px">
                                <div class="wallboard-meta" style="font-weight: 700">Drives</div>
                                <For<WallboardPoolSummary> each={() => s().pools} by={(p) => p.mountpoint}>
                                  {(p) => (
                                    <div class="row" style="justify-content: space-between; font-size: 12.5px">
                                      <span class="truncate">{p.mountpoint || p.name}</span>
                                      <span class="wallboard-meta">
                                        {`${formatBytes(p.used_bytes)} / ${formatBytes(p.total_bytes)} (${Math.round(p.used_pct)}%)`}
                                      </span>
                                    </div>
                                  )}
                                </For>
                              </div>
                            )}
                          </Show>
                        </div>
                      )}
                    </Show>
                  </div>

                  <Show when={hasActivePartyBanner}>
                    {() => (
                      <div class="wallboard-party-footer">
                        <div class="row" style="gap: 10px">
                          <Film size={18} />
                          <div>
                            <strong>{() => s().active_party?.title}</strong>
                            <div class="wallboard-meta">
                              {() => {
                                const p = s().active_party;
                                return p ? `${p.participant_count} in room • ${p.media_count} movies` : "";
                              }}
                            </div>
                          </div>
                        </div>
                        <button
                          type="button"
                          class="btn btn-primary btn-sm"
                          onClick={() => modeOverride.set("party")}
                        >
                          <Tv size={14} />
                          <span>Switch to Party TV</span>
                        </button>
                      </div>
                    )}
                  </Show>
            </>
          );
        }}
      </Show>

      <WallboardSettingsModal
        open={settingsOpen}
        onClose={() => settingsOpen.set(false)}
        config={config}
        cfgTitle={cfgTitle}
        setCfgTitle={(v) => cfgTitle.set(v)}
        cfgMode={cfgMode}
        setCfgMode={(v) => cfgMode.set(v)}
        cfgAutoTakeover={cfgAutoTakeover}
        setCfgAutoTakeover={(v) => cfgAutoTakeover.set(v)}
        cfgShowGames={cfgShowGames}
        setCfgShowGames={(v) => cfgShowGames.set(v)}
        cfgShowWorkloads={cfgShowWorkloads}
        setCfgShowWorkloads={(v) => cfgShowWorkloads.set(v)}
        cfgShowPower={cfgShowPower}
        setCfgShowPower={(v) => cfgShowPower.set(v)}
        busy={busy}
        onSave={saveSettings}
        onRotateKey={handleRotateKey}
      />
    </div>
  );
}

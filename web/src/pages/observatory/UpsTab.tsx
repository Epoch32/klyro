import { effect, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { BatteryCharging, Download, Search, ShieldCheck } from "lucide-react";
import {
  observatoryApi,
  type ObservatoryOverview,
  type UpsDetectResult
} from "../../api/observatory";
import { installHostComponent, isAdmin } from "../../store";

function fmtRuntime(secs: number | null | undefined): string {
  if (typeof secs !== "number" || secs <= 0) return "—";
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}m ${s}s`;
}

export function UpsTab(props: {
  overview: () => ObservatoryOverview | null;
  onRefresh: () => void;
}) {
  const busy = signal(false);
  const detect = signal<UpsDetectResult | null>(null);

  const enabled = signal(false);
  const upsName = signal("ups@localhost");
  const autoShutdown = signal(false);
  const battPct = signal(20);
  const runtimeSecs = signal(300);
  const stopWorkloads = signal(true);
  const syncFs = signal(true);

  effect(() => {
    const cfg = props.overview()?.ups_config;
    if (cfg) {
      enabled.set(cfg.enabled);
      upsName.set(cfg.ups_name);
      autoShutdown.set(cfg.auto_shutdown_enabled);
      battPct.set(cfg.shutdown_battery_pct);
      runtimeSecs.set(cfg.shutdown_runtime_secs);
      stopWorkloads.set(cfg.stop_workloads_first);
      syncFs.set(cfg.sync_filesystems);
    }
  });

  async function saveConfig(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      await observatoryApi.updateUpsConfig({
        enabled: enabled(),
        ups_name: upsName().trim() || "ups@localhost",
        auto_shutdown_enabled: autoShutdown(),
        shutdown_battery_pct: battPct(),
        shutdown_runtime_secs: runtimeSecs(),
        stop_workloads_first: stopWorkloads(),
        sync_filesystems: syncFs()
      });
      toast.success(enabled() ? "Saved UPS & auto-shutdown settings" : "UPS monitoring disabled");
      props.onRefresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save UPS config");
    } finally {
      busy.set(false);
    }
  }

  async function runDetect() {
    busy.set(true);
    try {
      const res = await observatoryApi.detectUps();
      detect.set(res);
      if (res.nut_devices.length > 0) {
        upsName.set(res.nut_devices[0]);
        toast.success(`Found NUT UPS: ${res.nut_devices[0]}`);
      } else if (res.usb_candidates.length > 0) {
        toast.info(`Found ${res.usb_candidates.length} USB UPS device(s)`);
      } else {
        toast.info("No local USB or NUT UPS detected — that's fine, UPS support is completely optional.");
      }
    } catch (err: any) {
      toast.error(err?.message || "UPS probe failed");
    } finally {
      busy.set(false);
    }
  }

  const ups = () => props.overview()?.ups ?? null;

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      {/* Calm No-UPS / Optional Status Banner */}
      <Show when={() => ups() !== null && !ups()!.enabled}>
        {() => (
          <section class="panel" style="padding: 16px 18px">
            <div class="panel-header">
              <div class="row" style="gap: 10px">
                <BatteryCharging size={16} color="#9ed1b2" />
                <div>
                  <div class="panel-title">No UPS Configured (Optional)</div>
                  <div class="panel-sub">
                    UPS monitoring is turned off — Klyro runs cleanly without a UPS and estimates power from RAPL/GPU sensors or an optional smart plug instead.
                  </div>
                </div>
              </div>
              <Show when={isAdmin}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={busy}
                    onClick={() => void runDetect()}
                  >
                    <Search size={12} />
                    <span>Auto-Detect UPS</span>
                  </button>
                )}
              </Show>
            </div>
          </section>
        )}
      </Show>

      {/* Active UPS Telemetry Card */}
      <Show when={() => ups() !== null && ups()!.enabled}>
        {() => {
          const u = () => ups()!;
          const badgeCls = () =>
            u().state === "online"
              ? "badge badge-sage"
              : u().state === "on_battery" || u().state === "low_battery"
                ? "badge badge-rose"
                : "badge badge-peach";
          return (
            <section class="panel" style="padding: 16px 18px">
              <div class="panel-header" style="margin-bottom: 12px">
                <div class="row" style="gap: 8px">
                  <BatteryCharging size={16} color="#9ed1b2" />
                  <div>
                    <div class="panel-title">{() => u().model || u().ups_name}</div>
                    <div class="panel-sub mono">{() => u().ups_name}</div>
                  </div>
                </div>
                <div class="row" style="gap: 6px">
                  <span class={badgeCls}>{() => u().state.replace("_", " ").toUpperCase()}</span>
                  <Show when={() => isAdmin() && !u().nut_installed}>
                    {() => (
                      <button
                        type="button"
                        class="btn btn-primary btn-sm"
                        onClick={() => void installHostComponent("nut")}
                      >
                        <Download size={12} />
                        <span>Install NUT</span>
                      </button>
                    )}
                  </Show>
                </div>
              </div>
              <Show when={() => Boolean(u().note)}>
                {() => <div class="panel-sub" style="margin-bottom: 10px">{() => u().note}</div>}
              </Show>
              <Show when={() => u().connected}>
                {() => (
                  <div class="kv-grid">
                    <div class="kv-item">
                      <span class="kv-key">Battery Charge</span>
                      <span class="kv-val mono">
                        {() => (u().battery_charge_pct !== null ? `${u().battery_charge_pct}%` : "—")}
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Runtime Remaining</span>
                      <span class="kv-val mono">{() => fmtRuntime(u().runtime_secs)}</span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">UPS Load</span>
                      <span class="kv-val mono">
                        {() => (u().load_pct !== null ? `${u().load_pct}%` : "—")}
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Wall Power Draw</span>
                      <span class="kv-val mono">
                        {() => (u().realpower_watts !== null ? `${u().realpower_watts} W` : "—")}
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Input Voltage</span>
                      <span class="kv-val mono">
                        {() => (u().input_voltage !== null ? `${u().input_voltage} V` : "—")}
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">NUT Flags</span>
                      <span class="kv-val mono">{() => u().status_flags || "—"}</span>
                    </div>
                  </div>
                )}
              </Show>
            </section>
          );
        }}
      </Show>

      {/* Auto-detect results */}
      <Show when={() => detect() !== null}>
        {() => (
          <section class="panel" style="padding: 12px 16px">
            <div class="panel-title" style="font-size: 13px; margin-bottom: 6px">UPS Hardware Probe</div>
            <div class="panel-sub mono">
              {() =>
                `NUT devices: ${detect()!.nut_devices.join(", ") || "none"} · USB UPS candidates: ${detect()!.usb_candidates.join(" | ") || "none"}`
              }
            </div>
          </section>
        )}
      </Show>

      {/* Configuration & Graceful Shutdown Policy */}
      <section class="panel" style="padding: 16px 18px">
        <div class="panel-header" style="margin-bottom: 12px">
          <div class="row" style="gap: 8px">
            <ShieldCheck size={15} color="#b4a7e8" />
            <span class="panel-title">NUT UPS Connection &amp; Graceful Shutdown Rules</span>
          </div>
        </div>
        <form class="dialog-form" style="padding: 0" onSubmit={(e: Event) => void saveConfig(e)}>
          <label class="row" style="gap: 8px; font-size: 13px; font-weight: 600">
            <input
              type="checkbox"
              disabled={() => !isAdmin()}
              checked={enabled}
              onChange={(e: Event) => enabled.set((e.target as HTMLInputElement).checked)}
            />
            <span>Enable NUT UPS monitoring on this host</span>
          </label>
          <Show when={enabled}>
            {() => (
              <>
                <div class="field">
                  <label class="field-label">NUT UPS Identifier (e.g. ups@localhost or apc@192.168.1.5)</label>
                  <input
                    class="input mono"
                    disabled={() => !isAdmin()}
                    value={upsName}
                    onInput={(e: Event) => upsName.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <label class="row" style="gap: 8px; font-size: 12px">
                  <input
                    type="checkbox"
                    disabled={() => !isAdmin()}
                    checked={autoShutdown}
                    onChange={(e: Event) =>
                      autoShutdown.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>Automatically shut down host safely when on battery below threshold</span>
                </label>
                <Show when={autoShutdown}>
                  {() => (
                    <>
                      <div class="field-row">
                        <div class="field">
                          <label class="field-label">Shutdown at Battery % ≤</label>
                          <input
                            type="number"
                            class="input mono"
                            disabled={() => !isAdmin()}
                            value={() => String(battPct())}
                            onInput={(e: Event) =>
                              battPct.set(Number((e.target as HTMLInputElement).value) || 20)
                            }
                          />
                        </div>
                        <div class="field">
                          <label class="field-label">Or Runtime Remaining (sec) ≤</label>
                          <input
                            type="number"
                            class="input mono"
                            disabled={() => !isAdmin()}
                            value={() => String(runtimeSecs())}
                            onInput={(e: Event) =>
                              runtimeSecs.set(Number((e.target as HTMLInputElement).value) || 300)
                            }
                          />
                        </div>
                      </div>
                      <div class="row" style="gap: 16px; flex-wrap: wrap; font-size: 12px">
                        <label class="row" style="gap: 5px">
                          <input
                            type="checkbox"
                            disabled={() => !isAdmin()}
                            checked={stopWorkloads}
                            onChange={(e: Event) =>
                              stopWorkloads.set((e.target as HTMLInputElement).checked)
                            }
                          />
                          <span>Gracefully stop all VMs &amp; containers first</span>
                        </label>
                        <label class="row" style="gap: 5px">
                          <input
                            type="checkbox"
                            disabled={() => !isAdmin()}
                            checked={syncFs}
                            onChange={(e: Event) =>
                              syncFs.set((e.target as HTMLInputElement).checked)
                            }
                          />
                          <span>Flush ZFS &amp; block buffers (sync)</span>
                        </label>
                      </div>
                    </>
                  )}
                </Show>
              </>
            )}
          </Show>
          <Show when={isAdmin}>
            {() => (
              <div class="row" style="justify-content: flex-end; gap: 8px">
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={busy}
                  onClick={() => void runDetect()}
                >
                  <Search size={12} />
                  <span>Detect UPS</span>
                </button>
                <button type="submit" class="btn btn-primary btn-sm" disabled={busy}>
                  Save UPS Policy
                </button>
              </div>
            )}
          </Show>
        </form>
      </section>
    </div>
  );
}

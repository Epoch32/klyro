import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Flame, Fan, RefreshCw, SlidersHorizontal, Zap } from "lucide-react";
import {
  observatoryApi,
  type ObservatoryOverview,
  type PowerPricingConfig,
  type SensorReading
} from "../../api/observatory";
import { Modal } from "../../components/Modal";
import { isAdmin } from "../../store";

export function SensorsPowerTab(props: {
  overview: () => ObservatoryOverview | null;
  loading: () => boolean;
  onRefresh: () => void;
}) {
  const modalOpen = signal(false);
  const busy = signal(false);

  const currency = signal("$");
  const rate = signal(0.15);
  const touEnabled = signal(false);
  const peakRate = signal(0.28);
  const offPeakRate = signal(0.10);
  const peakStart = signal(16);
  const peakEnd = signal(21);
  const baseOffset = signal(15);
  const plugUrl = signal("");

  function openPricingModal() {
    const cfg = props.overview()?.power_config;
    if (cfg) {
      currency.set(cfg.currency_symbol);
      rate.set(cfg.rate_per_kwh);
      touEnabled.set(cfg.tou_enabled);
      peakRate.set(cfg.peak_rate_per_kwh);
      offPeakRate.set(cfg.off_peak_rate_per_kwh);
      peakStart.set(cfg.peak_start_hour);
      peakEnd.set(cfg.peak_end_hour);
      baseOffset.set(cfg.base_system_offset_watts);
      plugUrl.set(cfg.smart_plug_url);
    }
    modalOpen.set(true);
  }

  async function savePricing(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      const payload: PowerPricingConfig = {
        currency_symbol: currency().trim() || "$",
        rate_per_kwh: rate(),
        tou_enabled: touEnabled(),
        peak_rate_per_kwh: peakRate(),
        off_peak_rate_per_kwh: offPeakRate(),
        peak_start_hour: peakStart(),
        peak_end_hour: peakEnd(),
        base_system_offset_watts: baseOffset(),
        smart_plug_url: plugUrl().trim()
      };
      await observatoryApi.updatePowerConfig(payload);
      modalOpen.set(false);
      toast.success("Updated electricity pricing & power source settings");
      props.onRefresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save power settings");
    } finally {
      busy.set(false);
    }
  }

  const temps = () => (props.overview()?.sensors ?? []).filter((s) => s.kind === "temp");
  const fans = () => (props.overview()?.sensors ?? []).filter((s) => s.kind === "fan");
  const rails = () => (props.overview()?.sensors ?? []).filter((s) => s.kind === "power");

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      {/* Power & Electricity Cost Hero */}
      <Show when={() => props.overview() !== null}>
        {() => {
          const p = () => props.overview()!.power;
          const cur = () => p().currency_symbol;
          return (
            <section class="panel" style="padding: 16px 18px">
              <div class="panel-header" style="margin-bottom: 12px">
                <div class="row" style="gap: 8px">
                  <Zap size={16} color="#f5c28b" />
                  <div>
                    <div class="panel-title">Power Draw &amp; Electricity Cost</div>
                    <div class="panel-sub">{() => p().source_label}</div>
                  </div>
                </div>
                <div class="row" style="gap: 6px">
                  <span
                    class={() =>
                      p().source === "ups" || p().source === "smart_plug"
                        ? "badge badge-sage"
                        : p().source === "sensors"
                          ? "badge badge-accent"
                          : "badge badge-muted"
                    }
                  >
                    {() =>
                      p().source === "ups"
                        ? "Wall · UPS"
                        : p().source === "smart_plug"
                          ? "Wall · Smart Plug"
                          : p().source === "sensors"
                            ? "RAPL/GPU + Offset"
                            : "Base Estimate"
                    }
                  </span>
                  <Show when={isAdmin}>
                    {() => (
                      <button type="button" class="btn btn-sm" onClick={openPricingModal}>
                        <SlidersHorizontal size={12} />
                        <span>Rate &amp; Source</span>
                      </button>
                    )}
                  </Show>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={props.loading}
                    onClick={props.onRefresh}
                  >
                    <RefreshCw size={12} />
                  </button>
                </div>
              </div>

              <div class="kv-grid">
                <div class="kv-item">
                  <span class="kv-key">Current Draw</span>
                  <span class="kv-val mono" style="font-size: 18px">
                    {() => `${p().current_watts.toFixed(1)} W`}
                  </span>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Active Tariff</span>
                  <span class="kv-val mono">
                    {() =>
                      `${cur()}${p().effective_rate_per_kwh.toFixed(3)}/kWh${p().is_peak_tou ? " (Peak)" : ""}`
                    }
                  </span>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Daily Projection</span>
                  <span class="kv-val mono">
                    {() => `${p().daily_kwh.toFixed(2)} kWh · ${cur()}${p().daily_cost.toFixed(2)}`}
                  </span>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Monthly (30d)</span>
                  <span class="kv-val mono">
                    {() => `${p().monthly_kwh.toFixed(1)} kWh · ${cur()}${p().monthly_cost.toFixed(2)}`}
                  </span>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Yearly Projection</span>
                  <span class="kv-val mono">{() => `${cur()}${p().yearly_cost.toFixed(2)}/yr`}</span>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Measured Hardware Rails</span>
                  <span class="kv-val mono">
                    {() =>
                      p().measured_sensor_watts > 0
                        ? `${p().measured_sensor_watts.toFixed(1)} W`
                        : "None exposed"
                    }
                  </span>
                </div>
              </div>
            </section>
          );
        }}
      </Show>

      {/* Thermal Sensors */}
      <section class="panel" style="padding: 16px 18px">
        <div class="panel-header" style="margin-bottom: 12px">
          <div class="row" style="gap: 8px">
            <Flame size={15} color="#f29b9b" />
            <span class="panel-title">Thermal Sensors (hwmon / thermal_zone / GPU)</span>
          </div>
          <span class="panel-sub mono">{() => `${temps().length} sensor(s)`}</span>
        </div>
        <div class="pool-grid">
          <For<SensorReading>
            each={temps}
            by={(s) => `${s.chip}:${s.label}:${s.value}`}
            fallback={
              <div class="empty">
                No hardware temperature sensors exposed by this kernel (common inside virtualized guests).
              </div>
            }
          >
            {(s) => {
              const high = s.high ?? 75;
              const crit = s.crit ?? 95;
              const pct = Math.min(100, Math.max(5, Math.round((s.value / crit) * 100)));
              const tone = s.value >= high ? "rose" : s.value >= high - 15 ? "peach" : "sage";
              return (
                <div class="pool-card">
                  <div class="row" style="justify-content: space-between">
                    <span style="font-weight: 700">{s.label}</span>
                    <span class="mono" style="font-weight: 700">{`${s.value.toFixed(1)} °C`}</span>
                  </div>
                  <div class="panel-sub mono">{s.chip}</div>
                  <div class="meter" style="margin-top: 8px">
                    <div class={`meter-fill ${tone}`} style={`width: ${pct}%`} />
                  </div>
                </div>
              );
            }}
          </For>
        </div>
      </section>

      {/* Fans & Power Rails */}
      <div class="field-row" style="align-items: start">
        <section class="table-shell">
          <div class="table-bar">
            <div class="row" style="gap: 8px">
              <Fan size={14} color="#9ed1b2" />
              <span class="panel-title">Cooling Fans</span>
            </div>
            <span class="panel-sub mono">{() => `${fans().length} fan(s)`}</span>
          </div>
          <table>
            <thead>
              <tr>
                <th>Fan</th>
                <th>Controller</th>
                <th style="text-align: right">Speed</th>
              </tr>
            </thead>
            <tbody>
              <For<SensorReading>
                each={fans}
                by={(f) => `${f.chip}:${f.label}:${f.value}`}
                fallback={
                  <tr>
                    <td colSpan={3}>
                      <div class="empty">No fan tachometers detected.</div>
                    </td>
                  </tr>
                }
              >
                {(f) => (
                  <tr>
                    <td style="font-weight: 700">{f.label}</td>
                    <td class="mono panel-sub">{f.chip}</td>
                    <td class="mono" style="text-align: right">{`${Math.round(f.value)} RPM`}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </section>

        <section class="table-shell">
          <div class="table-bar">
            <div class="row" style="gap: 8px">
              <Zap size={14} color="#b4a7e8" />
              <span class="panel-title">Hardware Power Sensors</span>
            </div>
            <span class="panel-sub mono">{() => `${rails().length} rail(s)`}</span>
          </div>
          <table>
            <thead>
              <tr>
                <th>Rail</th>
                <th>Source</th>
                <th style="text-align: right">Draw</th>
              </tr>
            </thead>
            <tbody>
              <For<SensorReading>
                each={rails}
                by={(r) => `${r.chip}:${r.label}:${r.value}`}
                fallback={
                  <tr>
                    <td colSpan={3}>
                      <div class="empty">No RAPL / hwmon power counters detected.</div>
                    </td>
                  </tr>
                }
              >
                {(r) => (
                  <tr>
                    <td style="font-weight: 700">{r.label}</td>
                    <td class="mono panel-sub">{r.chip}</td>
                    <td class="mono" style="text-align: right">{`${r.value.toFixed(1)} W`}</td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </section>
      </div>

      {/* Pricing & Source Modal */}
      <Modal open={modalOpen} onOpenChange={(v) => modalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void savePricing(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Electricity Tariff &amp; Power Source</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => modalOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Currency Symbol</label>
                <input
                  class="input mono"
                  value={currency}
                  onInput={(e: Event) => currency.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Flat Rate (per kWh)</label>
                <input
                  type="number"
                  step="0.001"
                  class="input mono"
                  value={() => String(rate())}
                  onInput={(e: Event) =>
                    rate.set(Number((e.target as HTMLInputElement).value) || 0)
                  }
                />
              </div>
            </div>
            <label class="row" style="gap: 6px; font-size: 12px">
              <input
                type="checkbox"
                checked={touEnabled}
                onChange={(e: Event) => touEnabled.set((e.target as HTMLInputElement).checked)}
              />
              <span>Enable Time-of-Use (Peak / Off-Peak) pricing</span>
            </label>
            <Show when={touEnabled}>
              {() => (
                <>
                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">Peak Rate (/kWh)</label>
                      <input
                        type="number"
                        step="0.001"
                        class="input mono"
                        value={() => String(peakRate())}
                        onInput={(e: Event) =>
                          peakRate.set(Number((e.target as HTMLInputElement).value) || 0)
                        }
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Off-Peak Rate (/kWh)</label>
                      <input
                        type="number"
                        step="0.001"
                        class="input mono"
                        value={() => String(offPeakRate())}
                        onInput={(e: Event) =>
                          offPeakRate.set(Number((e.target as HTMLInputElement).value) || 0)
                        }
                      />
                    </div>
                  </div>
                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">Peak Start Hour (0-23)</label>
                      <input
                        type="number"
                        class="input mono"
                        value={() => String(peakStart())}
                        onInput={(e: Event) =>
                          peakStart.set(Number((e.target as HTMLInputElement).value) || 0)
                        }
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Peak End Hour (0-23)</label>
                      <input
                        type="number"
                        class="input mono"
                        value={() => String(peakEnd())}
                        onInput={(e: Event) =>
                          peakEnd.set(Number((e.target as HTMLInputElement).value) || 0)
                        }
                      />
                    </div>
                  </div>
                </>
              )}
            </Show>
            <div class="field">
              <label class="field-label">
                Base System Offset (Watts — motherboard, drives &amp; fans when no UPS/smart plug)
              </label>
              <input
                type="number"
                step="1"
                class="input mono"
                value={() => String(baseOffset())}
                onInput={(e: Event) =>
                  baseOffset.set(Number((e.target as HTMLInputElement).value) || 0)
                }
              />
            </div>
            <div class="field">
              <label class="field-label">
                Optional Smart Plug JSON URL (Shelly / Tasmota LAN endpoint for true wall watts)
              </label>
              <input
                class="input mono"
                placeholder="http://192.168.1.50/rpc/Switch.GetStatus?id=0"
                value={plugUrl}
                onInput={(e: Event) => plugUrl.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => modalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save Pricing
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

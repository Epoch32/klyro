import { effect, onCleanup, Show, signal } from "@epoch32/visage";
import { Activity } from "lucide-react";
import type { WorkloadMetricsSnapshot } from "../../api";
import { workloadExtrasApi } from "../../apiWorkloadExtras";
import { fmtMem } from "../../store";

function sparklinePoints(values: number[], width = 120, height = 28): string {
  if (values.length < 2) return "";
  const max = Math.max(...values, 1);
  return values
    .map((v, i) => {
      const x = (i / (values.length - 1)) * width;
      const y = height - (Math.max(0, v) / max) * (height - 4) - 2;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
}

export function WorkloadMetricsStrip(props: {
  workloadId: string;
  running: () => boolean;
  memoryLimitBytes: () => number;
}) {
  const snap = signal<WorkloadMetricsSnapshot | null>(null);

  async function poll() {
    try {
      const data = await workloadExtrasApi.workloadMetrics(props.workloadId);
      snap.set(data);
    } catch {
      // ignore transient poll errors
    }
  }

  let timer: number | null = null;
  effect(() => {
    const isRunning = props.running();
    if (timer !== null) {
      window.clearInterval(timer);
      timer = null;
    }
    if (isRunning) {
      void poll();
      timer = window.setInterval(() => {
        if (!document.hidden) void poll();
      }, 2500);
    }
  });
  onCleanup(() => {
    if (timer !== null) window.clearInterval(timer);
  });

  return (
    <Show when={() => props.running() && snap() !== null}>
      {() => (
        <div
          style="padding-top: 14px; border-top: 1px solid var(--border); display: flex; flex-direction: column; gap: 10px"
        >
          <div class="row" style="gap: 8px; justify-content: space-between">
            <div class="row" style="gap: 8px">
              <Activity size={14} color="#9ed1b2" />
              <span class="panel-title">Live Workload Telemetry</span>
            </div>
            <span class="badge badge-sage">
              <span class="dot dot-sage pulse" />
              <span>2.5s live</span>
            </span>
          </div>

          <div class="kv-grid">
            <div class="kv-item">
              <span class="kv-key">CPU Usage</span>
              <div class="row" style="justify-content: space-between; gap: 8px">
                <span class="kv-val mono">
                  {() => `${(snap()?.current.cpu_pct ?? 0).toFixed(1)}%`}
                </span>
                <svg width="110" height="26" viewBox="0 0 110 26" style="overflow: visible">
                  <polyline
                    fill="none"
                    stroke="#b4a7e8"
                    stroke-width="1.8"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    points={() =>
                      sparklinePoints(
                        (snap()?.history ?? []).map((h) => h.cpu_pct),
                        110,
                        26
                      )
                    }
                  />
                </svg>
              </div>
            </div>

            <div class="kv-item">
              <span class="kv-key">RSS Memory</span>
              <div class="row" style="justify-content: space-between; gap: 8px">
                <span class="kv-val mono">
                  {() => {
                    const rss = snap()?.current.rss_bytes ?? 0;
                    const lim = props.memoryLimitBytes();
                    return lim > 0 ? `${fmtMem(rss)} / ${fmtMem(lim)}` : fmtMem(rss);
                  }}
                </span>
                <svg width="110" height="26" viewBox="0 0 110 26" style="overflow: visible">
                  <polyline
                    fill="none"
                    stroke="#9ed1b2"
                    stroke-width="1.8"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    points={() =>
                      sparklinePoints(
                        (snap()?.history ?? []).map((h) => h.rss_bytes),
                        110,
                        26
                      )
                    }
                  />
                </svg>
              </div>
            </div>

            <div class="kv-item">
              <span class="kv-key">Network RX / TX</span>
              <span class="kv-val mono">
                {() =>
                  `${fmtMem(snap()?.current.net_rx_bytes ?? 0)} / ${fmtMem(snap()?.current.net_tx_bytes ?? 0)}`
                }
              </span>
            </div>

            <div class="kv-item">
              <span class="kv-key">Disk I/O (R / W)</span>
              <span class="kv-val mono">
                {() =>
                  `${fmtMem(snap()?.current.disk_read_bytes ?? 0)} / ${fmtMem(snap()?.current.disk_write_bytes ?? 0)}`
                }
              </span>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

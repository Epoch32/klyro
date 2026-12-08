import { Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Activity, RefreshCw } from "lucide-react";
import { observatoryApi, type MetricPoint } from "../../api/observatory";

type RangeKey = "1h" | "6h" | "24h" | "7d" | "30d";

function fmtRate(bps: number): string {
  if (bps >= 1024 * 1024) return `${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
  if (bps >= 1024) return `${(bps / 1024).toFixed(0)} KB/s`;
  return `${Math.round(bps)} B/s`;
}

function buildSvgPaths(values: number[], minVal: number, maxVal: number): { line: string; area: string } {
  const w = 360;
  const h = 84;
  if (values.length === 0) return { line: "", area: "" };
  const span = Math.max(0.001, maxVal - minVal);
  const pts = values.map((v, i) => {
    const x = values.length === 1 ? w : (i / (values.length - 1)) * w;
    const norm = Math.max(0, Math.min(1, (v - minVal) / span));
    const y = h - 4 - norm * (h - 10);
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  });
  const line = `M ${pts.join(" L ")}`;
  const area = `${line} L ${w},${h} L 0,${h} Z`;
  return { line, area };
}

function MetricSparkCard(props: {
  title: string;
  color: string;
  points: () => MetricPoint[];
  extract: (p: MetricPoint) => number;
  format: (v: number) => string;
  fixedMax?: number;
}) {
  const vals = () => props.points().map(props.extract);
  const latest = () => {
    const v = vals();
    return v.length > 0 ? v[v.length - 1] : 0;
  };
  const peak = () => {
    const v = vals();
    return v.length > 0 ? Math.max(...v) : 0;
  };
  const avg = () => {
    const v = vals();
    return v.length > 0 ? v.reduce((a, b) => a + b, 0) / v.length : 0;
  };
  const paths = () => {
    const v = vals();
    const maxV = props.fixedMax ?? Math.max(1, peak() * 1.15);
    return buildSvgPaths(v, 0, maxV);
  };

  return (
    <section class="panel" style="padding: 14px 16px">
      <div class="row" style="justify-content: space-between; margin-bottom: 6px">
        <span style="font-weight: 700; font-size: 13px">{props.title}</span>
        <span class="mono" style={`font-weight: 700; color: ${props.color}`}>
          {() => props.format(latest())}
        </span>
      </div>
      <svg
        viewBox="0 0 360 84"
        preserveAspectRatio="none"
        style="width: 100%; height: 84px; display: block; border-radius: 6px; background: rgba(255,255,255,0.02)"
      >
        <path d={() => paths().area} fill={props.color} fill-opacity="0.14" />
        <path d={() => paths().line} fill="none" stroke={props.color} stroke-width="2" />
      </svg>
      <div class="row mono panel-sub" style="justify-content: space-between; margin-top: 6px; font-size: 11px">
        <span>{() => `Avg ${props.format(avg())}`}</span>
        <span>{() => `Peak ${props.format(peak())}`}</span>
      </div>
    </section>
  );
}

export function HistoryTab() {
  const range = signal<RangeKey>("24h");
  const points = signal<MetricPoint[]>([]);
  const loading = signal(true);

  async function refresh(r: RangeKey = range()) {
    loading.set(true);
    try {
      const res = await observatoryApi.history(r);
      points.set(res.points);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load metrics history");
    } finally {
      loading.set(false);
    }
  }

  function pickRange(r: RangeKey) {
    range.set(r);
    void refresh(r);
  }

  void refresh("24h");

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel" style="padding: 14px 18px">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <Activity size={15} color="#b4a7e8" />
            <div>
              <div class="panel-title">Embedded Metrics History (30s Fine · 30d Retention)</div>
              <div class="panel-sub">Zero-overhead local ring buffer persisted across reboots — no Prometheus or Grafana VM required</div>
            </div>
          </div>
          <div class="row" style="gap: 6px">
            <div class="pills">
              {(["1h", "6h", "24h", "7d", "30d"] as RangeKey[]).map((r) => (
                <button
                  type="button"
                  class={() => (range() === r ? "pill active" : "pill")}
                  onClick={() => pickRange(r)}
                >
                  {r}
                </button>
              ))}
            </div>
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
              <RefreshCw size={12} />
            </button>
          </div>
        </div>
      </section>

      <Show
        when={() => points().length > 0}
        fallback={
          <section class="panel">
            <div class="empty">
              {() =>
                loading()
                  ? "Loading embedded metrics history…"
                  : "Collecting first 30-second telemetry samples — refresh in a few seconds."
              }
            </div>
          </section>
        }
      >
        {() => (
          <div class="pool-grid">
            <MetricSparkCard
              title="CPU Utilization"
              color="#b4a7e8"
              points={points}
              extract={(p) => p.cpu_pct}
              format={(v) => `${v.toFixed(1)}%`}
              fixedMax={100}
            />
            <MetricSparkCard
              title="Memory Utilization"
              color="#9ed1b2"
              points={points}
              extract={(p) => p.mem_pct}
              format={(v) => `${v.toFixed(1)}%`}
              fixedMax={100}
            />
            <MetricSparkCard
              title="Network Throughput (RX + TX)"
              color="#8ecae6"
              points={points}
              extract={(p) => p.net_rx_bps + p.net_tx_bps}
              format={fmtRate}
            />
            <MetricSparkCard
              title="Disk I/O Throughput (R + W)"
              color="#f5c28b"
              points={points}
              extract={(p) => p.disk_read_bps + p.disk_write_bps}
              format={fmtRate}
            />
            <MetricSparkCard
              title="Peak Hardware Temperature"
              color="#f29b9b"
              points={points}
              extract={(p) => p.temp_max_c ?? 0}
              format={(v) => (v > 0 ? `${v.toFixed(1)} °C` : "—")}
              fixedMax={100}
            />
            <MetricSparkCard
              title="System Power Draw"
              color="#f7d794"
              points={points}
              extract={(p) => p.watts}
              format={(v) => `${v.toFixed(1)} W`}
            />
          </div>
        )}
      </Show>
    </div>
  );
}

import { computed, For, Show, signal } from "@epoch32/visage";
import { ShieldAlert, ShieldCheck } from "lucide-react";
import type {
  FlowStatus,
  MicrosegPolicyRule,
  ObservedFlow,
  WorkloadEndpoint
} from "../../api/microseg";

interface NodePos {
  id: string;
  ip: string;
  quarantined: boolean;
  hasViolation: boolean;
  x: number;
  y: number;
}

interface EdgeDraw {
  key: string;
  src: string;
  dst: string;
  label: string;
  status: FlowStatus;
  d: string;
  lx: number;
  ly: number;
}

function edgeColor(status: FlowStatus): string {
  if (status === "unexpected") return "#e0859a";
  if (status === "allowed") return "#9ed1b2";
  return "#b4a7e8";
}

export function MicrosegGraph(props: {
  endpoints: () => WorkloadEndpoint[];
  observed: () => ObservedFlow[];
  rules: () => MicrosegPolicyRule[];
  canAct: () => boolean;
  onQuarantine: (workloadId: string, quarantined: boolean) => void;
}) {
  const selected = signal<string | null>(null);

  const layout = computed(() => {
    const eps = props.endpoints();
    const obs = props.observed();
    const rls = props.rules().filter((r) => r.enabled);

    const names = new Map<string, { ip: string; quarantined: boolean }>();
    for (const ep of eps) {
      names.set(ep.workload_id, { ip: ep.ip, quarantined: ep.quarantined });
    }
    for (const f of obs) {
      if (!names.has(f.src_workload)) names.set(f.src_workload, { ip: "", quarantined: false });
      if (!names.has(f.dst_workload)) names.set(f.dst_workload, { ip: "", quarantined: false });
    }
    for (const r of rls) {
      if (r.src_workload !== "*" && !names.has(r.src_workload)) {
        names.set(r.src_workload, { ip: "", quarantined: false });
      }
      if (r.dst_workload !== "*" && !names.has(r.dst_workload)) {
        names.set(r.dst_workload, { ip: "", quarantined: false });
      }
    }

    const unexpectedSources = new Set(
      obs.filter((f) => f.status === "unexpected").map((f) => f.src_workload)
    );

    const ids = Array.from(names.keys()).sort();
    const cx = 360;
    const cy = 155;
    const rx = ids.length <= 2 ? 170 : 245;
    const ry = ids.length <= 2 ? 40 : 108;

    const nodes: NodePos[] = ids.map((id, idx) => {
      const info = names.get(id)!;
      const angle = ids.length === 1 ? 0 : (idx / ids.length) * Math.PI * 2 - Math.PI / 2;
      return {
        id,
        ip: info.ip,
        quarantined: info.quarantined,
        hasViolation: unexpectedSources.has(id),
        x: Math.round(cx + Math.cos(angle) * rx),
        y: Math.round(cy + Math.sin(angle) * ry)
      };
    });

    const posMap = new Map(nodes.map((n) => [n.id, n]));
    const edgeMap = new Map<string, { src: string; dst: string; label: string; status: FlowStatus }>();

    for (const r of rls) {
      if (r.src_workload === "*" || r.dst_workload === "*") continue;
      const label = r.dst_port > 0 ? `${r.protocol}/${r.dst_port}` : r.protocol;
      const key = `${r.src_workload}->${r.dst_workload}:${label}`;
      edgeMap.set(key, {
        src: r.src_workload,
        dst: r.dst_workload,
        label,
        status: "allowed"
      });
    }
    for (const f of obs) {
      const label = f.dst_port > 0 ? `${f.protocol}/${f.dst_port}` : f.protocol;
      const key = `${f.src_workload}->${f.dst_workload}:${label}`;
      edgeMap.set(key, {
        src: f.src_workload,
        dst: f.dst_workload,
        label,
        status: f.status
      });
    }

    const edges: EdgeDraw[] = [];
    let idx = 0;
    for (const [key, e] of edgeMap) {
      const a = posMap.get(e.src);
      const b = posMap.get(e.dst);
      if (!a || !b || a.id === b.id) continue;
      const mx = (a.x + b.x) / 2;
      const my = (a.y + b.y) / 2;
      const dx = b.x - a.x;
      const dy = b.y - a.y;
      const len = Math.hypot(dx, dy) || 1;
      const curve = 22 + (idx % 3) * 10;
      const cpx = mx - (dy / len) * curve;
      const cpy = my + (dx / len) * curve;
      edges.push({
        key,
        src: e.src,
        dst: e.dst,
        label: e.label,
        status: e.status,
        d: `M ${a.x} ${a.y} Q ${Math.round(cpx)} ${Math.round(cpy)} ${b.x} ${b.y}`,
        lx: Math.round((a.x + 2 * cpx + b.x) / 4),
        ly: Math.round((a.y + 2 * cpy + b.y) / 4)
      });
      idx += 1;
    }

    return { nodes, edges };
  });

  const selectedNode = computed(() =>
    layout().nodes.find((n) => n.id === selected()) ?? null
  );

  return (
    <section class="panel">
      <div class="panel-header" style="margin-bottom: 8px">
        <div>
          <div class="panel-title">East-West Workload Traffic Map</div>
          <div class="panel-sub">
            Click any workload node to inspect its connections or toggle instant quarantine.
          </div>
        </div>
        <div class="row" style="gap: 10px; font-size: 12px">
          <span class="badge badge-ok">Allowed</span>
          <span class="badge badge-muted">Learned</span>
          <span class="badge badge-rose">Unexpected</span>
        </div>
      </div>

      <Show
        when={() => layout().nodes.length > 0}
        fallback={
          <div class="empty">
            No managed workloads discovered yet. Deploy workloads on SDN to visualize east-west
            traffic flows.
          </div>
        }
      >
        {() => (
          <>
            <div style="width: 100%; overflow-x: auto; border-radius: 10px; background: var(--surface-2); border: 1px solid var(--border)">
              <svg
                viewBox="0 0 720 310"
                style="width: 100%; min-width: 520px; height: 290px; display: block"
              >
                <defs>
                  <marker id="zt-arr-ok" markerWidth="8" markerHeight="6" refX="14" refY="3" orient="auto">
                    <polygon points="0 0, 8 3, 0 6" fill="#9ed1b2" />
                  </marker>
                  <marker id="zt-arr-obs" markerWidth="8" markerHeight="6" refX="14" refY="3" orient="auto">
                    <polygon points="0 0, 8 3, 0 6" fill="#b4a7e8" />
                  </marker>
                  <marker id="zt-arr-bad" markerWidth="8" markerHeight="6" refX="14" refY="3" orient="auto">
                    <polygon points="0 0, 8 3, 0 6" fill="#e0859a" />
                  </marker>
                </defs>

                <For<EdgeDraw> each={() => layout().edges} by={(e) => `${e.key}:${e.status}`}>
                  {(e) => {
                    const color = edgeColor(e.status);
                    const marker =
                      e.status === "unexpected"
                        ? "url(#zt-arr-bad)"
                        : e.status === "allowed"
                          ? "url(#zt-arr-ok)"
                          : "url(#zt-arr-obs)";
                    return (
                      <g
                        opacity={() =>
                          !selected() || selected() === e.src || selected() === e.dst ? 0.95 : 0.18
                        }
                      >
                        <path
                          d={e.d}
                          fill="none"
                          stroke={color}
                          stroke-width={e.status === "unexpected" ? "2.4" : "1.8"}
                          stroke-dasharray={e.status === "allowed" ? "" : "5 4"}
                          marker-end={marker}
                        />
                        <rect
                          x={e.lx - 28}
                          y={e.ly - 9}
                          width="56"
                          height="16"
                          rx="4"
                          fill="#181926"
                          stroke={color}
                          stroke-width="0.8"
                        />
                        <text
                          x={e.lx}
                          y={e.ly + 3}
                          text-anchor="middle"
                          fill={color}
                          font-size="9.5"
                          font-family="monospace"
                        >
                          {e.label}
                        </text>
                      </g>
                    );
                  }}
                </For>

                <For<NodePos>
                  each={() => layout().nodes}
                  by={(n) => `${n.id}:${n.ip}:${n.quarantined}:${n.hasViolation}`}
                >
                  {(n) => {
                    const ring = n.quarantined
                      ? "#e0859a"
                      : n.hasViolation
                        ? "#e8c49e"
                        : "#b4a7e8";
                    return (
                      <g
                        style="cursor: pointer"
                        onClick={() => selected.set(selected() === n.id ? null : n.id)}
                      >
                        <rect
                          x={n.x - 56}
                          y={n.y - 20}
                          width="112"
                          height="40"
                          rx="10"
                          fill={n.quarantined ? "rgba(224,133,154,0.16)" : "#1e2030"}
                          stroke={ring}
                          stroke-width={() => (selected() === n.id ? "2.6" : "1.4")}
                        />
                        <text
                          x={n.x}
                          y={n.y - 3}
                          text-anchor="middle"
                          fill="#cad3f5"
                          font-size="11.5"
                          font-weight="700"
                          font-family="monospace"
                        >
                          {n.id.length > 14 ? `${n.id.slice(0, 13)}…` : n.id}
                        </text>
                        <text
                          x={n.x}
                          y={n.y + 12}
                          text-anchor="middle"
                          fill="#a5adcb"
                          font-size="9.5"
                          font-family="monospace"
                        >
                          {n.quarantined ? "QUARANTINED" : n.ip || "SDN"}
                        </text>
                      </g>
                    );
                  }}
                </For>
              </svg>
            </div>

            <Show when={() => Boolean(selectedNode())}>
              {() => (
                <div
                  class="row"
                  style="justify-content: space-between; margin-top: 10px; padding: 8px 12px; border-radius: 8px; background: var(--surface-2); flex-wrap: wrap; gap: 10px"
                >
                  <div class="row" style="gap: 10px; align-items: center">
                    <span class="mono" style="font-weight: 700">
                      {() => selectedNode()?.id ?? ""}
                    </span>
                    <span class="panel-sub mono">{() => selectedNode()?.ip || "no IP"}</span>
                    <Show when={() => Boolean(selectedNode()?.quarantined)}>
                      {() => <span class="badge badge-rose">Quarantined</span>}
                    </Show>
                  </div>
                  <div class="row" style="gap: 8px">
                    <Show when={props.canAct}>
                      {() => {
                        const n = selectedNode();
                        if (!n) return null;
                        return (
                          <button
                            type="button"
                            class={n.quarantined ? "btn btn-sm" : "btn btn-danger btn-sm"}
                            onClick={() => props.onQuarantine(n.id, !n.quarantined)}
                          >
                            {n.quarantined ? <ShieldCheck size={12} /> : <ShieldAlert size={12} />}
                            <span>{n.quarantined ? "Release Quarantine" : "Quarantine Workload"}</span>
                          </button>
                        );
                      }}
                    </Show>
                    <button
                      type="button"
                      class="btn btn-ghost btn-sm"
                      onClick={() => selected.set(null)}
                    >
                      Clear Selection
                    </button>
                  </div>
                </div>
              )}
            </Show>
          </>
        )}
      </Show>
    </section>
  );
}

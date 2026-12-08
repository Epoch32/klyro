import { computed, For, Show, type WritableSignal } from "@epoch32/visage";
import { Check, ShieldAlert } from "lucide-react";
import {
  type MicrosegOverview,
  type MicrosegViolation,
  type ObservedFlow,
  microsegApi
} from "../../api/microseg";
import { canOperate, fmtMem, isAdmin } from "../../store";

function fmtTime(ms: number): string {
  return ms ? new Date(ms).toLocaleTimeString() : "—";
}

/** Unresolved unexpected east-west flows with Allow / Quarantine responses. */
export function MicrosegViolationsPanel(props: {
  data: WritableSignal<MicrosegOverview | null>;
  allowViolation: (v: MicrosegViolation) => Promise<void>;
  toggleQuarantine: (workloadId: string, quarantined: boolean) => Promise<void>;
}) {
  const data = props.data;
  const allowViolation = props.allowViolation;
  const toggleQuarantine = props.toggleQuarantine;
  const activeViolations = computed(() =>
    (data()?.config.violations ?? []).filter((v) => !v.resolved)
  );

  return (
    <>
      <Show when={() => activeViolations().length > 0}>
        {() => (
          <section
            class="panel"
            style="border-color: rgba(224, 133, 154, 0.45); background: rgba(224, 133, 154, 0.06)"
          >
            <div class="panel-header">
              <div class="row" style="gap: 8px; align-items: center">
                <ShieldAlert size={15} color="#e0859a" />
                <span class="panel-title">Unexpected Lateral Flows</span>
                <span class="badge badge-rose">{() => activeViolations().length}</span>
              </div>
              <Show when={isAdmin}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onClick={async () => {
                      const res = await microsegApi.clearViolations();
                      data.set(res.overview);
                    }}
                  >
                    Clear Log
                  </button>
                )}
              </Show>
            </div>

            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Time</th>
                    <th>Source</th>
                    <th>Destination</th>
                    <th>Service</th>
                    <th>Action</th>
                    <th style="text-align: right">Response</th>
                  </tr>
                </thead>
                <tbody>
                  <For<MicrosegViolation> each={activeViolations} by={(v) => v.id}>
                    {(v) => (
                      <tr>
                        <td class="mono">{fmtTime(v.ts_ms)}</td>
                        <td class="mono" style="font-weight: 700">{v.src_workload}</td>
                        <td class="mono">{v.dst_workload}</td>
                        <td class="mono">
                          {v.dst_port > 0 ? `${v.protocol}/${v.dst_port}` : v.protocol}
                        </td>
                        <td>
                          <span class={v.action_taken === "blocked" ? "badge badge-rose" : "badge badge-warn"}>
                            {v.action_taken}
                          </span>
                        </td>
                        <td style="text-align: right">
                          <div class="row" style="justify-content: flex-end; gap: 6px">
                            <Show when={isAdmin}>
                              {() => (
                                <button
                                  type="button"
                                  class="btn btn-sm"
                                  onClick={() => void allowViolation(v)}
                                >
                                  <Check size={12} />
                                  <span>Allow Flow</span>
                                </button>
                              )}
                            </Show>
                            <Show when={canOperate}>
                              {() => (
                                <button
                                  type="button"
                                  class="btn btn-danger btn-sm"
                                  onClick={() => void toggleQuarantine(v.src_workload, true)}
                                >
                                  <ShieldAlert size={12} />
                                  <span>Quarantine</span>
                                </button>
                              )}
                            </Show>
                          </div>
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </section>
        )}
      </Show>
    </>
  );
}

/** Live workload-to-workload flows discovered via conntrack, with quick Allow actions. */
export function MicrosegObservedPanel(props: {
  data: WritableSignal<MicrosegOverview | null>;
  allowFlowQuick: (f: ObservedFlow) => Promise<void>;
}) {
  const data = props.data;
  const allowFlowQuick = props.allowFlowQuick;

  return (
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Observed East-West Flows</div>
            <div class="panel-sub">Live workload-to-workload connections discovered by conntrack.</div>
          </div>
          <Show when={() => isAdmin() && (data()?.config.observed.length ?? 0) > 0}>
            {() => (
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={async () => {
                  const res = await microsegApi.clearObserved();
                  data.set(res.overview);
                }}
              >
                Reset Learned Flows
              </button>
            )}
          </Show>
        </div>

        <div class="table-wrap">
          <table class="tbl">
            <thead>
              <tr>
                <th>Source</th>
                <th>Destination</th>
                <th>Service</th>
                <th>Hits</th>
                <th>Traffic</th>
                <th>Status</th>
                <th style="text-align: right">Action</th>
              </tr>
            </thead>
            <tbody>
              <For<ObservedFlow>
                each={() => data()?.config.observed ?? []}
                by={(f) => `${f.id}:${f.status}:${f.hits}`}
                fallback={
                  <tr>
                    <td colSpan={7}>
                      <div class="empty">
                        No east-west flows observed yet. Enable Learn Mode and click Scan Conntrack.
                      </div>
                    </td>
                  </tr>
                }
              >
                {(f) => (
                  <tr>
                    <td class="mono" style="font-weight: 700">{f.src_workload}</td>
                    <td class="mono">{f.dst_workload}</td>
                    <td class="mono">
                      {f.dst_port > 0 ? `${f.protocol}/${f.dst_port}` : f.protocol}
                    </td>
                    <td class="mono">{f.hits}</td>
                    <td class="mono">{f.bytes > 0 ? fmtMem(f.bytes) : "—"}</td>
                    <td>
                      <span
                        class={
                          f.status === "allowed"
                            ? "badge badge-ok"
                            : f.status === "unexpected"
                              ? "badge badge-rose"
                              : "badge badge-muted"
                        }
                      >
                        {f.status}
                      </span>
                    </td>
                    <td style="text-align: right">
                      <Show when={() => isAdmin() && f.status !== "allowed"}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-sm"
                            onClick={() => void allowFlowQuick(f)}
                          >
                            <Check size={12} />
                            <span>Allow</span>
                          </button>
                        )}
                      </Show>
                    </td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </div>
      </section>
  );
}

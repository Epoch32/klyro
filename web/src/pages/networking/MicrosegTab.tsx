import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Code2, Lock, Plus, RefreshCw, ShieldCheck, Trash2 } from "lucide-react";
import {
  type MicrosegMode,
  type MicrosegOverview,
  type MicrosegPolicyRule,
  type MicrosegViolation,
  type ObservedFlow,
  microsegApi
} from "../../api/microseg";
import { askConfirm } from "../../components/ConfirmDialog";
import { canOperate, isAdmin, networkingRev } from "../../store";
import { MicrosegGraph } from "./MicrosegGraph";
import { MicrosegObservedPanel, MicrosegViolationsPanel } from "./MicrosegTables";

const MODES: Array<{ value: MicrosegMode; label: string; hint: string }> = [
  { value: "off", label: "Off", hint: "No east-west learning or enforcement" },
  { value: "learning", label: "Learn Mode", hint: "Passively maps live workload flows" },
  { value: "audit", label: "Audit", hint: "Alerts on unexpected flows without dropping" },
  { value: "enforce", label: "Enforce", hint: "Default-deny east-west via identity nftables" }
];

export function MicrosegTab() {
  const data = signal<MicrosegOverview | null>(null);
  const busy = signal(false);
  const showNft = signal(false);

  // Manual identity rule form
  const newSrc = signal("*");
  const newDst = signal("");
  const newProto = signal("tcp");
  const newPort = signal("");
  const newComment = signal("");

  async function load() {
    try {
      const res = await microsegApi.get();
      data.set(res);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load Zero-Trust microsegmentation");
    }
  }

  effect(() => {
    void networkingRev();
    void load();
  });

  const endpointIds = computed(() => (data()?.endpoints ?? []).map((e) => e.workload_id));

  async function changeMode(mode: MicrosegMode) {
    if (mode === "enforce") {
      const rulesCount = data()?.stats.allowed_rules ?? 0;
      const ok = await askConfirm({
        title: "Enable Zero-Trust Enforcement?",
        description:
          rulesCount === 0
            ? "You currently have 0 allow rules! Enforcing now will block all east-west workload-to-workload traffic until you allow flows (host gateway, DNS, and internet remain unaffected)."
            : `Enforce default-deny east-west isolation with ${rulesCount} identity allow rule(s). Unmatched workload-to-workload flows will be dropped and alerted.`,
        confirmLabel: "Enable Enforce",
        danger: rulesCount === 0
      });
      if (!ok) return;
    }
    busy.set(true);
    try {
      const res = await microsegApi.setMode(mode);
      data.set(res.overview);
      if (res.apply_warning) {
        toast.info(`Mode saved (${mode}): ${res.apply_warning}`);
      } else {
        toast.success(`Zero-Trust mode set to ${mode}`);
      }
    } catch (err: any) {
      toast.error(err?.message || "Failed to switch mode");
    } finally {
      busy.set(false);
    }
  }

  async function toggleAlerts(checked: boolean) {
    const mode = data()?.config.mode ?? "off";
    try {
      const res = await microsegApi.setMode(mode, checked);
      data.set(res.overview);
      toast.success(checked ? "Alert Hub notifications enabled" : "Violation alerts muted");
    } catch (err: any) {
      toast.error(err?.message || "Failed to update alert setting");
    }
  }

  async function runLockdown(enforce: boolean) {
    const obsCount = data()?.stats.observed_flows ?? 0;
    const ok = await askConfirm({
      title: enforce
        ? "Lock Down & Enforce Observed Flows?"
        : "Promote Observed Flows & Enter Audit Mode?",
      description: `Promotes all ${obsCount} observed east-west flow(s) into identity-based allow rules and switches Zero-Trust to ${enforce ? "Enforce" : "Audit"} mode.`,
      confirmLabel: enforce ? "Lock Down & Enforce" : "Promote & Audit"
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await microsegApi.lockdown(enforce);
      data.set(res.overview);
      toast.success(
        `Promoted ${res.added_rules} flow(s) into identity rules (${enforce ? "Enforce" : "Audit"})`
      );
      if (res.apply_warning) toast.info(res.apply_warning);
    } catch (err: any) {
      toast.error(err?.message || "Lockdown failed");
    } finally {
      busy.set(false);
    }
  }

  async function scanNow() {
    busy.set(true);
    try {
      const res = await microsegApi.scanNow();
      data.set(res.overview);
      toast.info(
        res.new_violations > 0
          ? `Scan complete: ${res.new_violations} unexpected flow(s) detected`
          : `Scan complete: ${res.overview.stats.observed_flows} east-west flow(s) mapped`
      );
    } catch (err: any) {
      toast.error(err?.message || "Conntrack scan failed");
    } finally {
      busy.set(false);
    }
  }

  async function submitRule(e: Event) {
    e.preventDefault();
    const src = newSrc().trim();
    const dst = newDst().trim();
    if (!src || !dst) {
      toast.error("Source and destination workload IDs (or '*') are required");
      return;
    }
    const port = newPort().trim() ? Number.parseInt(newPort().trim(), 10) : 0;
    if (Number.isNaN(port) || port < 0 || port > 65535) {
      toast.error("Port must be 0 (any) or 1–65535");
      return;
    }
    busy.set(true);
    try {
      const res = await microsegApi.addRule({
        src_workload: src,
        dst_workload: dst,
        protocol: newProto(),
        dst_port: port,
        comment: newComment().trim()
      });
      data.set(res.overview);
      newDst.set("");
      newPort.set("");
      newComment.set("");
      toast.success(`Allowed ${src} → ${dst}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to add allow rule");
    } finally {
      busy.set(false);
    }
  }

  async function allowFlowQuick(flow: ObservedFlow) {
    try {
      const res = await microsegApi.addRule({
        src_workload: flow.src_workload,
        dst_workload: flow.dst_workload,
        protocol: flow.protocol,
        dst_port: flow.dst_port,
        comment: "Promoted from observed flow"
      });
      data.set(res.overview);
      toast.success(`Allowed ${flow.src_workload} → ${flow.dst_workload}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to allow flow");
    }
  }

  async function allowViolation(v: MicrosegViolation) {
    try {
      const res = await microsegApi.allowViolation(v.id);
      data.set(res.overview);
      toast.success(`Approved ${v.src_workload} → ${v.dst_workload} and updated nftables`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to approve flow");
    }
  }

  async function toggleQuarantine(workloadId: string, quarantined: boolean) {
    if (quarantined) {
      const ok = await askConfirm({
        title: `Quarantine '${workloadId}' immediately?`,
        description:
          "Drops all east-west and forwarded network packets to and from this workload via nftables until released.",
        confirmLabel: "Quarantine Now",
        danger: true
      });
      if (!ok) return;
    }
    try {
      const res = await microsegApi.setQuarantine(workloadId, quarantined);
      data.set(res.overview);
      toast.success(
        quarantined
          ? `Quarantined '${workloadId}'`
          : `Released '${workloadId}' from quarantine`
      );
      if (res.apply_warning) toast.info(res.apply_warning);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update quarantine state");
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      {/* Mode Control & Lockdown Header */}
      <section class="panel">
        <div class="panel-header" style="flex-wrap: wrap; gap: 12px">
          <div>
            <div class="row" style="gap: 8px; align-items: center">
              <ShieldCheck size={16} color="#9ed1b2" />
              <span class="panel-title">Learning-Mode Zero-Trust Microsegmentation</span>
              <span
                class={() => {
                  const m = data()?.config.mode ?? "off";
                  if (m === "enforce") return "badge badge-ok";
                  if (m === "audit") return "badge badge-warn";
                  if (m === "learning") return "badge badge-muted";
                  return "badge badge-muted";
                }}
              >
                {() => (data()?.config.mode ?? "off").toUpperCase()}
              </span>
            </div>
            <div class="panel-sub">
              Observe live east-west workload flows via kernel conntrack, then lock down to
              identity-based nftables rules that stay synced automatically as IPs change.
            </div>
          </div>

          <div class="row" style="gap: 8px; flex-wrap: wrap">
            <Show when={canOperate}>
              {() => (
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={busy}
                  onClick={() => void scanNow()}
                >
                  <RefreshCw size={13} />
                  <span>Scan Conntrack</span>
                </button>
              )}
            </Show>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  disabled={busy}
                  onClick={() => void runLockdown(true)}
                >
                  <Lock size={13} />
                  <span>Lock Down Observed Flows</span>
                </button>
              )}
            </Show>
          </div>
        </div>

        <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 12px; margin-top: 8px">
          <div class="pills" style="flex-wrap: wrap">
            {MODES.map((m) => (
              <button
                type="button"
                title={m.hint}
                disabled={() => !isAdmin() || busy()}
                class={() => (data()?.config.mode === m.value ? "pill active" : "pill")}
                onClick={() => void changeMode(m.value)}
              >
                {m.label}
              </button>
            ))}
          </div>

          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              type="checkbox"
              disabled={() => !isAdmin()}
              checked={() => data()?.config.alert_on_violation ?? true}
              onChange={(e: Event) =>
                void toggleAlerts((e.target as HTMLInputElement).checked)
              }
            />
            <span class="panel-sub">Push unexpected lateral flows to Alert Hub</span>
          </label>
        </div>

        <Show when={() => Boolean(data()?.last_error)}>
          {() => (
            <div class="alert alert-err" style="margin-top: 10px">
              {() => data()?.last_error ?? ""}
            </div>
          )}
        </Show>
      </section>

      {/* Summary Stat Strip */}
      <section class="stat-strip">
        <div class="stat-tile">
          <span class="stat-label">Managed Endpoints</span>
          <span class="stat-val mono">{() => data()?.stats.total_endpoints ?? 0}</span>
          <span class="stat-hint">SDN workloads</span>
        </div>
        <div class="stat-tile">
          <span class="stat-label">Identity Allow Rules</span>
          <span class="stat-val mono">{() => data()?.stats.allowed_rules ?? 0}</span>
          <span class="stat-hint">Active east-west permits</span>
        </div>
        <div class="stat-tile">
          <span class="stat-label">Observed Flows</span>
          <span class="stat-val mono">{() => data()?.stats.observed_flows ?? 0}</span>
          <span class="stat-hint">Mapped from conntrack</span>
        </div>
        <div class="stat-tile">
          <span class="stat-label">Violations / Quarantined</span>
          <span class="stat-val mono">
            {() =>
              `${data()?.stats.active_violations ?? 0} / ${data()?.stats.quarantined_count ?? 0}`
            }
          </span>
          <span class="stat-hint">
            {() => (data()?.applied ? "nftables enforced" : "Monitor / standby")}
          </span>
        </div>
      </section>

      {/* Live Topology SVG Graph */}
      <MicrosegGraph
        endpoints={() => data()?.endpoints ?? []}
        observed={() => data()?.config.observed ?? []}
        rules={() => data()?.config.rules ?? []}
        canAct={canOperate}
        onQuarantine={(id, q) => void toggleQuarantine(id, q)}
      />

      <MicrosegViolationsPanel
        data={data}
        allowViolation={allowViolation}
        toggleQuarantine={toggleQuarantine}
      />

      {/* Identity Allow Rules */}
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Identity Allow Rules</div>
            <div class="panel-sub">
              Rules bind to workload names (or `*` wildcard) and auto-recompile when SDN IPs change.
            </div>
          </div>
        </div>

        <Show when={isAdmin}>
          {() => (
            <form
              class="row"
              style="gap: 8px; flex-wrap: wrap; margin-bottom: 12px"
              onSubmit={(e) => void submitRule(e)}
            >
              <input
                class="input mono"
                style="flex: 1; min-width: 130px"
                list="zt-workloads"
                placeholder="Source workload or *"
                value={newSrc}
                onInput={(e: Event) => newSrc.set((e.target as HTMLInputElement).value)}
              />
              <input
                class="input mono"
                style="flex: 1; min-width: 130px"
                list="zt-workloads"
                placeholder="Dest workload or *"
                value={newDst}
                onInput={(e: Event) => newDst.set((e.target as HTMLInputElement).value)}
              />
              <select
                class="input mono"
                style="width: 96px"
                value={newProto}
                onChange={(e: Event) => newProto.set((e.target as HTMLSelectElement).value)}
              >
                <option value="tcp">tcp</option>
                <option value="udp">udp</option>
                <option value="both">both</option>
                <option value="icmp">icmp</option>
              </select>
              <input
                class="input mono"
                style="width: 100px"
                type="number"
                min={0}
                max={65535}
                placeholder="Port (0=any)"
                value={newPort}
                onInput={(e: Event) => newPort.set((e.target as HTMLInputElement).value)}
              />
              <input
                class="input"
                style="flex: 1; min-width: 130px"
                placeholder="Comment"
                value={newComment}
                onInput={(e: Event) => newComment.set((e.target as HTMLInputElement).value)}
              />
              <button type="submit" class="btn btn-primary btn-sm" disabled={busy}>
                <Plus size={13} />
                <span>Allow</span>
              </button>
              <datalist id="zt-workloads">
                <option value="*" />
                <For<string> each={endpointIds} by={(id) => id}>
                  {(id) => <option value={id} />}
                </For>
              </datalist>
            </form>
          )}
        </Show>

        <div class="table-wrap">
          <table class="tbl">
            <thead>
              <tr>
                <th>Source</th>
                <th>Destination</th>
                <th>Service</th>
                <th>Origin</th>
                <th>Comment</th>
                <th style="text-align: right">Actions</th>
              </tr>
            </thead>
            <tbody>
              <For<MicrosegPolicyRule>
                each={() => data()?.config.rules ?? []}
                by={(r) => `${r.id}:${r.enabled}`}
                fallback={
                  <tr>
                    <td colSpan={6}>
                      <div class="empty">
                        No identity allow rules yet. Run Learn Mode and click Lock Down Observed
                        Flows, or add a rule above.
                      </div>
                    </td>
                  </tr>
                }
              >
                {(r) => (
                  <tr style={r.enabled ? "" : "opacity: 0.5"}>
                    <td class="mono" style="font-weight: 700">{r.src_workload}</td>
                    <td class="mono">{r.dst_workload}</td>
                    <td class="mono">
                      {r.dst_port > 0 ? `${r.protocol}/${r.dst_port}` : `${r.protocol}/any`}
                    </td>
                    <td>
                      <span class={r.learned ? "badge badge-ok" : "badge badge-muted"}>
                        {r.learned ? "learned" : "manual"}
                      </span>
                    </td>
                    <td class="panel-sub">{r.comment || "—"}</td>
                    <td style="text-align: right">
                      <Show when={isAdmin}>
                        {() => (
                          <div class="row" style="justify-content: flex-end; gap: 6px">
                            <button
                              type="button"
                              class="btn btn-ghost btn-sm"
                              onClick={async () => {
                                const res = await microsegApi.toggleRule(r.id, !r.enabled);
                                data.set(res.overview);
                              }}
                            >
                              {r.enabled ? "Disable" : "Enable"}
                            </button>
                            <button
                              type="button"
                              class="btn btn-ghost btn-icon"
                              title="Delete rule"
                              onClick={async () => {
                                const res = await microsegApi.deleteRule(r.id);
                                data.set(res.overview);
                              }}
                            >
                              <Trash2 size={13} color="#e0859a" />
                            </button>
                          </div>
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

      <MicrosegObservedPanel data={data} allowFlowQuick={allowFlowQuick} />

      {/* Compiled nftables Preview */}
      <section class="panel">
        <div class="panel-header" style="margin-bottom: 0">
          <div class="row" style="gap: 8px; align-items: center">
            <Code2 size={15} color="#b4a7e8" />
            <span class="panel-title">Compiled Identity `nftables` Preview</span>
          </div>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            onClick={() => showNft.update((v) => !v)}
          >
            {() => (showNft() ? "Hide Ruleset" : "Inspect Ruleset")}
          </button>
        </div>
        <Show when={showNft}>
          {() => (
            <pre class="code-box mono" style="margin-top: 12px">
              {() => data()?.nft_preview || "# No ruleset rendered"}
            </pre>
          )}
        </Show>
      </section>
    </div>
  );
}

import { For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Play } from "lucide-react";
import {
  rbacApi,
  type Decision,
  type PermissionDef,
  type ProjectRecord,
  type RbacAuditEntry,
  type ResourceKind,
  type TraceEntry
} from "../../api/rbac";
import { fmtTime } from "../../utils/format";
import { bindSelectValue } from "../../utils/selectSync";

interface Props {
  projects: WritableSignal<ProjectRecord[]>;
  permissions: WritableSignal<PermissionDef[]>;
  auditEntries: WritableSignal<RbacAuditEntry[]>;
}

export function RbacSimulatorTab(props: Props) {
  const username = signal("alice");
  const legacyRole = signal<"viewer" | "operator" | "admin">("viewer");
  const permission = signal("databases:credentials.read");
  const resourceKind = signal<ResourceKind>("database");
  const resourceId = signal("orders-pg");
  const projectId = signal("");
  const sourceIp = signal("10.0.0.5");
  const atIso = signal("");
  const running = signal(false);
  const decision = signal<Decision | null>(null);

  async function runSim(e: Event) {
    e.preventDefault();
    running.set(true);
    try {
      const parsedAt = atIso().trim() ? Date.parse(atIso()) : undefined;
      const dec = await rbacApi.simulate({
        subject: {
          username: username().trim(),
          groups: [],
          legacy_role: legacyRole(),
          source_ip: sourceIp().trim() || undefined
        },
        permission: permission().trim(),
        resource_kind: resourceKind(),
        resource_id: resourceId().trim() || undefined,
        project_id: projectId().trim() || undefined,
        now_ms: parsedAt && Number.isFinite(parsedAt) ? parsedAt : undefined
      });
      decision.set(dec);
    } catch (err: any) {
      toast.error(err?.message || "Simulation failed");
    } finally {
      running.set(false);
    }
  }

  return (
    <div style="display: grid; gap: 14px">
      <form class="panel" style="gap: 12px" onSubmit={(e) => void runSim(e)}>
        <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
          <div>
            <div class="panel-title">Policy Simulator &amp; Trace</div>
            <div class="panel-sub">
              Test any user, IP, resource, and timestamp against active bindings, denials, delegations, and time gates.
            </div>
          </div>
          <button type="submit" class="btn btn-primary btn-sm" disabled={running}>
            <Play size={12} /> {() => (running() ? "Evaluating…" : "Simulate")}
          </button>
        </div>

        <div class="form-grid">
          <label class="field">
            <span>Username</span>
            <input
              class="input mono"
              value={username}
              onInput={(e) => username.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Legacy Base Role</span>
            <select
              class="input"
              value={legacyRole}
              onChange={(e) => legacyRole.set((e.target as HTMLSelectElement).value as any)}
            >
              <option value="viewer">viewer</option>
              <option value="operator">operator</option>
              <option value="admin">admin</option>
            </select>
          </label>
          <label class="field">
            <span>Permission</span>
            <input
              class="input mono"
              list="rbac-perm-list"
              value={permission}
              onInput={(e) => permission.set((e.target as HTMLInputElement).value)}
            />
            <datalist id="rbac-perm-list">
              <For<PermissionDef> each={props.permissions} by={(p) => p.id}>
                {(p) => <option value={p.id} />}
              </For>
            </datalist>
          </label>
          <label class="field">
            <span>Resource Kind</span>
            <select
              class="input"
              value={resourceKind}
              onChange={(e) => resourceKind.set((e.target as HTMLSelectElement).value as ResourceKind)}
            >
              <option value="database">database</option>
              <option value="workload">workload</option>
              <option value="route">route</option>
              <option value="secret">secret</option>
              <option value="host">host</option>
              <option value="project">project</option>
              <option value="rbac">rbac</option>
              <option value="any">any</option>
            </select>
          </label>
          <label class="field">
            <span>Resource ID</span>
            <input
              class="input mono"
              value={resourceId}
              onInput={(e) => resourceId.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Project Override (optional)</span>
            <select
              class="input mono"
              ref={bindSelectValue(projectId, props.projects)}
              onChange={(e) => projectId.set((e.target as HTMLSelectElement).value)}
            >
              <option value="">(auto-resolve from resource)</option>
              <For<ProjectRecord> each={props.projects} by={(p) => p.id}>
                {(p) => <option value={p.id}>{p.id}</option>}
              </For>
            </select>
          </label>
          <label class="field">
            <span>Source IP (optional)</span>
            <input
              class="input mono"
              value={sourceIp}
              onInput={(e) => sourceIp.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Simulated Time (optional)</span>
            <input
              class="input mono"
              type="datetime-local"
              value={atIso}
              onInput={(e) => atIso.set((e.target as HTMLInputElement).value)}
            />
          </label>
        </div>

        <Show when={decision}>
          {(d: Decision) => (
            <div style="display: grid; gap: 8px; padding: 12px; border: 1px solid var(--border); border-radius: 10px; background: var(--bg)">
              <div class="row" style="gap: 8px; flex-wrap: wrap">
                <span
                  class={
                    d.allowed
                      ? "badge badge-sage"
                      : d.time_gate_blocked
                        ? "badge badge-peach"
                        : "badge badge-rose"
                  }
                >
                  {d.allowed ? "ALLOWED" : d.time_gate_blocked ? "TIME-GATED" : "DENIED"}
                </span>
                <span class="mono">{d.reason}</span>
              </div>
              <div style="display: grid; gap: 4px">
                <For<TraceEntry> each={() => d.trace} by={(t) => `${t.source}:${t.outcome}:${t.detail}`}>
                  {(t) => (
                    <div class="mono panel-sub" style="font-size: 11.5px">
                      [{t.outcome}] {t.source} — {t.detail}
                    </div>
                  )}
                </For>
              </div>
            </div>
          )}
        </Show>
      </form>

      <section class="panel" style="gap: 10px">
        <div class="panel-title">RBAC Audit Log</div>
        <Show
          when={() => props.auditEntries().length > 0}
          fallback={<div class="panel-sub">No RBAC audit events recorded yet.</div>}
        >
          {() => (
            <div class="table-shell">
              <table class="table">
                <thead>
                  <tr>
                    <th>Time</th>
                    <th>Actor</th>
                    <th>Action</th>
                    <th>Target</th>
                    <th>Decision</th>
                    <th>Reason</th>
                  </tr>
                </thead>
                <tbody>
                  <For<RbacAuditEntry> each={props.auditEntries} by={(a) => `${a.id}:${a.timestamp_ms}`}>
                    {(a) => (
                      <tr>
                        <td class="mono" style="white-space: nowrap">{fmtTime(new Date(a.timestamp_ms))}</td>
                        <td class="mono">{a.actor}</td>
                        <td class="mono">{a.action}</td>
                        <td class="mono">{a.target}</td>
                        <td>
                          <span
                            class={
                              a.decision === "allow"
                                ? "badge badge-sage"
                                : a.decision === "time_gated"
                                  ? "badge badge-peach"
                                  : a.decision === "pending"
                                    ? "badge"
                                    : "badge badge-rose"
                            }
                          >
                            {a.decision}
                          </span>
                        </td>
                        <td class="panel-sub">{a.reason}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          )}
        </Show>
      </section>
    </div>
  );
}

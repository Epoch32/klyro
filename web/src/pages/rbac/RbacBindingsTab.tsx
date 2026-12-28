import { For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Clock, Plus, Trash2 } from "lucide-react";
import {
  formatPrincipal,
  formatScope,
  rbacApi,
  type Principal,
  type ProjectRecord,
  type ResourceKind,
  type RoleBinding,
  type RoleDefinition,
  type Scope,
  type TimeGate
} from "../../api/rbac";
import { bindSelectValue } from "../../utils/selectSync";

interface Props {
  bindings: WritableSignal<RoleBinding[]>;
  roles: WritableSignal<RoleDefinition[]>;
  projects: WritableSignal<ProjectRecord[]>;
  onChanged: () => Promise<void>;
}

const DAY_LABELS: [number, string][] = [
  [1, "Mon"],
  [2, "Tue"],
  [3, "Wed"],
  [4, "Thu"],
  [5, "Fri"],
  [6, "Sat"],
  [0, "Sun"]
];

function parseHm(hm: string, fallback: number): number {
  const [h, m] = hm.split(":").map(Number);
  if (!Number.isFinite(h) || !Number.isFinite(m)) return fallback;
  return Math.max(0, Math.min(1440, h * 60 + m));
}

export function RbacBindingsTab(props: Props) {
  const principalKind = signal<"user" | "group" | "token" | "any_authenticated">("user");
  const principalId = signal("");
  const roleId = signal("viewer");
  const scopeKind = signal<"global" | "project" | "resource">("project");
  const projectId = signal("default");
  const resourceKind = signal<ResourceKind>("database");
  const resourceId = signal("*");
  const cidrsText = signal("");
  const reason = signal("");

  // Time Gate builder
  const enableGate = signal(false);
  const gateLabel = signal("Business hours");
  const gateMode = signal<"allow_during" | "deny_during">("allow_during");
  const gateDays = signal<number[]>([1, 2, 3, 4, 5]);
  const gateStart = signal("09:00");
  const gateEnd = signal("17:00");
  const gateTz = signal(String(-new Date().getTimezoneOffset()));
  const gateExpires = signal("");
  const busy = signal(false);

  function toggleDay(day: number) {
    gateDays.update((prev) =>
      prev.includes(day) ? prev.filter((d) => d !== day) : [...prev, day]
    );
  }

  async function createBinding(e: Event) {
    e.preventDefault();
    const pk = principalKind();
    const principal: Principal =
      pk === "any_authenticated"
        ? { kind: "any_authenticated" }
        : { kind: pk, id: principalId().trim() };
    if (pk !== "any_authenticated" && !principalId().trim()) {
      toast.error("Enter a principal identifier");
      return;
    }
    const sk = scopeKind();
    const scope: Scope =
      sk === "global"
        ? { kind: "global" }
        : sk === "project"
          ? { kind: "project", project_id: projectId() }
          : {
              kind: "resource",
              resource_kind: resourceKind(),
              resource_id: resourceId().trim() || "*"
            };

    let timeGate: TimeGate | null = null;
    if (enableGate()) {
      const expMs = gateExpires().trim() ? Date.parse(gateExpires()) : null;
      timeGate = {
        label: gateLabel().trim() || "Time gate",
        expires_at_ms: expMs && Number.isFinite(expMs) ? expMs : null,
        schedule: {
          days_of_week: gateDays(),
          start_minute: parseHm(gateStart(), 9 * 60),
          end_minute: parseHm(gateEnd(), 17 * 60),
          tz_offset_minutes: Number(gateTz()) || 0,
          mode: gateMode()
        }
      };
    }

    busy.set(true);
    try {
      await rbacApi.createBinding({
        principal,
        role_id: roleId(),
        scope,
        time_gate: timeGate,
        allowed_cidrs: cidrsText()
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean),
        reason: reason().trim()
      });
      toast.success("Created role binding");
      principalId.set("");
      reason.set("");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to create binding");
    } finally {
      busy.set(false);
    }
  }

  async function toggleEnabled(b: RoleBinding) {
    busy.set(true);
    try {
      await rbacApi.toggleBinding(b.id, !b.enabled);
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to update binding");
    } finally {
      busy.set(false);
    }
  }

  async function remove(b: RoleBinding) {
    busy.set(true);
    try {
      await rbacApi.deleteBinding(b.id);
      toast.success("Removed binding");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete binding");
    } finally {
      busy.set(false);
    }
  }

  return (
    <div style="display: grid; gap: 14px">
      <section class="panel" style="gap: 10px">
        <div class="panel-title">Active &amp; Scheduled Role Bindings</div>
        <Show
          when={() => props.bindings().length > 0}
          fallback={<div class="panel-sub">No explicit bindings yet (legacy global roles still apply).</div>}
        >
          {() => (
            <div style="display: grid; gap: 8px">
              <For<RoleBinding> each={props.bindings} by={(b) => b.id}>
                {(b) => (
                  <div
                    class="row"
                    style="justify-content: space-between; align-items: center; gap: 10px; padding: 10px 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface-raised); flex-wrap: wrap"
                  >
                    <div style="display: grid; gap: 4px">
                      <div class="row" style="gap: 8px; flex-wrap: wrap">
                        <span class="badge mono">{formatPrincipal(b.principal)}</span>
                        <span>→</span>
                        <span class="badge badge-accent mono">{b.role_id}</span>
                        <span class="badge mono">{formatScope(b.scope)}</span>
                        <Show when={() => Boolean(b.time_gate)}>
                          {() => (
                            <span class="badge badge-peach">
                              <Clock size={10} /> {b.time_gate?.label || "Time Gate"}
                            </span>
                          )}
                        </Show>
                        <Show when={() => b.allowed_cidrs.length > 0}>
                          {() => <span class="badge mono">{b.allowed_cidrs.join(", ")}</span>}
                        </Show>
                      </div>
                      <Show when={() => Boolean(b.reason)}>
                        {() => <div class="panel-sub" style="font-size: 11.5px">{b.reason}</div>}
                      </Show>
                    </div>
                    <div class="row" style="gap: 6px">
                      <button
                        type="button"
                        class={b.enabled ? "btn btn-sm" : "btn btn-ghost btn-sm"}
                        disabled={busy}
                        onClick={() => void toggleEnabled(b)}
                      >
                        {b.enabled ? "Enabled" : "Disabled"}
                      </button>
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        disabled={busy}
                        onClick={() => void remove(b)}
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  </div>
                )}
              </For>
            </div>
          )}
        </Show>
      </section>

      <form class="panel" style="gap: 12px" onSubmit={(e) => void createBinding(e)}>
        <div class="panel-title">Create Role Binding</div>
        <div class="form-grid">
          <label class="field">
            <span>Principal Type</span>
            <select
              class="input"
              value={principalKind}
              onChange={(e) => principalKind.set((e.target as HTMLSelectElement).value as any)}
            >
              <option value="user">User</option>
              <option value="group">Group</option>
              <option value="token">API Token ID</option>
              <option value="any_authenticated">Any Authenticated</option>
            </select>
          </label>
          <Show when={() => principalKind() !== "any_authenticated"}>
            {() => (
              <label class="field">
                <span>Principal ID</span>
                <input
                  class="input mono"
                  placeholder="alice (or token:alice)"
                  value={principalId}
                  onInput={(e) => principalId.set((e.target as HTMLInputElement).value)}
                />
              </label>
            )}
          </Show>
          <label class="field">
            <span>Role</span>
            <select
              class="input mono"
              ref={bindSelectValue(roleId, props.roles)}
              onChange={(e) => roleId.set((e.target as HTMLSelectElement).value)}
            >
              <For<RoleDefinition> each={props.roles} by={(r) => r.id}>
                {(r) => <option value={r.id}>{r.id} ({r.name})</option>}
              </For>
            </select>
          </label>
          <label class="field">
            <span>Scope</span>
            <select
              class="input"
              value={scopeKind}
              onChange={(e) => scopeKind.set((e.target as HTMLSelectElement).value as any)}
            >
              <option value="global">Global</option>
              <option value="project">Project</option>
              <option value="resource">Specific Resource / Glob</option>
            </select>
          </label>
          <Show when={() => scopeKind() === "project"}>
            {() => (
              <label class="field">
                <span>Project</span>
                <select
                  class="input mono"
                  ref={bindSelectValue(projectId, props.projects)}
                  onChange={(e) => projectId.set((e.target as HTMLSelectElement).value)}
                >
                  <For<ProjectRecord> each={props.projects} by={(p) => p.id}>
                    {(p) => <option value={p.id}>{p.id}</option>}
                  </For>
                </select>
              </label>
            )}
          </Show>
          <Show when={() => scopeKind() === "resource"}>
            {() => (
              <>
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
                    <option value="any">any</option>
                  </select>
                </label>
                <label class="field">
                  <span>Resource ID / Glob</span>
                  <input
                    class="input mono"
                    placeholder="orders-*"
                    value={resourceId}
                    onInput={(e) => resourceId.set((e.target as HTMLInputElement).value)}
                  />
                </label>
              </>
            )}
          </Show>
          <label class="field">
            <span>Allowed CIDRs (optional)</span>
            <input
              class="input mono"
              placeholder="10.0.0.0/8, 192.168.1.0/24"
              value={cidrsText}
              onInput={(e) => cidrsText.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Reason / Ticket</span>
            <input
              class="input"
              placeholder="On-call rotation"
              value={reason}
              onInput={(e) => reason.set((e.target as HTMLInputElement).value)}
            />
          </label>
        </div>

        <label class="row" style="gap: 8px; cursor: pointer">
          <input
            type="checkbox"
            checked={enableGate}
            onChange={(e) => enableGate.set((e.target as HTMLInputElement).checked)}
          />
          <span>Attach Time Gate / Freeze Window</span>
        </label>

        <Show when={enableGate}>
          {() => (
            <div style="display: grid; gap: 10px; padding: 12px; border: 1px solid var(--border); border-radius: 10px; background: var(--bg)">
              <div class="form-grid">
                <label class="field">
                  <span>Gate Label</span>
                  <input
                    class="input"
                    value={gateLabel}
                    onInput={(e) => gateLabel.set((e.target as HTMLInputElement).value)}
                  />
                </label>
                <label class="field">
                  <span>Mode</span>
                  <select
                    class="input"
                    value={gateMode}
                    onChange={(e) => gateMode.set((e.target as HTMLSelectElement).value as any)}
                  >
                    <option value="allow_during">Allow only during window</option>
                    <option value="deny_during">Freeze / deny during window</option>
                  </select>
                </label>
                <label class="field">
                  <span>Start Time (HH:MM)</span>
                  <input
                    class="input mono"
                    value={gateStart}
                    onInput={(e) => gateStart.set((e.target as HTMLInputElement).value)}
                  />
                </label>
                <label class="field">
                  <span>End Time (HH:MM)</span>
                  <input
                    class="input mono"
                    value={gateEnd}
                    onInput={(e) => gateEnd.set((e.target as HTMLInputElement).value)}
                  />
                </label>
                <label class="field">
                  <span>UTC Offset (minutes)</span>
                  <input
                    class="input mono"
                    type="number"
                    value={gateTz}
                    onInput={(e) => gateTz.set((e.target as HTMLInputElement).value)}
                  />
                </label>
                <label class="field">
                  <span>Expires At (optional ISO)</span>
                  <input
                    class="input mono"
                    type="datetime-local"
                    value={gateExpires}
                    onInput={(e) => gateExpires.set((e.target as HTMLInputElement).value)}
                  />
                </label>
              </div>
              <div class="row" style="gap: 6px; flex-wrap: wrap">
                <For<[number, string]> each={() => DAY_LABELS} by={([d]) => d}>
                  {([d, lbl]) => (
                    <button
                      type="button"
                      class={() => (gateDays().includes(d) ? "btn btn-primary btn-sm" : "btn btn-sm")}
                      onClick={() => toggleDay(d)}
                    >
                      {lbl}
                    </button>
                  )}
                </For>
              </div>
            </div>
          )}
        </Show>

        <button type="submit" class="btn btn-primary btn-sm" style="align-self: flex-start" disabled={busy}>
          <Plus size={12} /> Add Binding
        </button>
      </form>
    </div>
  );
}

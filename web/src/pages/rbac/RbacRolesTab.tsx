import { For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Plus, Trash2 } from "lucide-react";
import { rbacApi, type PermissionDef, type RoleDefinition } from "../../api/rbac";
import { askConfirm } from "../../components/ConfirmDialog";

interface Props {
  roles: WritableSignal<RoleDefinition[]>;
  permissions: WritableSignal<PermissionDef[]>;
  onChanged: () => Promise<void>;
}

function riskBadge(risk: string): string {
  if (risk === "critical") return "badge badge-rose";
  if (risk === "high") return "badge badge-peach";
  if (risk === "medium") return "badge badge-accent";
  return "badge";
}

export function RbacRolesTab(props: Props) {
  const id = signal("");
  const name = signal("");
  const description = signal("");
  const allowText = signal("");
  const denyText = signal("");
  const maxDepth = signal("0");
  const busy = signal(false);

  function togglePerm(target: WritableSignal<string>, permId: string) {
    const cur = target()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const next = cur.includes(permId) ? cur.filter((x) => x !== permId) : [...cur, permId];
    target.set(next.join(", "));
  }

  async function createRole(e: Event) {
    e.preventDefault();
    const cleanId = id().trim().toLowerCase();
    if (!cleanId) return;
    const allow = allowText()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const deny = denyText()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    busy.set(true);
    try {
      await rbacApi.createRole({
        id: cleanId,
        name: name().trim() || cleanId,
        description: description().trim(),
        allow,
        deny,
        max_delegation_depth: Number(maxDepth()) || 0
      });
      toast.success(`Saved role '${cleanId}'`);
      id.set("");
      name.set("");
      description.set("");
      allowText.set("");
      denyText.set("");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save role");
    } finally {
      busy.set(false);
    }
  }

  async function deleteRole(r: RoleDefinition) {
    const ok = await askConfirm({
      title: `Delete custom role ${r.name}?`,
      description: `Removes role '${r.id}' and any bindings referencing it.`,
      confirmLabel: "Delete Role",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      await rbacApi.deleteRole(r.id);
      toast.success(`Deleted role '${r.id}'`);
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete role");
    } finally {
      busy.set(false);
    }
  }

  return (
    <div style="display: grid; gap: 14px">
      <section class="panel" style="gap: 10px">
        <div class="panel-title">Roles</div>
        <div style="display: grid; gap: 10px">
          <For<RoleDefinition> each={props.roles} by={(r) => r.id}>
            {(r) => (
              <div
                style="display: grid; gap: 6px; padding: 12px 14px; border: 1px solid var(--border); border-radius: 10px; background: var(--surface-raised)"
              >
                <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
                  <div class="row" style="gap: 8px; flex-wrap: wrap">
                    <span class="panel-title">{r.name}</span>
                    <span class="badge mono">{r.id}</span>
                    <span class={r.builtin ? "badge badge-accent" : "badge badge-sage"}>
                      {r.builtin ? "built-in" : "custom"}
                    </span>
                    <span class="panel-sub mono" style="font-size: 11px">
                      max delegation depth: {r.max_delegation_depth}
                    </span>
                  </div>
                  <Show when={() => !r.builtin}>
                    {() => (
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        disabled={busy}
                        onClick={() => void deleteRole(r)}
                      >
                        <Trash2 size={12} />
                      </button>
                    )}
                  </Show>
                </div>
                <Show when={() => Boolean(r.description)}>
                  {() => <div class="panel-sub">{r.description}</div>}
                </Show>
                <div class="row" style="gap: 5px; flex-wrap: wrap">
                  <For<string> each={() => r.allow} by={(x) => `a:${x}`}>
                    {(x) => <span class="badge badge-sage mono">+{x}</span>}
                  </For>
                  <For<string> each={() => r.deny} by={(x) => `d:${x}`}>
                    {(x) => <span class="badge badge-rose mono">−{x}</span>}
                  </For>
                </div>
              </div>
            )}
          </For>
        </div>
      </section>

      <form class="panel" style="gap: 12px" onSubmit={(e) => void createRole(e)}>
        <div class="panel-title">Create Custom Role</div>
        <div class="form-grid">
          <label class="field">
            <span>Role ID</span>
            <input
              class="input mono"
              placeholder="oncall-dba"
              required
              value={id}
              onInput={(e) => id.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Display Name</span>
            <input
              class="input"
              placeholder="On-Call DBA"
              value={name}
              onInput={(e) => name.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Description</span>
            <input
              class="input"
              placeholder="Read DBs & rotate creds without delete"
              value={description}
              onInput={(e) => description.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Max Delegation Depth</span>
            <input
              class="input mono"
              type="number"
              min="0"
              max="3"
              value={maxDepth}
              onInput={(e) => maxDepth.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Allow Patterns (comma-separated, supports *)</span>
            <input
              class="input mono"
              placeholder="databases:read, databases:credentials.read"
              value={allowText}
              onInput={(e) => allowText.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <label class="field">
            <span>Explicit Deny Patterns (always win)</span>
            <input
              class="input mono"
              placeholder="databases:delete"
              value={denyText}
              onInput={(e) => denyText.set((e.target as HTMLInputElement).value)}
            />
          </label>
        </div>

        <details>
          <summary style="cursor: pointer; font-size: 12.5px; color: var(--text-secondary)">
            Quick-pick permissions from catalog ({() => props.permissions().length})
          </summary>
          <div style="display: grid; grid-template-columns: repeat(auto-fit, minmax(260px, 1fr)); gap: 6px; margin-top: 10px">
            <For<PermissionDef> each={props.permissions} by={(p) => p.id}>
              {(p) => (
                <div
                  class="row"
                  style="justify-content: space-between; padding: 6px 8px; border: 1px solid var(--border); border-radius: 7px; gap: 6px"
                >
                  <div style="min-width: 0">
                    <div class="mono" style="font-size: 11.5px">{p.id}</div>
                    <span class={riskBadge(p.risk)} style="font-size: 10px">{p.risk}</span>
                  </div>
                  <div class="row" style="gap: 4px">
                    <button
                      type="button"
                      class="btn btn-sm"
                      onClick={() => togglePerm(allowText, p.id)}
                    >
                      +Allow
                    </button>
                    <button
                      type="button"
                      class="btn btn-ghost btn-sm"
                      onClick={() => togglePerm(denyText, p.id)}
                    >
                      −Deny
                    </button>
                  </div>
                </div>
              )}
            </For>
          </div>
        </details>

        <button type="submit" class="btn btn-primary btn-sm" style="align-self: flex-start" disabled={busy}>
          <Plus size={12} /> Save Custom Role
        </button>
      </form>
    </div>
  );
}

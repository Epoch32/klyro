import { For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { FolderPlus, Lock, Plus, Trash2 } from "lucide-react";
import { rbacApi, type ProjectRecord, type ResourceKind } from "../../api/rbac";
import { askConfirm } from "../../components/ConfirmDialog";
import { canOperate } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";

interface Props {
  projects: WritableSignal<ProjectRecord[]>;
  onChanged: () => Promise<void>;
}

function envBadgeClass(env: string): string {
  if (env === "production") return "badge badge-rose";
  if (env === "staging") return "badge badge-peach";
  if (env === "development") return "badge badge-sage";
  return "badge";
}

export function RbacProjectsTab(props: Props) {
  const newId = signal("");
  const newName = signal("");
  const newEnv = signal("production");
  const newProtected = signal(true);
  const maxCpus = signal("16");
  const maxMem = signal("32768");
  const maxDbs = signal("10");
  const busy = signal(false);

  const assignProject = signal("default");
  const assignKind = signal<ResourceKind>("database");
  const assignResourceId = signal("");

  async function createProject(e: Event) {
    e.preventDefault();
    const id = newId().trim().toLowerCase();
    if (!id) return;
    busy.set(true);
    try {
      await rbacApi.upsertProject({
        id,
        name: newName().trim() || id,
        environment: newEnv(),
        protected: newProtected(),
        quota: {
          max_cpus: Number(maxCpus()) || 16,
          max_mem_mib: Number(maxMem()) || 32768,
          max_workloads: 50,
          max_databases: Number(maxDbs()) || 10
        }
      });
      toast.success(`Saved project '${id}'`);
      newId.set("");
      newName.set("");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save project");
    } finally {
      busy.set(false);
    }
  }

  async function deleteProject(p: ProjectRecord) {
    const ok = await askConfirm({
      title: `Delete project ${p.name}?`,
      description: `Removes workspace '${p.id}' and any project-scoped bindings.`,
      confirmLabel: "Delete Project",
      danger: true,
      requireText: p.id
    });
    if (!ok) return;
    busy.set(true);
    try {
      await rbacApi.deleteProject(p.id);
      toast.success(`Deleted project '${p.id}'`);
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete project");
    } finally {
      busy.set(false);
    }
  }

  async function assign(e: Event) {
    e.preventDefault();
    const rid = assignResourceId().trim();
    if (!rid) return;
    busy.set(true);
    try {
      await rbacApi.assignResource(assignProject(), assignKind(), rid);
      toast.success(`Assigned ${assignKind()}:${rid} to project:${assignProject()}`);
      assignResourceId.set("");
      await props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to assign resource");
    } finally {
      busy.set(false);
    }
  }

  return (
    <div style="display: grid; gap: 14px">
      <section class="panel" style="gap: 10px">
        <div class="panel-title">Workspaces &amp; Quotas</div>
        <div style="display: grid; gap: 10px">
          <For<ProjectRecord> each={props.projects} by={(p) => p.id}>
            {(p) => (
              <div
                style="display: grid; gap: 8px; padding: 12px 14px; border: 1px solid var(--border); border-radius: 10px; background: var(--surface-raised)"
              >
                <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
                  <div class="row" style="gap: 8px; flex-wrap: wrap">
                    <span class="panel-title">{p.name}</span>
                    <span class="badge mono">{p.id}</span>
                    <span class={envBadgeClass(p.environment)}>{p.environment}</span>
                    <Show when={() => p.protected}>
                      {() => (
                        <span class="badge badge-accent">
                          <Lock size={10} /> Protected
                        </span>
                      )}
                    </Show>
                  </div>
                  <div class="row" style="gap: 8px">
                    <span class="panel-sub mono" style="font-size: 11px">
                      Quota: {p.quota.max_cpus} vCPU · {p.quota.max_mem_mib} MiB · {p.quota.max_databases} DBs
                    </span>
                    <Show when={() => p.id !== "default" && canOperate()}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          disabled={busy}
                          onClick={() => void deleteProject(p)}
                        >
                          <Trash2 size={12} />
                        </button>
                      )}
                    </Show>
                  </div>
                </div>
                <div class="row" style="gap: 6px; flex-wrap: wrap">
                  <For<string> each={() => p.resources.workloads} by={(x) => `wl:${x}`}>
                    {(x) => <span class="badge mono">wl:{x}</span>}
                  </For>
                  <For<string> each={() => p.resources.databases} by={(x) => `db:${x}`}>
                    {(x) => <span class="badge badge-accent mono">db:{x}</span>}
                  </For>
                  <For<string> each={() => p.resources.routes} by={(x) => `route:${x}`}>
                    {(x) => <span class="badge mono">route:{x}</span>}
                  </For>
                  <For<string> each={() => p.resources.secret_prefixes} by={(x) => `secret:${x}`}>
                    {(x) => <span class="badge badge-peach mono">vault://{x}</span>}
                  </For>
                  <Show
                    when={() =>
                      p.resources.workloads.length === 0 &&
                      p.resources.databases.length === 0 &&
                      p.resources.routes.length === 0 &&
                      p.resources.secret_prefixes.length === 0
                    }
                  >
                    {() => <span class="panel-sub">No resources assigned yet.</span>}
                  </Show>
                </div>
              </div>
            )}
          </For>
        </div>
      </section>

      <div class="form-grid">
        <form class="panel" style="gap: 10px" onSubmit={(e) => void createProject(e)}>
          <div class="row" style="gap: 8px">
            <FolderPlus size={15} color="#8b7cf6" />
            <div class="panel-title">Create Project</div>
          </div>
          <div class="form-grid">
            <label class="field">
              <span>Project ID</span>
              <input
                class="input mono"
                placeholder="prod"
                required
                value={newId}
                onInput={(e) => newId.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Display Name</span>
              <input
                class="input"
                placeholder="Production"
                value={newName}
                onInput={(e) => newName.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Environment</span>
              <select
                class="input"
                value={newEnv}
                onChange={(e) => newEnv.set((e.target as HTMLSelectElement).value)}
              >
                <option value="production">Production</option>
                <option value="staging">Staging</option>
                <option value="development">Development</option>
                <option value="shared">Shared</option>
              </select>
            </label>
            <label class="field">
              <span>Max vCPUs</span>
              <input
                class="input mono"
                type="number"
                min="1"
                value={maxCpus}
                onInput={(e) => maxCpus.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Max Memory (MiB)</span>
              <input
                class="input mono"
                type="number"
                min="256"
                step="256"
                value={maxMem}
                onInput={(e) => maxMem.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Max Databases</span>
              <input
                class="input mono"
                type="number"
                min="1"
                value={maxDbs}
                onInput={(e) => maxDbs.set((e.target as HTMLInputElement).value)}
              />
            </label>
          </div>
          <label class="row" style="gap: 6px; cursor: pointer">
            <input
              type="checkbox"
              checked={newProtected}
              onChange={(e) => newProtected.set((e.target as HTMLInputElement).checked)}
            />
            <span>Protected workspace</span>
          </label>
          <button type="submit" class="btn btn-primary btn-sm" style="align-self: flex-start" disabled={busy}>
            <Plus size={12} /> Save Project
          </button>
        </form>

        <form class="panel" style="gap: 10px" onSubmit={(e) => void assign(e)}>
          <div class="panel-title">Assign Resource to Project</div>
          <div class="panel-sub">
            Supports exact IDs or glob patterns (e.g. <span class="mono">orders-*</span>).
          </div>
          <label class="field">
            <span>Target Project</span>
            <select
              class="input mono"
              ref={bindSelectValue(assignProject, props.projects)}
              onChange={(e) => assignProject.set((e.target as HTMLSelectElement).value)}
            >
              <For<ProjectRecord> each={props.projects} by={(p) => p.id}>
                {(p) => <option value={p.id}>{p.id}</option>}
              </For>
            </select>
          </label>
          <label class="field">
            <span>Resource Kind</span>
            <select
              class="input"
              value={assignKind}
              onChange={(e) => assignKind.set((e.target as HTMLSelectElement).value as ResourceKind)}
            >
              <option value="database">Managed Database</option>
              <option value="workload">Workload (VM/LXC/OCI)</option>
              <option value="route">Published Route</option>
              <option value="secret">Vault Secret Prefix</option>
            </select>
          </label>
          <label class="field">
            <span>Resource ID / Pattern</span>
            <input
              class="input mono"
              placeholder="orders-pg"
              required
              value={assignResourceId}
              onInput={(e) => assignResourceId.set((e.target as HTMLInputElement).value)}
            />
          </label>
          <button type="submit" class="btn btn-primary btn-sm" style="align-self: flex-start" disabled={busy}>
            Assign Resource
          </button>
        </form>
      </div>
    </div>
  );
}

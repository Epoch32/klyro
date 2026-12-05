import { computed, For, Show, signal } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import { Dialog, DropdownMenu, toast } from "@epoch32/visage/ui";
import { Box, FileCode2, MoreHorizontal, Plus } from "lucide-react";
import { api, type WorkloadItem } from "../api";
import {
  canOperate,
  fmtMem,
  isAdmin,
  refreshCore,
  runWorkloadAction,
  workloads
} from "../store";
import { CreateWorkloadDialog } from "./workloads/CreateWorkloadDialog";
import { stateBadge, stateDot } from "./workloads/stateHelpers";

const SAMPLE_COMPOSE = `services:
  web:
    image: nginx:alpine
    mem_limit: 512m
    cpus: 1
`;

export function WorkloadsPage() {
  const navigate = useNavigate();
  const filter = signal<"all" | "vm" | "lxc" | "oci">("all");
  const query = signal("");
  const createOpen = signal(false);
  const submitting = signal(false);

  // Import Compose modal state
  const composeOpen = signal(false);
  const composeYaml = signal(SAMPLE_COMPOSE);
  const composePreview = signal("");

  const filtered = computed<WorkloadItem[]>(() => {
    const f = filter();
    const q = query().trim().toLowerCase();
    return workloads().filter((w) => {
      if (f !== "all" && !w.kind.toLowerCase().startsWith(f)) return false;
      if (!q) return true;
      return (
        w.id.toLowerCase().includes(q) ||
        w.ip.includes(q) ||
        w.dns_name.toLowerCase().includes(q)
      );
    });
  });


  async function handleCompose(dryRun: boolean) {
    submitting.set(true);
    try {
      const res = await api.importCompose(composeYaml(), "sdn.default", dryRun);
      composePreview.set(res.toml);
      if (dryRun) {
        toast.info(`Preview valid: ${res.workloads.length} workload(s) parsed`);
      } else {
        composeOpen.set(false);
        composePreview.set("");
        await refreshCore();
        toast.success(`Imported ${res.workloads.join(", ")} into cluster`);
      }
    } catch (err: any) {
      toast.error(err?.message || "Docker Compose import failed");
    } finally {
      submitting.set(false);
    }
  }

  async function handleDelete(id: string) {
    try {
      await api.deleteWorkload(id);
      await refreshCore();
      toast.info(`Deleted workload '${id}'`);
    } catch (err: any) {
      toast.error(err?.message || `Failed to delete '${id}'`);
    }
  }

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Workloads</h1>
          <p class="page-subtitle">
            Cloud Hypervisor &amp; QEMU VMs, unprivileged LXC 5 containers, and OCI apps.
          </p>
        </div>
        <Show when={canOperate}>
          {() => (
            <div class="row">
              <button type="button" class="btn" onClick={() => composeOpen.set(true)}>
                <FileCode2 size={14} />
                <span>Import Compose</span>
              </button>
              <button
                type="button"
                class="btn btn-primary"
                onClick={() => createOpen.set(true)}
              >
                <Plus size={14} />
                <span>Create Workload</span>
              </button>
            </div>
          )}
        </Show>
      </header>

      <section class="table-shell">
        <div class="table-bar">
          <input
            class="input"
            placeholder="Filter workloads by name, IP, or DNS…"
            value={query}
            onInput={(e: Event) => query.set((e.target as HTMLInputElement).value)}
          />
          <div class="pills">
            <button
              type="button"
              class={() => (filter() === "all" ? "pill active" : "pill")}
              onClick={() => filter.set("all")}
            >
              All
            </button>
            <button
              type="button"
              class={() => (filter() === "vm" ? "pill active" : "pill")}
              onClick={() => filter.set("vm")}
            >
              VMs
            </button>
            <button
              type="button"
              class={() => (filter() === "lxc" ? "pill active" : "pill")}
              onClick={() => filter.set("lxc")}
            >
              LXC
            </button>
            <button
              type="button"
              class={() => (filter() === "oci" ? "pill active" : "pill")}
              onClick={() => filter.set("oci")}
            >
              OCI
            </button>
          </div>
        </div>

        <table>
          <thead>
            <tr>
              <th>Workload</th>
              <th>Runtime</th>
              <th>State</th>
              <th>SDN IP</th>
              <th>Compute</th>
              <th style="width: 60px" />
            </tr>
          </thead>
          <tbody>
            <For<WorkloadItem>
              each={filtered}
              by={(w) => w.id}
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">
                      No workloads yet — click <strong>Create Workload</strong> or{" "}
                      <strong>Import Compose</strong> to launch your first VM, LXC, or container.
                    </div>
                  </td>
                </tr>
              }
            >
              {(w) => (
                <tr
                  class="clickable"
                  onClick={() => navigate(`/workloads/${encodeURIComponent(w.id)}`)}
                >
                  <td>
                    <div class="row" style="gap: 8px">
                      <Box size={14} color="#b4a7e8" />
                      <div>
                        <div style="font-weight: 700">{w.id}</div>
                        <div class="panel-sub mono">{w.dns_name || "—"}</div>
                      </div>
                    </div>
                  </td>
                  <td class="mono">{w.kind}</td>
                  <td>
                    <span class={stateBadge(w.state)}>
                      <span class={stateDot(w.state)} />
                      <span>{w.state}</span>
                    </span>
                  </td>
                  <td class="mono">{w.ip || "—"}</td>
                  <td class="mono">{`${w.vcpus} vCPU · ${fmtMem(w.memory_bytes)}`}</td>
                  <td
                    onClick={(e: MouseEvent) => {
                      e.stopPropagation();
                    }}
                  >
                    <DropdownMenu
                      contentClass="v-menu-content"
                      itemClass="v-menu-item"
                      trigger={
                        <button type="button" class="btn btn-ghost btn-sm" aria-label="Actions">
                          <MoreHorizontal size={15} />
                        </button>
                      }
                      items={[
                        {
                          label: "Inspect & Console",
                          onSelect: () => navigate(`/workloads/${encodeURIComponent(w.id)}`)
                        },
                        {
                          label: "Start",
                          disabled: !canOperate(),
                          onSelect: () => void runWorkloadAction(w.id, "start")
                        },
                        {
                          label: "Restart",
                          disabled: !canOperate(),
                          onSelect: () => void runWorkloadAction(w.id, "restart")
                        },
                        {
                          label: "Stop",
                          disabled: !canOperate(),
                          onSelect: () => void runWorkloadAction(w.id, "stop")
                        },
                        {
                          label: "Delete Workload",
                          disabled: !isAdmin(),
                          onSelect: () => void handleDelete(w.id)
                        }
                      ]}
                    />
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>


      <CreateWorkloadDialog open={createOpen} />

      {/* Import Docker Compose Dialog */}
      <Dialog
        open={composeOpen}
        onOpenChange={(v) => composeOpen.set(v)}
        overlayClass="v-dialog-overlay"
        contentClass="v-dialog v-dialog-wide"
      >
        {() => (
          <div class="dialog-form">
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Import Docker Compose</h2>
                <p class="panel-sub">
                  Convert a docker-compose.yml stack into native Nexus OCI workloads.
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => composeOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field">
              <label class="field-label">docker-compose.yml</label>
              <textarea
                class="textarea mono"
                rows={9}
                value={composeYaml}
                onInput={(e: Event) => composeYaml.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>

            <Show when={() => composePreview().length > 0}>
              {() => (
                <div class="field">
                  <label class="field-label">Generated Nexus TOML Preview</label>
                  <pre class="log-viewer mono" style="max-height: 180px">
                    {composePreview}
                  </pre>
                </div>
              )}
            </Show>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => composeOpen.set(false)}>
                Cancel
              </button>
              <button
                type="button"
                class="btn"
                disabled={submitting}
                onClick={() => void handleCompose(true)}
              >
                Preview TOML
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={submitting}
                onClick={() => void handleCompose(false)}
              >
                {() => (submitting() ? "Importing…" : "Import & Deploy")}
              </button>
            </div>
          </div>
        )}
      </Dialog>
    </>
  );
}


export { WorkloadDetailPage } from "./workloads/WorkloadDetailPage";

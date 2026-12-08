import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import { DropdownMenu, toast } from "@epoch32/visage/ui";
import { Modal } from "../components/Modal";
import {
  Box,
  FileCode2,
  Loader2,
  MoreHorizontal,
  Play,
  Plus,
  RotateCw,
  Square,
  Terminal
} from "lucide-react";
import { api, type WorkloadItem } from "../api";
import { confirmAndDeleteWorkload } from "./workloads/deleteWorkload";
import { CopyChip } from "../components/CopyChip";
import {
  canOperate,
  createWorkloadTrigger,
  fmtMem,
  isAdmin,
  refreshCore,
  refreshSandboxes,
  runWorkloadAction,
  setWorkloadBusy,
  workloadBusy,
  workloads
} from "../store";
import { CreateWorkloadDialog } from "./workloads/CreateWorkloadDialog";
import { ForkSandboxModal } from "./workloads/ForkSandboxModal";
import { SandboxStrip } from "./workloads/SandboxBanner";
import { isSleepBlockedByMemory } from "./workloads/WorkloadSleepButton";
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
  const sandboxTarget = signal<string | null>(null);

  // Honor ⌘K "Deploy New Workload" trigger both on page open and while already on /workloads
  effect(() => {
    if (createWorkloadTrigger()) {
      createWorkloadTrigger.set(false);
      createOpen.set(true);
    }
  });

  // Multi-select state for batch operations
  const selectedIds = signal<string[]>([]);
  const batchBusy = signal(false);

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
        (w.dhcp_ip ?? "").includes(q) ||
        w.dns_name.toLowerCase().includes(q)
      );
    });
  });

  const allFilteredSelected = computed(() => {
    const list = filtered();
    if (list.length === 0) return false;
    const sel = new Set(selectedIds());
    return list.every((w) => sel.has(w.id));
  });

  function toggleSelect(id: string) {
    selectedIds.update((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]
    );
  }

  function toggleSelectAll() {
    if (allFilteredSelected()) {
      selectedIds.set([]);
    } else {
      selectedIds.set(filtered().map((w) => w.id));
    }
  }

  async function runBatch(action: "start" | "stop" | "restart") {
    const ids = [...selectedIds()];
    if (ids.length === 0) return;
    batchBusy.set(true);
    try {
      await Promise.all(ids.map((id) => runWorkloadAction(id, action)));
      selectedIds.set([]);
    } finally {
      batchBusy.set(false);
    }
  }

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
    await confirmAndDeleteWorkload(id, {
      onStart: () => setWorkloadBusy(id, "delete"),
      onDeleted: () => selectedIds.update((prev) => prev.filter((x) => x !== id)),
      onFinally: () => setWorkloadBusy(id, null)
    });
  }

  return (
    <>
      <header class="page-top">
        <h1 class="page-title">Workloads</h1>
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

      <SandboxStrip />

      {/* Multi-Select Batch Action Bar */}
      <Show when={() => canOperate() && selectedIds().length > 0}>
        {() => (
          <div class="batch-bar">
            <span style="font-weight: 700; font-size: 13px">
              {() => `${selectedIds().length} workload(s) selected`}
            </span>
            <div class="row" style="gap: 8px">
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={batchBusy}
                onClick={() => void runBatch("start")}
              >
                <Play size={12} />
                <span>Start Selected</span>
              </button>
              <button
                type="button"
                class="btn btn-sm"
                disabled={batchBusy}
                onClick={() => void runBatch("restart")}
              >
                <RotateCw size={12} />
                <span>Restart</span>
              </button>
              <button
                type="button"
                class="btn btn-sm"
                disabled={batchBusy}
                onClick={() => void runBatch("stop")}
              >
                <Square size={12} />
                <span>Stop</span>
              </button>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => selectedIds.set([])}
              >
                Clear
              </button>
            </div>
          </div>
        )}
      </Show>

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
              <Show when={canOperate}>
                {() => (
                  <th style="width: 40px">
                    <input
                      type="checkbox"
                      class="row-check"
                      aria-label="Select all workloads"
                      checked={allFilteredSelected}
                      onChange={() => toggleSelectAll()}
                    />
                  </th>
                )}
              </Show>
              <th>Workload</th>
              <th>Runtime</th>
              <th>State</th>
              <th>SDN IP</th>
              <th>Split-DNS</th>
              <th>vCPUs</th>
              <th>Memory</th>
              <th style="width: 124px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<WorkloadItem>
              each={filtered}
              by={(w) =>
                `${w.id}:${w.kind}:${w.state}:${w.ip}:${w.dhcp_ip ?? ""}:${w.dns_name}:${w.vcpus}:${w.memory_bytes}:${w.target_node ?? ""}:${w.cpu_pct ?? ""}:${w.rss_bytes ?? ""}:${canOperate()}:${isAdmin()}`
              }
              fallback={
                <tr>
                  <td colSpan={9}>
                    <div class="empty">No workloads yet.</div>
                  </td>
                </tr>
              }
            >
              {(w) => (
                <tr
                  class="clickable"
                  onClick={() => navigate(`/workloads/${encodeURIComponent(w.id)}`)}
                >
                  <Show when={canOperate}>
                    {() => (
                      <td
                        onClick={(e: MouseEvent) => {
                          e.stopPropagation();
                        }}
                      >
                        <input
                          type="checkbox"
                          class="row-check"
                          aria-label={`Select ${w.id}`}
                          checked={() => selectedIds().includes(w.id)}
                          onChange={() => toggleSelect(w.id)}
                        />
                      </td>
                    )}
                  </Show>
                  <td>
                    <div class="row" style="gap: 8px; flex-wrap: nowrap">
                      <Box size={14} color="#b4a7e8" style="flex-shrink: 0" />
                      <span style="font-weight: 700">{w.id}</span>
                      {w.target_node ? (
                        <span class="badge badge-muted mono">{`node-${w.target_node}`}</span>
                      ) : null}
                    </div>
                  </td>
                  <td class="mono">{w.kind}</td>
                  <td>
                    <span class={stateBadge(w.state)}>
                      <span class={stateDot(w.state)} />
                      <span>{() => workloadBusy()[w.id] ? `${workloadBusy()[w.id]}…` : w.state}</span>
                    </span>
                  </td>
                  <td class="mono">
                    {w.dhcp_ip && w.dhcp_ip !== w.ip ? (
                      <div class="row" style="gap: 6px; flex-wrap: nowrap">
                        <CopyChip value={w.dhcp_ip} />
                        <span class="badge badge-sage">DHCP</span>
                      </div>
                    ) : w.ip ? (
                      <div class="row" style="gap: 6px; flex-wrap: nowrap">
                        <CopyChip value={w.ip} />
                        {w.dhcp_ip ? <span class="badge badge-sage">DHCP</span> : null}
                      </div>
                    ) : (
                      "—"
                    )}
                  </td>
                  <td class="mono">{w.dns_name ? <CopyChip value={w.dns_name} /> : "—"}</td>
                  <td class="mono">
                    {w.state === "running" && typeof w.cpu_pct === "number"
                      ? `${w.vcpus} (${w.cpu_pct.toFixed(0)}%)`
                      : w.vcpus}
                  </td>
                  <td class="mono">
                    {w.state === "running" && typeof w.rss_bytes === "number" && w.rss_bytes > 0
                      ? `${fmtMem(w.rss_bytes)} / ${fmtMem(w.memory_bytes)}`
                      : fmtMem(w.memory_bytes)}
                  </td>
                  <td
                    onClick={(e: MouseEvent) => {
                      e.stopPropagation();
                    }}
                  >
                    <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                      <Show when={canOperate}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            disabled={() => Boolean(workloadBusy()[w.id])}
                            title={w.state === "running" ? `Stop ${w.id}` : `Start ${w.id}`}
                            onClick={() =>
                              void runWorkloadAction(
                                w.id,
                                w.state === "running" ? "stop" : "start"
                              )
                            }
                          >
                            {() =>
                              workloadBusy()[w.id] ? (
                                <Loader2 size={14} class="spin" />
                              ) : w.state === "running" ? (
                                <Square size={13} color="#e8c49e" />
                              ) : (
                                <Play size={13} color="#9ed1b2" />
                              )
                            }
                          </button>
                        )}
                      </Show>
                      <button
                        type="button"
                        class="btn btn-ghost btn-icon"
                        title={`Open ${w.id} Console`}
                        onClick={() =>
                          navigate(`/workloads/${encodeURIComponent(w.id)}?tab=console`)
                        }
                      >
                        <Terminal size={14} />
                      </button>
                      <DropdownMenu
                        contentClass="v-menu-content"
                        itemClass="v-menu-item"
                        trigger={
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            aria-label="More actions"
                          >
                            <MoreHorizontal size={15} />
                          </button>
                        }
                        items={[
                          {
                            label: "Inspect & Cloud-Init",
                            onSelect: () => navigate(`/workloads/${encodeURIComponent(w.id)}`)
                          },
                          {
                            label: "Fork Time-Travel Sandbox…",
                            disabled: !canOperate(),
                            onSelect: () => sandboxTarget.set(w.id)
                          },
                          ...(w.state === "running" && !isSleepBlockedByMemory(w.kind, w.memory_bytes)
                            ? [
                                {
                                  label: "Put to Sleep (Save RAM)",
                                  disabled: !canOperate(),
                                  onSelect: () => void runWorkloadAction(w.id, "sleep")
                                }
                              ]
                            : w.state === "sleeping"
                              ? [
                                  {
                                    label: "Wake from Sleep",
                                    disabled: !canOperate(),
                                    onSelect: () => void runWorkloadAction(w.id, "wake")
                                  }
                                ]
                              : []),
                          {
                            label: "Restart",
                            disabled: !canOperate(),
                            onSelect: () => void runWorkloadAction(w.id, "restart")
                          },
                          {
                            label: "Delete Workload",
                            disabled: !isAdmin(),
                            onSelect: () => void handleDelete(w.id)
                          }
                        ]}
                      />
                    </div>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      <CreateWorkloadDialog open={createOpen} />

      <ForkSandboxModal
        sourceId={sandboxTarget}
        onClose={() => sandboxTarget.set(null)}
        onForked={() => void refreshSandboxes(true)}
      />

      {/* Import Docker Compose Dialog */}
      <Modal open={composeOpen} onOpenChange={(v) => composeOpen.set(v)} size="wide">
        {() => (
          <div class="dialog-form">
            <div class="dialog-head">
              <h2 class="panel-title">Import Docker Compose</h2>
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
                rows={10}
                value={composeYaml}
                onInput={(e: Event) =>
                  composeYaml.set((e.target as HTMLTextAreaElement).value)
                }
              />
            </div>

            <Show when={() => Boolean(composePreview())}>
              {() => (
                <div class="field">
                  <label class="field-label">Generated Klyro TOML Preview</label>
                  <pre class="code-box mono">{composePreview}</pre>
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
                Dry-Run Preview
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
      </Modal>
    </>
  );
}

export { WorkloadDetailPage } from "./workloads/WorkloadDetailPage";

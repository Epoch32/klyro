import { computed, For, onCleanup, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { Dialog, DropdownMenu, Tabs, toast } from "@epoch32/visage/ui";
import {
  Box,
  Download,
  FileCode2,
  MoreHorizontal,
  Play,
  Plus,
  RotateCw,
  Square,
  Terminal,
  Trash2
} from "lucide-react";
import { api, type WorkloadInspect, type WorkloadItem } from "../api";
import {
  buildCloudInitPayload,
  type CloudInitDraft,
  CloudInitFields,
  hydrateCloudInitDraft
} from "../components/CloudInitForm";
import { WebTerminal } from "../components/WebTerminal";
import {
  canOperate,
  fmtMem,
  host,
  installHostComponent,
  isAdmin,
  networks,
  refreshCore,
  runWorkloadAction,
  storage,
  workloads
} from "../store";

function stateBadge(state: string): string {
  if (state === "running") return "badge badge-sage";
  if (state === "failed") return "badge badge-rose";
  return "badge badge-muted";
}

function stateDot(state: string): string {
  if (state === "running") return "dot dot-sage";
  if (state === "failed") return "dot dot-rose";
  return "dot dot-dim";
}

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

  // Create Workload modal state
  const createOpen = signal(false);
  const newKind = signal<"vm" | "lxc" | "oci">("vm");
  const newId = signal("");
  const newVmm = signal("cloud_hypervisor");
  const newImage = signal("debian-12-cloud");
  const newTemplate = signal("debian-12");
  const newVcpus = signal("2");
  const newMemory = signal("2GiB");
  const newNetwork = signal("sdn.default");
  const newDns = signal("");
  const submitting = signal(false);

  const createCi: CloudInitDraft = {
    enabled: signal(true),
    hostname: signal(""),
    username: signal("nexus"),
    password: signal(""),
    sshPwauth: signal(true),
    sshKeysText: signal(""),
    timezone: signal("UTC"),
    useDhcp: signal(false),
    nameserversText: signal("1.1.1.1, 8.8.8.8"),
    packagesText: signal(""),
    runcmdText: signal(""),
    customUserData: signal("")
  };

  // Import Compose modal state
  const composeOpen = signal(false);
  const composeYaml = signal(SAMPLE_COMPOSE);
  const composePreview = signal("");

  const imageSuggestions = computed<string[]>(() => {
    const kind = newKind();
    const out = new Set<string>();
    for (const img of storage().local_images) {
      if (kind === "vm" && (img.kind === "vm-image" || img.kind === "iso")) out.add(img.name);
      if (kind === "lxc" && img.kind === "lxc-template") out.add(img.name);
    }
    for (const cat of storage().catalog) {
      if (cat.kind === kind) out.add(cat.id);
    }
    return Array.from(out);
  });

  const chInstalled = computed(
    () => (host()?.services ?? []).find((s) => s.name === "cloud-hypervisor")?.state === "available"
  );
  const qemuInstalled = computed(
    () => (host()?.services ?? []).find((s) => s.name === "qemu")?.state === "available"
  );

  const networkNames = computed<string[]>(() => {
    const list = networks().networks.map((n) => n.name);
    return list.length > 0 ? list : ["sdn.default"];
  });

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

  async function handleCreate(e: Event) {
    e.preventDefault();
    const id = newId().trim();
    if (!id) {
      toast.error("Workload ID is required (lowercase letters, digits, underscores)");
      return;
    }
    submitting.set(true);
    try {
      const created = await api.createWorkload({
        id,
        kind: newKind(),
        vmm: newVmm(),
        image: newImage(),
        template: newTemplate(),
        unprivileged: true,
        vcpus: Math.max(1, Number(newVcpus()) || 2),
        memory: newMemory().trim() || "2GiB",
        network: newNetwork().trim() || "sdn.default",
        dns_name: newDns().trim(),
        cloud_init: newKind() === "vm" && createCi.enabled() ? buildCloudInitPayload(createCi) : undefined
      });
      createOpen.set(false);
      newId.set("");
      newDns.set("");
      await refreshCore();
      toast.success(`Created ${created.kind} '${created.id}'`);
      navigate(`/workloads/${encodeURIComponent(created.id)}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create workload");
    } finally {
      submitting.set(false);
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

      {/* Guided Create Workload Dialog */}
      <Dialog
        open={createOpen}
        onOpenChange={(v) => createOpen.set(v)}
        overlayClass="v-dialog-overlay"
        contentClass="v-dialog v-dialog-wide"
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreate(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Create Workload</h2>
                <p class="panel-sub">
                  Pick a runtime, image from your library, and SDN network — committed via Raft.
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => createOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field">
              <label class="field-label">Runtime</label>
              <div class="pills">
                <button
                  type="button"
                  class={() => (newKind() === "vm" ? "pill active" : "pill")}
                  onClick={() => {
                    newKind.set("vm");
                    newImage.set("debian-12-cloud");
                  }}
                >
                  Virtual Machine
                </button>
                <button
                  type="button"
                  class={() => (newKind() === "lxc" ? "pill active" : "pill")}
                  onClick={() => {
                    newKind.set("lxc");
                    newTemplate.set("debian-12");
                  }}
                >
                  LXC Container
                </button>
                <button
                  type="button"
                  class={() => (newKind() === "oci" ? "pill active" : "pill")}
                  onClick={() => {
                    newKind.set("oci");
                    newImage.set("nginx:alpine");
                  }}
                >
                  OCI Container
                </button>
              </div>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Workload ID</label>
                <input
                  class="input mono"
                  placeholder="media_server"
                  value={newId}
                  onInput={(e: Event) => newId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">SDN Network</label>
                <select
                  class="input mono"
                  value={newNetwork}
                  onChange={(e: Event) => newNetwork.set((e.target as HTMLSelectElement).value)}
                >
                  <For<string> each={networkNames} by={(n) => n}>
                    {(n) => <option value={n}>{n}</option>}
                  </For>
                </select>
              </div>
            </div>

            <Show when={() => newKind() === "vm"}>
              {() => (
                <>
                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">Hypervisor VMM</label>
                      <select
                        class="input"
                        value={newVmm}
                        onChange={(e: Event) => newVmm.set((e.target as HTMLSelectElement).value)}
                      >
                        <option value="cloud_hypervisor">
                          {() =>
                            chInstalled()
                              ? "Cloud Hypervisor (ready)"
                              : "Cloud Hypervisor (not installed)"
                          }
                        </option>
                        <option value="qemu">
                          {() =>
                            qemuInstalled()
                              ? "QEMU / KVM (ready)"
                              : "QEMU / KVM (not installed)"
                          }
                        </option>
                      </select>
                    </div>
                    <div class="field">
                      <label class="field-label">Base Image / ISO</label>
                      <select
                        class="input mono"
                        value={newImage}
                        onChange={(e: Event) => newImage.set((e.target as HTMLSelectElement).value)}
                      >
                        <For<string> each={imageSuggestions} by={(img) => img}>
                          {(img) => <option value={img}>{img}</option>}
                        </For>
                      </select>
                    </div>
                  </div>
                  <Show
                    when={() =>
                      (newVmm() === "cloud_hypervisor" && !chInstalled()) ||
                      (newVmm() === "qemu" && !qemuInstalled())
                    }
                  >
                    {() => (
                      <div
                        class="kv-item"
                        style="flex-direction: row; align-items: center; justify-content: space-between; border-color: var(--accent-border)"
                      >
                        <span class="panel-sub">
                          {() =>
                            newVmm() === "cloud_hypervisor"
                              ? "cloud-hypervisor is not installed on this host yet."
                              : "qemu-system-x86_64 is not installed on this host yet."
                          }
                        </span>
                        <Show when={isAdmin}>
                          {() => (
                            <button
                              type="button"
                              class="btn btn-sm"
                              onClick={() =>
                                void installHostComponent(
                                  newVmm() === "cloud_hypervisor" ? "cloud-hypervisor" : "qemu"
                                )
                              }
                            >
                              <Download size={12} />
                              <span>Install Now</span>
                            </button>
                          )}
                        </Show>
                      </div>
                    )}
                  </Show>
                  <div style="border-top: 1px solid var(--border); padding-top: 12px">
                    <CloudInitFields draft={createCi} />
                  </div>
                </>
              )}
            </Show>

            <Show when={() => newKind() === "lxc"}>
              {() => (
                <div class="field">
                  <label class="field-label">LXC Template</label>
                  <input
                    class="input mono"
                    placeholder="debian-12"
                    value={newTemplate}
                    onInput={(e: Event) => newTemplate.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              )}
            </Show>

            <Show when={() => newKind() === "oci"}>
              {() => (
                <div class="field">
                  <label class="field-label">OCI Image (or pick preset)</label>
                  <input
                    class="input mono"
                    placeholder="nginx:alpine"
                    value={newImage}
                    onInput={(e: Event) => newImage.set((e.target as HTMLInputElement).value)}
                  />
                  <div class="pills" style="margin-top: 6px">
                    <For<string> each={imageSuggestions} by={(img) => img}>
                      {(img) => (
                        <button
                          type="button"
                          class={() => (newImage() === img ? "pill active" : "pill")}
                          onClick={() => newImage.set(img)}
                        >
                          {img}
                        </button>
                      )}
                    </For>
                  </div>
                </div>
              )}
            </Show>

            <div class="field-row">
              <div class="field">
                <label class="field-label">vCPUs</label>
                <input
                  class="input mono"
                  type="number"
                  min={1}
                  max={128}
                  value={newVcpus}
                  onInput={(e: Event) => newVcpus.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Memory</label>
                <input
                  class="input mono"
                  placeholder="2GiB"
                  value={newMemory}
                  onInput={(e: Event) => newMemory.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Split-DNS (optional)</label>
                <input
                  class="input mono"
                  placeholder="app.local.nexus"
                  value={newDns}
                  onInput={(e: Event) => newDns.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => createOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={submitting}>
                {() => (submitting() ? "Creating…" : "Create Workload")}
              </button>
            </div>
          </form>
        )}
      </Dialog>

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

export function WorkloadDetailPage(props: { params: { id: string } }) {
  const navigate = useNavigate();
  const id = decodeURIComponent(props.params.id);
  const inspected = signal<WorkloadInspect | null>(null);
  const logs = signal<string>("");
  const liveLogs = signal<boolean>(true);
  const activeTab = signal("summary");
  const ciBusy = signal(false);
  const ciResetDisk = signal(false);
  const detailCi: CloudInitDraft = {
    enabled: signal(true),
    hostname: signal(""),
    username: signal("nexus"),
    password: signal(""),
    sshPwauth: signal(true),
    sshKeysText: signal(""),
    timezone: signal("UTC"),
    useDhcp: signal(false),
    nameserversText: signal("1.1.1.1, 8.8.8.8"),
    packagesText: signal(""),
    runcmdText: signal(""),
    customUserData: signal("")
  };
  let logStream: EventSource | null = null;

  function stopLogStream() {
    if (logStream) {
      logStream.close();
      logStream = null;
    }
  }

  function startLogStream() {
    stopLogStream();
    const es = new EventSource(`/v1/workloads/${encodeURIComponent(id)}/logs/stream`);
    logStream = es;
    es.addEventListener("log", (ev: MessageEvent) => {
      try {
        const parsed = JSON.parse(ev.data);
        if (typeof parsed.chunk === "string") {
          logs.update((prev) => `${prev}${parsed.chunk}`);
        }
      } catch {
        // ignore
      }
    });
  }

  async function loadDetail() {
    try {
      const [det, lg] = await Promise.all([api.inspectWorkload(id), api.workloadLogs(id, 200)]);
      inspected.set(det);
      hydrateCloudInitDraft(detailCi, det.cloud_init);
      logs.set(lg.logs || "");
      if (liveLogs()) startLogStream();
    } catch (err: any) {
      toast.error(err?.message || `Unable to inspect workload '${id}'`);
    }
  }

  async function saveCloudInit(restart: boolean) {
    ciBusy.set(true);
    try {
      const payload = buildCloudInitPayload(detailCi);
      payload.enabled = true;
      const res = await api.updateCloudInit(id, {
        cloud_init: payload,
        reset_disk: ciResetDisk(),
        restart
      });
      toast.success(res.message);
      ciResetDisk.set(false);
      await loadDetail();
      await refreshCore();
    } catch (err: any) {
      toast.error(err?.message || "Failed to update cloud-init configuration");
    } finally {
      ciBusy.set(false);
    }
  }

  async function doAction(action: "start" | "stop" | "restart") {
    await runWorkloadAction(id, action);
    await loadDetail();
  }

  async function doDelete() {
    try {
      await api.deleteWorkload(id);
      await refreshCore();
      toast.info(`Deleted workload '${id}'`);
      navigate("/workloads");
    } catch (err: any) {
      toast.error(err?.message || `Failed to delete '${id}'`);
    }
  }

  void loadDetail();
  onCleanup(() => stopLogStream());

  return (
    <>
      <header class="page-top">
        <div>
          <div class="breadcrumb">
            <Link href="/workloads" class="crumb-link">
              Workloads
            </Link>
            <span>/</span>
            <span class="mono">{id}</span>
          </div>
          <h1 class="page-title">{id}</h1>
          <p class="page-subtitle mono">
            {() => {
              const w = inspected()?.workload;
              return w ? `${w.kind} · ${w.ip || "unassigned"} · ${w.dns_name || "no dns"}` : "Loading…";
            }}
          </p>
        </div>

        <Show when={canOperate}>
          {() => (
            <div class="row">
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => void doAction("start")}
              >
                <Play size={12} />
                <span>Start</span>
              </button>
              <button type="button" class="btn btn-sm" onClick={() => void doAction("restart")}>
                <RotateCw size={12} />
                <span>Restart</span>
              </button>
              <button type="button" class="btn btn-sm" onClick={() => void doAction("stop")}>
                <Square size={12} />
                <span>Stop</span>
              </button>
              <button
                type="button"
                class="btn btn-sm"
                onClick={() => activeTab.set("console")}
              >
                <Terminal size={12} />
                <span>Console</span>
              </button>
              <Show when={isAdmin}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-danger btn-sm"
                    onClick={() => void doDelete()}
                  >
                    <Trash2 size={12} />
                    <span>Delete</span>
                  </button>
                )}
              </Show>
            </div>
          )}
        </Show>
      </header>

      <Tabs
        value={activeTab}
        onValueChange={(v) => activeTab.set(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        contentClass="v-tab-content"
        items={[
          {
            value: "summary",
            label: "Summary",
            content: () => (
              <section class="panel">
                <div class="kv-grid">
                  <div class="kv-item">
                    <span class="kv-key">State</span>
                    <span class="kv-val">{() => inspected()?.workload.state ?? "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Runtime</span>
                    <span class="kv-val mono">{() => inspected()?.workload.kind ?? "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">SDN IP</span>
                    <span class="kv-val mono">{() => inspected()?.workload.ip || "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Compute</span>
                    <span class="kv-val mono">
                      {() => {
                        const w = inspected()?.workload;
                        return w ? `${w.vcpus} vCPU · ${fmtMem(w.memory_bytes)}` : "—";
                      }}
                    </span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">PID</span>
                    <span class="kv-val mono">{() => inspected()?.workload.pid || "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Split-DNS</span>
                    <span class="kv-val mono">{() => inspected()?.workload.dns_name || "—"}</span>
                  </div>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Supervisor Launch Plan</span>
                  <span class="kv-val mono">{() => inspected()?.workload.command_line || "—"}</span>
                </div>
              </section>
            )
          },
          {
            value: "console",
            label: "Console",
            content: () => (
              <WebTerminal
                target={`workload:${id}`}
                title={`Workload Console · ${id}`}
                height="460px"
              />
            )
          },
          {
            value: "logs",
            label: "Live Logs",
            content: () => (
              <section class="panel">
                <div class="panel-header">
                  <div class="row" style="gap: 8px">
                    <div class="panel-title">Workload Output Stream</div>
                    <span class={() => (liveLogs() ? "badge badge-sage" : "badge badge-muted")}>
                      <span class={() => (liveLogs() ? "dot dot-sage pulse" : "dot dot-dim")} />
                      <span>{() => (liveLogs() ? "Live SSE" : "Paused")}</span>
                    </span>
                  </div>
                  <div class="row">
                    <button
                      type="button"
                      class="btn btn-sm"
                      onClick={() => {
                        const next = !liveLogs();
                        liveLogs.set(next);
                        if (next) startLogStream();
                        else stopLogStream();
                      }}
                    >
                      {() => (liveLogs() ? "Pause Stream" : "Resume Stream")}
                    </button>
                    <button type="button" class="btn btn-sm" onClick={() => void loadDetail()}>
                      Reload
                    </button>
                  </div>
                </div>
                <pre class="log-viewer mono">
                  {() => logs() || "No log output captured yet. Start the workload to stream stdout/stderr."}
                </pre>
              </section>
            )
          },
          {
            value: "cloud-init",
            label: "Cloud-Init",
            content: () => (
              <section class="panel">
                <div class="panel-header">
                  <div>
                    <div class="panel-title">NoCloud Cloud-Init Seed (`cidata`)</div>
                    <div class="panel-sub">
                      Generates a read-only ISO 9660/Joliet `cidata` seed volume attached on VM
                      boot for users, passwords, SSH keys, static SDN IP, packages, and runcmd.
                    </div>
                  </div>
                </div>

                <Show
                  when={() => inspected()?.workload.kind.startsWith("vm") ?? true}
                  fallback={
                    <div class="empty">Cloud-Init is only available on Virtual Machine workloads.</div>
                  }
                >
                  {() => (
                    <div style="display: flex; flex-direction: column; gap: 16px">
                      <CloudInitFields draft={detailCi} alwaysExpanded />

                      <div
                        class="row"
                        style="justify-content: space-between; padding-top: 12px; border-top: 1px solid var(--border); flex-wrap: wrap; gap: 12px"
                      >
                        <label class="row" style="gap: 8px; cursor: pointer">
                          <input
                            type="checkbox"
                            checked={ciResetDisk}
                            onChange={(e: Event) =>
                              ciResetDisk.set((e.target as HTMLInputElement).checked)
                            }
                          />
                          <span class="panel-sub">
                            Reset VM root disk from base image (forces cloud-init first-boot to
                            re-run on an already-booted VM)
                          </span>
                        </label>

                        <Show when={canOperate}>
                          {() => (
                            <div class="row">
                              <button
                                type="button"
                                class="btn"
                                disabled={ciBusy}
                                onClick={() => void saveCloudInit(false)}
                              >
                                Save Seed
                              </button>
                              <button
                                type="button"
                                class="btn btn-primary"
                                disabled={ciBusy}
                                onClick={() => void saveCloudInit(true)}
                              >
                                {() => (ciBusy() ? "Applying…" : "Save & Reboot VM")}
                              </button>
                            </div>
                          )}
                        </Show>
                      </div>
                    </div>
                  )}
                </Show>
              </section>
            )
          },
          {
            value: "config",
            label: "Config Preview",
            content: () => (
              <section class="panel">
                <div class="panel-title">Rendered Runtime Specification</div>
                <pre class="log-viewer mono">
                  {() => inspected()?.config_preview || "No config preview available."}
                </pre>
              </section>
            )
          }
        ]}
      />
    </>
  );
}

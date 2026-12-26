import { computed, effect, onCleanup, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { Tabs, toast } from "@epoch32/visage/ui";
import { Download, Loader2, Play, RotateCw, Square, Trash2 } from "lucide-react";
import { api, type WorkloadInspect } from "../../api";
import { workloadExtrasApi } from "../../api/workloadExtras";
import {
  buildCloudInitPayload,
  type CloudInitDraft,
  CloudInitFields,
  hydrateCloudInitDraft
} from "../../components/CloudInitForm";
import { AnsiLogViewer } from "../../components/AnsiLogViewer";
import { askConfirm } from "../../components/ConfirmDialog";
import { confirmAndDeleteWorkload } from "./deleteWorkload";
import { CopyChip } from "../../components/CopyChip";
import { VncDisplay } from "../../components/VncDisplay";
import { WebTerminal } from "../../components/WebTerminal";
import {
  canOperate,
  fmtMem,
  isAdmin,
  refreshCore,
  runWorkloadAction,
  workloadBusy,
  workloadsRev
} from "../../store";
import { createUrlTab } from "../../utils/urlTab";
import { BackupsPanel } from "../offload/BackupsPanel";
import { stateBadge, stateDot } from "./stateHelpers";
import { WorkloadCloneActions } from "./WorkloadCloneActions";
import { WorkloadEditTab } from "./WorkloadEditTab";
import { WorkloadFilesTab } from "./WorkloadFilesTab";
import { WorkloadMetricsStrip } from "./WorkloadMetricsStrip";
import { WorkloadMigrateModal } from "./WorkloadMigrateModal";
import { WorkloadNicsTable } from "./WorkloadNicsTable";
import { WorkloadPublishedRoutes } from "./WorkloadPublishedRoutes";
import { WorkloadSleepButton } from "./WorkloadSleepButton";
import { WorkloadSandboxBanner } from "./SandboxBanner";
import { WorkloadSnapshotsTab } from "./WorkloadSnapshotsTab";

export function WorkloadDetailPage(props: { params: { id: string } }) {
  const navigate = useNavigate();
  const id = decodeURIComponent(props.params.id);
  const inspected = signal<WorkloadInspect | null>(null);
  const logs = signal<string>("");
  const liveLogs = signal<boolean>(true);
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("summary", [
    "summary",
    "display",
    "files",
    "edit",
    "snapshots",
    "backups",
    "console",
    "logs",
    "cloud-init",
    "config"
  ]);
  const ciBusy = signal(false);
  const ciResetDisk = signal(false);
  const pullBusy = signal(false);
  const detailCi: CloudInitDraft = {
    enabled: signal(true),
    hostname: signal(""),
    username: signal("klyro"),
    password: signal(""),
    sshPwauth: signal(true),
    sshKeysText: signal(""),
    timezone: signal("UTC"),
    useDhcp: signal(false),
    nameserversText: signal(""),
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
    if (ciResetDisk()) {
      const ok = await askConfirm({
        title: `Wipe & rebuild root disk for '${id}'?`,
        description:
          "Resetting the VM root disk erases all data inside the guest OS and re-clones from the base image so Cloud-Init runs fresh on next boot.",
        confirmLabel: "Wipe Disk & Apply",
        danger: true,
        requireText: id
      });
      if (!ok) return;
    }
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

  async function doPullRecreate() {
    pullBusy.set(true);
    try {
      const res = await workloadExtrasApi.pullRecreateOci(id);
      toast.info(`Pulling latest ${res.image} & recreating '${id}'…`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to pull & recreate OCI container");
    } finally {
      pullBusy.set(false);
    }
  }

  async function doDelete() {
    const deleted = await confirmAndDeleteWorkload(id);
    if (deleted) {
      navigate("/workloads");
    }
  }

  const hasWorkload = computed(() => Boolean(inspected()?.workload));

  void loadDetail();
  let lastRev = workloadsRev();
  effect(() => {
    const rev = workloadsRev();
    if (rev !== lastRev) {
      lastRev = rev;
      void loadDetail();
    }
  });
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
          <div class="row" style="gap: 10px; align-items: center">
            <h1 class="page-title">{id}</h1>
            <Show when={hasWorkload}>
              {() => (
                <span class={() => stateBadge(inspected()?.workload.state ?? "stopped")}>
                  <span class={() => stateDot(inspected()?.workload.state ?? "stopped")} />
                  <span>{() => inspected()?.workload.state ?? ""}</span>
                </span>
              )}
            </Show>
          </div>
        </div>

        <Show when={canOperate}>
          {() => (
            <div class="row">
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={() => Boolean(workloadBusy()[id])}
                onClick={() => void doAction("start")}
              >
                {() =>
                  workloadBusy()[id] === "start" ? (
                    <Loader2 size={12} class="spin" />
                  ) : (
                    <Play size={12} />
                  )
                }
                <span>{() => (workloadBusy()[id] === "start" ? "Starting…" : "Start")}</span>
              </button>
              <button
                type="button"
                class="btn btn-sm"
                disabled={() => Boolean(workloadBusy()[id])}
                onClick={() => void doAction("restart")}
              >
                {() =>
                  workloadBusy()[id] === "restart" ? (
                    <Loader2 size={12} class="spin" />
                  ) : (
                    <RotateCw size={12} />
                  )
                }
                <span>{() => (workloadBusy()[id] === "restart" ? "Restarting…" : "Restart")}</span>
              </button>
              <button
                type="button"
                class="btn btn-sm"
                disabled={() => Boolean(workloadBusy()[id])}
                onClick={() => void doAction("stop")}
              >
                {() =>
                  workloadBusy()[id] === "stop" ? (
                    <Loader2 size={12} class="spin" />
                  ) : (
                    <Square size={12} />
                  )
                }
                <span>{() => (workloadBusy()[id] === "stop" ? "Stopping…" : "Stop")}</span>
              </button>
              <WorkloadSleepButton
                workloadId={id}
                state={() => inspected()?.workload.state}
                kind={() => inspected()?.workload.kind}
                memoryBytes={() => inspected()?.workload.memory_bytes}
                onDone={loadDetail}
              />
              <Show when={() => inspected()?.workload.kind === "oci"}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={pullBusy}
                    onClick={() => void doPullRecreate()}
                  >
                    {() =>
                      pullBusy() ? <Loader2 size={12} class="spin" /> : <Download size={12} />
                    }
                    <span>{() => (pullBusy() ? "Pulling…" : "Pull & Recreate")}</span>
                  </button>
                )}
              </Show>
              <WorkloadCloneActions workloadId={id} inspected={inspected} />
              <WorkloadMigrateModal
                workloadId={id}
                currentNode={() => inspected()?.workload.target_node}
                onMigrated={loadDetail}
              />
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

      <WorkloadSandboxBanner workloadId={id} />

      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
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
                    <span class="kv-key">Runtime</span>
                    <span class="kv-val mono">{() => inspected()?.workload.kind ?? "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">SDN / DHCP IP</span>
                    <span class="kv-val mono">
                      {() => {
                        const wk = inspected()?.workload;
                        if (!wk) return "—";
                        const live = wk.dhcp_ip;
                        return live ? (
                          <div class="row" style="gap: 6px">
                            <CopyChip value={live} />
                            <span class="badge badge-sage">DHCP</span>
                          </div>
                        ) : wk.ip ? (
                          <CopyChip value={wk.ip} />
                        ) : (
                          "—"
                        );
                      }}
                    </span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Split-DNS</span>
                    <span class="kv-val mono">
                      {() => {
                        const dns = inspected()?.workload.dns_name;
                        return dns ? <CopyChip value={dns} /> : "—";
                      }}
                    </span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">vCPUs</span>
                    <span class="kv-val mono">
                      {() => (inspected()?.workload ? String(inspected()!.workload.vcpus) : "—")}
                    </span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Memory</span>
                    <span class="kv-val mono">
                      {() =>
                        inspected()?.workload
                          ? fmtMem(inspected()!.workload.memory_bytes)
                          : "—"
                      }
                    </span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">PID</span>
                    <span class="kv-val mono">{() => inspected()?.workload.pid || "—"}</span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Boot Policy</span>
                    <span class="kv-val mono">
                      {() => (inspected()?.start_on_boot ? "Auto-start" : "Manual")}
                    </span>
                  </div>
                  <div class="kv-item">
                    <span class="kv-key">Target Node</span>
                    <span class="kv-val mono">
                      {() => {
                        const tn = inspected()?.workload.target_node;
                        return tn ? `node-${tn}` : "Auto";
                      }}
                    </span>
                  </div>
                </div>
                <WorkloadMetricsStrip
                  workloadId={id}
                  running={() => inspected()?.workload.state === "running"}
                  memoryLimitBytes={() => inspected()?.workload.memory_bytes ?? 0}
                />
                <div class="kv-item">
                  <span class="kv-key">Supervisor Launch Plan</span>
                  <span class="kv-val mono">{() => inspected()?.workload.command_line || "—"}</span>
                </div>

                <WorkloadNicsTable nics={() => inspected()?.nics ?? []} />

                <WorkloadPublishedRoutes
                  workloadId={id}
                  workloadIp={() => inspected()?.workload.dhcp_ip || inspected()?.workload.ip}
                />
              </section>
            )
          },
          {
            value: "display",
            label: "Display (GUI)",
            content: () => (
              <Show when={() => activeTab() === "display"}>
                {() => <VncDisplay workloadId={id} />}
              </Show>
            )
          },
          {
            value: "files",
            label: "Files",
            content: () => (
              <Show when={() => activeTab() === "files"}>
                {() => <WorkloadFilesTab workloadId={id} onMutated={loadDetail} />}
              </Show>
            )
          },
          {
            value: "edit",
            label: "Resources & Mounts",
            content: () => (
              <Show when={() => activeTab() === "edit"}>
                {() => (
                  <WorkloadEditTab workloadId={id} inspected={inspected} onSaved={loadDetail} />
                )}
              </Show>
            )
          },
          {
            value: "snapshots",
            label: "Snapshots",
            content: () => (
              <Show when={() => activeTab() === "snapshots"}>
                {() => (
                  <WorkloadSnapshotsTab
                    workloadId={id}
                    isVm={() => inspected()?.workload.kind.startsWith("vm") ?? false}
                    isRunning={() => inspected()?.workload.state === "running"}
                    onMutated={loadDetail}
                  />
                )}
              </Show>
            )
          },
          {
            value: "backups",
            label: "Backups",
            content: () => (
              <Show when={() => activeTab() === "backups"}>
                {() => <BackupsPanel workloadId={id} />}
              </Show>
            )
          },
          {
            value: "console",
            label: "Console",
            content: () => (
              <Show when={() => activeTab() === "console"}>
                {() => (
                  <WebTerminal
                    target={`workload:${id}`}
                    title={`Workload Console · ${id}`}
                    height="460px"
                  />
                )}
              </Show>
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
                <Show when={() => activeTab() === "logs"}>
                  {() => (
                    <AnsiLogViewer
                      content={logs}
                      height="460px"
                      emptyText="No log output captured yet. Start the workload to stream stdout/stderr."
                    />
                  )}
                </Show>
              </section>
            )
          },
          {
            value: "cloud-init",
            label: "Cloud-Init",
            content: () => (
              <section class="panel">
                <div class="panel-header">
                  <div class="panel-title">NoCloud Cloud-Init Seed (`cidata`)</div>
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

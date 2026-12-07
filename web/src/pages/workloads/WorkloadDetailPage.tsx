import { computed, For, onCleanup, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { Tabs, toast } from "@epoch32/visage/ui";
import {
  ExternalLink,
  Globe,
  Loader2,
  Play,
  RotateCw,
  ShieldCheck,
  Square,
  Trash2
} from "lucide-react";
import { api, type PublishedRoute, type WorkloadInspect } from "../../api";
import {
  buildCloudInitPayload,
  type CloudInitDraft,
  CloudInitFields,
  hydrateCloudInitDraft
} from "../../components/CloudInitForm";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { VncDisplay } from "../../components/VncDisplay";
import { WebTerminal } from "../../components/WebTerminal";
import {
  canOperate,
  fmtMem,
  isAdmin,
  publishedRoutes,
  publishRouteWorkloadId,
  refreshCore,
  runWorkloadAction,
  workloadBusy
} from "../../store";
import { createUrlTab } from "../../utils/urlTab";
import { BackupsPanel } from "../offload/BackupsPanel";
import { stateBadge, stateDot } from "./stateHelpers";
import { WorkloadEditTab } from "./WorkloadEditTab";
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

  async function doDelete() {
    const ok = await askConfirm({
      title: `Delete workload '${id}'?`,
      description:
        "This stops the workload, removes it from Raft cluster state, and releases its SDN IP lease.",
      confirmLabel: "Delete Workload",
      danger: true,
      requireText: id
    });
    if (!ok) return;
    try {
      await api.deleteWorkload(id);
      await refreshCore();
      toast.info(`Deleted workload '${id}'`);
      navigate("/workloads");
    } catch (err: any) {
      toast.error(err?.message || `Failed to delete '${id}'`);
    }
  }

  const workloadRoutes = computed<PublishedRoute[]>(() => {
    const ip = inspected()?.workload.ip || "";
    return publishedRoutes().routes.filter(
      (r) => r.workload_id === id || (Boolean(ip) && r.upstream_host === ip)
    );
  });

  function openPublishRoute() {
    publishRouteWorkloadId.set(id);
    navigate("/networking?tab=routes");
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
          <div class="row" style="gap: 10px; align-items: center">
            <h1 class="page-title">{id}</h1>
            <Show when={() => Boolean(inspected()?.workload)}>
              {() => {
                const st = inspected()!.workload.state;
                return (
                  <span class={stateBadge(st)}>
                    <span class={stateDot(st)} />
                    <span>{st}</span>
                  </span>
                );
              }}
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
                    <span class="kv-key">SDN IP</span>
                    <span class="kv-val mono">
                      {() => {
                        const ip = inspected()?.workload.ip;
                        return ip ? <CopyChip value={ip} /> : "—";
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
                    <span class="kv-key">Attached Mounts</span>
                    <span class="kv-val mono">
                      {() => String(inspected()?.mounts?.length ?? 0)}
                    </span>
                  </div>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Supervisor Launch Plan</span>
                  <span class="kv-val mono">{() => inspected()?.workload.command_line || "—"}</span>
                </div>

                <div
                  style="padding-top: 14px; border-top: 1px solid var(--border); display: flex; flex-direction: column; gap: 10px"
                >
                  <div class="panel-header">
                    <div class="row" style="gap: 8px">
                      <Globe size={14} color="#b4a7e8" />
                      <span class="panel-title">Published HTTPS Routes</span>
                    </div>
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-sm"
                          onClick={openPublishRoute}
                        >
                          <Globe size={12} />
                          <span>Publish HTTPS Route</span>
                        </button>
                      )}
                    </Show>
                  </div>
                  <Show
                    when={() => workloadRoutes().length > 0}
                    fallback={
                      <span class="panel-sub">
                        Not exposed externally yet. Publish a Caddy HTTPS subdomain (with optional
                        Authelia SSO) in one click.
                      </span>
                    }
                  >
                    {() => (
                      <div class="table-shell">
                        <table>
                          <thead>
                            <tr>
                              <th>Public URL</th>
                              <th>Upstream Port</th>
                              <th>Access Policy</th>
                            </tr>
                          </thead>
                          <tbody>
                            <For<PublishedRoute> each={workloadRoutes} by={(r) => r.hostname}>
                              {(r) => (
                                <tr>
                                  <td>
                                    <a
                                      href={`https://${r.hostname}`}
                                      target="_blank"
                                      rel="noopener noreferrer"
                                      class="mono"
                                      style="font-weight: 700; color: var(--text); text-decoration: none; display: inline-flex; align-items: center; gap: 6px"
                                    >
                                      <span>{`https://${r.hostname}`}</span>
                                      <ExternalLink size={12} color="#b4a7e8" />
                                    </a>
                                  </td>
                                  <td class="mono">{`${r.upstream_scheme}://:${r.upstream_port}`}</td>
                                  <td>
                                    <span class={r.protect_sso ? "badge badge-accent" : "badge badge-sage"}>
                                      {r.protect_sso ? <ShieldCheck size={12} /> : null}
                                      <span>{r.protect_sso ? "Authelia SSO" : "Public"}</span>
                                    </span>
                                  </td>
                                </tr>
                              )}
                            </For>
                          </tbody>
                        </table>
                      </div>
                    )}
                  </Show>
                </div>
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
            value: "edit",
            label: "Resources & Mounts",
            content: () => (
              <WorkloadEditTab workloadId={id} inspected={inspected} onSaved={loadDetail} />
            )
          },
          {
            value: "snapshots",
            label: "Snapshots",
            content: () => <WorkloadSnapshotsTab workloadId={id} onMutated={loadDetail} />
          },
          {
            value: "backups",
            label: "Backups",
            content: () => <BackupsPanel workloadId={id} />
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

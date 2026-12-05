import { computed, For, Show } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import { Tabs, toast } from "@epoch32/visage/ui";
import { Cpu, Power, RotateCw } from "lucide-react";
import {
  api,
  type HostServiceInfo,
  type PendingPackage,
  type SnapshotItem
} from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { WebTerminal } from "../../components/WebTerminal";
import {
  fmtMem,
  fmtUptime,
  host,
  isAdmin,
  nodes,
  pinnedNodeIds,
  runApplyUpdates,
  runCheckUpdates,
  runRollback,
  snapshots,
  status,
  togglePinNode,
  updateBusy,
  updateInfo
} from "../../store";
import { createUrlTab } from "../../utils/urlTab";
import { NodeDisksTab } from "./NodeDisksTab";
import { NodeLogsTab } from "./NodeLogsTab";
import { NodePackagesTab } from "./NodePackagesTab";
import { NodeProcessesTab } from "./NodeProcessesTab";
import { NodeServicesTab } from "./NodeServicesTab";

export function NodeDetailPage(props: { params: { id: string } }) {
  const nodeId = Number(props.params.id);
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("overview", [
    "overview",
    "services",
    "packages",
    "disks",
    "processes",
    "logs",
    "terminal",
    "updates"
  ]);
  const node = computed(() => nodes().find((n) => n.node_id === nodeId) ?? null);
  const isLocal = computed(() => status()?.node_id === nodeId);

  async function handlePower(action: "reboot" | "poweroff") {
    const label = host()?.hostname ?? `node-${nodeId}`;
    const ok = await askConfirm({
      title: action === "reboot" ? `Reboot ${label}?` : `Shut down ${label}?`,
      description:
        action === "reboot"
          ? "Reboots the physical machine immediately. Running VMs, containers, and this web panel will temporarily disconnect."
          : "Powers off the physical machine completely. Physical or IPMI access will be required to turn it back on.",
      confirmLabel: action === "reboot" ? "Reboot Host" : "Power Off Host",
      danger: true,
      requireText: label
    });
    if (!ok) return;
    try {
      const res = await api.hostPower(action);
      toast.info(res.message);
    } catch (err: any) {
      toast.error(err?.message || `Failed to ${action} host`);
    }
  }

  return (
    <>
      <header class="page-top">
        <div>
          <div class="breadcrumb">
            <Link href="/nodes" class="crumb-link">
              Machines
            </Link>
            <span>/</span>
            <span class="mono">{`node-${nodeId}`}</span>
          </div>
          <h1 class="page-title">
            {() => (isLocal() && host() ? host()!.hostname : `node-${nodeId}`)}
          </h1>
        </div>

        <div class="row">
          <button
            type="button"
            class="btn btn-sm"
            onClick={() => togglePinNode(nodeId)}
          >
            {() => (pinnedNodeIds().includes(nodeId) ? "★ Pinned" : "☆ Pin Machine")}
          </button>
          <Show when={() => isLocal() && isAdmin()}>
            {() => (
              <>
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => void handlePower("reboot")}
                >
                  <RotateCw size={12} />
                  <span>Reboot</span>
                </button>
                <button
                  type="button"
                  class="btn btn-danger btn-sm"
                  onClick={() => void handlePower("poweroff")}
                >
                  <Power size={12} />
                  <span>Power Off</span>
                </button>
              </>
            )}
          </Show>
        </div>
      </header>

      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        contentClass="v-tab-content"
        items={[
          {
            value: "overview",
            label: "Hardware & Raft",
            content: () => (
              <div style="display: flex; flex-direction: column; gap: 18px">
                <Show when={() => isLocal() && Boolean(host())}>
                  {() => (
                    <section class="panel">
                      <div class="panel-header">
                        <div class="row" style="gap: 8px">
                          <Cpu size={15} />
                          <div>
                            <div class="panel-title">Physical Host</div>
                            <div class="panel-sub">{() => host()!.cpu_model}</div>
                          </div>
                        </div>
                        <span
                          class={() =>
                            host()!.kvm_available ? "badge badge-sage" : "badge badge-muted"
                          }
                        >
                          {() => (host()!.kvm_available ? "KVM Ready" : "No /dev/kvm")}
                        </span>
                      </div>

                      <div class="kv-grid">
                        <div class="kv-item">
                          <span class="kv-key">CPU Cores</span>
                          <span class="kv-val mono">{() => `${host()!.cpu_cores}`}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Load Average (1m)</span>
                          <span class="kv-val mono">{() => host()!.load_avg[0].toFixed(2)}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Memory</span>
                          <span class="kv-val mono">
                            {() =>
                              `${fmtMem(host()!.mem_used_bytes)} / ${fmtMem(host()!.mem_total_bytes)}`
                            }
                          </span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Operating System</span>
                          <span class="kv-val">{() => host()!.os_name}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Kernel</span>
                          <span class="kv-val mono">{() => host()!.kernel}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Architecture</span>
                          <span class="kv-val mono">{() => host()!.arch}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Uptime</span>
                          <span class="kv-val mono">{() => fmtUptime(host()!.uptime_secs)}</span>
                        </div>
                      </div>

                      <div class="service-pills" style="margin-top: 4px">
                        <For<HostServiceInfo> each={() => host()!.services} by={(s) => s.name}>
                          {(s) => (
                            <span
                              class={
                                s.state === "active" || s.state === "available"
                                  ? "svc-pill ok"
                                  : "svc-pill dim"
                              }
                            >
                              <span
                                class={
                                  s.state === "active" || s.state === "available"
                                    ? "dot dot-sage"
                                    : "dot dot-dim"
                                }
                              />
                              <span class="mono">{s.name}</span>
                            </span>
                          )}
                        </For>
                      </div>
                    </section>
                  )}
                </Show>

                <section class="panel">
                  <div class="panel-header">
                    <div>
                      <div class="panel-title">Raft Consensus</div>
                      <div class="panel-sub">Embedded openraft + redb control plane state</div>
                    </div>
                  </div>
                  <div class="kv-grid">
                    <div class="kv-item">
                      <span class="kv-key">Node ID</span>
                      <span class="kv-val mono">{`node-${nodeId}`}</span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Role</span>
                      <span class="kv-val">
                        {() => {
                          const n = node();
                          if (!n) return "Unknown";
                          return n.is_leader ? "Leader" : n.is_voter ? "Voter" : "Learner";
                        }}
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">gRPC Endpoint</span>
                      <span class="kv-val mono">{() => node()?.addr ?? "—"}</span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Raft Term</span>
                      <span class="kv-val mono">{() => String(status()?.raft_term ?? 0)}</span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Applied Index</span>
                      <span class="kv-val mono">{() => `#${status()?.last_applied_index ?? 0}`}</span>
                    </div>
                  </div>
                </section>
              </div>
            )
          },
          {
            value: "services",
            label: "Services",
            content: () => (
              <Show
                when={isLocal}
                fallback={
                  <div class="panel">
                    <div class="panel-title">Systemd Services</div>
                    <p class="panel-sub">
                      Direct systemd management is currently active for the local node.
                    </p>
                  </div>
                }
              >
                {() => <NodeServicesTab />}
              </Show>
            )
          },
          {
            value: "packages",
            label: "Packages",
            content: () => (
              <Show
                when={isLocal}
                fallback={
                  <div class="panel">
                    <div class="panel-title">APT Packages</div>
                    <p class="panel-sub">
                      Direct Debian package management is currently active for the local node.
                    </p>
                  </div>
                }
              >
                {() => <NodePackagesTab />}
              </Show>
            )
          },
          {
            value: "disks",
            label: "Disks & NVMe",
            content: () => (
              <Show
                when={isLocal}
                fallback={
                  <div class="panel">
                    <div class="panel-title">Physical Disks &amp; NVMe</div>
                    <p class="panel-sub">
                      Direct disk and NVMe SMART inspection is currently active for the local node.
                    </p>
                  </div>
                }
              >
                {() => <NodeDisksTab />}
              </Show>
            )
          },
          {
            value: "processes",
            label: "Processes",
            content: () => (
              <Show
                when={isLocal}
                fallback={
                  <div class="panel">
                    <div class="panel-title">Host Processes</div>
                    <p class="panel-sub">
                      Live process inspection is currently active for the local node.
                    </p>
                  </div>
                }
              >
                {() => <NodeProcessesTab />}
              </Show>
            )
          },
          {
            value: "logs",
            label: "System Logs",
            content: () => (
              <Show
                when={isLocal}
                fallback={
                  <div class="panel">
                    <div class="panel-title">Host System Logs</div>
                    <p class="panel-sub">
                      Direct journald inspection is currently active for the local node.
                    </p>
                  </div>
                }
              >
                {() => <NodeLogsTab />}
              </Show>
            )
          },
          {
            value: "terminal",
            label: "Terminal",
            content: () => (
              <Show
                when={() => isLocal() && isAdmin()}
                fallback={
                  <div class="panel">
                    <div class="panel-title">Host Terminal Unavailable</div>
                    <p class="panel-sub">
                      {() =>
                        !isLocal()
                          ? "Direct browser PTY is active for the local node you are connected to."
                          : "Admin role is required to open an interactive host shell."
                      }
                    </p>
                  </div>
                }
              >
                {() => (
                  <WebTerminal
                    target="host"
                    title={`Host Shell (${host()?.hostname ?? `node-${nodeId}`})`}
                    height="460px"
                  />
                )}
              </Show>
            )
          },
          {
            value: "updates",
            label: "Snapshots",
            content: () => (
              <div style="display: flex; flex-direction: column; gap: 18px">
                <section class="panel">
                  <div class="panel-header">
                    <div>
                      <div class="panel-title">Signed Nexus Updates</div>
                      <div class="panel-sub">
                        Auto-snapshots rootfs before upgrade and keeps running VMs/containers alive.
                      </div>
                    </div>
                    <div class="row">
                      <button
                        type="button"
                        class="btn btn-sm"
                        disabled={updateBusy}
                        onClick={() => void runCheckUpdates()}
                      >
                        Check Updates
                      </button>
                      <Show when={isAdmin}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-primary btn-sm"
                            disabled={updateBusy}
                            onClick={() => void runApplyUpdates(true)}
                          >
                            Apply Nexus Only
                          </button>
                        )}
                      </Show>
                    </div>
                  </div>

                  <Show
                    when={() => (updateInfo()?.pending.length ?? 0) > 0}
                    fallback={
                      <div class="empty">
                        {() =>
                          updateInfo()
                            ? `All packages up to date on channel '${updateInfo()!.channel}'.`
                            : "Click Check Updates to query the signed APT repository."
                        }
                      </div>
                    }
                  >
                    {() => (
                      <div class="table-shell">
                        <table>
                          <thead>
                            <tr>
                              <th>Package</th>
                              <th>Installed</th>
                              <th>Candidate</th>
                            </tr>
                          </thead>
                          <tbody>
                            <For<PendingPackage>
                              each={() => updateInfo()?.pending ?? []}
                              by={(p) => p.name}
                            >
                              {(p) => (
                                <tr>
                                  <td class="mono" style="font-weight: 700">
                                    {p.name}
                                  </td>
                                  <td class="mono">{p.current_version}</td>
                                  <td class="mono" style="color: var(--sage)">
                                    {p.candidate_version}
                                  </td>
                                </tr>
                              )}
                            </For>
                          </tbody>
                        </table>
                      </div>
                    )}
                  </Show>
                </section>

                <section class="table-shell">
                  <div class="table-bar">
                    <span class="panel-title">Pre-Upgrade Snapshots</span>
                    <span class="panel-sub mono">{() => `${snapshots().length} snapshot(s)`}</span>
                  </div>
                  <table>
                    <thead>
                      <tr>
                        <th>Snapshot ID</th>
                        <th>Backend</th>
                        <th>Created</th>
                        <th style="width: 110px" />
                      </tr>
                    </thead>
                    <tbody>
                      <For<SnapshotItem>
                        each={snapshots}
                        by={(s) => s.id}
                        fallback={
                          <tr>
                            <td colSpan={4}>
                              <div class="empty">No rootfs snapshots recorded on this machine.</div>
                            </td>
                          </tr>
                        }
                      >
                        {(s) => (
                          <tr>
                            <td class="mono" style="font-weight: 700">
                              {s.id}
                            </td>
                            <td class="mono">{s.backend}</td>
                            <td class="mono">{s.created}</td>
                            <td>
                              <Show when={isAdmin}>
                                {() => (
                                  <button
                                    type="button"
                                    class="btn btn-sm"
                                    onClick={() => void runRollback(s.id)}
                                  >
                                    Rollback
                                  </button>
                                )}
                              </Show>
                            </td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </section>
              </div>
            )
          }
        ]}
      />
    </>
  );
}

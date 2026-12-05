import { computed, For, Show } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import { Tabs } from "@epoch32/visage/ui";
import { Cpu, Terminal } from "lucide-react";
import {
  type HostServiceInfo,
  type PendingPackage,
  type SnapshotItem
} from "../../api";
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

export function NodeDetailPage(props: { params: { id: string } }) {
  const nodeId = Number(props.params.id);
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("overview", [
    "overview",
    "terminal",
    "updates"
  ]);
  const node = computed(() => nodes().find((n) => n.node_id === nodeId) ?? null);
  const isLocal = computed(() => status()?.node_id === nodeId);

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
          <p class="page-subtitle mono">
            {() => {
              const n = node();
              const h = isLocal() ? host() : null;
              if (h && n) return `${n.addr} · ${h.os_name} (${h.kernel}) · up ${fmtUptime(h.uptime_secs)}`;
              return n ? n.addr : "Cluster machine";
            }}
          </p>
        </div>

        <div class="row">
          <button
            type="button"
            class="btn btn-sm"
            onClick={() => togglePinNode(nodeId)}
          >
            {() => (pinnedNodeIds().includes(nodeId) ? "★ Pinned" : "☆ Pin Machine")}
          </button>
          <Show when={isLocal}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => setActiveTab("terminal")}
              >
                <Terminal size={13} />
                <span>Open Terminal</span>
              </button>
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
                        <span class={() => (host()!.kvm_available ? "badge badge-sage" : "badge badge-muted")}>
                          {() => (host()!.kvm_available ? "KVM Ready" : "No /dev/kvm")}
                        </span>
                      </div>

                      <div class="kv-grid">
                        <div class="kv-item">
                          <span class="kv-key">CPU Cores &amp; Load</span>
                          <span class="kv-val mono">
                            {() =>
                              `${host()!.cpu_cores} cores · load ${host()!.load_avg[0].toFixed(2)}`
                            }
                          </span>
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
                          <span class="kv-key">Kernel &amp; Arch</span>
                          <span class="kv-val mono">
                            {() => `${host()!.kernel} (${host()!.arch})`}
                          </span>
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
                              <span class="mono">{`${s.name}: ${s.state}`}</span>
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
                      <span class="kv-key">Raft Term / Index</span>
                      <span class="kv-val mono">
                        {() =>
                          `Term ${status()?.raft_term ?? 0} · #${status()?.last_applied_index ?? 0}`
                        }
                      </span>
                    </div>
                  </div>
                </section>
              </div>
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
                    title={`Host Shell · ${host()?.hostname ?? `node-${nodeId}`}`}
                    height="460px"
                  />
                )}
              </Show>
            )
          },
          {
            value: "updates",
            label: "Updates & Snapshots",
            content: () => (
              <div style="display: flex; flex-direction: column; gap: 18px">
                <section class="panel">
                  <div class="panel-header">
                    <div>
                      <div class="panel-title">Signed APT Updates</div>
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
                            ? `Channel ${updateInfo()!.channel} · All packages up to date.`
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

import { computed, For, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { Dialog, Tabs, toast } from "@epoch32/visage/ui";
import { Check, Copy, Cpu, KeyRound, Plus, Server, Terminal } from "lucide-react";
import {
  api,
  type ClusterNode,
  type HostServiceInfo,
  type JoinTokenResponse,
  type PendingPackage,
  type SnapshotItem
} from "../api";
import { WebTerminal } from "../components/WebTerminal";
import {
  fmtMem,
  fmtUptime,
  host,
  isAdmin,
  nodes,
  pinnedNodeIds,
  quorumSize,
  refreshCore,
  runApplyUpdates,
  runCheckUpdates,
  runRollback,
  snapshots,
  status,
  togglePinNode,
  updateBusy,
  updateInfo,
  voterCount
} from "../store";

const PAGE_SIZE = 25;

export function NodesPage() {
  const navigate = useNavigate();
  const search = signal("");
  const roleFilter = signal<"all" | "leader" | "voter" | "learner" | "pinned">("all");
  const page = signal(0);

  // Add Machine modal state
  const joinOpen = signal(false);
  const joinMode = signal<"guided" | "manual">("guided");
  const joinToken = signal<JoinTokenResponse | null>(null);
  const copied = signal(false);
  const joinId = signal("2");
  const joinAddr = signal("10.0.0.12:50051");
  const joinBusy = signal(false);

  async function openAddMachine() {
    joinOpen.set(true);
    joinMode.set("guided");
    copied.set(false);
    if (!joinToken()) {
      await generateJoinCmd();
    }
  }

  async function generateJoinCmd() {
    joinBusy.set(true);
    try {
      const res = await api.createJoinToken();
      joinToken.set(res);
      joinId.set(String(res.next_node_id));
    } catch (err: any) {
      toast.error(err?.message || "Failed to generate join token");
    } finally {
      joinBusy.set(false);
    }
  }

  async function copyJoinCommand() {
    const cmd = joinToken()?.command;
    if (!cmd) return;
    try {
      await navigator.clipboard.writeText(cmd);
      copied.set(true);
      toast.success("Join command copied to clipboard");
      setTimeout(() => copied.set(false), 2000);
    } catch {
      toast.info("Select and copy the command manually");
    }
  }

  async function handleJoinManual(e: Event) {
    e.preventDefault();
    const id = Number(joinId());
    const addr = joinAddr().trim();
    if (!Number.isFinite(id) || id < 2 || !addr) {
      toast.error("Enter a valid Node ID (>= 2) and peer gRPC address");
      return;
    }
    joinBusy.set(true);
    try {
      await api.joinCluster(id, addr);
      joinOpen.set(false);
      await refreshCore();
      toast.success(`Joined node-${id} (${addr}) to Raft quorum`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to join peer node");
    } finally {
      joinBusy.set(false);
    }
  }

  const filtered = computed<ClusterNode[]>(() => {
    const q = search().trim().toLowerCase();
    const rf = roleFilter();
    const pinnedSet = new Set(pinnedNodeIds());

    return nodes().filter((n) => {
      if (rf === "leader" && !n.is_leader) return false;
      if (rf === "voter" && !n.is_voter) return false;
      if (rf === "learner" && n.is_voter) return false;
      if (rf === "pinned" && !pinnedSet.has(n.node_id)) return false;
      if (!q) return true;
      return `node-${n.node_id}`.includes(q) || n.addr.toLowerCase().includes(q);
    });
  });

  const totalPages = computed(() => Math.max(1, Math.ceil(filtered().length / PAGE_SIZE)));

  const paged = computed<ClusterNode[]>(() => {
    const p = Math.min(page(), totalPages() - 1);
    return filtered().slice(p * PAGE_SIZE, (p + 1) * PAGE_SIZE);
  });

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Machines</h1>
          <p class="page-subtitle mono">
            {() =>
              `${nodes().length} machine(s) · ${voterCount()} Raft voters · quorum ${quorumSize()}`
            }
          </p>
        </div>
        <Show when={isAdmin}>
          {() => (
            <button
              type="button"
              class="btn btn-primary"
              onClick={() => void openAddMachine()}
            >
              <Plus size={14} />
              <span>Add Machine</span>
            </button>
          )}
        </Show>
      </header>

      <section class="table-shell">
        <div class="table-bar">
          <input
            class="input"
            placeholder="Search machine ID or IP…"
            value={search}
            onInput={(e: Event) => {
              search.set((e.target as HTMLInputElement).value);
              page.set(0);
            }}
          />
          <div class="pills">
            <button
              type="button"
              class={() => (roleFilter() === "all" ? "pill active" : "pill")}
              onClick={() => {
                roleFilter.set("all");
                page.set(0);
              }}
            >
              All
            </button>
            <button
              type="button"
              class={() => (roleFilter() === "pinned" ? "pill active" : "pill")}
              onClick={() => {
                roleFilter.set("pinned");
                page.set(0);
              }}
            >
              {() => `Pinned (${pinnedNodeIds().length})`}
            </button>
            <button
              type="button"
              class={() => (roleFilter() === "leader" ? "pill active" : "pill")}
              onClick={() => {
                roleFilter.set("leader");
                page.set(0);
              }}
            >
              Leader
            </button>
            <button
              type="button"
              class={() => (roleFilter() === "voter" ? "pill active" : "pill")}
              onClick={() => {
                roleFilter.set("voter");
                page.set(0);
              }}
            >
              Voters
            </button>
            <button
              type="button"
              class={() => (roleFilter() === "learner" ? "pill active" : "pill")}
              onClick={() => {
                roleFilter.set("learner");
                page.set(0);
              }}
            >
              Learners
            </button>
          </div>
        </div>

        <table>
          <thead>
            <tr>
              <th style="width: 44px" />
              <th>Machine</th>
              <th>Raft Role</th>
              <th>gRPC Address</th>
              <th>Hardware / OS</th>
              <th style="width: 90px" />
            </tr>
          </thead>
          <tbody>
            <For<ClusterNode>
              each={paged}
              by={(n) => n.node_id}
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">No machines match your filter.</div>
                  </td>
                </tr>
              }
            >
              {(n) => {
                const isLocal = status()?.node_id === n.node_id;
                const h = isLocal ? host() : null;
                return (
                  <tr class="clickable" onClick={() => navigate(`/nodes/${n.node_id}`)}>
                    <td
                      onClick={(e: MouseEvent) => {
                        e.stopPropagation();
                        togglePinNode(n.node_id);
                      }}
                    >
                      <button
                        type="button"
                        class={() =>
                          pinnedNodeIds().includes(n.node_id) ? "pin-btn pinned" : "pin-btn"
                        }
                        title="Pin machine to sidebar"
                      >
                        ★
                      </button>
                    </td>
                    <td>
                      <div class="row" style="gap: 8px">
                        <Server size={14} color={isLocal ? "#b4a7e8" : "#90909a"} />
                        <span class="mono" style="font-weight: 700">
                          {h ? h.hostname : `node-${n.node_id}`}
                        </span>
                        {isLocal ? <span class="badge badge-accent">local</span> : null}
                      </div>
                      <div class="panel-sub mono">{`node-${n.node_id}`}</div>
                    </td>
                    <td>
                      <span
                        class={
                          n.is_leader
                            ? "badge badge-sage"
                            : n.is_voter
                              ? "badge badge-accent"
                              : "badge badge-muted"
                        }
                      >
                        <span
                          class={
                            n.is_leader
                              ? "dot dot-sage"
                              : n.is_voter
                                ? "dot dot-accent"
                                : "dot dot-dim"
                          }
                        />
                        <span>{n.is_leader ? "Leader" : n.is_voter ? "Voter" : "Learner"}</span>
                      </span>
                    </td>
                    <td class="mono">{n.addr}</td>
                    <td class="mono">
                      {h
                        ? `${h.cpu_cores} cores · ${fmtMem(h.mem_used_bytes)}/${fmtMem(h.mem_total_bytes)} · ${h.os_name}`
                        : "peer node"}
                    </td>
                    <td>
                      <Link
                        href={`/nodes/${n.node_id}`}
                        class="btn btn-ghost btn-sm"
                        onClick={(e: MouseEvent) => e.stopPropagation()}
                      >
                        Inspect
                      </Link>
                    </td>
                  </tr>
                );
              }}
            </For>
          </tbody>
        </table>

        <Show when={() => totalPages() > 1}>
          {() => (
            <div class="table-foot">
              <span>
                {() =>
                  `Showing ${page() * PAGE_SIZE + 1}–${Math.min(
                    (page() + 1) * PAGE_SIZE,
                    filtered().length
                  )} of ${filtered().length}`
                }
              </span>
              <div class="row">
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={() => page() === 0}
                  onClick={() => page.update((p) => Math.max(0, p - 1))}
                >
                  Previous
                </button>
                <span class="mono">
                  {() => `${page() + 1} / ${totalPages()}`}
                </span>
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={() => page() + 1 >= totalPages()}
                  onClick={() => page.update((p) => Math.min(totalPages() - 1, p + 1))}
                >
                  Next
                </button>
              </div>
            </div>
          )}
        </Show>
      </section>

      {/* Guided Add Machine Dialog (Tailscale-style) */}
      <Dialog
        open={joinOpen}
        onOpenChange={(v) => joinOpen.set(v)}
        overlayClass="v-dialog-overlay"
        contentClass="v-dialog"
      >
        {() => (
          <div class="dialog-form">
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Add Machine to Cluster</h2>
                <p class="panel-sub">
                  Run a single join command on the new Debian/Nexus host or register a peer manually.
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => joinOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="pills">
              <button
                type="button"
                class={() => (joinMode() === "guided" ? "pill active" : "pill")}
                onClick={() => joinMode.set("guided")}
              >
                <KeyRound size={12} />
                <span>Guided Join Command</span>
              </button>
              <button
                type="button"
                class={() => (joinMode() === "manual" ? "pill active" : "pill")}
                onClick={() => joinMode.set("manual")}
              >
                <span>Manual Peer Entry</span>
              </button>
            </div>

            <Show when={() => joinMode() === "guided"}>
              {() => (
                <>
                  <div class="kv-item" style="gap: 8px">
                    <div class="row" style="justify-content: space-between">
                      <span class="kv-key">
                        {() =>
                          joinToken()
                            ? `1. Run on node-${joinToken()!.next_node_id}`
                            : "Generating scoped join token…"
                        }
                      </span>
                      <button
                        type="button"
                        class="btn btn-sm"
                        onClick={() => void copyJoinCommand()}
                      >
                        {() => (copied() ? <Check size={13} /> : <Copy size={13} />)}
                        <span>{() => (copied() ? "Copied" : "Copy")}</span>
                      </button>
                    </div>
                    <pre class="code-box mono">
                      {() => joinToken()?.command ?? "Generating join command…"}
                    </pre>
                  </div>
                  <p class="panel-sub">
                    This generates a scoped cluster token and assigns the next available Raft Node ID.
                    Nodes 1–5 are promoted to Raft voters; nodes 6+ join as low-overhead learners.
                  </p>
                  <div class="dialog-foot">
                    <button
                      type="button"
                      class="btn"
                      disabled={joinBusy}
                      onClick={() => void generateJoinCmd()}
                    >
                      Rotate Token
                    </button>
                    <button
                      type="button"
                      class="btn btn-primary"
                      onClick={() => joinOpen.set(false)}
                    >
                      Done
                    </button>
                  </div>
                </>
              )}
            </Show>

            <Show when={() => joinMode() === "manual"}>
              {() => (
                <form class="dialog-form" onSubmit={(e: Event) => void handleJoinManual(e)}>
                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">Node ID</label>
                      <input
                        class="input mono"
                        type="number"
                        min={2}
                        value={joinId}
                        onInput={(e: Event) => joinId.set((e.target as HTMLInputElement).value)}
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Peer gRPC Address</label>
                      <input
                        class="input mono"
                        placeholder="10.0.0.12:50051"
                        value={joinAddr}
                        onInput={(e: Event) => joinAddr.set((e.target as HTMLInputElement).value)}
                      />
                    </div>
                  </div>
                  <div class="dialog-foot">
                    <button type="button" class="btn" onClick={() => joinOpen.set(false)}>
                      Cancel
                    </button>
                    <button type="submit" class="btn btn-primary" disabled={joinBusy}>
                      {() => (joinBusy() ? "Joining…" : "Join Peer")}
                    </button>
                  </div>
                </form>
              )}
            </Show>
          </div>
        )}
      </Dialog>
    </>
  );
}

export function NodeDetailPage(props: { params: { id: string } }) {
  const nodeId = Number(props.params.id);
  const activeTab = signal("overview");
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
                onClick={() => activeTab.set("terminal")}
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
        onValueChange={(v) => activeTab.set(v)}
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

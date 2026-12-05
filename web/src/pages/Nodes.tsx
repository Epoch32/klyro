import { computed, For, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { Dialog, toast } from "@epoch32/visage/ui";
import { Check, Copy, KeyRound, Plus, Server } from "lucide-react";
import { api, type ClusterNode, type JoinTokenResponse } from "../api";
import {
  fmtMem,
  host,
  isAdmin,
  nodes,
  pinnedNodeIds,
  quorumSize,
  refreshCore,
  status,
  togglePinNode,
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


export { NodeDetailPage } from "./nodes/NodeDetailPage";

import { computed, For, onCleanup, Show, signal } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import {
  Command,
  CommandDialog,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList
} from "@epoch32/visage/ui";
import type { ClusterNode, OffloadRouteInfo, WorkloadItem } from "./api";
import {
  nodes,
  offloads,
  paletteOpen,
  pinnedNodeIds,
  taskDrawerOpen,
  togglePinNode,
  workloads
} from "./store";

const MAX_NODES_IN_PALETTE = 35;

export function CommandPalette() {
  const navigate = useNavigate();
  const query = signal("");

  function onGlobalKey(e: KeyboardEvent) {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      paletteOpen.update((v) => !v);
    }
  }
  window.addEventListener("keydown", onGlobalKey);
  onCleanup(() => window.removeEventListener("keydown", onGlobalKey));

  const matchingNodes = computed<ClusterNode[]>(() => {
    const q = query().trim().toLowerCase();
    const pinnedSet = new Set(pinnedNodeIds());
    const list = nodes().filter((n) => {
      if (!q) return true;
      return (
        `node-${n.node_id}`.includes(q) ||
        String(n.node_id).includes(q) ||
        n.addr.toLowerCase().includes(q) ||
        (n.is_leader && "leader".includes(q)) ||
        (n.is_voter && "voter".includes(q)) ||
        (!n.is_voter && "learner".includes(q)) ||
        (pinnedSet.has(n.node_id) && "pinned".includes(q))
      );
    });
    list.sort((a, b) => {
      const aScore = (a.is_leader ? 4 : 0) + (pinnedSet.has(a.node_id) ? 2 : 0) + (a.is_voter ? 1 : 0);
      const bScore = (b.is_leader ? 4 : 0) + (pinnedSet.has(b.node_id) ? 2 : 0) + (b.is_voter ? 1 : 0);
      return bScore - aScore || a.node_id - b.node_id;
    });
    return list;
  });

  const windowedNodes = computed<ClusterNode[]>(() =>
    matchingNodes().slice(0, MAX_NODES_IN_PALETTE)
  );

  function go(path: string) {
    paletteOpen.set(false);
    query.set("");
    navigate(path);
  }

  function onPaletteKeyDown(e: KeyboardEvent) {
    if (e.key === "*" || (e.altKey && e.key.toLowerCase() === "p")) {
      e.preventDefault();
      e.stopPropagation();
      const active = document.querySelector<HTMLElement>(
        ".v-cmd-dialog [data-selected='true'], .v-cmd-dialog [aria-selected='true']"
      );
      const text = active?.textContent ?? "";
      const match = text.match(/node-(\d+)/);
      if (match) {
        togglePinNode(Number(match[1]));
      }
    }
  }

  return (
    <div onKeyDown={onPaletteKeyDown}>
      <CommandDialog
        open={paletteOpen}
        onOpenChange={(v) => {
          paletteOpen.set(v);
          if (!v) query.set("");
        }}
        overlayClass="v-cmd-overlay"
        contentClass="v-cmd-dialog"
      >
        {() => (
          <Command
            class="v-cmd-root"
            search={query}
            onSearchChange={(val) => query.set(val)}
          >
            <CommandInput
              class="v-cmd-input"
              placeholder="Jump to any machine, workload, network, or page…"
            />
            <CommandList class="v-cmd-list">
              {() => (
                <>
                  <CommandEmpty class="v-cmd-empty">
                    No matching machines or resources.
                  </CommandEmpty>

                  <CommandGroup heading="Navigate" class="v-cmd-group">
                    {() => (
                      <>
                        <CommandItem
                          class="v-cmd-item"
                          value="Overview"
                          keywords={["home", "metrics", "dashboard"]}
                          onSelect={() => go("/")}
                        >
                          Overview
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Machines"
                          keywords={["nodes", "cluster", "raft", "servers"]}
                          onSelect={() => go("/nodes")}
                        >
                          Machines
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Workloads"
                          keywords={["vm", "lxc", "oci", "containers"]}
                          onSelect={() => go("/workloads")}
                        >
                          Workloads
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Networking"
                          keywords={["sdn", "dns", "ipam", "nics", "subnet"]}
                          onSelect={() => go("/networking")}
                        >
                          Networking
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Storage & Images"
                          keywords={["disks", "iso", "templates", "pools"]}
                          onSelect={() => go("/storage")}
                        >
                          Storage &amp; Images
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Cloud Offload"
                          keywords={["s3", "r2", "b2", "budget", "caps"]}
                          onSelect={() => go("/offload")}
                        >
                          Cloud Offload
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Interactive Console"
                          keywords={["shell", "terminal", "ssh", "pty"]}
                          onSelect={() => go("/console")}
                        >
                          Interactive Console
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Settings"
                          keywords={["updates", "vault", "tokens", "manifests"]}
                          onSelect={() => go("/settings")}
                        >
                          Settings
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Live Activity Drawer"
                          keywords={["tasks", "jobs", "events", "logs"]}
                          onSelect={() => {
                            paletteOpen.set(false);
                            taskDrawerOpen.set(true);
                          }}
                        >
                          Open Live Activity Drawer
                        </CommandItem>
                      </>
                    )}
                  </CommandGroup>

                  <Show when={() => windowedNodes().length > 0}>
                    {() => (
                      <CommandGroup
                        heading={
                          matchingNodes().length > MAX_NODES_IN_PALETTE
                            ? `Machines (${MAX_NODES_IN_PALETTE} of ${matchingNodes().length} · press * to pin)`
                            : `Machines (${matchingNodes().length} · press * to pin)`
                        }
                        class="v-cmd-group"
                      >
                        {() => (
                          <For<ClusterNode> each={windowedNodes} by={(n) => n.node_id}>
                            {(n) => (
                              <CommandItem
                                class="v-cmd-item"
                                value={`node-${n.node_id} ${n.addr}`}
                                shortcut={n.is_leader ? "Leader" : n.is_voter ? "Voter" : "Learner"}
                                keywords={[n.addr, n.is_leader ? "leader" : n.is_voter ? "voter" : "learner"]}
                                onSelect={() => go(`/nodes/${n.node_id}`)}
                              >
                                <span class="mono">
                                  {() =>
                                    `${pinnedNodeIds().includes(n.node_id) ? "★ " : ""}node-${n.node_id}  ·  ${n.addr}`
                                  }
                                </span>
                              </CommandItem>
                            )}
                          </For>
                        )}
                      </CommandGroup>
                    )}
                  </Show>

                  <Show when={() => workloads().length > 0}>
                    {() => (
                      <CommandGroup heading="Workloads" class="v-cmd-group">
                        {() => (
                          <For<WorkloadItem> each={workloads} by={(w) => w.id}>
                            {(w) => (
                              <CommandItem
                                class="v-cmd-item"
                                value={`${w.id} ${w.kind}`}
                                shortcut={w.state}
                                keywords={[w.ip, w.dns_name, w.state, w.kind]}
                                onSelect={() => go(`/workloads/${encodeURIComponent(w.id)}`)}
                              >
                                <span class="mono">{`${w.id}  ·  ${w.kind}`}</span>
                              </CommandItem>
                            )}
                          </For>
                        )}
                      </CommandGroup>
                    )}
                  </Show>

                  <Show when={() => offloads().routes.length > 0}>
                    {() => (
                      <CommandGroup heading="Cloud Offload Routes" class="v-cmd-group">
                        {() => (
                          <For<OffloadRouteInfo> each={() => offloads().routes} by={(r) => r.id}>
                            {(r) => (
                              <CommandItem
                                class="v-cmd-item"
                                value={`${r.id} ${r.engine}`}
                                shortcut={`$${r.monthly_spend_usd.toFixed(2)}`}
                                keywords={[r.mode, r.engine, r.on_budget_exceeded]}
                                onSelect={() => go("/offload")}
                              >
                                <span class="mono">{`${r.id}  ·  ${r.engine}`}</span>
                              </CommandItem>
                            )}
                          </For>
                        )}
                      </CommandGroup>
                    )}
                  </Show>
                </>
              )}
            </CommandList>
          </Command>
        )}
      </CommandDialog>
    </div>
  );
}

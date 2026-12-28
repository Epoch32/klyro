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
  canOperate,
  createWorkloadTrigger,
  nodes,
  offloads,
  paletteOpen,
  pinnedNodeIds,
  shortcutsOpen,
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
              placeholder="Jump to any workload, console, DNS, machine, or action…"
            />
            <CommandList class="v-cmd-list">
              {() => (
                <>
                  <CommandEmpty class="v-cmd-empty">
                    No matching machines, workloads, or actions.
                  </CommandEmpty>

                  <CommandGroup heading="Quick Actions" class="v-cmd-group">
                    {() => (
                      <>
                        <CommandItem
                          class="v-cmd-item"
                          value="Game Servers SteamCMD Satisfactory Space Engineers Rust Palworld Valheim"
                          shortcut="G G"
                          keywords={["games", "steam", "steamcmd", "satisfactory", "palworld", "valheim", "rust"]}
                          onSelect={() => go("/games")}
                        >
                          Game Servers
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="LAN Watch Party Movie Night Synced Stream"
                          keywords={["party", "movie", "watch", "cinema", "sync", "lan"]}
                          onSelect={() => go("/watch-party")}
                        >
                          LAN Watch Party
                        </CommandItem>
                        <Show when={canOperate}>
                          {() => (
                            <CommandItem
                              class="v-cmd-item"
                              value="Deploy New Workload VM LXC Container"
                              shortcut="Action"
                              keywords={["create", "new", "vm", "lxc", "launch"]}
                              onSelect={() => {
                                createWorkloadTrigger.set(true);
                                go("/workloads");
                              }}
                            >
                              Deploy New Workload (VM / LXC / OCI)
                            </CommandItem>
                          )}
                        </Show>
                        <CommandItem
                          class="v-cmd-item"
                          value="Open Host Shell Terminal"
                          shortcut="g c"
                          keywords={["ssh", "console", "pty", "bash"]}
                          onSelect={() => go("/console")}
                        >
                          Open Host Shell
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Publish HTTPS App Domain Ingress SSO"
                          shortcut="Domains"
                          keywords={["proxy", "caddy", "route", "domain", "https", "expose"]}
                          onSelect={() => go("/networking?tab=domains")}
                        >
                          Publish HTTPS App &amp; Domain
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Manage Internal DNS & Ad Blocking"
                          shortcut="DNS"
                          keywords={["dnsmasq", "hostname", "record", "adblock"]}
                          onSelect={() => go("/networking?tab=dns")}
                        >
                          Manage DNS &amp; Ad Blocking
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Open Live Activity Drawer"
                          shortcut="Tasks"
                          keywords={["tasks", "jobs", "events", "logs"]}
                          onSelect={() => {
                            paletteOpen.set(false);
                            taskDrawerOpen.set(true);
                          }}
                        >
                          Open Live Activity Drawer
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Keyboard Shortcuts Help"
                          shortcut="?"
                          keywords={["keys", "hotkeys", "help"]}
                          onSelect={() => {
                            paletteOpen.set(false);
                            shortcutsOpen.set(true);
                          }}
                        >
                          Keyboard Shortcuts
                        </CommandItem>
                      </>
                    )}
                  </CommandGroup>

                  <CommandGroup heading="Navigate" class="v-cmd-group">
                    {() => (
                      <>
                        <CommandItem
                          class="v-cmd-item"
                          value="Overview"
                          shortcut="g o"
                          keywords={["home", "metrics", "dashboard"]}
                          onSelect={() => go("/")}
                        >
                          Overview
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Workloads"
                          shortcut="g w"
                          keywords={["vm", "lxc", "oci", "containers"]}
                          onSelect={() => go("/workloads")}
                        >
                          Workloads
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Managed Databases"
                          shortcut="g d"
                          keywords={["postgres", "valkey", "redis", "mariadb", "sql", "branch", "backup"]}
                          onSelect={() => go("/databases")}
                        >
                          Databases
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Access & RBAC"
                          shortcut="g a"
                          keywords={["projects", "roles", "permissions", "delegation", "time gate", "jit", "audit"]}
                          onSelect={() => go("/access")}
                        >
                          Access &amp; RBAC
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Machines"
                          shortcut="g m"
                          keywords={["nodes", "cluster", "raft", "servers"]}
                          onSelect={() => go("/nodes")}
                        >
                          Machines
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Networking"
                          shortcut="g n"
                          keywords={["sdn", "dns", "ipam", "nics", "subnet"]}
                          onSelect={() => go("/networking")}
                        >
                          Networking
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Storage & Images"
                          shortcut="g s"
                          keywords={["disks", "iso", "templates", "pools"]}
                          onSelect={() => go("/storage")}
                        >
                          Storage &amp; Images
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Cloud Offload"
                          shortcut="g l"
                          keywords={["s3", "r2", "b2", "budget", "caps"]}
                          onSelect={() => go("/offload")}
                        >
                          Cloud Offload
                        </CommandItem>
                        <CommandItem
                          class="v-cmd-item"
                          value="Settings"
                          shortcut="g ,"
                          keywords={["updates", "vault", "tokens", "manifests", "sso"]}
                          onSelect={() => go("/settings")}
                        >
                          Settings
                        </CommandItem>
                      </>
                    )}
                  </CommandGroup>

                  <Show when={() => workloads().length > 0}>
                    {() => (
                      <CommandGroup heading="Workloads & Consoles" class="v-cmd-group">
                        {() => (
                          <For<WorkloadItem>
                            each={workloads}
                            by={(w) => `${w.id}:${w.state}:${w.ip}:${w.dns_name}:${w.kind}`}
                          >
                            {(w) => (
                              <>
                                <CommandItem
                                  class="v-cmd-item"
                                  value={`${w.id} ${w.kind}`}
                                  shortcut={w.state}
                                  keywords={[w.ip, w.dns_name, w.state, w.kind]}
                                  onSelect={() => go(`/workloads/${encodeURIComponent(w.id)}`)}
                                >
                                  <span class="row" style="gap: 8px">
                                    <span class="mono">{w.id}</span>
                                    <span class="panel-sub mono">{w.ip || w.kind}</span>
                                  </span>
                                </CommandItem>
                                <CommandItem
                                  class="v-cmd-item"
                                  value={`Console ${w.id}`}
                                  shortcut="Console"
                                  keywords={["terminal", "shell", "serial", w.id]}
                                  onSelect={() =>
                                    go(`/workloads/${encodeURIComponent(w.id)}?tab=console`)
                                  }
                                >
                                  <span class="mono">{`Open Console → ${w.id}`}</span>
                                </CommandItem>
                              </>
                            )}
                          </For>
                        )}
                      </CommandGroup>
                    )}
                  </Show>

                  <Show when={() => windowedNodes().length > 0}>
                    {() => (
                      <CommandGroup
                        heading={
                          matchingNodes().length > MAX_NODES_IN_PALETTE
                            ? `Machines (${MAX_NODES_IN_PALETTE} of ${matchingNodes().length} · * to pin)`
                            : `Machines (${matchingNodes().length} · * to pin)`
                        }
                        class="v-cmd-group"
                      >
                        {() => (
                          <For<ClusterNode>
                            each={windowedNodes}
                            by={(n) => `${n.node_id}:${n.addr}:${n.is_leader}:${n.is_voter}`}
                          >
                            {(n) => (
                              <CommandItem
                                class="v-cmd-item"
                                value={`node-${n.node_id} ${n.addr}`}
                                shortcut={n.is_leader ? "Leader" : n.is_voter ? "Voter" : "Learner"}
                                keywords={[n.addr, n.is_leader ? "leader" : n.is_voter ? "voter" : "learner"]}
                                onSelect={() => go(`/nodes/${n.node_id}`)}
                              >
                                <span class="row" style="gap: 8px">
                                  <span class="mono">
                                    {() =>
                                      `${pinnedNodeIds().includes(n.node_id) ? "★ " : ""}node-${n.node_id}`
                                    }
                                  </span>
                                  <span class="panel-sub mono">{n.addr}</span>
                                </span>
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
                          <For<OffloadRouteInfo>
                            each={() => offloads().routes}
                            by={(r) =>
                              `${r.id}:${r.engine}:${r.mode}:${r.monthly_spend_usd}:${r.on_budget_exceeded}`
                            }
                          >
                            {(r) => (
                              <CommandItem
                                class="v-cmd-item"
                                value={`${r.id} ${r.engine}`}
                                shortcut={`$${r.monthly_spend_usd.toFixed(2)}`}
                                keywords={[r.mode, r.engine, r.on_budget_exceeded]}
                                onSelect={() => go("/offload")}
                              >
                                <span class="row" style="gap: 8px">
                                  <span class="mono">{r.id}</span>
                                  <span class="panel-sub mono">{r.engine}</span>
                                </span>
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
            <div class="palette-foot">
              <span>
                <span class="kbd">↑↓</span>
                {" Navigate"}
              </span>
              <span>
                <span class="kbd">↵</span>
                {" Open"}
              </span>
              <span>
                <span class="kbd">*</span>
                {" Pin machine"}
              </span>
              <span>
                <span class="kbd">Esc</span>
                {" Close"}
              </span>
            </div>
          </Command>
        )}
      </CommandDialog>
    </div>
  );
}

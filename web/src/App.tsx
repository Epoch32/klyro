import { For, onCleanup, Show } from "@epoch32/visage";
import { Link, Route, Router, Routes } from "@epoch32/visage/router";
import { ToastProvider, ToastViewport } from "@epoch32/visage/ui";
import {
  Activity,
  Box,
  Cloud,
  HardDrive,
  LayoutDashboard,
  LogOut,
  Network,
  Search,
  Server,
  Settings,
  Terminal
} from "lucide-react";
import type { ClusterNode } from "./api";
import { CommandPalette } from "./CommandPalette";
import { TaskDrawer } from "./components/TaskDrawer";
import { ConsolePage } from "./pages/Console";
import { NetworkingPage } from "./pages/Networking";
import { NodeDetailPage, NodesPage } from "./pages/Nodes";
import { OffloadPage } from "./pages/Offload";
import { OverviewPage } from "./pages/Overview";
import { SettingsPage } from "./pages/Settings";
import { StoragePage } from "./pages/Storage";
import { WorkloadDetailPage, WorkloadsPage } from "./pages/Workloads";
import {
  auth,
  bootstrapApp,
  connectionState,
  host,
  logoutUser,
  paletteOpen,
  pinnedNodes,
  refreshHost,
  runningTasksCount,
  sampleTelemetry,
  status,
  taskDrawerOpen
} from "./store";

function Shell() {
  return (
    <div class="shell">
      <aside class="sidebar">
        <Link href="/" class="brand" activeClass="">
          <span class="brand-mark">◆</span>
          <span>nexus</span>
        </Link>

        <button
          type="button"
          class="search-trigger"
          onClick={() => paletteOpen.set(true)}
        >
          <span class="row" style="gap: 7px">
            <Search size={13} />
            <span>Jump to…</span>
          </span>
          <span class="kbd">⌘K</span>
        </button>

        <nav class="nav-section" aria-label="Primary">
          <div class="nav-heading">Control Plane</div>
          <Link href="/" class="nav-link">
            <span class="nav-link-inner">
              <LayoutDashboard size={15} strokeWidth={1.85} />
              <span>Overview</span>
            </span>
          </Link>
          <Link href="/nodes" class="nav-link">
            <span class="nav-link-inner">
              <Server size={15} strokeWidth={1.85} />
              <span>Machines</span>
            </span>
          </Link>
          <Link href="/workloads" class="nav-link">
            <span class="nav-link-inner">
              <Box size={15} strokeWidth={1.85} />
              <span>Workloads</span>
            </span>
          </Link>
        </nav>

        <nav class="nav-section" aria-label="Infrastructure">
          <div class="nav-heading">Infrastructure</div>
          <Link href="/networking" class="nav-link">
            <span class="nav-link-inner">
              <Network size={15} strokeWidth={1.85} />
              <span>Networking</span>
            </span>
          </Link>
          <Link href="/storage" class="nav-link">
            <span class="nav-link-inner">
              <HardDrive size={15} strokeWidth={1.85} />
              <span>Storage &amp; Images</span>
            </span>
          </Link>
          <Link href="/offload" class="nav-link">
            <span class="nav-link-inner">
              <Cloud size={15} strokeWidth={1.85} />
              <span>Cloud Offload</span>
            </span>
          </Link>
        </nav>

        <nav class="nav-section" aria-label="Operations">
          <div class="nav-heading">Operations</div>
          <Link href="/console" class="nav-link">
            <span class="nav-link-inner">
              <Terminal size={15} strokeWidth={1.85} />
              <span>Console</span>
            </span>
          </Link>
          <Link href="/settings" class="nav-link">
            <span class="nav-link-inner">
              <Settings size={15} strokeWidth={1.85} />
              <span>Settings</span>
            </span>
          </Link>
        </nav>

        <Show when={() => pinnedNodes().length > 0}>
          {() => (
            <div class="nav-section">
              <div class="nav-heading">Pinned Machines</div>
              <For<ClusterNode> each={pinnedNodes} by={(n) => n.node_id}>
                {(n) => (
                  <Link href={`/nodes/${n.node_id}`} class="nav-link">
                    <span class="mono">{`node-${n.node_id}`}</span>
                    <span class={n.is_leader ? "dot dot-sage" : "dot dot-peach"} />
                  </Link>
                )}
              </For>
            </div>
          )}
        </Show>

        <div class="sidebar-footer">
          <div class="user-meta">
            <span class="user-name">{() => auth()?.user?.username ?? "user"}</span>
            <span class="user-role">{() => auth()?.user?.role ?? "viewer"}</span>
          </div>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            title="Sign out"
            onClick={() => void logoutUser()}
          >
            <LogOut size={14} />
          </button>
        </div>
      </aside>

      <div class="workspace">
        <header class="topbar">
          <div class="row" style="gap: 10px">
            <span
              class={() =>
                connectionState() === "live"
                  ? "conn-pill live"
                  : "conn-pill reconnecting"
              }
            >
              <span
                class={() =>
                  connectionState() === "live"
                    ? "dot dot-sage pulse"
                    : "dot dot-peach"
                }
              />
              <span>
                {() =>
                  connectionState() === "live"
                    ? `Live · ${host()?.hostname ?? "nexusd"}`
                    : "Reconnecting to nexusd…"
                }
              </span>
            </span>
            <span class="panel-sub mono">
              {() =>
                status()
                  ? `Raft ${status()!.raft_role} · term ${status()!.raft_term}`
                  : ""
              }
            </span>
          </div>

          <div class="row" style="gap: 8px">
            <Link href="/console" class="btn btn-ghost btn-sm">
              <Terminal size={13} />
              <span>Shell</span>
            </Link>
            <button
              type="button"
              class={() => (runningTasksCount() > 0 ? "btn btn-sm active-tasks" : "btn btn-sm")}
              onClick={() => taskDrawerOpen.set(true)}
            >
              <Activity size={13} />
              <span>Activity</span>
              <Show when={() => runningTasksCount() > 0}>
                {() => <span class="badge badge-accent mono">{runningTasksCount}</span>}
              </Show>
            </button>
          </div>
        </header>

        <main class="main">
          <Routes
            fallback={() => (
              <div class="panel">
                <div class="panel-title">Page not found</div>
                <Link href="/" class="btn btn-primary btn-sm" style="align-self: flex-start">
                  Back to Overview
                </Link>
              </div>
            )}
          >
            {() => (
              <>
                <Route path="/" component={OverviewPage} />
                <Route path="/nodes" component={NodesPage} />
                <Route path="/nodes/:id" component={NodeDetailPage} />
                <Route path="/workloads" component={WorkloadsPage} />
                <Route path="/workloads/:id" component={WorkloadDetailPage} />
                <Route path="/networking" component={NetworkingPage} />
                <Route path="/storage" component={StoragePage} />
                <Route path="/offload" component={OffloadPage} />
                <Route path="/console" component={ConsolePage} />
                <Route path="/settings" component={SettingsPage} />
              </>
            )}
          </Routes>
        </main>
      </div>

      <CommandPalette />
      <TaskDrawer />
    </div>
  );
}

export function App() {
  void bootstrapApp();

  const pollTimer = setInterval(() => {
    if (auth()?.authenticated) {
      void sampleTelemetry();
    }
  }, 2500);
  const hostTimer = setInterval(() => {
    if (auth()?.authenticated) {
      void refreshHost();
    }
  }, 15000);
  onCleanup(() => {
    clearInterval(pollTimer);
    clearInterval(hostTimer);
  });

  return (
    <ToastProvider>
      {() => (
        <>
          <Show
            when={() => auth() !== null}
            fallback={
              <div class="auth-gate">
                <div class="panel">
                  <span class="panel-sub">Connecting to Nexus control plane…</span>
                </div>
              </div>
            }
          >
            {() => (
              <Show
                when={() => Boolean(auth()?.authenticated)}
                fallback={
                  <div class="auth-gate">
                    <div class="auth-card">
                      <div class="brand" style="padding: 0">
                        <span class="brand-mark">◆</span>
                        <span>nexus</span>
                      </div>
                      <div>
                        <h1 class="page-title">Sign in to Nexus</h1>
                        <p class="page-subtitle">
                          Authenticate via OIDC + PKCE using your bundled Authelia identity provider.
                        </p>
                      </div>
                      <a class="btn btn-primary" href="/auth/login?return_to=/">
                        Continue with Authelia →
                      </a>
                    </div>
                  </div>
                }
              >
                {() => <Router viewTransitions>{() => <Shell />}</Router>}
              </Show>
            )}
          </Show>
          <ToastViewport class="v-toast-viewport" />
        </>
      )}
    </ToastProvider>
  );
}

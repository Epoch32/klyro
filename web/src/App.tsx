import { computed, effect, For, lazy, onCleanup, Show, Suspense } from "@epoch32/visage";
import { Link, Route, Router, Routes, useLocation, useNavigate } from "@epoch32/visage/router";
import { ToastProvider, ToastViewport } from "@epoch32/visage/ui";
import {
  Activity,
  Box,
  Cloud,
  Film,
  Gamepad2,
  HardDrive,
  KeyRound,
  Keyboard,
  LayoutDashboard,
  LogOut,
  Menu,
  Network,
  Search,
  Server,
  Settings,
  Terminal,
  Tv,
  X,
  Zap
} from "lucide-react";
import type { ClusterNode, WorkloadItem } from "./api";
import { CommandPalette } from "./CommandPalette";
import { ConfirmHost } from "./components/ConfirmDialog";
import { resolvePublicRouteView } from "./components/PublicGate";
import { ShortcutHelpDialog } from "./components/ShortcutHelp";
import { TaskDrawer } from "./components/TaskDrawer";
const ConsolePage = lazy(() =>
  import("./pages/Console").then((m) => ({ default: m.ConsolePage }))
);
const FunctionsPage = lazy(() =>
  import("./pages/Functions").then((m) => ({ default: m.FunctionsPage }))
);
const GamesPage = lazy(() => import("./pages/Games").then((m) => ({ default: m.GamesPage })));
const GuestPassesPage = lazy(() =>
  import("./pages/GuestPasses").then((m) => ({ default: m.GuestPassesPage }))
);
const GameDetailPage = lazy(() =>
  import("./pages/games/GameDetailPage").then((m) => ({ default: m.GameDetailPage }))
);
const NetworkingPage = lazy(() =>
  import("./pages/Networking").then((m) => ({ default: m.NetworkingPage }))
);
const NodesPage = lazy(() => import("./pages/Nodes").then((m) => ({ default: m.NodesPage })));
const NodeDetailPage = lazy(() =>
  import("./pages/nodes/NodeDetailPage").then((m) => ({ default: m.NodeDetailPage }))
);
const ObservatoryPage = lazy(() =>
  import("./pages/Observatory").then((m) => ({ default: m.ObservatoryPage }))
);
const OffloadPage = lazy(() =>
  import("./pages/Offload").then((m) => ({ default: m.OffloadPage }))
);
const OverviewPage = lazy(() =>
  import("./pages/Overview").then((m) => ({ default: m.OverviewPage }))
);
const SettingsPage = lazy(() =>
  import("./pages/Settings").then((m) => ({ default: m.SettingsPage }))
);
const StoragePage = lazy(() =>
  import("./pages/Storage").then((m) => ({ default: m.StoragePage }))
);
const WallboardAdminRoute = lazy(() =>
  import("./pages/Wallboard").then((m) => ({ default: m.WallboardAdminRoute }))
);
const WatchPartyPage = lazy(() =>
  import("./pages/WatchParty").then((m) => ({ default: m.WatchPartyPage }))
);
const WatchPartyAdminRoomPage = lazy(() =>
  import("./pages/WatchParty").then((m) => ({ default: m.WatchPartyAdminRoomPage }))
);
const WorkloadsPage = lazy(() =>
  import("./pages/Workloads").then((m) => ({ default: m.WorkloadsPage }))
);
const WorkloadDetailPage = lazy(() =>
  import("./pages/workloads/WorkloadDetailPage").then((m) => ({ default: m.WorkloadDetailPage }))
);
import {
  auth,
  bootstrapApp,
  connectionState,
  host,
  logoutUser,
  mobileNavOpen,
  networks,
  nodes,
  paletteOpen,
  pinnedNodes,
  runningTasksCount,
  shortcutsOpen,
  status,
  taskDrawerOpen,
  workloads
} from "./store";
import { subscribeTelemetryChannel } from "./telemetryWs";

function isTypingTarget(el: EventTarget | null): boolean {
  if (!(el instanceof HTMLElement)) return false;
  if (el.closest(".xterm") || el.closest(".term-body")) return true;
  const tag = el.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || el.isContentEditable;
}

const NAV_CHORDS: Record<string, string> = {
  o: "/",
  m: "/nodes",
  w: "/workloads",
  g: "/games",
  n: "/networking",
  s: "/storage",
  l: "/offload",
  c: "/console",
  ",": "/settings"
};

function Shell() {
  const navigate = useNavigate();
  const location = useLocation();
  effect(() => {
    location().pathname;
    window.scrollTo(0, 0);
  });
  onCleanup(subscribeTelemetryChannel("host", (snap) => host.set(snap)));

  // Global keyboard navigation chords (`g` + key) & `?` shortcut help
  let chordPending = false;
  let chordTimer: ReturnType<typeof setTimeout> | null = null;

  function onGlobalKey(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (isTypingTarget(e.target)) return;

    if (e.key === "?") {
      e.preventDefault();
      shortcutsOpen.update((v) => !v);
      return;
    }
    if (e.key === "Escape") {
      if (mobileNavOpen()) mobileNavOpen.set(false);
      return;
    }

    const k = e.key.toLowerCase();
    if (!chordPending && k === "g") {
      chordPending = true;
      if (chordTimer) clearTimeout(chordTimer);
      chordTimer = setTimeout(() => {
        chordPending = false;
      }, 900);
      return;
    }
    if (chordPending) {
      chordPending = false;
      if (chordTimer) clearTimeout(chordTimer);
      const target = NAV_CHORDS[k];
      if (target) {
        e.preventDefault();
        mobileNavOpen.set(false);
        navigate(target);
      }
    }
  }

  window.addEventListener("keydown", onGlobalKey);
  onCleanup(() => {
    window.removeEventListener("keydown", onGlobalKey);
    if (chordTimer) clearTimeout(chordTimer);
  });

  const activeWorkloads = computed<WorkloadItem[]>(() =>
    workloads()
      .filter((w) => w.state === "running")
      .slice(0, 6)
  );
  const isCluster = computed(() => nodes().length > 1);
  const closeNav = () => mobileNavOpen.set(false);

  return (
    <>
    <div class="shell">
      <Show when={mobileNavOpen}>
        {() => <div class="sidebar-backdrop" onClick={closeNav} />}
      </Show>

      <aside class={() => (mobileNavOpen() ? "sidebar mobile-open" : "sidebar")}>
        <div class="row" style="justify-content: space-between; flex-wrap: nowrap">
          <Link href="/" class="brand" activeClass="" onClick={closeNav}>
            <span>klyro</span>
          </Link>
          <button
            type="button"
            class="btn btn-ghost btn-icon mobile-menu-btn"
            aria-label="Close navigation"
            onClick={closeNav}
          >
            <X size={16} />
          </button>
        </div>

        <button
          type="button"
          class="search-trigger"
          onClick={() => {
            closeNav();
            paletteOpen.set(true);
          }}
        >
          <span class="row" style="gap: 7px">
            <Search size={13} />
            <span>Jump to…</span>
          </span>
          <span class="kbd">⌘K</span>
        </button>

        <nav class="nav-section" aria-label="Primary">
          <div class="nav-heading">Control Plane</div>
          <Link href="/" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <LayoutDashboard size={15} strokeWidth={1.85} />
              <span>Overview</span>
            </span>
          </Link>
          <Link href="/workloads" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <Box size={15} strokeWidth={1.85} />
              <span>Workloads</span>
            </span>
            <Show when={() => workloads().length > 0}>
              {() => <span class="nav-count">{() => workloads().length}</span>}
            </Show>
          </Link>
          <Link href="/nodes" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <Server size={15} strokeWidth={1.85} />
              <span>Machines</span>
            </span>
            <Show when={() => nodes().length > 0}>
              {() => <span class="nav-count">{() => nodes().length}</span>}
            </Show>
          </Link>
        </nav>

        <nav class="nav-section" aria-label="Apps and Sharing">
          <div class="nav-heading">Apps &amp; Sharing</div>
          <Show when={() => status()?.packs?.games !== false}>
            {() => (
              <Link href="/games" class="nav-link" onClick={closeNav}>
                <span class="nav-link-inner">
                  <Gamepad2 size={15} strokeWidth={1.85} />
                  <span>Game Servers</span>
                </span>
              </Link>
            )}
          </Show>
          <Show when={() => status()?.packs?.party !== false}>
            {() => (
              <>
                <Link href="/watch-party" class="nav-link" onClick={closeNav}>
                  <span class="nav-link-inner">
                    <Film size={15} strokeWidth={1.85} />
                    <span>Watch Party</span>
                  </span>
                </Link>
                <Link href="/wallboard" class="nav-link" onClick={closeNav}>
                  <span class="nav-link-inner">
                    <Tv size={15} strokeWidth={1.85} />
                    <span>TV Wallboard</span>
                  </span>
                </Link>
              </>
            )}
          </Show>
          <Link href="/passes" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <KeyRound size={15} strokeWidth={1.85} />
              <span>Guest Passes</span>
            </span>
          </Link>
        </nav>

        <nav class="nav-section" aria-label="Infrastructure">
          <div class="nav-heading">Infrastructure</div>
          <Link href="/networking" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <Network size={15} strokeWidth={1.85} />
              <span>Networking</span>
            </span>
            <Show when={() => networks().networks.length > 0}>
              {() => <span class="nav-count">{() => networks().networks.length}</span>}
            </Show>
          </Link>
          <Link href="/storage" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <HardDrive size={15} strokeWidth={1.85} />
              <span>Storage &amp; Images</span>
            </span>
          </Link>
          <Link href="/offload" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <Cloud size={15} strokeWidth={1.85} />
              <span>Cloud Offload</span>
            </span>
          </Link>
        </nav>

        <nav class="nav-section" aria-label="Operations">
          <div class="nav-heading">Operations</div>
          <Link href="/console" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <Terminal size={15} strokeWidth={1.85} />
              <span>Console</span>
            </span>
          </Link>
          <Link href="/functions" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <Zap size={15} strokeWidth={1.85} />
              <span>Functions</span>
            </span>
          </Link>
          <Link href="/observatory" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <Activity size={15} strokeWidth={1.85} />
              <span>Monitoring</span>
            </span>
          </Link>
          <Link href="/settings" class="nav-link" onClick={closeNav}>
            <span class="nav-link-inner">
              <Settings size={15} strokeWidth={1.85} />
              <span>Settings</span>
            </span>
          </Link>
        </nav>

        {/* 1-Click Quick Access to Running Workloads + Direct Console */}
        <Show when={() => activeWorkloads().length > 0}>
          {() => (
            <div class="nav-section">
              <div class="nav-heading">Active Workloads</div>
              <For<WorkloadItem> each={activeWorkloads} by={(w) => w.id}>
                {(w) => (
                  <div class="nav-workload-row">
                    <Link
                      href={`/workloads/${encodeURIComponent(w.id)}`}
                      class="nav-link"
                      onClick={closeNav}
                    >
                      <span class="nav-link-inner">
                        <span class="dot dot-sage" />
                        <span class="mono truncate">{w.id}</span>
                      </span>
                    </Link>
                    <Link
                      href={`/workloads/${encodeURIComponent(w.id)}?tab=console`}
                      class="nav-console-btn"
                      title={`Open ${w.id} console`}
                      onClick={closeNav}
                    >
                      <Terminal size={13} />
                    </Link>
                  </div>
                )}
              </For>
            </div>
          )}
        </Show>

        <Show when={() => pinnedNodes().length > 0}>
          {() => (
            <div class="nav-section">
              <div class="nav-heading">Pinned Machines</div>
              <For<ClusterNode>
                each={pinnedNodes}
                by={(n) => `${n.node_id}:${n.is_leader}`}
              >
                {(n) => (
                  <Link href={`/nodes/${n.node_id}`} class="nav-link" onClick={closeNav}>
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
            class="btn btn-ghost btn-icon"
            title="Sign out"
            aria-label="Sign out"
            onClick={() => void logoutUser()}
          >
            <LogOut size={14} />
          </button>
        </div>
      </aside>

      <div class="workspace">
        <header class="topbar">
          <div class="row" style="gap: 10px">
            <button
              type="button"
              class="btn btn-ghost btn-icon mobile-menu-btn"
              aria-label="Open navigation"
              onClick={() => mobileNavOpen.set(true)}
            >
              <Menu size={17} />
            </button>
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
                    ? host()?.hostname ?? "klyrod"
                    : "Reconnecting…"
                }
              </span>
            </span>
            <Show when={isCluster}>
              {() => (
                <div class="row" style="gap: 6px">
                  <span class="badge badge-muted mono">
                    {() => (status() ? `Raft ${status()!.raft_role}` : "")}
                  </span>
                  <span class="badge badge-muted mono">
                    {() => (status() ? `Term ${status()!.raft_term}` : "")}
                  </span>
                </div>
              )}
            </Show>
            <Show when={() => Boolean(auth()?.authenticated && !auth()?.oidc_configured)}>
              {() => (
                <Link
                  href="/settings"
                  class="badge badge-warn"
                  style="text-decoration: none"
                >
                  <span>Bootstrap Mode — Configure SSO →</span>
                </Link>
              )}
            </Show>
          </div>

          <div class="row" style="gap: 8px">
            <button
              type="button"
              class="btn btn-ghost btn-icon"
              title="Keyboard shortcuts (?)"
              onClick={() => shortcutsOpen.set(true)}
            >
              <Keyboard size={14} />
            </button>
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
          <Suspense
            fallback={
              <div class="panel" style="gap: 12px">
                <div class="skeleton" style="height: 20px; width: 32%" />
                <div class="skeleton" style="height: 120px; width: 100%" />
              </div>
            }
          >
            {() => (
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
                    <Route path="/games" component={GamesPage} />
                    <Route path="/games/:id" component={GameDetailPage} />
                    <Route path="/watch-party" component={WatchPartyPage} />
                    <Route path="/watch-party/:id" component={WatchPartyAdminRoomPage} />
                    <Route path="/wallboard" component={WallboardAdminRoute} />
                    <Route path="/tv" component={WallboardAdminRoute} />
                    <Route path="/passes" component={GuestPassesPage} />
                    <Route path="/networking" component={NetworkingPage} />
                    <Route path="/storage" component={StoragePage} />
                    <Route path="/offload" component={OffloadPage} />
                    <Route path="/functions" component={FunctionsPage} />
                    <Route path="/observatory" component={ObservatoryPage} />
                    <Route path="/console" component={ConsolePage} />
                    <Route path="/settings" component={SettingsPage} />
                  </>
                )}
              </Routes>
            )}
          </Suspense>
        </main>
      </div>
    </div>

    <CommandPalette />
    <TaskDrawer />
    <ConfirmHost />
    <ShortcutHelpDialog />
    </>
  );
}

export function App() {
  const publicView = resolvePublicRouteView();
  if (publicView) {
    return publicView;
  }

  void bootstrapApp();

  const authLoaded = computed(() => auth() !== null);
  const isAuthenticated = computed(() => Boolean(auth()?.authenticated));

  return (
    <ToastProvider>
      {() => (
        <>
          <Show
            when={authLoaded}
            fallback={
              <main class="auth-gate">
                <div class="auth-card" style="gap: 14px">
                  <div class="brand" style="padding: 0">
                    <span>klyro</span>
                  </div>
                  <div class="skeleton" style="height: 16px; width: 62%" />
                  <div class="skeleton" style="height: 12px; width: 90%" />
                  <span class="panel-sub">Connecting to Klyro control plane…</span>
                </div>
              </main>
            }
          >
            {() => (
              <Show
                when={isAuthenticated}
                fallback={
                  <main class="auth-gate">
                    <div class="auth-card">
                      <div class="brand" style="padding: 0">
                        <span>klyro</span>
                      </div>
                      <div>
                        <h1 class="page-title">Sign in to Klyro</h1>
                      </div>
                      <a class="btn btn-primary" href="/auth/login?return_to=/">
                        Continue with Authelia →
                      </a>
                    </div>
                  </main>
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

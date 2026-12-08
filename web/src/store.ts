import { computed, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { refreshRouter, routerSnap } from "./apiRouter";
import { type SandboxLeaseView, sandboxesApi } from "./api/sandboxes";
import { workloadExtrasApi } from "./apiWorkloadExtras";
import { askConfirm } from "./components/ConfirmDialog";
import { disconnectTelemetryWs } from "./telemetryWs";
import {
  type ApiTokenItem,
  type AuthMeResponse,
  api,
  type ClusterNode,
  fetchAuthMe,
  type HostSnapshot,
  type NetworksResponse,
  type NodeStatus,
  type OffloadsResponse,
  type RoutesResponse,
  type SnapshotItem,
  type StorageResponse,
  type TaskRecord,
  type TelemetryPoint,
  type UpdateCheckResponse,
  type WorkloadItem
} from "./api";

function fmtTime(date = new Date()): string {
  const m = String(date.getMinutes()).padStart(2, "0");
  const s = String(date.getSeconds()).padStart(2, "0");
  return `${m}:${s}`;
}

export { fmtBytes as fmtMem } from "./utils/format";

export function fmtUptime(secs: number): string {
  if (!secs || secs < 60) return `${secs || 0}s`;
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${h}h ${m}m`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m`;
}

export function fmtAgo(tsMs: number): string {
  if (!tsMs) return "just now";
  const diff = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diff < 5) return "just now";
  if (diff < 60) return `${diff}s ago`;
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}

export const auth = signal<AuthMeResponse | null>(null);
export const status = signal<NodeStatus | null>(null);
export const host = signal<HostSnapshot | null>(null);
export const nodes = signal<ClusterNode[]>([]);
export const workloads = signal<WorkloadItem[]>([]);
export const sandboxes = signal<SandboxLeaseView[]>([]);
export const offloads = signal<OffloadsResponse>({ providers: [], routes: [] });
export const networks = signal<NetworksResponse>({
  networks: [],
  dns_records: [],
  offload_gateway: "10.88.0.1",
  interfaces: []
});
export const publishedRoutes = signal<RoutesResponse>({
  routes: [],
  status: {
    caddy_installed: false,
    caddy_active: false,
    authelia_active: false,
    base_domain: null,
    custom_base_domain: null,
    klyro_domain: null,
    cookie_domain: null,
    cookie_domains: [],
    routes_file: "/etc/caddy/conf.d/klyro-routes.caddy",
    last_error: null
  }
});
export const publishRouteWorkloadId = signal<string | null>(null);
export const storage = signal<StorageResponse>({
  pools: [],
  local_images: [],
  catalog: [],
  images_dir: ""
});
export const tasks = signal<TaskRecord[]>([]);
export const connectionState = signal<"connecting" | "live" | "reconnecting">("connecting");
export const mobileNavOpen = signal<boolean>(false);
export const shortcutsOpen = signal<boolean>(false);
export const createWorkloadTrigger = signal<boolean>(false);
export const workloadBusy = signal<
  Record<string, "start" | "stop" | "restart" | "sleep" | "wake" | "delete">
>({});

export const telemetryHistory = signal<TelemetryPoint[]>([
  { time: fmtTime(), cpu: 0, ram: 0, gpu: 0 }
]);
export const latestDisk = signal<number>(0);

export const updateInfo = signal<UpdateCheckResponse | null>(null);
export const snapshots = signal<SnapshotItem[]>([]);
export const updateBusy = signal<boolean>(false);
export const tokens = signal<ApiTokenItem[]>([]);
export const secretPaths = signal<string[]>([]);

// Monotonic invalidation counters bumped on SSE state_changed events so page/tab-local
// signals (Firewall, WireGuard, Authelia, Games, Node tabs, Backups, Cloud Mounts, Workload detail)
// refresh automatically without requiring a page reload.
export const hostRev = signal<number>(0);
export const networkingRev = signal<number>(0);
export const storageRev = signal<number>(0);
export const workloadsRev = signal<number>(0);
export const offloadsRev = signal<number>(0);
export const gamesRev = signal<number>(0);

export const pinnedNodeIds = signal<number[]>([], { persist: "klyro.ui.pinnedNodes" });
export const paletteOpen = signal<boolean>(false);
export const taskDrawerOpen = signal<boolean>(false);

export const isAdmin = computed(() => auth()?.user?.role === "admin");
export const canOperate = computed(() => {
  const r = auth()?.user?.role;
  return r === "admin" || r === "operator";
});
export const runningWorkloadsCount = computed(
  () => workloads().filter((w) => w.state === "running").length
);
export const runningTasksCount = computed(
  () => tasks().filter((t) => t.status === "running").length
);
export const voterCount = computed(() => nodes().filter((n) => n.is_voter).length);
export const quorumSize = computed(() => Math.floor(voterCount() / 2) + 1);
export const pinnedNodes = computed<ClusterNode[]>(() => {
  const set = new Set(pinnedNodeIds());
  return nodes().filter((n) => set.has(n.node_id));
});
export const totalMonthlySpend = computed(() =>
  offloads().routes.reduce((sum, r) => sum + (r.monthly_spend_usd || 0), 0)
);
export const totalMonthlyCap = computed(() =>
  offloads().routes.reduce((sum, r) => sum + (r.monthly_budget_usd || 0), 0)
);
export const missingComponents = computed(() =>
  (host()?.services ?? []).filter((s) => s.installable && !s.optional && s.state === "missing")
);
export const allMissingComponents = computed(() =>
  (host()?.services ?? []).filter(
    (s) =>
      s.installable &&
      (s.state === "missing" || (s.name === "cloud-hypervisor" && s.state === "inactive"))
  )
);

export async function installHostComponent(component: string): Promise<void> {
  try {
    await api.installComponent(component);
    toast.info(
      component === "all" || component === "all-missing"
        ? "Installing missing appliance stack — watch progress in Activity"
        : `Installing '${component}' — watch progress in Activity`
    );
    taskDrawerOpen.set(true);
    void refreshCore();
  } catch (err: any) {
    toast.error(err?.message || `Failed to start install for '${component}'`);
  }
}

export function togglePinNode(id: number): void {
  const wasPinned = pinnedNodeIds().includes(id);
  pinnedNodeIds.update((prev) =>
    prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]
  );
  toast.info(wasPinned ? `Unpinned node-${id}` : `Pinned node-${id} to sidebar`);
}

let eventSource: EventSource | null = null;

export function connectEventStream(): void {
  if (eventSource) {
    eventSource.close();
    eventSource = null;
  }
  connectionState.set("connecting");
  const es = new EventSource("/v1/events");
  eventSource = es;

  es.onopen = () => {
    connectionState.set("live");
  };

  es.onmessage = (ev) => {
    connectionState.set("live");
    try {
      const msg = JSON.parse(ev.data);
      if (msg.type === "task_updated" && msg.task) {
        const incoming: TaskRecord = msg.task;
        let newlyFinished = false;
        tasks.update((prev) => {
          const idx = prev.findIndex((t) => t.id === incoming.id);
          if (idx >= 0) {
            if (prev[idx].status === "running" && incoming.status !== "running") {
              newlyFinished = true;
            }
            const next = [...prev];
            next[idx] = incoming;
            return next;
          }
          return [incoming, ...prev].slice(0, 80);
        });
        if (newlyFinished) {
          const kind = incoming.kind || "";
          if (kind.startsWith("sandbox")) {
            void refreshSandboxes(true);
            workloadsRev.update((v) => v + 1);
          } else if (kind.startsWith("backup")) {
            offloadsRev.update((v) => v + 1);
          } else if (kind.startsWith("game")) {
            gamesRev.update((v) => v + 1);
          } else if (kind.startsWith("pkg.") || kind.startsWith("install.") || kind.startsWith("service.")) {
            hostRev.update((v) => v + 1);
            void refreshHost();
            void refreshNetworking();
          }
        }
      } else if (msg.type === "state_changed") {
        if (msg.scope === "networking") {
          void refreshNetworking();
          networkingRev.update((v) => v + 1);
        } else if (msg.scope === "storage") {
          void refreshStorage();
          storageRev.update((v) => v + 1);
        } else if (msg.scope === "host") {
          void refreshHost();
          void refreshAuth();
          void refreshNetworking();
          hostRev.update((v) => v + 1);
        } else if (msg.scope === "games") {
          gamesRev.update((v) => v + 1);
        } else if (msg.scope === "offloads") {
          void refreshCore();
          offloadsRev.update((v) => v + 1);
        } else {
          void refreshCore();
          if (sandboxes().length > 0) {
            void refreshSandboxes(true);
          }
          workloadsRev.update((v) => v + 1);
        }
      }
    } catch {
      // Ignore malformed frames
    }
  };

  es.onerror = () => {
    connectionState.set("reconnecting");
  };
}

export async function refreshAuth(): Promise<void> {
  try {
    const me = await fetchAuthMe();
    auth.set(me);
  } catch {
    // non-fatal
  }
}

export async function refreshHost(): Promise<void> {
  try {
    host.set(await api.host());
  } catch {
    // non-fatal
  }
}

export async function refreshRoutes(): Promise<void> {
  try {
    publishedRoutes.set(await api.routes());
  } catch {
    // non-fatal
  }
}

export async function refreshNetworking(): Promise<void> {
  try {
    const [nets, rts] = await Promise.all([
      api.networks(),
      api.routes().catch(() => null),
      refreshRouter()
    ]);
    networks.set(nets);
    if (rts) {
      publishedRoutes.set(rts);
    }
  } catch {
    // non-fatal
  }
}

export async function refreshStorage(): Promise<void> {
  try {
    storage.set(await api.storage());
  } catch {
    // non-fatal
  }
}

export async function refreshSnapshots(): Promise<void> {
  try {
    const res = await api.snapshots();
    snapshots.set(res.snapshots);
  } catch {
    // non-fatal
  }
}

let sandboxesInFlight: Promise<void> | null = null;
let lastSandboxesFetchMs = 0;

export async function refreshSandboxes(force = false): Promise<void> {
  if (sandboxesInFlight) return sandboxesInFlight;
  if (!force && Date.now() - lastSandboxesFetchMs < 5000) return;
  sandboxesInFlight = (async () => {
    try {
      const res = await sandboxesApi.list();
      sandboxes.set(res.sandboxes);
      lastSandboxesFetchMs = Date.now();
    } catch {
      // non-fatal
    } finally {
      sandboxesInFlight = null;
    }
  })();
  return sandboxesInFlight;
}

let coreInFlight: Promise<void> | null = null;

export async function refreshCore(): Promise<void> {
  if (coreInFlight) return coreInFlight;
  coreInFlight = (async () => {
    try {
      const [st, cl, wl, off, tk] = await Promise.all([
        api.status(),
        api.clusterNodes(),
        api.workloads(),
        api.offloads(),
        api.tasks()
      ]);
      status.set(st);
      nodes.set(cl.nodes);
      workloads.set(wl);
      offloads.set(off);
      tasks.set(tk.tasks);

      await Promise.all([refreshHost(), refreshNetworking(), refreshStorage()]);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load cluster state");
    } finally {
      coreInFlight = null;
    }
  })();
  return coreInFlight;
}

export function applyTelemetrySample(snap: {
  cpu_util: number;
  ram_util: number;
  disk_util: number;
  gpu_util: number;
}): void {
  latestDisk.set(Math.round(snap.disk_util));
  telemetryHistory.update((prev) => [
    ...prev.slice(-23),
    {
      time: fmtTime(),
      cpu: Math.round(snap.cpu_util * 10) / 10,
      ram: Math.round(snap.ram_util * 10) / 10,
      gpu: Math.round(snap.gpu_util * 10) / 10
    }
  ]);
}

export async function sampleTelemetry(): Promise<void> {
  try {
    const snap = await api.telemetry();
    applyTelemetrySample(snap);
  } catch {
    // Ignore transient poll hiccups
  }
}

export async function bootstrapApp(): Promise<void> {
  try {
    const me = await fetchAuthMe();
    auth.set(me);
    if (me.authenticated) {
      connectEventStream();
      await Promise.all([refreshCore(), sampleTelemetry()]);
    }
  } catch {
    auth.set({
      authenticated: false,
      oidc_configured: false,
      enforce_auth: true,
      user: null
    });
  }
}

export function setWorkloadBusy(
  id: string,
  action: "start" | "stop" | "restart" | "sleep" | "wake" | "delete" | null
): void {
  workloadBusy.update((prev) => {
    const next = { ...prev };
    if (action) {
      next[id] = action;
    } else {
      delete next[id];
    }
    return next;
  });
}

export async function runWorkloadAction(
  id: string,
  action: "start" | "stop" | "restart" | "sleep" | "wake"
): Promise<void> {
  setWorkloadBusy(id, action);
  try {
    if (action === "start") {
      const res = await api.startWorkload(id);
      toast.success(res.message || `Started ${id}`);
    } else if (action === "stop") {
      const res = await api.stopWorkload(id);
      toast.info(res.message || `Stopped ${id}`);
    } else if (action === "sleep") {
      const res = await workloadExtrasApi.sleepWorkload(id);
      toast.info(res.message || `Put ${id} to sleep`);
    } else if (action === "wake") {
      const res = await workloadExtrasApi.wakeWorkload(id);
      toast.success(res.message || `Woke ${id}`);
    } else {
      const res = await api.restartWorkload(id);
      toast.success(res.message || `Restarted ${id}`);
    }
    await refreshCore();
  } catch (err: any) {
    toast.error(err?.message || `Failed to ${action} ${id}`);
  } finally {
    setWorkloadBusy(id, null);
  }
}

export async function runCheckUpdates(): Promise<void> {
  updateBusy.set(true);
  try {
    const res = await api.checkUpdates();
    updateInfo.set(res);
    toast.info(
      res.pending.length === 0
        ? "Node is up to date."
        : `${res.pending.length} pending update(s) available.`
    );
  } catch (err: any) {
    toast.error(err?.message || "Update check failed");
  } finally {
    updateBusy.set(false);
  }
}

export async function runApplyUpdates(klyroOnly: boolean): Promise<void> {
  updateBusy.set(true);
  try {
    const res = await api.applyUpdates(klyroOnly);
    toast.success(res.message);
    await refreshCore();
    api
      .checkUpdates()
      .then((info) => updateInfo.set(info))
      .catch(() => {});
  } catch (err: any) {
    toast.error(err?.message || "Failed to apply updates");
  } finally {
    updateBusy.set(false);
  }
}

export async function runRollback(snapshotId: string): Promise<void> {
  const ok = await askConfirm({
    title: `Rollback host to snapshot '${snapshotId}'?`,
    description:
      "This restores the root filesystem to this pre-upgrade snapshot and schedules a host reboot.",
    confirmLabel: "Confirm Rollback",
    danger: true,
    requireText: snapshotId
  });
  if (!ok) return;
  try {
    const res = await api.rollbackSnapshot(snapshotId);
    toast.info(res.message);
  } catch (err: any) {
    toast.error(err?.message || "Rollback failed");
  }
}

export async function logoutUser(): Promise<void> {
  if (eventSource) {
    eventSource.close();
    eventSource = null;
  }
  disconnectTelemetryWs();
  await api.logout();
  status.set(null);
  host.set(null);
  nodes.set([]);
  workloads.set([]);
  sandboxes.set([]);
  lastSandboxesFetchMs = 0;
  offloads.set({ providers: [], routes: [] });
  tasks.set([]);
  tokens.set([]);
  secretPaths.set([]);
  snapshots.set([]);
  updateInfo.set(null);
  routerSnap.set(null);
  auth.set({
    authenticated: false,
    oidc_configured: auth()?.oidc_configured ?? true,
    enforce_auth: true,
    user: null
  });
}

import {
  Area,
  CartesianGrid,
  Chart,
  ChartTooltip,
  computed,
  For,
  Line,
  Show,
  signal,
  XAxis,
  YAxis
} from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import {
  Activity,
  ArrowRight,
  Box,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Cloud,
  Cpu,
  Download,
  HardDrive,
  Loader2,
  Network,
  Play,
  Server,
  Square,
  Terminal,
  XCircle
} from "lucide-react";
import type { HostServiceInfo, TaskRecord, WorkloadItem } from "../api";
import {
  canOperate,
  fmtAgo,
  fmtMem,
  host,
  installHostComponent,
  isAdmin,
  latestDisk,
  missingComponents,
  networks,
  nodes,
  offloads,
  quorumSize,
  runningWorkloadsCount,
  runWorkloadAction,
  status,
  storage,
  taskDrawerOpen,
  tasks,
  telemetryHistory,
  totalMonthlyCap,
  totalMonthlySpend,
  voterCount,
  workloadBusy,
  workloads
} from "../store";

export function OverviewPage() {
  const sideMode = signal<"workloads" | "activity">("workloads");
  const showServices = signal(false);

  const memPct = computed(() => {
    const h = host();
    if (!h || h.mem_total_bytes <= 0) return 0;
    return Math.round((h.mem_used_bytes / h.mem_total_bytes) * 100);
  });

  const recentTasks = computed<TaskRecord[]>(() => tasks().slice(0, 6));
  const quickWorkloads = computed<WorkloadItem[]>(() => {
    const list = [...workloads()];
    list.sort((a, b) => (a.state === "running" ? 0 : 1) - (b.state === "running" ? 0 : 1));
    return list.slice(0, 6);
  });

  const readyServicesCount = computed(
    () =>
      (host()?.services ?? []).filter((s) => s.state === "active" || s.state === "available").length
  );

  const needsOnboarding = computed(
    () => workloads().length === 0 && storage().local_images.length === 0
  );

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Overview</h1>
          <p class="page-subtitle">
            Fleet telemetry, hardware health, and live control-plane activity.
          </p>
        </div>
        <div class="row">
          <Link href="/workloads" class="btn btn-primary btn-sm">
            <Box size={13} />
            <span>Deploy Workload</span>
          </Link>
        </div>
      </header>

      {/* Top 4-Tile KPI Strip Above the Fold */}
      <section class="stat-strip">
        <Link href="/nodes" class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Host Memory</span>
            <Cpu size={14} color="#b4a7e8" />
          </div>
          <span class="stat-val mono">
            {() => (host() ? `${memPct()}%` : `${nodes().length} node`)}
          </span>
          <div class="meta-row mono">
            <span>
              {() =>
                host()
                  ? `${fmtMem(host()!.mem_used_bytes)} / ${fmtMem(host()!.mem_total_bytes)}`
                  : `${voterCount()} voters`
              }
            </span>
            <span>
              {() =>
                host()
                  ? `${host()!.cpu_cores} cores`
                  : `quorum ${quorumSize()}`
              }
            </span>
          </div>
          <div class="meter" style="margin-top: 6px">
            <div class="meter-fill sage" style={() => `width: ${Math.min(100, memPct())}%`} />
          </div>
        </Link>

        <Link href="/workloads" class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Workloads</span>
            <Box size={14} color="#9ed1b2" />
          </div>
          <span class="stat-val mono">
            {() => `${runningWorkloadsCount()} / ${workloads().length}`}
          </span>
          <span class="stat-hint">Running VMs, LXC &amp; OCI</span>
        </Link>

        <Link href="/networking" class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Virtual Networks</span>
            <Network size={14} color="#e8c49e" />
          </div>
          <span class="stat-val mono">{() => networks().networks.length}</span>
          <span class="stat-hint">
            {() => (networks().dnsmasq?.running ? "Split-DNS active" : "Split-DNS inactive")}
          </span>
        </Link>

        <Link href="/offload" class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Cloud Spend</span>
            <Cloud size={14} color="#b4a7e8" />
          </div>
          <span class="stat-val mono">{() => `$${totalMonthlySpend().toFixed(2)}`}</span>
          <span class="stat-hint mono truncate">
            {() =>
              totalMonthlyCap() > 0
                ? `Monthly cap $${totalMonthlyCap().toFixed(2)}`
                : `${offloads().routes.length} offload route(s)`
            }
          </span>
        </Link>
      </section>

      {/* Missing Appliance Components Callout (only shown when actionable) */}
      <Show when={() => missingComponents().length > 0}>
        {() => (
          <section class="panel" style="border-color: var(--accent-border); padding: 14px 18px">
            <div class="panel-header">
              <div>
                <div class="panel-title">Appliance Runtime Components Missing</div>
                <div class="panel-sub mono">
                  {() =>
                    `Not yet installed: ${missingComponents()
                      .map((c) => c.name)
                      .join(", ")}`
                  }
                </div>
              </div>
              <div class="row">
                <Link href="/settings" class="btn btn-sm">
                  Manage
                </Link>
                <Show when={isAdmin}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-primary btn-sm"
                      onClick={() => void installHostComponent("all")}
                    >
                      <Download size={13} />
                      <span>Install All Missing</span>
                    </button>
                  )}
                </Show>
              </div>
            </div>
          </section>
        )}
      </Show>

      {/* Live Telemetry Chart + Quick Workloads / Live Activity Panel */}
      <div class="overview-split">
        <section class="panel">
          <div class="panel-header">
            <div>
              <div class="panel-title">Live Compute Telemetry</div>
              <div class="panel-sub">Real-time host CPU, RAM, and GPU utilization (2.5s window)</div>
            </div>
            <div class="row">
              <span class="badge badge-accent">CPU</span>
              <span class="badge badge-sage">RAM</span>
              <span class="badge badge-peach">GPU</span>
            </div>
          </div>
          <div class="chart-wrap">
            <Chart
              data={telemetryHistory}
              height={240}
              yDomain={[0, 100]}
              margin={{ top: 12, right: 16, bottom: 26, left: 36 }}
            >
              <CartesianGrid stroke="#222228" strokeDasharray="3 3" />
              <XAxis dataKey="time" stroke="#848494" />
              <YAxis stroke="#848494" />
              <Area dataKey="cpu" name="CPU %" stroke="#b4a7e8" fill="#b4a7e8" fillOpacity={0.14} />
              <Line dataKey="ram" name="RAM %" stroke="#9ed1b2" strokeWidth={2} />
              <Line dataKey="gpu" name="GPU %" stroke="#e8c49e" strokeWidth={2} />
              <ChartTooltip />
            </Chart>
          </div>
        </section>

        <section class="panel">
          <div class="panel-header">
            <div class="pills">
              <button
                type="button"
                class={() => (sideMode() === "workloads" ? "pill active" : "pill")}
                onClick={() => sideMode.set("workloads")}
              >
                Quick Launch
              </button>
              <button
                type="button"
                class={() => (sideMode() === "activity" ? "pill active" : "pill")}
                onClick={() => sideMode.set("activity")}
              >
                Live Activity
              </button>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => taskDrawerOpen.set(true)}
            >
              <span>All</span>
              <ArrowRight size={13} />
            </button>
          </div>

          <Show when={() => sideMode() === "workloads"}>
            {() => (
              <div class="activity-list">
                <For<WorkloadItem>
                  each={quickWorkloads}
                  by={(w) => w.id}
                  fallback={
                    <div class="empty">
                      No workloads yet.{" "}
                      <Link href="/workloads" style="color: var(--accent)">
                        Create your first VM or container
                      </Link>
                      .
                    </div>
                  }
                >
                  {(w) => (
                    <div class="activity-item" style="align-items: center">
                      <span class={w.state === "running" ? "dot dot-sage" : "dot dot-dim"} />
                      <Link
                        href={`/workloads/${encodeURIComponent(w.id)}`}
                        style="min-width: 0; flex: 1; text-decoration: none; color: inherit"
                      >
                        <div class="activity-title truncate">{w.id}</div>
                        <div class="meta-chips mono">
                          {w.ip ? <span class="meta-chip">{w.ip}</span> : null}
                          <span class="meta-chip">{`${w.vcpus} vCPU`}</span>
                          <span class="meta-chip">{fmtMem(w.memory_bytes)}</span>
                        </div>
                      </Link>
                      <div class="row" style="gap: 4px; flex-wrap: nowrap">
                        <Show when={canOperate}>
                          {() => (
                            <button
                              type="button"
                              class="btn btn-ghost btn-icon"
                              disabled={() => Boolean(workloadBusy()[w.id])}
                              title={w.state === "running" ? `Stop ${w.id}` : `Start ${w.id}`}
                              onClick={() =>
                                void runWorkloadAction(
                                  w.id,
                                  w.state === "running" ? "stop" : "start"
                                )
                              }
                            >
                              {() =>
                                workloadBusy()[w.id] ? (
                                  <Loader2 size={13} class="spin" />
                                ) : w.state === "running" ? (
                                  <Square size={12} color="#e8c49e" />
                                ) : (
                                  <Play size={12} color="#9ed1b2" />
                                )
                              }
                            </button>
                          )}
                        </Show>
                        <Link
                          href={`/workloads/${encodeURIComponent(w.id)}?tab=console`}
                          class="btn btn-ghost btn-icon"
                          title={`Open ${w.id} Console`}
                        >
                          <Terminal size={13} />
                        </Link>
                      </div>
                    </div>
                  )}
                </For>
              </div>
            )}
          </Show>

          <Show when={() => sideMode() === "activity"}>
            {() => (
              <div class="activity-list">
                <For<TaskRecord>
                  each={recentTasks}
                  by={(t) => t.id}
                  fallback={<div class="empty">Waiting for cluster events…</div>}
                >
                  {(initial) => {
                    const live = computed<TaskRecord>(
                      () => tasks().find((x) => x.id === initial.id) ?? initial
                    );
                    const isRunning = computed(() => live().status === "running");
                    const isSucceeded = computed(() => live().status === "succeeded");
                    return (
                      <div class="activity-item" onClick={() => taskDrawerOpen.set(true)}>
                        <span
                          class={() =>
                            isRunning()
                              ? "task-icon accent"
                              : isSucceeded()
                                ? "task-icon sage"
                                : "task-icon rose"
                          }
                        >
                          <Show when={isRunning}>
                            {() => <Loader2 size={13} class="spin" />}
                          </Show>
                          <Show when={isSucceeded}>
                            {() => <CheckCircle2 size={13} />}
                          </Show>
                          <Show when={() => !isRunning() && !isSucceeded()}>
                            {() => <XCircle size={13} />}
                          </Show>
                        </span>
                        <div style="min-width: 0; flex: 1">
                          <div class="activity-title truncate">{() => live().title}</div>
                          <div class="panel-sub mono truncate">
                            {() => (isRunning() ? live().stage || "Working…" : live().summary)}
                          </div>
                        </div>
                        <span class="panel-sub mono">
                          {() =>
                            isRunning()
                              ? typeof live().progress_pct === "number"
                                ? `${live().progress_pct}%`
                                : "live"
                              : fmtAgo(live().started_at_ms)
                          }
                        </span>
                      </div>
                    );
                  }}
                </For>
              </div>
            )}
          </Show>
        </section>
      </div>

      {/* Collapsible Host Services & Storage Summary Bar */}
      <Show when={() => Boolean(host())}>
        {() => (
          <section class="panel" style="padding: 14px 18px; gap: 12px">
            <div class="panel-header">
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                style="padding-left: 2px; color: var(--text)"
                onClick={() => showServices.update((v) => !v)}
              >
                {() => (showServices() ? <ChevronDown size={14} /> : <ChevronRight size={14} />)}
                <Activity size={14} color="#9ed1b2" />
                <span style="font-weight: 700">Host Services &amp; Storage</span>
                <span class="badge badge-muted mono">
                  {() => `${readyServicesCount()} / ${host()!.services.length} ready`}
                </span>
                <span class="badge badge-muted mono">
                  {() => `Disk ${latestDisk()}%`}
                </span>
                <span class="badge badge-muted mono">
                  {() => `${storage().local_images.length} images`}
                </span>
              </button>
              <Link href="/settings" class="btn btn-ghost btn-sm">
                <span>Appliance Stack</span>
                <ArrowRight size={13} />
              </Link>
            </div>

            <Show when={showServices}>
              {() => (
                <div class="service-pills">
                  <For<HostServiceInfo> each={() => host()!.services} by={(s) => s.name}>
                    {(s) => (
                      <span
                        class={
                          s.state === "active" || s.state === "available"
                            ? "svc-pill ok"
                            : "svc-pill dim"
                        }
                        title={`${s.label}: ${s.detail}`}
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
              )}
            </Show>
          </section>
        )}
      </Show>

      {/* Guided Getting-Started Strip (only shown on a brand-new empty node) */}
      <Show when={needsOnboarding}>
        {() => (
          <section class="panel">
            <div class="panel-header">
              <div>
                <div class="panel-title">Get Your Node Running</div>
                <div class="panel-sub">
                  Three quick steps to bring your first workload online.
                </div>
              </div>
              <span class="badge badge-muted mono">
                {() => `Raft index #${status()?.last_applied_index ?? 0}`}
              </span>
            </div>
            <div class="guide-grid">
              <Link href="/storage" class="guide-card">
                <HardDrive size={16} color="#b4a7e8" />
                <div class="guide-title">1. Pull a Base Image</div>
                <div class="panel-sub">
                  Download Debian 12, Ubuntu 24.04, Alpine ISO, or an OCI preset with live progress.
                </div>
              </Link>
              <Link href="/workloads" class="guide-card">
                <Box size={16} color="#9ed1b2" />
                <div class="guide-title">2. Launch a Workload</div>
                <div class="panel-sub">
                  Boot a VM, LXC container, or import a Docker Compose stack onto your SDN network.
                </div>
              </Link>
              <Link href="/nodes" class="guide-card">
                <Server size={16} color="#e8c49e" />
                <div class="guide-title">3. Add Another Machine</div>
                <div class="panel-sub">
                  Generate a one-click join command with a scoped token to form an HA Raft quorum.
                </div>
              </Link>
            </div>
          </section>
        )}
      </Show>
    </>
  );
}

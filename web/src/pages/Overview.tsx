import { Area, CartesianGrid, Chart, ChartTooltip, computed, For, Line, Show, XAxis, YAxis } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import {
  Activity,
  ArrowRight,
  Box,
  CheckCircle2,
  Cloud,
  Cpu,
  Download,
  HardDrive,
  Loader2,
  Network,
  Server,
  Terminal,
  XCircle
} from "lucide-react";
import type { HostServiceInfo, TaskRecord } from "../api";
import {
  fmtAgo,
  fmtMem,
  fmtUptime,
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
  status,
  storage,
  taskDrawerOpen,
  tasks,
  telemetryHistory,
  totalMonthlyCap,
  totalMonthlySpend,
  voterCount,
  workloads
} from "../store";

export function OverviewPage() {
  const memPct = computed(() => {
    const h = host();
    if (!h || h.mem_total_bytes <= 0) return 0;
    return Math.round((h.mem_used_bytes / h.mem_total_bytes) * 100);
  });

  const recentTasks = computed<TaskRecord[]>(() => tasks().slice(0, 6));

  const needsOnboarding = computed(
    () => workloads().length === 0 || storage().local_images.length === 0
  );

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Overview</h1>
          <p class="page-subtitle">
            {() =>
              host()
                ? `${host()!.hostname} · ${host()!.os_name} (${host()!.kernel}) · up ${fmtUptime(host()!.uptime_secs)}`
                : "Fleet telemetry, hardware health, and live control-plane activity."
            }
          </p>
        </div>
        <div class="row">
          <Link href="/console" class="btn btn-sm">
            <Terminal size={13} />
            <span>Open Host Shell</span>
          </Link>
          <Link href="/workloads" class="btn btn-primary btn-sm">
            <Box size={13} />
            <span>Deploy Workload</span>
          </Link>
        </div>
      </header>

      {/* Real Host Hardware & Services Strip */}
      <Show when={() => Boolean(host())}>
        {() => (
          <section class="panel host-hero">
            <div class="host-hero-grid">
              <div class="host-metric">
                <div class="row" style="gap: 6px">
                  <Cpu size={14} />
                  <span class="stat-label">Processor</span>
                </div>
                <div class="host-metric-val">{() => `${host()!.cpu_cores} cores`}</div>
                <div class="panel-sub mono" style="truncate">
                  {() =>
                    `load ${host()!.load_avg[0].toFixed(2)} · ${host()!.load_avg[1].toFixed(2)} · ${host()!.load_avg[2].toFixed(2)}`
                  }
                </div>
              </div>

              <div class="host-metric">
                <div class="row" style="justify-content: space-between">
                  <span class="stat-label">Memory</span>
                  <span class="panel-sub mono">{() => `${memPct()}%`}</span>
                </div>
                <div class="host-metric-val mono">
                  {() =>
                    `${fmtMem(host()!.mem_used_bytes)} / ${fmtMem(host()!.mem_total_bytes)}`
                  }
                </div>
                <div class="meter" style="margin-top: 6px">
                  <div
                    class="meter-fill sage"
                    style={() => `width: ${Math.min(100, memPct())}%`}
                  />
                </div>
              </div>

              <div class="host-metric">
                <div class="row" style="justify-content: space-between">
                  <span class="stat-label">Root Storage</span>
                  <span class="panel-sub mono">{() => `${latestDisk()}%`}</span>
                </div>
                <div class="host-metric-val mono">
                  {() => `${storage().pools.length} pool(s) · ${storage().local_images.length} image(s)`}
                </div>
                <div class="meter" style="margin-top: 6px">
                  <div
                    class="meter-fill accent"
                    style={() => `width: ${Math.min(100, latestDisk())}%`}
                  />
                </div>
              </div>

              <div class="host-metric">
                <span class="stat-label">Host Services</span>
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
              </div>
            </div>
          </section>
        )}
      </Show>

      {/* Missing Appliance Components Callout */}
      <Show when={() => missingComponents().length > 0}>
        {() => (
          <section class="panel" style="border-color: var(--accent-border)">
            <div class="panel-header">
              <div>
                <div class="panel-title">Appliance Runtime Components Missing</div>
                <div class="panel-sub mono">
                  {() =>
                    `Not yet installed on this host: ${missingComponents()
                      .map((c) => c.name)
                      .join(", ")}`
                  }
                </div>
              </div>
              <div class="row">
                <Link href="/settings" class="btn btn-sm">
                  Manage Components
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

      {/* Metrics + Live Activity Two-Column Band */}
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
              <CartesianGrid stroke="#1d1d1f" strokeDasharray="3 3" />
              <XAxis dataKey="time" stroke="#5d5d66" />
              <YAxis stroke="#5d5d66" />
              <Area dataKey="cpu" name="CPU %" stroke="#b4a7e8" fill="#b4a7e8" fillOpacity={0.14} />
              <Line dataKey="ram" name="RAM %" stroke="#9ed1b2" strokeWidth={2} />
              <Line dataKey="gpu" name="GPU %" stroke="#e8c49e" strokeWidth={2} />
              <ChartTooltip />
            </Chart>
          </div>
        </section>

        <section class="panel">
          <div class="panel-header">
            <div class="row" style="gap: 8px">
              <Activity size={15} />
              <div>
                <div class="panel-title">Live Activity</div>
                <div class="panel-sub">Streaming events from nexusd</div>
              </div>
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

          <div class="activity-list">
            <For<TaskRecord>
              each={recentTasks}
              by={(t) => t.id}
              fallback={<div class="empty">Waiting for cluster events…</div>}
            >
              {(t) => (
                <div class="activity-item" onClick={() => taskDrawerOpen.set(true)}>
                  <span
                    class={
                      t.status === "running"
                        ? "task-icon accent"
                        : t.status === "succeeded"
                          ? "task-icon sage"
                          : "task-icon rose"
                    }
                  >
                    {t.status === "running" ? (
                      <Loader2 size={13} class="spin" />
                    ) : t.status === "succeeded" ? (
                      <CheckCircle2 size={13} />
                    ) : (
                      <XCircle size={13} />
                    )}
                  </span>
                  <div style="min-width: 0; flex: 1">
                    <div class="activity-title">{t.title}</div>
                    <div class="panel-sub mono">{t.summary}</div>
                  </div>
                  <span class="panel-sub mono">{fmtAgo(t.started_at_ms)}</span>
                </div>
              )}
            </For>
          </div>
        </section>
      </div>

      {/* Fleet Summary Strip */}
      <section class="stat-strip">
        <Link href="/nodes" class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Machines</span>
            <Server size={14} color="#90909a" />
          </div>
          <span class="stat-val mono">{() => nodes().length}</span>
          <span class="stat-hint mono">
            {() => `${voterCount()} voters · quorum ${quorumSize()}`}
          </span>
        </Link>

        <Link href="/workloads" class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Workloads</span>
            <Box size={14} color="#90909a" />
          </div>
          <span class="stat-val mono">
            {() => `${runningWorkloadsCount()} / ${workloads().length}`}
          </span>
          <span class="stat-hint">VMs, unprivileged LXCs &amp; OCI</span>
        </Link>

        <Link href="/networking" class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">SDN Networks</span>
            <Network size={14} color="#90909a" />
          </div>
          <span class="stat-val mono">{() => networks().networks.length}</span>
          <span class="stat-hint mono">
            {() => `${networks().interfaces.length} host NIC(s) · split-DNS`}
          </span>
        </Link>

        <Link href="/offload" class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Cloud Spend</span>
            <Cloud size={14} color="#90909a" />
          </div>
          <span class="stat-val mono">{() => `$${totalMonthlySpend().toFixed(2)}`}</span>
          <span class="stat-hint mono">
            {() =>
              totalMonthlyCap() > 0
                ? `of $${totalMonthlyCap().toFixed(2)} hard cap`
                : `${offloads().routes.length} route(s) configured`
            }
          </span>
        </Link>
      </section>

      {/* Guided Getting-Started Strip (only shown until node has workloads & images) */}
      <Show when={needsOnboarding}>
        {() => (
          <section class="panel">
            <div class="panel-header">
              <div>
                <div class="panel-title">Get Your Node Running</div>
                <div class="panel-sub">
                  Follow these quick steps to bring your cluster online with zero manual config files.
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

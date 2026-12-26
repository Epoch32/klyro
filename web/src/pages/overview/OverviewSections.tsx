import { computed, For, Show, signal } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import {
  Activity,
  ArrowRight,
  Box,
  ChevronDown,
  ChevronRight,
  HardDrive,
  Server
} from "lucide-react";
import type { HostServiceInfo } from "../../api";
import { host, latestDisk, status, storage, workloads } from "../../store";

export function HostServicesBar() {
  const showServices = signal(false);
  const readyServicesCount = computed(
    () =>
      (host()?.services ?? []).filter((s) => s.state === "active" || s.state === "available").length
  );

  return (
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
              <Activity size={14} color="var(--sage)" />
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
                <For<HostServiceInfo>
                  each={() =>
                    host()!.services.filter(
                      (s) => !s.optional || s.state === "active" || s.state === "available"
                    )
                  }
                  by={(s) => `${s.name}:${s.state}:${s.detail}`}
                >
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
  );
}

export function QuickStartStrip() {
  const needsOnboarding = computed(
    () => workloads().length === 0 && storage().local_images.length === 0
  );

  return (
    <Show when={needsOnboarding}>
      {() => (
        <section class="panel">
          <div class="panel-header">
            <div class="panel-title">Quick Start</div>
            <span class="badge badge-muted mono">
              {() => `Raft index #${status()?.last_applied_index ?? 0}`}
            </span>
          </div>
          <div class="guide-grid">
            <Link href="/storage" class="guide-card">
              <HardDrive size={16} color="var(--accent)" />
              <div class="guide-title">1. Pull a Base Image</div>
            </Link>
            <Link href="/workloads" class="guide-card">
              <Box size={16} color="var(--sage)" />
              <div class="guide-title">2. Launch a Workload</div>
            </Link>
            <Link href="/nodes" class="guide-card">
              <Server size={16} color="var(--peach)" />
              <div class="guide-title">3. Add Another Machine</div>
            </Link>
          </div>
        </section>
      )}
    </Show>
  );
}

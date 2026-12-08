import { computed, effect, For, onCleanup, Show, signal } from "@epoch32/visage";
import { Link, useNavigate } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { ArrowUpRight, Clock, Flame, ShieldCheck, Timer } from "lucide-react";
import { type SandboxLeaseView, sandboxesApi } from "../../api/sandboxes";
import { askConfirm } from "../../components/ConfirmDialog";
import { canOperate, isAdmin, refreshCore, workloadsRev } from "../../store";

function formatCountdown(expiresAtMs: number, nowMs: number): string {
  const secs = Math.max(0, Math.floor((expiresAtMs - nowMs) / 1000));
  if (secs === 0) return "Reaping…";
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (d > 0) return `${d}d ${h}h ${m}m`;
  if (h > 0) return `${h}h ${m}m ${String(s).padStart(2, "0")}s`;
  return `${m}m ${String(s).padStart(2, "0")}s`;
}

function createClockSignal() {
  const now = signal(Date.now());
  const timer = window.setInterval(() => {
    if (!document.hidden) now.set(Date.now());
  }, 1000);
  onCleanup(() => window.clearInterval(timer));
  return now;
}

async function runExtend(id: string, reload: () => Promise<void>) {
  try {
    await sandboxesApi.extend(id, 60);
    toast.success(`Extended sandbox '${id}' by +1 hour`);
    await reload();
  } catch (err: any) {
    toast.error(err?.message || "Failed to extend sandbox TTL");
  }
}

async function runPromote(id: string, reload: () => Promise<void>) {
  const ok = await askConfirm({
    title: `Promote '${id}' to a permanent workload?`,
    description:
      "This disarms the self-destruct timer so the sandbox stays in your cluster permanently like any regular workload.",
    confirmLabel: "Promote to Permanent"
  });
  if (!ok) return;
  try {
    await sandboxesApi.promote(id);
    toast.success(`Promoted '${id}' to a permanent workload`);
    await reload();
    await refreshCore();
  } catch (err: any) {
    toast.error(err?.message || "Failed to promote sandbox");
  }
}

async function runIncinerate(
  id: string,
  reload: () => Promise<void>,
  onIncinerated?: () => void
) {
  const ok = await askConfirm({
    title: `Incinerate sandbox '${id}' now?`,
    description:
      "Force-stops the sandbox, wipes its CoW disk/rootfs, and removes any ephemeral published route immediately.",
    confirmLabel: "Incinerate Now",
    danger: true
  });
  if (!ok) return;
  try {
    await sandboxesApi.incinerate(id);
    toast.success(`Incinerated sandbox '${id}'`);
    await reload();
    await refreshCore();
    onIncinerated?.();
  } catch (err: any) {
    toast.error(err?.message || "Failed to incinerate sandbox");
  }
}

/** Active Time-Travel Sandboxes strip shown at the top of the Workloads page. */
export function SandboxStrip(props: { refreshTick?: () => number }) {
  const sandboxes = signal<SandboxLeaseView[]>([]);
  const now = createClockSignal();

  async function load() {
    try {
      const res = await sandboxesApi.list();
      sandboxes.set(res.sandboxes);
    } catch {
      // ignore transient errors
    }
  }

  effect(() => {
    void workloadsRev();
    props.refreshTick?.();
    void load();
  });

  return (
    <Show when={() => sandboxes().length > 0}>
      {() => (
        <section
          class="panel"
          style="border-color: rgba(232, 196, 158, 0.35); background: rgba(232, 196, 158, 0.05)"
        >
          <div class="panel-header" style="margin-bottom: 10px">
            <div class="row" style="gap: 8px; align-items: center">
              <Timer size={15} color="#e8c49e" />
              <span class="panel-title">Active Time-Travel Sandboxes</span>
              <span class="badge badge-warn">{() => sandboxes().length}</span>
            </div>
            <span class="panel-sub">Auto-incinerated when TTL expires</span>
          </div>

          <div style="display: flex; flex-direction: column; gap: 8px">
            <For<SandboxLeaseView>
              each={sandboxes}
              by={(s) => `${s.workload_id}:${s.expires_at_ms}:${s.published_hostname ?? ""}`}
            >
              {(sbx) => (
                <div
                  class="row"
                  style="justify-content: space-between; gap: 12px; padding: 8px 10px; border-radius: 8px; background: var(--surface-2); flex-wrap: wrap"
                >
                  <div class="row" style="gap: 10px; align-items: center; flex-wrap: wrap">
                    <Link
                      href={`/workloads/${encodeURIComponent(sbx.workload_id)}`}
                      class="mono"
                      style="font-weight: 700; color: var(--fg); text-decoration: none"
                    >
                      {sbx.workload_id}
                    </Link>
                    <span class="panel-sub">
                      {"forked from "}
                      <span class="mono">{sbx.source_id}</span>
                    </span>
                    <span class="badge badge-warn mono">
                      <Clock size={11} />
                      <span>{() => formatCountdown(sbx.expires_at_ms, now())}</span>
                    </span>
                    {sbx.published_hostname ? (
                      <a
                        href={`https://${sbx.published_hostname}`}
                        target="_blank"
                        rel="noreferrer"
                        class="badge badge-ok mono"
                        style="text-decoration: none"
                      >
                        <span>{sbx.published_hostname}</span>
                        <ArrowUpRight size={11} />
                      </a>
                    ) : null}
                    {sbx.note ? <span class="panel-sub">{sbx.note}</span> : null}
                  </div>

                  <Show when={canOperate}>
                    {() => (
                      <div class="row" style="gap: 6px">
                        <button
                          type="button"
                          class="btn btn-sm"
                          onClick={() => void runExtend(sbx.workload_id, load)}
                        >
                          +1h
                        </button>
                        <Show when={isAdmin}>
                          {() => (
                            <button
                              type="button"
                              class="btn btn-sm"
                              onClick={() => void runPromote(sbx.workload_id, load)}
                            >
                              <ShieldCheck size={12} />
                              <span>Promote</span>
                            </button>
                          )}
                        </Show>
                        <button
                          type="button"
                          class="btn btn-danger btn-sm"
                          onClick={() => void runIncinerate(sbx.workload_id, load)}
                        >
                          <Flame size={12} />
                          <span>Incinerate</span>
                        </button>
                      </div>
                    )}
                  </Show>
                </div>
              )}
            </For>
          </div>
        </section>
      )}
    </Show>
  );
}

/** Live countdown banner displayed at the top of WorkloadDetailPage when viewing a sandbox. */
export function WorkloadSandboxBanner(props: { workloadId: string }) {
  const navigate = useNavigate();
  const lease = signal<SandboxLeaseView | null>(null);
  const now = createClockSignal();

  async function load() {
    try {
      const res = await sandboxesApi.list();
      lease.set(res.sandboxes.find((s) => s.workload_id === props.workloadId) ?? null);
    } catch {
      lease.set(null);
    }
  }

  effect(() => {
    void workloadsRev();
    void load();
  });

  const countdown = computed(() => {
    const l = lease();
    return l ? formatCountdown(l.expires_at_ms, now()) : "";
  });

  return (
    <Show when={() => Boolean(lease())}>
      {() => (
        <div
          class="panel"
          style="border-color: rgba(232, 196, 158, 0.45); background: rgba(232, 196, 158, 0.07); padding: 12px 16px"
        >
          <div class="row" style="justify-content: space-between; gap: 12px; flex-wrap: wrap">
            <div class="row" style="gap: 10px; align-items: center; flex-wrap: wrap">
              <Timer size={16} color="#e8c49e" />
              <span style="font-weight: 700">Time-Travel Sandbox</span>
              <span class="badge badge-warn mono">{countdown}</span>
              <span class="panel-sub">
                {"Forked from "}
                <Link
                  href={`/workloads/${encodeURIComponent(lease()!.source_id)}`}
                  class="mono"
                  style="color: var(--fg)"
                >
                  {() => lease()?.source_id ?? ""}
                </Link>
              </span>
              <Show when={() => Boolean(lease()?.published_hostname)}>
                {() => (
                  <a
                    href={`https://${lease()!.published_hostname}`}
                    target="_blank"
                    rel="noreferrer"
                    class="badge badge-ok mono"
                    style="text-decoration: none"
                  >
                    <span>{() => lease()?.published_hostname ?? ""}</span>
                    <ArrowUpRight size={11} />
                  </a>
                )}
              </Show>
              <Show when={() => Boolean(lease()?.note)}>
                {() => <span class="panel-sub">{() => lease()?.note ?? ""}</span>}
              </Show>
            </div>

            <Show when={canOperate}>
              {() => (
                <div class="row" style="gap: 6px">
                  <button
                    type="button"
                    class="btn btn-sm"
                    onClick={() => void runExtend(props.workloadId, load)}
                  >
                    <Clock size={12} />
                    <span>Extend +1h</span>
                  </button>
                  <Show when={isAdmin}>
                    {() => (
                      <button
                        type="button"
                        class="btn btn-sm"
                        onClick={() => void runPromote(props.workloadId, load)}
                      >
                        <ShieldCheck size={12} />
                        <span>Promote to Permanent</span>
                      </button>
                    )}
                  </Show>
                  <button
                    type="button"
                    class="btn btn-danger btn-sm"
                    onClick={() =>
                      void runIncinerate(props.workloadId, load, () => navigate("/workloads"))
                    }
                  >
                    <Flame size={12} />
                    <span>Incinerate Now</span>
                  </button>
                </div>
              )}
            </Show>
          </div>
        </div>
      )}
    </Show>
  );
}

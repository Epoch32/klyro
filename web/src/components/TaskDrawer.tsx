import { For, Show, computed, signal } from "@epoch32/visage";
import { Activity, CheckCircle2, ChevronDown, ChevronRight, Loader2, X, XCircle } from "lucide-react";
import type { TaskRecord } from "../api";
import { fmtAgo, runningTasksCount, taskDrawerOpen, tasks } from "../store";

function fmtBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  const gib = 1024 * 1024 * 1024;
  const mib = 1024 * 1024;
  const kib = 1024;
  if (bytes >= gib) return `${(bytes / gib).toFixed(2)} GiB`;
  if (bytes >= mib) return `${(bytes / mib).toFixed(1)} MiB`;
  if (bytes >= kib) return `${Math.round(bytes / kib)} KiB`;
  return `${bytes} B`;
}

function fmtSpeed(bps: number): string {
  if (bps >= 1024 * 1024) return `${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
  if (bps >= 1024) return `${Math.round(bps / 1024)} KB/s`;
  return `${bps} B/s`;
}

function fmtEta(secs: number): string {
  if (secs <= 0) return "<1s";
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return s > 0 ? `${m}m ${s}s` : `${m}m`;
}

function TaskCard({
  initial,
  expandedId,
}: {
  initial: TaskRecord;
  expandedId: ReturnType<typeof signal<string | null>>;
}) {
  // Visage <For by={(t) => t.id}> reuses DOM nodes across updates for the same id;
  // derive a reactive view from `tasks()` so progress, status, and logs stream live.
  const id = initial.id;
  const live = computed<TaskRecord>(() => tasks().find((x) => x.id === id) ?? initial);
  const isRunning = computed(() => live().status === "running");
  const isSucceeded = computed(() => live().status === "succeeded");
  const hasKnownPct = computed(() => typeof live().progress_pct === "number");
  const hasBytes = computed(() => typeof live().bytes_done === "number" && (live().bytes_done ?? 0) > 0);
  const hasSpeed = computed(() => typeof live().speed_bps === "number" && (live().speed_bps ?? 0) > 0);
  const hasEta = computed(() => typeof live().eta_secs === "number" && (live().eta_secs ?? 0) > 0);
  const isExpanded = computed(() => expandedId() === id);
  const hasLogs = computed(() => live().lines.length > 0);

  return (
    <div
      class="task-card"
      onClick={() => expandedId.set(expandedId() === id ? null : id)}
    >
      <div class="task-row">
        <div class="row" style="gap: 8px; min-width: 0; align-items: flex-start">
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
              {() => <Loader2 size={14} class="spin" />}
            </Show>
            <Show when={isSucceeded}>
              {() => <CheckCircle2 size={14} />}
            </Show>
            <Show when={() => !isRunning() && !isSucceeded()}>
              {() => <XCircle size={14} />}
            </Show>
          </span>
          <div style="min-width: 0">
            <div class="task-title">{() => live().title}</div>
            <Show when={() => !isRunning()}>
              {() => <div class="panel-sub mono">{() => live().summary}</div>}
            </Show>
          </div>
        </div>
        <div class="row" style="gap: 4px; flex-shrink: 0; align-items: center">
          <span class="panel-sub mono">{() => fmtAgo(live().started_at_ms)}</span>
          <Show when={hasLogs}>
            {() => (
              <span class="panel-sub" style="display: inline-flex; opacity: 0.7">
                <Show when={isExpanded}>{() => <ChevronDown size={13} />}</Show>
                <Show when={() => !isExpanded()}>{() => <ChevronRight size={13} />}</Show>
              </span>
            )}
          </Show>
        </div>
      </div>

      <Show when={isRunning}>
        {() => (
          <div class="task-progress-wrap">
            <div class="task-progress-meta">
              <span class="truncate">{() => live().stage || "Working…"}</span>
              <Show when={hasKnownPct}>
                {() => (
                  <span class="mono" style="flex-shrink: 0; color: var(--text)">
                    {() => `${live().progress_pct}%`}
                  </span>
                )}
              </Show>
            </div>
            <div class="meter">
              <div
                class={() =>
                  hasKnownPct()
                    ? "meter-fill accent"
                    : "meter-fill accent meter-indeterminate"
                }
                style={() => {
                  const pct = live().progress_pct;
                  return typeof pct === "number"
                    ? `width: ${Math.max(0, Math.min(100, pct))}%`
                    : "";
                }}
              />
            </div>
            <Show when={() => hasBytes() || hasSpeed() || hasEta()}>
              {() => (
                <div class="task-progress-stats mono">
                  <Show when={hasBytes}>
                    {() => (
                      <span>
                        {() => {
                          const done = live().bytes_done ?? 0;
                          const total = live().bytes_total;
                          return typeof total === "number" && total > 0
                            ? `${fmtBytes(done)} / ${fmtBytes(total)}`
                            : fmtBytes(done);
                        }}
                      </span>
                    )}
                  </Show>
                  <div class="row" style="gap: 10px">
                    <Show when={hasSpeed}>
                      {() => <span>{() => fmtSpeed(live().speed_bps ?? 0)}</span>}
                    </Show>
                    <Show when={hasEta}>
                      {() => <span>{() => `${fmtEta(live().eta_secs ?? 0)} left`}</span>}
                    </Show>
                  </div>
                </div>
              )}
            </Show>
          </div>
        )}
      </Show>

      <Show when={() => isExpanded() && hasLogs()}>
        {() => (
          <pre class="log-viewer mono" style="margin-top: 10px; max-height: 200px">
            {() => live().lines.join("\n")}
          </pre>
        )}
      </Show>
    </div>
  );
}

export function TaskDrawer() {
  const expandedId = signal<string | null>(null);

  return (
    <Show when={taskDrawerOpen}>
      {() => (
        <div
          class="drawer-backdrop"
          onClick={(e: MouseEvent) => {
            if (e.target === e.currentTarget) taskDrawerOpen.set(false);
          }}
        >
          <aside class="drawer" role="dialog" aria-label="Live Activity and Tasks">
            <div class="drawer-header">
              <div class="row" style="gap: 8px">
                <Activity size={16} />
                <span class="panel-title">Activity &amp; Tasks</span>
                <Show when={() => runningTasksCount() > 0}>
                  {() => (
                    <span class="badge badge-accent mono">
                      {() => `${runningTasksCount()} live`}
                    </span>
                  )}
                </Show>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                aria-label="Close activity drawer"
                onClick={() => taskDrawerOpen.set(false)}
              >
                <X size={15} />
              </button>
            </div>

            <div class="drawer-body">
              <For<TaskRecord>
                each={tasks}
                by={(t) => t.id}
                fallback={
                  <div class="empty">No daemon activity recorded yet.</div>
                }
              >
                {(t) => <TaskCard initial={t} expandedId={expandedId} />}
              </For>
            </div>
          </aside>
        </div>
      )}
    </Show>
  );
}

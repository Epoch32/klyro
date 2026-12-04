import { For, Show, signal } from "@epoch32/visage";
import { Activity, CheckCircle2, Loader2, X, XCircle } from "lucide-react";
import type { TaskRecord } from "../api";
import { fmtAgo, runningTasksCount, taskDrawerOpen, tasks } from "../store";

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
                    <span class="badge badge-accent mono">{() => `${runningTasksCount()} live`}</span>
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
                {(t) => (
                  <div
                    class="task-card"
                    onClick={() =>
                      expandedId.set(expandedId() === t.id ? null : t.id)
                    }
                  >
                    <div class="task-row">
                      <div class="row" style="gap: 8px; min-width: 0">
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
                            <Loader2 size={14} class="spin" />
                          ) : t.status === "succeeded" ? (
                            <CheckCircle2 size={14} />
                          ) : (
                            <XCircle size={14} />
                          )}
                        </span>
                        <div style="min-width: 0">
                          <div class="task-title">{t.title}</div>
                          <div class="panel-sub mono">{t.summary}</div>
                        </div>
                      </div>
                      <span class="panel-sub mono" style="flex-shrink: 0">
                        {fmtAgo(t.started_at_ms)}
                      </span>
                    </div>

                    {t.status === "running" && typeof t.progress_pct === "number" ? (
                      <div class="meter" style="margin-top: 8px">
                        <div
                          class="meter-fill accent"
                          style={`width: ${Math.max(6, Math.min(100, t.progress_pct))}%`}
                        />
                      </div>
                    ) : null}

                    <Show when={() => expandedId() === t.id && t.lines.length > 0}>
                      {() => (
                        <pre class="log-viewer mono" style="margin-top: 10px; max-height: 180px">
                          {t.lines.join("\n")}
                        </pre>
                      )}
                    </Show>
                  </div>
                )}
              </For>
            </div>
          </aside>
        </div>
      )}
    </Show>
  );
}

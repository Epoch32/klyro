import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { DropdownMenu, toast } from "@epoch32/visage/ui";
import {
  FileText,
  Loader2,
  MoreHorizontal,
  Play,
  RefreshCw,
  RotateCw,
  Square
} from "lucide-react";
import { api, type SystemdUnitInfo } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { hostRev, isAdmin } from "../../store";

function unitBadge(u: SystemdUnitInfo): { cls: string; dot: string } {
  if (u.active_state === "active") return { cls: "badge badge-sage", dot: "dot dot-sage" };
  if (u.active_state === "failed") return { cls: "badge badge-rose", dot: "dot dot-rose" };
  if (u.active_state === "activating" || u.active_state === "reloading") {
    return { cls: "badge badge-peach", dot: "dot dot-peach" };
  }
  return { cls: "badge badge-muted", dot: "dot dot-dim" };
}

export function NodeServicesTab() {
  const services = signal<SystemdUnitInfo[]>([]);
  const loading = signal(true);
  const query = signal("");
  const filter = signal<"all" | "active" | "failed" | "inactive" | "enabled">("all");
  const busyUnit = signal<string | null>(null);

  // Journald log viewer modal
  const logUnit = signal<string | null>(null);
  const logText = signal("");
  const logLoading = signal(false);

  async function refresh() {
    loading.set(true);
    try {
      const res = await api.listSystemd();
      services.set(res.services);
    } catch (err: any) {
      toast.error(err?.message || "Failed to list systemd services");
    } finally {
      loading.set(false);
    }
  }

  async function openLogs(unit: string) {
    logUnit.set(unit);
    logText.set("");
    logLoading.set(true);
    try {
      const res = await api.systemdLogs(unit, 200);
      logText.set(res.logs || "No journal entries recorded for this unit.");
    } catch (err: any) {
      logText.set(err?.message || "Failed to read journalctl logs.");
    } finally {
      logLoading.set(false);
    }
  }

  async function runAction(
    unit: string,
    action: "start" | "stop" | "restart" | "reload" | "enable" | "disable"
  ) {
    if (action === "stop" || action === "disable") {
      const ok = await askConfirm({
        title: `${action === "stop" ? "Stop" : "Disable"} ${unit}?`,
        description:
          action === "stop"
            ? `Stops the '${unit}' systemd service on this host immediately.`
            : `Prevents '${unit}' from starting automatically on boot.`,
        confirmLabel: action === "stop" ? "Stop Service" : "Disable Service",
        danger: true
      });
      if (!ok) return;
    }
    busyUnit.set(unit);
    try {
      const res = await api.controlSystemd(unit, action);
      toast.success(res.message);
      await refresh();
      setTimeout(() => void refresh(), 1200);
    } catch (err: any) {
      toast.error(err?.message || `Failed to ${action} ${unit}`);
    } finally {
      busyUnit.set(null);
    }
  }

  const filtered = computed<SystemdUnitInfo[]>(() => {
    const f = filter();
    const q = query().trim().toLowerCase();
    return services().filter((s) => {
      if (f === "active" && s.active_state !== "active") return false;
      if (f === "failed" && s.active_state !== "failed") return false;
      if (f === "inactive" && s.active_state === "active") return false;
      if (f === "enabled" && s.enabled_state !== "enabled") return false;
      if (!q) return true;
      return (
        s.unit.toLowerCase().includes(q) || s.description.toLowerCase().includes(q)
      );
    });
  });

  const activeCount = computed(
    () => services().filter((s) => s.active_state === "active").length
  );
  const failedCount = computed(
    () => services().filter((s) => s.active_state === "failed").length
  );

  void refresh();
  let lastHostRev = hostRev();
  effect(() => {
    const rev = hostRev();
    if (rev !== lastHostRev) {
      lastHostRev = rev;
      void refresh();
    }
  });

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="table-shell">
        <div class="table-bar">
          <input
            class="input"
            style="max-width: 300px"
            placeholder="Filter systemd services by unit or description…"
            value={query}
            onInput={(e: Event) => query.set((e.target as HTMLInputElement).value)}
          />
          <div class="row" style="gap: 8px">
            <div class="pills">
              <button
                type="button"
                class={() => (filter() === "all" ? "pill active" : "pill")}
                onClick={() => filter.set("all")}
              >
                {() => `All (${services().length})`}
              </button>
              <button
                type="button"
                class={() => (filter() === "active" ? "pill active" : "pill")}
                onClick={() => filter.set("active")}
              >
                {() => `Running (${activeCount()})`}
              </button>
              <button
                type="button"
                class={() => (filter() === "failed" ? "pill active" : "pill")}
                onClick={() => filter.set("failed")}
              >
                {() => `Failed (${failedCount()})`}
              </button>
              <button
                type="button"
                class={() => (filter() === "inactive" ? "pill active" : "pill")}
                onClick={() => filter.set("inactive")}
              >
                Inactive
              </button>
              <button
                type="button"
                class={() => (filter() === "enabled" ? "pill active" : "pill")}
                onClick={() => filter.set("enabled")}
              >
                Enabled
              </button>
            </div>
            <button
              type="button"
              class="btn btn-sm"
              disabled={loading}
              onClick={() => void refresh()}
            >
              <RefreshCw size={13} />
              <span>Refresh</span>
            </button>
          </div>
        </div>

        <table>
          <thead>
            <tr>
              <th>Service Unit</th>
              <th>State</th>
              <th>Sub-State</th>
              <th>Boot</th>
              <th>Description</th>
              <th style="width: 150px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<SystemdUnitInfo>
              each={filtered}
              by={(u) => `${u.unit}:${u.active_state}:${u.sub_state}:${u.enabled_state}`}
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">
                      {() =>
                        loading()
                          ? "Loading systemd units…"
                          : "No systemd services match this filter."
                      }
                    </div>
                  </td>
                </tr>
              }
            >
              {(u) => {
                const b = unitBadge(u);
                const isRunning = u.active_state === "active";
                const isEnabled = u.enabled_state === "enabled";
                return (
                  <tr>
                    <td class="mono" style="font-weight: 700">
                      {u.unit}
                    </td>
                    <td>
                      <span class={b.cls}>
                        <span class={b.dot} />
                        <span>{u.active_state}</span>
                      </span>
                    </td>
                    <td class="mono panel-sub">{u.sub_state}</td>
                    <td>
                      <span
                        class={
                          isEnabled
                            ? "badge badge-accent"
                            : u.enabled_state === "masked"
                              ? "badge badge-rose"
                              : "badge badge-muted"
                        }
                      >
                        {u.enabled_state}
                      </span>
                    </td>
                    <td class="panel-sub">{u.description || "—"}</td>
                    <td>
                      <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                        <Show when={isAdmin}>
                          {() => (
                            <button
                              type="button"
                              class="btn btn-ghost btn-icon"
                              disabled={() => busyUnit() === u.unit}
                              title={isRunning ? `Stop ${u.unit}` : `Start ${u.unit}`}
                              onClick={() =>
                                void runAction(u.unit, isRunning ? "stop" : "start")
                              }
                            >
                              {() =>
                                busyUnit() === u.unit ? (
                                  <Loader2 size={13} class="spin" />
                                ) : isRunning ? (
                                  <Square size={12} color="#e8c49e" />
                                ) : (
                                  <Play size={12} color="#9ed1b2" />
                                )
                              }
                            </button>
                          )}
                        </Show>
                        <Show when={isAdmin}>
                          {() => (
                            <button
                              type="button"
                              class="btn btn-ghost btn-icon"
                              disabled={() => busyUnit() === u.unit}
                              title={`Restart ${u.unit}`}
                              onClick={() => void runAction(u.unit, "restart")}
                            >
                              <RotateCw size={13} />
                            </button>
                          )}
                        </Show>
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          title={`View journald logs for ${u.unit}`}
                          onClick={() => void openLogs(u.unit)}
                        >
                          <FileText size={13} />
                        </button>
                        <Show when={isAdmin}>
                          {() => (
                            <DropdownMenu
                              contentClass="v-menu-content"
                              itemClass="v-menu-item"
                              trigger={
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-icon"
                                  aria-label="More service actions"
                                >
                                  <MoreHorizontal size={14} />
                                </button>
                              }
                              items={[
                                {
                                  label: "Reload config",
                                  onSelect: () => void runAction(u.unit, "reload")
                                },
                                {
                                  label: isEnabled ? "Disable at boot" : "Enable at boot",
                                  onSelect: () =>
                                    void runAction(u.unit, isEnabled ? "disable" : "enable")
                                }
                              ]}
                            />
                          )}
                        </Show>
                      </div>
                    </td>
                  </tr>
                );
              }}
            </For>
          </tbody>
        </table>
      </section>

      <Modal
        open={() => logUnit() !== null}
        onOpenChange={(v) => {
          if (!v) logUnit.set(null);
        }}
        size="wide"
      >
        {() => (
          <div class="dialog-form">
            <div class="dialog-head">
              <h2 class="panel-title mono">{() => logUnit() ?? "Service Logs"}</h2>
              <div class="row" style="gap: 6px">
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={logLoading}
                  onClick={() => {
                    const u = logUnit();
                    if (u) void openLogs(u);
                  }}
                >
                  <RefreshCw size={12} />
                  <span>Refresh</span>
                </button>
                <button
                  type="button"
                  class="btn btn-ghost btn-sm"
                  onClick={() => logUnit.set(null)}
                >
                  ✕
                </button>
              </div>
            </div>
            <pre class="log-viewer mono" style="max-height: 420px">
              {() => (logLoading() ? "Loading journalctl output…" : logText())}
            </pre>
          </div>
        )}
      </Modal>
    </div>
  );
}

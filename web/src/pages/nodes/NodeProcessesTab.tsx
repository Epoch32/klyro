import { computed, effect, For, onCleanup, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { RefreshCw, Square, Trash2 } from "lucide-react";
import { api, type HostProcessInfo } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { fmtMem, isAdmin } from "../../store";
import { subscribeTelemetryChannel } from "../../telemetryWs";

export function NodeProcessesTab() {
  const processes = signal<HostProcessInfo[]>([]);
  const loading = signal(true);
  const query = signal("");
  const autoRefresh = signal(true);

  async function refresh() {
    loading.set(true);
    try {
      const res = await api.listProcesses();
      processes.set(res.processes);
    } catch (err: any) {
      toast.error(err?.message || "Failed to list host processes");
    } finally {
      loading.set(false);
    }
  }

  async function sendSignal(p: HostProcessInfo, sig: "TERM" | "KILL") {
    const ok = await askConfirm({
      title: `Send SIG${sig} to ${p.name} (PID ${p.pid})?`,
      description:
        sig === "KILL"
          ? "Immediately terminates the process without allowing cleanup."
          : "Requests the process to terminate gracefully.",
      confirmLabel: sig === "KILL" ? "Force Kill" : "Terminate",
      danger: true
    });
    if (!ok) return;
    try {
      const res = await api.signalProcess(p.pid, sig);
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || `Failed to signal PID ${p.pid}`);
    }
  }

  const filtered = computed<HostProcessInfo[]>(() => {
    const q = query().trim().toLowerCase();
    return processes().filter((p) => {
      if (!q) return true;
      return (
        String(p.pid).includes(q) ||
        p.name.toLowerCase().includes(q) ||
        p.user.toLowerCase().includes(q) ||
        p.command.toLowerCase().includes(q)
      );
    });
  });

  let unsub: (() => void) | null = null;
  effect(() => {
    const live = autoRefresh();
    if (unsub) {
      unsub();
      unsub = null;
    }
    if (live) {
      unsub = subscribeTelemetryChannel<{ processes: HostProcessInfo[] }>("processes", (res) => {
        processes.set(res?.processes ?? []);
        loading.set(false);
      });
    }
  });
  onCleanup(() => {
    if (unsub) unsub();
  });

  return (
    <section class="table-shell">
      <div class="table-bar">
        <input
          class="input"
          style="max-width: 300px"
          placeholder="Filter by PID, process, user, or command…"
          value={query}
          onInput={(e: Event) => query.set((e.target as HTMLInputElement).value)}
        />
        <div class="row" style="gap: 8px">
          <button
            type="button"
            class={() => (autoRefresh() ? "pill active" : "pill")}
            onClick={() => autoRefresh.update((v) => !v)}
          >
            {() => (autoRefresh() ? "Live (5s)" : "Paused")}
          </button>
          <button
            type="button"
            class="btn btn-sm"
            disabled={loading}
            onClick={() => void refresh()}
          >
            <RefreshCw size={12} />
            <span>Refresh</span>
          </button>
        </div>
      </div>

      <table>
        <thead>
          <tr>
            <th>PID</th>
            <th>Process</th>
            <th>User</th>
            <th>CPU</th>
            <th>Memory</th>
            <th>Elapsed</th>
            <th>Command</th>
            <th style="width: 96px; text-align: right">Actions</th>
          </tr>
        </thead>
        <tbody>
          <For<HostProcessInfo>
            each={filtered}
            by={(p) => `${p.pid}:${p.name}:${p.user}:${p.cpu_pct}:${p.rss_bytes}:${p.elapsed}:${p.command}`}
            fallback={
              <tr>
                <td colSpan={8}>
                  <div class="empty">
                    {() => (loading() ? "Loading processes…" : "No matching processes.")}
                  </div>
                </td>
              </tr>
            }
          >
            {(p) => (
              <tr>
                <td class="mono">{p.pid}</td>
                <td class="mono" style="font-weight: 700">
                  {p.name}
                </td>
                <td class="mono panel-sub">{p.user}</td>
                <td class="mono">{`${p.cpu_pct.toFixed(1)}%`}</td>
                <td class="mono">{fmtMem(p.rss_bytes)}</td>
                <td class="mono panel-sub">{p.elapsed}</td>
                <td class="mono panel-sub truncate" style="max-width: 280px" title={p.command}>
                  {p.command || p.name}
                </td>
                <td>
                  <Show when={() => isAdmin() && p.pid > 1}>
                    {() => (
                      <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          title={`Terminate PID ${p.pid} (SIGTERM)`}
                          onClick={() => void sendSignal(p, "TERM")}
                        >
                          <Square size={12} color="#e8c49e" />
                        </button>
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          style="color: var(--rose)"
                          title={`Force Kill PID ${p.pid} (SIGKILL)`}
                          onClick={() => void sendSignal(p, "KILL")}
                        >
                          <Trash2 size={12} />
                        </button>
                      </div>
                    )}
                  </Show>
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </section>
  );
}

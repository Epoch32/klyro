import { For, onCleanup, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Play, RefreshCw, Square } from "lucide-react";
import { api, type JournalEntry } from "../../api";

function priorityBadge(p: number): { label: string; cls: string } {
  if (p <= 2) return { label: "CRIT", cls: "badge badge-rose" };
  if (p === 3) return { label: "ERR", cls: "badge badge-rose" };
  if (p === 4) return { label: "WARN", cls: "badge badge-peach" };
  if (p === 5) return { label: "NOTICE", cls: "badge badge-accent" };
  if (p === 6) return { label: "INFO", cls: "badge badge-muted" };
  return { label: "DEBUG", cls: "badge badge-muted" };
}

function fmtLogTime(ms: number): string {
  if (!ms) return "—";
  const d = new Date(ms);
  return d.toLocaleTimeString([], {
    hour12: false,
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit"
  });
}

export function NodeLogsTab() {
  const entries = signal<JournalEntry[]>([]);
  const loading = signal(true);
  const boot = signal<"current" | "previous" | "all">("current");
  const priority = signal<string>("");
  const unit = signal("");
  const search = signal("");
  const live = signal(false);

  let es: EventSource | null = null;

  function stopStream() {
    if (es) {
      es.close();
      es = null;
    }
    live.set(false);
  }

  async function fetchLogs() {
    stopStream();
    loading.set(true);
    try {
      const pVal = priority() === "" ? null : Number(priority());
      const res = await api.hostLogs({
        boot: boot(),
        priority: pVal,
        unit: unit().trim() || undefined,
        search: search().trim() || undefined,
        lines: 250
      });
      entries.set(res.entries.reverse());
    } catch (err: any) {
      toast.error(err?.message || "Failed to query journald logs");
    } finally {
      loading.set(false);
    }
  }

  function toggleLive() {
    if (live()) {
      stopStream();
      return;
    }
    stopStream();
    const qs = new URLSearchParams();
    if (priority() !== "") qs.set("priority", priority());
    if (unit().trim()) qs.set("unit", unit().trim());
    if (search().trim()) qs.set("search", search().trim());
    qs.set("lines", "60");

    entries.set([]);
    live.set(true);
    const stream = new EventSource(`/v1/host/logs/stream?${qs.toString()}`);
    es = stream;
    stream.addEventListener("entry", (ev: MessageEvent) => {
      try {
        const item: JournalEntry = JSON.parse(ev.data);
        entries.update((prev) => [item, ...prev].slice(0, 400));
      } catch {
        // ignore malformed frame
      }
    });
    stream.onerror = () => {
      stopStream();
    };
  }

  void fetchLogs();
  onCleanup(() => stopStream());

  return (
    <section class="table-shell">
      <div class="table-bar" style="gap: 8px; flex-wrap: wrap">
        <div class="row" style="gap: 8px; flex-wrap: wrap">
          <select
            class="input"
            style="width: 140px"
            value={boot}
            onChange={(e: Event) => {
              boot.set((e.target as HTMLSelectElement).value as "current" | "previous" | "all");
              void fetchLogs();
            }}
          >
            <option value="current">Current Boot</option>
            <option value="previous">Previous Boot</option>
            <option value="all">All Boots</option>
          </select>

          <select
            class="input"
            style="width: 155px"
            value={priority}
            onChange={(e: Event) => {
              priority.set((e.target as HTMLSelectElement).value);
              void fetchLogs();
            }}
          >
            <option value="">All Severities</option>
            <option value="3">Errors &amp; Critical</option>
            <option value="4">Warnings &amp; Above</option>
            <option value="5">Notice &amp; Above</option>
            <option value="6">Info &amp; Above</option>
          </select>

          <input
            class="input mono"
            style="width: 170px"
            placeholder="Unit (e.g. klyrod)"
            value={unit}
            onInput={(e: Event) => unit.set((e.target as HTMLInputElement).value)}
            onKeyDown={(e: KeyboardEvent) => {
              if (e.key === "Enter") void fetchLogs();
            }}
          />

          <input
            class="input"
            style="width: 210px"
            placeholder="Search message text…"
            value={search}
            onInput={(e: Event) => search.set((e.target as HTMLInputElement).value)}
            onKeyDown={(e: KeyboardEvent) => {
              if (e.key === "Enter") void fetchLogs();
            }}
          />
        </div>

        <div class="row" style="gap: 6px">
          <button
            type="button"
            class={() => (live() ? "btn btn-primary btn-sm" : "btn btn-sm")}
            onClick={toggleLive}
          >
            {() => (live() ? <Square size={12} /> : <Play size={12} />)}
            <span>{() => (live() ? "Stop Stream" : "Live Stream")}</span>
          </button>
          <button
            type="button"
            class="btn btn-sm"
            disabled={loading}
            onClick={() => void fetchLogs()}
          >
            <RefreshCw size={12} />
            <span>Query</span>
          </button>
        </div>
      </div>

      <table>
        <thead>
          <tr>
            <th style="width: 90px">Time</th>
            <th style="width: 84px">Level</th>
            <th style="width: 190px">Unit</th>
            <th>Message</th>
          </tr>
        </thead>
        <tbody>
          <For<JournalEntry>
            each={entries}
            by={(e) => `${e.ts_ms}:${e.pid}:${e.unit}:${e.message.slice(0, 32)}`}
            fallback={
              <tr>
                <td colSpan={4}>
                  <div class="empty">
                    {() =>
                      loading()
                        ? "Querying host journald logs…"
                        : live()
                          ? "Listening for live journald entries…"
                          : "No log entries matched your filters."
                    }
                  </div>
                </td>
              </tr>
            }
          >
            {(e) => {
              const b = priorityBadge(e.priority);
              return (
                <tr>
                  <td class="mono panel-sub" style="white-space: nowrap">
                    {fmtLogTime(e.ts_ms)}
                  </td>
                  <td>
                    <span class={b.cls}>{b.label}</span>
                  </td>
                  <td class="mono" style="white-space: nowrap">
                    {e.unit}
                  </td>
                  <td class="mono" style="word-break: break-word; font-size: 12px">
                    {e.message}
                  </td>
                </tr>
              );
            }}
          </For>
        </tbody>
      </table>
    </section>
  );
}

import { computed, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  Check,
  Clock,
  Code2,
  Copy,
  Download,
  Play,
  Table2,
  Trash2
} from "lucide-react";
import { databasesApi, type DbInstanceView, type DbQueryResult } from "../../api/databases";
import { canOperate } from "../../store";
import { downloadBlob, fmtAgo } from "../../utils/format";
import {
  parseQueryTable,
  snippetsForEngine,
  tableToCsv,
  type HistoryEntry
} from "./queryHelpers";

interface Props {
  db: WritableSignal<DbInstanceView | null>;
}

const MAX_HISTORY = 15;

export function DatabaseQueryTab(props: Props) {
  const query = signal("");
  const running = signal(false);
  const result = signal<DbQueryResult | null>(null);
  const viewMode = signal<"table" | "raw">("table");
  const history = signal<HistoryEntry[]>([]);
  const showHistory = signal(false);
  const copied = signal(false);

  const snippets = computed(() => snippetsForEngine(props.db()?.engine));
  const parsedTable = computed(() => {
    const r = result();
    if (!r || !r.ok || !r.output) return null;
    return parseQueryTable(r.output, props.db()?.engine);
  });
  const lineNumbers = computed(() => {
    const count = Math.max(6, (query() || "").split("\n").length);
    return Array.from({ length: count }, (_, i) => String(i + 1));
  });

  async function runQuery(overrideSql?: string) {
    const cur = props.db();
    if (!cur) return;
    const text = (overrideSql ?? query()).trim();
    if (!text) {
      toast.error("Enter a query or command");
      return;
    }
    if (overrideSql !== undefined) query.set(overrideSql);
    running.set(true);
    try {
      const res = await databasesApi.query(cur.id, text);
      result.set(res);
      viewMode.set(res.ok && parseQueryTable(res.output, cur.engine) ? "table" : "raw");
      history.update((list) =>
        [
          {
            id: `${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
            sql: text,
            ok: res.ok,
            duration_ms: res.duration_ms,
            at: Date.now()
          },
          ...list.filter((h) => h.sql !== text)
        ].slice(0, MAX_HISTORY)
      );
    } catch (err: unknown) {
      toast.error(err instanceof Error ? err.message : "Query failed");
    } finally {
      running.set(false);
    }
  }

  async function copyOutput() {
    const r = result();
    if (!r) return;
    try {
      await navigator.clipboard.writeText(r.output || r.error || "");
      copied.set(true);
      setTimeout(() => copied.set(false), 1500);
    } catch {
      toast.error("Clipboard write failed");
    }
  }

  function exportResult() {
    const r = result();
    const cur = props.db();
    if (!r || !cur) return;
    const tbl = parsedTable();
    if (tbl && viewMode() === "table") {
      downloadBlob(`${cur.name}-query.csv`, tableToCsv(tbl), "text/csv");
    } else {
      downloadBlob(`${cur.name}-query.txt`, r.output || r.error || "", "text/plain");
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 14px">
      <section class="panel" style="padding: 0; overflow: hidden; gap: 0">
        {/* Toolbar */}
        <div
          class="row"
          style="justify-content: space-between; flex-wrap: wrap; gap: 8px; padding: 12px 14px; border-bottom: 1px solid var(--border); background: var(--surface-alt, rgba(255,255,255,0.02))"
        >
          <div class="row" style="gap: 8px; flex-wrap: wrap">
            <span class="panel-title" style="font-size: 14px">Query Console</span>
            <span class="badge badge-muted mono" style="font-size: 11px">
              {() => props.db()?.engine ?? "sql"}
            </span>
            <span class="panel-sub" style="font-size: 12px">Ctrl+Enter to run · 15s timeout</span>
          </div>
          <div class="row" style="gap: 6px; flex-wrap: wrap">
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => showHistory.update((v) => !v)}
            >
              <Clock size={12} />
              <span>{() => `History (${history().length})`}</span>
            </button>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              disabled={() => !query()}
              onClick={() => {
                query.set("");
                result.set(null);
              }}
            >
              <Trash2 size={12} />
              <span>Clear</span>
            </button>
            <Show when={canOperate}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  disabled={running}
                  onClick={() => void runQuery()}
                >
                  <Play size={12} />
                  <span>{() => (running() ? "Running…" : "Run Query")}</span>
                </button>
              )}
            </Show>
          </div>
        </div>

        {/* Quick snippets strip */}
        <div
          class="row"
          style="gap: 6px; flex-wrap: wrap; padding: 8px 14px; border-bottom: 1px solid var(--border); background: rgba(0,0,0,0.12)"
        >
          <span class="panel-sub" style="font-size: 11px; margin-right: 2px">Snippets:</span>
          <For<{ label: string; sql: string }> each={snippets} by={(s) => s.label}>
            {(s) => (
              <button
                type="button"
                class="btn btn-ghost btn-sm mono"
                style="font-size: 11px; padding: 3px 8px; height: auto"
                onClick={() => void runQuery(s.sql)}
                title={s.sql}
              >
                {s.label}
              </button>
            )}
          </For>
        </div>

        {/* Editor with line-number gutter */}
        <div style="display: grid; grid-template-columns: 42px 1fr; background: var(--bg)">
          <div
            class="mono"
            style="padding: 12px 8px 12px 0; text-align: right; font-size: 12px; line-height: 1.6; color: var(--muted, #6f7080); user-select: none; border-right: 1px solid var(--border)"
          >
            <For<string> each={lineNumbers} by={(n) => n}>
              {(n) => <div>{n}</div>}
            </For>
          </div>
          <textarea
            class="mono"
            rows={7}
            spellcheck={false}
            style="width: 100%; border: none; outline: none; resize: vertical; background: transparent; color: var(--text); padding: 12px 14px; font-size: 13px; line-height: 1.6; min-height: 150px"
            placeholder={() => snippets()[0]?.sql ?? "SELECT version();"}
            value={query}
            onInput={(e: Event) => query.set((e.target as HTMLTextAreaElement).value)}
            onKeyDown={(e: KeyboardEvent) => {
              if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                e.preventDefault();
                void runQuery();
              } else if (e.key === "Tab") {
                e.preventDefault();
                const el = e.target as HTMLTextAreaElement;
                const start = el.selectionStart;
                const end = el.selectionEnd;
                const val = el.value;
                const next = val.slice(0, start) + "  " + val.slice(end);
                query.set(next);
                queueMicrotask(() => {
                  el.selectionStart = el.selectionEnd = start + 2;
                });
              }
            }}
          />
        </div>
      </section>

      {/* Collapsible history */}
      <Show when={() => showHistory() && history().length > 0}>
        {() => (
          <section class="panel" style="gap: 8px; padding: 12px 14px">
            <div class="field-label">Recent Queries</div>
            <div style="display: flex; flex-direction: column; gap: 4px; max-height: 200px; overflow: auto">
              <For<HistoryEntry> each={history} by={(h) => h.id}>
                {(h) => (
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    style="justify-content: space-between; width: 100%; text-align: left; gap: 10px"
                    onClick={() => query.set(h.sql)}
                  >
                    <span class="row" style="gap: 8px; min-width: 0; overflow: hidden">
                      <span class={h.ok ? "dot dot-sage" : "dot dot-rose"} />
                      <span class="mono" style="white-space: nowrap; overflow: hidden; text-overflow: ellipsis; font-size: 12px">
                        {h.sql.replace(/\s+/g, " ")}
                      </span>
                    </span>
                    <span class="panel-sub mono" style="font-size: 11px; flex-shrink: 0">
                      {`${h.duration_ms}ms · ${fmtAgo(h.at)}`}
                    </span>
                  </button>
                )}
              </For>
            </div>
          </section>
        )}
      </Show>

      {/* Structured Results Pane */}
      <Show when={() => result() !== null}>
        {() => (
          <section class="panel" style="padding: 0; overflow: hidden; gap: 0">
            <div
              class="row"
              style="justify-content: space-between; flex-wrap: wrap; gap: 8px; padding: 10px 14px; border-bottom: 1px solid var(--border); background: var(--surface-alt, rgba(255,255,255,0.02))"
            >
              <div class="row" style="gap: 8px">
                <span class={() => (result()?.ok ? "badge badge-sage" : "badge badge-rose")}>
                  {() => (result()?.ok ? "OK" : "Error")}
                </span>
                <span class="panel-sub mono" style="font-size: 12px">
                  {() => `${result()?.duration_ms ?? 0} ms`}
                </span>
                <Show when={() => parsedTable() !== null}>
                  {() => (
                    <span class="badge badge-muted mono" style="font-size: 11px">
                      {() => `${parsedTable()!.rows.length} row${parsedTable()!.rows.length === 1 ? "" : "s"}`}
                    </span>
                  )}
                </Show>
              </div>
              <div class="row" style="gap: 4px">
                <Show when={() => parsedTable() !== null}>
                  {() => (
                    <>
                      <button
                        type="button"
                        class={() => (viewMode() === "table" ? "btn btn-sm btn-primary" : "btn btn-sm btn-ghost")}
                        onClick={() => viewMode.set("table")}
                      >
                        <Table2 size={12} />
                        <span>Table</span>
                      </button>
                      <button
                        type="button"
                        class={() => (viewMode() === "raw" ? "btn btn-sm btn-primary" : "btn btn-sm btn-ghost")}
                        onClick={() => viewMode.set("raw")}
                      >
                        <Code2 size={12} />
                        <span>Raw</span>
                      </button>
                    </>
                  )}
                </Show>
                <button type="button" class="btn btn-ghost btn-sm" onClick={() => void copyOutput()}>
                  {() => (copied() ? <Check size={12} /> : <Copy size={12} />)}
                  <span>{() => (copied() ? "Copied" : "Copy")}</span>
                </button>
                <button type="button" class="btn btn-ghost btn-sm" onClick={exportResult}>
                  <Download size={12} />
                  <span>{() => (parsedTable() && viewMode() === "table" ? "CSV" : "Export")}</span>
                </button>
              </div>
            </div>

            <Show when={() => (result()?.error ?? "").length > 0}>
              {() => (
                <pre
                  class="mono"
                  style="margin: 0; padding: 14px; background: rgba(244, 114, 134, 0.06); color: var(--rose, #f87171); font-size: 12px; white-space: pre-wrap; overflow: auto; max-height: 260px"
                >
                  {() => result()?.error ?? ""}
                </pre>
              )}
            </Show>

            <Show when={() => viewMode() === "table" && parsedTable() !== null}>
              {() => (
                <div style="overflow: auto; max-height: 420px">
                  <table class="table" style="margin: 0; font-size: 12px">
                    <thead style="position: sticky; top: 0; background: var(--surface, #16161d); z-index: 1">
                      <tr>
                        <For<string> each={() => parsedTable()!.columns} by={(c) => c}>
                          {(col) => <th class="mono">{col}</th>}
                        </For>
                      </tr>
                    </thead>
                    <tbody>
                      <For<{ id: string; cells: { id: string; val: string }[] }>
                        each={() =>
                          parsedTable()!.rows.map((r, ri) => ({
                            id: `${ri}:${r.join("\u001f")}`,
                            cells: r.map((val, ci) => ({ id: `${ri}:${ci}`, val }))
                          }))
                        }
                        by={(r) => r.id}
                      >
                        {(row) => (
                          <tr>
                            <For<{ id: string; val: string }> each={() => row.cells} by={(c) => c.id}>
                              {(cell) => <td class="mono" style="white-space: nowrap">{cell.val}</td>}
                            </For>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              )}
            </Show>

            <Show when={() => (result()?.output ?? "").length > 0 && (viewMode() === "raw" || parsedTable() === null)}>
              {() => (
                <pre
                  class="mono"
                  style="margin: 0; padding: 14px; background: var(--bg); font-size: 12px; white-space: pre-wrap; overflow: auto; max-height: 420px"
                >
                  {() => result()?.output ?? ""}
                </pre>
              )}
            </Show>
          </section>
        )}
      </Show>
    </div>
  );
}

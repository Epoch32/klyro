import { Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Play } from "lucide-react";
import { databasesApi, type DbInstanceView, type DbQueryResult } from "../../api/databases";
import { canOperate } from "../../store";

interface Props {
  db: WritableSignal<DbInstanceView | null>;
}

function defaultPlaceholder(engine?: string): string {
  if (engine === "valkey") return "PING\nINFO server";
  if (engine === "mariadb") return "SHOW TABLES;";
  return "SELECT version(), current_database();";
}

export function DatabaseQueryTab(props: Props) {
  const query = signal("");
  const running = signal(false);
  const result = signal<DbQueryResult | null>(null);

  async function runQuery() {
    const cur = props.db();
    if (!cur) return;
    const text = query().trim();
    if (!text) {
      toast.error("Enter a query or command");
      return;
    }
    running.set(true);
    try {
      const res = await databasesApi.query(cur.id, text);
      result.set(res);
    } catch (err: any) {
      toast.error(err?.message || "Query failed");
    } finally {
      running.set(false);
    }
  }

  return (
    <section class="panel" style="gap: 12px">
      <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 8px">
        <div>
          <div class="panel-title">Query Console</div>
          <div class="panel-sub">
            Executes inside the database container with Vault-backed credentials (15s timeout, Ctrl+Enter to run).
          </div>
        </div>
        <Show when={canOperate}>
          {() => (
            <button
              type="button"
              class="btn btn-primary btn-sm"
              disabled={running}
              onClick={() => void runQuery()}
            >
              <Play size={12} /> {() => (running() ? "Running…" : "Run")}
            </button>
          )}
        </Show>
      </div>

      <textarea
        class="input mono"
        rows={6}
        style="width: 100%; resize: vertical; font-size: 13px"
        placeholder={() => defaultPlaceholder(props.db()?.engine)}
        value={query}
        onInput={(e) => query.set((e.currentTarget as HTMLTextAreaElement).value)}
        onKeyDown={(e) => {
          if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
            e.preventDefault();
            void runQuery();
          }
        }}
      />

      <Show when={result}>
        {(r: DbQueryResult) => (
          <div style="display: grid; gap: 6px">
            <div class="row" style="gap: 8px">
              <span class={r.ok ? "badge badge-sage" : "badge badge-rose"}>
                {r.ok ? "OK" : "Error"}
              </span>
              <span class="panel-sub mono">{r.duration_ms} ms</span>
            </div>
            <Show when={() => r.output.length > 0}>
              {() => (
                <pre
                  class="mono"
                  style="margin: 0; padding: 12px; border: 1px solid var(--border); border-radius: 8px; background: var(--bg); overflow: auto; max-height: 360px; font-size: 12px; white-space: pre-wrap"
                >
                  {r.output}
                </pre>
              )}
            </Show>
            <Show when={() => r.error.length > 0}>
              {() => (
                <pre
                  class="mono"
                  style="margin: 0; padding: 12px; border: 1px solid var(--rose); border-radius: 8px; background: var(--bg); overflow: auto; max-height: 240px; font-size: 12px; color: var(--rose); white-space: pre-wrap"
                >
                  {r.error}
                </pre>
              )}
            </Show>
          </div>
        )}
      </Show>
    </section>
  );
}

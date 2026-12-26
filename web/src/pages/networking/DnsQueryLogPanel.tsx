import { effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { RefreshCw } from "lucide-react";
import {
  dnsFilterApi,
  type DnsFilterConfig,
  type DnsQueryEntry,
  type DnsQueryLogSnapshot
} from "../../api/dnsFilter";
import { isAdmin, networkingRev } from "../../store";

/** Live DNS Query Log with quick allow/block actions, placed on the Diagnostics tab. */
export function DnsQueryLogPanel() {
  const cfg = signal<DnsFilterConfig | null>(null);
  const qlog = signal<DnsQueryLogSnapshot | null>(null);
  const search = signal("");
  const blockedOnly = signal(false);

  async function refreshQueries() {
    try {
      const [res, q] = await Promise.all([
        dnsFilterApi.get(),
        dnsFilterApi.queries(search().trim(), blockedOnly(), 100)
      ]);
      cfg.set(res.config);
      qlog.set(q);
    } catch {
      // ignore if DNS logging is not active yet
    }
  }

  async function toggleRule(kind: "allow" | "deny", domainRaw: string) {
    const cur = cfg();
    const dom = domainRaw.trim().toLowerCase();
    if (!cur || !dom) return;
    const allow = new Set(cur.allowlist);
    const deny = new Set(cur.denylist);
    if (kind === "allow") {
      deny.delete(dom);
      allow.add(dom);
    } else {
      allow.delete(dom);
      deny.add(dom);
    }
    try {
      const res = await dnsFilterApi.updateConfig({
        allowlist: Array.from(allow),
        denylist: Array.from(deny)
      });
      cfg.set(res.config);
      toast.success(kind === "allow" ? `Allowed ${dom}` : `Blocked ${dom}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update DNS rule");
    }
  }

  void refreshQueries();
  let lastRev = networkingRev();
  effect(() => {
    const rev = networkingRev();
    if (rev !== lastRev) {
      lastRev = rev;
      void refreshQueries();
    }
  });

  return (
    <section class="table-shell">
      <div class="table-bar" style="flex-wrap: wrap; gap: 10px">
        <div class="row" style="gap: 8px; flex-wrap: wrap">
          <span class="panel-title">DNS Query Log</span>
          <input
            class="input mono"
            style="max-width: 240px"
            placeholder="Filter domain or client IP…"
            value={search}
            onInput={(e: Event) => {
              search.set((e.target as HTMLInputElement).value);
              void refreshQueries();
            }}
          />
        </div>
        <div class="row" style="gap: 6px">
          <button
            type="button"
            class={() => (blockedOnly() ? "pill active" : "pill")}
            onClick={() => {
              blockedOnly.set(!blockedOnly());
              void refreshQueries();
            }}
          >
            Blocked Only
          </button>
          <button type="button" class="btn btn-sm" onClick={() => void refreshQueries()}>
            <RefreshCw size={12} />
            <span>Refresh</span>
          </button>
        </div>
      </div>

      <table>
        <thead>
          <tr>
            <th>Time</th>
            <th>Client</th>
            <th>Type</th>
            <th>Domain</th>
            <th>Status</th>
            <th style="width: 100px; text-align: right">Rule</th>
          </tr>
        </thead>
        <tbody>
          <For<DnsQueryEntry>
            each={() => qlog()?.entries ?? []}
            by={(e) => `${e.ts}:${e.client_ip}:${e.qtype}:${e.domain}:${e.action}:${isAdmin()}`}
            fallback={
              <tr>
                <td colSpan={6}>
                  <div class="empty">No DNS queries logged yet.</div>
                </td>
              </tr>
            }
          >
            {(e) => (
              <tr>
                <td class="mono panel-sub">{e.ts}</td>
                <td class="mono">{e.client_ip}</td>
                <td class="mono">{e.qtype}</td>
                <td class="mono" style="font-weight: 600">
                  {e.domain}
                </td>
                <td>
                  <span
                    class={
                      e.action === "blocked"
                        ? "badge badge-rose"
                        : e.action === "cached"
                          ? "badge badge-accent"
                          : "badge badge-sage"
                    }
                  >
                    {e.action}
                  </span>
                </td>
                <td style="text-align: right">
                  <Show when={isAdmin}>
                    {() => (
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        onClick={() =>
                          void toggleRule(e.action === "blocked" ? "allow" : "deny", e.domain)
                        }
                      >
                        {e.action === "blocked" ? "Allow" : "Block"}
                      </button>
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

import { effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Ban, Check, Plus, RefreshCw, Shield, Trash2 } from "lucide-react";
import {
  type BlocklistSourceInfo,
  dnsFilterApi,
  type DnsFilterConfig,
  type DnsQueryEntry,
  type DnsQueryLogSnapshot
} from "../../apiDnsFilter";
import { Modal } from "../../components/Modal";
import { fmtAgo, isAdmin, networkingRev } from "../../store";

export function DnsAdBlockSection() {
  const cfg = signal<DnsFilterConfig | null>(null);
  const qlog = signal<DnsQueryLogSnapshot | null>(null);
  const syncBusy = signal(false);
  const search = signal("");
  const blockedOnly = signal(false);

  const addListOpen = signal(false);
  const listName = signal("");
  const listUrl = signal("");
  const customDomain = signal("");

  async function refresh() {
    try {
      const [res, q] = await Promise.all([
        dnsFilterApi.get(),
        dnsFilterApi.queries(search().trim(), blockedOnly(), 100)
      ]);
      cfg.set(res.config);
      qlog.set(q);
    } catch {
      // ignore
    }
  }

  async function refreshQueries() {
    try {
      qlog.set(await dnsFilterApi.queries(search().trim(), blockedOnly(), 100));
    } catch {
      // ignore
    }
  }

  void refresh();
  let lastRev = networkingRev();
  effect(() => {
    const rev = networkingRev();
    if (rev !== lastRev) {
      lastRev = rev;
      void refresh();
    }
  });

  async function toggleEnabled() {
    const cur = cfg();
    if (!cur) return;
    try {
      const res = await dnsFilterApi.updateConfig({ enabled: !cur.enabled });
      cfg.set(res.config);
      toast.success(res.config.enabled ? "DNS Ad-Blocker enabled" : "DNS Ad-Blocker paused");
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle DNS Ad-Blocker");
    }
  }

  async function toggleList(item: BlocklistSourceInfo) {
    try {
      const res = await dnsFilterApi.upsertList({
        id: item.id,
        name: item.name,
        url: item.url,
        enabled: !item.enabled
      });
      cfg.set(res.config);
      toast.success(`${!item.enabled ? "Enabled" : "Disabled"} ${item.name}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update blocklist");
    }
  }

  async function handleAddList(e: Event) {
    e.preventDefault();
    if (!listUrl().trim()) return;
    try {
      const res = await dnsFilterApi.upsertList({
        name: listName().trim() || listUrl().trim(),
        url: listUrl().trim(),
        enabled: true
      });
      cfg.set(res.config);
      addListOpen.set(false);
      listName.set("");
      listUrl.set("");
      toast.success("Added custom DNS blocklist — click Sync Lists to download");
    } catch (err: any) {
      toast.error(err?.message || "Failed to add blocklist");
    }
  }

  async function handleSync() {
    syncBusy.set(true);
    try {
      const res = await dnsFilterApi.syncLists();
      cfg.set(res.config);
      toast.success(
        `Synced blocklists (${res.config.total_blocked_domains.toLocaleString()} domains blocked)`
      );
    } catch (err: any) {
      toast.error(err?.message || "Blocklist sync failed");
    } finally {
      syncBusy.set(false);
    }
  }

  async function addRule(kind: "allow" | "deny", domainRaw: string) {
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
      customDomain.set("");
      toast.success(kind === "allow" ? `Allowed ${dom}` : `Blocked ${dom}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update DNS rule");
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 10px">
            <Shield size={15} color="#b4a7e8" />
            <div class="panel-title">DNS Ad-Blocker &amp; Query Inspector</div>
            <span class={() => (cfg()?.enabled ? "badge badge-sage" : "badge badge-muted")}>
              <span class={() => (cfg()?.enabled ? "dot dot-sage" : "dot dot-dim")} />
              <span>{() => (cfg()?.enabled ? "Blocking Active" : "Disabled")}</span>
            </span>
          </div>
          <Show when={isAdmin}>
            {() => (
              <div class="row" style="gap: 6px">
                <button
                  type="button"
                  class="btn btn-sm"
                  disabled={syncBusy}
                  onClick={() => void handleSync()}
                >
                  <RefreshCw size={12} />
                  <span>{() => (syncBusy() ? "Syncing…" : "Sync Lists")}</span>
                </button>
                <button type="button" class="btn btn-sm" onClick={() => addListOpen.set(true)}>
                  <Plus size={12} />
                  <span>Add List</span>
                </button>
                <button
                  type="button"
                  class={() => (cfg()?.enabled ? "btn btn-sm" : "btn btn-primary btn-sm")}
                  onClick={() => void toggleEnabled()}
                >
                  {() => (cfg()?.enabled ? "Disable" : "Enable Blocking")}
                </button>
              </div>
            )}
          </Show>
        </div>

        <div class="kv-grid">
          <div class="kv-item">
            <span class="kv-key">Blocked Domains</span>
            <span class="kv-val mono">
              {() => (cfg()?.total_blocked_domains ?? 0).toLocaleString()}
            </span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Total Queries</span>
            <span class="kv-val mono">{() => (qlog()?.total_queries ?? 0).toLocaleString()}</span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Blocked Queries</span>
            <span class="kv-val mono" style="color: var(--rose)">
              {() =>
                `${(qlog()?.blocked_queries ?? 0).toLocaleString()} (${(qlog()?.block_rate_pct ?? 0).toFixed(1)}%)`
              }
            </span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Custom Rules</span>
            <span class="kv-val mono">
              {() =>
                `${cfg()?.denylist.length ?? 0} deny · ${cfg()?.allowlist.length ?? 0} allow`
              }
            </span>
          </div>
        </div>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <span class="panel-title">Blocklist Subscriptions</span>
          <Show when={isAdmin}>
            {() => (
              <div class="row" style="gap: 6px">
                <input
                  class="input mono"
                  style="max-width: 220px"
                  placeholder="domain.com…"
                  value={customDomain}
                  onInput={(e: Event) => customDomain.set((e.target as HTMLInputElement).value)}
                />
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => void addRule("deny", customDomain())}
                >
                  <Ban size={12} />
                  <span>Block</span>
                </button>
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => void addRule("allow", customDomain())}
                >
                  <Check size={12} />
                  <span>Allow</span>
                </button>
              </div>
            )}
          </Show>
        </div>

        <table>
          <thead>
            <tr>
              <th>Subscription</th>
              <th>Domains</th>
              <th>Last Sync</th>
              <th>State</th>
              <th style="width: 110px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<BlocklistSourceInfo>
              each={() => cfg()?.lists ?? []}
              by={(l) =>
                `${l.id}:${l.enabled}:${l.domain_count}:${l.last_synced_ms ?? ""}:${l.last_error ?? ""}:${isAdmin()}`
              }
            >
              {(l) => (
                <tr>
                  <td>
                    <div style="font-weight: 700">{l.name}</div>
                    <div class="mono panel-sub">{l.url}</div>
                    {l.last_error ? (
                      <div class="mono" style="color: var(--rose); font-size: 11px">
                        {l.last_error}
                      </div>
                    ) : null}
                  </td>
                  <td class="mono">{l.domain_count.toLocaleString()}</td>
                  <td class="mono panel-sub">
                    {l.last_synced_ms ? fmtAgo(l.last_synced_ms) : "Never"}
                  </td>
                  <td>
                    <span class={l.enabled ? "badge badge-sage" : "badge badge-muted"}>
                      {l.enabled ? "Active" : "Paused"}
                    </span>
                  </td>
                  <td style="text-align: right">
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            onClick={() => void toggleList(l)}
                          >
                            {l.enabled ? "Pause" : "Enable"}
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            onClick={() => void dnsFilterApi.deleteList(l.id).then((r) => cfg.set(r.config))}
                          >
                            <Trash2 size={13} />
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

      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <span class="panel-title">Live DNS Query Log</span>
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
                            void addRule(e.action === "blocked" ? "allow" : "deny", e.domain)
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

      <Modal open={addListOpen} onOpenChange={(v) => addListOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleAddList(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Add DNS Blocklist</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => addListOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Name</label>
              <input
                class="input"
                placeholder="Custom Hosts List"
                value={listName}
                onInput={(e: Event) => listName.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Blocklist URL (hosts, domains, or AdGuard format)</label>
              <input
                class="input mono"
                placeholder="https://example.com/hosts.txt"
                value={listUrl}
                onInput={(e: Event) => listUrl.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => addListOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary">
                Add Subscription
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

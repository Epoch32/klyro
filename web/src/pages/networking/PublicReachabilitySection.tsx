import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Cloud, Download, Globe, Play, Plus, RefreshCw, Trash2 } from "lucide-react";
import {
  remoteAccessApi,
  type DdnsRecordView,
  type RemoteAccessOverview,
  type WolDevice
} from "../../api/remoteAccess";
import { CopyChip } from "../../components/CopyChip";
import { fmtAgo, installHostComponent, isAdmin } from "../../store";
import { RemoteAccessModals } from "./RemoteAccessModals";

/** Public reachability controls for published apps: Cloudflare Tunnel + Dynamic DNS. */
export function PublicReachabilitySection() {
  const data = signal<RemoteAccessOverview | null>(null);
  const loading = signal(false);
  const busy = signal(false);
  const cfToken = signal("");

  const ddnsModalOpen = signal(false);
  const editingDdns = signal<DdnsRecordView | null>(null);
  const wolModalOpen = signal(false);
  const editingWol = signal<WolDevice | null>(null);
  const tsModalOpen = signal(false);

  async function refresh() {
    loading.set(true);
    try {
      data.set(await remoteAccessApi.overview());
    } catch (err: any) {
      toast.error(err?.message || "Failed to load public reachability status");
    } finally {
      loading.set(false);
    }
  }

  async function saveTunnel(enabled: boolean) {
    busy.set(true);
    try {
      await remoteAccessApi.updateTunnel(enabled, cfToken().trim());
      cfToken.set("");
      toast.success(enabled ? "Cloudflare Tunnel connected" : "Cloudflare Tunnel stopped");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to update Cloudflare Tunnel");
    } finally {
      busy.set(false);
    }
  }

  async function syncDdns(id: string) {
    busy.set(true);
    try {
      const r = await remoteAccessApi.syncDdns(id);
      toast.success(`Synced ${id} → ${r.entry.last_ip || "updated"}`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Dynamic DNS sync failed");
    } finally {
      busy.set(false);
    }
  }

  async function removeDdns(id: string) {
    busy.set(true);
    try {
      await remoteAccessApi.deleteDdns(id);
      toast.info(`Removed ${id}`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete entry");
    } finally {
      busy.set(false);
    }
  }

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px">
        <div class="panel-header">
          <div class="row" style="gap: 8px; flex-wrap: wrap">
            <Cloud size={15} color="#f5c28b" />
            <span class="panel-title">Cloudflare Tunnel</span>
            <span
              class={() =>
                data()?.cloudflared.running
                  ? "badge badge-sage"
                  : data()?.cloudflared.installed
                    ? "badge badge-muted"
                    : "badge badge-peach"
              }
            >
              {() =>
                data()?.cloudflared.running
                  ? "Connected"
                  : data()?.cloudflared.installed
                    ? "Stopped"
                    : "Not Installed"
              }
            </span>
          </div>
          <div class="row" style="gap: 8px">
            <Show when={() => Boolean(data()?.public_ip)}>
              {() => (
                <div class="row" style="gap: 6px">
                  <span class="panel-sub">Public IP:</span>
                  <CopyChip value={() => data()!.public_ip!} />
                </div>
              )}
            </Show>
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
              <RefreshCw size={12} />
            </button>
          </div>
        </div>
        <p class="panel-sub">Expose published apps over HTTPS without opening router ports.</p>
        <Show when={() => isAdmin() && data()?.cloudflared.installed === false}>
          {() => (
            <div class="row" style="gap: 8px">
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => void installHostComponent("cloudflared")}
              >
                <Download size={12} />
                <span>Install cloudflared</span>
              </button>
            </div>
          )}
        </Show>
        <Show when={() => isAdmin() && data()?.cloudflared.installed !== false}>
          {() => (
            <div class="row" style="gap: 8px; flex-wrap: wrap">
              <input
                type="password"
                class="input mono"
                style="flex: 1; min-width: 240px"
                placeholder={
                  data()?.cloudflared.token_configured
                    ? "Tunnel token saved (paste new token to replace)"
                    : "Paste Cloudflare Tunnel token"
                }
                value={cfToken}
                onInput={(e: Event) => cfToken.set((e.target as HTMLInputElement).value)}
              />
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={busy}
                onClick={() => void saveTunnel(true)}
              >
                Connect Tunnel
              </button>
              <Show when={() => data()?.cloudflared.running === true}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={busy}
                    onClick={() => void saveTunnel(false)}
                  >
                    Stop
                  </button>
                )}
              </Show>
            </div>
          )}
        </Show>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <Globe size={14} color="#b4a7e8" />
            <div>
              <div class="panel-title">Dynamic DNS</div>
              <div class="panel-sub">Keep domain records synced with a changing public IP.</div>
            </div>
          </div>
          <Show when={() => isAdmin() && data()?.cloudflared.installed === false}>
          {() => (
            <div class="row" style="gap: 8px">
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => void installHostComponent("cloudflared")}
              >
                <Download size={12} />
                <span>Install cloudflared</span>
              </button>
            </div>
          )}
        </Show>
        <Show when={() => isAdmin() && data()?.cloudflared.installed !== false}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => {
                  editingDdns.set(null);
                  ddnsModalOpen.set(true);
                }}
              >
                <Plus size={12} />
                <span>Add Domain</span>
              </button>
            )}
          </Show>
        </div>
        <table>
          <thead>
            <tr>
              <th>Domain</th>
              <th>Provider</th>
              <th>Last IP</th>
              <th>Status</th>
              <th style="width: 130px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<DdnsRecordView>
              each={() => data()?.ddns ?? []}
              by={(d) => `${d.id}:${d.last_ip}:${d.last_sync_ms}:${d.last_ok}:${isAdmin()}`}
              fallback={
                <tr>
                  <td colSpan={5}>
                    <div class="empty">No Dynamic DNS domains configured yet.</div>
                  </td>
                </tr>
              }
            >
              {(d) => (
                <tr>
                  <td class="mono" style="font-weight: 700">{d.hostname || d.id}</td>
                  <td><span class="badge badge-muted">{d.provider}</span></td>
                  <td class="mono">{d.last_ip || "—"}</td>
                  <td>
                    {d.last_sync_ms > 0 ? (
                      <span class={d.last_ok ? "badge badge-sage" : "badge badge-rose"}>
                        {d.last_ok ? `Synced ${fmtAgo(d.last_sync_ms)}` : "Failed"}
                      </span>
                    ) : (
                      <span class="panel-sub">Pending</span>
                    )}
                  </td>
                  <td style="text-align: right">
                    <Show when={() => isAdmin() && data()?.cloudflared.installed === false}>
          {() => (
            <div class="row" style="gap: 8px">
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => void installHostComponent("cloudflared")}
              >
                <Download size={12} />
                <span>Install cloudflared</span>
              </button>
            </div>
          )}
        </Show>
        <Show when={() => isAdmin() && data()?.cloudflared.installed !== false}>
                      {() => (
                        <div class="row" style="gap: 4px; justify-content: flex-end">
                          <button
                            type="button"
                            class="btn btn-sm"
                            disabled={busy}
                            onClick={() => void syncDdns(d.id)}
                          >
                            <Play size={11} />
                            <span>Sync</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            style="color: var(--rose)"
                            disabled={busy}
                            onClick={() => void removeDdns(d.id)}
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

      <RemoteAccessModals
        ddnsModalOpen={ddnsModalOpen}
        editingDdns={editingDdns}
        wolModalOpen={wolModalOpen}
        editingWol={editingWol}
        tsModalOpen={tsModalOpen}
        onSaved={() => void refresh()}
      />
    </div>
  );
}

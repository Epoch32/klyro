import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Cloud, Globe, Play, Plus, Power, RefreshCw, Shield, Trash2 } from "lucide-react";
import {
  remoteAccessApi,
  type DdnsRecordView,
  type RemoteAccessOverview,
  type WolDevice
} from "../../api/remoteAccess";
import { CopyChip } from "../../components/CopyChip";
import { canOperate, fmtAgo, isAdmin } from "../../store";
import { RemoteAccessModals } from "./RemoteAccessModals";

export function RemoteAccessTab() {
  const data = signal<RemoteAccessOverview | null>(null);
  const loading = signal(true);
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
      toast.error(err?.message || "Failed to load remote access status");
    } finally {
      loading.set(false);
    }
  }

  async function syncDdns(id: string) {
    busy.set(true);
    try {
      const res = await remoteAccessApi.syncDdns(id);
      toast.success(res.entry.last_message || "Updated Dynamic DNS");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Dynamic DNS update failed");
    } finally {
      busy.set(false);
    }
  }

  async function removeDdns(id: string) {
    busy.set(true);
    try {
      await remoteAccessApi.deleteDdns(id);
      toast.info("Removed Dynamic DNS entry");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Delete failed");
    } finally {
      busy.set(false);
    }
  }

  async function saveTunnel(enable: boolean) {
    busy.set(true);
    try {
      await remoteAccessApi.updateTunnel(enable, cfToken().trim());
      cfToken.set("");
      toast.success(enable ? "Cloudflare Tunnel enabled" : "Cloudflare Tunnel stopped");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Cloudflare Tunnel update failed");
    } finally {
      busy.set(false);
    }
  }

  async function disconnectTailscale() {
    busy.set(true);
    try {
      await remoteAccessApi.tailscaleDown();
      toast.info("Disconnected Tailscale");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to disconnect Tailscale");
    } finally {
      busy.set(false);
    }
  }

  async function wakeDevice(dev: WolDevice) {
    busy.set(true);
    try {
      const res = await remoteAccessApi.wakeWol(dev.id);
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Wake-on-LAN failed");
    } finally {
      busy.set(false);
    }
  }

  async function removeWol(id: string) {
    busy.set(true);
    try {
      await remoteAccessApi.deleteWol(id);
      toast.info("Removed device");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Delete failed");
    } finally {
      busy.set(false);
    }
  }

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      {/* Public IP & Quick Overview */}
      <section class="panel" style="padding: 14px 18px">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <Globe size={15} color="#b4a7e8" />
            <div>
              <div class="panel-title">Remote Access &amp; Home IP Tools</div>
              <div class="panel-sub">
                Keep domains synced with changing home IPs, connect without port forwarding, and wake sleeping devices
              </div>
            </div>
          </div>
          <div class="row" style="gap: 8px">
            <Show when={() => Boolean(data()?.public_ip)}>
              {() => <CopyChip value={() => data()!.public_ip!} />}
            </Show>
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
              <RefreshCw size={12} />
            </button>
          </div>
        </div>
      </section>

      {/* Cloudflare Tunnel & Tailscale Cards */}
      <div class="field-row" style="align-items: start">
        <section class="panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px">
          <div class="panel-header">
            <div class="row" style="gap: 8px">
              <Cloud size={15} color="#f5c28b" />
              <span class="panel-title">Cloudflare Tunnel</span>
            </div>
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
          <p class="panel-sub">
            Reach Klyro apps from anywhere even behind ISP CGNAT — no router ports required.
          </p>
          <Show when={isAdmin}>
            {() => (
              <div style="display: flex; flex-direction: column; gap: 8px">
                <input
                  type="password"
                  class="input mono"
                  placeholder={
                    data()?.cloudflared.token_configured
                      ? "Tunnel token saved (paste new token to replace)"
                      : "Paste Cloudflare Zero Trust Tunnel Token"
                  }
                  value={cfToken}
                  onInput={(e: Event) => cfToken.set((e.target as HTMLInputElement).value)}
                />
                <div class="row" style="gap: 6px">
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
              </div>
            )}
          </Show>
        </section>

        <section class="panel" style="padding: 16px 18px; display: flex; flex-direction: column; gap: 10px">
          <div class="panel-header">
            <div class="row" style="gap: 8px">
              <Shield size={15} color="#9ed1b2" />
              <span class="panel-title">Tailscale / Headscale Mesh</span>
            </div>
            <span
              class={() =>
                data()?.tailscale.connected
                  ? "badge badge-sage"
                  : data()?.tailscale.installed
                    ? "badge badge-muted"
                    : "badge badge-peach"
              }
            >
              {() =>
                data()?.tailscale.connected
                  ? "Connected"
                  : data()?.tailscale.installed
                    ? data()!.tailscale.backend_state
                    : "Not Installed"
              }
            </span>
          </div>
          <Show
            when={() => data()?.tailscale.connected === true}
            fallback={
              <p class="panel-sub">
                Join a private Tailscale or self-hosted Headscale mesh and optionally share your home network or act as an exit node.
              </p>
            }
          >
            {() => (
              <div class="kv-grid">
                <div class="kv-item">
                  <span class="kv-key">Mesh Hostname</span>
                  <span class="kv-val mono">{() => data()!.tailscale.hostname || "—"}</span>
                </div>
                <div class="kv-item">
                  <span class="kv-key">Mesh IP</span>
                  <span class="kv-val mono">{() => data()!.tailscale.tailscale_ips[0] || "—"}</span>
                </div>
              </div>
            )}
          </Show>
          <Show when={() => isAdmin() && data()?.tailscale.installed === true}>
            {() => (
              <div class="row" style="gap: 6px">
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  disabled={busy}
                  onClick={() => tsModalOpen.set(true)}
                >
                  {() => (data()?.tailscale.connected ? "Configure" : "Connect")}
                </button>
                <Show when={() => data()?.tailscale.connected === true}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-sm"
                      disabled={busy}
                      onClick={() => void disconnectTailscale()}
                    >
                      Disconnect
                    </button>
                  )}
                </Show>
              </div>
            )}
          </Show>
        </section>
      </div>

      {/* Dynamic DNS Table */}
      <section class="table-shell">
        <div class="table-bar">
          <span class="panel-title">Dynamic DNS (Auto-Update Home IP)</span>
          <Show when={isAdmin}>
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
                    <Show when={isAdmin}>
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

      {/* Wake-on-LAN Device Book */}
      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <Power size={14} color="#9ed1b2" />
            <span class="panel-title">Wake-on-LAN Devices</span>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => {
                  editingWol.set(null);
                  wolModalOpen.set(true);
                }}
              >
                <Plus size={12} />
                <span>Add Device</span>
              </button>
            )}
          </Show>
        </div>
        <table>
          <thead>
            <tr>
              <th>Device</th>
              <th>MAC Address</th>
              <th>Last Woken</th>
              <th style="width: 130px; text-align: right">Action</th>
            </tr>
          </thead>
          <tbody>
            <For<WolDevice>
              each={() => data()?.wol_devices ?? []}
              by={(w) => `${w.id}:${w.mac}:${w.last_woken_ms}:${canOperate()}:${isAdmin()}`}
              fallback={
                <tr>
                  <td colSpan={4}>
                    <div class="empty">No Wake-on-LAN devices saved yet. Add a desktop or server to wake it remotely.</div>
                  </td>
                </tr>
              }
            >
              {(w) => (
                <tr>
                  <td>
                    <div style="font-weight: 700">{w.name}</div>
                    {w.notes ? <div class="panel-sub">{w.notes}</div> : null}
                  </td>
                  <td class="mono">{w.mac}</td>
                  <td class="mono panel-sub">{w.last_woken_ms > 0 ? fmtAgo(w.last_woken_ms) : "Never"}</td>
                  <td style="text-align: right">
                    <div class="row" style="gap: 4px; justify-content: flex-end">
                      <Show when={canOperate}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-primary btn-sm"
                            disabled={busy}
                            onClick={() => void wakeDevice(w)}
                          >
                            <Power size={12} />
                            <span>Wake</span>
                          </button>
                        )}
                      </Show>
                      <Show when={isAdmin}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            style="color: var(--rose)"
                            disabled={busy}
                            onClick={() => void removeWol(w.id)}
                          >
                            <Trash2 size={12} />
                          </button>
                        )}
                      </Show>
                    </div>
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

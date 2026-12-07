import { effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  Copy,
  Download,
  Play,
  Plus,
  RefreshCw,
  Shield,
  Square,
  Trash2
} from "lucide-react";
import {
  api,
  type CreatedWireGuardPeerBundle,
  type WireGuardPeerView,
  type WireGuardSnapshot
} from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { QrCode } from "../../components/QrCode";
import {
  fmtAgo,
  fmtMem,
  hostRev,
  isAdmin,
  networkingRev,
  refreshNetworking,
  taskDrawerOpen
} from "../../store";

export function WireGuardTab() {
  const snap = signal<WireGuardSnapshot | null>(null);
  const refreshTick = signal(0);
  const loading = signal(true);
  const saving = signal(false);

  // Server config form
  const enabled = signal(false);
  const endpoint = signal("");
  const listenPort = signal("51820");
  const dnsServer = signal("10.88.0.1");

  // Add Device modal
  const addOpen = signal(false);
  const devName = signal("");
  const tunnelMode = signal<"split" | "full">("split");
  const creating = signal(false);

  // Newly created peer QR bundle modal
  const qrBundle = signal<CreatedWireGuardPeerBundle | null>(null);

  async function refresh() {
    loading.set(true);
    try {
      const data = await api.getWireGuard();
      snap.set(data);
      refreshTick.update((n) => n + 1);
      enabled.set(data.config.enabled);
      endpoint.set(data.config.endpoint || window.location.hostname);
      listenPort.set(String(data.config.listen_port || 51820));
      dnsServer.set(data.config.dns_server || "10.88.0.1");
    } catch (err: any) {
      toast.error(err?.message || "Failed to load WireGuard VPN status");
    } finally {
      loading.set(false);
    }
  }

  async function installWireGuard() {
    try {
      await api.installComponent("wireguard");
      toast.info("Installing wireguard-tools + qrencode — watch progress in Activity");
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to start installation");
    }
  }

  async function handleSaveConfig(e: Event) {
    e.preventDefault();
    saving.set(true);
    try {
      const data = await api.updateWireGuardConfig({
        enabled: enabled(),
        endpoint: endpoint().trim(),
        listen_port: Number(listenPort()) || 51820,
        dns_server: dnsServer().trim() || "10.88.0.1"
      });
      snap.set(data);
      refreshTick.update((n) => n + 1);
      enabled.set(data.config.enabled);
      endpoint.set(data.config.endpoint || window.location.hostname);
      listenPort.set(String(data.config.listen_port || 51820));
      dnsServer.set(data.config.dns_server || "10.88.0.1");
      await refreshNetworking();
      toast.success(
        data.config.enabled
          ? `WireGuard VPN active on wg0 (UDP ${data.config.listen_port})`
          : "WireGuard VPN disabled"
      );
    } catch (err: any) {
      toast.error(err?.message || "Failed to apply WireGuard config");
      await refresh();
    } finally {
      saving.set(false);
    }
  }

  async function handleCreatePeer(e: Event) {
    e.preventDefault();
    const name = devName().trim();
    if (!name) {
      toast.error("Device name is required");
      return;
    }
    creating.set(true);
    try {
      // Ensure endpoint is persisted if the user hasn't clicked Save yet
      if (!snap()?.config.endpoint && endpoint().trim()) {
        await api.updateWireGuardConfig({
          enabled: true,
          endpoint: endpoint().trim(),
          listen_port: Number(listenPort()) || 51820,
          dns_server: dnsServer().trim() || "10.88.0.1"
        });
      }
      const bundle = await api.createWireGuardPeer({
        name,
        tunnel_mode: tunnelMode()
      });
      addOpen.set(false);
      devName.set("");
      qrBundle.set(bundle);
      await refresh();
      toast.success(`Created VPN device '${bundle.peer.name}' (${bundle.peer.assigned_ip})`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create WireGuard device");
      await refresh();
    } finally {
      creating.set(false);
    }
  }

  async function handleTogglePeer(p: WireGuardPeerView) {
    try {
      const res = await api.toggleWireGuardPeer(p.id);
      await refresh();
      toast.info(`${p.name}: ${res.enabled ? "enabled" : "paused"}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle device");
      await refresh();
    }
  }

  async function handleDeletePeer(p: WireGuardPeerView) {
    const ok = await askConfirm({
      title: `Revoke VPN access for '${p.name}'?`,
      description: `Immediately removes '${p.assigned_ip}' from wg0 so this device can no longer connect.`,
      confirmLabel: "Revoke Device",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteWireGuardPeer(p.id);
      await refresh();
      toast.info(`Revoked '${p.name}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to revoke device");
      await refresh();
    }
  }

  function downloadConf(bundle: CreatedWireGuardPeerBundle) {
    const blob = new Blob([bundle.client_config], { type: "text/plain;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    const safe = bundle.peer.name.toLowerCase().replace(/[^a-z0-9_-]+/g, "-") || "klyro-vpn";
    a.href = url;
    a.download = `${safe}.conf`;
    a.click();
    URL.revokeObjectURL(url);
  }

  async function copyConf(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      toast.success("Copied WireGuard config");
    } catch {
      toast.error("Unable to copy to clipboard");
    }
  }

  void refresh();
  let lastRevs = `${hostRev()}:${networkingRev()}`;
  effect(() => {
    const cur = `${hostRev()}:${networkingRev()}`;
    if (cur !== lastRevs) {
      lastRevs = cur;
      void refresh();
    }
  });

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <Show when={() => !loading() && snap() !== null && !snap()!.wg_installed}>
        {() => (
          <section
            class="panel"
            style="border-color: var(--peach); display: flex; flex-direction: row; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap"
          >
            <div class="row" style="gap: 10px">
              <AlertTriangle size={16} color="#e8c49e" />
              <div>
                <div class="panel-title">WireGuard Tools Not Installed</div>
                <div class="panel-sub">
                  Install wireguard-tools + qrencode to enable instant QR-code remote VPN access into
                  your SDN and workloads.
                </div>
              </div>
            </div>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => void installWireGuard()}
                >
                  <Download size={12} />
                  <span>Install WireGuard</span>
                </button>
              )}
            </Show>
          </section>
        )}
      </Show>

      {/* Server Config Card */}
      <section class="panel">
        <form onSubmit={(e: Event) => void handleSaveConfig(e)} style="display: flex; flex-direction: column; gap: 14px">
          <div class="panel-header">
            <div>
              <div class="row" style="gap: 8px">
                <Shield size={15} color="#b4a7e8" />
                <span class="panel-title">WireGuard Remote Access Server (wg0)</span>
                <span
                  class={() =>
                    snap()?.interface_up ? "badge badge-sage" : "badge badge-muted"
                  }
                >
                  <span class={() => (snap()?.interface_up ? "dot dot-sage" : "dot dot-dim")} />
                  <span>{() => (snap()?.interface_up ? "Active" : "Stopped")}</span>
                </span>
              </div>
              <div class="panel-sub">Forward UDP port on your router if behind NAT.</div>
            </div>
            <div class="row" style="gap: 6px">
              <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
                <RefreshCw size={12} />
                <span>Refresh</span>
              </button>
              <Show when={isAdmin}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    disabled={() => !snap()?.wg_installed}
                    onClick={() => {
                      devName.set("");
                      tunnelMode.set("split");
                      addOpen.set(true);
                    }}
                  >
                    <Plus size={12} />
                    <span>Add Device</span>
                  </button>
                )}
              </Show>
            </div>
          </div>

          <div class="field-row">
            <div class="field">
              <label class="field-label">Public Endpoint (Hostname or Static IP)</label>
              <input
                class="input mono"
                placeholder="klyro.example.com"
                value={endpoint}
                onInput={(e: Event) => endpoint.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field" style="max-width: 140px">
              <label class="field-label">UDP Port</label>
              <input
                class="input mono"
                type="number"
                min={1}
                max={65535}
                value={listenPort}
                onInput={(e: Event) => listenPort.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field" style="max-width: 180px">
              <label class="field-label">Client DNS Server</label>
              <input
                class="input mono"
                value={dnsServer}
                onInput={(e: Event) => dnsServer.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>

          <div class="row" style="justify-content: space-between; align-items: center; flex-wrap: wrap; gap: 12px">
            <div class="row" style="gap: 16px; flex-wrap: wrap">
              <label class="row" style="gap: 8px; cursor: pointer">
                <input
                  type="checkbox"
                  checked={enabled}
                  onChange={(e: Event) => enabled.set((e.target as HTMLInputElement).checked)}
                />
                <span>Enable WireGuard VPN (auto-start on boot)</span>
              </label>
              <Show when={() => Boolean(snap()?.config.server_public_key)}>
                {() => (
                  <div class="row" style="gap: 6px">
                    <span class="panel-sub">Server Public Key:</span>
                    <CopyChip value={snap()!.config.server_public_key} />
                  </div>
                )}
              </Show>
            </div>
            <Show when={isAdmin}>
              {() => (
                <button type="submit" class="btn btn-sm" disabled={saving}>
                  {() => (saving() ? "Applying…" : "Save & Apply")}
                </button>
              )}
            </Show>
          </div>
        </form>
      </section>

      {/* Peers Table */}
      <section class="table-shell">
        <div class="table-bar">
          <div class="panel-title">Authorized Devices</div>
          <span class="panel-sub mono">
            {() => `${snap()?.peers.length ?? 0} device(s)`}
          </span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Device</th>
              <th>VPN IP</th>
              <th>Tunnel Mode</th>
              <th>Status</th>
              <th>Transfer (RX / TX)</th>
              <th>Last Handshake</th>
              <th style="width: 140px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<WireGuardPeerView>
              each={() => snap()?.peers ?? []}
              by={(p) =>
                `${refreshTick()}:${p.id}:${p.name}:${p.assigned_ip}:${p.tunnel_mode}:${p.enabled}:${p.online}:${p.rx_bytes}:${p.tx_bytes}:${p.latest_handshake_sec}:${(p.missing_cidrs ?? []).join(",")}`
              }
              fallback={
                <tr>
                  <td colSpan={7}>
                    <div class="empty">No VPN devices yet.</div>
                  </td>
                </tr>
              }
            >
              {(p) => (
                <tr>
                  <td style="font-weight: 700">{p.name}</td>
                  <td class="mono">{p.assigned_ip}</td>
                  <td>
                    <div class="row" style="gap: 6px; flex-wrap: wrap">
                      <span
                        class={p.tunnel_mode === "full" ? "badge badge-peach" : "badge badge-accent"}
                      >
                        {p.tunnel_mode === "full" ? "Full-Tunnel" : "Split-Tunnel"}
                      </span>
                      {(p.missing_cidrs?.length ?? 0) > 0 ? (
                        <button
                          type="button"
                          class="btn btn-sm"
                          style="padding: 2px 7px; font-size: 11px; border-color: var(--peach)"
                          title={`Missing SDN route(s): ${(p.missing_cidrs ?? []).join(", ")}. Click to copy updated AllowedIPs line.`}
                          onClick={() => {
                            const updated = (snap()?.split_allowed_ips ?? []).join(", ");
                            void copyConf(`AllowedIPs = ${updated}`);
                          }}
                        >
                          <Copy size={10} />
                          <span>{`+${p.missing_cidrs!.length} subnet`}</span>
                        </button>
                      ) : null}
                    </div>
                  </td>
                  <td>
                    <span
                      class={
                        !p.enabled
                          ? "badge badge-muted"
                          : p.online
                            ? "badge badge-sage"
                            : "badge badge-muted"
                      }
                    >
                      <span
                        class={
                          !p.enabled
                            ? "dot dot-dim"
                            : p.online
                              ? "dot dot-sage"
                              : "dot dot-dim"
                        }
                      />
                      <span>{!p.enabled ? "Paused" : p.online ? "Online" : "Idle"}</span>
                    </span>
                  </td>
                  <td class="mono panel-sub">
                    {p.rx_bytes || p.tx_bytes
                      ? `${fmtMem(p.rx_bytes)} / ${fmtMem(p.tx_bytes)}`
                      : "—"}
                  </td>
                  <td class="mono panel-sub">
                    {p.latest_handshake_sec > 0 ? fmtAgo(p.latest_handshake_sec * 1000) : "Never"}
                  </td>
                  <td>
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                          <button
                            type="button"
                            class="btn btn-sm"
                            onClick={() => void handleTogglePeer(p)}
                          >
                            {p.enabled ? <Square size={11} /> : <Play size={11} />}
                            <span>{p.enabled ? "Pause" : "Enable"}</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            title="Revoke device"
                            onClick={() => void handleDeletePeer(p)}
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

      {/* Add Device Modal */}
      <Modal open={addOpen} onOpenChange={(v) => addOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreatePeer(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Add WireGuard Device</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => addOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Device Name</label>
              <input
                class="input"
                placeholder="iPhone 16 Pro, MacBook Air…"
                value={devName}
                onInput={(e: Event) => devName.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Routing Mode</label>
              <select
                class="input"
                value={tunnelMode}
                onChange={(e: Event) =>
                  tunnelMode.set((e.target as HTMLSelectElement).value as "split" | "full")
                }
              >
                <option value="split">
                  {() =>
                    `Split-Tunnel (${(snap()?.split_allowed_ips ?? ["10.88.0.0/16", "10.89.0.0/24"]).join(", ")})`
                  }
                </option>
                <option value="full">
                  Full-Tunnel (0.0.0.0/0 — route all internet traffic through this server)
                </option>
              </select>
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => addOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={creating}>
                {() => (creating() ? "Generating…" : "Generate QR & Config")}
              </button>
            </div>
          </form>
        )}
      </Modal>

      {/* Scan QR Code / Download .conf Modal (shown once on creation) */}
      <Modal
        open={() => qrBundle() !== null}
        onOpenChange={(v) => {
          if (!v) qrBundle.set(null);
        }}
      >
        {() => (
          <div class="dialog-form">
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">
                  {() => `Connect '${qrBundle()?.peer.name ?? ""}'`}
                </h2>
                <p class="panel-sub">
                  Scan this QR code in the WireGuard mobile app or download the .conf file. The
                  private key is shown once and is never stored on the server.
                </p>
              </div>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => qrBundle.set(null)}>
                ✕
              </button>
            </div>

            <div style="display: flex; flex-direction: column; align-items: center; gap: 12px">
              <QrCode rows={() => qrBundle()?.qr_rows ?? []} size={240} />
              <div class="row" style="gap: 8px">
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => {
                    const b = qrBundle();
                    if (b) downloadConf(b);
                  }}
                >
                  <Download size={12} />
                  <span>Download .conf</span>
                </button>
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => {
                    const b = qrBundle();
                    if (b) void copyConf(b.client_config);
                  }}
                >
                  <Copy size={12} />
                  <span>Copy Config</span>
                </button>
              </div>
            </div>

            <pre class="log-viewer mono" style="max-height: 180px">
              {() => qrBundle()?.client_config ?? ""}
            </pre>

            <div class="dialog-foot">
              <button type="button" class="btn btn-primary" onClick={() => qrBundle.set(null)}>
                Done
              </button>
            </div>
          </div>
        )}
      </Modal>
    </div>
  );
}

import { Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, Shield } from "lucide-react";
import {
  remoteAccessApi,
  type DdnsRecordView,
  type RemoteAccessOverview,
  type WolDevice
} from "../../api/remoteAccess";
import { installHostComponent, isAdmin } from "../../store";
import { RemoteAccessModals } from "./RemoteAccessModals";

/** Tailscale / Headscale mesh VPN control panel. */
export function TailscaleSection() {
  const data = signal<RemoteAccessOverview | null>(null);
  const busy = signal(false);
  const ddnsModalOpen = signal(false);
  const editingDdns = signal<DdnsRecordView | null>(null);
  const wolModalOpen = signal(false);
  const editingWol = signal<WolDevice | null>(null);
  const tsModalOpen = signal(false);

  async function refresh() {
    try {
      data.set(await remoteAccessApi.overview());
    } catch {
      // ignore if remote access subsystem is unavailable
    }
  }

  async function disconnectTailscale() {
    busy.set(true);
    try {
      await remoteAccessApi.tailscaleDown();
      toast.info("Disconnected from Tailscale");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to disconnect Tailscale");
    } finally {
      busy.set(false);
    }
  }

  void refresh();

  return (
    <>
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
              Join a private Tailscale or self-hosted Headscale mesh to reach this host and share local subnets.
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

        <Show when={() => isAdmin() && data()?.tailscale.installed === false}>
          {() => (
            <div class="row" style="gap: 6px">
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => void installHostComponent("tailscale")}
              >
                <Download size={12} />
                <span>Install Tailscale</span>
              </button>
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

      <RemoteAccessModals
        ddnsModalOpen={ddnsModalOpen}
        editingDdns={editingDdns}
        wolModalOpen={wolModalOpen}
        editingWol={editingWol}
        tsModalOpen={tsModalOpen}
        onSaved={() => void refresh()}
      />
    </>
  );
}

import { effect, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  remoteAccessApi,
  type DdnsRecordView,
  type WolDevice
} from "../../api/remoteAccess";
import { Modal } from "../../components/Modal";

export function RemoteAccessModals(props: {
  ddnsModalOpen: WritableSignal<boolean>;
  editingDdns: WritableSignal<DdnsRecordView | null>;
  wolModalOpen: WritableSignal<boolean>;
  editingWol: WritableSignal<WolDevice | null>;
  tsModalOpen: WritableSignal<boolean>;
  onSaved: () => void;
}) {
  const busy = signal(false);

  // DDNS form
  const dId = signal("");
  const dProvider = signal("cloudflare");
  const dHost = signal("");
  const dZone = signal("");
  const dToken = signal("");
  const dSecret = signal("");
  const dWebhook = signal("");
  const dInterval = signal(5);
  const dProxied = signal(false);

  // WoL form
  const wId = signal("");
  const wName = signal("");
  const wMac = signal("");
  const wBcast = signal("255.255.255.255");
  const wNotes = signal("");

  // Tailscale form
  const tsAuthKey = signal("");
  const tsServer = signal("");
  const tsRoutes = signal("");
  const tsExit = signal(false);
  const tsAccept = signal(true);

  effect(() => {
    if (props.ddnsModalOpen()) {
      const cur = props.editingDdns();
      dId.set(cur?.id ?? "");
      dProvider.set(cur?.provider ?? "cloudflare");
      dHost.set(cur?.hostname ?? "");
      dZone.set(cur?.zone_id ?? "");
      dToken.set("");
      dSecret.set("");
      dWebhook.set(cur?.webhook_url ?? "");
      dInterval.set(cur?.interval_mins ?? 5);
      dProxied.set(cur?.proxied ?? false);
    }
  });

  effect(() => {
    if (props.wolModalOpen()) {
      const cur = props.editingWol();
      wId.set(cur?.id ?? "");
      wName.set(cur?.name ?? "");
      wMac.set(cur?.mac ?? "");
      wBcast.set(cur?.broadcast_ip ?? "255.255.255.255");
      wNotes.set(cur?.notes ?? "");
    }
  });

  async function submitDdns(e: Event) {
    e.preventDefault();
    if (!dId().trim()) {
      toast.error("Name / ID is required");
      return;
    }
    busy.set(true);
    try {
      await remoteAccessApi.upsertDdns({
        id: dId().trim(),
        provider: dProvider(),
        hostname: dHost().trim(),
        zone_id: dZone().trim(),
        proxied: dProxied(),
        interval_mins: dInterval(),
        enabled: true,
        webhook_url: dWebhook().trim(),
        api_token: dToken(),
        api_secret: dSecret()
      });
      props.ddnsModalOpen.set(false);
      toast.success("Saved Dynamic DNS entry");
      props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save Dynamic DNS");
    } finally {
      busy.set(false);
    }
  }

  async function submitWol(e: Event) {
    e.preventDefault();
    if (!wId().trim() || !wMac().trim()) {
      toast.error("Device ID and MAC address are required");
      return;
    }
    busy.set(true);
    try {
      await remoteAccessApi.upsertWol({
        id: wId().trim(),
        name: wName().trim() || wId().trim(),
        mac: wMac().trim(),
        broadcast_ip: wBcast().trim() || "255.255.255.255",
        port: 9,
        notes: wNotes().trim()
      });
      props.wolModalOpen.set(false);
      toast.success("Saved Wake-on-LAN device");
      props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save device");
    } finally {
      busy.set(false);
    }
  }

  async function submitTailscale(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      await remoteAccessApi.tailscaleUp({
        auth_key: tsAuthKey().trim(),
        login_server: tsServer().trim(),
        advertise_routes: tsRoutes().trim(),
        advertise_exit_node: tsExit(),
        accept_routes: tsAccept()
      });
      props.tsModalOpen.set(false);
      tsAuthKey.set("");
      toast.success("Updated Tailscale connection");
      props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Tailscale connection failed");
    } finally {
      busy.set(false);
    }
  }

  return (
    <>
      <Modal open={props.ddnsModalOpen} onOpenChange={(v) => props.ddnsModalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitDdns(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Configure Dynamic DNS</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => props.ddnsModalOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Entry ID</label>
                <input
                  class="input mono"
                  placeholder="home-domain"
                  value={dId}
                  onInput={(e: Event) => dId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">DNS Provider</label>
                <select
                  class="input"
                  value={dProvider}
                  onChange={(e: Event) => dProvider.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="cloudflare">Cloudflare</option>
                  <option value="duckdns">DuckDNS</option>
                  <option value="porkbun">Porkbun</option>
                  <option value="namecheap">Namecheap</option>
                  <option value="webhook">Custom Update URL</option>
                </select>
              </div>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Domain Name</label>
                <input
                  class="input mono"
                  placeholder="home.example.com"
                  value={dHost}
                  onInput={(e: Event) => dHost.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Check Every (minutes)</label>
                <input
                  type="number"
                  class="input mono"
                  value={() => String(dInterval())}
                  onInput={(e: Event) =>
                    dInterval.set(Number((e.target as HTMLInputElement).value) || 5)
                  }
                />
              </div>
            </div>
            <Show when={() => dProvider() === "cloudflare"}>
              {() => (
                <div class="field-row">
                  <div class="field">
                    <label class="field-label">Cloudflare Zone ID</label>
                    <input
                      class="input mono"
                      value={dZone}
                      onInput={(e: Event) => dZone.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                  <label class="row" style="gap: 6px; font-size: 12px; align-self: flex-end; padding-bottom: 8px">
                    <input
                      type="checkbox"
                      checked={dProxied}
                      onChange={(e: Event) => dProxied.set((e.target as HTMLInputElement).checked)}
                    />
                    <span>Proxy through Cloudflare</span>
                  </label>
                </div>
              )}
            </Show>
            <Show when={() => dProvider() === "webhook"}>
              {() => (
                <div class="field">
                  <label class="field-label">Update URL (supports {"{ip}"} and {"{hostname}"})</label>
                  <input
                    class="input mono"
                    placeholder="https://dns.example.com/update?ip={ip}"
                    value={dWebhook}
                    onInput={(e: Event) => dWebhook.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              )}
            </Show>
            <Show when={() => dProvider() !== "webhook"}>
              {() => (
                <div class="field-row">
                  <div class="field">
                    <label class="field-label">API Token / Password (encrypted)</label>
                    <input
                      type="password"
                      class="input mono"
                      placeholder="Leave blank to keep existing"
                      value={dToken}
                      onInput={(e: Event) => dToken.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                  <Show when={() => dProvider() === "porkbun"}>
                    {() => (
                      <div class="field">
                        <label class="field-label">Porkbun Secret API Key</label>
                        <input
                          type="password"
                          class="input mono"
                          value={dSecret}
                          onInput={(e: Event) => dSecret.set((e.target as HTMLInputElement).value)}
                        />
                      </div>
                    )}
                  </Show>
                </div>
              )}
            </Show>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => props.ddnsModalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={props.wolModalOpen} onOpenChange={(v) => props.wolModalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitWol(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Add Wake-on-LAN Device</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => props.wolModalOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Device ID</label>
                <input
                  class="input mono"
                  placeholder="gaming-pc"
                  value={wId}
                  onInput={(e: Event) => wId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Friendly Name</label>
                <input
                  class="input"
                  placeholder="Office Desktop"
                  value={wName}
                  onInput={(e: Event) => wName.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Network MAC Address</label>
                <input
                  class="input mono"
                  placeholder="AA:BB:CC:DD:EE:FF"
                  value={wMac}
                  onInput={(e: Event) => wMac.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Broadcast Address</label>
                <input
                  class="input mono"
                  value={wBcast}
                  onInput={(e: Event) => wBcast.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">Notes (optional)</label>
              <input
                class="input"
                value={wNotes}
                onInput={(e: Event) => wNotes.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => props.wolModalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save Device
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={props.tsModalOpen} onOpenChange={(v) => props.tsModalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitTailscale(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Connect Tailscale / Headscale</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => props.tsModalOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Auth Key (optional if already signed in)</label>
              <input
                type="password"
                class="input mono"
                placeholder="tskey-auth-..."
                value={tsAuthKey}
                onInput={(e: Event) => tsAuthKey.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Custom Server URL (Headscale only — leave blank for Tailscale)</label>
              <input
                class="input mono"
                placeholder="https://headscale.example.com"
                value={tsServer}
                onInput={(e: Event) => tsServer.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Share Local Networks (comma-separated, optional)</label>
              <input
                class="input mono"
                placeholder="192.168.1.0/24, 10.88.0.0/24"
                value={tsRoutes}
                onInput={(e: Event) => tsRoutes.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="row" style="gap: 14px; font-size: 12px">
              <label class="row" style="gap: 5px">
                <input
                  type="checkbox"
                  checked={tsExit}
                  onChange={(e: Event) => tsExit.set((e.target as HTMLInputElement).checked)}
                />
                <span>Act as Exit Node</span>
              </label>
              <label class="row" style="gap: 5px">
                <input
                  type="checkbox"
                  checked={tsAccept}
                  onChange={(e: Event) => tsAccept.set((e.target as HTMLInputElement).checked)}
                />
                <span>Accept remote routes</span>
              </label>
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => props.tsModalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Connect
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}

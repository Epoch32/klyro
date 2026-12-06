import { For, type WritableSignal } from "@epoch32/visage";
import type { VpnGatewayView } from "../../apiRouter";
import { Modal } from "../../components/Modal";

export function VpnGatewayModal(props: {
  open: WritableSignal<boolean>;
  busy: WritableSignal<boolean>;
  gwName: WritableSignal<string>;
  gwConf: WritableSignal<string>;
  onSubmit: (e: Event) => void;
}) {
  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={props.onSubmit}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Add Outbound WireGuard Exit Gateway</h2>
              <p class="panel-sub">
                Paste a client `.conf` from Mullvad, ProtonVPN, IVPN, or your own VPS. Klyro strips host-wide routing overrides and isolates it in routing table 100–249.
              </p>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => props.open.set(false)}
            >
              ✕
            </button>
          </div>
          <div class="field">
            <label class="field-label">Display Name</label>
            <input
              class="input"
              placeholder="Mullvad US-Chicago"
              value={props.gwName}
              onInput={(e: Event) =>
                props.gwName.set((e.target as HTMLInputElement).value)
              }
            />
          </div>
          <div class="field">
            <label class="field-label">WireGuard Client .conf</label>
            <textarea
              class="input mono"
              rows={9}
              placeholder={
                "[Interface]\nPrivateKey = ...\nAddress = 10.64.x.x/32\n\n[Peer]\nPublicKey = ...\nEndpoint = 198.51.100.10:51820\nAllowedIPs = 0.0.0.0/0"
              }
              value={props.gwConf}
              onInput={(e: Event) =>
                props.gwConf.set((e.target as HTMLTextAreaElement).value)
              }
            />
          </div>
          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={props.busy}>
              {() => (props.busy() ? "Bringing Up…" : "Import & Activate")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

export function PolicyRouteModal(props: {
  open: WritableSignal<boolean>;
  busy: WritableSignal<boolean>;
  vpnGateways: () => VpnGatewayView[];
  pbrName: WritableSignal<string>;
  pbrSource: WritableSignal<string>;
  pbrGatewayId: WritableSignal<string>;
  pbrKillSwitch: WritableSignal<boolean>;
  pbrPriority: WritableSignal<string>;
  onSubmit: (e: Event) => void;
}) {
  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={props.onSubmit}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Add Policy-Based Route (PBR)</h2>
              <p class="panel-sub">
                Force traffic from a VLAN subnet or single workload IP (/32) out a WireGuard exit gateway.
              </p>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => props.open.set(false)}
            >
              ✕
            </button>
          </div>
          <div class="grid-2">
            <div class="field">
              <label class="field-label">Rule Name</label>
              <input
                class="input"
                placeholder="Lab VLAN via Mullvad"
                value={props.pbrName}
                onInput={(e: Event) =>
                  props.pbrName.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
            <div class="field">
              <label class="field-label">Source IPv4 CIDR</label>
              <input
                class="input mono"
                placeholder="10.42.40.0/24 or 10.88.0.15/32"
                value={props.pbrSource}
                onInput={(e: Event) =>
                  props.pbrSource.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
          </div>
          <div class="grid-2">
            <div class="field">
              <label class="field-label">Target VPN Exit Gateway</label>
              <select
                class="input"
                value={props.pbrGatewayId}
                onChange={(e: Event) =>
                  props.pbrGatewayId.set((e.target as HTMLSelectElement).value)
                }
              >
                <For<VpnGatewayView> each={props.vpnGateways} by={(g) => g.id}>
                  {(g) => (
                    <option value={g.id}>
                      {g.name} ({g.interface})
                    </option>
                  )}
                </For>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Rule Priority (100–29999)</label>
              <input
                class="input mono"
                type="number"
                min="100"
                max="29999"
                value={props.pbrPriority}
                onInput={(e: Event) =>
                  props.pbrPriority.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
          </div>
          <label class="row" style="gap: 8px; cursor: pointer; font-size: 13px">
            <input
              type="checkbox"
              checked={props.pbrKillSwitch}
              onChange={(e: Event) =>
                props.pbrKillSwitch.set((e.target as HTMLInputElement).checked)
              }
            />
            <span>Enable WAN Kill-Switch (drop direct WAN egress if VPN tunnel goes down)</span>
          </label>
          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={props.busy}>
              {() => (props.busy() ? "Applying…" : "Add & Apply")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

export function StaticRouteModal(props: {
  open: WritableSignal<boolean>;
  busy: WritableSignal<boolean>;
  srDest: WritableSignal<string>;
  srGateway: WritableSignal<string>;
  srIface: WritableSignal<string>;
  srMetric: WritableSignal<string>;
  srComment: WritableSignal<string>;
  onSubmit: (e: Event) => void;
}) {
  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={props.onSubmit}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Add Static IPv4 Route</h2>
              <p class="panel-sub">
                Installed with kernel protocol 42 so Klyro can cleanly reconcile without altering host DHCP routes.
              </p>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => props.open.set(false)}
            >
              ✕
            </button>
          </div>
          <div class="grid-2">
            <div class="field">
              <label class="field-label">Destination CIDR</label>
              <input
                class="input mono"
                placeholder="192.168.50.0/24"
                value={props.srDest}
                onInput={(e: Event) =>
                  props.srDest.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
            <div class="field">
              <label class="field-label">Next-Hop Gateway IP</label>
              <input
                class="input mono"
                placeholder="10.42.10.2"
                value={props.srGateway}
                onInput={(e: Event) =>
                  props.srGateway.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
          </div>
          <div class="grid-2">
            <div class="field">
              <label class="field-label">Interface (optional)</label>
              <input
                class="input mono"
                placeholder="br-vlan20"
                value={props.srIface}
                onInput={(e: Event) =>
                  props.srIface.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
            <div class="field">
              <label class="field-label">Metric (optional)</label>
              <input
                class="input mono"
                type="number"
                placeholder="100"
                value={props.srMetric}
                onInput={(e: Event) =>
                  props.srMetric.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
          </div>
          <div class="field">
            <label class="field-label">Comment</label>
            <input
              class="input"
              placeholder="Downstream lab rack"
              value={props.srComment}
              onInput={(e: Event) =>
                props.srComment.set((e.target as HTMLInputElement).value)
              }
            />
          </div>
          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={props.busy}>
              {() => (props.busy() ? "Installing…" : "Install Route")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

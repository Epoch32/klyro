import { For, Show, type WritableSignal } from "@epoch32/visage";
import type { HostInterfaceInfo } from "../../api";
import type { NetworkZone, VlanBridgeConfig } from "../../api/router";
import { Modal } from "../../components/Modal";
import { bindSelectValue } from "../../utils/selectSync";

export function VlanBridgeModal(props: {
  open: WritableSignal<boolean>;
  busy: WritableSignal<boolean>;
  editingVlan: WritableSignal<VlanBridgeConfig | null>;
  mode: WritableSignal<"vlan" | "isolated">;
  name: WritableSignal<string>;
  bridgeName: WritableSignal<string>;
  parentIface: WritableSignal<string>;
  vlanId: WritableSignal<string>;
  cidr: WritableSignal<string>;
  zone: WritableSignal<string>;
  natMasquerade: WritableSignal<boolean>;
  dhcpEnabled: WritableSignal<boolean>;
  dhcpStart: WritableSignal<string>;
  dhcpEnd: WritableSignal<string>;
  dhcpLease: WritableSignal<string>;
  physicalNics: () => HostInterfaceInfo[];
  zones: () => NetworkZone[];
  onSwitchMode: (next: "vlan" | "isolated") => void;
  onSubmit: (e: Event) => void;
}) {
  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={props.onSubmit}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">
                {() =>
                  props.editingVlan()
                    ? `Edit Bridge: ${props.editingVlan()?.bridge_name}`
                    : "Add VLAN or Isolated Bridge"
                }
              </h2>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => props.open.set(false)}
            >
              ✕
            </button>
          </div>

          <Show when={() => !props.editingVlan()}>
            {() => (
              <div class="row" style="gap: 8px">
                <button
                  type="button"
                  class={() =>
                    props.mode() === "vlan" ? "btn btn-primary btn-sm" : "btn btn-sm"
                  }
                  onClick={() => props.onSwitchMode("vlan")}
                >
                  Tagged VLAN
                </button>
                <button
                  type="button"
                  class={() =>
                    props.mode() === "isolated" ? "btn btn-primary btn-sm" : "btn btn-sm"
                  }
                  onClick={() => props.onSwitchMode("isolated")}
                >
                  Isolated Bridge
                </button>
              </div>
            )}
          </Show>

          <div class="grid-2">
            <div class="field">
              <label class="field-label">Display Name</label>
              <input
                class="input"
                placeholder="DMZ VLAN 20"
                value={props.name}
                onInput={(e: Event) =>
                  props.name.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
            <div class="field">
              <label class="field-label">Linux Bridge Name</label>
              <input
                class="input mono"
                placeholder="br-vlan20"
                disabled={() => Boolean(props.editingVlan())}
                value={props.bridgeName}
                onInput={(e: Event) =>
                  props.bridgeName.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
          </div>

          <Show when={() => !props.editingVlan() && props.mode() === "vlan"}>
            {() => (
              <div class="grid-2">
                <div class="field">
                  <label class="field-label">Physical Port</label>
                  <select
                    class="input mono"
                    ref={bindSelectValue(props.parentIface, props.physicalNics)}
                    value={props.parentIface}
                    onChange={(e: Event) =>
                      props.parentIface.set((e.target as HTMLSelectElement).value)
                    }
                  >
                    <option value="">Select port…</option>
                    <For<HostInterfaceInfo>
                      each={props.physicalNics}
                      by={(i) => `${i.name}:${i.state}:${i.ipv4[0] ?? ""}`}
                    >
                      {(i) => (
                        <option value={i.name}>
                          {i.ipv4.length > 0 ? `${i.name} (${i.state} · ${i.ipv4[0]})` : `${i.name} (${i.state})`}
                        </option>
                      )}
                    </For>
                  </select>
                </div>
                <div class="field">
                  <label class="field-label">VLAN ID (1–4094)</label>
                  <input
                    class="input mono"
                    type="number"
                    min="1"
                    max="4094"
                    value={props.vlanId}
                    onInput={(e: Event) => {
                      const v = (e.target as HTMLInputElement).value;
                      props.vlanId.set(v);
                      if (/^\d+$/.test(v)) props.bridgeName.set(`br-vlan${v}`);
                    }}
                  />
                </div>
              </div>
            )}
          </Show>

          <div class="grid-2">
            <div class="field">
              <label class="field-label">Gateway IPv4 CIDR</label>
              <input
                class="input mono"
                placeholder="10.42.20.1/24"
                value={props.cidr}
                onInput={(e: Event) =>
                  props.cidr.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
            <div class="field">
              <label class="field-label">Security Zone</label>
              <select
                class="input"
                ref={bindSelectValue(props.zone, props.zones)}
                value={props.zone}
                onChange={(e: Event) =>
                  props.zone.set((e.target as HTMLSelectElement).value)
                }
              >
                <For<NetworkZone> each={props.zones} by={(z) => `${z.id}:${z.label}`}>
                  {(z) => (
                    <option value={z.id}>
                      {`${z.label} (${z.id})`}
                    </option>
                  )}
                </For>
              </select>
            </div>
          </div>

          <label class="row" style="gap: 8px; cursor: pointer; font-size: 13px">
            <input
              type="checkbox"
              checked={props.natMasquerade}
              onChange={(e: Event) =>
                props.natMasquerade.set((e.target as HTMLInputElement).checked)
              }
            />
            <span>Enable outbound internet access (NAT) for this subnet</span>
          </label>

          <label class="row" style="gap: 8px; cursor: pointer; font-size: 13px">
            <input
              type="checkbox"
              checked={props.dhcpEnabled}
              onChange={(e: Event) =>
                props.dhcpEnabled.set((e.target as HTMLInputElement).checked)
              }
            />
            <span>Enable DHCP &amp; local DNS on this bridge</span>
          </label>

          <Show when={props.dhcpEnabled}>
            {() => (
              <div class="grid-2">
                <div class="field">
                  <label class="field-label">DHCP Start IP (optional — auto upper half)</label>
                  <input
                    class="input mono"
                    placeholder="auto"
                    value={props.dhcpStart}
                    onInput={(e: Event) =>
                      props.dhcpStart.set((e.target as HTMLInputElement).value)
                    }
                  />
                </div>
                <div class="field">
                  <label class="field-label">DHCP End IP &amp; Lease (optional)</label>
                  <div class="row" style="gap: 6px">
                    <input
                      class="input mono"
                      placeholder="auto"
                      value={props.dhcpEnd}
                      onInput={(e: Event) =>
                        props.dhcpEnd.set((e.target as HTMLInputElement).value)
                      }
                    />
                    <input
                      class="input mono"
                      style="max-width: 80px"
                      placeholder="12h"
                      value={props.dhcpLease}
                      onInput={(e: Event) =>
                        props.dhcpLease.set((e.target as HTMLInputElement).value)
                      }
                    />
                  </div>
                </div>
              </div>
            )}
          </Show>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={props.busy}>
              {() =>
                props.busy()
                  ? "Applying…"
                  : props.editingVlan()
                    ? "Save & Apply"
                    : "Create & Apply"
              }
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

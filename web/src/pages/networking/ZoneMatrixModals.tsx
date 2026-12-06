import { For, Show, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Copy, Shield } from "lucide-react";
import type { NetworkZone } from "../../apiRouter";
import { Modal } from "../../components/Modal";
import { networks } from "../../store";

export function ZonePolicyModal(props: {
  open: WritableSignal<boolean>;
  busy: WritableSignal<boolean>;
  zones: () => NetworkZone[];
  fromZone: WritableSignal<string>;
  toZone: WritableSignal<string>;
  ruleAction: WritableSignal<"allow" | "drop" | "established_only">;
  ruleProto: WritableSignal<"any" | "tcp" | "udp" | "both" | "icmp">;
  rulePort: WritableSignal<string>;
  ruleComment: WritableSignal<string>;
  existingWildcardId: () => string | null;
  onQuickSet: (action: "allow" | "drop" | "established_only") => void;
  onClearWildcard: () => void;
  onSubmit: (e: Event) => void;
}) {
  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={props.onSubmit}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Zone Policy Rule</h2>
              <p class="panel-sub">
                Set the base action between two zones or add a specific protocol/port exception.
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
              <label class="field-label">From Zone</label>
              <select
                class="input"
                value={props.fromZone}
                onChange={(e: Event) =>
                  props.fromZone.set((e.target as HTMLSelectElement).value)
                }
              >
                <For<NetworkZone> each={props.zones} by={(z) => z.id}>
                  {(z) => <option value={z.id}>{z.label}</option>}
                </For>
              </select>
            </div>
            <div class="field">
              <label class="field-label">To Zone</label>
              <select
                class="input"
                value={props.toZone}
                onChange={(e: Event) =>
                  props.toZone.set((e.target as HTMLSelectElement).value)
                }
              >
                <For<NetworkZone> each={props.zones} by={(z) => z.id}>
                  {(z) => <option value={z.id}>{z.label}</option>}
                </For>
              </select>
            </div>
          </div>

          <div class="field">
            <label class="field-label">Quick Base Policy (All Traffic)</label>
            <div class="row" style="gap: 8px; flex-wrap: wrap">
              <button
                type="button"
                class="btn btn-sm"
                disabled={props.busy}
                onClick={() => props.onQuickSet("allow")}
              >
                <Shield size={12} /> Allow All
              </button>
              <button
                type="button"
                class="btn btn-sm"
                disabled={props.busy}
                onClick={() => props.onQuickSet("established_only")}
              >
                Established Return Only
              </button>
              <button
                type="button"
                class="btn btn-sm"
                disabled={props.busy}
                onClick={() => props.onQuickSet("drop")}
              >
                Drop All
              </button>
              <Show when={() => Boolean(props.existingWildcardId())}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    disabled={props.busy}
                    onClick={props.onClearWildcard}
                  >
                    Clear to Default
                  </button>
                )}
              </Show>
            </div>
          </div>

          <div class="grid-2">
            <div class="field">
              <label class="field-label">Action</label>
              <select
                class="input"
                value={props.ruleAction}
                onChange={(e: Event) =>
                  props.ruleAction.set((e.target as HTMLSelectElement).value as any)
                }
              >
                <option value="allow">Allow</option>
                <option value="established_only">Established Only (block new)</option>
                <option value="drop">Drop All</option>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Protocol</label>
              <select
                class="input"
                value={props.ruleProto}
                onChange={(e: Event) =>
                  props.ruleProto.set((e.target as HTMLSelectElement).value as any)
                }
              >
                <option value="any">Any (base rule)</option>
                <option value="tcp">TCP</option>
                <option value="udp">UDP</option>
                <option value="both">TCP + UDP</option>
                <option value="icmp">ICMP</option>
              </select>
            </div>
          </div>

          <div class="grid-2">
            <div class="field">
              <label class="field-label">Destination Port (optional)</label>
              <input
                class="input mono"
                placeholder="5432 or 8000-8100"
                value={props.rulePort}
                onInput={(e: Event) =>
                  props.rulePort.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
            <div class="field">
              <label class="field-label">Comment</label>
              <input
                class="input"
                placeholder="Allow DMZ app -> Postgres"
                value={props.ruleComment}
                onInput={(e: Event) =>
                  props.ruleComment.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
          </div>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={props.busy}>
              {() => (props.busy() ? "Applying…" : "Save & Apply")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

export function ZoneEditModal(props: {
  open: WritableSignal<boolean>;
  busy: WritableSignal<boolean>;
  editingZoneId: WritableSignal<string | null>;
  zoneIdInput: WritableSignal<string>;
  zoneLabelInput: WritableSignal<string>;
  zoneDescInput: WritableSignal<string>;
  zoneIfacesInput: WritableSignal<string>;
  onSubmit: (e: Event) => void;
}) {
  const hostIfaceNames = () =>
    networks()
      .interfaces.map((i) => i.name)
      .filter((n) => n !== "lo" && !n.startsWith("veth") && !n.startsWith("nxtap"));

  function toggleIface(iface: string) {
    const current = props
      .zoneIfacesInput()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const exists = current.includes(iface);
    const next = exists ? current.filter((i) => i !== iface) : [...current, iface];
    props.zoneIfacesInput.set(next.join(", "));
  }

  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={props.onSubmit}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">
                {() =>
                  props.editingZoneId()
                    ? `Edit Zone: ${props.editingZoneId()}`
                    : "Create Security Zone"
                }
              </h2>
              <p class="panel-sub">
                Bind Linux interfaces (e.g. enp3s0, br-iot) to a logical firewall zone.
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

          <Show when={() => !props.editingZoneId()}>
            {() => (
              <div class="field">
                <label class="field-label">Zone ID (lowercase slug)</label>
                <input
                  class="input mono"
                  placeholder="iot"
                  value={props.zoneIdInput}
                  onInput={(e: Event) =>
                    props.zoneIdInput.set((e.target as HTMLInputElement).value)
                  }
                />
              </div>
            )}
          </Show>

          <div class="field">
            <label class="field-label">Display Label</label>
            <input
              class="input"
              placeholder="IoT Devices"
              value={props.zoneLabelInput}
              onInput={(e: Event) =>
                props.zoneLabelInput.set((e.target as HTMLInputElement).value)
              }
            />
          </div>

          <div class="field">
            <label class="field-label">Description</label>
            <input
              class="input"
              placeholder="Smart home devices isolated from LAN"
              value={props.zoneDescInput}
              onInput={(e: Event) =>
                props.zoneDescInput.set((e.target as HTMLInputElement).value)
              }
            />
          </div>

          <div class="field">
            <label class="field-label">Explicit Interfaces (comma-separated or click below)</label>
            <input
              class="input mono"
              placeholder="enp3s0, nxbr0"
              value={props.zoneIfacesInput}
              onInput={(e: Event) =>
                props.zoneIfacesInput.set((e.target as HTMLInputElement).value)
              }
            />
            <Show when={() => hostIfaceNames().length > 0}>
              {() => (
                <div class="row" style="gap: 6px; flex-wrap: wrap; margin-top: 6px">
                  <For<string>
                    each={hostIfaceNames}
                    by={(n) => `${n}:${props.zoneIfacesInput()}`}
                  >
                    {(iface) => {
                      const active = props
                        .zoneIfacesInput()
                        .split(",")
                        .map((s) => s.trim())
                        .includes(iface);
                      return (
                        <button
                          type="button"
                          class={active ? "btn btn-primary btn-sm mono" : "btn btn-sm mono"}
                          style="font-size: 11px; padding: 2px 8px"
                          onClick={() => toggleIface(iface)}
                        >
                          {iface}
                        </button>
                      );
                    }}
                  </For>
                </div>
              )}
            </Show>
          </div>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={props.busy}>
              {() => (props.busy() ? "Saving…" : "Save Zone")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

export function NftPreviewModal(props: {
  open: WritableSignal<boolean>;
  script: () => string;
}) {
  async function copyNft() {
    try {
      await navigator.clipboard.writeText(props.script());
      toast.success("Copied nftables ruleset to clipboard");
    } catch {
      toast.error("Failed to copy to clipboard");
    }
  }

  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)} size="wide">
      {() => (
        <div class="dialog-form">
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Generated nftables Ruleset (klyro_router)</h2>
              <p class="panel-sub">
                Isolated forward filter (priority 5) and NAT postrouting (priority 105) compiled from your zones, VLANs, and PBR kill-switches.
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
          <pre
            class="mono"
            style="margin: 0; padding: 14px; font-size: 12px; max-height: 420px; overflow: auto; background: var(--surface-2); border-radius: 8px; color: var(--fg)"
          >
            {() => props.script() || "# No active router nftables rules"}
          </pre>
          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => void copyNft()}>
              <Copy size={13} />
              <span>Copy Ruleset</span>
            </button>
            <button
              type="button"
              class="btn btn-primary"
              onClick={() => props.open.set(false)}
            >
              Done
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

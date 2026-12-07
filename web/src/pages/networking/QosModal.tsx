import { For, type WritableSignal } from "@epoch32/visage";
import { Modal } from "../../components/Modal";

const SPEED_PRESETS = [50, 100, 250, 500, 1000];

export function QosShaperModal(props: {
  open: WritableSignal<boolean>;
  busy: WritableSignal<boolean>;
  interfaces: () => string[];
  iface: WritableSignal<string>;
  bandwidthMbps: WritableSignal<string>;
  diffserv: WritableSignal<string>;
  natAware: WritableSignal<boolean>;
  ackFilter: WritableSignal<boolean>;
  wash: WritableSignal<boolean>;
  comment: WritableSignal<string>;
  onSubmit: (e: Event) => void;
}) {
  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={props.onSubmit}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Add CAKE QoS Shaper</h2>
              <p class="panel-sub">
                Attaches Linux `tc cake` anti-bufferbloat shaping to a WAN NIC, VLAN bridge, or VPN interface.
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
              <label class="field-label">Interface</label>
              <select
                class="input mono"
                value={props.iface}
                onChange={(e: Event) =>
                  props.iface.set((e.target as HTMLSelectElement).value)
                }
              >
                <option value="">Select interface…</option>
                <For<string> each={props.interfaces} by={(i) => i}>
                  {(name) => <option value={name}>{name}</option>}
                </For>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Bandwidth Cap (Mbps)</label>
              <input
                class="input mono"
                type="number"
                min="1"
                max="100000"
                placeholder="250"
                value={props.bandwidthMbps}
                onInput={(e: Event) =>
                  props.bandwidthMbps.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
          </div>

          <div class="row" style="gap: 6px; flex-wrap: wrap">
            {SPEED_PRESETS.map((mbps) => (
              <button
                type="button"
                class={() =>
                  props.bandwidthMbps() === String(mbps)
                    ? "btn btn-primary btn-sm mono"
                    : "btn btn-sm mono"
                }
                style="font-size: 11px; padding: 2px 8px"
                onClick={() => props.bandwidthMbps.set(String(mbps))}
              >
                {`${mbps} Mbps`}
              </button>
            ))}
          </div>

          <div class="grid-2">
            <div class="field">
              <label class="field-label">DiffServ Priority Mode</label>
              <select
                class="input"
                value={props.diffserv}
                onChange={(e: Event) =>
                  props.diffserv.set((e.target as HTMLSelectElement).value)
                }
              >
                <option value="diffserv4">diffserv4 (Voice / Video / Best Effort / Bulk)</option>
                <option value="diffserv3">diffserv3 (Voice / Best Effort / Bulk)</option>
                <option value="diffserv8">diffserv8 (8 DSCP tins)</option>
                <option value="besteffort">besteffort (Fair queue only)</option>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Comment</label>
              <input
                class="input"
                placeholder="Cap lab downloads / WAN upload"
                value={props.comment}
                onInput={(e: Event) =>
                  props.comment.set((e.target as HTMLInputElement).value)
                }
              />
            </div>
          </div>

          <label class="row" style="gap: 8px; cursor: pointer; font-size: 13px">
            <input
              type="checkbox"
              checked={props.natAware}
              onChange={(e: Event) =>
                props.natAware.set((e.target as HTMLInputElement).checked)
              }
            />
            <span>NAT-aware host fairness (`nat` — prevents one LAN host from starving others)</span>
          </label>

          <label class="row" style="gap: 8px; cursor: pointer; font-size: 13px">
            <input
              type="checkbox"
              checked={props.ackFilter}
              onChange={(e: Event) =>
                props.ackFilter.set((e.target as HTMLInputElement).checked)
              }
            />
            <span>TCP ACK filter (`ack-filter` — helps asymmetric cable/DSL uplinks)</span>
          </label>

          <label class="row" style="gap: 8px; cursor: pointer; font-size: 13px">
            <input
              type="checkbox"
              checked={props.wash}
              onChange={(e: Event) =>
                props.wash.set((e.target as HTMLInputElement).checked)
              }
            />
            <span>Clear DSCP marks on egress (`wash`)</span>
          </label>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={props.busy}>
              {() => (props.busy() ? "Applying…" : "Apply CAKE QoS")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

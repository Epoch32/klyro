import { computed, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { Network, Plus, X } from "lucide-react";

export function ExtraNetworksPicker(props: {
  primaryNetwork: () => string;
  extraNetworks: WritableSignal<string[]>;
  choices: () => string[];
}) {
  const pending = signal("");

  const available = computed<string[]>(() => {
    const used = new Set([props.primaryNetwork().trim(), ...props.extraNetworks()]);
    return props.choices().filter((n) => !used.has(n));
  });

  function addSelected() {
    const pick = pending().trim() || available()[0] || "";
    if (!pick) return;
    if (pick === props.primaryNetwork().trim() || props.extraNetworks().includes(pick)) return;
    props.extraNetworks.update((cur) => [...cur, pick]);
    pending.set("");
  }

  function removeNet(name: string) {
    props.extraNetworks.update((cur) => cur.filter((n) => n !== name));
  }

  return (
    <div class="field" style="gap: 8px">
      <label class="field-label">Additional SDN / VLAN Interfaces (Multi-NIC)</label>
      <Show when={() => props.extraNetworks().length > 0}>
        {() => (
          <div class="row" style="gap: 6px; flex-wrap: wrap">
            <For<string> each={props.extraNetworks} by={(n) => n}>
              {(netName) => (
                <span class="badge badge-accent mono" style="gap: 6px; padding: 4px 8px">
                  <Network size={11} />
                  <span>{netName}</span>
                  <button
                    type="button"
                    class="btn btn-ghost btn-icon"
                    style="padding: 0; width: 16px; height: 16px"
                    title={`Detach ${netName}`}
                    onClick={() => removeNet(netName)}
                  >
                    <X size={11} />
                  </button>
                </span>
              )}
            </For>
          </div>
        )}
      </Show>
      <Show
        when={() => available().length > 0}
        fallback={
          <span class="panel-sub">
            {() =>
              props.extraNetworks().length > 0
                ? "All configured SDN / VLAN networks are already attached."
                : "Create additional SDNs or VLAN bridges in Networking to attach multiple NICs."
            }
          </span>
        }
      >
        {() => (
          <div class="row" style="gap: 8px; align-items: center">
            <select
              class="input mono"
              style="flex: 1"
              value={() => pending() || available()[0] || ""}
              onChange={(e: Event) => pending.set((e.target as HTMLSelectElement).value)}
            >
              <For<string> each={available} by={(n) => n}>
                {(n) => <option value={n}>{n}</option>}
              </For>
            </select>
            <button type="button" class="btn btn-sm" onClick={addSelected}>
              <Plus size={12} />
              <span>Attach SDN</span>
            </button>
          </div>
        )}
      </Show>
      <span class="panel-sub">
        Saving configuration hot-plugs or unplugs extra SDN NICs live on running VMs and LXCs
        without restarting.
      </span>
    </div>
  );
}

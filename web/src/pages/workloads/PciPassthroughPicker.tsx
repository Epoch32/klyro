import { computed, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { Cpu, Plus, X } from "lucide-react";
import { api, type HostPciSnapshot, type PciDeviceInfo } from "../../api";
import { bindSelectValue } from "../../utils/selectSync";

export function PciPassthroughPicker(props: { selected: WritableSignal<string[]> }) {
  const snap = signal<HostPciSnapshot | null>(null);
  const pickAddr = signal("");
  const manualAddr = signal("");

  async function loadPci() {
    try {
      const data = await api.listHostPci();
      snap.set(data);
    } catch {
      // ignore
    }
  }
  void loadPci();

  const available = computed<PciDeviceInfo[]>(() => {
    const chosen = new Set(props.selected());
    return (snap()?.devices ?? []).filter((d) => !chosen.has(d.address));
  });

  function addDevice(addr: string) {
    const clean = addr.trim().toLowerCase();
    if (!clean) return;
    if (!props.selected().includes(clean)) {
      props.selected.set([...props.selected(), clean]);
    }
    pickAddr.set("");
    manualAddr.set("");
  }

  function removeDevice(addr: string) {
    props.selected.set(props.selected().filter((a) => a !== addr));
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 10px; padding-top: 8px; border-top: 1px solid var(--border)">
      <div class="row" style="justify-content: space-between; gap: 8px">
        <div class="row" style="gap: 6px">
          <Cpu size={13} color="#b4a7e8" />
          <label class="field-label" style="margin: 0">
            Hardware Passthrough (GPU / USB / PCIe)
          </label>
        </div>
        <Show when={() => snap() !== null}>
          {() => (
            <span class={() => (snap()?.iommu_enabled ? "badge badge-sage" : "badge badge-muted")}>
              {() => (snap()?.iommu_enabled ? "IOMMU active" : "IOMMU inactive")}
            </span>
          )}
        </Show>
      </div>

      <div class="field-row" style="align-items: flex-end">
        <Show
          when={() => available().length > 0}
          fallback={
            <div class="field">
              <input
                class="input mono"
                placeholder="0000:01:00.0"
                value={manualAddr}
                onInput={(e: Event) => manualAddr.set((e.target as HTMLInputElement).value)}
              />
            </div>
          }
        >
          {() => (
            <div class="field">
              <select
                class="input mono"
                ref={bindSelectValue(pickAddr, available)}
                value={pickAddr}
                onChange={(e: Event) => pickAddr.set((e.target as HTMLSelectElement).value)}
              >
                <option value="">Select host PCIe device…</option>
                <For<PciDeviceInfo>
                  each={available}
                  by={(d) => `${d.address}:${d.vfio_bound}:${d.iommu_group ?? ""}`}
                >
                  {(d) => (
                    <option value={d.address}>
                      {`${d.address} · ${d.description}${d.vfio_bound ? " [vfio-pci]" : ""}${d.iommu_group !== null ? ` (IOMMU ${d.iommu_group})` : ""}`}
                    </option>
                  )}
                </For>
              </select>
            </div>
          )}
        </Show>
        <button
          type="button"
          class="btn btn-sm"
          onClick={() => addDevice(pickAddr() || manualAddr())}
        >
          <Plus size={12} />
          <span>Attach PCI</span>
        </button>
      </div>

      <Show when={() => props.selected().length > 0}>
        {() => (
          <div class="row" style="gap: 6px; flex-wrap: wrap">
            <For<string> each={props.selected} by={(a) => a}>
              {(addr) => (
                <span class="badge badge-accent mono" style="gap: 6px">
                  <span>{addr}</span>
                  <button
                    type="button"
                    aria-label={`Remove ${addr}`}
                    style="background: none; border: none; color: inherit; cursor: pointer; padding: 0; display: inline-flex"
                    onClick={() => removeDevice(addr)}
                  >
                    <X size={11} />
                  </button>
                </span>
              )}
            </For>
          </div>
        )}
      </Show>
    </div>
  );
}

import { computed, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Disc, Eject, Loader2 } from "lucide-react";
import { workloadExtrasApi } from "../../api/workloadExtras";
import { canOperate, refreshCore, storage } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";

export function VmBootIsoCard(props: {
  workloadId: string;
  bootOrder: WritableSignal<string>;
  macAddress: WritableSignal<string>;
  currentMac: () => string;
  attachedIso: () => string | null;
  isRunning: () => boolean;
  onMutated: () => Promise<void>;
}) {
  const selectedIso = signal("");
  const busy = signal(false);

  const isoChoices = computed<string[]>(() => {
    const out = new Set<string>();
    const cur = props.attachedIso()?.trim();
    if (cur) out.add(cur);
    for (const img of storage().local_images) {
      if (img.kind === "iso" || img.name.toLowerCase().endsWith(".iso")) {
        out.add(img.name);
      }
    }
    return Array.from(out);
  });

  async function mountOrSwapIso() {
    const iso = selectedIso().trim() || isoChoices()[0] || "";
    if (!iso) {
      toast.error("Download or upload an ISO image in Storage & Images first");
      return;
    }
    busy.set(true);
    try {
      const res = await workloadExtrasApi.setVmIso(props.workloadId, {
        iso,
        boot_order: props.bootOrder()
      });
      await props.onMutated();
      await refreshCore();
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Failed to mount ISO");
    } finally {
      busy.set(false);
    }
  }

  async function ejectIso() {
    busy.set(true);
    try {
      const res = await workloadExtrasApi.setVmIso(props.workloadId, {
        iso: null,
        boot_order: "disk_first"
      });
      props.bootOrder.set("disk_first");
      await props.onMutated();
      await refreshCore();
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Failed to eject ISO");
    } finally {
      busy.set(false);
    }
  }

  return (
    <section class="panel" style="display: flex; flex-direction: column; gap: 14px">
      <div class="panel-header" style="flex-wrap: wrap; gap: 8px">
        <div class="row" style="gap: 8px">
          <Disc size={14} color="#7dd3fc" />
          <div class="panel-title">Boot Order, Optical Drive (ISO) &amp; Identity</div>
        </div>
        <span class={() => (props.attachedIso() ? "badge badge-accent mono" : "badge badge-muted")}>
          {() => (props.attachedIso() ? props.attachedIso()! : "Empty tray")}
        </span>
      </div>

      <div class="field-row">
        <div class="field">
          <label class="field-label">Boot Order</label>
          <select
            class="input"
            ref={bindSelectValue(props.bootOrder)}
            value={props.bootOrder}
            onChange={(e: Event) => props.bootOrder.set((e.target as HTMLSelectElement).value)}
          >
            <option value="disk_first">Disk First (default)</option>
            <option value="cdrom_first">CD-ROM / ISO First</option>
            <option value="network_first">Network PXE First</option>
          </select>
        </div>
        <div class="field">
          <label class="field-label">Custom Primary MAC Address</label>
          <input
            class="input mono"
            placeholder={() =>
              props.currentMac() ? `Auto: ${props.currentMac()}` : "Leave blank for deterministic MAC"
            }
            value={props.macAddress}
            onInput={(e: Event) => props.macAddress.set((e.target as HTMLInputElement).value)}
          />
        </div>
      </div>

      <Show when={canOperate}>
        {() => (
          <div class="field-row" style="align-items: flex-end">
            <div class="field">
              <label class="field-label">
                {() =>
                  props.isRunning()
                    ? "Optical Drive (Live ISO Mount / Swap)"
                    : "Optical Drive (ISO for Next Boot)"
                }
              </label>
              <select
                class="input mono"
                ref={bindSelectValue(selectedIso, isoChoices)}
                value={selectedIso}
                onChange={(e: Event) => selectedIso.set((e.target as HTMLSelectElement).value)}
              >
                <For<string> each={isoChoices} by={(x) => x}>
                  {(x) => <option value={x}>{x}</option>}
                </For>
              </select>
            </div>
            <button
              type="button"
              class="btn btn-sm"
              disabled={() => busy() || isoChoices().length === 0}
              onClick={() => void mountOrSwapIso()}
            >
              {() => (busy() ? <Loader2 size={12} class="spin" /> : <Disc size={12} />)}
              <span>{() => (props.attachedIso() ? "Swap ISO" : "Mount ISO")}</span>
            </button>
            <Show when={() => Boolean(props.attachedIso())}>
              {() => (
                <button
                  type="button"
                  class="btn btn-danger btn-sm"
                  disabled={busy}
                  onClick={() => void ejectIso()}
                >
                  <Eject size={12} />
                  <span>Eject ISO</span>
                </button>
              )}
            </Show>
          </div>
        )}
      </Show>
    </section>
  );
}

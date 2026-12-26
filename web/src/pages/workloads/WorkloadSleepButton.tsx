import { Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Loader2, Moon, SlidersHorizontal, Zap } from "lucide-react";
import { workloadExtrasApi } from "../../api/workloadExtras";
import { Modal } from "../../components/Modal";
import { runWorkloadAction, workloadBusy } from "../../store";

export const MAX_VM_SLEEP_BYTES = 8 * 1024 * 1024 * 1024;

export function isSleepBlockedByMemory(kind?: string, memoryBytes?: number): boolean {
  return Boolean(kind?.startsWith("vm") && (memoryBytes ?? 0) > MAX_VM_SLEEP_BYTES);
}

export function WorkloadSleepButton(props: {
  workloadId: string;
  state: () => string | undefined;
  kind?: () => string | undefined;
  memoryBytes?: () => number | undefined;
  onDone?: () => Promise<void>;
}) {
  const cfgOpen = signal(false);
  const wakeOnPacket = signal(true);
  const idleSleepMins = signal("0");
  const cfgBusy = signal(false);

  const overMemLimit = () =>
    isSleepBlockedByMemory(props.kind?.(), props.memoryBytes?.());

  async function trigger(action: "sleep" | "wake") {
    await runWorkloadAction(props.workloadId, action);
    if (props.onDone) await props.onDone();
  }

  async function openPolicyModal() {
    cfgBusy.set(true);
    cfgOpen.set(true);
    try {
      const p = await workloadExtrasApi.getSleepPolicy(props.workloadId);
      wakeOnPacket.set(Boolean(p.wake_on_packet));
      idleSleepMins.set(String(p.idle_sleep_mins ?? 0));
    } catch {
      wakeOnPacket.set(true);
      idleSleepMins.set("0");
    } finally {
      cfgBusy.set(false);
    }
  }

  async function savePolicy(e: Event) {
    e.preventDefault();
    cfgBusy.set(true);
    try {
      const mins = Number(idleSleepMins());
      await workloadExtrasApi.updateSleepPolicy(props.workloadId, {
        wake_on_packet: wakeOnPacket(),
        idle_sleep_mins: mins > 0 ? mins : null
      });
      cfgOpen.set(false);
      toast.success(`Updated sleep policy for '${props.workloadId}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update sleep policy");
    } finally {
      cfgBusy.set(false);
    }
  }

  return (
    <>
      <Show when={() => props.state() === "running" && !overMemLimit()}>
        {() => (
          <button
            type="button"
            class="btn btn-sm"
            disabled={() => Boolean(workloadBusy()[props.workloadId])}
            title="Suspend to disk/RAM and free host memory"
            onClick={() => void trigger("sleep")}
          >
            {() =>
              workloadBusy()[props.workloadId] === "sleep" ? (
                <Loader2 size={12} class="spin" />
              ) : (
                <Moon size={12} />
              )
            }
            <span>{() => (workloadBusy()[props.workloadId] === "sleep" ? "Sleeping…" : "Sleep")}</span>
          </button>
        )}
      </Show>
      <Show when={() => props.state() === "sleeping"}>
        {() => (
          <button
            type="button"
            class="btn btn-primary btn-sm"
            disabled={() => Boolean(workloadBusy()[props.workloadId])}
            title="Wake workload from sleep"
            onClick={() => void trigger("wake")}
          >
            {() =>
              workloadBusy()[props.workloadId] === "wake" ? (
                <Loader2 size={12} class="spin" />
              ) : (
                <Zap size={12} />
              )
            }
            <span>{() => (workloadBusy()[props.workloadId] === "wake" ? "Waking…" : "Wake")}</span>
          </button>
        )}
      </Show>
      <Show when={() => !overMemLimit()}>
        {() => (
          <button
            type="button"
            class="btn btn-sm"
            title="Configure Wake-on-Ping / Wake-on-Packet & Idle Auto-Sleep"
            onClick={() => void openPolicyModal()}
          >
            <SlidersHorizontal size={12} />
            <span>Sleep Policy</span>
          </button>
        )}
      </Show>

      <Modal open={cfgOpen} onOpenChange={(v) => cfgOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void savePolicy(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">{`Sleep & Wake Policy — ${props.workloadId}`}</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => cfgOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                class="row-check"
                checked={wakeOnPacket}
                onChange={(e: Event) =>
                  wakeOnPacket.set((e.target as HTMLInputElement).checked)
                }
              />
              <div>
                <div style="font-weight: 600">Wake on Ping &amp; Network Traffic</div>
                <div class="panel-sub">
                  Automatically wake this workload when any host or VM sends an ICMP ping, ARP,
                  TCP SYN, or UDP packet to its SDN IP.
                </div>
              </div>
            </label>

            <div class="field">
              <label class="field-label">Auto-sleep after network idle</label>
              <select
                class="select"
                value={idleSleepMins}
                onChange={(e: Event) =>
                  idleSleepMins.set((e.target as HTMLSelectElement).value)
                }
              >
                <option value="0">Never (manual sleep only)</option>
                <option value="5">5 minutes idle</option>
                <option value="15">15 minutes idle</option>
                <option value="30">30 minutes idle</option>
                <option value="60">60 minutes idle</option>
                <option value="120">2 hours idle</option>
              </select>
            </div>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => cfgOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={cfgBusy}>
                {() => (cfgBusy() ? "Saving…" : "Save Policy")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}

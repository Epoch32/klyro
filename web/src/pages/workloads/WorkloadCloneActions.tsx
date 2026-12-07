import { computed, For, Show, signal } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { Copy, Loader2, Save } from "lucide-react";
import type { SdnNetworkInfo, WorkloadInspect } from "../../api";
import { workloadExtrasApi } from "../../apiWorkloadExtras";
import { Modal } from "../../components/Modal";
import { canOperate, fmtMem, isAdmin, networks, refreshCore } from "../../store";

export function WorkloadCloneActions(props: {
  workloadId: string;
  inspected: () => WorkloadInspect | null;
}) {
  const navigate = useNavigate();

  const cloneOpen = signal(false);
  const cloneBusy = signal(false);
  const newId = signal("");
  const targetNetwork = signal("");
  const dnsName = signal("");
  const startNow = signal(false);

  const tplOpen = signal(false);
  const tplBusy = signal(false);
  const tplName = signal("");
  const tplOverwrite = signal(false);

  const isVm = computed(() => Boolean(props.inspected()?.workload.kind.startsWith("vm")));
  const netList = computed<SdnNetworkInfo[]>(() => networks().networks);

  function openClone() {
    newId.set(`${props.workloadId}-clone`);
    targetNetwork.set(props.inspected()?.network || "");
    dnsName.set("");
    startNow.set(false);
    cloneOpen.set(true);
  }

  function openTemplate() {
    tplName.set(`${props.workloadId}-golden`);
    tplOverwrite.set(false);
    tplOpen.set(true);
  }

  async function submitClone(e: Event) {
    e.preventDefault();
    const id = newId().trim();
    if (!id) {
      toast.error("Enter a new workload ID");
      return;
    }
    cloneBusy.set(true);
    try {
      const res = await workloadExtrasApi.cloneWorkload(props.workloadId, {
        new_id: id,
        network: targetNetwork().trim() || undefined,
        dns_name: dnsName().trim() || undefined,
        start_now: startNow()
      });
      cloneOpen.set(false);
      await refreshCore();
      toast.success(
        res.disk_cloned
          ? `${res.message} (instant CoW disk clone)`
          : res.message
      );
      navigate(`/workloads/${encodeURIComponent(res.new_id)}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to clone workload");
    } finally {
      cloneBusy.set(false);
    }
  }

  async function submitTemplate(e: Event) {
    e.preventDefault();
    const name = tplName().trim();
    if (!name) {
      toast.error("Enter a template name");
      return;
    }
    tplBusy.set(true);
    try {
      const res = await workloadExtrasApi.saveTemplate(props.workloadId, {
        template_name: name,
        overwrite: tplOverwrite()
      });
      tplOpen.set(false);
      await refreshCore();
      toast.success(`${res.message} (${fmtMem(res.size_bytes)})`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to save golden template");
    } finally {
      tplBusy.set(false);
    }
  }

  return (
    <>
      <Show when={canOperate}>
        {() => (
          <button type="button" class="btn btn-sm" onClick={openClone}>
            <Copy size={12} />
            <span>Clone</span>
          </button>
        )}
      </Show>

      <Show when={() => isAdmin() && isVm()}>
        {() => (
          <button type="button" class="btn btn-sm" onClick={openTemplate}>
            <Save size={12} />
            <span>Save Template</span>
          </button>
        )}
      </Show>

      <Modal open={cloneOpen} onOpenChange={(v) => cloneOpen.set(v)} size="md">
        {() => (
          <form class="dialog-form" onSubmit={(e) => void submitClone(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Instant CoW Clone</h2>
                <p class="panel-sub" style="margin-top: 4px">
                  {"Creates a copy-on-write clone of "}
                  <span class="mono">{props.workloadId}</span>
                  {" with a fresh SDN IP lease, MAC address, and Cloud-Init hostname."}
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => cloneOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field">
              <label class="field-label">New Workload ID</label>
              <input
                class="input mono"
                required
                placeholder={`${props.workloadId}-clone`}
                value={newId}
                onInput={(e: Event) => newId.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="field">
              <label class="field-label">Target SDN / VLAN Network</label>
              <select
                class="input mono"
                value={targetNetwork}
                onChange={(e: Event) => targetNetwork.set((e.target as HTMLSelectElement).value)}
              >
                <option value="">Keep source network</option>
                <For<SdnNetworkInfo> each={netList} by={(n) => n.name}>
                  {(n) => (
                    <option
                      value={`sdn.${n.name}`}
                      selected={() => targetNetwork() === `sdn.${n.name}`}
                    >
                      {`sdn.${n.name} (${n.cidr})`}
                    </option>
                  )}
                </For>
              </select>
            </div>

            <div class="field">
              <label class="field-label">Split-DNS Hostname (optional)</label>
              <input
                class="input mono"
                placeholder="e.g. app-staging"
                value={dnsName}
                onInput={(e: Event) => dnsName.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                checked={startNow}
                onChange={(e: Event) => startNow.set((e.target as HTMLInputElement).checked)}
              />
              <span class="panel-sub">Start cloned workload immediately after creation</span>
            </label>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => cloneOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={cloneBusy}>
                {() => (cloneBusy() ? <Loader2 size={12} class="spin" /> : <Copy size={12} />)}
                <span>{() => (cloneBusy() ? "Cloning…" : "Clone Workload")}</span>
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={tplOpen} onOpenChange={(v) => tplOpen.set(v)} size="sm">
        {() => (
          <form class="dialog-form" onSubmit={(e) => void submitTemplate(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Save Golden VM Template</h2>
                <p class="panel-sub" style="margin-top: 4px">
                  {"Exports the root disk of "}
                  <span class="mono">{props.workloadId}</span>
                  {" via CoW into local images so you can launch new VMs from it in "}
                  <strong>Create Workload</strong>
                  {"."}
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => tplOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field">
              <label class="field-label">Template Name</label>
              <input
                class="input mono"
                required
                placeholder="arch-xfce-golden"
                value={tplName}
                onInput={(e: Event) => tplName.set((e.target as HTMLInputElement).value)}
              />
              <span class="panel-sub">
                {"Saved as "}
                <span class="mono">{() => `${tplName().trim() || "template"}.raw`}</span>
                {" in Storage & Images."}
              </span>
            </div>

            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                checked={tplOverwrite}
                onChange={(e: Event) => tplOverwrite.set((e.target as HTMLInputElement).checked)}
              />
              <span class="panel-sub">Overwrite existing template with the same name</span>
            </label>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => tplOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={tplBusy}>
                {() => (tplBusy() ? <Loader2 size={12} class="spin" /> : <Save size={12} />)}
                <span>{() => (tplBusy() ? "Exporting…" : "Save Template")}</span>
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}

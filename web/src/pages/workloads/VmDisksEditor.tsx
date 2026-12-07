import { computed, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { HardDrive, Plus, Trash2 } from "lucide-react";
import type { WorkloadDiskInfo } from "../../api";
import { canOperate, offloads, storage } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";

export function VmDisksEditor(props: { disks: WritableSignal<WorkloadDiskInfo[]> }) {
  const mode = signal<"managed" | "iso" | "custom">("managed");
  const diskName = signal("data0");
  const diskSizeGib = signal("20");
  const selectedIso = signal("");
  const customSource = signal("");
  const diskBus = signal<"virtio_blk" | "nvme" | "scsi">("virtio_blk");

  const isoChoices = computed<string[]>(() => {
    const out: string[] = [];
    for (const img of storage().local_images) {
      if (img.kind === "iso" || img.kind === "vm-image") out.push(img.name);
    }
    return out;
  });

  const blockOffloadHint = computed(() => {
    const ublk = offloads().routes.find((r) => r.engine === "block" || r.engine === "ublk");
    return ublk ? `offload.${ublk.id}` : "zfs://tank/vm_data or /dev/zvol/...";
  });

  function addDisk() {
    const name = diskName().trim().toLowerCase().replace(/[^a-z0-9_-]/g, "_");
    if (!name) {
      toast.error("Disk name is required (e.g. data0, archive)");
      return;
    }
    if (props.disks().some((d) => d.name === name)) {
      toast.error(`Disk '${name}' is already attached`);
      return;
    }

    let source = "managed";
    let size: string | null = null;
    if (mode() === "managed") {
      const gib = Math.max(1, Number(diskSizeGib()) || 20);
      size = `${gib}GiB`;
    } else if (mode() === "iso") {
      source = selectedIso().trim() || isoChoices()[0] || "";
      if (!source) {
        toast.error("Select a local ISO / image first");
        return;
      }
    } else {
      source = customSource().trim();
      if (!source) {
        toast.error("Enter a ZFS, LVM, offload, or host path source");
        return;
      }
    }

    props.disks.set([
      ...props.disks(),
      { name, source, size, bus: diskBus() }
    ]);
    diskName.set(`data${props.disks().length}`);
    customSource.set("");
  }

  function removeDisk(name: string) {
    props.disks.set(props.disks().filter((d) => d.name !== name));
  }

  return (
    <section class="panel" style="display: flex; flex-direction: column; gap: 14px">
      <div class="panel-header">
        <div class="row" style="gap: 8px">
          <HardDrive size={14} color="#b4a7e8" />
          <div class="panel-title">Attached VM Data Disks &amp; Volumes</div>
        </div>
      </div>

      <Show when={canOperate}>
        {() => (
          <div class="field-row" style="align-items: flex-end">
            <div class="field" style="max-width: 140px">
              <label class="field-label">Disk Name</label>
              <input
                class="input mono"
                placeholder="data0"
                value={diskName}
                onInput={(e: Event) => diskName.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field" style="max-width: 185px">
              <label class="field-label">Volume Type</label>
              <select
                class="input"
                value={mode}
                onChange={(e: Event) =>
                  mode.set((e.target as HTMLSelectElement).value as "managed" | "iso" | "custom")
                }
              >
                <option value="managed">Managed Raw Disk</option>
                <option value="iso">Local Image / ISO</option>
                <option value="custom">ZFS / LVM / Offload</option>
              </select>
            </div>
            <Show when={() => mode() === "managed"}>
              {() => (
                <div class="field" style="max-width: 120px">
                  <label class="field-label">Size (GiB)</label>
                  <input
                    class="input mono"
                    type="number"
                    min={1}
                    max={65536}
                    value={diskSizeGib}
                    onInput={(e: Event) => diskSizeGib.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              )}
            </Show>
            <Show when={() => mode() === "iso"}>
              {() => (
                <div class="field">
                  <label class="field-label">Image / ISO</label>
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
              )}
            </Show>
            <Show when={() => mode() === "custom"}>
              {() => (
                <div class="field">
                  <label class="field-label">Source URI / Path</label>
                  <input
                    class="input mono"
                    placeholder={blockOffloadHint}
                    value={customSource}
                    onInput={(e: Event) => customSource.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              )}
            </Show>
            <div class="field" style="max-width: 130px">
              <label class="field-label">Bus</label>
              <select
                class="input"
                value={diskBus}
                onChange={(e: Event) =>
                  diskBus.set(
                    (e.target as HTMLSelectElement).value as "virtio_blk" | "nvme" | "scsi"
                  )
                }
              >
                <option value="virtio_blk">VirtIO-Blk</option>
                <option value="nvme">NVMe</option>
                <option value="scsi">SCSI</option>
              </select>
            </div>
            <button type="button" class="btn btn-sm" onClick={addDisk}>
              <Plus size={12} />
              <span>Attach Disk</span>
            </button>
          </div>
        )}
      </Show>

      <div class="table-shell">
        <table>
          <thead>
            <tr>
              <th>Name</th>
              <th>Source</th>
              <th>Size</th>
              <th>Bus</th>
              <th style="width: 64px; text-align: right">Action</th>
            </tr>
          </thead>
          <tbody>
            <For<WorkloadDiskInfo>
              each={props.disks}
              by={(d) => `${d.name}:${d.source}:${d.size ?? ""}:${d.bus}:${canOperate()}`}
              fallback={
                <tr>
                  <td colSpan={5}>
                    <div class="empty">No extra data disks attached.</div>
                  </td>
                </tr>
              }
            >
              {(d) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {d.name}
                  </td>
                  <td class="mono">{d.source === "managed" ? "Auto-provisioned raw image" : d.source}</td>
                  <td class="mono">{d.size || "—"}</td>
                  <td>
                    <span class="badge badge-muted mono">{d.bus}</span>
                  </td>
                  <td style="text-align: right">
                    <Show when={canOperate}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          style="color: var(--rose)"
                          title="Detach disk"
                          onClick={() => removeDisk(d.name)}
                        >
                          <Trash2 size={13} />
                        </button>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </div>
    </section>
  );
}

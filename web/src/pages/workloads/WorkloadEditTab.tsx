import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { FolderPlus, Loader2, Plus, Trash2 } from "lucide-react";
import {
  api,
  type OffloadRouteInfo,
  type WorkloadDiskInfo,
  type WorkloadInspect,
  type WorkloadMount
} from "../../api";
import { workloadExtrasApi } from "../../api/workloadExtras";
import { canOperate, fmtMem, networks, offloads, refreshCore, storage } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";
import { ExtraNetworksPicker } from "./ExtraNetworksPicker";
import { PciPassthroughPicker } from "./PciPassthroughPicker";
import { VmBootIsoCard } from "./VmBootIsoCard";
import { VmDisksEditor } from "./VmDisksEditor";

function formatMemoryInput(bytes: number): string {
  const gib = bytes / (1024 * 1024 * 1024);
  return Number.isInteger(gib) && gib >= 1 ? `${gib}GiB` : `${Math.round(bytes / (1024 * 1024))}MiB`;
}

export function WorkloadEditTab({
  workloadId,
  inspected,
  onSaved
}: {
  workloadId: string;
  inspected: ReturnType<typeof signal<WorkloadInspect | null>>;
  onSaved: () => Promise<void>;
}) {
  const vcpus = signal("2");
  const memory = signal("2GiB");
  const vmm = signal("cloud_hypervisor");
  const image = signal("");
  const network = signal("sdn.default");
  const extraNetworks = signal<string[]>([]);
  const dnsName = signal("");
  const startOnBoot = signal(false);
  const restartPolicy = signal("unless_stopped");
  const diskGrowGib = signal("");
  const envText = signal("");
  const mounts = signal<WorkloadMount[]>([]);
  const disks = signal<WorkloadDiskInfo[]>([]);
  const pciPassthrough = signal<string[]>([]);
  const bootOrder = signal("disk_first");
  const macAddress = signal("");

  // Quick-add mount bar
  const newMountSourceType = signal<"offload" | "host">("offload");
  const newMountRoute = signal("");
  const newMountHostPath = signal("");
  const newMountGuestPath = signal("/mnt/cloud");
  const newMountMode = signal<"rw" | "ro">("rw");
  const busy = signal(false);
  const quickShareBusy = signal(false);
  let lastHydrated: WorkloadInspect | null = null;

  const s3Routes = computed<OffloadRouteInfo[]>(() =>
    offloads().routes.filter((r) => r.engine === "s3")
  );
  const isVm = computed(() => inspected()?.workload.kind.startsWith("vm") ?? false);
  const isOci = computed(() => inspected()?.workload.kind === "oci");
  const isRunning = computed(() => inspected()?.workload.state === "running");
  const currentPrimaryMac = computed(() => inspected()?.nics?.find((n) => n.primary)?.mac ?? "");

  const vmImageChoices = computed<string[]>(() => {
    const out = new Set<string>();
    const cur = image().trim();
    if (cur) out.add(cur);
    for (const img of storage().local_images) {
      if (img.kind === "vm-image" || img.kind === "iso") out.add(img.name);
    }
    for (const cat of storage().catalog) {
      if (cat.kind === "vm") out.add(cat.id);
    }
    return Array.from(out);
  });

  const networkChoices = computed<string[]>(() => {
    const out = new Set<string>();
    const cur = network().trim();
    if (cur) out.add(cur);
    for (const n of networks().networks) out.add(n.name);
    if (out.size === 0) out.add("sdn.default");
    return Array.from(out);
  });

  effect(() => {
    const det = inspected();
    if (!det || det === lastHydrated) return;
    lastHydrated = det;
    vcpus.set(String(det.workload.vcpus || 2));
    memory.set(formatMemoryInput(det.workload.memory_bytes || 2 * 1024 ** 3));
    vmm.set(det.workload.kind.includes("qemu") ? "qemu" : "cloud_hypervisor");
    image.set(det.image || "");
    network.set(det.network || "sdn.default");
    extraNetworks.set(det.extra_networks ? [...det.extra_networks] : []);
    dnsName.set(det.workload.dns_name || "");
    startOnBoot.set(Boolean(det.start_on_boot));
    restartPolicy.set(det.restart || "unless_stopped");
    mounts.set(det.mounts ? det.mounts.map((m) => ({ ...m })) : []);
    disks.set(det.disks ? det.disks.map((d) => ({ ...d })) : []);
    pciPassthrough.set(det.pci_passthrough ? [...det.pci_passthrough] : []);
    bootOrder.set(det.boot_order || "disk_first");
    macAddress.set(det.mac_address || "");
    const envLines = Object.entries(det.env ?? {}).map(([k, v]) => `${k}=${v}`);
    envText.set(envLines.join("\n"));
  });

  effect(() => {
    const routes = s3Routes();
    const cur = newMountRoute();
    if (routes.length > 0 && (!cur || !routes.some((r) => r.id === cur))) {
      newMountRoute.set(routes[0].id);
    }
  });

  function addMountRow() {
    const gp = newMountGuestPath().trim();
    if (!gp.startsWith("/")) {
      toast.error("Guest mount path must start with '/' (e.g. /mnt/media)");
      return;
    }
    let src = "";
    if (newMountSourceType() === "offload") {
      const rid = newMountRoute().trim() || s3Routes()[0]?.id || "";
      if (!rid) {
        toast.error("Select an S3 offload route first");
        return;
      }
      src = `offload.${rid}`;
    } else {
      const hp = newMountHostPath().trim();
      if (!hp.startsWith("/")) {
        toast.error("Host path must be an absolute path (e.g. /srv/data)");
        return;
      }
      src = hp.startsWith("host://") ? hp : `host://${hp}`;
    }
    const existing = mounts().filter((m) => m.guest_path !== gp);
    mounts.set([...existing, { guest_path: gp, source: src, mode: newMountMode() }]);
    newMountGuestPath.set("/mnt/cloud");
    newMountHostPath.set("");
  }

  function removeMountRow(guestPath: string) {
    mounts.set(mounts().filter((m) => m.guest_path !== guestPath));
  }

  async function handleQuickShare(restartNow: boolean) {
    quickShareBusy.set(true);
    try {
      const res = await workloadExtrasApi.quickShareMount(workloadId, {
        restart_now: restartNow
      });
      await onSaved();
      await refreshCore();
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create unique host folder");
    } finally {
      quickShareBusy.set(false);
    }
  }

  function parseEnvMap(): Record<string, string> {
    const out: Record<string, string> = {};
    for (const line of envText().split("\n")) {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith("#")) continue;
      const eq = trimmed.indexOf("=");
      if (eq > 0) {
        out[trimmed.slice(0, eq).trim()] = trimmed.slice(eq + 1);
      }
    }
    return out;
  }

  async function handleSave(restartNow: boolean) {
    busy.set(true);
    try {
      const grow = diskGrowGib().trim() ? Number(diskGrowGib().trim()) : null;
      const res = await api.updateWorkload(workloadId, {
        vcpus: Math.max(1, Number(vcpus()) || 1),
        memory: memory().trim() || "2GiB",
        vmm: isVm() ? vmm() : undefined,
        image: image().trim() || undefined,
        network: network().trim() || undefined,
        extra_networks: !isOci() ? extraNetworks() : undefined,
        start_on_boot: startOnBoot(),
        dns_name: dnsName().trim(),
        restart: isOci() ? restartPolicy() : undefined,
        env: isOci() ? parseEnvMap() : undefined,
        mounts: mounts(),
        disks: isVm() ? disks() : undefined,
        pci_passthrough: isVm() ? pciPassthrough() : undefined,
        disk_grow_gib: isVm() && grow && grow > 0 ? grow : null,
        boot_order: isVm() ? bootOrder() : undefined,
        mac_address: isVm() ? macAddress().trim() : undefined,
        restart_now: restartNow
      });
      diskGrowGib.set("");
      await onSaved();
      await refreshCore();
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update workload");
    } finally {
      busy.set(false);
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <section class="panel" style="display: flex; flex-direction: column; gap: 16px">
        <div class="panel-header">
          <div class="panel-title">Compute, Boot &amp; Disk Configuration</div>
        </div>

        <div class="field-row">
          <div class="field">
            <label class="field-label">vCPUs</label>
            <input
              class="input mono"
              type="number"
              min={1}
              max={128}
              value={vcpus}
              onInput={(e: Event) => vcpus.set((e.target as HTMLInputElement).value)}
            />
          </div>
          <div class="field">
            <label class="field-label">Memory (e.g. 2GiB, 4GiB)</label>
            <input
              class="input mono"
              value={memory}
              onInput={(e: Event) => memory.set((e.target as HTMLInputElement).value)}
            />
          </div>
          <div class="field">
            <label class="field-label">Split-DNS Hostname</label>
            <input
              class="input mono"
              placeholder={`${workloadId}.klyro`}
              value={dnsName}
              onInput={(e: Event) => dnsName.set((e.target as HTMLInputElement).value)}
            />
          </div>
        </div>

        <div class="field-row">
          <Show when={isVm}>
            {() => (
              <>
                <div class="field">
                  <label class="field-label">Hypervisor VMM</label>
                  <select
                    class="input"
                    ref={bindSelectValue(vmm)}
                    value={vmm}
                    onChange={(e: Event) => vmm.set((e.target as HTMLSelectElement).value)}
                  >
                    <option value="cloud_hypervisor">
                      Cloud Hypervisor (headless + fast)
                    </option>
                    <option value="qemu">
                      QEMU / KVM (VirtIO-VGA Display + ISO)
                    </option>
                  </select>
                </div>
                <div class="field">
                  <label class="field-label">Base Image / ISO</label>
                  <select
                    class="input mono"
                    ref={bindSelectValue(image, vmImageChoices)}
                    value={image}
                    onChange={(e: Event) => image.set((e.target as HTMLSelectElement).value)}
                  >
                    <For<string>
                      each={vmImageChoices}
                      by={(img) => img}
                    >
                      {(img) => <option value={img}>{img}</option>}
                    </For>
                  </select>
                </div>
              </>
            )}
          </Show>
          <div class="field">
            <label class="field-label">Primary SDN / VLAN Network</label>
            <select
              class="input mono"
              ref={bindSelectValue(network, networkChoices)}
              value={network}
              onChange={(e: Event) => {
                const nextNet = (e.target as HTMLSelectElement).value;
                network.set(nextNet);
                extraNetworks.update((cur) => cur.filter((n) => n !== nextNet));
              }}
            >
              <For<string>
                each={networkChoices}
                by={(n) => n}
              >
                {(n) => <option value={n}>{n}</option>}
              </For>
            </select>
          </div>
        </div>

        <Show when={() => !isOci()}>
          {() => (
            <ExtraNetworksPicker
              primaryNetwork={network}
              extraNetworks={extraNetworks}
              choices={networkChoices}
            />
          )}
        </Show>

        <div class="field-row">
          <Show when={isVm}>
            {() => (
              <div class="field">
                <label class="field-label">
                  {() => {
                    const cur = inspected()?.disk_size_bytes;
                    const liveTag = isRunning() && vmm() === "qemu" ? " · live on QEMU" : "";
                    return cur
                      ? `Grow Root Disk (Current: ${fmtMem(cur)}${liveTag})`
                      : `Grow Root Disk (Target GiB${liveTag})`;
                  }}
                </label>
                <input class="input mono" type="number" min={1} placeholder="Leave blank to keep current size" value={diskGrowGib} onInput={(e: Event) => diskGrowGib.set((e.target as HTMLInputElement).value)} />
              </div>
            )}
          </Show>
          <Show when={isOci}>
            {() => (
              <div class="field">
                <label class="field-label">Restart Policy</label>
                <select class="input" value={restartPolicy} onChange={(e: Event) => restartPolicy.set((e.target as HTMLSelectElement).value)}>
                  <option value="unless_stopped">Unless Stopped</option>
                  <option value="always">Always</option>
                  <option value="on_failure">On Failure</option>
                  <option value="no">Never</option>
                </select>
              </div>
            )}
          </Show>
          <div class="field" style="justify-content: center">
            <label class="row" style="gap: 8px; cursor: pointer; padding-top: 18px">
              <input type="checkbox" checked={startOnBoot} onChange={(e: Event) => startOnBoot.set((e.target as HTMLInputElement).checked)} />
              <span>Auto-start workload on host boot</span>
            </label>
          </div>
        </div>

        <Show when={isVm}>{() => <PciPassthroughPicker selected={pciPassthrough} />}</Show>

        <Show when={isOci}>
          {() => (
            <div class="field">
              <label class="field-label">Environment Variables (KEY=VALUE per line)</label>
              <textarea class="input mono" rows={4} placeholder="TZ=UTC&#10;NODE_ENV=production" value={envText} onInput={(e: Event) => envText.set((e.target as HTMLTextAreaElement).value)} />
            </div>
          )}
        </Show>
      </section>

      <Show when={isVm}>
        {() => (
          <VmBootIsoCard
            workloadId={workloadId}
            bootOrder={bootOrder}
            macAddress={macAddress}
            currentMac={currentPrimaryMac}
            attachedIso={() => inspected()?.cdrom_iso ?? null}
            isRunning={isRunning}
            onMutated={onSaved}
          />
        )}
      </Show>

      <Show when={isVm}>
        {() => (
          <VmDisksEditor
            workloadId={workloadId}
            disks={disks}
            isRunning={isRunning}
            vmmKind={vmm}
            onMutated={onSaved}
          />
        )}
      </Show>

      <section class="panel" style="display: flex; flex-direction: column; gap: 14px">
        <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
          <div class="panel-title">Tiered Cloud &amp; Host Mounts</div>
          <Show when={canOperate}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={quickShareBusy}
                onClick={() => void handleQuickShare(false)}
              >
                {() =>
                  quickShareBusy() ? (
                    <Loader2 size={12} class="spin" />
                  ) : (
                    <FolderPlus size={12} />
                  )
                }
                <span>
                  {() => (quickShareBusy() ? "Creating…" : "Create Unique Host Folder")}
                </span>
              </button>
            )}
          </Show>
        </div>

        <Show when={canOperate}>
          {() => (
            <div class="field-row" style="align-items: flex-end">
              <div class="field">
                <label class="field-label">Source Type</label>
                <select
                  class="input"
                  value={newMountSourceType}
                  onChange={(e: Event) =>
                    newMountSourceType.set((e.target as HTMLSelectElement).value as "offload" | "host")
                  }
                >
                  <option value="offload">Tiered Cloud Mount (S3)</option>
                  <option value="host">Host Directory</option>
                </select>
              </div>
              <Show
                when={() => newMountSourceType() === "offload"}
                fallback={
                  <div class="field">
                    <label class="field-label">Host Path</label>
                    <input
                      class="input mono"
                      placeholder="/srv/shared"
                      value={newMountHostPath}
                      onInput={(e: Event) => newMountHostPath.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                }
              >
                {() => (
                  <div class="field">
                    <label class="field-label">S3 Offload Route</label>
                    <select
                      class="input mono"
                      ref={bindSelectValue(newMountRoute, s3Routes)}
                      value={newMountRoute}
                      onChange={(e: Event) => newMountRoute.set((e.target as HTMLSelectElement).value)}
                    >
                      <For<OffloadRouteInfo> each={s3Routes} by={(r) => r.id}>
                        {(r) => <option value={r.id}>{r.id}</option>}
                      </For>
                    </select>
                  </div>
                )}
              </Show>
              <div class="field">
                <label class="field-label">Guest Mount Path</label>
                <input
                  class="input mono"
                  placeholder="/mnt/cloud"
                  value={newMountGuestPath}
                  onInput={(e: Event) => newMountGuestPath.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field" style="max-width: 110px">
                <label class="field-label">Mode</label>
                <select
                  class="input"
                  value={newMountMode}
                  onChange={(e: Event) =>
                    newMountMode.set((e.target as HTMLSelectElement).value as "rw" | "ro")
                  }
                >
                  <option value="rw">RW</option>
                  <option value="ro">RO</option>
                </select>
              </div>
              <button type="button" class="btn btn-sm" onClick={addMountRow}>
                <Plus size={12} />
                <span>Attach</span>
              </button>
            </div>
          )}
        </Show>

        <div class="table-shell">
          <table>
            <thead>
              <tr>
                <th>Guest Path</th>
                <th>Source</th>
                <th>Mode</th>
                <th style="width: 64px; text-align: right">Action</th>
              </tr>
            </thead>
            <tbody>
              <For<WorkloadMount>
                each={mounts}
                by={(m) => `${m.guest_path}:${m.source}:${m.mode}`}
                fallback={
                  <tr>
                    <td colSpan={4}>
                      <div class="empty">No mounts attached to this workload.</div>
                    </td>
                  </tr>
                }
              >
                {(m) => (
                  <tr>
                    <td class="mono" style="font-weight: 700">
                      {m.guest_path}
                    </td>
                    <td class="mono">{m.source}</td>
                    <td>
                      <span class={m.mode === "ro" ? "badge badge-muted" : "badge badge-accent"}>
                        {m.mode.toUpperCase()}
                      </span>
                    </td>
                    <td style="text-align: right">
                      <Show when={canOperate}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            title="Detach mount"
                            onClick={() => removeMountRow(m.guest_path)}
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

        <Show when={() => isVm() && mounts().length > 0}>
          {() => (
            <div class="panel-sub">
              Auto-mounted on boot via Cloud-Init (9p / virtiofs). Restart VM to apply new mounts.
            </div>
          )}
        </Show>

        <Show when={canOperate}>
          {() => (
            <div
              class="row"
              style="justify-content: flex-end; gap: 8px; padding-top: 12px; border-top: 1px solid var(--border)"
            >
              <button
                type="button"
                class="btn"
                disabled={busy}
                onClick={() => void handleSave(false)}
              >
                Save Configuration
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={busy}
                onClick={() => void handleSave(true)}
              >
                {() => (busy() ? "Applying…" : "Save & Restart Workload")}
              </button>
            </div>
          )}
        </Show>
      </section>
    </div>
  );
}

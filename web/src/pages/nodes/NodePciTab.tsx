import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Cpu, RefreshCw } from "lucide-react";
import { api, type HostPciSnapshot, type PciDeviceInfo } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { hostRev, isAdmin } from "../../store";

export function NodePciTab() {
  const snap = signal<HostPciSnapshot | null>(null);
  const filter = signal<"all" | "gpu_usb" | "vfio">("all");
  const query = signal("");
  const loading = signal(false);
  const busyAddr = signal<string | null>(null);

  async function load() {
    loading.set(true);
    try {
      snap.set(await api.listHostPci());
    } catch (err: any) {
      toast.error(err?.message || "Failed to load PCIe devices");
    } finally {
      loading.set(false);
    }
  }

  void load();
  let lastRev = hostRev();
  effect(() => {
    const rev = hostRev();
    if (rev !== lastRev) {
      lastRev = rev;
      void load();
    }
  });

  const filtered = computed<PciDeviceInfo[]>(() => {
    const f = filter();
    const q = query().trim().toLowerCase();
    return (snap()?.devices ?? []).filter((d) => {
      if (f === "gpu_usb" && !d.is_gpu && !d.is_usb) return false;
      if (f === "vfio" && !d.vfio_bound) return false;
      if (!q) return true;
      return (
        d.address.toLowerCase().includes(q) ||
        d.description.toLowerCase().includes(q) ||
        d.class_name.toLowerCase().includes(q) ||
        (d.driver ?? "").toLowerCase().includes(q)
      );
    });
  });

  async function toggleVfio(dev: PciDeviceInfo) {
    const bind = !dev.vfio_bound;
    const ok = await askConfirm({
      title: bind ? `Bind ${dev.address} to vfio-pci?` : `Release ${dev.address} from vfio-pci?`,
      description: bind
        ? `Detaches '${dev.description}' from its current host driver (${dev.driver ?? "none"}) so it can be passed through to a KVM guest.`
        : `Unbinds '${dev.description}' from vfio-pci and re-probes default Linux host drivers.`,
      confirmLabel: bind ? "Bind VFIO" : "Release VFIO",
      danger: bind
    });
    if (!ok) return;
    busyAddr.set(dev.address);
    try {
      const res = await api.setHostPciVfio(dev.address, bind);
      snap.set(res.pci);
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || `Failed to update VFIO binding for ${dev.address}`);
    } finally {
      busyAddr.set(null);
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 10px">
            <Cpu size={15} color="#b4a7e8" />
            <div class="panel-title">Host PCIe Devices &amp; VFIO Passthrough</div>
            <span class={() => (snap()?.iommu_enabled ? "badge badge-sage" : "badge badge-peach")}>
              {() => (snap()?.iommu_enabled ? "IOMMU Enabled" : "IOMMU Disabled")}
            </span>
            <span class={() => (snap()?.vfio_loaded ? "badge badge-accent" : "badge badge-muted")}>
              {() => (snap()?.vfio_loaded ? "vfio-pci loaded" : "vfio-pci unloaded")}
            </span>
          </div>
          <button
            type="button"
            class="btn btn-sm"
            disabled={loading}
            onClick={() => void load()}
          >
            <RefreshCw size={12} />
            <span>Refresh</span>
          </button>
        </div>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <input
            class="input"
            style="max-width: 280px"
            placeholder="Filter by PCI address, vendor, driver…"
            value={query}
            onInput={(e: Event) => query.set((e.target as HTMLInputElement).value)}
          />
          <div class="pills">
            <button
              type="button"
              class={() => (filter() === "all" ? "pill active" : "pill")}
              onClick={() => filter.set("all")}
            >
              All
            </button>
            <button
              type="button"
              class={() => (filter() === "gpu_usb" ? "pill active" : "pill")}
              onClick={() => filter.set("gpu_usb")}
            >
              GPUs &amp; USB
            </button>
            <button
              type="button"
              class={() => (filter() === "vfio" ? "pill active" : "pill")}
              onClick={() => filter.set("vfio")}
            >
              VFIO Bound
            </button>
          </div>
        </div>

        <table>
          <thead>
            <tr>
              <th>PCI Address</th>
              <th>Device</th>
              <th>Class</th>
              <th>IOMMU</th>
              <th>Driver</th>
              <th style="width: 120px; text-align: right">VFIO</th>
            </tr>
          </thead>
          <tbody>
            <For<PciDeviceInfo>
              each={filtered}
              by={(d) => `${d.address}:${d.driver ?? ""}:${d.vfio_bound}:${d.iommu_group ?? ""}:${isAdmin()}`}
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">No matching PCIe devices found.</div>
                  </td>
                </tr>
              }
            >
              {(dev) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {dev.address}
                  </td>
                  <td>
                    <div class="row" style="gap: 6px; flex-wrap: wrap">
                      <span>{dev.description}</span>
                      {dev.is_gpu ? <span class="badge badge-accent">GPU</span> : null}
                      {dev.is_usb ? <span class="badge badge-peach">USB</span> : null}
                    </div>
                  </td>
                  <td class="mono" style="color: var(--text-dim)">
                    {dev.class_name}
                  </td>
                  <td class="mono">
                    {dev.iommu_group !== null ? `grp ${dev.iommu_group}` : "—"}
                  </td>
                  <td class="mono">
                    <span class={dev.vfio_bound ? "badge badge-sage" : "badge badge-muted"}>
                      {dev.driver || "unbound"}
                    </span>
                  </td>
                  <td style="text-align: right">
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class={dev.vfio_bound ? "btn btn-ghost btn-sm" : "btn btn-sm"}
                          disabled={() => busyAddr() === dev.address}
                          onClick={() => void toggleVfio(dev)}
                        >
                          {() =>
                            busyAddr() === dev.address
                              ? "Working…"
                              : dev.vfio_bound
                                ? "Release"
                                : "Bind VFIO"
                          }
                        </button>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>
    </div>
  );
}

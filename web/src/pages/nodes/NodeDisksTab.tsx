import { effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Activity, Download, HardDrive, Lock, RefreshCw, Wrench } from "lucide-react";
import {
  api,
  type DiskPartitionInfo,
  type HostDiskInfo,
  type HostDisksSnapshot
} from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { DiskIoStrip } from "./DiskIoStrip";
import { DiskOpsModals } from "./DiskOpsModals";
import {
  fmtMem,
  hostRev,
  installHostComponent,
  isAdmin,
  refreshStorage,
  storageRev
} from "../../store";

function fmtTbw(bytes: number | null | undefined): string {
  if (typeof bytes !== "number" || bytes <= 0) return "—";
  const tb = 1_000_000_000_000;
  const gb = 1_000_000_000;
  if (bytes >= tb) return `${(bytes / tb).toFixed(2)} TB`;
  if (bytes >= gb) return `${(bytes / gb).toFixed(1)} GB`;
  return fmtMem(bytes);
}

function fmtHours(hours: number | null | undefined): string {
  if (typeof hours !== "number") return "—";
  if (hours >= 48) {
    const days = Math.floor(hours / 24);
    return `${hours.toLocaleString()} h (${days} d)`;
  }
  return `${hours} h`;
}

function isSafeUnmount(mp: string): boolean {
  return mp.startsWith("/mnt/") || mp.startsWith("/srv/") || mp.startsWith("/var/lib/klyro/");
}

export function NodeDisksTab() {
  const snap = signal<HostDisksSnapshot | null>(null);
  const loading = signal(true);
  const busy = signal(false);

  // Mount partition modal
  const mountDevice = signal<string | null>(null);
  const mountPath = signal("/mnt/data");
  const formatTarget = signal<HostDiskInfo | null>(null);
  const luksTarget = signal<HostDiskInfo | null>(null);
  const smartTarget = signal<HostDiskInfo | null>(null);

  async function refresh() {
    loading.set(true);
    try {
      snap.set(await api.listDisks());
    } catch (err: any) {
      toast.error(err?.message || "Failed to inspect host disks");
    } finally {
      loading.set(false);
    }
  }

  function openMountModal(p: DiskPartitionInfo) {
    mountDevice.set(p.path);
    mountPath.set(`/mnt/${p.label || p.name}`);
  }

  async function handleMountSubmit(e: Event) {
    e.preventDefault();
    const dev = mountDevice();
    if (!dev) return;
    busy.set(true);
    try {
      const res = await api.mountDisk(dev, mountPath().trim());
      mountDevice.set(null);
      toast.success(res.message);
      await Promise.all([refresh(), refreshStorage()]);
    } catch (err: any) {
      toast.error(err?.message || "Mount failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleUnmount(mp: string) {
    const ok = await askConfirm({
      title: `Unmount ${mp}?`,
      description: `Detaches the filesystem mounted at '${mp}'. Make sure no workloads are actively using files on this mount.`,
      confirmLabel: "Unmount",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await api.unmountDisk(mp);
      toast.info(res.message);
      await Promise.all([refresh(), refreshStorage()]);
    } catch (err: any) {
      toast.error(err?.message || `Failed to unmount ${mp}`);
    } finally {
      busy.set(false);
    }
  }

  void refresh();
  let lastRevs = `${hostRev()}:${storageRev()}`;
  effect(() => {
    const cur = `${hostRev()}:${storageRev()}`;
    if (cur !== lastRevs) {
      lastRevs = cur;
      void refresh();
    }
  });

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel" style="padding: 14px 18px">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <HardDrive size={15} color="#b4a7e8" />
            <div class="panel-title">Physical Disks, NVMe Telemetry &amp; SMART Health</div>
          </div>
          <div class="row" style="gap: 6px">
            <Show
              when={() =>
                isAdmin() &&
                snap() !== null &&
                (!snap()!.nvme_cli_installed || !snap()!.smartctl_installed)
              }
            >
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => void installHostComponent("disk-tools")}
                >
                  <Download size={12} />
                  <span>Install NVMe &amp; SMART Tools</span>
                </button>
              )}
            </Show>
            <button
              type="button"
              class="btn btn-sm"
              disabled={loading}
              onClick={() => void refresh()}
            >
              <RefreshCw size={12} />
              <span>Re-scan</span>
            </button>
          </div>
        </div>
      </section>

      <DiskIoStrip onChanged={() => void refresh()} />

      <Show
        when={() => (snap()?.disks.length ?? 0) > 0}
        fallback={
          <section class="panel">
            <div class="empty">
              {() => (loading() ? "Probing block devices and NVMe controllers…" : "No physical disks detected.")}
            </div>
          </section>
        }
      >
        {() => (
          <For<HostDiskInfo>
            each={() => snap()?.disks ?? []}
            by={(d) =>
              `${d.path}:${d.smart_healthy}:${d.temperature_c}:${d.wear_pct}:${d.power_on_hours}:${d.nvme?.temperature_c ?? ""}:${d.nvme?.percentage_used ?? ""}:${d.nvme?.available_spare ?? ""}:${d.nvme?.data_written_bytes ?? ""}:${d.nvme?.data_read_bytes ?? ""}:${d.nvme?.media_errors ?? ""}:${d.partitions.map((p) => `${p.path}:${p.fstype}:${p.size_bytes}:${p.mountpoint}:${p.label}`).join(",")}:${isAdmin()}`
            }
          >
            {(d) => {
              const nv = d.nvme;
              const wear = d.wear_pct ?? nv?.percentage_used ?? null;
              const wearTone =
                wear !== null ? (wear >= 85 ? "rose" : wear >= 65 ? "peach" : "sage") : "accent";
              return (
                <section class="panel">
                  <div class="panel-header">
                    <div class="row" style="gap: 10px">
                      <HardDrive size={16} color={d.is_nvme ? "#b4a7e8" : "#9ed1b2"} />
                      <div>
                        <div class="panel-title">{d.model || d.name}</div>
                        <div class="panel-sub mono">{d.path}</div>
                      </div>
                    </div>
                    <div class="row" style="gap: 6px">
                      <span class={d.is_nvme ? "badge badge-accent" : "badge badge-muted"}>
                        {d.is_nvme ? "NVMe" : d.rotational ? "HDD" : (d.transport || "SSD").toUpperCase()}
                      </span>
                      <span class="badge badge-muted mono">{fmtMem(d.size_bytes)}</span>
                      <span
                        class={
                          d.smart_healthy === true
                            ? "badge badge-sage"
                            : d.smart_healthy === false
                              ? "badge badge-rose"
                              : "badge badge-muted"
                        }
                      >
                        <span
                          class={
                            d.smart_healthy === true
                              ? "dot dot-sage"
                              : d.smart_healthy === false
                                ? "dot dot-rose"
                                : "dot dot-dim"
                          }
                        />
                        <span>
                          {d.smart_healthy === true
                            ? "SMART Passed"
                            : d.smart_healthy === false
                              ? "SMART Warning"
                              : "SMART Unknown"}
                        </span>
                      </span>
                      <button
                        type="button"
                        class="btn btn-ghost btn-sm"
                        title="SMART self-test & log"
                        onClick={() => smartTarget.set(d)}
                      >
                        <Activity size={12} />
                        <span>SMART Test</span>
                      </button>
                      {isAdmin() ? (
                        <>
                          <button
                            type="button"
                            class="btn btn-sm"
                            title="Wipe & format disk"
                            onClick={() => formatTarget.set(d)}
                          >
                            <Wrench size={12} />
                            <span>Format</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-sm"
                            title="LUKS2 encrypt disk"
                            onClick={() => luksTarget.set(d)}
                          >
                            <Lock size={12} />
                            <span>LUKS</span>
                          </button>
                        </>
                      ) : null}
                    </div>
                  </div>

                  {nv ? (
                    <>
                      <div class="kv-grid">
                        <div class="kv-item">
                          <span class="kv-key">Temperature</span>
                          <span
                            class="kv-val mono"
                            style={
                              (nv.temperature_c ?? 0) >= 70
                                ? "color: var(--rose)"
                                : (nv.temperature_c ?? 0) >= 60
                                  ? "color: var(--peach)"
                                  : undefined
                            }
                          >
                            {nv.temperature_c !== null ? `${nv.temperature_c} °C` : "—"}
                          </span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">PCIe Link</span>
                          <span class="kv-val mono">{nv.pcie_link || "—"}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">PCIe Address</span>
                          <span class="kv-val mono">{nv.pcie_address || "—"}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Firmware</span>
                          <span class="kv-val mono">{d.firmware || nv.firmware || "—"}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Serial</span>
                          <span class="kv-val mono">{d.serial || "—"}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Available Spare</span>
                          <span class="kv-val mono">
                            {nv.available_spare !== null ? `${nv.available_spare}%` : "—"}
                          </span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Data Written (TBW)</span>
                          <span class="kv-val mono">{fmtTbw(nv.data_written_bytes)}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Data Read</span>
                          <span class="kv-val mono">{fmtTbw(nv.data_read_bytes)}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Power-On Hours</span>
                          <span class="kv-val mono">{fmtHours(nv.power_on_hours)}</span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Power Cycles</span>
                          <span class="kv-val mono">
                            {nv.power_cycles !== null ? String(nv.power_cycles) : "—"}
                          </span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Unsafe Shutdowns</span>
                          <span class="kv-val mono">
                            {nv.unsafe_shutdowns !== null ? String(nv.unsafe_shutdowns) : "—"}
                          </span>
                        </div>
                        <div class="kv-item">
                          <span class="kv-key">Media Errors</span>
                          <span
                            class="kv-val mono"
                            style={(nv.media_errors ?? 0) > 0 ? "color: var(--rose)" : undefined}
                          >
                            {nv.media_errors !== null ? String(nv.media_errors) : "—"}
                          </span>
                        </div>
                      </div>

                      {wear !== null ? (
                        <div>
                          <div class="meter-label mono">
                            <span>NVMe Endurance Used</span>
                            <span>{`${wear}%`}</span>
                          </div>
                          <div class="meter">
                            <div
                              class={`meter-fill ${wearTone}`}
                              style={`width: ${Math.min(100, Math.max(2, wear))}%`}
                            />
                          </div>
                        </div>
                      ) : null}
                    </>
                  ) : (
                    <div class="kv-grid">
                      <div class="kv-item">
                        <span class="kv-key">Temperature</span>
                        <span class="kv-val mono">
                          {d.temperature_c !== null ? `${d.temperature_c} °C` : "—"}
                        </span>
                      </div>
                      <div class="kv-item">
                        <span class="kv-key">Serial</span>
                        <span class="kv-val mono">{d.serial || "—"}</span>
                      </div>
                      <div class="kv-item">
                        <span class="kv-key">Firmware</span>
                        <span class="kv-val mono">{d.firmware || "—"}</span>
                      </div>
                      <div class="kv-item">
                        <span class="kv-key">Power-On Hours</span>
                        <span class="kv-val mono">{fmtHours(d.power_on_hours)}</span>
                      </div>
                    </div>
                  )}

                  {d.partitions.length > 0 ? (
                    <div class="table-shell">
                      <table>
                        <thead>
                          <tr>
                            <th>Partition</th>
                            <th>Filesystem</th>
                            <th>Size</th>
                            <th>Mountpoint</th>
                            <th>Label</th>
                            <th style="width: 110px; text-align: right">Action</th>
                          </tr>
                        </thead>
                        <tbody>
                          {d.partitions.map((p) => (
                            <tr>
                              <td class="mono" style="font-weight: 700">
                                {p.path}
                              </td>
                              <td class="mono">{p.fstype || "—"}</td>
                              <td class="mono">{fmtMem(p.size_bytes)}</td>
                              <td class="mono">{p.mountpoint || "Unmounted"}</td>
                              <td class="panel-sub">{p.label || "—"}</td>
                              <td style="text-align: right">
                                {isAdmin() && !p.mountpoint && p.fstype && p.fstype !== "swap" ? (
                                  <button
                                    type="button"
                                    class="btn btn-sm"
                                    disabled={busy}
                                    onClick={() => openMountModal(p)}
                                  >
                                    Mount
                                  </button>
                                ) : isAdmin() && p.mountpoint && isSafeUnmount(p.mountpoint) ? (
                                  <button
                                    type="button"
                                    class="btn btn-ghost btn-sm"
                                    style="color: var(--rose)"
                                    disabled={busy}
                                    onClick={() => void handleUnmount(p.mountpoint)}
                                  >
                                    Unmount
                                  </button>
                                ) : null}
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  ) : null}
                </section>
              );
            }}
          </For>
        )}
      </Show>

      <Modal
        open={() => mountDevice() !== null}
        onOpenChange={(v) => {
          if (!v) mountDevice.set(null);
        }}
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleMountSubmit(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Mount Partition</h2>
                <p class="panel-sub mono">{() => mountDevice() ?? ""}</p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => mountDevice.set(null)}
              >
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Mountpoint (under /mnt/, /srv/, or /var/lib/klyro/)</label>
              <input
                class="input mono"
                placeholder="/mnt/nvme-pool"
                value={mountPath}
                onInput={(e: Event) => mountPath.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => mountDevice.set(null)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Mount Filesystem
              </button>
            </div>
          </form>
        )}
      </Modal>

      <DiskOpsModals
        formatTarget={formatTarget}
        luksTarget={luksTarget}
        smartTarget={smartTarget}
        onComplete={() => void refresh()}
      />
    </div>
  );
}

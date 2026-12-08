import { For, onCleanup, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Activity, Download, Lock, Unlock } from "lucide-react";
import {
  diskOpsApi,
  type DiskIoEntry,
  type LuksStatusSnapshot,
  type LuksVolumeInfo
} from "../../api/diskOps";
import { installHostComponent, isAdmin, refreshStorage } from "../../store";

function fmtRate(bytesPerSec: number): string {
  if (bytesPerSec >= 1024 * 1024 * 1024) return `${(bytesPerSec / (1024 ** 3)).toFixed(2)} GB/s`;
  if (bytesPerSec >= 1024 * 1024) return `${(bytesPerSec / (1024 ** 2)).toFixed(1)} MB/s`;
  if (bytesPerSec >= 1024) return `${(bytesPerSec / 1024).toFixed(0)} KB/s`;
  return `${Math.round(bytesPerSec)} B/s`;
}

export function DiskIoStrip(props: { onChanged?: () => void }) {
  const ioRows = signal<DiskIoEntry[]>([]);
  const luks = signal<LuksStatusSnapshot | null>(null);
  const busy = signal(false);

  async function pollIo() {
    try {
      const snap = await diskOpsApi.diskIo();
      ioRows.set(snap.disks);
    } catch {
      /* ignore transient poll error */
    }
  }

  async function refreshLuks() {
    try {
      luks.set(await diskOpsApi.listLuks());
    } catch {
      /* ignore */
    }
  }

  async function handleUnlock(v: LuksVolumeInfo) {
    let passphrase = "";
    if (!v.vault_sealed) {
      const entered = window.prompt(`Passphrase to unlock ${v.mapper_name}:`);
      if (entered === null) return;
      passphrase = entered;
    }
    busy.set(true);
    try {
      const res = await diskOpsApi.unlockLuks({
        device: v.device,
        mapper_name: v.mapper_name,
        passphrase,
        mountpoint: v.mountpoint
      });
      toast.success(res.message);
      await Promise.all([refreshLuks(), refreshStorage()]);
      props.onChanged?.();
    } catch (err: any) {
      toast.error(err?.message || `Failed to unlock ${v.mapper_name}`);
    } finally {
      busy.set(false);
    }
  }

  async function handleLock(v: LuksVolumeInfo) {
    busy.set(true);
    try {
      const res = await diskOpsApi.lockLuks(v.mapper_name, v.mountpoint);
      toast.info(res.message);
      await Promise.all([refreshLuks(), refreshStorage()]);
      props.onChanged?.();
    } catch (err: any) {
      toast.error(err?.message || `Failed to lock ${v.mapper_name}`);
    } finally {
      busy.set(false);
    }
  }

  void pollIo();
  void refreshLuks();
  const timer = window.setInterval(() => void pollIo(), 2000);
  onCleanup(() => clearInterval(timer));

  return (
    <div style="display: flex; flex-direction: column; gap: 14px">
      <Show when={() => ioRows().length > 0}>
        {() => (
          <section class="panel" style="padding: 14px 18px">
            <div class="panel-header" style="margin-bottom: 10px">
              <div class="row" style="gap: 8px">
                <Activity size={15} color="#9ed1b2" />
                <div class="panel-title">Live Block I/O Telemetry</div>
              </div>
              <span class="panel-sub mono">2s window · /proc/diskstats</span>
            </div>
            <div class="table-shell">
              <table>
                <thead>
                  <tr>
                    <th>Device</th>
                    <th>Read</th>
                    <th>Write</th>
                    <th>Read IOPS</th>
                    <th>Write IOPS</th>
                    <th>Queue</th>
                    <th>Util</th>
                  </tr>
                </thead>
                <tbody>
                  <For<DiskIoEntry>
                    each={ioRows}
                    by={(r) =>
                      `${r.name}:${Math.round(r.read_bytes_per_sec)}:${Math.round(r.write_bytes_per_sec)}:${Math.round(r.read_iops)}:${Math.round(r.write_iops)}:${r.io_in_progress}:${Math.round(r.util_pct)}`
                    }
                  >
                    {(r) => (
                      <tr>
                        <td class="mono" style="font-weight: 700">{`/dev/${r.name}`}</td>
                        <td class="mono">{fmtRate(r.read_bytes_per_sec)}</td>
                        <td class="mono">{fmtRate(r.write_bytes_per_sec)}</td>
                        <td class="mono">{Math.round(r.read_iops)}</td>
                        <td class="mono">{Math.round(r.write_iops)}</td>
                        <td class="mono">{r.io_in_progress}</td>
                        <td class="mono">{`${Math.round(r.util_pct)}%`}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          </section>
        )}
      </Show>

      <Show
        when={() =>
          luks() !== null &&
          (luks()!.volumes.length > 0 || (isAdmin() && !luks()!.cryptsetup_installed))
        }
      >
        {() => (
          <section class="panel" style="padding: 14px 18px">
            <div class="panel-header" style="margin-bottom: 10px">
              <div class="row" style="gap: 8px">
                <Lock size={15} color="#b4a7e8" />
                <div class="panel-title">LUKS2 Encrypted Volumes</div>
              </div>
              <Show when={() => isAdmin() && luks() !== null && !luks()!.cryptsetup_installed}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onClick={() => void installHostComponent("cryptsetup")}
                  >
                    <Download size={12} />
                    <span>Install LUKS &amp; FS Tools</span>
                  </button>
                )}
              </Show>
            </div>
            <Show when={() => (luks()?.volumes.length ?? 0) > 0}>
              {() => (
                <div class="table-shell">
                  <table>
                    <thead>
                      <tr>
                        <th>Mapper</th>
                        <th>Backing Device</th>
                        <th>Key Mode</th>
                        <th>Mountpoint</th>
                        <th>State</th>
                        <th style="width: 110px; text-align: right">Action</th>
                      </tr>
                    </thead>
                    <tbody>
                      <For<LuksVolumeInfo>
                        each={() => luks()?.volumes ?? []}
                        by={(v) =>
                          `${v.mapper_name}:${v.device}:${v.unlocked}:${v.vault_sealed}:${v.mountpoint}:${isAdmin()}`
                        }
                      >
                        {(v) => (
                          <tr>
                            <td class="mono" style="font-weight: 700">{v.mapper_path}</td>
                            <td class="mono">{v.device}</td>
                            <td>
                              <span class={v.vault_sealed ? "badge badge-accent" : "badge badge-muted"}>
                                {v.vault_sealed ? "Vault-Sealed" : "Passphrase"}
                              </span>
                            </td>
                            <td class="mono">{v.mountpoint || "—"}</td>
                            <td>
                              <span class={v.unlocked ? "badge badge-sage" : "badge badge-peach"}>
                                {v.unlocked ? "Unlocked" : "Locked"}
                              </span>
                            </td>
                            <td style="text-align: right">
                              <Show when={isAdmin}>
                                {() =>
                                  v.unlocked ? (
                                    <button
                                      type="button"
                                      class="btn btn-ghost btn-sm"
                                      disabled={busy}
                                      onClick={() => void handleLock(v)}
                                    >
                                      <Lock size={12} />
                                      <span>Lock</span>
                                    </button>
                                  ) : (
                                    <button
                                      type="button"
                                      class="btn btn-sm"
                                      disabled={busy}
                                      onClick={() => void handleUnlock(v)}
                                    >
                                      <Unlock size={12} />
                                      <span>Unlock</span>
                                    </button>
                                  )
                                }
                              </Show>
                            </td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              )}
            </Show>
          </section>
        )}
      </Show>
    </div>
  );
}

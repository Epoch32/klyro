import { effect, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { ShieldAlert } from "lucide-react";
import type { HostDiskInfo } from "../../api";
import { diskOpsApi, type SmartSelfTestEntry, type SmartSelfTestLog } from "../../api/diskOps";
import { Modal } from "../../components/Modal";
import { isAdmin, taskDrawerOpen } from "../../store";

export function DiskOpsModals(props: {
  formatTarget: WritableSignal<HostDiskInfo | null>;
  luksTarget: WritableSignal<HostDiskInfo | null>;
  smartTarget: WritableSignal<HostDiskInfo | null>;
  onComplete: () => void;
}) {
  const busy = signal(false);

  // Format form state
  const fmtFs = signal("ext4");
  const fmtLabel = signal("");
  const fmtWipe = signal(true);
  const fmtMount = signal("");
  const fmtFstab = signal(true);
  const fmtConfirm = signal("");

  // LUKS form state
  const luksMapper = signal("");
  const luksFs = signal("ext4");
  const luksLabel = signal("");
  const luksVault = signal(true);
  const luksPass = signal("");
  const luksMount = signal("");
  const luksFstab = signal(true);
  const luksConfirm = signal("");

  // SMART self-test state
  const smartLog = signal<SmartSelfTestLog | null>(null);
  const smartLoading = signal(false);

  effect(() => {
    const d = props.formatTarget();
    if (d) {
      fmtFs.set("ext4");
      fmtLabel.set(d.name.slice(0, 12));
      fmtWipe.set(true);
      fmtMount.set(`/mnt/${d.name}`);
      fmtFstab.set(true);
      fmtConfirm.set("");
    }
  });

  effect(() => {
    const d = props.luksTarget();
    if (d) {
      luksMapper.set(`crypt_${d.name}`);
      luksFs.set("ext4");
      luksLabel.set(d.name.slice(0, 12));
      luksVault.set(true);
      luksPass.set("");
      luksMount.set(`/mnt/crypt_${d.name}`);
      luksFstab.set(true);
      luksConfirm.set("");
    }
  });

  async function loadSmartLog(devName: string) {
    smartLoading.set(true);
    try {
      smartLog.set(await diskOpsApi.smartTestLog(devName));
    } catch (err: any) {
      smartLog.set(null);
      toast.error(err?.message || "SMART self-test log unavailable");
    } finally {
      smartLoading.set(false);
    }
  }

  effect(() => {
    const d = props.smartTarget();
    if (d) void loadSmartLog(d.name);
  });

  async function submitFormat(e: Event) {
    e.preventDefault();
    const d = props.formatTarget();
    if (!d) return;
    if (fmtConfirm().trim() !== d.name) {
      toast.error(`Type '${d.name}' to confirm destructive format`);
      return;
    }
    busy.set(true);
    try {
      await diskOpsApi.formatDisk({
        device: d.path,
        filesystem: fmtFs(),
        label: fmtLabel().trim(),
        wipe_partition_table: fmtWipe(),
        mountpoint: fmtMount().trim(),
        persist_fstab: fmtFstab()
      });
      props.formatTarget.set(null);
      toast.info(`Formatting ${d.path} — follow progress in Activity`);
      taskDrawerOpen.set(true);
      props.onComplete();
    } catch (err: any) {
      toast.error(err?.message || "Disk format failed");
    } finally {
      busy.set(false);
    }
  }

  async function submitLuks(e: Event) {
    e.preventDefault();
    const d = props.luksTarget();
    if (!d) return;
    if (luksConfirm().trim() !== d.name) {
      toast.error(`Type '${d.name}' to confirm destructive LUKS2 encryption`);
      return;
    }
    busy.set(true);
    try {
      await diskOpsApi.formatLuks({
        device: d.path,
        mapper_name: luksMapper().trim(),
        filesystem: luksFs(),
        label: luksLabel().trim(),
        passphrase: luksPass(),
        seal_in_vault: luksVault(),
        mountpoint: luksMount().trim(),
        persist_fstab: luksFstab()
      });
      props.luksTarget.set(null);
      toast.info(`Encrypting ${d.path} with LUKS2 — follow progress in Activity`);
      taskDrawerOpen.set(true);
      props.onComplete();
    } catch (err: any) {
      toast.error(err?.message || "LUKS2 format failed");
    } finally {
      busy.set(false);
    }
  }

  async function triggerSmart(mode: "short" | "long") {
    const d = props.smartTarget();
    if (!d) return;
    busy.set(true);
    try {
      const res = await diskOpsApi.triggerSmartTest(d.path, mode);
      toast.success(res.message);
      await loadSmartLog(d.name);
    } catch (err: any) {
      toast.error(err?.message || "Failed to start SMART self-test");
    } finally {
      busy.set(false);
    }
  }

  return (
    <>
      <Modal
        open={() => props.formatTarget() !== null}
        onOpenChange={(v) => {
          if (!v) props.formatTarget.set(null);
        }}
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitFormat(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Initialize &amp; Format Disk</h2>
                <p class="panel-sub mono">{() => props.formatTarget()?.path ?? ""}</p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.formatTarget.set(null)}
              >
                ✕
              </button>
            </div>
            <div class="row" style="gap: 8px; color: var(--rose); font-size: 12px">
              <ShieldAlert size={15} />
              <span>Erases all data on the target disk. Unmounted drives only.</span>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Filesystem</label>
                <select
                  class="input"
                  value={fmtFs}
                  onChange={(e: Event) => fmtFs.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="ext4">ext4 (recommended)</option>
                  <option value="xfs">XFS (large media)</option>
                  <option value="btrfs">Btrfs (CoW / snapshots)</option>
                  <option value="exfat">exFAT (removable)</option>
                </select>
              </div>
              <div class="field">
                <label class="field-label">Volume Label</label>
                <input
                  class="input mono"
                  value={fmtLabel}
                  onInput={(e: Event) => fmtLabel.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">Auto-Mount Path (optional, under /mnt/ or /srv/)</label>
              <input
                class="input mono"
                value={fmtMount}
                onInput={(e: Event) => fmtMount.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="row" style="gap: 16px; flex-wrap: wrap">
              <label class="row" style="gap: 6px; font-size: 12px">
                <input
                  type="checkbox"
                  checked={fmtWipe}
                  onChange={(e: Event) => fmtWipe.set((e.target as HTMLInputElement).checked)}
                />
                <span>Wipe &amp; create fresh GPT partition</span>
              </label>
              <label class="row" style="gap: 6px; font-size: 12px">
                <input
                  type="checkbox"
                  checked={fmtFstab}
                  onChange={(e: Event) => fmtFstab.set((e.target as HTMLInputElement).checked)}
                />
                <span>Persist UUID in /etc/fstab</span>
              </label>
            </div>
            <div class="field">
              <label class="field-label">
                {() => `Type '${props.formatTarget()?.name ?? ""}' to confirm`}
              </label>
              <input
                class="input mono"
                placeholder={() => props.formatTarget()?.name ?? ""}
                value={fmtConfirm}
                onInput={(e: Event) => fmtConfirm.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => props.formatTarget.set(null)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Format Disk
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={() => props.luksTarget() !== null}
        onOpenChange={(v) => {
          if (!v) props.luksTarget.set(null);
        }}
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitLuks(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">LUKS2 Full-Disk Encryption</h2>
                <p class="panel-sub mono">{() => props.luksTarget()?.path ?? ""}</p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.luksTarget.set(null)}
              >
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Mapper Name</label>
                <input
                  class="input mono"
                  value={luksMapper}
                  onInput={(e: Event) => luksMapper.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Inner Filesystem</label>
                <select
                  class="input"
                  value={luksFs}
                  onChange={(e: Event) => luksFs.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="ext4">ext4</option>
                  <option value="xfs">XFS</option>
                  <option value="btrfs">Btrfs</option>
                </select>
              </div>
            </div>
            <label class="row" style="gap: 6px; font-size: 12px">
              <input
                type="checkbox"
                checked={luksVault}
                onChange={(e: Event) => luksVault.set((e.target as HTMLInputElement).checked)}
              />
              <span>Seal 256-bit key in Klyro Vault (1-click unlock)</span>
            </label>
            <div class="field">
              <label class="field-label">
                {() => (luksVault() ? "Custom Passphrase (optional — blank generates 256-bit key)" : "Passphrase (min 8 chars)")}
              </label>
              <input
                type="password"
                class="input mono"
                value={luksPass}
                onInput={(e: Event) => luksPass.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Mountpoint</label>
                <input
                  class="input mono"
                  value={luksMount}
                  onInput={(e: Event) => luksMount.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Volume Label</label>
                <input
                  class="input mono"
                  value={luksLabel}
                  onInput={(e: Event) => luksLabel.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">
                {() => `Type '${props.luksTarget()?.name ?? ""}' to confirm`}
              </label>
              <input
                class="input mono"
                value={luksConfirm}
                onInput={(e: Event) => luksConfirm.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => props.luksTarget.set(null)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Encrypt &amp; Format
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={() => props.smartTarget() !== null}
        onOpenChange={(v) => {
          if (!v) props.smartTarget.set(null);
        }}
      >
        {() => (
          <div class="dialog-form">
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">SMART Self-Test &amp; History</h2>
                <p class="panel-sub mono">{() => props.smartTarget()?.path ?? ""}</p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.smartTarget.set(null)}
              >
                ✕
              </button>
            </div>
            <Show when={isAdmin}>
              {() => (
                <div class="row" style="gap: 8px">
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    disabled={busy}
                    onClick={() => void triggerSmart("short")}
                  >
                    Run Short Test (~2 min)
                  </button>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={busy}
                    onClick={() => void triggerSmart("long")}
                  >
                    Run Extended Test
                  </button>
                </div>
              )}
            </Show>
            <Show
              when={() => (smartLog()?.entries.length ?? 0) > 0}
              fallback={
                <div class="empty">
                  {() =>
                    smartLoading()
                      ? "Reading SMART self-test log…"
                      : "No recorded self-test runs yet."
                  }
                </div>
              }
            >
              {() => (
                <div class="table-shell">
                  <table>
                    <thead>
                      <tr>
                        <th>#</th>
                        <th>Type</th>
                        <th>Status</th>
                        <th>Power-On Hours</th>
                      </tr>
                    </thead>
                    <tbody>
                      <For<SmartSelfTestEntry>
                        each={() => smartLog()?.entries ?? []}
                        by={(e) => `${e.num}:${e.test_type}:${e.status}:${e.lifetime_hours}`}
                      >
                        {(e) => (
                          <tr>
                            <td class="mono">{e.num}</td>
                            <td>{e.test_type}</td>
                            <td class="mono">{e.status}</td>
                            <td class="mono">{`${e.lifetime_hours} h`}</td>
                          </tr>
                        )}
                      </For>
                    </tbody>
                  </table>
                </div>
              )}
            </Show>
          </div>
        )}
      </Modal>
    </>
  );
}

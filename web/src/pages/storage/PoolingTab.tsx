import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, Layers, Play, Plus, RefreshCw, Shield, Trash2 } from "lucide-react";
import {
  nasPoolingApi,
  type MergerfsPoolStatus,
  type PoolingOverview,
  type SnapraidDataDisk
} from "../../api/nasPooling";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import {
  fmtMem,
  installHostComponent,
  isAdmin,
  refreshStorage,
  taskDrawerOpen
} from "../../store";

export function PoolingTab() {
  const data = signal<PoolingOverview | null>(null);
  const loading = signal(true);
  const busy = signal(false);

  // MergerFS modal
  const mfsOpen = signal(false);
  const mfsId = signal("media");
  const mfsName = signal("Media Pool");
  const mfsBranches = signal("/mnt/disk1\n/mnt/disk2");
  const mfsMount = signal("/srv/media");
  const mfsPolicy = signal("epmfs");
  const mfsMinFree = signal("20G");
  const mfsFstab = signal(true);

  // SnapRAID editor fields
  const parityText = signal("");
  const contentText = signal("");
  const dataDisksText = signal("");
  const excludesText = signal("");
  const autosaveGb = signal(500);

  async function refresh() {
    loading.set(true);
    try {
      const ov = await nasPoolingApi.overview();
      data.set(ov);
      parityText.set(ov.snapraid.parity_files.join("\n"));
      contentText.set(ov.snapraid.content_files.join("\n"));
      dataDisksText.set(ov.snapraid.data_disks.map((d) => `${d.name}=${d.path}`).join("\n"));
      excludesText.set(ov.snapraid.excludes.join("\n"));
      autosaveGb.set(ov.snapraid.autosave_gb || 500);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load drive pooling state");
    } finally {
      loading.set(false);
    }
  }

  async function submitMergerfs(e: Event) {
    e.preventDefault();
    const branches = mfsBranches()
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (!mfsId().trim() || branches.length === 0 || !mfsMount().trim()) {
      toast.error("Pool ID, mountpoint, and at least one branch directory are required");
      return;
    }
    busy.set(true);
    try {
      await nasPoolingApi.upsertMergerfs({
        id: mfsId().trim(),
        name: mfsName().trim() || mfsId().trim(),
        branches,
        mountpoint: mfsMount().trim(),
        create_policy: mfsPolicy(),
        min_free_space: mfsMinFree().trim() || "10G",
        persist_fstab: mfsFstab(),
        mount_now: true
      });
      mfsOpen.set(false);
      toast.success(`MergerFS pool '${mfsId().trim()}' saved and mounted`);
      await Promise.all([refresh(), refreshStorage()]);
    } catch (err: any) {
      toast.error(err?.message || "Failed to save MergerFS pool");
    } finally {
      busy.set(false);
    }
  }

  async function toggleMount(p: MergerfsPoolStatus) {
    busy.set(true);
    try {
      const res = p.mounted
        ? await nasPoolingApi.unmountMergerfs(p.spec.id)
        : await nasPoolingApi.mountMergerfs(p.spec.id);
      toast.success(res.message);
      await Promise.all([refresh(), refreshStorage()]);
    } catch (err: any) {
      toast.error(err?.message || "Mount operation failed");
    } finally {
      busy.set(false);
    }
  }

  async function deletePool(p: MergerfsPoolStatus) {
    const ok = await askConfirm({
      title: `Remove MergerFS pool '${p.spec.name}'?`,
      description:
        "Unmounts the union filesystem and removes its /etc/fstab entry. Underlying disk files are untouched.",
      confirmLabel: "Remove Pool",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await nasPoolingApi.deleteMergerfs(p.spec.id);
      toast.info(res.message);
      await Promise.all([refresh(), refreshStorage()]);
    } catch (err: any) {
      toast.error(err?.message || "Remove failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleSaveSnapraid(e: Event) {
    e.preventDefault();
    const parseLines = (raw: string) =>
      raw
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean);
    const data_disks: SnapraidDataDisk[] = parseLines(dataDisksText()).map((line, i) => {
      const eq = line.indexOf("=");
      if (eq > 0) {
        return { name: line.slice(0, eq).trim(), path: line.slice(eq + 1).trim() };
      }
      return { name: `d${i + 1}`, path: line };
    });
    busy.set(true);
    try {
      await nasPoolingApi.saveSnapraid({
        parity_files: parseLines(parityText()),
        content_files: parseLines(contentText()),
        data_disks,
        excludes: parseLines(excludesText()),
        autosave_gb: autosaveGb()
      });
      toast.success("Saved /etc/snapraid.conf");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save SnapRAID config");
    } finally {
      busy.set(false);
    }
  }

  async function runSnapraid(act: "diff" | "sync" | "scrub" | "status" | "check") {
    busy.set(true);
    try {
      await nasPoolingApi.runSnapraid(act);
      toast.info(`Started SnapRAID '${act}' — follow live output in Activity`);
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || `Failed to run SnapRAID ${act}`);
    } finally {
      busy.set(false);
    }
  }

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      {/* MergerFS Header & Pools */}
      <section class="panel" style="padding: 14px 18px">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <Layers size={15} color="#9ed1b2" />
            <div>
              <div class="panel-title">Combined Drive Pools (MergerFS)</div>
              <div class="panel-sub">Combine drives of different sizes into one folder without wiping data</div>
            </div>
          </div>
          <div class="row" style="gap: 6px">
            <Show when={() => isAdmin() && data() !== null && !data()!.mergerfs_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => void installHostComponent("mergerfs")}
                >
                  <Download size={12} />
                  <span>Install MergerFS</span>
                </button>
              )}
            </Show>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => mfsOpen.set(true)}
                >
                  <Plus size={12} />
                  <span>New Drive Pool</span>
                </button>
              )}
            </Show>
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
              <RefreshCw size={12} />
              <span>Refresh</span>
            </button>
          </div>
        </div>

        <div class="pool-grid" style="margin-top: 12px">
          <For<MergerfsPoolStatus>
            each={() => data()?.pools ?? []}
            by={(p) =>
              `${p.spec.id}:${p.mounted}:${p.used_bytes}:${p.total_bytes}:${p.spec.branches.join(",")}:${isAdmin()}`
            }
            fallback={
              <div class="empty">
                No combined drive pools yet. Group mounted drives together into one folder like /srv/media.
              </div>
            }
          >
            {(p) => {
              const pct = p.total_bytes > 0 ? Math.round((p.used_bytes / p.total_bytes) * 100) : 0;
              return (
                <div class="pool-card">
                  <div class="row" style="justify-content: space-between">
                    <span class="mono" style="font-weight: 700">{p.spec.mountpoint}</span>
                    <span class={p.mounted ? "badge badge-sage" : "badge badge-peach"}>
                      {p.mounted ? "Mounted" : "Unmounted"}
                    </span>
                  </div>
                  <div class="panel-sub">{`${p.spec.name} · policy: ${p.spec.create_policy} · minfree: ${p.spec.min_free_space}`}</div>
                  <div class="panel-sub mono" style="margin-top: 4px; word-break: break-all">
                    {p.spec.branches.join(" + ")}
                  </div>
                  {p.mounted && p.total_bytes > 0 ? (
                    <>
                      <div class="meter" style="margin-top: 8px">
                        <div class="meter-fill sage" style={`width: ${Math.min(100, pct)}%`} />
                      </div>
                      <div class="meter-label mono" style="margin-top: 4px">
                        <span>{`${fmtMem(p.used_bytes)} / ${fmtMem(p.total_bytes)}`}</span>
                        <span>{`${pct}%`}</span>
                      </div>
                    </>
                  ) : null}
                  <Show when={isAdmin}>
                    {() => (
                      <div class="row" style="gap: 6px; margin-top: 10px">
                        <button
                          type="button"
                          class="btn btn-sm"
                          disabled={busy}
                          onClick={() => void toggleMount(p)}
                        >
                          {p.mounted ? "Unmount" : "Mount"}
                        </button>
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          style="color: var(--rose)"
                          disabled={busy}
                          onClick={() => void deletePool(p)}
                        >
                          <Trash2 size={12} />
                        </button>
                      </div>
                    )}
                  </Show>
                </div>
              );
            }}
          </For>
        </div>
      </section>

      {/* SnapRAID Parity Panel */}
      <section class="panel" style="padding: 16px 18px">
        <div class="panel-header" style="margin-bottom: 12px">
          <div class="row" style="gap: 8px">
            <Shield size={15} color="#b4a7e8" />
            <div>
              <div class="panel-title">Parity Backup (SnapRAID)</div>
              <div class="panel-sub">Protect pooled drives against drive failure and silent data corruption</div>
            </div>
          </div>
          <div class="row" style="gap: 6px; flex-wrap: wrap">
            <Show when={() => isAdmin() && data() !== null && !data()!.snapraid_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => void installHostComponent("snapraid")}
                >
                  <Download size={12} />
                  <span>Install SnapRAID</span>
                </button>
              )}
            </Show>
            <Show when={() => isAdmin() && data()?.snapraid_installed === true}>
              {() => (
                <>
                  <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void runSnapraid("diff")}>
                    <Play size={12} />
                    <span>Preview Changes</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    disabled={busy}
                    onClick={() => void runSnapraid("sync")}
                  >
                    <Play size={12} />
                    <span>Update Parity</span>
                  </button>
                  <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void runSnapraid("scrub")}>
                    <span>Verify Data</span>
                  </button>
                  <button type="button" class="btn btn-sm" disabled={busy} onClick={() => void runSnapraid("status")}>
                    <span>Status</span>
                  </button>
                </>
              )}
            </Show>
          </div>
        </div>

        <form class="dialog-form" style="padding: 0" onSubmit={(e: Event) => void handleSaveSnapraid(e)}>
          <div class="field-row">
            <div class="field">
              <label class="field-label">Parity Drive Files (1 per line)</label>
              <textarea
                class="input mono"
                rows={3}
                placeholder="/mnt/parity1/snapraid.parity"
                value={parityText}
                onInput={(e: Event) => parityText.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Index Files (keep copies on at least 2 drives)</label>
              <textarea
                class="input mono"
                rows={3}
                placeholder={"/var/snapraid/snapraid.content\n/mnt/disk1/snapraid.content"}
                value={contentText}
                onInput={(e: Event) => contentText.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
          </div>
          <div class="field-row">
            <div class="field">
              <label class="field-label">Data Disks (name=/mount/path, 1 per line)</label>
              <textarea
                class="input mono"
                rows={3}
                placeholder={"d1=/mnt/disk1\nd2=/mnt/disk2"}
                value={dataDisksText}
                onInput={(e: Event) => dataDisksText.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Exclude Patterns (1 per line)</label>
              <textarea
                class="input mono"
                rows={3}
                value={excludesText}
                onInput={(e: Event) => excludesText.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
          </div>
          <Show when={isAdmin}>
            {() => (
              <div class="row" style="justify-content: space-between; align-items: center">
                <div class="row" style="gap: 8px; align-items: center">
                  <span class="field-label" style="margin: 0">Autosave every (GB):</span>
                  <input
                    type="number"
                    class="input mono"
                    style="width: 96px"
                    value={() => String(autosaveGb())}
                    onInput={(e: Event) =>
                      autosaveGb.set(Number((e.target as HTMLInputElement).value) || 0)
                    }
                  />
                </div>
                <button type="submit" class="btn btn-primary btn-sm" disabled={busy}>
                  Save Parity Settings
                </button>
              </div>
            )}
          </Show>
        </form>
      </section>

      <Modal open={mfsOpen} onOpenChange={(v) => mfsOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitMergerfs(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Create Combined Drive Pool</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => mfsOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Pool ID</label>
                <input
                  class="input mono"
                  value={mfsId}
                  onInput={(e: Event) => mfsId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Display Name</label>
                <input
                  class="input"
                  value={mfsName}
                  onInput={(e: Event) => mfsName.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">Drives / Folders to Combine (1 path per line)</label>
              <textarea
                class="input mono"
                rows={3}
                value={mfsBranches}
                onInput={(e: Event) => mfsBranches.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Combined Folder Path (/mnt/ or /srv/)</label>
                <input
                  class="input mono"
                  value={mfsMount}
                  onInput={(e: Event) => mfsMount.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Where New Files Go</label>
                <select
                  class="input"
                  value={mfsPolicy}
                  onChange={(e: Event) => mfsPolicy.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="epmfs">Existing folder with most free space (recommended)</option>
                  <option value="mfs">Drive with most free space</option>
                  <option value="ff">First available drive</option>
                  <option value="rand">Random drive</option>
                  <option value="lus">Least used drive</option>
                </select>
              </div>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Min Free Space</label>
                <input
                  class="input mono"
                  value={mfsMinFree}
                  onInput={(e: Event) => mfsMinFree.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <label class="row" style="gap: 6px; font-size: 12px; align-self: flex-end; padding-bottom: 8px">
                <input
                  type="checkbox"
                  checked={mfsFstab}
                  onChange={(e: Event) => mfsFstab.set((e.target as HTMLInputElement).checked)}
                />
                <span>Mount automatically on boot</span>
              </label>
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => mfsOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save &amp; Mount
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

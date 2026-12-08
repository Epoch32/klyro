import { effect, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { api, type HostDiskInfo } from "../../api";
import { nasZfsApi } from "../../api/nasZfs";
import { Modal } from "../../components/Modal";
import { fmtMem, taskDrawerOpen } from "../../store";

export function ZfsModals(props: {
  poolModalOpen: WritableSignal<boolean>;
  datasetModalOpen: WritableSignal<boolean>;
  defaultPool: () => string;
  onChanged: () => void;
}) {
  const busy = signal(false);
  const disks = signal<HostDiskInfo[]>([]);

  // Pool form
  const poolName = signal("tank");
  const poolLayout = signal("mirror");
  const selectedDevs = signal<string[]>([]);
  const poolAshift = signal(12);
  const poolComp = signal("zstd");
  const poolMount = signal("");
  const poolForce = signal(false);

  // Dataset / Zvol form
  const dsName = signal("");
  const dsKind = signal<"filesystem" | "volume">("filesystem");
  const dsComp = signal("zstd");
  const dsQuota = signal("");
  const dsVolsize = signal("50G");
  const dsSparse = signal(true);
  const dsMount = signal("");

  effect(() => {
    if (props.poolModalOpen()) {
      void api.listDisks().then((s) => disks.set(s.disks)).catch(() => {});
      selectedDevs.set([]);
    }
  });

  effect(() => {
    if (props.datasetModalOpen()) {
      const p = props.defaultPool();
      dsName.set(p ? `${p}/data` : "tank/data");
      dsKind.set("filesystem");
      dsComp.set("zstd");
      dsQuota.set("");
      dsVolsize.set("50G");
      dsMount.set("");
    }
  });

  function toggleDev(path: string) {
    const cur = selectedDevs();
    selectedDevs.set(cur.includes(path) ? cur.filter((d) => d !== path) : [...cur, path]);
  }

  async function submitPool(e: Event) {
    e.preventDefault();
    if (!poolName().trim() || selectedDevs().length === 0) {
      toast.error("Pool name and at least one unmounted disk are required");
      return;
    }
    busy.set(true);
    try {
      await nasZfsApi.createPool({
        name: poolName().trim(),
        layout: poolLayout(),
        devices: selectedDevs(),
        ashift: poolAshift(),
        compression: poolComp(),
        mountpoint: poolMount().trim(),
        force: poolForce()
      });
      props.poolModalOpen.set(false);
      toast.info(`Creating ZFS pool '${poolName().trim()}' — check Activity`);
      taskDrawerOpen.set(true);
      props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to create ZFS pool");
    } finally {
      busy.set(false);
    }
  }

  async function submitDataset(e: Event) {
    e.preventDefault();
    if (!dsName().trim()) {
      toast.error("Dataset name (e.g. tank/media) is required");
      return;
    }
    busy.set(true);
    try {
      const res = await nasZfsApi.createDataset({
        name: dsName().trim(),
        kind: dsKind(),
        compression: dsComp(),
        quota: dsQuota().trim(),
        volsize: dsVolsize().trim(),
        sparse: dsSparse(),
        mountpoint: dsMount().trim()
      });
      props.datasetModalOpen.set(false);
      toast.success(res.message);
      props.onChanged();
    } catch (err: any) {
      toast.error(err?.message || "Failed to create dataset");
    } finally {
      busy.set(false);
    }
  }

  return (
    <>
      <Modal
        open={props.poolModalOpen}
        onOpenChange={(v) => props.poolModalOpen.set(v)}
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitPool(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Create ZFS Pool</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.poolModalOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Pool Name</label>
                <input
                  class="input mono"
                  value={poolName}
                  onInput={(e: Event) => poolName.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">RAID Layout</label>
                <select
                  class="input"
                  value={poolLayout}
                  onChange={(e: Event) => poolLayout.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="stripe">Stripe (1+ disks)</option>
                  <option value="mirror">Mirror (2+ disks)</option>
                  <option value="raidz1">RAIDZ1 (3+ disks)</option>
                  <option value="raidz2">RAIDZ2 (4+ disks)</option>
                  <option value="raidz3">RAIDZ3 (5+ disks)</option>
                </select>
              </div>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Compression</label>
                <select
                  class="input"
                  value={poolComp}
                  onChange={(e: Event) => poolComp.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="zstd">zstd (best balance)</option>
                  <option value="lz4">lz4 (lowest CPU)</option>
                  <option value="off">off</option>
                </select>
              </div>
              <div class="field">
                <label class="field-label">ashift (sector size)</label>
                <select
                  class="input"
                  value={() => String(poolAshift())}
                  onChange={(e: Event) =>
                    poolAshift.set(Number((e.target as HTMLSelectElement).value) || 12)
                  }
                >
                  <option value="12">12 (4K sectors · recommended)</option>
                  <option value="13">13 (8K NVMe)</option>
                  <option value="9">9 (512B legacy)</option>
                </select>
              </div>
            </div>
            <div class="field">
              <label class="field-label">Select Member Disks (unmounted only)</label>
              <div style="display: flex; flex-direction: column; gap: 6px; max-height: 160px; overflow-y: auto">
                <For<HostDiskInfo>
                  each={disks}
                  by={(d) => `${d.path}:${selectedDevs().includes(d.path)}`}
                  fallback={<div class="panel-sub">No physical disks detected.</div>}
                >
                  {(d) => {
                    const mounted = d.partitions.some((p) => !!p.mountpoint);
                    return (
                      <label class="row" style="gap: 8px; font-size: 12px">
                        <input
                          type="checkbox"
                          disabled={mounted}
                          checked={() => selectedDevs().includes(d.path)}
                          onChange={() => toggleDev(d.path)}
                        />
                        <span class="mono">{d.path}</span>
                        <span class="panel-sub">
                          {`${d.model || d.name} · ${fmtMem(d.size_bytes)}${mounted ? " (mounted)" : ""}`}
                        </span>
                      </label>
                    );
                  }}
                </For>
              </div>
            </div>
            <div class="field">
              <label class="field-label">Custom Mountpoint (optional)</label>
              <input
                class="input mono"
                placeholder="/srv/tank"
                value={poolMount}
                onInput={(e: Event) => poolMount.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <label class="row" style="gap: 6px; font-size: 12px">
              <input
                type="checkbox"
                checked={poolForce}
                onChange={(e: Event) => poolForce.set((e.target as HTMLInputElement).checked)}
              />
              <span>Force creation (-f, overwrite existing labels)</span>
            </label>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => props.poolModalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Create Pool
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal
        open={props.datasetModalOpen}
        onOpenChange={(v) => props.datasetModalOpen.set(v)}
      >
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitDataset(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Create ZFS Dataset or Zvol</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.datasetModalOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <div class="pills">
              <button
                type="button"
                class={() => (dsKind() === "filesystem" ? "pill active" : "pill")}
                onClick={() => dsKind.set("filesystem")}
              >
                Filesystem Dataset
              </button>
              <button
                type="button"
                class={() => (dsKind() === "volume" ? "pill active" : "pill")}
                onClick={() => dsKind.set("volume")}
              >
                Block Volume (Zvol)
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Dataset / Zvol Name</label>
                <input
                  class="input mono"
                  placeholder="tank/media"
                  value={dsName}
                  onInput={(e: Event) => dsName.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Compression</label>
                <select
                  class="input"
                  value={dsComp}
                  onChange={(e: Event) => dsComp.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="zstd">zstd</option>
                  <option value="lz4">lz4</option>
                  <option value="off">off</option>
                </select>
              </div>
            </div>
            <Show
              when={() => dsKind() === "volume"}
              fallback={
                <div class="field-row">
                  <div class="field">
                    <label class="field-label">Quota (optional, e.g. 500G)</label>
                    <input
                      class="input mono"
                      value={dsQuota}
                      onInput={(e: Event) => dsQuota.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                  <div class="field">
                    <label class="field-label">Mountpoint (optional)</label>
                    <input
                      class="input mono"
                      placeholder="/srv/media"
                      value={dsMount}
                      onInput={(e: Event) => dsMount.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                </div>
              }
            >
              {() => (
                <>
                  <div class="field">
                    <label class="field-label">Volume Size (e.g. 50G, 1T)</label>
                    <input
                      class="input mono"
                      value={dsVolsize}
                      onInput={(e: Event) => dsVolsize.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                  <label class="row" style="gap: 6px; font-size: 12px">
                    <input
                      type="checkbox"
                      checked={dsSparse}
                      onChange={(e: Event) => dsSparse.set((e.target as HTMLInputElement).checked)}
                    />
                    <span>Thin-provisioned sparse zvol (-s)</span>
                  </label>
                </>
              )}
            </Show>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => props.datasetModalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Create
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}

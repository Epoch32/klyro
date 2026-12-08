import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  Camera,
  Copy,
  Database,
  Download,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Square,
  Trash2
} from "lucide-react";
import {
  nasZfsApi,
  type ZfsDatasetInfo,
  type ZfsOverview,
  type ZfsPoolInfo,
  type ZfsSnapshotInfo
} from "../../api/nasZfs";
import { askConfirm } from "../../components/ConfirmDialog";
import { fmtMem, installHostComponent, isAdmin, refreshStorage } from "../../store";
import { ZfsModals } from "./ZfsModals";

export function ZfsTab() {
  const data = signal<ZfsOverview | null>(null);
  const loading = signal(true);
  const busy = signal(false);
  const poolModalOpen = signal(false);
  const datasetModalOpen = signal(false);

  async function refresh() {
    loading.set(true);
    try {
      data.set(await nasZfsApi.overview());
    } catch (err: any) {
      toast.error(err?.message || "Failed to inspect ZFS");
    } finally {
      loading.set(false);
    }
  }

  async function handleScrub(pool: string, stop = false) {
    busy.set(true);
    try {
      const res = await nasZfsApi.scrubPool(pool, stop);
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Scrub action failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleDestroyPool(pool: string) {
    const ok = await askConfirm({
      title: `Destroy ZFS pool '${pool}'?`,
      description: "Permanently destroys the pool and all folders, virtual disks, and snapshots inside it.",
      confirmLabel: "Destroy Pool",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await nasZfsApi.destroyPool(pool);
      toast.info(res.message);
      await Promise.all([refresh(), refreshStorage()]);
    } catch (err: any) {
      toast.error(err?.message || "Destroy pool failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleTakeSnapshot(dataset: string) {
    const stamp = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
    const snap = window.prompt(`Snapshot name for ${dataset}:`, `snap-${stamp}`);
    if (!snap?.trim()) return;
    busy.set(true);
    try {
      const res = await nasZfsApi.createSnapshot(dataset, snap.trim());
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Snapshot failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleDestroyDataset(name: string) {
    const ok = await askConfirm({
      title: `Destroy dataset '${name}'?`,
      description: "Deletes this folder or virtual disk along with its snapshots.",
      confirmLabel: "Destroy",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await nasZfsApi.destroyDataset(name);
      toast.info(res.message);
      await Promise.all([refresh(), refreshStorage()]);
    } catch (err: any) {
      toast.error(err?.message || "Destroy dataset failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleCloneSnap(snap: ZfsSnapshotInfo) {
    const target = window.prompt(
      `Clone '${snap.name}' to new dataset:`,
      `${snap.dataset}-clone`
    );
    if (!target?.trim()) return;
    busy.set(true);
    try {
      const res = await nasZfsApi.cloneSnapshot(snap.name, target.trim());
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Clone failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleRollbackSnap(snap: ZfsSnapshotInfo) {
    const ok = await askConfirm({
      title: `Rollback '${snap.dataset}' to '${snap.snap_name}'?`,
      description: "Reverts dataset state and discards newer snapshots on this dataset.",
      confirmLabel: "Rollback",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await nasZfsApi.rollbackSnapshot(snap.name);
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Rollback failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteSnap(snap: ZfsSnapshotInfo) {
    busy.set(true);
    try {
      const res = await nasZfsApi.destroySnapshot(snap.name);
      toast.info(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Delete snapshot failed");
    } finally {
      busy.set(false);
    }
  }

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel" style="padding: 14px 18px">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <Database size={15} color="#b4a7e8" />
            <div>
              <div class="panel-title">ZFS Storage</div>
              <div class="panel-sub">RAID drive pools, shared folders, virtual disks, and instant snapshots</div>
            </div>
          </div>
          <div class="row" style="gap: 6px">
            <Show when={() => isAdmin() && data() !== null && !data()!.zfs_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => void installHostComponent("zfs")}
                >
                  <Download size={12} />
                  <span>Install OpenZFS</span>
                </button>
              )}
            </Show>
            <Show when={() => isAdmin() && data()?.zfs_installed === true}>
              {() => (
                <>
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onClick={() => poolModalOpen.set(true)}
                  >
                    <Plus size={12} />
                    <span>New Pool</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={() => (data()?.pools.length ?? 0) === 0}
                    onClick={() => datasetModalOpen.set(true)}
                  >
                    <Plus size={12} />
                    <span>New Folder / Disk</span>
                  </button>
                </>
              )}
            </Show>
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
              <RefreshCw size={12} />
              <span>Refresh</span>
            </button>
          </div>
        </div>
      </section>

      <Show
        when={() => (data()?.pools.length ?? 0) > 0}
        fallback={
          <section class="panel">
            <div class="empty">
              {() =>
                loading()
                  ? "Inspecting ZFS pools…"
                  : data()?.zfs_installed === false
                    ? "ZFS is not installed on this machine."
                    : "No ZFS pools yet. Create a pool from unused drives to get started."
              }
            </div>
          </section>
        }
      >
        {() => (
          <For<ZfsPoolInfo>
            each={() => data()?.pools ?? []}
            by={(p) =>
              `${p.name}:${p.health}:${p.alloc_bytes}:${p.size_bytes}:${p.capacity_pct}:${p.scan_summary}:${p.vdevs.length}:${isAdmin()}`
            }
          >
            {(p) => {
              const healthy = p.health === "ONLINE";
              const tone = p.capacity_pct > 85 ? "rose" : p.capacity_pct > 70 ? "peach" : "sage";
              const scrubbing = p.scan_summary.toLowerCase().includes("in progress");
              return (
                <section class="panel">
                  <div class="panel-header">
                    <div class="row" style="gap: 8px">
                      <span class="panel-title mono">{p.name}</span>
                      <span class={healthy ? "badge badge-sage" : "badge badge-rose"}>{p.health}</span>
                      <span class="badge badge-muted mono">{`${fmtMem(p.alloc_bytes)} / ${fmtMem(p.size_bytes)}`}</span>
                      {p.frag_pct !== null ? (
                        <span class="badge badge-muted mono">{`Frag ${p.frag_pct}%`}</span>
                      ) : null}
                    </div>
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="gap: 6px">
                          <button
                            type="button"
                            class="btn btn-sm"
                            disabled={busy}
                            onClick={() => void handleScrub(p.name, scrubbing)}
                          >
                            {scrubbing ? <Square size={12} /> : <Play size={12} />}
                            <span>{scrubbing ? "Stop Check" : "Check Health"}</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            style="color: var(--rose)"
                            disabled={busy}
                            onClick={() => void handleDestroyPool(p.name)}
                          >
                            <Trash2 size={12} />
                          </button>
                        </div>
                      )}
                    </Show>
                  </div>
                  <div class="meter" style="margin-top: 8px">
                    <div class={`meter-fill ${tone}`} style={`width: ${Math.min(100, p.capacity_pct)}%`} />
                  </div>
                  {p.scan_summary ? (
                    <div class="panel-sub mono" style="margin-top: 8px">{`Scan: ${p.scan_summary}`}</div>
                  ) : null}
                  {p.vdevs.length > 0 ? (
                    <div class="table-shell" style="margin-top: 10px">
                      <table>
                        <thead>
                          <tr>
                            <th>Drive / Group</th>
                            <th>Status</th>
                            <th>Read Errors</th>
                            <th>Write Errors</th>
                            <th>Checksum</th>
                          </tr>
                        </thead>
                        <tbody>
                          {p.vdevs.map((v) => (
                            <tr>
                              <td class="mono" style={`padding-left: ${12 + v.depth * 18}px`}>
                                {v.name}
                              </td>
                              <td>
                                <span class={v.state === "ONLINE" ? "badge badge-sage" : "badge badge-rose"}>
                                  {v.state}
                                </span>
                              </td>
                              <td class="mono">{v.read_errors}</td>
                              <td class="mono">{v.write_errors}</td>
                              <td class="mono">{v.cksum_errors}</td>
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

      <Show when={() => (data()?.datasets.length ?? 0) > 0}>
        {() => (
          <section class="table-shell">
            <div class="table-bar">
              <span class="panel-title">Folders &amp; Virtual Disks</span>
              <span class="panel-sub mono">{() => `${data()?.datasets.length ?? 0} total`}</span>
            </div>
            <table>
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Type</th>
                  <th>Used</th>
                  <th>Available / Size</th>
                  <th>Compression</th>
                  <th>Mount Folder</th>
                  <th style="width: 120px; text-align: right">Actions</th>
                </tr>
              </thead>
              <tbody>
                <For<ZfsDatasetInfo>
                  each={() => data()?.datasets ?? []}
                  by={(d) => `${d.name}:${d.kind}:${d.used_bytes}:${d.avail_bytes}:${d.mountpoint}:${isAdmin()}`}
                >
                  {(d) => (
                    <tr>
                      <td class="mono" style="font-weight: 700">{d.name}</td>
                      <td>
                        <span class={d.kind === "volume" ? "badge badge-accent" : "badge badge-muted"}>
                          {d.kind === "volume" ? "Virtual Disk" : "Folder"}
                        </span>
                      </td>
                      <td class="mono">{fmtMem(d.used_bytes)}</td>
                      <td class="mono">
                        {d.kind === "volume" ? fmtMem(d.volsize_bytes) : fmtMem(d.avail_bytes)}
                      </td>
                      <td class="mono">{d.compression}</td>
                      <td class="mono">{d.mountpoint}</td>
                      <td style="text-align: right">
                        <Show when={isAdmin}>
                          {() => (
                            <div class="row" style="gap: 4px; justify-content: flex-end">
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title="Take snapshot"
                                disabled={busy}
                                onClick={() => void handleTakeSnapshot(d.name)}
                              >
                                <Camera size={13} />
                              </button>
                              {d.name.includes("/") ? (
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  style="color: var(--rose)"
                                  title="Destroy dataset"
                                  disabled={busy}
                                  onClick={() => void handleDestroyDataset(d.name)}
                                >
                                  <Trash2 size={13} />
                                </button>
                              ) : null}
                            </div>
                          )}
                        </Show>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </section>
        )}
      </Show>

      <Show when={() => (data()?.snapshots.length ?? 0) > 0}>
        {() => (
          <section class="table-shell">
            <div class="table-bar">
              <span class="panel-title">ZFS Snapshots</span>
              <span class="panel-sub mono">{() => `${data()?.snapshots.length ?? 0} snapshot(s)`}</span>
            </div>
            <table>
              <thead>
                <tr>
                  <th>Snapshot</th>
                  <th>Used</th>
                  <th>Referenced</th>
                  <th style="width: 150px; text-align: right">Actions</th>
                </tr>
              </thead>
              <tbody>
                <For<ZfsSnapshotInfo>
                  each={() => data()?.snapshots ?? []}
                  by={(s) => `${s.name}:${s.used_bytes}:${s.refer_bytes}:${isAdmin()}`}
                >
                  {(s) => (
                    <tr>
                      <td class="mono" style="font-weight: 700">{s.name}</td>
                      <td class="mono">{fmtMem(s.used_bytes)}</td>
                      <td class="mono">{fmtMem(s.refer_bytes)}</td>
                      <td style="text-align: right">
                        <Show when={isAdmin}>
                          {() => (
                            <div class="row" style="gap: 4px; justify-content: flex-end">
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title="Clone snapshot"
                                disabled={busy}
                                onClick={() => void handleCloneSnap(s)}
                              >
                                <Copy size={13} />
                              </button>
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title="Rollback dataset"
                                disabled={busy}
                                onClick={() => void handleRollbackSnap(s)}
                              >
                                <RotateCcw size={13} />
                              </button>
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                style="color: var(--rose)"
                                title="Delete snapshot"
                                disabled={busy}
                                onClick={() => void handleDeleteSnap(s)}
                              >
                                <Trash2 size={13} />
                              </button>
                            </div>
                          )}
                        </Show>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </section>
        )}
      </Show>

      <ZfsModals
        poolModalOpen={poolModalOpen}
        datasetModalOpen={datasetModalOpen}
        defaultPool={() => data()?.pools[0]?.name ?? ""}
        onChanged={() => void Promise.all([refresh(), refreshStorage()])}
      />
    </div>
  );
}

import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  Download,
  HardDrive,
  Play,
  Plus,
  RefreshCw,
  Square,
  Trash2
} from "lucide-react";
import {
  api,
  type CloudMountStatus,
  type OffloadRouteInfo
} from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { isAdmin, offloads, taskDrawerOpen } from "../../store";

export function CloudMountsPanel() {
  const mounts = signal<CloudMountStatus[]>([]);
  const rcloneOk = signal(true);
  const fuseOk = signal(true);
  const loading = signal(true);
  const busyId = signal<string | null>(null);

  // Create Mount modal
  const addOpen = signal(false);
  const selRoute = signal("");
  const mountPath = signal("");
  const cacheMax = signal("10G");
  const readOnly = signal(false);
  const autoMount = signal(true);
  const saving = signal(false);

  const s3Routes = computed<OffloadRouteInfo[]>(() =>
    offloads().routes.filter((r) => r.engine === "s3")
  );

  async function refresh() {
    loading.set(true);
    try {
      const res = await api.listCloudMounts();
      mounts.set(res.mounts);
      rcloneOk.set(res.rclone_installed);
      fuseOk.set(res.fuse_installed);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load tiered cloud mounts");
    } finally {
      loading.set(false);
    }
  }

  function openAddModal() {
    const first = s3Routes()[0]?.id ?? "";
    selRoute.set(first);
    mountPath.set(first ? `/run/nexus/fuse/${first}` : "");
    cacheMax.set("10G");
    readOnly.set(false);
    autoMount.set(true);
    addOpen.set(true);
  }

  async function installRclone() {
    try {
      await api.installComponent("rclone");
      toast.info("Installing rclone + fuse3 — watch progress in Activity");
      taskDrawerOpen.set(true);
    } catch (err: any) {
      toast.error(err?.message || "Failed to start installation");
    }
  }

  async function handleCreate(e: Event) {
    e.preventDefault();
    const rid = selRoute().trim() || s3Routes()[0]?.id || "";
    if (!rid) {
      toast.error("Create an S3 offload route first");
      return;
    }
    saving.set(true);
    try {
      await api.createCloudMount({
        route_id: rid,
        mount_path: mountPath().trim() || undefined,
        cache_max_size: cacheMax().trim() || "10G",
        read_only: readOnly(),
        auto_mount: autoMount(),
        mount_now: true
      });
      addOpen.set(false);
      await refresh();
      toast.success(`Mounted tiered cloud filesystem for '${rid}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create cloud mount");
      await refresh();
    } finally {
      saving.set(false);
    }
  }

  async function handleToggle(m: CloudMountStatus) {
    busyId.set(m.route_id);
    try {
      if (m.mounted) {
        await api.unmountCloudRoute(m.route_id);
        toast.info(`Unmounted '${m.route_id}'`);
      } else {
        await api.mountCloudRoute(m.route_id);
        toast.success(`Mounted '${m.route_id}' at ${m.mount_path}`);
      }
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Mount action failed");
      await refresh();
    } finally {
      busyId.set(null);
    }
  }

  async function handleDelete(m: CloudMountStatus) {
    const ok = await askConfirm({
      title: `Remove cloud mount '${m.route_id}'?`,
      description: `Unmounts '${m.mount_path}' from the host. Cloud objects inside bucket '${m.bucket}' are NOT deleted.`,
      confirmLabel: "Remove Mount",
      danger: true
    });
    if (!ok) return;
    busyId.set(m.route_id);
    try {
      await api.deleteCloudMount(m.route_id);
      await refresh();
      toast.info(`Removed cloud mount '${m.route_id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to remove cloud mount");
    } finally {
      busyId.set(null);
    }
  }

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <Show when={() => !loading() && (!rcloneOk() || !fuseOk())}>
        {() => (
          <section
            class="panel"
            style="border-color: var(--peach); display: flex; flex-direction: row; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap"
          >
            <div class="row" style="gap: 10px">
              <AlertTriangle size={16} color="#e8c49e" />
              <div>
                <div class="panel-title">Host FUSE Tools Required</div>
                <div class="panel-sub">
                  Install rclone + fuse3 on this host to mount S3 offload routes as NVMe-cached POSIX
                  directories for LXC, OCI, and QEMU workloads.
                </div>
              </div>
            </div>
            <Show when={isAdmin}>
              {() => (
                <button type="button" class="btn btn-primary btn-sm" onClick={() => void installRclone()}>
                  <Download size={12} />
                  <span>Install rclone + FUSE3</span>
                </button>
              )}
            </Show>
          </section>
        )}
      </Show>

      <section class="table-shell">
        <div class="table-bar">
          <div>
            <div class="row" style="gap: 8px">
              <HardDrive size={15} />
              <span class="panel-title">Tiered Cloud Filesystem Mounts</span>
            </div>
            <div class="panel-sub">
              Mounts any S3 offload route locally through Nexus (NVMe VFS cache + Vault AES-256-GCM +
              budget guardrails). Attach to workloads as offload.&lt;route&gt;.
            </div>
          </div>
          <div class="row" style="gap: 6px">
            <button
              type="button"
              class="btn btn-sm"
              disabled={loading}
              onClick={() => void refresh()}
            >
              <RefreshCw size={12} />
              <span>Refresh</span>
            </button>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  disabled={() => s3Routes().length === 0}
                  onClick={openAddModal}
                >
                  <Plus size={12} />
                  <span>New Cloud Mount</span>
                </button>
              )}
            </Show>
          </div>
        </div>

        <table>
          <thead>
            <tr>
              <th>Offload Route</th>
              <th>Host Mount Path</th>
              <th>NVMe VFS Cache</th>
              <th>Access</th>
              <th>Boot</th>
              <th>Status</th>
              <th style="width: 150px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<CloudMountStatus>
              each={mounts}
              by={(m) => `${m.route_id}:${m.mounted}:${m.pid ?? 0}:${m.last_error ?? ""}`}
              fallback={
                <tr>
                  <td colSpan={7}>
                    <div class="empty">
                      {() =>
                        s3Routes().length === 0
                          ? "Create an S3 offload route first to mount it as a tiered POSIX filesystem."
                          : loading()
                            ? "Loading cloud mounts…"
                            : "No tiered cloud mounts configured yet — click New Cloud Mount."
                      }
                    </div>
                  </td>
                </tr>
              }
            >
              {(m) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {m.route_id}
                  </td>
                  <td class="mono">
                    <CopyChip value={m.mount_path} />
                  </td>
                  <td class="mono">{m.cache_max_size}</td>
                  <td>
                    <span class={m.read_only ? "badge badge-muted" : "badge badge-accent"}>
                      {m.read_only ? "Read-Only" : "Read-Write"}
                    </span>
                  </td>
                  <td class="mono panel-sub">{m.auto_mount ? "Auto" : "Manual"}</td>
                  <td>
                    <span class={m.mounted ? "badge badge-sage" : "badge badge-muted"}>
                      <span class={m.mounted ? "dot dot-sage" : "dot dot-dim"} />
                      <span>{m.mounted ? "Mounted" : "Stopped"}</span>
                    </span>
                  </td>
                  <td>
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                          <button
                            type="button"
                            class="btn btn-sm"
                            disabled={() => busyId() === m.route_id}
                            onClick={() => void handleToggle(m)}
                          >
                            {m.mounted ? <Square size={11} /> : <Play size={11} />}
                            <span>{m.mounted ? "Unmount" : "Mount"}</span>
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            title="Remove mount"
                            onClick={() => void handleDelete(m)}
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

      <Modal open={addOpen} onOpenChange={(v) => addOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreate(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">New Tiered Cloud Mount</h2>
                <p class="panel-sub">
                  Exposes an encrypted S3 offload route as a local POSIX directory with NVMe write-back
                  VFS caching.
                </p>
              </div>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => addOpen.set(false)}>
                ✕
              </button>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">S3 Offload Route</label>
                <select
                  class="input mono"
                  value={selRoute}
                  onChange={(e: Event) => {
                    const v = (e.target as HTMLSelectElement).value;
                    selRoute.set(v);
                    mountPath.set(`/run/nexus/fuse/${v}`);
                  }}
                >
                  <For<OffloadRouteInfo> each={s3Routes} by={(r) => r.id}>
                    {(r) => <option value={r.id}>{r.id}</option>}
                  </For>
                </select>
              </div>
              <div class="field">
                <label class="field-label">Local NVMe VFS Cache Limit</label>
                <input
                  class="input mono"
                  placeholder="10G"
                  value={cacheMax}
                  onInput={(e: Event) => cacheMax.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="field">
              <label class="field-label">Host Mount Path</label>
              <input
                class="input mono"
                value={mountPath}
                onInput={(e: Event) => mountPath.set((e.target as HTMLInputElement).value)}
              />
              <span class="panel-sub">
                Keep default /run/nexus/fuse/&lt;route&gt; so workloads attach it via offload.&lt;route&gt;.
              </span>
            </div>

            <div class="row" style="gap: 18px; flex-wrap: wrap">
              <label class="row" style="gap: 8px; cursor: pointer">
                <input
                  type="checkbox"
                  checked={autoMount}
                  onChange={(e: Event) => autoMount.set((e.target as HTMLInputElement).checked)}
                />
                <span class="panel-sub">Auto-mount on host boot</span>
              </label>
              <label class="row" style="gap: 8px; cursor: pointer">
                <input
                  type="checkbox"
                  checked={readOnly}
                  onChange={(e: Event) => readOnly.set((e.target as HTMLInputElement).checked)}
                />
                <span class="panel-sub">Mount read-only</span>
              </label>
            </div>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => addOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={saving}>
                {() => (saving() ? "Mounting…" : "Create & Mount")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

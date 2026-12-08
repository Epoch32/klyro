import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  Download,
  Edit3,
  FolderKanban,
  Plus,
  RefreshCw,
  Trash2,
  UserPlus,
  Users
} from "lucide-react";
import {
  nasSharesApi,
  type NasShare,
  type SharesOverview,
  type SmbSessionInfo
} from "../../api/nasShares";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { installHostComponent, isAdmin } from "../../store";
import { ShareModals } from "./ShareModals";

export function SharesTab() {
  const data = signal<SharesOverview | null>(null);
  const loading = signal(true);
  const busy = signal(false);

  const shareModalOpen = signal(false);
  const editingShare = signal<NasShare | null>(null);
  const userModalOpen = signal(false);

  const hostOrigin = typeof window !== "undefined" ? window.location.origin : "";
  const hostName = typeof window !== "undefined" ? window.location.hostname : "klyro";

  async function refresh() {
    loading.set(true);
    try {
      data.set(await nasSharesApi.overview());
    } catch (err: any) {
      toast.error(err?.message || "Failed to load NAS shares");
    } finally {
      loading.set(false);
    }
  }

  function openShareEditor(share?: NasShare) {
    editingShare.set(share ?? null);
    shareModalOpen.set(true);
  }

  async function handleDeleteShare(share: NasShare) {
    const ok = await askConfirm({
      title: `Delete share '${share.name}'?`,
      description: `Removes SMB/NFS/WebDAV exposure for '${share.path}'. Files on disk are NOT deleted.`,
      confirmLabel: "Remove Share",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await nasSharesApi.deleteShare(share.id);
      toast.info(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Delete failed");
    } finally {
      busy.set(false);
    }
  }

  async function removeSmbUser(user: string) {
    busy.set(true);
    try {
      const res = await nasSharesApi.deleteSmbUser(user);
      toast.info(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to remove SMB account");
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
            <FolderKanban size={15} color="#b4a7e8" />
            <div>
              <div class="panel-title">Managed NAS Shares (SMB · NFS · WebDAV)</div>
              <div class="panel-sub">Expose local folders, ZFS datasets, MergerFS pools, or cloud mounts over the network</div>
            </div>
          </div>
          <div class="row" style="gap: 6px; flex-wrap: wrap">
            <Show when={() => isAdmin() && data() !== null && !data()!.samba_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => void installHostComponent("samba")}
                >
                  <Download size={12} />
                  <span>Install Samba</span>
                </button>
              )}
            </Show>
            <Show when={() => isAdmin() && data() !== null && !data()!.nfs_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => void installHostComponent("nfs")}
                >
                  <Download size={12} />
                  <span>Install NFS</span>
                </button>
              )}
            </Show>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => openShareEditor()}
                >
                  <Plus size={12} />
                  <span>New Share</span>
                </button>
              )}
            </Show>
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh()}>
              <RefreshCw size={12} />
              <span>Refresh</span>
            </button>
          </div>
        </div>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <span class="panel-title">Configured Shares</span>
          <span class="panel-sub mono">{() => `${data()?.shares.length ?? 0} share(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Share</th>
              <th>Backing Path</th>
              <th>Protocols</th>
              <th>Mount Endpoints</th>
              <th style="width: 96px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<NasShare>
              each={() => data()?.shares ?? []}
              by={(s) =>
                `${s.id}:${s.path}:${s.smb_enabled}:${s.nfs_enabled}:${s.webdav_enabled}:${s.smb_time_machine}:${s.smb_read_only}:${isAdmin()}`
              }
              fallback={
                <tr>
                  <td colSpan={5}>
                    <div class="empty">No NAS shares configured yet. Click "New Share" to expose a directory.</div>
                  </td>
                </tr>
              }
            >
              {(s) => (
                <tr>
                  <td>
                    <div class="mono" style="font-weight: 700">{s.id}</div>
                    {s.comment ? <div class="panel-sub">{s.comment}</div> : null}
                  </td>
                  <td class="mono">{s.path}</td>
                  <td>
                    <div class="row" style="gap: 4px; flex-wrap: wrap">
                      {s.smb_enabled ? (
                        <span class="badge badge-accent">{s.smb_read_only ? "SMB RO" : "SMB RW"}</span>
                      ) : null}
                      {s.smb_time_machine ? (
                        <span class="badge badge-sage">Time Machine</span>
                      ) : null}
                      {s.nfs_enabled ? (
                        <span class="badge badge-peach">{s.nfs_read_only ? "NFS RO" : "NFS RW"}</span>
                      ) : null}
                      {s.webdav_enabled ? (
                        <span class="badge badge-muted">WebDAV</span>
                      ) : null}
                    </div>
                  </td>
                  <td>
                    <div style="display: flex; flex-direction: column; gap: 4px">
                      {s.smb_enabled ? <CopyChip value={`smb://${hostName}/${s.id}`} /> : null}
                      {s.nfs_enabled ? <CopyChip value={`${hostName}:${s.path}`} /> : null}
                      {s.webdav_enabled ? <CopyChip value={`${hostOrigin}/webdav/${s.id}/`} /> : null}
                    </div>
                  </td>
                  <td style="text-align: right">
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="gap: 4px; justify-content: flex-end">
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            title="Edit share"
                            onClick={() => openShareEditor(s)}
                          >
                            <Edit3 size={13} />
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            style="color: var(--rose)"
                            title="Delete share"
                            disabled={busy}
                            onClick={() => void handleDeleteShare(s)}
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

      <div class="field-row" style="align-items: start">
        <section class="panel" style="padding: 14px 18px">
          <div class="panel-header" style="margin-bottom: 10px">
            <div class="row" style="gap: 8px">
              <Users size={15} color="#9ed1b2" />
              <span class="panel-title">SMB Accounts</span>
            </div>
            <Show when={() => isAdmin() && data()?.samba_installed === true}>
              {() => (
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => userModalOpen.set(true)}
                >
                  <UserPlus size={12} />
                  <span>Add User</span>
                </button>
              )}
            </Show>
          </div>
          <For<string>
            each={() => data()?.smb_users ?? []}
            by={(u) => `${u}:${isAdmin()}`}
            fallback={<div class="panel-sub">No Samba accounts configured yet.</div>}
          >
            {(u) => (
              <div class="row" style="justify-content: space-between; padding: 6px 0; border-bottom: 1px solid var(--border)">
                <span class="mono">{u}</span>
                <Show when={isAdmin}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-ghost btn-sm"
                      style="color: var(--rose)"
                      disabled={busy}
                      onClick={() => void removeSmbUser(u)}
                    >
                      <Trash2 size={12} />
                    </button>
                  )}
                </Show>
              </div>
            )}
          </For>
        </section>

        <section class="panel" style="padding: 14px 18px">
          <div class="panel-header" style="margin-bottom: 10px">
            <span class="panel-title">Live SMB Client Sessions</span>
            <span class="panel-sub mono">{() => `${data()?.sessions.length ?? 0} active`}</span>
          </div>
          <For<SmbSessionInfo>
            each={() => data()?.sessions ?? []}
            by={(s) => `${s.pid}:${s.username}:${s.ip}:${s.protocol}`}
            fallback={<div class="panel-sub">No active SMB client connections.</div>}
          >
            {(s) => (
              <div class="row" style="justify-content: space-between; padding: 6px 0; border-bottom: 1px solid var(--border)">
                <span class="mono">{`${s.username} @ ${s.machine}`}</span>
                <span class="badge badge-sage mono">{s.protocol}</span>
              </div>
            )}
          </For>
        </section>
      </div>

      <ShareModals
        shareModalOpen={shareModalOpen}
        editingShare={editingShare}
        userModalOpen={userModalOpen}
        onSaved={() => void refresh()}
      />
    </div>
  );
}

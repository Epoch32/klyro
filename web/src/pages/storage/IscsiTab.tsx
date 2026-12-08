import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, Edit3, HardDrive, Plus, RefreshCw, Server, Trash2 } from "lucide-react";
import { nasIscsiApi, type IscsiOverview, type IscsiTargetView } from "../../api/nasIscsi";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { installHostComponent, isAdmin } from "../../store";

export function IscsiTab() {
  const data = signal<IscsiOverview | null>(null);
  const loading = signal(true);
  const busy = signal(false);

  const modalOpen = signal(false);
  const tId = signal("");
  const tIqn = signal("");
  const tKind = signal<"block" | "fileio">("fileio");
  const tPath = signal("");
  const tSizeGb = signal(50);
  const tPortalIp = signal("0.0.0.0");
  const tPortalPort = signal(3260);
  const tInitiators = signal("");
  const tChap = signal(false);
  const tChapUser = signal("");
  const tChapPass = signal("");
  const tRo = signal(false);

  const hostName = typeof window !== "undefined" ? window.location.hostname : "klyro";

  async function refresh() {
    loading.set(true);
    try {
      data.set(await nasIscsiApi.overview());
    } catch (err: any) {
      toast.error(err?.message || "Failed to load iSCSI SAN targets");
    } finally {
      loading.set(false);
    }
  }

  function openEditor(t?: IscsiTargetView) {
    tId.set(t?.id ?? "");
    tIqn.set(t?.iqn ?? "");
    tKind.set(t?.backstore_kind ?? "fileio");
    tPath.set(t?.backing_path ?? "");
    tSizeGb.set(t?.size_gb ?? 50);
    tPortalIp.set(t?.portal_ip ?? "0.0.0.0");
    tPortalPort.set(t?.portal_port ?? 3260);
    tInitiators.set(t?.allowed_initiators.join("\n") ?? "");
    tChap.set(t?.chap_enabled ?? false);
    tChapUser.set(t?.chap_user ?? "");
    tChapPass.set("");
    tRo.set(t?.read_only ?? false);
    modalOpen.set(true);
  }

  async function submitTarget(e: Event) {
    e.preventDefault();
    if (!tId().trim()) {
      toast.error("Target ID is required");
      return;
    }
    busy.set(true);
    try {
      const res = await nasIscsiApi.upsertTarget({
        id: tId().trim(),
        iqn: tIqn().trim(),
        backstore_kind: tKind(),
        backing_path: tPath().trim(),
        size_gb: tSizeGb(),
        portal_ip: tPortalIp().trim() || "0.0.0.0",
        portal_port: tPortalPort() || 3260,
        allowed_initiators: tInitiators()
          .split(/\r?\n/)
          .map((s) => s.trim())
          .filter(Boolean),
        chap_enabled: tChap(),
        chap_user: tChapUser().trim(),
        chap_password: tChapPass(),
        read_only: tRo(),
        enabled: true
      });
      modalOpen.set(false);
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save iSCSI target");
    } finally {
      busy.set(false);
    }
  }

  async function removeTarget(t: IscsiTargetView) {
    const ok = await askConfirm({
      title: `Remove iSCSI target '${t.iqn}'?`,
      description:
        "Stops sharing this network drive. The underlying disk or image file is not erased.",
      confirmLabel: "Remove Target",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      const res = await nasIscsiApi.deleteTarget(t.id);
      toast.info(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Delete failed");
    } finally {
      busy.set(false);
    }
  }

  async function handleApplyAll() {
    busy.set(true);
    try {
      const res = await nasIscsiApi.applyAll();
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to apply iSCSI changes");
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
            <Server size={15} color="#b4a7e8" />
            <div>
              <div class="panel-title">Network Block Drives (iSCSI)</div>
              <div class="panel-sub">Share virtual hard drives over the network for Windows, Linux, or other servers</div>
            </div>
          </div>
          <div class="row" style="gap: 6px; flex-wrap: wrap">
            <Show when={() => isAdmin() && data() !== null && !data()!.targetcli_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => void installHostComponent("targetcli")}
                >
                  <Download size={12} />
                  <span>Install iSCSI Server</span>
                </button>
              )}
            </Show>
            <Show when={isAdmin}>
              {() => (
                <>
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onClick={() => openEditor()}
                  >
                    <Plus size={12} />
                    <span>New Network Drive</span>
                  </button>
                  <Show when={() => data()?.targetcli_installed === true}>
                    {() => (
                      <button
                        type="button"
                        class="btn btn-sm"
                        disabled={busy}
                        onClick={() => void handleApplyAll()}
                      >
                        Apply Changes
                      </button>
                    )}
                  </Show>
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

      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <HardDrive size={14} />
            <span class="panel-title">Shared Network Drives</span>
          </div>
          <span class="panel-sub mono">{() => `${data()?.targets.length ?? 0} target(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Drive ID &amp; Connect Command</th>
              <th>Storage</th>
              <th>Address &amp; Login</th>
              <th>Status</th>
              <th style="width: 96px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<IscsiTargetView>
              each={() => data()?.targets ?? []}
              by={(t) =>
                `${t.id}:${t.iqn}:${t.backing_path}:${t.active_in_kernel}:${t.chap_enabled}:${t.read_only}:${isAdmin()}`
              }
              fallback={
                <tr>
                  <td colSpan={5}>
                    <div class="empty">
                      No network drives shared yet. Create a virtual disk file or share an existing ZFS volume.
                    </div>
                  </td>
                </tr>
              }
            >
              {(t) => (
                <tr>
                  <td>
                    <div style="display: flex; flex-direction: column; gap: 4px">
                      <CopyChip value={t.iqn} />
                      <span class="panel-sub mono">
                        {`iscsiadm -m discovery -t st -p ${hostName}:${t.portal_port}`}
                      </span>
                    </div>
                  </td>
                  <td>
                    <div class="row" style="gap: 6px">
                      <span class="badge badge-accent mono">{t.backstore_kind.toUpperCase()}</span>
                      {t.backstore_kind === "fileio" ? (
                        <span class="badge badge-muted mono">{`${t.size_gb}G`}</span>
                      ) : null}
                    </div>
                    <div class="panel-sub mono" style="margin-top: 4px">{t.backing_path}</div>
                  </td>
                  <td>
                    <div class="mono">{`${t.portal_ip}:${t.portal_port}`}</div>
                    <div class="row" style="gap: 4px; margin-top: 4px">
                      <span class={t.chap_enabled ? "badge badge-sage" : "badge badge-muted"}>
                        {t.chap_enabled ? `Password (${t.chap_user})` : "No Password"}
                      </span>
                      <span class="badge badge-muted">
                        {t.allowed_initiators.length > 0
                          ? `${t.allowed_initiators.length} allowed`
                          : "Any LAN client"}
                      </span>
                    </div>
                  </td>
                  <td>
                    <span class={t.active_in_kernel ? "badge badge-sage" : "badge badge-peach"}>
                      {t.active_in_kernel ? "Active" : "Inactive"}
                    </span>
                  </td>
                  <td style="text-align: right">
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="gap: 4px; justify-content: flex-end">
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            title="Edit target"
                            onClick={() => openEditor(t)}
                          >
                            <Edit3 size={13} />
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            style="color: var(--rose)"
                            title="Remove target"
                            disabled={busy}
                            onClick={() => void removeTarget(t)}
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

      <Modal open={modalOpen} onOpenChange={(v) => modalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitTarget(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Configure Network Drive (iSCSI)</h2>
              <button type="button" class="btn btn-ghost btn-sm" onClick={() => modalOpen.set(false)}>
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Target ID</label>
                <input
                  class="input mono"
                  placeholder="proxmox-lun0"
                  value={tId}
                  onInput={(e: Event) => tId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">IQN (optional — auto-generated)</label>
                <input
                  class="input mono"
                  placeholder="iqn.2026-01.org.klyro:proxmox-lun0"
                  value={tIqn}
                  onInput={(e: Event) => tIqn.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Storage Type</label>
                <select
                  class="input"
                  value={tKind}
                  onChange={(e: Event) =>
                    tKind.set((e.target as HTMLSelectElement).value as "block" | "fileio")
                  }
                >
                  <option value="fileio">Virtual Disk File (auto-created)</option>
                  <option value="block">Raw Drive or ZFS Volume</option>
                </select>
              </div>
              <Show when={() => tKind() === "fileio"}>
                {() => (
                  <div class="field">
                    <label class="field-label">Virtual Size (GB)</label>
                    <input
                      type="number"
                      class="input mono"
                      value={() => String(tSizeGb())}
                      onInput={(e: Event) =>
                        tSizeGb.set(Number((e.target as HTMLInputElement).value) || 10)
                      }
                    />
                  </div>
                )}
              </Show>
            </div>
            <div class="field">
              <label class="field-label">
                {() =>
                  tKind() === "block"
                    ? "Drive or ZFS Volume Path (e.g. /dev/zvol/tank/lun0)"
                    : "Backing Image Path (blank = auto /var/lib/klyro/iscsi/<id>.img)"
                }
              </label>
              <input
                class="input mono"
                value={tPath}
                onInput={(e: Event) => tPath.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Portal Listen IP</label>
                <input
                  class="input mono"
                  value={tPortalIp}
                  onInput={(e: Event) => tPortalIp.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Portal Port</label>
                <input
                  type="number"
                  class="input mono"
                  value={() => String(tPortalPort())}
                  onInput={(e: Event) =>
                    tPortalPort.set(Number((e.target as HTMLInputElement).value) || 3260)
                  }
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">Allowed Client IDs (optional — leave blank for LAN access)</label>
              <textarea
                class="input mono"
                rows={2}
                placeholder="iqn.1993-08.org.debian:01:workstation"
                value={tInitiators}
                onInput={(e: Event) => tInitiators.set((e.target as HTMLTextAreaElement).value)}
              />
            </div>
            <div class="row" style="gap: 14px; font-size: 12px">
              <label class="row" style="gap: 5px">
                <input
                  type="checkbox"
                  checked={tChap}
                  onChange={(e: Event) => tChap.set((e.target as HTMLInputElement).checked)}
                />
                <span>Require login password (CHAP)</span>
              </label>
              <label class="row" style="gap: 5px">
                <input
                  type="checkbox"
                  checked={tRo}
                  onChange={(e: Event) => tRo.set((e.target as HTMLInputElement).checked)}
                />
                <span>Read-only drive</span>
              </label>
            </div>
            <Show when={tChap}>
              {() => (
                <div class="field-row">
                  <div class="field">
                    <label class="field-label">CHAP Username</label>
                    <input
                      class="input mono"
                      value={tChapUser}
                      onInput={(e: Event) => tChapUser.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                  <div class="field">
                    <label class="field-label">CHAP Password</label>
                    <input
                      type="password"
                      class="input mono"
                      placeholder="12-16 chars recommended"
                      value={tChapPass}
                      onInput={(e: Event) => tChapPass.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                </div>
              )}
            </Show>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => modalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save &amp; Apply Target
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

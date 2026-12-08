import { effect, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { nasSharesApi, type NasShare } from "../../api/nasShares";
import { Modal } from "../../components/Modal";

const EMPTY_SHARE: NasShare = {
  id: "",
  name: "",
  path: "/srv/share",
  comment: "",
  enabled: true,
  smb_enabled: true,
  smb_guest_ok: false,
  smb_read_only: false,
  smb_time_machine: false,
  smb_valid_users: [],
  nfs_enabled: false,
  nfs_allowed_cidrs: ["10.0.0.0/8", "192.168.0.0/16"],
  nfs_read_only: false,
  nfs_root_squash: true,
  webdav_enabled: true,
  webdav_read_only: false
};

export function ShareModals(props: {
  shareModalOpen: WritableSignal<boolean>;
  editingShare: WritableSignal<NasShare | null>;
  userModalOpen: WritableSignal<boolean>;
  onSaved: () => void;
}) {
  const busy = signal(false);
  const sId = signal("");
  const sName = signal("");
  const sPath = signal("/srv/media");
  const sComment = signal("");
  const sSmb = signal(true);
  const sSmbGuest = signal(false);
  const sSmbRo = signal(false);
  const sSmbTm = signal(false);
  const sSmbUsers = signal("");
  const sNfs = signal(false);
  const sNfsCidrs = signal("10.0.0.0/8, 192.168.0.0/16");
  const sNfsRo = signal(false);
  const sNfsSquash = signal(true);
  const sWebdav = signal(true);
  const sWebdavRo = signal(false);

  const uName = signal("");
  const uPass = signal("");

  effect(() => {
    if (props.shareModalOpen()) {
      const base = props.editingShare() ?? EMPTY_SHARE;
      sId.set(base.id);
      sName.set(base.name);
      sPath.set(base.path);
      sComment.set(base.comment);
      sSmb.set(base.smb_enabled);
      sSmbGuest.set(base.smb_guest_ok);
      sSmbRo.set(base.smb_read_only);
      sSmbTm.set(base.smb_time_machine);
      sSmbUsers.set(base.smb_valid_users.join(", "));
      sNfs.set(base.nfs_enabled);
      sNfsCidrs.set(base.nfs_allowed_cidrs.join(", "));
      sNfsRo.set(base.nfs_read_only);
      sNfsSquash.set(base.nfs_root_squash);
      sWebdav.set(base.webdav_enabled);
      sWebdavRo.set(base.webdav_read_only);
    }
  });

  async function submitShare(e: Event) {
    e.preventDefault();
    if (!sId().trim() || !sPath().trim()) {
      toast.error("Share ID and path are required");
      return;
    }
    busy.set(true);
    try {
      const res = await nasSharesApi.upsertShare({
        id: sId().trim(),
        name: sName().trim() || sId().trim(),
        path: sPath().trim(),
        comment: sComment().trim(),
        enabled: true,
        smb_enabled: sSmb(),
        smb_guest_ok: sSmbGuest(),
        smb_read_only: sSmbRo(),
        smb_time_machine: sSmbTm(),
        smb_valid_users: sSmbUsers()
          .split(/[,\s]+/)
          .map((x) => x.trim())
          .filter(Boolean),
        nfs_enabled: sNfs(),
        nfs_allowed_cidrs: sNfsCidrs()
          .split(/[,\s]+/)
          .map((x) => x.trim())
          .filter(Boolean),
        nfs_read_only: sNfsRo(),
        nfs_root_squash: sNfsSquash(),
        webdav_enabled: sWebdav(),
        webdav_read_only: sWebdavRo()
      });
      props.shareModalOpen.set(false);
      toast.success(res.message);
      props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save share");
    } finally {
      busy.set(false);
    }
  }

  async function submitSmbUser(e: Event) {
    e.preventDefault();
    if (!uName().trim() || uPass().length < 6) {
      toast.error("Username and password (min 6 chars) are required");
      return;
    }
    busy.set(true);
    try {
      const res = await nasSharesApi.upsertSmbUser(uName().trim(), uPass());
      props.userModalOpen.set(false);
      uName.set("");
      uPass.set("");
      toast.success(res.message);
      props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save SMB account");
    } finally {
      busy.set(false);
    }
  }

  return (
    <>
      <Modal open={props.shareModalOpen} onOpenChange={(v) => props.shareModalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitShare(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Configure NAS Share</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.shareModalOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Share ID (SMB / WebDAV slug)</label>
                <input
                  class="input mono"
                  placeholder="media"
                  value={sId}
                  onInput={(e: Event) => sId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Backing Host Path</label>
                <input
                  class="input mono"
                  placeholder="/srv/media"
                  value={sPath}
                  onInput={(e: Event) => sPath.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">Comment (optional)</label>
              <input
                class="input"
                value={sComment}
                onInput={(e: Event) => sComment.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="panel" style="padding: 10px 12px; display: flex; flex-direction: column; gap: 8px">
              <label class="row" style="gap: 6px; font-weight: 700; font-size: 13px">
                <input
                  type="checkbox"
                  checked={sSmb}
                  onChange={(e: Event) => sSmb.set((e.target as HTMLInputElement).checked)}
                />
                <span>SMB / Samba Share</span>
              </label>
              <Show when={sSmb}>
                {() => (
                  <>
                    <div class="row" style="gap: 14px; flex-wrap: wrap; font-size: 12px">
                      <label class="row" style="gap: 5px">
                        <input
                          type="checkbox"
                          checked={sSmbRo}
                          onChange={(e: Event) => sSmbRo.set((e.target as HTMLInputElement).checked)}
                        />
                        <span>Read-only</span>
                      </label>
                      <label class="row" style="gap: 5px">
                        <input
                          type="checkbox"
                          checked={sSmbGuest}
                          onChange={(e: Event) => sSmbGuest.set((e.target as HTMLInputElement).checked)}
                        />
                        <span>Guest OK</span>
                      </label>
                      <label class="row" style="gap: 5px">
                        <input
                          type="checkbox"
                          checked={sSmbTm}
                          onChange={(e: Event) => sSmbTm.set((e.target as HTMLInputElement).checked)}
                        />
                        <span>macOS Time Machine</span>
                      </label>
                    </div>
                    <input
                      class="input mono"
                      placeholder="Allowed SMB users (comma-separated, blank = any valid user)"
                      value={sSmbUsers}
                      onInput={(e: Event) => sSmbUsers.set((e.target as HTMLInputElement).value)}
                    />
                  </>
                )}
              </Show>
            </div>

            <div class="panel" style="padding: 10px 12px; display: flex; flex-direction: column; gap: 8px">
              <label class="row" style="gap: 6px; font-weight: 700; font-size: 13px">
                <input
                  type="checkbox"
                  checked={sNfs}
                  onChange={(e: Event) => sNfs.set((e.target as HTMLInputElement).checked)}
                />
                <span>NFS Export (/etc/exports.d/klyro.exports)</span>
              </label>
              <Show when={sNfs}>
                {() => (
                  <>
                    <input
                      class="input mono"
                      placeholder="Allowed CIDRs (e.g. 10.0.0.0/8, 192.168.1.0/24)"
                      value={sNfsCidrs}
                      onInput={(e: Event) => sNfsCidrs.set((e.target as HTMLInputElement).value)}
                    />
                    <div class="row" style="gap: 14px; font-size: 12px">
                      <label class="row" style="gap: 5px">
                        <input
                          type="checkbox"
                          checked={sNfsRo}
                          onChange={(e: Event) => sNfsRo.set((e.target as HTMLInputElement).checked)}
                        />
                        <span>Read-only</span>
                      </label>
                      <label class="row" style="gap: 5px">
                        <input
                          type="checkbox"
                          checked={sNfsSquash}
                          onChange={(e: Event) => sNfsSquash.set((e.target as HTMLInputElement).checked)}
                        />
                        <span>root_squash</span>
                      </label>
                    </div>
                  </>
                )}
              </Show>
            </div>

            <div class="panel" style="padding: 10px 12px; display: flex; flex-direction: column; gap: 6px">
              <div class="row" style="justify-content: space-between">
                <label class="row" style="gap: 6px; font-weight: 700; font-size: 13px">
                  <input
                    type="checkbox"
                    checked={sWebdav}
                    onChange={(e: Event) => sWebdav.set((e.target as HTMLInputElement).checked)}
                  />
                  <span>HTTPS WebDAV (/webdav/{() => sId() || "id"}/)</span>
                </label>
                <Show when={sWebdav}>
                  {() => (
                    <label class="row" style="gap: 5px; font-size: 12px">
                      <input
                        type="checkbox"
                        checked={sWebdavRo}
                        onChange={(e: Event) => sWebdavRo.set((e.target as HTMLInputElement).checked)}
                      />
                      <span>Read-only</span>
                    </label>
                  )}
                </Show>
              </div>
            </div>

            <div class="dialog-foot">
              <button
                type="button"
                class="btn"
                onClick={() => props.shareModalOpen.set(false)}
              >
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save &amp; Apply Share
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={props.userModalOpen} onOpenChange={(v) => props.userModalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void submitSmbUser(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Add / Update SMB User</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.userModalOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Username</label>
              <input
                class="input mono"
                value={uName}
                onInput={(e: Event) => uName.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">SMB Password (min 6 chars)</label>
              <input
                type="password"
                class="input mono"
                value={uPass}
                onInput={(e: Event) => uPass.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button
                type="button"
                class="btn"
                onClick={() => props.userModalOpen.set(false)}
              >
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save SMB Account
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}

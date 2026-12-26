import { For, Show, signal } from "@epoch32/visage";
import { useNavigate, useParams } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { Film, Lock, Play, Plus, Settings, Trash2, Tv, Users } from "lucide-react";
import {
  createParty,
  deleteLobby,
  formatBytes,
  listParties,
  type LobbySummary,
  type PartyGlobalConfig,
  partyInviteUrl,
  patchLobby,
  updatePartyConfig
} from "../api/party";
import { CopyChip } from "../components/CopyChip";
import { Modal } from "../components/Modal";
import { WatchPartyRoom } from "./party/WatchPartyRoom";

const GIB = 1024 * 1024 * 1024;

export function WatchPartyPage() {
  const navigate = useNavigate();
  const lobbies = signal<LobbySummary[]>([]);
  const config = signal<PartyGlobalConfig | null>(null);
  const loading = signal(true);

  const createOpen = signal(false);
  const settingsOpen = signal(false);
  const busy = signal(false);

  const newTitle = signal("Friday Movie Night");
  const newPin = signal("");
  const newAutoGib = signal("4");
  const newMaxGib = signal("50");
  const newStorageDir = signal("");
  const newAllowUploads = signal(false);
  const newKeepMedia = signal(false);

  const cfgAutoGib = signal("4");
  const cfgMaxGib = signal("50");
  const cfgStorageDir = signal("");
  const cfgKeepMedia = signal(false);

  async function refresh() {
    try {
      const res = await listParties();
      lobbies.set(res.lobbies);
      config.set(res.config);
      cfgAutoGib.set(String(Math.max(1, Math.round(res.config.default_auto_approve_bytes / GIB))));
      cfgMaxGib.set(String(Math.max(1, Math.round(res.config.default_max_file_bytes / GIB))));
      cfgStorageDir.set(res.config.default_storage_dir || "");
      cfgKeepMedia.set(res.config.default_keep_media);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load watch parties");
    } finally {
      loading.set(false);
    }
  }

  void refresh();

  function openCreate() {
    const c = config();
    newTitle.set("Friday Movie Night");
    newPin.set("");
    newAutoGib.set(String(Math.max(1, Math.round((c?.default_auto_approve_bytes || 4 * GIB) / GIB))));
    newMaxGib.set(String(Math.max(1, Math.round((c?.default_max_file_bytes || 50 * GIB) / GIB))));
    newStorageDir.set(c?.default_storage_dir || "");
    newAllowUploads.set(false);
    newKeepMedia.set(Boolean(c?.default_keep_media));
    createOpen.set(true);
  }

  async function handleCreate(e: Event) {
    e.preventDefault();
    if (!newTitle().trim()) {
      toast.error("Lobby title is required");
      return;
    }
    const autoB = Math.max(0.1, Number(newAutoGib()) || 4) * GIB;
    const maxB = Math.max(autoB, (Number(newMaxGib()) || 50) * GIB);
    busy.set(true);
    try {
      const res = await createParty({
        title: newTitle().trim(),
        pin: newPin().trim() || undefined,
        allow_member_uploads: newAllowUploads(),
        auto_approve_bytes: Math.round(autoB),
        max_file_bytes: Math.round(maxB),
        keep_media: newKeepMedia(),
        storage_dir: newStorageDir().trim() || undefined
      });
      createOpen.set(false);
      toast.success(`Created lobby '${res.lobby.title}'`);
      await refresh();
      navigate(`/watch-party/${encodeURIComponent(res.lobby.id)}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create lobby");
    } finally {
      busy.set(false);
    }
  }

  async function handleSaveDefaults(e: Event) {
    e.preventDefault();
    const autoB = Math.max(0.1, Number(cfgAutoGib()) || 4) * GIB;
    const maxB = Math.max(autoB, (Number(cfgMaxGib()) || 50) * GIB);
    busy.set(true);
    try {
      await updatePartyConfig({
        default_auto_approve_bytes: Math.round(autoB),
        default_max_file_bytes: Math.round(maxB),
        default_storage_dir: cfgStorageDir().trim() || null,
        default_keep_media: cfgKeepMedia()
      });
      settingsOpen.set(false);
      toast.success("Saved LAN Watch Party defaults");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save defaults");
    } finally {
      busy.set(false);
    }
  }

  return (
    <div class="party-page">
      <div class="page-header">
        <div>
          <h1 class="page-title">Watch Party</h1>
          <div class="page-sub">
            Watch movies together with friends. Just share an invite link — no account needed.
          </div>
        </div>
        <div class="row" style="gap: 8px; flex-wrap: wrap">
          <button type="button" class="btn" onClick={() => navigate("/wallboard")}>
            <Tv size={14} />
            <span>TV Wallboard</span>
          </button>
          <button type="button" class="btn" onClick={() => settingsOpen.set(true)}>
            <Settings size={14} />
            <span>Settings</span>
          </button>
          <button type="button" class="btn btn-primary" onClick={openCreate}>
            <Plus size={14} />
            <span>New Party</span>
          </button>
        </div>
      </div>

      <Show when={() => !loading()} fallback={<div class="panel">Loading parties…</div>}>
        {() => (
          <Show
            when={() => lobbies().length > 0}
            fallback={
              <div class="panel" style="align-items: flex-start; gap: 10px">
                <div class="panel-title">No active Watch Parties</div>
                <div class="panel-sub">
                  Start a party to get a private invite link you can send to friends.
                </div>
                <button type="button" class="btn btn-primary btn-sm" onClick={openCreate}>
                  <Plus size={13} />
                  <span>Start a Watch Party</span>
                </button>
              </div>
            }
          >
            {() => (
              <div class="grid-cards">
                <For<LobbySummary> each={lobbies} by={(l) => l.id}>
                  {(l) => (
                    <div class="panel" style="gap: 10px">
                      <div class="row" style="justify-content: space-between; gap: 8px">
                        <div class="row" style="gap: 8px">
                          <Film size={16} />
                          <span style="font-weight: 700">{l.title}</span>
                        </div>
                        <div class="row" style="gap: 6px">
                          <Show when={() => l.has_pin}>
                            {() => <span class="badge badge-muted">PIN</span>}
                          </Show>
                          <Show when={() => l.locked}>
                            {() => (
                              <span class="badge badge-warn">
                                <Lock size={11} /> Locked
                              </span>
                            )}
                          </Show>
                        </div>
                      </div>

                      <div class="row" style="gap: 12px; font-size: 12.5px; color: var(--text-secondary)">
                        <span class="row" style="gap: 4px">
                          <Users size={13} /> {l.participant_count} watching
                        </span>
                        <span>{l.media_count} movies</span>
                        <Show when={() => l.pending_approvals > 0}>
                          {() => (
                            <span class="badge badge-warn">
                              {l.pending_approvals} waiting
                            </span>
                          )}
                        </Show>
                      </div>

                      <div style="font-size: 12px; color: var(--text-dim)">
                        Approval over {formatBytes(l.auto_approve_bytes)} • Max{" "}
                        {formatBytes(l.max_file_bytes)}
                      </div>

                      <div class="row" style="gap: 8px; flex-wrap: wrap">
                        <button
                          type="button"
                          class="btn btn-sm btn-primary"
                          onClick={() => navigate(`/watch-party/${encodeURIComponent(l.id)}`)}
                        >
                          <Play size={12} />
                          <span>Open Room</span>
                        </button>
                        <CopyChip
                          value={() => partyInviteUrl(l.id, l.invite_secret)}
                          label="Copy Invite Link"
                        />
                        <button
                          type="button"
                          class="btn btn-sm"
                          onClick={() =>
                            void patchLobby(l.id, { locked: !l.locked }).then(refresh)
                          }
                        >
                          {l.locked ? "Unlock" : "Lock"}
                        </button>
                        <button
                          type="button"
                          class="btn btn-sm btn-danger"
                          onClick={() =>
                            void deleteLobby(l.id, !l.keep_media).then(() => {
                              toast.info(`Closed '${l.title}'`);
                              return refresh();
                            })
                          }
                        >
                          <Trash2 size={12} />
                        </button>
                      </div>
                    </div>
                  )}
                </For>
              </div>
            )}
          </Show>
        )}
      </Show>

      <Modal open={createOpen} onOpenChange={(v) => createOpen.set(v)}>
        {() => (
          <form
            onSubmit={(e: Event) => void handleCreate(e)}
            style="display: flex; flex-direction: column; gap: 12px"
          >
            <div class="panel-title">New Watch Party</div>
            <label class="field">
              <span>Party Name</span>
              <input
                class="input"
                value={newTitle}
                onInput={(e: Event) => newTitle.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Room PIN (optional)</span>
              <input
                class="input mono"
                placeholder="Leave blank for link-only"
                value={newPin}
                onInput={(e: Event) => newPin.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <div class="row" style="gap: 10px; flex-wrap: wrap">
              <label class="field" style="flex: 1; min-width: 150px">
                <span>Ask before files over (GB)</span>
                <input
                  type="number"
                  step="0.5"
                  min="0.1"
                  class="input mono"
                  value={newAutoGib}
                  onInput={(e: Event) => newAutoGib.set((e.target as HTMLInputElement).value)}
                />
              </label>
              <label class="field" style="flex: 1; min-width: 150px">
                <span>Max file size (GB)</span>
                <input
                  type="number"
                  step="1"
                  min="1"
                  class="input mono"
                  value={newMaxGib}
                  onInput={(e: Event) => newMaxGib.set((e.target as HTMLInputElement).value)}
                />
              </label>
            </div>
            <label class="field">
              <span>Movie storage folder (optional)</span>
              <input
                class="input mono"
                placeholder="Default folder"
                value={newStorageDir}
                onInput={(e: Event) => newStorageDir.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="row" style="gap: 8px; font-size: 13px">
              <input
                type="checkbox"
                checked={newAllowUploads}
                onChange={(e: Event) =>
                  newAllowUploads.set((e.target as HTMLInputElement).checked)
                }
              />
              <span>Let guests add movies</span>
            </label>
            <label class="row" style="gap: 8px; font-size: 13px">
              <input
                type="checkbox"
                checked={newKeepMedia}
                onChange={(e: Event) =>
                  newKeepMedia.set((e.target as HTMLInputElement).checked)
                }
              />
              <span>Keep movies after party ends</span>
            </label>
            <div class="row" style="justify-content: flex-end; gap: 8px; margin-top: 4px">
              <button type="button" class="btn" onClick={() => createOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Create Party
              </button>
            </div>
          </form>
        )}
      </Modal>

      <Modal open={settingsOpen} onOpenChange={(v) => settingsOpen.set(v)}>
        {() => (
          <form
            onSubmit={(e: Event) => void handleSaveDefaults(e)}
            style="display: flex; flex-direction: column; gap: 12px"
          >
            <div class="panel-title">Watch Party Settings</div>
            <label class="field">
              <span>Ask before files over (GB)</span>
              <input
                type="number"
                step="0.5"
                min="0.1"
                class="input mono"
                value={cfgAutoGib}
                onInput={(e: Event) => cfgAutoGib.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Max file size (GB)</span>
              <input
                type="number"
                step="1"
                min="1"
                class="input mono"
                value={cfgMaxGib}
                onInput={(e: Event) => cfgMaxGib.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="field">
              <span>Movie storage folder</span>
              <input
                class="input mono"
                placeholder="Default folder"
                value={cfgStorageDir}
                onInput={(e: Event) => cfgStorageDir.set((e.target as HTMLInputElement).value)}
              />
            </label>
            <label class="row" style="gap: 8px; font-size: 13px">
              <input
                type="checkbox"
                checked={cfgKeepMedia}
                onChange={(e: Event) =>
                  cfgKeepMedia.set((e.target as HTMLInputElement).checked)
                }
              />
              <span>Keep movies after party ends by default</span>
            </label>
            <div class="row" style="justify-content: flex-end; gap: 8px">
              <button type="button" class="btn" onClick={() => settingsOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

export function WatchPartyAdminRoomPage() {
  const params = useParams();
  const navigate = useNavigate();
  return (
    <WatchPartyRoom
      lobbyId={params().id || ""}
      mode="admin"
      onBack={() => navigate("/watch-party")}
    />
  );
}

import { computed, For, Show } from "@epoch32/visage";
import { Tabs } from "@epoch32/visage/ui";
import { Check, Film, Play, RefreshCw, Trash2, Upload, UserX, Users, X } from "lucide-react";
import {
  type ActiveUploadProgress,
  formatBytes,
  formatDuration,
  type LobbySnapshot,
  type ParticipantView,
  type PartyMediaItem,
  type PendingUploadRequest
} from "../../api/party";

export interface UploadUiState {
  phase: "idle" | "requesting" | "pending_approval" | "uploading";
  requestId: string;
  filename: string;
  totalBytes: number;
  loadedBytes: number;
  speedBps: number;
  note: string;
}

export function WatchPartySidebar(props: {
  snapshot: () => LobbySnapshot | null;
  myParticipantId: () => string;
  isAdmin: () => boolean;
  canUpload: () => boolean;
  wsState: () => string;
  uploadState: () => UploadUiState;
  onTriggerFilePick: () => void;
  onCancelUpload: () => void;
  onReconnectWs: () => void;
  onSendWs: (payload: Record<string, unknown>) => void;
}) {
  // Memoized booleans prevent Visage <Show> from tearing down child DOM at 60fps progress / 2s telemetry
  const showApprovals = computed(
    () => props.isAdmin() && (props.snapshot()?.pending_approvals.length ?? 0) > 0
  );
  const showUploadCard = computed(() => props.uploadState().phase !== "idle");
  const isUploadingStream = computed(() => props.uploadState().phase === "uploading");
  const isWsDisconnected = computed(() => props.wsState() === "disconnected");

  const mediaById = (id: string) => props.snapshot()?.media_queue.find((m) => m.id === id);
  const memberById = (id: string) => props.snapshot()?.participants.find((p) => p.id === id);
  const uploadById = (id: string) =>
    props.snapshot()?.active_uploads.find((u) => u.upload_id === id);

  const otherActiveUploads = computed(() => {
    const list = props.snapshot()?.active_uploads ?? [];
    if (props.uploadState().phase === "uploading") {
      return list.filter((u) => u.filename !== props.uploadState().filename);
    }
    return list;
  });

  return (
    <aside class="party-side-panel">
      <Show when={showApprovals}>
        {() => (
          <div style="display: flex; flex-direction: column; gap: 8px">
            <div class="nav-heading">Upload Requests</div>
            <For<PendingUploadRequest>
              each={() => props.snapshot()?.pending_approvals ?? []}
              by={(r) => r.request_id}
            >
              {(req) => (
                <div class="party-approval-card">
                  <div style="font-size: 13px; font-weight: 600">
                    {req.username} wants to add a movie
                  </div>
                  <div class="mono" style="font-size: 12px; word-break: break-all">
                    {req.filename} ({formatBytes(req.size_bytes)})
                  </div>
                  <div class="row" style="gap: 8px">
                    <button
                      type="button"
                      class="btn btn-sm btn-primary"
                      onClick={() =>
                        props.onSendWs({
                          op: "approve_upload",
                          request_id: req.request_id,
                          approve: true
                        })
                      }
                    >
                      <Check size={12} />
                      <span>Approve</span>
                    </button>
                    <button
                      type="button"
                      class="btn btn-sm btn-danger"
                      onClick={() =>
                        props.onSendWs({
                          op: "approve_upload",
                          request_id: req.request_id,
                          approve: false
                        })
                      }
                    >
                      <X size={12} />
                      <span>Deny</span>
                    </button>
                  </div>
                </div>
              )}
            </For>
          </div>
        )}
      </Show>

      <Tabs defaultValue="queue">
        {() => (
          <>
            <Tabs.List class="v-tabs-list" style="margin-bottom: 10px">
              <Tabs.Trigger value="queue" class="v-tab-trigger">
                <Film size={13} /> Movies ({() => props.snapshot()?.media_queue.length ?? 0})
              </Tabs.Trigger>
              <Tabs.Trigger value="members" class="v-tab-trigger">
                <Users size={13} /> People (
                {() => props.snapshot()?.participants.filter((p) => p.connected).length ?? 0})
              </Tabs.Trigger>
            </Tabs.List>

            <Tabs.Content value="queue">
              {() => (
                <div style="display: flex; flex-direction: column; gap: 10px">
                  <Show when={props.canUpload}>
                    {() => (
                      <div style="display: flex; flex-direction: column; gap: 8px">
                        <button
                          type="button"
                          class="btn btn-primary"
                          disabled={() => props.uploadState().phase !== "idle"}
                          onClick={props.onTriggerFilePick}
                        >
                          <Upload size={14} />
                          <span>
                            {() =>
                              props.uploadState().phase === "idle"
                                ? "Add Movie"
                                : props.uploadState().phase === "pending_approval"
                                  ? "Waiting for host…"
                                  : "Uploading…"
                            }
                          </span>
                        </button>
                        <div class="panel-sub" style="font-size: 12px">
                          {() =>
                            `Files over ${formatBytes(props.snapshot()?.auto_approve_bytes ?? 0)} need host okay (max ${formatBytes(props.snapshot()?.max_file_bytes ?? 0)})`
                          }
                        </div>
                      </div>
                    )}
                  </Show>

                  <Show when={showUploadCard}>
                    {() => (
                      <div class="party-queue-item">
                        <div class="row" style="justify-content: space-between; gap: 6px">
                          <span class="truncate" style="font-weight: 600; font-size: 12.5px">
                            {() => props.uploadState().filename}
                          </span>
                          <Show when={isUploadingStream}>
                            {() => (
                              <button
                                type="button"
                                class="btn btn-sm btn-ghost"
                                onClick={props.onCancelUpload}
                              >
                                Cancel
                              </button>
                            )}
                          </Show>
                        </div>
                        <div class="panel-sub" style="font-size: 12px">
                          {() => props.uploadState().note}
                        </div>
                        <Show when={isUploadingStream}>
                          {() => (
                            <>
                              <div class="party-progress-track">
                                <div
                                  class="party-progress-fill"
                                  style={() =>
                                    `width: ${Math.min(100, Math.round((props.uploadState().loadedBytes / Math.max(1, props.uploadState().totalBytes)) * 100))}%`
                                  }
                                />
                              </div>
                              <div class="mono" style="font-size: 11px; color: var(--text-dim)">
                                {() => {
                                  const u = props.uploadState();
                                  const rem = Math.max(0, u.totalBytes - u.loadedBytes);
                                  const speed = u.speedBps > 0 ? ` • ${formatBytes(u.speedBps)}/s` : "";
                                  const eta =
                                    u.speedBps > 0 && rem > 0
                                      ? ` • ETA ${formatDuration(rem / u.speedBps)}`
                                      : "";
                                  return `${formatBytes(u.loadedBytes)} / ${formatBytes(u.totalBytes)}${speed}${eta}`;
                                }}
                              </div>
                            </>
                          )}
                        </Show>
                      </div>
                    )}
                  </Show>

                  <For<ActiveUploadProgress>
                    each={otherActiveUploads}
                    by={(u) => u.upload_id}
                  >
                    {(up) => (
                      <div class="party-queue-item">
                        <div class="mono" style="font-size: 12px">
                          Uploading: {up.filename} ({up.username})
                        </div>
                        <div class="party-progress-track">
                          <div
                            class="party-progress-fill"
                            style={() => {
                              const live = uploadById(up.upload_id) ?? up;
                              return `width: ${Math.min(100, Math.round((live.received_bytes / Math.max(1, live.total_bytes)) * 100))}%`;
                            }}
                          />
                        </div>
                      </div>
                    )}
                  </For>

                  <For<PartyMediaItem>
                    each={() => props.snapshot()?.media_queue ?? []}
                    by={(m) => m.id}
                  >
                    {(item) => (
                      <div
                        class={() =>
                          props.snapshot()?.playback.media_id === item.id
                            ? "party-queue-item active"
                            : "party-queue-item"
                        }
                      >
                        <div class="row" style="justify-content: space-between; gap: 6px">
                          <span class="truncate" style="font-weight: 600; font-size: 13px">
                            {item.title}
                          </span>
                          <span class="badge badge-muted">
                            {() => {
                              const st = mediaById(item.id)?.status ?? item.status;
                              if (st === "ready") return "Ready";
                              if (st === "transcoding") return "Preparing…";
                              return "Checking…";
                            }}
                          </span>
                        </div>
                        <div class="mono" style="font-size: 11.5px; color: var(--text-secondary)">
                          {() => {
                            const live = mediaById(item.id) ?? item;
                            const dur = live.duration_secs > 0 ? `${formatDuration(live.duration_secs)} • ` : "";
                            return `${dur}${formatBytes(live.size_bytes)}`;
                          }}
                        </div>
                        <div class="panel-sub" style="font-size: 11.5px">
                          {() => {
                            const live = mediaById(item.id) ?? item;
                            return `Added by ${live.uploaded_by}`;
                          }}
                        </div>
                        <Show when={props.isAdmin}>
                          {() => (
                            <div class="row" style="gap: 6px; margin-top: 2px">
                              <button
                                type="button"
                                class="btn btn-sm"
                                disabled={() => props.snapshot()?.playback.media_id === item.id}
                                onClick={() =>
                                  props.onSendWs({ op: "select_media", media_id: item.id })
                                }
                              >
                                <Play size={12} />
                                <span>Watch This</span>
                              </button>
                              <button
                                type="button"
                                class="btn btn-sm btn-danger"
                                onClick={() =>
                                  props.onSendWs({ op: "remove_media", media_id: item.id })
                                }
                              >
                                <Trash2 size={12} />
                              </button>
                            </div>
                          )}
                        </Show>
                      </div>
                    )}
                  </For>
                </div>
              )}
            </Tabs.Content>

            <Tabs.Content value="members">
              {() => (
                <div style="display: flex; flex-direction: column; gap: 8px">
                  <Show when={props.isAdmin}>
                    {() => (
                      <label class="row" style="gap: 8px; font-size: 12.5px; padding-bottom: 4px">
                        <input
                          type="checkbox"
                          checked={() => Boolean(props.snapshot()?.allow_member_uploads)}
                          onChange={(e: Event) =>
                            props.onSendWs({
                              op: "set_allow_all_uploads",
                              allow: (e.target as HTMLInputElement).checked
                            })
                          }
                        />
                        <span>Anyone can add a movie</span>
                      </label>
                    )}
                  </Show>

                  <For<ParticipantView>
                    each={() => (props.snapshot()?.participants ?? []).filter((p) => !p.kicked)}
                    by={(p) => p.id}
                  >
                    {(p) => (
                      <div class="party-member-row">
                        <div style="min-width: 0">
                          <div class="row" style="gap: 6px">
                            <span
                              class={() =>
                                (memberById(p.id) ?? p).connected ? "dot dot-sage" : "dot dot-muted"
                              }
                            />
                            <span class="truncate" style="font-weight: 600">
                              {p.username}
                            </span>
                            {() => (p.is_admin ? <span class="badge badge-accent">Host</span> : null)}
                          </div>
                          <div style="font-size: 11.5px; color: var(--text-dim)">
                            {() => {
                              const live = memberById(p.id) ?? p;
                              if (!live.connected) return "Offline";
                              if (live.buffering) return "Loading…";
                              return live.rtt_ms > 150 ? "Slow connection" : "Online";
                            }}
                          </div>
                        </div>

                        {() =>
                          props.isAdmin() && !p.is_admin ? (
                            <div class="row" style="gap: 4px">
                              <button
                                type="button"
                                class={() =>
                                  (memberById(p.id) ?? p).can_upload
                                    ? "btn btn-sm btn-primary"
                                    : "btn btn-sm"
                                }
                                title="Let this person add a movie"
                                onClick={() => {
                                  const allow = !(memberById(p.id) ?? p).can_upload;
                                  props.onSendWs({
                                    op: "grant_upload",
                                    participant_id: p.id,
                                    allow,
                                    prompt: allow
                                  });
                                }}
                              >
                                <Upload size={12} />
                                <span>
                                  {() =>
                                    (memberById(p.id) ?? p).can_upload
                                      ? "Can Add"
                                      : "Ask to Add"
                                  }
                                </span>
                              </button>
                              <button
                                type="button"
                                class="btn btn-sm btn-danger"
                                title="Remove person"
                                onClick={() =>
                                  props.onSendWs({ op: "kick_participant", participant_id: p.id })
                                }
                              >
                                <UserX size={12} />
                              </button>
                            </div>
                          ) : null
                        }
                      </div>
                    )}
                  </For>

                  <Show when={isWsDisconnected}>
                    {() => (
                      <button type="button" class="btn btn-sm" onClick={props.onReconnectWs}>
                        <RefreshCw size={12} />
                        <span>Reconnect</span>
                      </button>
                    )}
                  </Show>
                </div>
              )}
            </Tabs.Content>
          </>
        )}
      </Tabs>
    </aside>
  );
}

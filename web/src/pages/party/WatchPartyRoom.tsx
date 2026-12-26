import { computed, onCleanup, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { ArrowLeft, Lock, Unlock, Upload, Wifi } from "lucide-react";
import {
  ClockSyncEstimator,
  fetchAdminLobby,
  fetchGuestLobbyInfo,
  formatBytes,
  type GuestLobbyInfo,
  joinGuestLobby,
  type LobbySessionClaims,
  type LobbySnapshot,
  partyInviteUrl,
  partyWsUrl,
  type ServerWsEvent,
  streamMovieUpload
} from "../../api/party";
import { CopyChip } from "../../components/CopyChip";
import { FullscreenPlayer } from "./FullscreenPlayer";
import { WatchPartyGuestGate } from "./WatchPartyGuestGate";
import { type UploadUiState, WatchPartySidebar } from "./WatchPartySidebar";

const IDLE_UPLOAD: UploadUiState = {
  phase: "idle",
  requestId: "",
  filename: "",
  totalBytes: 0,
  loadedBytes: 0,
  speedBps: 0,
  note: ""
};

export function WatchPartyRoom(props: {
  lobbyId: string;
  mode: "admin" | "guest";
  inviteSecret?: string;
  onBack?: () => void;
}) {
  const clock = new ClockSyncEstimator();

  const guestInfo = signal<GuestLobbyInfo | null>(null);
  const joinError = signal("");
  const loading = signal(true);
  const username = signal("");
  const pinInput = signal("");
  const joining = signal(false);

  const sessionToken = signal("");
  const me = signal<LobbySessionClaims | null>(null);
  const inviteSecret = signal(props.inviteSecret || "");
  const snapshot = signal<LobbySnapshot | null>(null);
  const wsState = signal<"connecting" | "connected" | "disconnected" | "closed">("disconnected");
  const invitedBanner = signal<string | null>(null);
  const uploadState = signal<UploadUiState>(IDLE_UPLOAD);

  let ws: WebSocket | null = null;
  let pingTimer: ReturnType<typeof setInterval> | null = null;
  let pingSeq = 0;
  const pingSentAt = new Map<number, number>();
  let pendingFile: File | null = null;
  let abortActiveUpload: (() => void) | null = null;
  let fileInputEl: HTMLInputElement | null = null;

  const isAdmin = computed(() => Boolean(me()?.is_admin));
  const isSessionReady = computed(() => Boolean(sessionToken() && me()));
  const showBackBtn = computed(() => props.mode === "admin" && Boolean(props.onBack));
  const hasInvitedBanner = computed(() => Boolean(invitedBanner()));
  const myParticipantId = computed(() => me()?.participant_id || "");
  const meParticipant = computed(() => {
    const id = me()?.participant_id;
    return snapshot()?.participants.find((p) => p.id === id) ?? null;
  });
  const canUpload = computed(
    () =>
      isAdmin() ||
      Boolean(snapshot()?.allow_member_uploads) ||
      Boolean(meParticipant()?.can_upload)
  );
  const shareUrl = computed(() =>
    inviteSecret() ? partyInviteUrl(props.lobbyId, inviteSecret()) : ""
  );
  const hasShareUrl = computed(() => isAdmin() && Boolean(shareUrl()));

  function cleanupWs() {
    if (pingTimer) {
      clearInterval(pingTimer);
      pingTimer = null;
    }
    if (ws) {
      ws.close();
      ws = null;
    }
  }

  function sendWs(payload: Record<string, unknown>) {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(payload));
    }
  }

  function sendPing() {
    if (!ws || ws.readyState !== WebSocket.OPEN) return;
    pingSeq += 1;
    pingSentAt.set(pingSeq, Date.now());
    sendWs({ op: "ping", client_tx_ms: Date.now(), seq: pingSeq });
  }

  async function startAuthorizedUpload(uploadUrl: string, uploadToken: string, file: File) {
    uploadState.set({
      phase: "uploading",
      requestId: "",
      filename: file.name,
      totalBytes: file.size,
      loadedBytes: 0,
      speedBps: 0,
      note: "Uploading movie…"
    });
    const { promise, abort } = streamMovieUpload(
      uploadUrl,
      uploadToken,
      file,
      (loaded, total, speedBps, statusNote) => {
        uploadState.update((u) => ({
          ...u,
          loadedBytes: loaded,
          totalBytes: total,
          speedBps,
          note: statusNote ?? "Uploading movie…"
        }));
      }
    );
    abortActiveUpload = abort;
    try {
      await promise;
      toast.success(`Uploaded ${file.name}`);
      uploadState.set(IDLE_UPLOAD);
      pendingFile = null;
    } catch (err: any) {
      toast.error(err?.message || "Upload failed");
      uploadState.set(IDLE_UPLOAD);
    } finally {
      abortActiveUpload = null;
    }
  }

  function connectWs(token: string) {
    cleanupWs();
    clock.reset();
    wsState.set("connecting");
    const socket = new WebSocket(partyWsUrl(props.lobbyId, token));
    ws = socket;

    socket.onopen = () => {
      wsState.set("connected");
      for (let i = 0; i < 5; i++) {
        setTimeout(() => sendPing(), i * 120);
      }
      pingTimer = setInterval(() => sendPing(), 4000);
    };

    socket.onmessage = (ev) => {
      let msg: ServerWsEvent;
      try {
        msg = JSON.parse(String(ev.data));
      } catch {
        return;
      }
      if (msg.op === "pong") {
        const clientRx = Date.now();
        const sent = pingSentAt.get(msg.seq) ?? msg.client_tx_ms;
        pingSentAt.delete(msg.seq);
        clock.addSample(sent, msg.server_rx_ms, msg.server_tx_ms, clientRx);
      } else if (msg.op === "state") {
        snapshot.set(msg.snapshot);
      } else if (msg.op === "upload_pending_approval") {
        uploadState.set({
          phase: "pending_approval",
          requestId: msg.request_id,
          filename: msg.filename,
          totalBytes: msg.size_bytes,
          loadedBytes: 0,
          speedBps: 0,
          note: `Over ${formatBytes(msg.threshold_bytes)} — waiting for host okay`
        });
      } else if (msg.op === "upload_authorized") {
        const f = pendingFile;
        if (f && msg.request_id === uploadState().requestId) {
          void startAuthorizedUpload(msg.upload_url, msg.upload_token, f);
        }
      } else if (msg.op === "upload_rejected") {
        toast.error(msg.reason);
        uploadState.set(IDLE_UPLOAD);
        pendingFile = null;
      } else if (msg.op === "upload_invited") {
        invitedBanner.set(`${msg.by} asked you to add a movie!`);
        toast.info(`${msg.by} let you add a movie`);
      } else if (msg.op === "error") {
        toast.error(msg.message);
      } else if (msg.op === "kicked" || msg.op === "closed") {
        wsState.set("closed");
        joinError.set(msg.reason);
        sessionToken.set("");
        localStorage.removeItem(`klyro_party_${props.lobbyId}`);
        cleanupWs();
      }
    };

    socket.onclose = () => {
      if (wsState() !== "closed") {
        wsState.set("disconnected");
      }
    };
  }

  async function initRoom() {
    loading.set(true);
    joinError.set("");
    try {
      if (props.mode === "admin") {
        const res = await fetchAdminLobby(props.lobbyId);
        snapshot.set(res.snapshot);
        sessionToken.set(res.session_token);
        me.set(res.me);
        inviteSecret.set(res.invite_secret);
        connectWs(res.session_token);
      } else {
        const info = await fetchGuestLobbyInfo(props.lobbyId, props.inviteSecret || "");
        guestInfo.set(info);
        const saved = localStorage.getItem(`klyro_party_${props.lobbyId}`);
        if (saved) {
          try {
            const parsed = JSON.parse(saved);
            if (parsed?.token && parsed?.me) {
              sessionToken.set(parsed.token);
              me.set(parsed.me);
              connectWs(parsed.token);
            }
          } catch {
            // ignore corrupt token
          }
        }
      }
    } catch (err: any) {
      joinError.set(err?.message || "Unable to access this Watch Party lobby");
    } finally {
      loading.set(false);
    }
  }

  void initRoom();
  onCleanup(() => {
    cleanupWs();
    if (abortActiveUpload) abortActiveUpload();
  });

  async function handleGuestJoin(e: Event) {
    e.preventDefault();
    if (!username().trim()) {
      toast.error("Please enter a username");
      return;
    }
    joining.set(true);
    try {
      const res = await joinGuestLobby(
        props.lobbyId,
        props.inviteSecret || "",
        username().trim(),
        pinInput().trim() || undefined
      );
      sessionToken.set(res.session_token);
      me.set(res.me);
      snapshot.set(res.snapshot);
      localStorage.setItem(
        `klyro_party_${props.lobbyId}`,
        JSON.stringify({ token: res.session_token, me: res.me })
      );
      connectWs(res.session_token);
    } catch (err: any) {
      toast.error(err?.message || "Failed to join lobby");
    } finally {
      joining.set(false);
    }
  }

  function onFilePicked(e: Event) {
    const file = (e.target as HTMLInputElement).files?.[0];
    if (fileInputEl) fileInputEl.value = "";
    if (!file) return;
    if (wsState() !== "connected") {
      toast.error("Still connecting — try again in a moment");
      return;
    }
    const requestId = `req-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`;
    pendingFile = file;
    uploadState.set({
      phase: "requesting",
      requestId,
      filename: file.name,
      totalBytes: file.size,
      loadedBytes: 0,
      speedBps: 0,
      note: "Checking file size…"
    });
    sendWs({
      op: "upload_request",
      request_id: requestId,
      filename: file.name,
      size_bytes: file.size,
      mime: file.type || "application/octet-stream"
    });
  }

  return (
    <Show
      when={isSessionReady}
      fallback={
        <WatchPartyGuestGate
          loading={loading}
          guestInfo={guestInfo}
          joinError={joinError}
          username={username}
          onUsernameInput={(v) => username.set(v)}
          pinInput={pinInput}
          onPinInput={(v) => pinInput.set(v)}
          joining={joining}
          onSubmit={(e) => void handleGuestJoin(e)}
        />
      }
    >
      {() => (
        <div class={props.mode === "guest" ? "party-room-shell" : "party-page"}>
          <input
            ref={(el: HTMLElement) => {
              fileInputEl = el as HTMLInputElement;
            }}
            type="file"
            accept="video/*,.mkv,.mp4,.webm,.mov"
            style="display: none"
            onChange={onFilePicked}
          />

          <div class="party-room-topbar">
            <div class="row" style="gap: 10px; flex-wrap: wrap">
              <Show when={showBackBtn}>
                {() => (
                  <button type="button" class="btn btn-sm" onClick={() => props.onBack?.()}>
                    <ArrowLeft size={13} />
                    <span>All Parties</span>
                  </button>
                )}
              </Show>
              <div class="row" style="gap: 8px">
                <span style="font-weight: 700; font-size: 16px">
                  {() => snapshot()?.title || "Watch Party"}
                </span>
                <span class={() => (isAdmin() ? "badge badge-accent" : "badge badge-muted")}>
                  {() => (isAdmin() ? `Host (${me()?.username})` : me()?.username)}
                </span>
              </div>
            </div>

            <div class="row" style="gap: 8px; flex-wrap: wrap">
              <span
                class={() =>
                  wsState() === "connected" ? "badge badge-ok" : "badge badge-warn"
                }
              >
                <Wifi size={12} />
                <span>
                  {() =>
                    wsState() === "connected"
                      ? "Connected"
                      : wsState() === "connecting"
                        ? "Connecting…"
                        : "Offline"
                  }
                </span>
              </span>
              <Show when={hasShareUrl}>
                {() => <CopyChip value={shareUrl} label="Copy Invite Link" />}
              </Show>
              <Show when={isAdmin}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-sm"
                    onClick={() =>
                      sendWs({ op: "set_locked", locked: !(snapshot()?.locked ?? false) })
                    }
                  >
                    {() => (snapshot()?.locked ? <Unlock size={13} /> : <Lock size={13} />)}
                    <span>{() => (snapshot()?.locked ? "Unlock" : "Lock")}</span>
                  </button>
                )}
              </Show>
            </div>
          </div>

          <Show when={hasInvitedBanner}>
            {() => (
              <div
                class="party-approval-card"
                style="flex-direction: row; justify-content: space-between; align-items: center"
              >
                <div class="row" style="gap: 8px">
                  <Upload size={15} />
                  <span>{invitedBanner}</span>
                </div>
                <div class="row" style="gap: 8px">
                  <button
                    type="button"
                    class="btn btn-sm btn-primary"
                    onClick={() => {
                      invitedBanner.set(null);
                      fileInputEl?.click();
                    }}
                  >
                    Choose Movie File
                  </button>
                  <button
                    type="button"
                    class="btn btn-sm btn-ghost"
                    onClick={() => invitedBanner.set(null)}
                  >
                    Dismiss
                  </button>
                </div>
              </div>
            )}
          </Show>

          <div class="party-room-grid">
            <FullscreenPlayer
              lobbyId={props.lobbyId}
              token={sessionToken()}
              isAdmin={isAdmin()}
              snapshot={snapshot}
              clock={clock}
              onSendCmd={sendWs}
            />

            <WatchPartySidebar
              snapshot={snapshot}
              myParticipantId={myParticipantId}
              isAdmin={isAdmin}
              canUpload={canUpload}
              wsState={wsState}
              uploadState={uploadState}
              onTriggerFilePick={() => fileInputEl?.click()}
              onCancelUpload={() => abortActiveUpload?.()}
              onReconnectWs={() => connectWs(sessionToken())}
              onSendWs={sendWs}
            />
          </div>
        </div>
      )}
    </Show>
  );
}

import { computed, effect, For, onCleanup, Show, signal } from "@epoch32/visage";
import { Film, Play, QrCode, Tv, Users } from "lucide-react";
import {
  ClockSyncEstimator,
  type LobbySnapshot,
  partyInviteUrl,
  partyWsUrl,
  type ServerWsEvent
} from "../../api/party";
import {
  openWallboardPartySession,
  type WallboardGameSummary,
  type WallboardPartySummary
} from "../../api/wallboard";
import { buildQrSvg } from "../../utils/qrSvg";
import { FullscreenPlayer } from "../party/FullscreenPlayer";

export function WallboardCinemaReceiver(props: {
  party: () => WallboardPartySummary | null;
  games: () => WallboardGameSummary[];
  showGames: () => boolean;
  autoTakeover: () => boolean;
  kioskKey?: string;
  onBackToHomelab: () => void;
}) {
  const sessionToken = signal("");
  const connectedLobbyId = signal("");
  const snapshot = signal<LobbySnapshot | null>(null);
  const wsReady = signal(false);
  const cinemaActive = signal(false);
  const statusMsg = signal("");

  const clock = new ClockSyncEstimator();
  let ws: WebSocket | null = null;
  let pingTimer: ReturnType<typeof setInterval> | null = null;
  let pingSeq = 0;
  const pingSent = new Map<number, number>();
  let joiningId = "";
  let prevAutoPlaying = false;
  let disposed = false;
  let wsRetryTimer: ReturnType<typeof setTimeout> | null = null;

  function disconnectPartyWs() {
    if (wsRetryTimer) {
      clearTimeout(wsRetryTimer);
      wsRetryTimer = null;
    }
    if (pingTimer) {
      clearInterval(pingTimer);
      pingTimer = null;
    }
    if (ws) {
      try {
        ws.close();
      } catch {
        // ignore
      }
      ws = null;
    }
    wsReady.set(false);
  }

  function sendPing() {
    if (!ws || ws.readyState !== WebSocket.OPEN) return;
    pingSeq += 1;
    pingSent.set(pingSeq, Date.now());
    ws.send(JSON.stringify({ op: "ping", client_tx_ms: Date.now(), seq: pingSeq }));
  }

  async function connectReceiver(lobbyId: string, force = false) {
    if (!lobbyId || disposed || joiningId === lobbyId || (!force && connectedLobbyId() === lobbyId)) {
      return;
    }
    joiningId = lobbyId;
    statusMsg.set("");
    try {
      const res = await openWallboardPartySession(lobbyId, props.kioskKey);
      disconnectPartyWs();
      connectedLobbyId.set(lobbyId);
      snapshot.set(res.snapshot);
      sessionToken.set(res.session_token);

      clock.reset();
      const sock = new WebSocket(partyWsUrl(lobbyId, res.session_token));
      ws = sock;
      sock.onopen = () => {
        wsReady.set(true);
        for (let i = 0; i < 4; i++) setTimeout(() => sendPing(), i * 120);
        pingTimer = setInterval(() => sendPing(), 4000);
      };
      sock.onmessage = (ev) => {
        let msg: ServerWsEvent;
        try {
          msg = JSON.parse(String(ev.data));
        } catch {
          return;
        }
        if (msg.op === "pong") {
          const rx = Date.now();
          const tx = pingSent.get(msg.seq) ?? msg.client_tx_ms;
          pingSent.delete(msg.seq);
          clock.addSample(tx, msg.server_rx_ms, msg.server_tx_ms, rx);
        } else if (msg.op === "state") {
          snapshot.set(msg.snapshot);
        } else if (msg.op === "closed") {
          disconnectPartyWs();
          connectedLobbyId.set("");
          sessionToken.set("");
          snapshot.set(null);
          cinemaActive.set(false);
        }
      };
      sock.onclose = () => {
        if (ws === sock) ws = null;
        wsReady.set(false);
        if (!disposed && props.party()?.id === lobbyId && !wsRetryTimer) {
          wsRetryTimer = setTimeout(() => {
            wsRetryTimer = null;
            if (!disposed && props.party()?.id === lobbyId && !ws) {
              void connectReceiver(lobbyId, true);
            }
          }, 2500);
        }
      };
    } catch (err: any) {
      statusMsg.set(err?.message || "Could not join Watch Party on this screen");
    } finally {
      joiningId = "";
    }
  }

  effect(() => {
    const p = props.party();
    if (!p) {
      disconnectPartyWs();
      connectedLobbyId.set("");
      sessionToken.set("");
      snapshot.set(null);
      cinemaActive.set(false);
      prevAutoPlaying = false;
      return;
    }
    if (p.id !== connectedLobbyId()) {
      prevAutoPlaying = false;
      void connectReceiver(p.id);
    }
    const nowPlaying = Boolean(p.is_playing && p.current_media_id);
    if (props.autoTakeover() && nowPlaying && !prevAutoPlaying) {
      cinemaActive.set(true);
    }
    prevAutoPlaying = nowPlaying;
  });

  onCleanup(() => {
    disposed = true;
    disconnectPartyWs();
  });

  const inviteUrl = computed(() => {
    const p = props.party();
    return p ? partyInviteUrl(p.id, p.invite_secret) : "";
  });

  const qr = computed(() => {
    const url = inviteUrl();
    return url ? buildQrSvg(url) : null;
  });

  const canPlayNow = computed(() => {
    const s = snapshot();
    const p = props.party();
    return Boolean(
      connectedLobbyId() &&
      sessionToken() &&
      (s?.playback.media_id || p?.current_media_id)
    );
  });
  const showCinema = computed(() => cinemaActive() && canPlayNow());
  const hasParty = computed(() => Boolean(props.party()));
  const hasQr = computed(() => Boolean(qr()));
  const partyHasPin = computed(() => Boolean(props.party()?.has_pin));
  const partyHasParticipants = computed(() => (props.party()?.participants.length ?? 0) > 0);
  const partyHasQueue = computed(() => (props.party()?.queue_titles.length ?? 0) > 0);
  const hasStatusMsg = computed(() => Boolean(statusMsg()));
  const showGamesTonight = computed(() => props.showGames() && props.games().length > 0);

  return (
    <Show
      when={showCinema}
      fallback={
        <div class="wallboard-cinema-wrap">
          <Show
            when={hasParty}
            fallback={
              <div class="wallboard-card" style="align-items: center; text-align: center; padding: 36px 20px">
                <Tv size={36} />
                <div style="font-size: 20px; font-weight: 700">No Watch Party Running Yet</div>
                <div class="wallboard-meta">
                  Start a Watch Party from Klyro on any device and this screen will show the QR code and video automatically.
                </div>
                <button type="button" class="btn" onClick={props.onBackToHomelab}>
                  Show Server Status
                </button>
              </div>
            }
          >
            {() => {
              const p = () => props.party()!;
              return (
                <div class="wallboard-party-hero">
                  <div class="wallboard-qr-box">
                    <Show
                      when={hasQr}
                      fallback={<QrCode size={140} />}
                    >
                      {() => (
                        <svg
                          viewBox={() => qr()?.viewBox || "0 0 21 21"}
                          shape-rendering="crispEdges"
                          aria-label="Scan to join Watch Party"
                        >
                          <path d={() => qr()?.path || ""} fill="#0b0f17" />
                        </svg>
                      )}
                    </Show>
                    <div style="font-weight: 700; font-size: 14px; text-align: center">
                      Scan with your phone to join
                    </div>
                    <Show when={partyHasPin}>
                      {() => <span class="badge badge-muted">PIN protected</span>}
                    </Show>
                  </div>

                  <div class="col" style="gap: 14px">
                    <div class="row" style="gap: 10px; flex-wrap: wrap">
                      <span class="badge badge-ok">Live Party</span>
                      <Show when={wsReady}>
                        {() => <span class="badge badge-muted">TV Ready</span>}
                      </Show>
                    </div>
                    <div style="font-size: clamp(24px, 3.2vw, 38px); font-weight: 700; line-height: 1.15">
                      {() => p().title}
                    </div>
                    <div class="row" style="gap: 16px; flex-wrap: wrap; color: var(--text-secondary)">
                      <span class="row" style="gap: 6px">
                        <Users size={16} />
                        <strong>{() => p().participant_count}</strong> in room
                      </span>
                      <span class="row" style="gap: 6px">
                        <Film size={16} />
                        <strong>{() => p().media_count}</strong> movies queued
                      </span>
                    </div>

                    <Show when={partyHasParticipants}>
                      {() => (
                        <div class="row" style="gap: 6px; flex-wrap: wrap">
                          <For<string> each={() => props.party()?.participants ?? []} by={(name) => name}>
                            {(name) => <span class="badge badge-muted">{name}</span>}
                          </For>
                        </div>
                      )}
                    </Show>

                    <Show when={partyHasQueue}>
                      {() => (
                        <div class="col" style="gap: 4px">
                          <div class="wallboard-meta" style="font-weight: 700">Up Next</div>
                          <div class="row" style="gap: 8px; flex-wrap: wrap">
                            <For<string> each={() => props.party()?.queue_titles ?? []} by={(t) => t}>
                              {(title) => <span class="badge badge-muted">{title}</span>}
                            </For>
                          </div>
                        </div>
                      )}
                    </Show>

                    <div class="row" style="gap: 10px; flex-wrap: wrap; margin-top: 4px">
                      <Show when={canPlayNow}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-primary"
                            onClick={() => cinemaActive.set(true)}
                          >
                            <Play size={15} />
                            <span>Watch on This Screen</span>
                          </button>
                        )}
                      </Show>
                      <button type="button" class="btn" onClick={props.onBackToHomelab}>
                        Show Server Status
                      </button>
                    </div>

                    <Show when={hasStatusMsg}>
                      {() => <div class="wallboard-meta">{() => statusMsg()}</div>}
                    </Show>
                  </div>
                </div>
              );
            }}
          </Show>

          <Show when={showGamesTonight}>
            {() => (
              <div class="wallboard-card">
                <div class="wallboard-card-title">
                  <span>Game Servers Tonight</span>
                  <span class="wallboard-meta">{() => props.games().length} configured</span>
                </div>
                <div class="grid-cards">
                  <For<WallboardGameSummary> each={props.games} by={(g) => g.id}>
                    {(g) => (
                      <div class="wallboard-game-row">
                        <Show when={() => Boolean(g.artwork_url)}>
                          {() => <img class="wallboard-game-art" src={g.artwork_url} alt={g.game_name} />}
                        </Show>
                        <div class="col" style="gap: 2px; min-width: 0; flex: 1">
                          <div class="truncate" style="font-weight: 700">{g.name}</div>
                          <div class="wallboard-meta truncate">
                            {g.game_name || "Game Server"}
                            {g.primary_port ? ` • Port ${g.primary_port}` : ""}
                          </div>
                        </div>
                        <span class={g.state === "running" ? "badge badge-ok" : "badge badge-muted"}>
                          {g.state === "running"
                            ? g.players !== null
                              ? `${g.players}${g.max_players ? `/${g.max_players}` : ""} online`
                              : "Online"
                            : g.state === "sleeping"
                              ? "Sleeping"
                              : "Off"}
                        </span>
                      </div>
                    )}
                  </For>
                </div>
              </div>
            )}
          </Show>
        </div>
      }
    >
      {() => (
        <div class="wallboard-cinema-wrap">
          <div class="wallboard-unmute-banner">
            <div class="row" style="gap: 8px; flex-wrap: wrap">
              <Tv size={16} />
              <span>
                Showing <strong>{() => props.party()?.title}</strong> on this screen. If your TV started muted, tap Volume / Unmute on the player below.
              </span>
            </div>
            <button type="button" class="btn btn-sm" onClick={() => cinemaActive.set(false)}>
              Show Join QR &amp; Queue
            </button>
          </div>
          <FullscreenPlayer
            lobbyId={connectedLobbyId() || props.party()?.id || ""}
            token={sessionToken()}
            isAdmin={false}
            snapshot={snapshot}
            clock={clock}
            autoFullscreen
            onSendCmd={(payload) => {
              if (ws && ws.readyState === WebSocket.OPEN) {
                ws.send(JSON.stringify(payload));
              }
            }}
          />
        </div>
      )}
    </Show>
  );
}

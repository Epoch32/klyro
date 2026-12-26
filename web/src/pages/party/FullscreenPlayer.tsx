import { computed, effect, For, onCleanup, Show, signal } from "@epoch32/visage";
import {
  analyzeDisplayFit,
  type ClockSyncEstimator,
  type FullscreenFitMode,
  type LobbySnapshot,
  type PartyMediaItem,
  partyMediaUrl,
  partySubtitleUrl,
  srtToVtt,
  type SubtitleTrack
} from "../../api/party";
import { PlayerControlsBar, type PlayerControlsController, PlayerTopHud } from "./PlayerControlsBar";

export function FullscreenPlayer(props: {
  lobbyId: string;
  token: string;
  isAdmin: boolean;
  snapshot: () => LobbySnapshot | null;
  clock: ClockSyncEstimator;
  onSendCmd: (payload: Record<string, unknown>) => void;
  autoFullscreen?: boolean;
}) {
  const fitMode = signal<FullscreenFitMode>("auto");
  const isFs = signal(false);
  const isPseudoFs = signal(Boolean(props.autoFullscreen));
  const isAnyFs = computed(() => isFs() || isPseudoFs());
  const hudVisible = signal(true);
  const muted = signal(false);
  const volume = signal(1.0);
  const localPos = signal(0);
  const localDuration = signal(0);
  const syncStatus = signal<"calibrating" | "idle" | "waiting" | "buffering" | "synced" | "nudging">(
    "calibrating"
  );
  const viewportTick = signal(0);
  const naturalRes = signal<{ w: number; h: number }>({ w: 0, h: 0 });
  const selectedSub = signal<string>("off");
  const localSubUrl = signal<string | null>(null);
  const localSubLabel = signal("");
  const draggingSeek = signal(false);
  const scrubPos = signal(0);
  const stableSubtitles = signal<SubtitleTrack[]>([]);
  const videoError = signal("");
  const hasVideoError = computed(() => Boolean(videoError()));

  let stageEl: HTMLDivElement | null = null;
  let videoEl: HTMLVideoElement | null = null;
  let idleTimer: ReturnType<typeof setTimeout> | null = null;
  let scheduledTimer: ReturnType<typeof setTimeout> | null = null;
  let didAutoFs = false;
  let lastSeq = -1;
  let lastMediaId = "";
  let lastSubKey = "";
  let lastWasClockSynced = false;
  let lastTelemetryMs = 0;

  const activeMedia = computed<PartyMediaItem | null>(() => {
    const snap = props.snapshot();
    if (!snap || !snap.playback.media_id) return null;
    return snap.media_queue.find((m) => m.id === snap.playback.media_id) ?? null;
  });

  // Memoized primitives keep Visage <Show> from tearing down <video> on every telemetry packet
  const hasMedia = computed(() => Boolean(activeMedia()));
  const mediaStatus = computed(() => activeMedia()?.status ?? "");
  const isMediaReady = computed(() => mediaStatus() === "ready");
  const isTranscoding = computed(() => mediaStatus() === "transcoding");
  const hasLocalSub = computed(() => Boolean(localSubUrl()));
  const adminFlag = computed(() => props.isAdmin);
  const isPaused = computed(() => Boolean(props.snapshot()?.playback.paused ?? true));
  const isFsMediaReady = computed(() => isAnyFs() && isMediaReady());
  const syncLabelText = () => {
    const st = syncStatus();
    if (st === "calibrating") return "Connecting…";
    if (st === "buffering") return "Loading…";
    if (st === "waiting") return "Starting together…";
    if (st === "idle") return "Paused";
    if (st === "nudging") return "Syncing…";
    return "In sync";
  };
  const barCtrl: PlayerControlsController = {
    visible: hudVisible,
    isAdmin: adminFlag,
    isPaused,
    mediaReady: isMediaReady,
    localPos,
    duration: () => localDuration() || activeMedia()?.duration_secs || 0,
    draggingSeek,
    scrubPos,
    muted,
    volume,
    fitMode,
    syncLabel: syncLabelText,
    selectedSub,
    subtitles: stableSubtitles,
    hasLocalSub,
    localSubLabel,
    onSeekDrag: (pos) => {
      draggingSeek.set(true);
      scrubPos.set(pos);
    },
    onSeekCommit: (pos) => {
      draggingSeek.set(false);
      if (!props.isAdmin) return;
      props.onSendCmd({ op: "seek", position_secs: pos });
    },
    onTogglePlay: () => {
      props.onSendCmd({ op: isPaused() ? "play" : "pause", position_secs: localPos() });
    },
    onToggleMute: () => {
      const next = !muted();
      muted.set(next);
      if (videoEl) videoEl.muted = next;
    },
    onVolumeChange: (v) => {
      volume.set(v);
      if (videoEl) {
        videoEl.volume = v;
        if (v > 0 && muted()) {
          muted.set(false);
          videoEl.muted = false;
        }
      }
    },
    onFitChange: (m) => fitMode.set(m),
    onResync: () => applyAuthoritativePlayback(true),
    onToggleFullscreen: () => void toggleFullscreen(),
    onSelectSub: applySubtitleSelection,
    onPickLocalSub: onLocalSubFile,
    onHudInteract: bumpHud
  };

  const mediaSrc = computed(() => {
    const m = activeMedia();
    if (!m || m.status !== "ready" || !props.lobbyId || !props.token) return "";
    return partyMediaUrl(props.lobbyId, m.id, props.token);
  });

  const mediaResKey = computed(() => {
    const m = activeMedia();
    const nat = naturalRes();
    const w = m?.resolution.display_width || m?.resolution.coded_width || nat.w;
    const h = m?.resolution.display_height || m?.resolution.coded_height || nat.h;
    const dar = m?.resolution.dar_ratio || (w > 0 && h > 0 ? w / h : 16 / 9);
    return `${w}:${h}:${dar.toFixed(4)}`;
  });

  const displayFit = computed(() => {
    void viewportTick();
    const [wRaw, hRaw, darRaw] = mediaResKey().split(":");
    return analyzeDisplayFit(Number(wRaw) || 0, Number(hRaw) || 0, Number(darRaw) || 16 / 9, fitMode());
  });

  function clearScheduledStart() {
    if (scheduledTimer) { clearTimeout(scheduledTimer); scheduledTimer = null; }
  }

  function expectedTimelinePos(snap: LobbySnapshot): number {
    if (!props.clock.synced()) {
      return Math.max(0, snap.playback.base_position_secs);
    }
    const pb = snap.playback;
    const serverNow = props.clock.serverNowMs();
    if (pb.paused || serverNow <= pb.target_start_server_ms) {
      return Math.max(0, pb.base_position_secs);
    }
    const raw = pb.base_position_secs + ((serverNow - pb.target_start_server_ms) / 1000) * pb.rate;
    const dur = localDuration() || activeMedia()?.duration_secs || 0;
    return dur > 0 ? Math.min(dur, Math.max(0, raw)) : Math.max(0, raw);
  }

  function safePlay(v: HTMLVideoElement) {
    v.play().catch(() => {
      v.muted = true;
      muted.set(true);
      void v.play().catch(() => {});
    });
  }

  function applyAuthoritativePlayback(forceSeek: boolean) {
    const snap = props.snapshot();
    const vid = videoEl;
    if (!snap || !vid || !snap.playback.media_id) return;
    const media = activeMedia();
    if (!media || media.status !== "ready") return;
    if (!props.clock.synced()) {
      syncStatus.set("calibrating");
      return;
    }
    if (vid.readyState < 1) {
      syncStatus.set("buffering");
      return;
    }

    const pb = snap.playback;
    clearScheduledStart();

    if (pb.paused) {
      vid.playbackRate = pb.rate;
      if (!vid.paused) vid.pause();
      const target = Math.max(0, pb.base_position_secs);
      if (forceSeek || Math.abs(vid.currentTime - target) > 0.25) {
        vid.currentTime = target;
      }
      syncStatus.set("idle");
      return;
    }

    const serverNow = props.clock.serverNowMs();
    const delayMs = pb.target_start_server_ms - serverNow;
    if (delayMs > 40 && delayMs <= 10_000) {
      syncStatus.set("waiting");
      if (!vid.paused) vid.pause();
      vid.currentTime = Math.max(0, pb.base_position_secs);
      vid.playbackRate = pb.rate;
      scheduledTimer = setTimeout(() => {
        const v = videoEl;
        if (!v) return;
        v.playbackRate = pb.rate;
        safePlay(v);
        syncStatus.set("synced");
      }, delayMs);
      return;
    }

    const target = expectedTimelinePos(snap);
    if (forceSeek || Math.abs(vid.currentTime - target) > 1.2) {
      vid.currentTime = target;
    }
    vid.playbackRate = pb.rate;
    if (vid.paused && vid.readyState >= 2) {
      safePlay(vid);
    }
    syncStatus.set("synced");
  }

  effect(() => {
    const snap = props.snapshot();
    const synced = props.clock.synced();
    if (!snap) return;

    const curMediaId = snap.playback.media_id || "";
    if (curMediaId !== lastMediaId) {
      lastMediaId = curMediaId;
      naturalRes.set({ w: 0, h: 0 });
      localDuration.set(0);
      localPos.set(0);
      videoError.set("");
      selectedSub.set("off");
    }

    const media = activeMedia();
    const nextSubs = media?.subtitles ?? [];
    const subKey = `${media?.id ?? ""}:${nextSubs.map((s) => `${s.index}:${s.vtt_file}`).join(",")}`;
    if (subKey !== lastSubKey) {
      lastSubKey = subKey;
      stableSubtitles.set(nextSubs);
    }

    const clockJustCalibrated = synced && !lastWasClockSynced;
    lastWasClockSynced = synced;

    if (snap.playback.seq !== lastSeq || clockJustCalibrated) {
      lastSeq = snap.playback.seq;
      applyAuthoritativePlayback(true);
    }
  });

  const syncTicker = setInterval(() => {
    const snap = props.snapshot();
    const vid = videoEl;
    if (!snap || !vid) return;

    localPos.set(vid.currentTime || 0);
    if (vid.duration && Number.isFinite(vid.duration)) {
      localDuration.set(vid.duration);
    }

    const pb = snap.playback;
    const ready = isMediaReady();
    if (!pb.media_id || !ready) return;

    if (!props.clock.synced()) {
      syncStatus.set("calibrating");
      return;
    }

    if (vid.readyState < 2) {
      if (!pb.paused) {
        syncStatus.set("buffering");
      }
    } else if (!pb.paused) {
      const serverNow = props.clock.serverNowMs();
      if (serverNow > pb.target_start_server_ms) {
        if (vid.paused) {
          void vid.play().catch(() => {});
        }
        const expected = expectedTimelinePos(snap);
        const skew = vid.currentTime - expected;
        const absSkew = Math.abs(skew);
        if (absSkew > 1.2) {
          vid.currentTime = expected;
          vid.playbackRate = pb.rate;
          syncStatus.set("synced");
        } else if (absSkew > 0.12) {
          vid.playbackRate = Math.max(0.92, Math.min(1.08, pb.rate * (skew > 0 ? 0.96 : 1.04)));
          syncStatus.set("nudging");
        } else {
          if (Math.abs(vid.playbackRate - pb.rate) > 0.005) {
            vid.playbackRate = pb.rate;
          }
          syncStatus.set("synced");
        }
      }
    }

    if (Date.now() - lastTelemetryMs >= 2000) {
      lastTelemetryMs = Date.now();
      props.onSendCmd({
        op: "client_telemetry",
        rtt_ms: props.clock.rttMs,
        clock_offset_ms: props.clock.offsetMs,
        position_secs: vid.currentTime || 0,
        buffering: !pb.paused && vid.readyState < 3,
        ready_state: vid.readyState
      });
    }
  }, 400);

  function bumpHud() {
    hudVisible.set(true);
    if (idleTimer) clearTimeout(idleTimer);
    if (isAnyFs()) {
      idleTimer = setTimeout(() => hudVisible.set(false), 2600);
    }
  }

  function toggleHudOnTap() {
    const next = !hudVisible();
    hudVisible.set(next);
    if (idleTimer) clearTimeout(idleTimer);
    if (next && isAnyFs()) {
      idleTimer = setTimeout(() => hudVisible.set(false), 2600);
    }
  }

  function onFsChange() {
    const active = document.fullscreenElement === stageEl;
    isFs.set(active);
    if (!active && isPseudoFs()) {
      isPseudoFs.set(false);
    }
    viewportTick.update((n) => n + 1);
    bumpHud();
  }

  function onResize() {
    viewportTick.update((n) => n + 1);
  }

  document.addEventListener("fullscreenchange", onFsChange);
  window.addEventListener("resize", onResize);

  onCleanup(() => {
    clearInterval(syncTicker);
    clearScheduledStart();
    if (idleTimer) clearTimeout(idleTimer);
    document.removeEventListener("fullscreenchange", onFsChange);
    window.removeEventListener("resize", onResize);
    const prevLocal = localSubUrl();
    if (prevLocal) URL.revokeObjectURL(prevLocal);
  });

  async function toggleFullscreen() {
    if (!stageEl) return;
    if (document.fullscreenElement === stageEl) {
      await document.exitFullscreen().catch(() => {});
      isPseudoFs.set(false);
      return;
    }
    if (isPseudoFs()) {
      isPseudoFs.set(false);
      viewportTick.update((n) => n + 1);
      bumpHud();
      return;
    }
    if (typeof stageEl.requestFullscreen === "function") {
      try {
        await stageEl.requestFullscreen({ navigationUI: "hide" });
        isPseudoFs.set(false);
        if ((screen.orientation as any)?.lock) await (screen.orientation as any).lock("landscape").catch(() => {});
        return;
      } catch {
        // Fall through to mobile/iOS edge-to-edge fullscreen overlay
      }
    }
    isPseudoFs.set(true);
    viewportTick.update((n) => n + 1);
    bumpHud();
  }

  function applySubtitleSelection(val: string) {
    selectedSub.set(val);
    if (!videoEl) return;
    const tracks = videoEl.textTracks;
    for (let i = 0; i < tracks.length; i++) {
      tracks[i].mode = val !== "off" && String(tracks[i].label || i) === val ? "showing" : "disabled";
    }
  }

  function onLocalSubFile(e: Event) {
    const f = (e.target as HTMLInputElement).files?.[0];
    if (!f) return;
    const reader = new FileReader();
    reader.onload = () => {
      const prev = localSubUrl();
      if (prev) URL.revokeObjectURL(prev);
      const raw = String(reader.result || "");
      const content = f.name.toLowerCase().endsWith(".srt") ? srtToVtt(raw) : raw;
      const url = URL.createObjectURL(new Blob([content], { type: "text/vtt" }));
      localSubUrl.set(url);
      localSubLabel.set(f.name);
      setTimeout(() => applySubtitleSelection(`local:${f.name}`), 80);
    };
    reader.readAsText(f);
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 10px">
      <div
        ref={(el: HTMLElement) => {
          stageEl = el as HTMLDivElement;
          if (props.autoFullscreen && !didAutoFs) {
            didAutoFs = true;
            if (typeof stageEl.requestFullscreen === "function") {
              stageEl
                .requestFullscreen({ navigationUI: "hide" })
                .then(() => isPseudoFs.set(false))
                .catch(() => isPseudoFs.set(true));
            }
          }
        }}
        class={() => {
          const base = isPseudoFs() ? "party-stage pseudo-fs" : "party-stage";
          return isAnyFs() && !hudVisible() ? `${base} idle-fs` : base;
        }}
        onMouseMove={bumpHud}
        onClick={toggleHudOnTap}
        onDblClick={() => void toggleFullscreen()}
      >
        <Show
          when={hasMedia}
          fallback={
            <div style="text-align: center; padding: 24px; color: var(--text-dim)">
              <div style="font-weight: 600; color: var(--text); margin-bottom: 4px">
                No movie loaded yet
              </div>
              <div style="font-size: 13px">
                The host can upload a file or invite a member to upload one.
              </div>
            </div>
          }
        >
          {() => (
            <Show
              when={isMediaReady}
              fallback={
                <div style="text-align: center; padding: 24px; max-width: 440px">
                  <div style="font-weight: 600; margin-bottom: 6px">
                    {() =>
                      isTranscoding()
                        ? "Preparing video so everyone can watch…"
                        : "Checking uploaded video…"
                    }
                  </div>
                  <div class="panel-sub" style="margin-bottom: 10px">
                    {() =>
                      isTranscoding()
                        ? "Making this movie browser-friendly — hang tight!"
                        : "Reading video size and subtitles…"
                    }
                  </div>
                  <div class="party-progress-track">
                    <div
                      class="party-progress-fill"
                      style={() => `width: ${activeMedia()?.prepare_pct ?? 10}%`}
                    />
                  </div>
                </div>
              }
            >
              {() => (
                <video
                  ref={(el: HTMLElement) => {
                    const v = el as HTMLVideoElement;
                    videoEl = v;
                    v.volume = volume();
                    v.muted = muted();
                  }}
                  src={mediaSrc}
                  playsinline
                  preload="auto"
                  style={() => displayFit().videoStyle}
                  onLoadedMetadata={() => {
                    videoError.set("");
                    if (videoEl) {
                      naturalRes.set({ w: videoEl.videoWidth, h: videoEl.videoHeight });
                      if (videoEl.duration && Number.isFinite(videoEl.duration)) {
                        localDuration.set(videoEl.duration);
                      }
                      applyAuthoritativePlayback(true);
                    }
                  }}
                  onCanPlay={() => {
                    videoError.set("");
                    if (syncStatus() === "buffering" || !isPaused()) {
                      applyAuthoritativePlayback(false);
                    }
                  }}
                  onError={() => {
                    videoError.set(
                      "Your browser couldn't play this video format."
                    );
                  }}
                >
                  <For<SubtitleTrack> each={stableSubtitles} by={(s) => s.index}>
                    {(sub) => (
                      <track
                        kind="subtitles"
                        label={`srv:${sub.index}`}
                        srclang={sub.language}
                        src={partySubtitleUrl(props.lobbyId, lastMediaId, sub.index, props.token)}
                      />
                    )}
                  </For>
                  <Show when={hasLocalSub}>
                    {() => (
                      <track
                        kind="subtitles"
                        label={() => `local:${localSubLabel()}`}
                        src={() => localSubUrl() || ""}
                      />
                    )}
                  </Show>
                </video>
              )}
            </Show>
          )}
        </Show>

        <Show when={isAnyFs}>
          {() => (
            <PlayerTopHud
              visible={hudVisible}
              mediaLabel={() => displayFit().mediaLabel}
              deviceLabel={() => displayFit().deviceLabel}
              syncLabel={syncLabelText}
              fitMode={fitMode}
              isAnyFs={isAnyFs}
              onFitChange={(m) => fitMode.set(m)}
              onResync={() => applyAuthoritativePlayback(true)}
              onToggleFullscreen={() => void toggleFullscreen()}
              onInteract={bumpHud}
              muted={muted}
              onUnmute={barCtrl.onToggleMute}
            />
          )}
        </Show>

        <Show when={hasVideoError}>
          {() => (
            <div style="position: absolute; inset: 0; display: flex; align-items: center; justify-content: center; padding: 24px; background: rgba(0,0,0,0.82); z-index: 3">
              <div style="text-align: center; max-width: 460px; color: var(--rose)">{videoError}</div>
            </div>
          )}
        </Show>

        <Show when={isFsMediaReady}>{() => <PlayerControlsBar ctrl={barCtrl} />}</Show>
      </div>

      <PlayerControlsBar inline ctrl={barCtrl} />

      <div class="panel-sub" style="font-size: 12px; word-break: break-word">
        {() => `${displayFit().note} (${displayFit().mediaLabel} on ${displayFit().deviceLabel} screen)`}
      </div>
    </div>
  );
}

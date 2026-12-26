import { For, Show } from "@epoch32/visage";
import { Maximize2, Minimize2, Pause, Play, RefreshCw, Volume2, VolumeX } from "lucide-react";
import { formatDuration, type FullscreenFitMode, type SubtitleTrack } from "../../api/party";

export function PlayerTopHud(props: {
  visible: () => boolean;
  mediaLabel: () => string;
  deviceLabel: () => string;
  syncLabel: () => string;
  fitMode: () => FullscreenFitMode;
  isAnyFs: () => boolean;
  onFitChange: (m: FullscreenFitMode) => void;
  onResync: () => void;
  onToggleFullscreen: () => void;
  onInteract: () => void;
  muted?: () => boolean;
  onUnmute?: () => void;
}) {
  return (
    <div
      class={() => (props.visible() ? "party-hud-top" : "party-hud-top party-hud-hidden")}
      onClick={(e: Event) => {
        e.stopPropagation();
        props.onInteract();
      }}
    >
      <div class="row" style="gap: 8px; flex-wrap: wrap">
        <span class="party-res-pills">
          <span class="badge badge-muted">{() => `Video ${props.mediaLabel()}`}</span>
          <span class="badge badge-muted">{() => `Screen ${props.deviceLabel()}`}</span>
        </span>
        <span class="badge badge-accent">{props.syncLabel}</span>
      </div>

      <div class="row" style="gap: 6px">
        <select
          class="input"
          style="width: auto; height: 30px; font-size: 12px; padding: 0 8px"
          title="Screen fit"
          value={props.fitMode}
          onChange={(e: Event) =>
            props.onFitChange((e.target as HTMLSelectElement).value as FullscreenFitMode)
          }
        >
          <option value="auto">Screen: Auto</option>
          <option value="contain">Show Whole Picture</option>
          <option value="cover">Fill Whole Screen</option>
          <option value="native">Original Size</option>
        </select>
        <Show when={() => Boolean(props.muted?.()) && Boolean(props.onUnmute)}>
          {() => (
            <button type="button" class="btn btn-sm btn-primary" onClick={() => props.onUnmute?.()}>
              <Volume2 size={13} />
              <span>Unmute</span>
            </button>
          )}
        </Show>
        <button
          type="button"
          class="btn btn-sm"
          title="Match everyone's playback time"
          onClick={props.onResync}
        >
          <RefreshCw size={13} />
          <span>Sync</span>
        </button>
        <button
          type="button"
          class="btn btn-sm btn-primary"
          onClick={props.onToggleFullscreen}
        >
          {() => (props.isAnyFs() ? <Minimize2 size={13} /> : <Maximize2 size={13} />)}
          <span>{() => (props.isAnyFs() ? "Exit" : "Fullscreen")}</span>
        </button>
      </div>
    </div>
  );
}

export interface PlayerControlsController {
  visible: () => boolean;
  isAdmin: () => boolean;
  isPaused: () => boolean;
  mediaReady: () => boolean;
  localPos: () => number;
  duration: () => number;
  draggingSeek: () => boolean;
  scrubPos: () => number;
  muted: () => boolean;
  volume: () => number;
  fitMode: () => FullscreenFitMode;
  syncLabel: () => string;
  selectedSub: () => string;
  subtitles: () => SubtitleTrack[];
  hasLocalSub: () => boolean;
  localSubLabel: () => string;
  onSeekDrag: (pos: number) => void;
  onSeekCommit: (pos: number) => void;
  onTogglePlay: () => void;
  onToggleMute: () => void;
  onVolumeChange: (v: number) => void;
  onFitChange: (m: FullscreenFitMode) => void;
  onResync: () => void;
  onToggleFullscreen: () => void;
  onSelectSub: (val: string) => void;
  onPickLocalSub: (e: Event) => void;
  onHudInteract: () => void;
}

export function PlayerControlsBar(props: { inline?: boolean; ctrl: PlayerControlsController }) {
  const c = props.ctrl;
  let subInputEl: HTMLInputElement | null = null;

  return (
    <div
      class={() =>
        props.inline
          ? "party-control-dock"
          : c.visible()
            ? "party-hud-bottom"
            : "party-hud-bottom party-hud-hidden"
      }
      onClick={(e: Event) => {
        if (!props.inline) {
          e.stopPropagation();
          c.onHudInteract();
        }
      }}
    >
      <Show when={c.mediaReady}>
        {() => (
          <input
            type="range"
            class="party-seek-range"
            min={0}
            max={() => Math.max(1, c.duration() || 1)}
            step={0.25}
            value={() => (c.draggingSeek() ? c.scrubPos() : c.localPos())}
            disabled={() => !c.isAdmin()}
            onInput={(e: Event) => c.onSeekDrag(Number((e.target as HTMLInputElement).value))}
            onChange={(e: Event) => c.onSeekCommit(Number((e.target as HTMLInputElement).value))}
          />
        )}
      </Show>

      <div class="party-dock-row">
        <div class="party-dock-group">
          <Show when={c.isAdmin}>
            {() => (
              <button
                type="button"
                class="btn btn-sm btn-primary"
                disabled={() => !c.mediaReady()}
                onClick={c.onTogglePlay}
              >
                {() => (c.isPaused() ? <Play size={14} /> : <Pause size={14} />)}
                <span>{() => (c.isPaused() ? "Play" : "Pause")}</span>
              </button>
            )}
          </Show>
          <span class="mono" style="font-size: 12px">
            {() => `${formatDuration(c.localPos())} / ${formatDuration(c.duration())}`}
          </span>
          <Show when={() => Boolean(props.inline)}>
            {() => <span class="badge badge-accent">{c.syncLabel}</span>}
          </Show>
        </div>

        <div class="party-dock-group">
          <button type="button" class="btn btn-sm btn-ghost" onClick={c.onToggleMute}>
            {() => (c.muted() ? <VolumeX size={14} /> : <Volume2 size={14} />)}
          </button>
          <span class="party-desktop-vol">
            <input
              type="range"
              min={0}
              max={1}
              step={0.05}
              value={c.volume}
              style="width: 78px; accent-color: var(--accent)"
              onInput={(e: Event) => c.onVolumeChange(Number((e.target as HTMLInputElement).value))}
            />
          </span>
          <select
            class="input mono"
            style="width: auto; height: 32px; font-size: 12px; padding: 0 8px"
            value={c.selectedSub}
            onChange={(e: Event) => c.onSelectSub((e.target as HTMLSelectElement).value)}
          >
            <option value="off">Subtitles: Off</option>
            <For<SubtitleTrack> each={c.subtitles} by={(s) => s.index}>
              {(sub) => <option value={`srv:${sub.index}`}>{sub.title || sub.language}</option>}
            </For>
            <Show when={c.hasLocalSub}>
              {() => (
                <option value={() => `local:${c.localSubLabel()}`}>
                  Local: {c.localSubLabel}
                </option>
              )}
            </Show>
          </select>
          <button type="button" class="btn btn-sm" onClick={() => subInputEl?.click()}>
            + Subtitles
          </button>
          <input
            ref={(el: HTMLElement) => {
              subInputEl = el as HTMLInputElement;
            }}
            type="file"
            accept=".vtt,.srt"
            style="display: none"
            onChange={c.onPickLocalSub}
          />
        </div>
      </div>

      <Show when={() => Boolean(props.inline)}>
        {() => (
          <div class="party-dock-row" style="border-top: 1px solid var(--border); padding-top: 8px">
            <div class="party-dock-group">
              <select
                class="input"
                style="width: auto; height: 32px; font-size: 12px; padding: 0 8px"
                title="Screen fit"
                value={c.fitMode}
                onChange={(e: Event) =>
                  c.onFitChange((e.target as HTMLSelectElement).value as FullscreenFitMode)
                }
              >
                <option value="auto">Screen: Auto</option>
                <option value="contain">Show Whole Picture</option>
                <option value="cover">Fill Whole Screen</option>
                <option value="native">Original Size</option>
              </select>
              <button
                type="button"
                class="btn btn-sm"
                title="Match everyone's playback time"
                onClick={c.onResync}
              >
                <RefreshCw size={13} />
                <span>Sync</span>
              </button>
            </div>

            <button
              type="button"
              class="btn btn-sm btn-primary"
              onClick={c.onToggleFullscreen}
            >
              <Maximize2 size={13} />
              <span>Fullscreen</span>
            </button>
          </div>
        )}
      </Show>
    </div>
  );
}

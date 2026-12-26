import { computed, Show } from "@epoch32/visage";
import { QrCode, RefreshCw } from "lucide-react";
import { wallboardDisplayUrl, type WallboardConfig, type WallboardMode } from "../../api/wallboard";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { buildQrSvg } from "../../utils/qrSvg";

export function WallboardSettingsModal(props: {
  open: () => boolean;
  onClose: () => void;
  config: () => WallboardConfig | null;
  cfgTitle: () => string;
  setCfgTitle: (v: string) => void;
  cfgMode: () => WallboardMode;
  setCfgMode: (v: WallboardMode) => void;
  cfgAutoTakeover: () => boolean;
  setCfgAutoTakeover: (v: boolean) => void;
  cfgShowGames: () => boolean;
  setCfgShowGames: (v: boolean) => void;
  cfgShowWorkloads: () => boolean;
  setCfgShowWorkloads: (v: boolean) => void;
  cfgShowPower: () => boolean;
  setCfgShowPower: (v: boolean) => void;
  busy: () => boolean;
  onSave: (e: Event) => void;
  onRotateKey: () => void;
}) {
  const tvUrl = computed(() => {
    const k = props.config()?.display_key;
    return k ? wallboardDisplayUrl(k) : "";
  });
  const qr = computed(() => {
    const url = tvUrl();
    return url ? buildQrSvg(url) : null;
  });

  return (
    <Modal open={props.open} onOpenChange={(v) => !v && props.onClose()}>
      {() => (
        <form class="col" style="gap: 12px" onSubmit={props.onSave}>
          <div class="v-dialog-title">TV Wallboard Link &amp; Settings</div>
        <Show when={() => Boolean(tvUrl())}>
          {() => (
            <div class="col" style="gap: 8px">
              <label class="field-label">TV / Monitor Display Link (no sign-in needed)</label>
              <div class="row" style="gap: 12px; align-items: center; flex-wrap: wrap">
                <Show when={() => Boolean(qr())} fallback={<QrCode size={48} />}>
                  {() => (
                    <div
                      style="background: #fff; padding: 6px; border-radius: 8px; width: 88px; height: 88px; flex-shrink: 0"
                    >
                      <svg viewBox={qr()!.viewBox} shape-rendering="crispEdges" style="width: 100%; height: 100%; display: block">
                        <path d={qr()!.path} fill="#0b0f17" />
                      </svg>
                    </div>
                  )}
                </Show>
                <div class="col" style="gap: 6px; flex: 1; min-width: 180px">
                  <div class="row" style="gap: 8px; flex-wrap: wrap">
                    <CopyChip value={tvUrl()} label="Copy TV Link" />
                    <button
                      type="button"
                      class="btn btn-sm"
                      disabled={props.busy}
                      onClick={props.onRotateKey}
                    >
                      <RefreshCw size={13} />
                      <span>New Link</span>
                    </button>
                  </div>
                  <div class="panel-sub">
                    Open or scan on a spare monitor, tablet, or living room TV browser.
                  </div>
                </div>
              </div>
            </div>
          )}
        </Show>

        <div>
          <label class="field-label">Screen Title</label>
          <input
            class="input"
            value={() => props.cfgTitle()}
            onInput={(e: Event) => props.setCfgTitle((e.target as HTMLInputElement).value)}
          />
        </div>

        <div>
          <label class="field-label">Default Mode</label>
          <select
            class="input"
            value={() => props.cfgMode()}
            onChange={(e: Event) =>
              props.setCfgMode((e.target as HTMLSelectElement).value as WallboardMode)
            }
          >
            <option value="auto">Auto (Server Status normally, Party TV when active)</option>
            <option value="homelab">Server Status only</option>
            <option value="party">Party TV Receiver only</option>
          </select>
        </div>

        <label class="row" style="gap: 8px">
          <input
            type="checkbox"
            checked={props.cfgAutoTakeover}
            onChange={(e: Event) =>
              props.setCfgAutoTakeover((e.target as HTMLInputElement).checked)
            }
          />
          <span>Play Watch Party movies automatically on this screen when Play is pressed</span>
        </label>

        <label class="row" style="gap: 8px">
          <input
            type="checkbox"
            checked={props.cfgShowGames}
            onChange={(e: Event) =>
              props.setCfgShowGames((e.target as HTMLInputElement).checked)
            }
          />
          <span>Show game servers and player counts</span>
        </label>

        <label class="row" style="gap: 8px">
          <input
            type="checkbox"
            checked={props.cfgShowWorkloads}
            onChange={(e: Event) =>
              props.setCfgShowWorkloads((e.target as HTMLInputElement).checked)
            }
          />
          <span>Show running apps, VMs, and drives</span>
        </label>

        <label class="row" style="gap: 8px">
          <input
            type="checkbox"
            checked={props.cfgShowPower}
            onChange={(e: Event) =>
              props.setCfgShowPower((e.target as HTMLInputElement).checked)
            }
          />
          <span>Show power usage and battery backup</span>
        </label>

        <div class="row" style="justify-content: flex-end; gap: 8px">
          <button type="button" class="btn" onClick={props.onClose}>
            Cancel
          </button>
          <button type="submit" class="btn btn-primary" disabled={props.busy}>
            Save
          </button>
        </div>
      </form>
      )}
    </Modal>
  );
}

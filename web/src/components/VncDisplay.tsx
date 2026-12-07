import { onCleanup, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Maximize2, Minimize2, RefreshCw } from "lucide-react";
import { RfbClient, type RfbState } from "../utils/rfbClient";
import {
  domKeyToX11Keysym,
  KEYSYM_ESCAPE,
  KEYSYM_F12,
  KEYSYM_F2
} from "../utils/rfbKeys";

export interface DisplayInfoResponse {
  available: boolean;
  running: boolean;
  vmm: string;
  mode: "qemu_unix" | "guest_tcp" | "unavailable";
  target: string;
  guest_ip: string;
  default_port: number;
  hint: string;
}

export function VncDisplay(props: { workloadId: string }) {
  const info = signal<DisplayInfoResponse | null>(null);
  const state = signal<RfbState>("disconnected");
  const errMsg = signal("");
  const resolution = signal("");
  const fitScale = signal(true);
  const fullscreen = signal(false);
  const guestPort = signal("5900");

  let canvasEl: HTMLCanvasElement | null = null;
  let stageEl: HTMLDivElement | null = null;
  let client: RfbClient | null = null;
  let buttonMask = 0;

  function teardown() {
    if (client) {
      client.disconnect();
      client = null;
    }
    buttonMask = 0;
  }

  async function probeAndConnect(autoConnect = true) {
    teardown();
    errMsg.set("");
    try {
      const p = Number(guestPort()) || 5900;
      const res = await fetch(
        `/v1/workloads/${encodeURIComponent(props.workloadId)}/display/info?port=${p}`,
        { credentials: "include" }
      );
      if (!res.ok) {
        const body = await res.json().catch(() => ({}));
        throw new Error(body?.error || `HTTP ${res.status}`);
      }
      const data = (await res.json()) as DisplayInfoResponse;
      info.set(data);
      if (autoConnect && data.available) {
        connectNow();
      } else {
        state.set("disconnected");
      }
    } catch (err: any) {
      state.set("error");
      errMsg.set(err?.message || "Failed to query VM display");
    }
  }

  function connectNow() {
    teardown();
    if (!canvasEl) return;
    errMsg.set("");
    const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
    const p = Number(guestPort()) || 5900;
    const wsUrl = `${proto}//${window.location.host}/v1/workloads/${encodeURIComponent(
      props.workloadId
    )}/display/ws?port=${p}`;

    client = new RfbClient(wsUrl, canvasEl, {
      onState: (next, detail) => {
        state.set(next);
        if (detail) errMsg.set(detail);
      },
      onResize: (w, h) => {
        resolution.set(`${w}×${h}`);
      }
    });
  }

  function canvasCoords(e: MouseEvent): [number, number] {
    if (!canvasEl || !client) return [0, 0];
    const rect = canvasEl.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return [0, 0];
    const sx = ((e.clientX - rect.left) / rect.width) * client.width;
    const sy = ((e.clientY - rect.top) / rect.height) * client.height;
    return [sx, sy];
  }

  function buttonBit(btn: number): number {
    if (btn === 0) return 1;
    if (btn === 1) return 2;
    if (btn === 2) return 4;
    return 0;
  }

  function onMouseMove(e: MouseEvent) {
    if (!client) return;
    const [x, y] = canvasCoords(e);
    client.sendPointer(x, y, buttonMask);
  }

  function onMouseDown(e: MouseEvent) {
    if (!client) return;
    e.preventDefault();
    canvasEl?.focus();
    buttonMask |= buttonBit(e.button);
    const [x, y] = canvasCoords(e);
    client.sendPointer(x, y, buttonMask);
  }

  function onMouseUp(e: MouseEvent) {
    if (!client) return;
    e.preventDefault();
    buttonMask &= ~buttonBit(e.button);
    const [x, y] = canvasCoords(e);
    client.sendPointer(x, y, buttonMask);
  }

  function onWheel(e: WheelEvent) {
    if (!client) return;
    e.preventDefault();
    const [x, y] = canvasCoords(e);
    const bit = e.deltaY < 0 ? 8 : 16;
    client.sendPointer(x, y, buttonMask | bit);
    client.sendPointer(x, y, buttonMask);
  }

  function onKeyDown(e: KeyboardEvent) {
    if (!client || state() !== "connected") return;
    const sym = domKeyToX11Keysym(e);
    if (sym === null) return;
    e.preventDefault();
    client.sendKey(sym, true);
  }

  function onKeyUp(e: KeyboardEvent) {
    if (!client || state() !== "connected") return;
    const sym = domKeyToX11Keysym(e);
    if (sym === null) return;
    e.preventDefault();
    client.sendKey(sym, false);
  }

  function onFullscreenChange() {
    fullscreen.set(Boolean(document.fullscreenElement));
  }
  document.addEventListener("fullscreenchange", onFullscreenChange);

  function toggleFullscreen() {
    if (!stageEl) return;
    if (!document.fullscreenElement) {
      void stageEl.requestFullscreen().then(() => fullscreen.set(true)).catch(() => {
        toast.error("Fullscreen blocked by browser");
      });
    } else {
      void document.exitFullscreen().then(() => fullscreen.set(false));
    }
  }

  onCleanup(() => {
    document.removeEventListener("fullscreenchange", onFullscreenChange);
    teardown();
  });
  void probeAndConnect(true);

  return (
    <section class="panel" style="display: flex; flex-direction: column; gap: 12px">
      <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
        <div>
          <div class="row" style="gap: 8px; flex-wrap: wrap">
            <span class="panel-title">Graphical Display (VNC)</span>
            <span
              class={() =>
                state() === "connected"
                  ? "badge badge-ok"
                  : state() === "connecting"
                    ? "badge badge-warn"
                    : "badge"
              }
            >
              {() =>
                state() === "connected"
                  ? `Connected${resolution() ? ` · ${resolution()}` : ""}`
                  : state() === "connecting"
                    ? "Connecting…"
                    : state() === "error"
                      ? "Error"
                      : "Disconnected"
              }
            </span>
            <Show when={() => Boolean(info()?.target)}>
              {() => <span class="badge mono">{() => info()?.target}</span>}
            </Show>
          </div>
          <div class="panel-sub" style="margin-top: 2px">
            {() => info()?.hint || "Probing VM framebuffer…"}
          </div>
        </div>

        <div class="row" style="gap: 6px; flex-wrap: wrap">
          <Show when={() => info()?.mode === "guest_tcp" || info()?.vmm === "cloud_hypervisor"}>
            {() => (
              <input
                class="input mono"
                style="width: 78px; height: 28px; font-size: 12px"
                title="Guest VNC TCP port"
                value={guestPort}
                onInput={(e: Event) =>
                  guestPort.set((e.target as HTMLInputElement).value)
                }
              />
            )}
          </Show>
          <Show when={() => state() === "connected"}>
            {() => (
              <>
                <button
                  type="button"
                  class="btn btn-sm mono"
                  onClick={() => client?.tapKey(KEYSYM_ESCAPE)}
                >
                  Esc
                </button>
                <button
                  type="button"
                  class="btn btn-sm mono"
                  onClick={() => client?.tapKey(KEYSYM_F2)}
                >
                  F2
                </button>
                <button
                  type="button"
                  class="btn btn-sm mono"
                  onClick={() => client?.tapKey(KEYSYM_F12)}
                >
                  F12
                </button>
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => client?.sendCtrlAltDel()}
                >
                  Ctrl+Alt+Del
                </button>
                <button
                  type="button"
                  class="btn btn-sm"
                  onClick={() => fitScale.update((v) => !v)}
                >
                  {() => (fitScale() ? "1:1" : "Fit")}
                </button>
                <button type="button" class="btn btn-sm" onClick={toggleFullscreen}>
                  {() => (fullscreen() ? <Minimize2 size={13} /> : <Maximize2 size={13} />)}
                </button>
              </>
            )}
          </Show>
          <button
            type="button"
            class="btn btn-primary btn-sm"
            onClick={() => void probeAndConnect(true)}
          >
            <RefreshCw size={12} />
            <span>{() => (state() === "connected" ? "Reconnect" : "Connect")}</span>
          </button>
        </div>
      </div>

      <Show when={() => Boolean(errMsg())}>
        {() => (
          <div class="alert alert-err mono" style="font-size: 12px">
            {errMsg}
          </div>
        )}
      </Show>

      <div
        ref={(el: HTMLDivElement) => {
          stageEl = el;
        }}
        style="position: relative; background: #090b10; border: 1px solid var(--border); border-radius: 10px; min-height: 460px; display: flex; align-items: center; justify-content: center; overflow: auto"
      >
        <canvas
          ref={(el: HTMLCanvasElement) => {
            canvasEl = el;
            if (info()?.available && !client) {
              connectNow();
            }
          }}
          tabIndex={0}
          style={() =>
            fitScale()
              ? "max-width: 100%; max-height: 75vh; width: auto; height: auto; outline: none; cursor: crosshair; display: block"
              : "outline: none; cursor: crosshair; display: block"
          }
          onMouseMove={onMouseMove}
          onMouseDown={onMouseDown}
          onMouseUp={onMouseUp}
          onWheel={onWheel}
          onContextMenu={(e: Event) => e.preventDefault()}
          onKeyDown={onKeyDown}
          onKeyUp={onKeyUp}
        />
        <Show when={() => state() !== "connected"}>
          {() => (
            <div
              style="position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 10px; padding: 24px; text-align: center; background: rgba(9, 11, 16, 0.82)"
            >
              <div style="font-weight: 600; color: var(--fg)">
                {() =>
                  state() === "connecting"
                    ? "Connecting to VM display…"
                    : info()?.running
                      ? "Display not connected"
                      : "VM is stopped"
                }
              </div>
              <div style="font-size: 13px; color: var(--fg-muted); max-width: 520px">
                {() => info()?.hint || "Click Connect once the VM is running."}
              </div>
            </div>
          )}
        </Show>
      </div>
    </section>
  );
}

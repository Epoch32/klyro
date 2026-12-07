import "@xterm/xterm/css/xterm.css";
import { onCleanup, Show, signal } from "@epoch32/visage";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal as XTerm } from "@xterm/xterm";
import { RotateCw, Square, Terminal as TerminalIcon, Trash2 } from "lucide-react";
import { api, type ConsoleSessionInfo } from "../api";

interface WebTerminalProps {
  target?: string; // "host" | "workload:<id>"
  title?: string | (() => string);
  height?: string;
}

const KLYRO_XTERM_THEME = {
  background: "#000000",
  foreground: "#ededf0",
  cursor: "#b4a7e8",
  cursorAccent: "#000000",
  selectionBackground: "rgba(180, 167, 232, 0.28)",
  black: "#111114",
  red: "#e0a0ae",
  green: "#9ed1b2",
  yellow: "#e8c49e",
  blue: "#9ab8e8",
  magenta: "#b4a7e8",
  cyan: "#96d1d8",
  white: "#ededf0",
  brightBlack: "#5d5d66",
  brightRed: "#ebb4c0",
  brightGreen: "#b5e0c6",
  brightYellow: "#f2d6b8",
  brightBlue: "#b4cdf2",
  brightMagenta: "#cbc0f2",
  brightCyan: "#b0e0e6",
  brightWhite: "#ffffff"
};

export function WebTerminal(props: WebTerminalProps) {
  const target = props.target ?? "host";
  const session = signal<ConsoleSessionInfo | null>(null);
  const state = signal<"idle" | "connecting" | "connected" | "exited" | "error">("idle");

  let ws: WebSocket | null = null;
  let keepaliveTimer: ReturnType<typeof setInterval> | null = null;
  let connectTimer: ReturnType<typeof setTimeout> | null = null;
  let term: XTerm | null = null;
  let fitAddon: FitAddon | null = null;
  let resizeObs: ResizeObserver | null = null;
  let mountRaf: number | null = null;
  let disposed = false;
  let initialized = false;
  let attemptSeq = 0;

  function disconnectTransport() {
    if (connectTimer !== null) {
      clearTimeout(connectTimer);
      connectTimer = null;
    }
    if (keepaliveTimer !== null) {
      clearInterval(keepaliveTimer);
      keepaliveTimer = null;
    }
    if (ws) {
      ws.onopen = null;
      ws.onmessage = null;
      ws.onclose = null;
      ws.onerror = null;
      ws.close();
      ws = null;
    }
  }

  function sendRaw(data: string) {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(data);
    }
  }

  function syncSize() {
    if (!fitAddon || !term) return;
    try {
      fitAddon.fit();
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(`\x00RESIZE:${term.cols},${term.rows}`);
      }
    } catch {
      // ignore layout race
    }
  }

  function ensureTermMounted(el: HTMLDivElement) {
    if (initialized) return;
    initialized = true;

    const tryOpen = () => {
      if (disposed) return;
      if (!el.isConnected || el.clientWidth === 0 || el.clientHeight === 0) {
        mountRaf = requestAnimationFrame(tryOpen);
        return;
      }
      mountRaf = null;

      const xterm = new XTerm({
        cursorBlink: true,
        cursorStyle: "block",
        fontFamily: '"JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace',
        fontSize: 13,
        lineHeight: 1.35,
        scrollback: 5000,
        convertEol: false,
        minimumContrastRatio: 4.5,
        theme: KLYRO_XTERM_THEME
      });
      const fit = new FitAddon();
      xterm.loadAddon(fit);
      xterm.open(el);
      term = xterm;
      fitAddon = fit;

      xterm.onData((data) => {
        sendRaw(data);
      });

      if (typeof ResizeObserver !== "undefined") {
        resizeObs = new ResizeObserver(() => {
          if (el.clientWidth > 0 && el.clientHeight > 0) {
            syncSize();
            xterm.refresh(0, Math.max(0, xterm.rows - 1));
          }
        });
        resizeObs.observe(el);
      }

      fit.fit();
      void startSession();
    };

    mountRaf = requestAnimationFrame(tryOpen);
  }

  async function startSession() {
    if (disposed) return;
    const myAttempt = ++attemptSeq;
    disconnectTransport();
    const prev = session();
    if (prev) {
      api.closeConsoleSession(prev.id).catch(() => {});
      session.set(null);
    }
    state.set("connecting");
    term?.reset();
    term?.writeln(`\x1b[38;2;144;144;154mConnecting to ${target}…\x1b[0m`);

    const cols = term?.cols || 100;
    const rows = term?.rows || 28;

    try {
      const res = await api.createConsoleSession(target, cols, rows);
      if (disposed || myAttempt !== attemptSeq) {
        api.closeConsoleSession(res.session.id).catch(() => {});
        return;
      }
      session.set(res.session);
      term?.reset();

      const hasInitScrollback = typeof res.scrollback === "string" && res.scrollback.length > 0;
      if (hasInitScrollback) {
        term?.write(`${res.scrollback}\x1b[0m\x1b[?25h`);
      }

      const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
      const wsUrl = `${proto}//${window.location.host}/v1/console/sessions/${encodeURIComponent(
        res.session.id
      )}/ws?replay=${hasInitScrollback ? "false" : "true"}`;

      const sock = new WebSocket(wsUrl);
      ws = sock;

      connectTimer = setTimeout(() => {
        if (disposed || myAttempt !== attemptSeq) return;
        if (sock.readyState !== WebSocket.OPEN) {
          sock.close();
          state.set("error");
          term?.writeln(
            `\r\n\x1b[38;2;224;160;174mWebSocket handshake timed out — click Reconnect to retry.\x1b[0m`
          );
        }
      }, 10000);

      sock.onopen = () => {
        if (connectTimer !== null) {
          clearTimeout(connectTimer);
          connectTimer = null;
        }
        if (disposed || myAttempt !== attemptSeq) {
          sock.close();
          return;
        }
        state.set("connected");
        if (!hasInitScrollback) {
          term?.writeln(
            `\x1b[38;2;144;144;154m[Connected (WebSocket): ${res.session.command} — press Enter ↵ if prompt is idle]\x1b[0m`
          );
        }
        syncSize();
        term?.focus();
        keepaliveTimer = setInterval(() => {
          if (sock.readyState === WebSocket.OPEN) {
            sock.send("\x00PING");
          }
        }, 25000);
      };

      sock.onmessage = (ev: MessageEvent) => {
        if (disposed || myAttempt !== attemptSeq) return;
        if (typeof ev.data === "string") {
          term?.write(ev.data);
        }
      };

      sock.onclose = () => {
        if (connectTimer !== null) {
          clearTimeout(connectTimer);
          connectTimer = null;
        }
        if (keepaliveTimer !== null) {
          clearInterval(keepaliveTimer);
          keepaliveTimer = null;
        }
        if (disposed || myAttempt !== attemptSeq) return;
        if (state() === "connected" || state() === "connecting") {
          state.set("exited");
        }
      };

      sock.onerror = () => {
        if (connectTimer !== null) {
          clearTimeout(connectTimer);
          connectTimer = null;
        }
        if (disposed || myAttempt !== attemptSeq) return;
        if (state() !== "connected") {
          state.set("error");
          term?.writeln(
            `\r\n\x1b[38;2;224;160;174mWebSocket connection failed — check proxy WebSocket support or click Reconnect.\x1b[0m`
          );
        }
      };
    } catch (err: any) {
      if (disposed || myAttempt !== attemptSeq) return;
      state.set("error");
      term?.writeln(
        `\r\n\x1b[38;2;224;160;174mError: ${err?.message || "Failed to start console session"}\x1b[0m`
      );
    }
  }

  onCleanup(() => {
    disposed = true;
    if (mountRaf !== null) {
      cancelAnimationFrame(mountRaf);
      mountRaf = null;
    }
    disconnectTransport();
    resizeObs?.disconnect();
    const cur = session();
    if (cur) {
      api.closeConsoleSession(cur.id).catch(() => {});
    }
    term?.dispose();
    term = null;
    fitAddon = null;
  });

  return (
    <div class="term-shell">
      <div class="term-bar">
        <div class="row" style="gap: 8px">
          <TerminalIcon size={14} strokeWidth={2} />
          <span class="term-title">
            {() =>
              typeof props.title === "function"
                ? props.title()
                : props.title ?? `Console · ${target}`
            }
          </span>
          <span
            class={() =>
              state() === "connected"
                ? "badge badge-sage"
                : state() === "connecting"
                  ? "badge badge-peach"
                  : "badge badge-muted"
            }
          >
            <span
              class={() =>
                state() === "connected"
                  ? "dot dot-sage"
                  : state() === "connecting"
                    ? "dot dot-peach"
                    : "dot dot-dim"
              }
            />
            <span>{() => state()}</span>
          </span>
          <Show when={() => Boolean(session())}>
            {() => <span class="panel-sub mono">{() => session()?.command ?? ""}</span>}
          </Show>
        </div>
        <div class="row" style="gap: 6px">
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            title="Send Enter to wake serial prompt"
            onClick={() => {
              sendRaw("\r");
              term?.focus();
            }}
          >
            <span>Enter ↵</span>
          </button>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            title="Send Ctrl+C"
            onClick={() => {
              sendRaw("\x03");
              term?.focus();
            }}
          >
            <Square size={12} />
            <span>Ctrl+C</span>
          </button>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            title="Clear screen"
            onClick={() => {
              term?.clear();
              term?.focus();
            }}
          >
            <Trash2 size={12} />
            <span>Clear</span>
          </button>
          <button
            type="button"
            class="btn btn-sm"
            title="Reconnect console"
            onClick={() => void startSession()}
          >
            <RotateCw size={12} />
            <span>Reconnect</span>
          </button>
        </div>
      </div>

      <div
        class="term-body"
        style={`height: ${props.height ?? "460px"}; padding: 10px 12px`}
        onClick={() => term?.focus()}
      >
        <div
          ref={(el: HTMLDivElement) => ensureTermMounted(el)}
          style="width: 100%; height: 100%"
        />
      </div>
    </div>
  );
}

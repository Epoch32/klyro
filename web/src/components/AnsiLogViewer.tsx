import "@xterm/xterm/css/xterm.css";
import { effect, onCleanup } from "@epoch32/visage";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal as XTerm } from "@xterm/xterm";

const ANSI_THEME = {
  background: "#070709",
  foreground: "#ededf0",
  cursor: "#070709",
  cursorAccent: "#070709",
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

export function hasAnsiSequences(text: string): boolean {
  return /\x1b[\[\]()P]|\x1b[78M]/.test(text);
}

export function AnsiLogViewer(props: {
  content: () => string;
  height?: string;
  emptyText?: string;
}) {
  let term: XTerm | null = null;
  let fitAddon: FitAddon | null = null;
  let resizeObs: ResizeObserver | null = null;
  let lastRendered = "";
  let disposed = false;

  function syncContent() {
    if (!term || disposed) return;
    const raw = props.content() || props.emptyText || "";
    if (raw === lastRendered) return;
    if (lastRendered && raw.startsWith(lastRendered)) {
      term.write(raw.slice(lastRendered.length));
    } else {
      term.reset();
      if (raw) {
        term.write(raw);
      }
    }
    lastRendered = raw;
  }

  function mount(el: HTMLDivElement) {
    if (term || disposed) return;
    term = new XTerm({
      disableStdin: true,
      convertEol: true,
      cursorBlink: false,
      cursorInactiveStyle: "none",
      scrollback: 15000,
      fontSize: 12,
      lineHeight: 1.35,
      fontFamily: "var(--font-mono), ui-monospace, SFMono-Regular, Menlo, monospace",
      theme: ANSI_THEME
    });
    fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    term.open(el);
    try {
      fitAddon.fit();
    } catch {
      // ignore initial layout race
    }
    resizeObs = new ResizeObserver(() => {
      if (!fitAddon || disposed) return;
      try {
        fitAddon.fit();
      } catch {
        // ignore resize race
      }
    });
    resizeObs.observe(el);
    lastRendered = "";
    syncContent();
  }

  effect(() => {
    void props.content();
    syncContent();
  });

  onCleanup(() => {
    disposed = true;
    if (resizeObs) {
      resizeObs.disconnect();
      resizeObs = null;
    }
    if (term) {
      term.dispose();
      term = null;
    }
    fitAddon = null;
  });

  return (
    <div
      class="xterm-viewport"
      style={`height: ${props.height ?? "460px"}; width: 100%; background: #070709; border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 8px; overflow: hidden`}
      ref={(el: HTMLDivElement) => mount(el)}
    />
  );
}

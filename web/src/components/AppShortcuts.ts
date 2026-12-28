export const NAV_CHORDS: Record<string, string> = {
  o: "/",
  m: "/nodes",
  w: "/workloads",
  d: "/databases",
  g: "/games",
  n: "/networking",
  s: "/storage",
  l: "/offload",
  c: "/console",
  a: "/access",
  ",": "/settings"
};

export function isTypingTarget(el: EventTarget | null): boolean {
  if (!(el instanceof HTMLElement)) return false;
  if (el.closest(".xterm") || el.closest(".term-body")) return true;
  const tag = el.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || el.isContentEditable;
}

export function attachGlobalShortcuts(
  navigate: (path: string) => void,
  onToggleHelp: () => void,
  onEscape: () => void,
  onNav: () => void
): () => void {
  let chordPending = false;
  let chordTimer: ReturnType<typeof setTimeout> | null = null;

  function onGlobalKey(e: KeyboardEvent) {
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (isTypingTarget(e.target)) return;

    if (e.key === "?") {
      e.preventDefault();
      onToggleHelp();
      return;
    }
    if (e.key === "Escape") {
      onEscape();
      return;
    }

    const k = e.key.toLowerCase();
    if (!chordPending && k === "g") {
      chordPending = true;
      if (chordTimer) clearTimeout(chordTimer);
      chordTimer = setTimeout(() => {
        chordPending = false;
      }, 900);
      return;
    }
    if (chordPending) {
      chordPending = false;
      if (chordTimer) clearTimeout(chordTimer);
      const target = NAV_CHORDS[k];
      if (target) {
        e.preventDefault();
        onNav();
        navigate(target);
      }
    }
  }

  window.addEventListener("keydown", onGlobalKey);
  return () => {
    window.removeEventListener("keydown", onGlobalKey);
    if (chordTimer) clearTimeout(chordTimer);
  };
}

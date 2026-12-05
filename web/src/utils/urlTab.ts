import { signal, type WritableSignal } from "@epoch32/visage";

/**
 * Signal-backed tab state synchronized with the `?tab=` URL query parameter so
 * browser refreshes and deep links (e.g. `/workloads/web?tab=console`) preserve
 * the active tab cleanly.
 */
export function createUrlTab(
  defaultTab: string,
  allowedTabs: string[]
): {
  tab: WritableSignal<string>;
  setTab: (next: string) => void;
} {
  let initial = defaultTab;
  if (typeof window !== "undefined") {
    const params = new URLSearchParams(window.location.search);
    const fromUrl = params.get("tab");
    if (fromUrl && allowedTabs.includes(fromUrl)) {
      initial = fromUrl;
    }
  }

  const tab = signal(initial);

  function setTab(next: string) {
    const resolved = allowedTabs.includes(next) ? next : defaultTab;
    tab.set(resolved);
    if (typeof window !== "undefined") {
      const url = new URL(window.location.href);
      if (resolved === defaultTab) {
        url.searchParams.delete("tab");
      } else {
        url.searchParams.set("tab", resolved);
      }
      window.history.replaceState(null, "", url.pathname + url.search + url.hash);
    }
  }

  return { tab, setTab };
}

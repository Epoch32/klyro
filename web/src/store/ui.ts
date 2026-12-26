import { signal } from "@epoch32/visage";

export const mobileNavOpen = signal<boolean>(false);
export const shortcutsOpen = signal<boolean>(false);
export const paletteOpen = signal<boolean>(false);
export const taskDrawerOpen = signal<boolean>(false);
export const createWorkloadTrigger = signal<boolean>(false);
export const publishRouteWorkloadId = signal<string | null>(null);
export const pinnedNodeIds = signal<number[]>([], { persist: "klyro.ui.pinnedNodes" });

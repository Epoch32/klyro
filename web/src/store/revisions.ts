import { signal } from "@epoch32/visage";

// Monotonic invalidation counters bumped on SSE state_changed events so page/tab-local
// signals refresh automatically without requiring a page reload.
export const hostRev = signal<number>(0);
export const networkingRev = signal<number>(0);
export const storageRev = signal<number>(0);
export const workloadsRev = signal<number>(0);
export const offloadsRev = signal<number>(0);
export const gamesRev = signal<number>(0);
export const databasesRev = signal<number>(0);
export const rbacRev = signal<number>(0);

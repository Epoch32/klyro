import { signal } from "@epoch32/visage";
import type { TelemetryPoint } from "../api";

export const telemetryHistory = signal<TelemetryPoint[]>([]);
export const latestDisk = signal<number>(0);

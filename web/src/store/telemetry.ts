import { signal } from "@epoch32/visage";
import type { TelemetryPoint } from "../api";
import { fmtTime } from "../utils/format";

export const telemetryHistory = signal<TelemetryPoint[]>([
  { time: fmtTime(), cpu: 0, ram: 0, gpu: 0 }
]);
export const latestDisk = signal<number>(0);

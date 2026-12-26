export function fmtBytes(bytes: number | null | undefined): string {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const gib = bytes / (1024 * 1024 * 1024);
  if (gib >= 1024) return `${(gib / 1024).toFixed(2)} TiB`;
  if (gib >= 1) return `${gib.toFixed(1)} GiB`;
  const mib = bytes / (1024 * 1024);
  if (mib >= 1) return `${mib >= 10 ? Math.round(mib) : mib.toFixed(1)} MiB`;
  const kib = bytes / 1024;
  if (kib >= 1) return `${kib >= 10 ? Math.round(kib) : kib.toFixed(1)} KiB`;
  return `${Math.round(bytes)} B`;
}

export function fmtRate(bps: number): string {
  if (!Number.isFinite(bps) || bps <= 0) return "0 B/s";
  if (bps >= 1024 * 1024 * 1024) return `${(bps / 1024 ** 3).toFixed(2)} GB/s`;
  if (bps >= 1024 * 1024) return `${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
  if (bps >= 1024) return `${Math.round(bps / 1024)} KB/s`;
  return `${Math.round(bps)} B/s`;
}

export function fmtDuration(secs: number | null | undefined): string {
  if (typeof secs !== "number" || !Number.isFinite(secs) || secs <= 0) return "<1s";
  if (secs < 60) return `${Math.round(secs)}s`;
  const m = Math.floor(secs / 60);
  const s = Math.round(secs % 60);
  return s > 0 ? `${m}m ${s}s` : `${m}m`;
}

export function fmtTime(date = new Date()): string {
  const m = String(date.getMinutes()).padStart(2, "0");
  const s = String(date.getSeconds()).padStart(2, "0");
  return `${m}:${s}`;
}

export function fmtUptime(secs: number): string {
  if (!secs || secs < 60) return `${secs || 0}s`;
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${h}h ${m}m`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m`;
}

export function fmtAgo(tsMs: number): string {
  if (!tsMs) return "just now";
  const diff = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diff < 5) return "just now";
  if (diff < 60) return `${diff}s ago`;
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  return `${Math.floor(diff / 86400)}d ago`;
}

export function downloadBlob(
  filename: string,
  content: BlobPart,
  mimeType = "application/octet-stream"
): void {
  const blob = content instanceof Blob ? content : new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  URL.revokeObjectURL(url);
}

export function normalizeOciRef(raw: string): string {
  const trimmed = raw.trim().replace(/^oci:/i, "");
  const withTag = trimmed.includes(":") ? trimmed : `${trimmed}:latest`;
  const firstSeg = withTag.split("/")[0] || "";
  const hasRegistry = withTag.includes("/") && (firstSeg.includes(".") || firstSeg.includes(":"));
  if (hasRegistry) return withTag;
  if (withTag.includes("/")) return `docker.io/${withTag}`;
  return `docker.io/library/${withTag}`;
}

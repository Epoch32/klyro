const MIB = 1024 * 1024;
const DEFAULT_WS_CHUNK = 4 * MIB;
const WS_WINDOW_FRAMES = 10;
const MAX_WS_RETRIES = 12;

type ProgressCb = (loaded: number, total: number, speedBps: number, statusNote?: string) => void;
type ByteRange = [number, number];

interface ParallelInitResponse {
  approved_bytes: number;
  received_bytes: number;
  completed_ranges: ByteRange[];
  part_bytes?: number;
  max_part_bytes?: number;
}

function subtractCompletedRanges(total: number, completed: ByteRange[]): ByteRange[] {
  if (total <= 0) return [];
  const sorted = [...completed].sort((a, b) => a[0] - b[0]);
  const gaps: ByteRange[] = [];
  let cursor = 0;
  for (const [s, e] of sorted) {
    if (s > cursor) gaps.push([cursor, Math.min(total, s)]);
    cursor = Math.max(cursor, e);
    if (cursor >= total) break;
  }
  if (cursor < total) gaps.push([cursor, total]);
  return gaps;
}

function sumRanges(ranges: ByteRange[]): number {
  let total = 0;
  for (const [s, e] of ranges) total += Math.max(0, e - s);
  return total;
}

export function putBlobSlice(
  url: string,
  blob: Blob,
  onUploadBytes: (loaded: number) => void,
  registerXhr: (xhr: XMLHttpRequest) => void,
  unregisterXhr: (xhr: XMLHttpRequest) => void
): Promise<{ ok: true } | { ok: false; status: number; message: string }> {
  return new Promise((resolve) => {
    const xhr = new XMLHttpRequest();
    registerXhr(xhr);
    xhr.open("PUT", url, true);
    xhr.timeout = 95_000;
    xhr.upload.onprogress = (ev) => {
      if (ev.lengthComputable || ev.loaded > 0) {
        onUploadBytes(Math.min(blob.size, ev.loaded));
      }
    };
    xhr.onload = () => {
      unregisterXhr(xhr);
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve({ ok: true });
      } else {
        let msg = `Part failed (${xhr.status})`;
        try {
          const parsed = JSON.parse(xhr.responseText);
          if (parsed?.error) msg = parsed.error;
        } catch {
          // keep default message
        }
        resolve({ ok: false, status: xhr.status, message: msg });
      }
    };
    xhr.onerror = () => {
      unregisterXhr(xhr);
      resolve({ ok: false, status: 0, message: "Network error during upload" });
    };
    xhr.ontimeout = () => {
      unregisterXhr(xhr);
      resolve({ ok: false, status: 408, message: "Part timed out" });
    };
    xhr.onabort = () => {
      unregisterXhr(xhr);
      resolve({ ok: false, status: 0, message: "Upload cancelled" });
    };
    xhr.send(blob);
  });
}

function streamMovieUploadWs(
  uploadUrl: string,
  uploadToken: string,
  file: File,
  onProgress: ProgressCb
): { promise: Promise<void>; abort: () => void } {
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  const sep = uploadUrl.includes("?") ? "&" : "?";
  const wsUrl = `${proto}//${window.location.host}${uploadUrl}${sep}token=${encodeURIComponent(uploadToken)}`;

  let ws: WebSocket | null = null;
  let cancelled = false;
  let settled = false;
  let retryCount = 0;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  let lastBytes = 0;
  let lastTime = Date.now();
  let smoothBps = 0;

  const promise = new Promise<void>((resolve, reject) => {
    const finishErr = (msg: string) => {
      if (settled) return;
      settled = true;
      if (retryTimer) clearTimeout(retryTimer);
      reject(new Error(msg));
    };
    const finishOk = () => {
      if (settled) return;
      settled = true;
      if (retryTimer) clearTimeout(retryTimer);
      onProgress(file.size, file.size, smoothBps);
      resolve();
    };

    function openAttempt() {
      if (cancelled || settled) return;
      const socket = new WebSocket(wsUrl);
      ws = socket;
      let chunkSize = DEFAULT_WS_CHUNK;
      let sentOffset = 0;
      let ackedOffset = 0;
      let finishSent = false;
      let pumping = false;
      let failedWithError = false;

      async function pump() {
        if (pumping || cancelled || settled || socket.readyState !== WebSocket.OPEN) return;
        pumping = true;
        try {
          const maxInFlight = chunkSize * WS_WINDOW_FRAMES;
          let prefetched: Promise<ArrayBuffer> | null = null;
          while (!cancelled && !settled && socket.readyState === WebSocket.OPEN && sentOffset < file.size) {
            if (sentOffset - ackedOffset >= maxInFlight || socket.bufferedAmount >= maxInFlight) {
              break;
            }
            const end = Math.min(file.size, sentOffset + chunkSize);
            const bufPromise = prefetched ?? file.slice(sentOffset, end).arrayBuffer();
            const nextStart = end;
            const nextEnd = Math.min(file.size, nextStart + chunkSize);
            prefetched =
              nextStart < file.size && nextStart - ackedOffset < maxInFlight
                ? file.slice(nextStart, nextEnd).arrayBuffer()
                : null;
            const buf = await bufPromise;
            if (cancelled || settled || socket.readyState !== WebSocket.OPEN) break;
            socket.send(buf);
            sentOffset = end;
          }
          if (
            !finishSent &&
            !cancelled &&
            !settled &&
            socket.readyState === WebSocket.OPEN &&
            sentOffset >= file.size &&
            ackedOffset >= file.size
          ) {
            finishSent = true;
            socket.send(JSON.stringify({ op: "finish" }));
          }
        } catch {
          try {
            socket.close();
          } catch {
            // handled in onclose retry
          }
        } finally {
          pumping = false;
        }
      }

      socket.onmessage = (ev) => {
        let msg: any;
        try {
          msg = JSON.parse(String(ev.data));
        } catch {
          return;
        }
        if (msg.op === "ready") {
          retryCount = 0;
          if (typeof msg.chunk_bytes === "number" && msg.chunk_bytes > 0) {
            chunkSize = Math.min(msg.chunk_bytes, DEFAULT_WS_CHUNK);
          }
          const resumeAt = Math.max(0, Math.min(file.size, Number(msg.resume_offset) || 0));
          sentOffset = resumeAt;
          ackedOffset = resumeAt;
          lastBytes = resumeAt;
          lastTime = Date.now();
          onProgress(
            resumeAt,
            file.size,
            smoothBps,
            resumeAt > 0 ? "Resumed upload…" : undefined
          );
          void pump();
        } else if (msg.op === "ack") {
          const rec = Number(msg.received_bytes) || ackedOffset;
          ackedOffset = Math.max(ackedOffset, rec);
          const now = Date.now();
          const dt = (now - lastTime) / 1000;
          if (dt >= 0.4 && ackedOffset > lastBytes) {
            const inst = (ackedOffset - lastBytes) / dt;
            smoothBps = smoothBps > 0 ? smoothBps * 0.65 + inst * 0.35 : inst;
            lastBytes = ackedOffset;
            lastTime = now;
          }
          onProgress(ackedOffset, file.size, smoothBps);
          void pump();
        } else if (msg.op === "complete") {
          finishOk();
          try {
            socket.close(1000, "done");
          } catch {
            // ignore
          }
        } else if (msg.op === "error") {
          failedWithError = true;
          finishErr(msg.message || "Upload failed");
          try {
            socket.close();
          } catch {
            // ignore
          }
        }
      };

      socket.onclose = () => {
        if (cancelled) return finishErr("Upload cancelled");
        if (settled || failedWithError) return;
        if (retryCount >= MAX_WS_RETRIES) {
          return finishErr("Upload connection lost after multiple retries");
        }
        retryCount += 1;
        const waitMs = Math.min(8000, 500 * retryCount);
        onProgress(
          ackedOffset,
          file.size,
          0,
          `Connection interrupted — resuming automatically (${retryCount}/${MAX_WS_RETRIES})…`
        );
        retryTimer = setTimeout(openAttempt, waitMs);
      };
    }

    openAttempt();
  });

  return {
    promise,
    abort: () => {
      cancelled = true;
      if (retryTimer) clearTimeout(retryTimer);
      if (ws) {
        try {
          if (ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ op: "cancel" }));
          ws.close(1000, "cancelled");
        } catch {
          // ignore
        }
      }
    }
  };
}

/** Adaptive multi-stream HTTP PUT uploader with WS fallback and automatic resume for multi-GB movies. */
export function streamMovieUpload(
  uploadUrl: string,
  uploadToken: string,
  file: File,
  onProgress: ProgressCb
): { promise: Promise<void>; abort: () => void } {
  const baseHttpUrl = uploadUrl.replace(/\/ws$/, "");
  const tokQ = encodeURIComponent(uploadToken);
  const isMobile =
    (typeof window !== "undefined" && window.matchMedia?.("(pointer: coarse)").matches) ||
    (typeof navigator !== "undefined" && navigator.maxTouchPoints > 0 && window.innerWidth < 768);
  const concurrency = isMobile ? 3 : 6;

  let cancelled = false;
  let fallbackAbort: (() => void) | null = null;
  const activeXhrs = new Set<XMLHttpRequest>();

  const promise = (async () => {
    const initResp = await fetch(`${baseHttpUrl}/init?token=${tokQ}`, { method: "POST" }).catch(
      () => null
    );
    if (!initResp || initResp.status === 404 || initResp.status === 405 || initResp.status === 501) {
      const ws = streamMovieUploadWs(uploadUrl, uploadToken, file, onProgress);
      fallbackAbort = ws.abort;
      return ws.promise;
    }
    if (!initResp.ok) {
      let msg = `Could not start upload (${initResp.status})`;
      try {
        const j = await initResp.json();
        if (j?.error) msg = j.error;
      } catch {
        // ignore
      }
      throw new Error(msg);
    }

    let initData = (await initResp.json()) as ParallelInitResponse;
    const minChunk = 4 * MIB;
    const maxChunk = Math.min(initData.max_part_bytes || 48 * MIB, isMobile ? 24 * MIB : 48 * MIB);
    let adaptiveChunk = Math.min(maxChunk, isMobile ? 4 * MIB : 8 * MIB);

    let completedBytes = sumRanges(initData.completed_ranges || []);
    const workerInFlight = new Map<number, number>();
    let lastSampleTime = Date.now();
    let lastSampleBytes = completedBytes;
    let smoothBps = 0;
    let statusNote: string | undefined =
      completedBytes > 0 ? "Resumed upload from saved progress…" : undefined;

    const emitProgress = () => {
      let inflight = 0;
      for (const b of workerInFlight.values()) inflight += b;
      const totalLoaded = Math.min(file.size, completedBytes + inflight);
      const now = Date.now();
      const dt = (now - lastSampleTime) / 1000;
      if (dt >= 0.25 && totalLoaded >= lastSampleBytes) {
        const inst = (totalLoaded - lastSampleBytes) / dt;
        smoothBps = smoothBps > 0 ? smoothBps * 0.65 + inst * 0.35 : inst;
        lastSampleBytes = totalLoaded;
        lastSampleTime = now;
      } else if (dt >= 2.0 && totalLoaded < lastSampleBytes) {
        lastSampleBytes = totalLoaded;
        lastSampleTime = now;
      }
      onProgress(totalLoaded, file.size, smoothBps, statusNote);
    };

    if (completedBytes > 0) emitProgress();
    const progressTimer = setInterval(() => {
      if (!cancelled) emitProgress();
    }, 250);

    try {
      for (let round = 0; round < 4; round++) {
        const gaps = subtractCompletedRanges(file.size, initData.completed_ranges || []);
        if (gaps.length === 0) break;

        let gapIdx = 0;
        let gapCursor = gaps[0][0];

        const nextSlice = (): ByteRange | null => {
          while (gapIdx < gaps.length) {
            const [, gapEnd] = gaps[gapIdx];
            if (gapCursor < gapEnd) {
              if (smoothBps > 0) {
                const perWorkerBps = smoothBps / concurrency;
                const target = Math.round((perWorkerBps * 4) / MIB) * MIB;
                adaptiveChunk = Math.max(minChunk, Math.min(maxChunk, target));
              }
              const end = Math.min(gapEnd, gapCursor + adaptiveChunk);
              const slice: ByteRange = [gapCursor, end];
              gapCursor = end;
              if (gapCursor >= gapEnd) {
                gapIdx += 1;
                if (gapIdx < gaps.length) gapCursor = gaps[gapIdx][0];
              }
              return slice;
            }
            gapIdx += 1;
            if (gapIdx < gaps.length) gapCursor = gaps[gapIdx][0];
          }
          return null;
        };

        const runWorker = async (workerId: number) => {
          while (!cancelled) {
            const slice = nextSlice();
            if (!slice) break;
            const [start, end] = slice;
            const blob = file.slice(start, end);
            let done = false;
            for (let attempt = 1; attempt <= 6 && !cancelled && !done; attempt++) {
              workerInFlight.set(workerId, 0);
              const res = await putBlobSlice(
                `${baseHttpUrl}/part?offset=${start}&token=${tokQ}`,
                blob,
                (loaded) => workerInFlight.set(workerId, loaded),
                (x) => activeXhrs.add(x),
                (x) => activeXhrs.delete(x)
              );
              workerInFlight.set(workerId, 0);
              if (res.ok) {
                completedBytes = Math.min(file.size, completedBytes + (end - start));
                statusNote = undefined;
                emitProgress();
                done = true;
              } else {
                if (cancelled) throw new Error("Upload cancelled");
                if (res.status >= 400 && res.status < 500 && res.status !== 408 && res.status !== 429) {
                  throw new Error(res.message);
                }
                if (res.status === 408 || res.status === 524 || res.status === 0) {
                  adaptiveChunk = Math.max(minChunk, Math.floor(adaptiveChunk / 2));
                }
                if (attempt >= 6) throw new Error(res.message);
                statusNote = `Retrying part (${attempt}/6)…`;
                emitProgress();
                await new Promise((r) => setTimeout(r, Math.min(6000, 500 * attempt)));
              }
            }
          }
        };

        const workerCount = Math.min(
          concurrency,
          Math.max(1, Math.ceil((file.size - completedBytes) / minChunk))
        );
        await Promise.all(Array.from({ length: workerCount }, (_, idx) => runWorker(idx)));
        if (cancelled) throw new Error("Upload cancelled");

        const compResp = await fetch(`${baseHttpUrl}/complete?token=${tokQ}`, { method: "POST" });
        if (compResp.ok) {
          onProgress(file.size, file.size, smoothBps);
          return;
        }
        if (compResp.status === 409) {
          const refresh = await fetch(`${baseHttpUrl}/init?token=${tokQ}`, { method: "POST" });
          if (refresh.ok) {
            initData = (await refresh.json()) as ParallelInitResponse;
            completedBytes = sumRanges(initData.completed_ranges || []);
            continue;
          }
        }
        let errMsg = `Could not finish upload (${compResp.status})`;
        try {
          const j = await compResp.json();
          if (j?.error) errMsg = j.error;
        } catch {
          // ignore
        }
        throw new Error(errMsg);
      }

      throw new Error("Upload finished with missing parts");
    } finally {
      clearInterval(progressTimer);
    }
  })();

  return {
    promise,
    abort: () => {
      cancelled = true;
      if (fallbackAbort) {
        fallbackAbort();
        return;
      }
      for (const x of activeXhrs) {
        try {
          x.abort();
        } catch {
          // ignore
        }
      }
      activeXhrs.clear();
      void fetch(`${baseHttpUrl}?token=${tokQ}`, { method: "DELETE", keepalive: true }).catch(
        () => {}
      );
    }
  };
}

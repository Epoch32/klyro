type Listener = (data: any) => void;

const listeners = new Map<string, Set<Listener>>();
let ws: WebSocket | null = null;
let reconnectTimer: number | null = null;
let syncTimer: number | null = null;
let backoffMs = 1000;
let closedManually = false;
let visHooked = false;

function buildWsUrl(): string {
  const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
  return `${proto}//${window.location.host}/v1/telemetry/ws`;
}

function sendSubscriptions(): void {
  if (!ws || ws.readyState !== WebSocket.OPEN) return;
  const channels = document.hidden ? [] : Array.from(listeners.keys());
  try {
    ws.send(JSON.stringify({ op: "subscribe", channels }));
  } catch {
    // ignore transient send errors
  }
}

function scheduleSync(): void {
  if (syncTimer !== null) return;
  syncTimer = window.setTimeout(() => {
    syncTimer = null;
    sendSubscriptions();
  }, 10);
}

function ensureVisibilityHook(): void {
  if (visHooked || typeof document === "undefined") return;
  visHooked = true;
  document.addEventListener("visibilitychange", () => {
    sendSubscriptions();
  });
}

function scheduleReconnect(): void {
  if (closedManually || listeners.size === 0 || reconnectTimer !== null) return;
  const delay = backoffMs;
  backoffMs = Math.min(backoffMs * 2, 10000);
  reconnectTimer = window.setTimeout(() => {
    reconnectTimer = null;
    ensureSocket();
  }, delay);
}

function ensureSocket(): void {
  if (listeners.size === 0) return;
  if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) {
    return;
  }
  closedManually = false;
  ensureVisibilityHook();
  const sock = new WebSocket(buildWsUrl());
  ws = sock;

  sock.onopen = () => {
    backoffMs = 1000;
    sendSubscriptions();
  };

  sock.onmessage = (ev) => {
    try {
      const msg = JSON.parse(String(ev.data)) as { channel?: string; data?: any };
      if (!msg.channel) return;
      const subs = listeners.get(msg.channel);
      if (!subs) return;
      for (const fn of subs) {
        fn(msg.data);
      }
    } catch {
      // ignore malformed frames
    }
  };

  sock.onclose = () => {
    if (ws === sock) ws = null;
    scheduleReconnect();
  };

  sock.onerror = () => {
    try {
      sock.close();
    } catch {
      // ignore
    }
  };
}

/**
 * Subscribes a callback to a multiplexed server push channel on `/v1/telemetry/ws`.
 * Supported channels: `"telemetry"`, `"host"`, `"disk_io"`, `"processes"`, `"workload:<id>"`.
 * Automatically syncs active channels with the server and pauses pushes while tab is hidden.
 */
export function subscribeTelemetryChannel<T = any>(
  channel: string,
  onData: (data: T) => void
): () => void {
  let set = listeners.get(channel);
  const firstForChannel = !set;
  if (!set) {
    set = new Set();
    listeners.set(channel, set);
  }
  set.add(onData as Listener);
  ensureSocket();
  if (firstForChannel) {
    scheduleSync();
  }

  return () => {
    const cur = listeners.get(channel);
    if (!cur) return;
    cur.delete(onData as Listener);
    if (cur.size === 0) {
      listeners.delete(channel);
      scheduleSync();
    }
    if (listeners.size === 0) {
      disconnectTelemetryWs();
    }
  };
}

export function disconnectTelemetryWs(): void {
  closedManually = true;
  if (reconnectTimer !== null) {
    window.clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  if (syncTimer !== null) {
    window.clearTimeout(syncTimer);
    syncTimer = null;
  }
  if (ws) {
    try {
      ws.close();
    } catch {
      // ignore
    }
    ws = null;
  }
}

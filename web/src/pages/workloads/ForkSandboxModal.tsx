import { effect, Show, signal } from "@epoch32/visage";
import { useNavigate } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { Flame, Globe, Loader2, Timer } from "lucide-react";
import { sandboxesApi } from "../../api/sandboxes";
import { Modal } from "../../components/Modal";
import { refreshCore } from "../../store";

const TTL_PRESETS: Array<{ label: string; minutes: number }> = [
  { label: "30m", minutes: 30 },
  { label: "1h", minutes: 60 },
  { label: "2h", minutes: 120 },
  { label: "6h", minutes: 360 },
  { label: "24h", minutes: 1440 }
];

export function ForkSandboxModal(props: {
  sourceId: () => string | null;
  onClose: () => void;
  onForked?: () => void;
}) {
  const navigate = useNavigate();
  const busy = signal(false);
  const sandboxId = signal("");
  const ttlMinutes = signal(120);
  const note = signal("");
  const startNow = signal(true);
  const publishRoute = signal(false);
  const routeHost = signal("");
  const routePort = signal("");

  const isOpen = () => Boolean(props.sourceId());

  effect(() => {
    const src = props.sourceId();
    if (src) {
      sandboxId.set("");
      ttlMinutes.set(120);
      note.set("");
      startNow.set(true);
      publishRoute.set(false);
      routeHost.set("");
      routePort.set("");
    }
  });

  async function submit(e: Event) {
    e.preventDefault();
    const src = props.sourceId();
    if (!src) return;

    const portNum = routePort().trim() ? Number.parseInt(routePort().trim(), 10) : undefined;
    if (publishRoute() && routePort().trim() && (!portNum || portNum < 1 || portNum > 65535)) {
      toast.error("Enter a valid port between 1 and 65535");
      return;
    }

    busy.set(true);
    try {
      const res = await sandboxesApi.fork(src, {
        sandbox_id: sandboxId().trim() || undefined,
        ttl_minutes: ttlMinutes(),
        note: note().trim() || undefined,
        start_now: startNow(),
        publish_route: publishRoute(),
        route_hostname: publishRoute() ? routeHost().trim() || undefined : undefined,
        route_port: publishRoute() ? portNum : undefined
      });
      props.onClose();
      await refreshCore();
      props.onForked?.();

      const hostHint = res.lease.published_hostname
        ? ` · https://${res.lease.published_hostname}`
        : "";
      const cowHint = res.lease.disk_cloned ? " (instant CoW)" : "";
      toast.success(
        `Time-Travel Sandbox '${res.lease.workload_id}' ready${cowHint}${hostHint}`
      );
      if (res.route_error) {
        toast.info(`Route skipped: ${res.route_error}`);
      }
      navigate(`/workloads/${encodeURIComponent(res.lease.workload_id)}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to fork sandbox");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal
      open={isOpen}
      onOpenChange={(v) => {
        if (!v) props.onClose();
      }}
      size="md"
    >
      {() => (
        <form class="dialog-form" onSubmit={(e) => void submit(e)}>
          <div class="dialog-head">
            <div class="row" style="gap: 8px; align-items: center">
              <Timer size={16} color="#e8c49e" />
              <h2 class="panel-title">
                {() => `Time-Travel Sandbox · ${props.sourceId() ?? ""}`}
              </h2>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={props.onClose}
            >
              ✕
            </button>
          </div>

          <p class="panel-sub" style="margin: 0">
            Instantly CoW-fork this workload to test upgrades, migrations, or chaos experiments.
            When the timer hits zero, Klyro auto-stops and incinerates the sandbox, its disk, and
            any ephemeral route.
          </p>

          <div class="field">
            <label class="field-label">Self-Destruct TTL</label>
            <div class="pills" style="flex-wrap: wrap">
              {TTL_PRESETS.map((p) => (
                <button
                  type="button"
                  class={() => (ttlMinutes() === p.minutes ? "pill active" : "pill")}
                  onClick={() => ttlMinutes.set(p.minutes)}
                >
                  {p.label}
                </button>
              ))}
            </div>
          </div>

          <div class="grid-2">
            <div class="field">
              <label class="field-label">Sandbox ID (optional)</label>
              <input
                class="input mono"
                placeholder="auto-generated"
                value={sandboxId}
                onInput={(e: Event) => sandboxId.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Experiment Note (optional)</label>
              <input
                class="input"
                placeholder="e.g. test Postgres 17 upgrade"
                value={note}
                onInput={(e: Event) => note.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>

          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              type="checkbox"
              checked={startNow}
              onChange={(e: Event) => startNow.set((e.target as HTMLInputElement).checked)}
            />
            <span class="panel-sub">Boot sandbox immediately after CoW fork</span>
          </label>

          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              type="checkbox"
              checked={publishRoute}
              onChange={(e: Event) => publishRoute.set((e.target as HTMLInputElement).checked)}
            />
            <Globe size={13} color="var(--fg-muted)" />
            <span class="panel-sub">
              Publish ephemeral Caddy route (auto-removed on incineration)
            </span>
          </label>

          <Show when={publishRoute}>
            {() => (
              <div class="grid-2">
                <div class="field">
                  <label class="field-label">Hostname (optional if parent has route)</label>
                  <input
                    class="input mono"
                    placeholder="app-sbx.lab.example.com"
                    value={routeHost}
                    onInput={(e: Event) => routeHost.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Upstream Port (optional if parent has route)</label>
                  <input
                    class="input mono"
                    type="number"
                    min={1}
                    max={65535}
                    placeholder="8080"
                    value={routePort}
                    onInput={(e: Event) => routePort.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              </div>
            )}
          </Show>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={props.onClose}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={busy}>
              {() => (busy() ? <Loader2 size={13} class="spin" /> : <Flame size={13} />)}
              <span>{() => (busy() ? "Forking Sandbox…" : "Fork Sandbox")}</span>
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

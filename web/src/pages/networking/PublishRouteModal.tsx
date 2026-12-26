import { computed, effect, For, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { AlertTriangle } from "lucide-react";
import { api, type DetectedPortInfo, type WorkloadItem } from "../../api";
import { workloadExtrasApi } from "../../api/workloadExtras";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { publishedRoutes, refreshRoutes, workloads } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";
import { isSleepBlockedByMemory } from "../workloads/WorkloadSleepButton";
import { analyzeDomainSetup } from "./domainWarning";

const PORT_PRESETS = [80, 3000, 8080, 8096, 8443, 443];

export interface RouteFormDraft {
  open: WritableSignal<boolean>;
  editingHost: WritableSignal<string | null>;
  selectedWorkload: WritableSignal<string>;
  hostname: WritableSignal<string>;
  upstreamHost: WritableSignal<string>;
  upstreamPort: WritableSignal<string>;
  upstreamScheme: WritableSignal<"http" | "https">;
  skipTlsVerify: WritableSignal<boolean>;
  protectSso: WritableSignal<boolean>;
  tlsInternal: WritableSignal<boolean>;
  wakeOnHttp: WritableSignal<boolean>;
  idleSleepMins: WritableSignal<string>;
  busy: WritableSignal<boolean>;
}

export function suggestDomainFor(slug: string): string {
  const base = publishedRoutes().status.base_domain;
  const clean = slug.replace(/[^a-zA-Z0-9-]/g, "-").toLowerCase();
  return base ? `${clean}.${base}` : `${clean}.local`;
}

export function PublishRouteModal(props: { draft: RouteFormDraft }) {
  const d = props.draft;
  const detectedPorts = signal<DetectedPortInfo[]>([]);
  let lastProbedKey = "";

  const selectedWorkloadObj = computed(() =>
    workloads().find((w) => w.id === d.selectedWorkload().trim())
  );
  const sleepDisabledForTarget = computed(() => {
    const wk = selectedWorkloadObj();
    return Boolean(wk && isSleepBlockedByMemory(wk.kind, wk.memory_bytes));
  });

  const domainWarning = computed(() =>
    analyzeDomainSetup(d.hostname(), d.protectSso(), publishedRoutes().status)
  );

  effect(() => {
    const isOpen = d.open();
    const wid = d.selectedWorkload().trim();
    if (!isOpen || !wid) {
      detectedPorts.set([]);
      lastProbedKey = "";
      return;
    }
    const key = `${wid}:${d.editingHost() ?? ""}`;
    if (key === lastProbedKey) return;
    lastProbedKey = key;
    void workloadExtrasApi
      .detectPorts(wid)
      .then((res) => {
        if (d.selectedWorkload().trim() !== wid) return;
        detectedPorts.set(res.ports ?? []);
        if (!d.editingHost() && res.suggested_port) {
          d.upstreamPort.set(String(res.suggested_port));
          d.upstreamScheme.set(res.suggested_scheme === "https" ? "https" : "http");
        }
      })
      .catch(() => detectedPorts.set([]));
  });

  function onSelectWorkload(wid: string) {
    d.selectedWorkload.set(wid);
    if (!wid) {
      detectedPorts.set([]);
      return;
    }
    const wk = workloads().find((w) => w.id === wid);
    const preferredIp = wk?.dhcp_ip || wk?.ip;
    if (preferredIp) d.upstreamHost.set(preferredIp);
    if (!d.editingHost()) {
      const suggested = suggestDomainFor(wid);
      d.hostname.set(suggested);
      d.tlsInternal.set(suggested.endsWith(".local"));
    }
  }

  async function handleSave(e: Event) {
    e.preventDefault();
    const host = d.hostname().trim();
    const target = d.upstreamHost().trim();
    const port = Number(d.upstreamPort());
    if (!host || !target || !Number.isFinite(port) || port < 1 || port > 65535) {
      toast.error("Enter a valid domain, upstream host/IP, and port (1–65535)");
      return;
    }
    d.busy.set(true);
    try {
      const res = await api.upsertRoute({
        hostname: host,
        workload_id: d.selectedWorkload().trim() || null,
        upstream_host: target,
        upstream_port: port,
        upstream_scheme: d.upstreamScheme(),
        tls_insecure_skip_verify: d.skipTlsVerify(),
        protect_sso: d.protectSso(),
        tls_internal: d.tlsInternal(),
        enabled: true,
        wake_on_http:
          d.selectedWorkload().trim() && !sleepDisabledForTarget() ? d.wakeOnHttp() : false,
        idle_sleep_mins:
          d.selectedWorkload().trim() &&
          !sleepDisabledForTarget() &&
          d.wakeOnHttp() &&
          Number(d.idleSleepMins()) > 0
            ? Number(d.idleSleepMins())
            : null
      });
      d.open.set(false);
      await refreshRoutes();
      toast.success(`Published https://${res.route.hostname} and reloaded Caddy`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to publish route");
      await refreshRoutes();
    } finally {
      d.busy.set(false);
    }
  }

  return (
    <Modal open={d.open} onOpenChange={(v) => d.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={(e: Event) => void handleSave(e)}>
          <div class="dialog-head">
            <h2 class="panel-title">
              {() => (d.editingHost() ? `Edit ${d.editingHost()}` : "Publish HTTPS Service")}
            </h2>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => d.open.set(false)}
            >
              ✕
            </button>
          </div>

          <div class="field">
            <label class="field-label">Target Workload (optional — auto-fills SDN IP)</label>
            <select
              class="select"
              ref={bindSelectValue(d.selectedWorkload, workloads)}
              value={d.selectedWorkload}
              onChange={(e: Event) => onSelectWorkload((e.target as HTMLSelectElement).value)}
            >
              <option value="">Custom IP / LAN Host</option>
              <For<WorkloadItem> each={workloads} by={(w) => `${w.id}:${w.ip}:${w.kind}`}>
                {(w) => (
                  <option value={w.id}>
                    {`${w.id} (${w.ip || "no IP"} · ${w.kind})`}
                  </option>
                )}
              </For>
            </select>
          </div>

          <div class="field">
            <label class="field-label">Public Subdomain / Hostname</label>
            <input
              class="input mono"
              disabled={() => Boolean(d.editingHost())}
              placeholder="app.hzel.org  or  media.otherdomain.com"
              value={d.hostname}
              onInput={(e: Event) => {
                const v = (e.target as HTMLInputElement).value;
                d.hostname.set(v);
                if (v.trim().endsWith(".local") || v.trim().endsWith(".lan")) {
                  d.tlsInternal.set(true);
                }
              }}
            />
          </div>

          <div class="field-row">
            <div class="field">
              <label class="field-label">Upstream Host / IP</label>
              <input
                class="input mono"
                placeholder="10.88.0.2"
                value={d.upstreamHost}
                onInput={(e: Event) => d.upstreamHost.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Port</label>
              <input
                class="input mono"
                type="number"
                min={1}
                max={65535}
                value={d.upstreamPort}
                onInput={(e: Event) => d.upstreamPort.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Upstream Protocol</label>
              <select
                class="select"
                value={d.upstreamScheme}
                onChange={(e: Event) =>
                  d.upstreamScheme.set(
                    (e.target as HTMLSelectElement).value === "https" ? "https" : "http"
                  )
                }
              >
                <option value="http">HTTP</option>
                <option value="https">HTTPS</option>
              </select>
            </div>
          </div>

          <Show when={() => detectedPorts().length > 0}>
            {() => (
              <div class="row" style="gap: 6px; flex-wrap: wrap">
                <span class="panel-sub">Detected ports:</span>
                <For<DetectedPortInfo>
                  each={detectedPorts}
                  by={(p) => `${p.port}:${p.scheme}:${p.source}`}
                >
                  {(p) => (
                    <button
                      type="button"
                      class="badge badge-accent mono"
                      style="border: none; cursor: pointer"
                      title={`Source: ${p.source}`}
                      onClick={() => {
                        d.upstreamPort.set(String(p.port));
                        d.upstreamScheme.set(p.scheme === "https" ? "https" : "http");
                      }}
                    >
                      {`${p.scheme}://:${p.port}`}
                    </button>
                  )}
                </For>
              </div>
            )}
          </Show>

          <div class="row" style="gap: 6px">
            <span class="panel-sub">Common ports:</span>
            {PORT_PRESETS.map((p) => (
              <button
                type="button"
                class="btn btn-ghost btn-sm mono"
                style="padding: 2px 8px; border: 1px solid var(--border)"
                onClick={() => d.upstreamPort.set(String(p))}
              >
                {String(p)}
              </button>
            ))}
          </div>

          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              type="checkbox"
              class="row-check"
              checked={d.protectSso}
              onChange={(e: Event) => d.protectSso.set((e.target as HTMLInputElement).checked)}
            />
            <span style="font-weight: 600">Protect with Authelia SSO (`forward_auth`)</span>
          </label>

          {/* Flashing Cross-Domain / External Zone Setup Warning */}
          <Show when={() => domainWarning() !== null}>
            {() => {
              const w = domainWarning()!;
              return (
                <div class="warn-banner">
                  <div class="row" style="gap: 8px; align-items: flex-start; flex-wrap: nowrap">
                    <AlertTriangle size={15} style="flex-shrink: 0; margin-top: 2px" />
                    <div>
                      <div style="font-weight: 700">{w.title}</div>
                      <div style="opacity: 0.92; margin-top: 2px">{w.summary}</div>
                    </div>
                  </div>
                  <ol style="margin: 0; padding-left: 20px; display: flex; flex-direction: column; gap: 4px">
                    {w.steps.map((step) => (
                      <li>{step}</li>
                    ))}
                  </ol>
                  <Show when={() => Boolean(w.snippet)}>
                    {() => (
                      <div style="display: flex; flex-direction: column; gap: 6px; margin-top: 2px">
                        <div class="row" style="justify-content: space-between">
                          <span style="font-size: 11.5px; font-weight: 700">
                            Multi-domain SSO config snippet
                          </span>
                          <CopyChip value={w.snippet!} label="Copy snippet" />
                        </div>
                        <pre class="code-box mono" style="max-height: 150px; overflow-y: auto">
                          {w.snippet}
                        </pre>
                      </div>
                    )}
                  </Show>
                </div>
              );
            }}
          </Show>

          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              type="checkbox"
              class="row-check"
              checked={d.tlsInternal}
              onChange={(e: Event) => d.tlsInternal.set((e.target as HTMLInputElement).checked)}
            />
            <span class="panel-sub">Self-signed local HTTPS (for `.local` / LAN)</span>
          </label>

          <Show when={() => Boolean(d.selectedWorkload().trim())}>
            {() =>
              sleepDisabledForTarget() ? (
                <div class="panel-sub">
                  Sleep &amp; Wake-on-HTTP are disabled for VMs larger than 8 GiB RAM.
                </div>
              ) : (
                <div
                  style="padding: 10px 12px; border-radius: 8px; border: 1px solid var(--border); background: var(--surface-2); display: flex; flex-direction: column; gap: 8px"
                >
                  <label class="row" style="gap: 8px; cursor: pointer">
                    <input
                      type="checkbox"
                      class="row-check"
                      checked={d.wakeOnHttp}
                      onChange={(e: Event) =>
                        d.wakeOnHttp.set((e.target as HTMLInputElement).checked)
                      }
                    />
                    <span style="font-weight: 600">
                      Sleepy App: auto-wake workload on incoming HTTPS request
                    </span>
                  </label>
                  <Show when={d.wakeOnHttp}>
                    {() => (
                      <div class="field" style="margin: 0">
                        <label class="field-label">Auto-sleep after idle HTTP/conntrack</label>
                        <select
                          class="select"
                          value={d.idleSleepMins}
                          onChange={(e: Event) =>
                            d.idleSleepMins.set((e.target as HTMLSelectElement).value)
                          }
                        >
                          <option value="0">Manual sleep only (wake on request)</option>
                          <option value="5">5 minutes idle</option>
                          <option value="15">15 minutes idle</option>
                          <option value="30">30 minutes idle</option>
                          <option value="60">60 minutes idle</option>
                          <option value="120">2 hours idle</option>
                        </select>
                      </div>
                    )}
                  </Show>
                </div>
              )
            }
          </Show>

          <Show when={() => d.upstreamScheme() === "https"}>
            {() => (
              <label class="row" style="gap: 8px; cursor: pointer">
                <input
                  type="checkbox"
                  class="row-check"
                  checked={d.skipTlsVerify}
                  onChange={(e: Event) =>
                    d.skipTlsVerify.set((e.target as HTMLInputElement).checked)
                  }
                />
                <span class="panel-sub">Allow self-signed backend certificate</span>
              </label>
            )}
          </Show>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => d.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={d.busy}>
              {() => (d.busy() ? "Applying…" : "Publish App")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

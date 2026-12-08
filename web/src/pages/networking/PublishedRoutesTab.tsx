import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  Download,
  ExternalLink,
  Moon,
  Plus,
  RotateCw,
  Settings,
  Shield,
  ShieldCheck,
  Trash2
} from "lucide-react";
import { api, type PublishedRoute } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import {
  installHostComponent,
  isAdmin,
  publishedRoutes,
  publishRouteWorkloadId,
  refreshRoutes,
  workloads
} from "../../store";
import { analyzeDomainSetup } from "./domainWarning";
import { CloudflareTlsCard } from "./CloudflareTlsCard";
import { PublishRouteModal, type RouteFormDraft, suggestDomainFor } from "./PublishRouteModal";

export function PublishedRoutesTab() {
  const search = signal("");
  const authFilter = signal<"all" | "sso" | "public">("all");
  const reloadBusy = signal(false);

  // Base Domain Settings modal
  const baseModalOpen = signal(false);
  const customBaseInput = signal("");
  const baseBusy = signal(false);

  const draft: RouteFormDraft = {
    open: signal(false),
    editingHost: signal<string | null>(null),
    selectedWorkload: signal<string>(""),
    hostname: signal(""),
    upstreamHost: signal(""),
    upstreamPort: signal("8080"),
    upstreamScheme: signal<"http" | "https">("http"),
    skipTlsVerify: signal(false),
    protectSso: signal(true),
    tlsInternal: signal(false),
    wakeOnHttp: signal(false),
    idleSleepMins: signal("0"),
    busy: signal(false)
  };

  const status = computed(() => publishedRoutes().status);

  const baseDomainWarning = computed(() => {
    const raw = customBaseInput().trim();
    if (!raw) return null;
    return analyzeDomainSetup(`app.${raw}`, status().authelia_active, status());
  });

  function openBaseModal() {
    customBaseInput.set(status().custom_base_domain ?? "");
    baseModalOpen.set(true);
  }

  async function handleSaveBaseDomain(e: Event) {
    e.preventDefault();
    baseBusy.set(true);
    try {
      const res = await api.updateRoutesConfig(customBaseInput().trim());
      baseModalOpen.set(false);
      await refreshRoutes();
      toast.success(
        res.default_base_domain
          ? `Default workload base domain set to *.${res.default_base_domain}`
          : "Reset workload base domain to Klyro domain"
      );
    } catch (err: any) {
      toast.error(err?.message || "Failed to update default base domain");
    } finally {
      baseBusy.set(false);
    }
  }

  function openNewModal(prefillWorkloadId?: string | null) {
    draft.editingHost.set(null);
    draft.upstreamPort.set("8080");
    draft.upstreamScheme.set("http");
    draft.skipTlsVerify.set(false);
    draft.protectSso.set(status().authelia_active);
    draft.wakeOnHttp.set(false);
    draft.idleSleepMins.set("0");
    if (prefillWorkloadId) {
      const wk = workloads().find((w) => w.id === prefillWorkloadId);
      draft.selectedWorkload.set(prefillWorkloadId);
      draft.upstreamHost.set(wk?.ip || "");
      const suggested = suggestDomainFor(prefillWorkloadId);
      draft.hostname.set(suggested);
      draft.tlsInternal.set(suggested.endsWith(".local"));
    } else {
      draft.selectedWorkload.set("");
      draft.upstreamHost.set("");
      draft.hostname.set(status().base_domain ? `app.${status().base_domain}` : "app.local");
      draft.tlsInternal.set(!status().base_domain || status().base_domain!.endsWith(".local"));
    }
    draft.open.set(true);
  }

  function openEditModal(r: PublishedRoute) {
    draft.editingHost.set(r.hostname);
    draft.selectedWorkload.set(r.workload_id ?? "");
    draft.hostname.set(r.hostname);
    draft.upstreamHost.set(r.upstream_host);
    draft.upstreamPort.set(String(r.upstream_port));
    draft.upstreamScheme.set(r.upstream_scheme === "https" ? "https" : "http");
    draft.skipTlsVerify.set(Boolean(r.tls_insecure_skip_verify));
    draft.protectSso.set(Boolean(r.protect_sso));
    draft.tlsInternal.set(Boolean(r.tls_internal));
    draft.wakeOnHttp.set(Boolean(r.wake_on_http));
    draft.idleSleepMins.set(String(r.idle_sleep_mins ?? 0));
    draft.open.set(true);
  }

  // If navigated here from `/workloads/:id` ("Publish HTTPS Route"), pre-open modal!
  effect(() => {
    const pendingWid = publishRouteWorkloadId();
    if (pendingWid) {
      publishRouteWorkloadId.set(null);
      openNewModal(pendingWid);
    }
  });

  const filtered = computed<PublishedRoute[]>(() => {
    const f = authFilter();
    const q = search().trim().toLowerCase();
    return publishedRoutes().routes.filter((r) => {
      if (f === "sso" && !r.protect_sso) return false;
      if (f === "public" && r.protect_sso) return false;
      if (!q) return true;
      return (
        r.hostname.toLowerCase().includes(q) ||
        r.upstream_host.toLowerCase().includes(q) ||
        (r.workload_id ?? "").toLowerCase().includes(q)
      );
    });
  });

  async function handleToggle(
    r: PublishedRoute,
    patch: { enabled?: boolean; protect_sso?: boolean }
  ) {
    try {
      await api.updateRoute(r.hostname, patch);
      await refreshRoutes();
      toast.success(`Updated https://${r.hostname}`);
    } catch (err: any) {
      toast.error(err?.message || `Failed to update ${r.hostname}`);
      await refreshRoutes();
    }
  }

  async function handleDelete(r: PublishedRoute) {
    const ok = await askConfirm({
      title: `Unpublish https://${r.hostname}?`,
      description: "Removes this reverse proxy block from Caddy and reloads immediately.",
      confirmLabel: "Unpublish Route",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteRoute(r.hostname);
      await refreshRoutes();
      toast.info(`Unpublished https://${r.hostname}`);
    } catch (err: any) {
      toast.error(err?.message || `Failed to unpublish ${r.hostname}`);
      await refreshRoutes();
    }
  }

  async function handleReload() {
    reloadBusy.set(true);
    try {
      await api.reloadRoutes();
      await refreshRoutes();
      toast.success("Validated & reloaded Caddy Published Routes");
    } catch (err: any) {
      toast.error(err?.message || "Caddy reload failed");
      await refreshRoutes();
    } finally {
      reloadBusy.set(false);
    }
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="row" style="gap: 10px">
              <div class="panel-title">Web Ingress &amp; HTTPS</div>
              <span
                class={() =>
                  status().caddy_active
                    ? "badge badge-sage"
                    : status().caddy_installed
                      ? "badge badge-peach"
                      : "badge badge-muted"
                }
              >
                <span
                  class={() =>
                    status().caddy_active
                      ? "dot dot-sage"
                      : status().caddy_installed
                        ? "dot dot-peach"
                        : "dot dot-dim"
                  }
                />
                <span>
                  {() =>
                    status().caddy_active
                      ? "Active"
                      : status().caddy_installed
                        ? "Stopped"
                        : "Not installed"
                  }
                </span>
              </span>
              <Show when={() => status().authelia_active}>
                {() => (
                  <span class="badge badge-accent">
                    <ShieldCheck size={12} />
                    <span>SSO Enabled</span>
                  </span>
                )}
              </Show>
            </div>
          </div>

          <Show when={isAdmin}>
            {() => (
              <div class="row">
                <Show when={() => !status().caddy_installed}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-primary btn-sm"
                      onClick={() => void installHostComponent("caddy")}
                    >
                      <Download size={13} />
                      <span>Install Web Ingress</span>
                    </button>
                  )}
                </Show>
                <Show when={() => status().caddy_installed}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-sm"
                      disabled={reloadBusy}
                      onClick={() => void handleReload()}
                    >
                      <RotateCw size={13} />
                      <span>{() => (reloadBusy() ? "Reloading…" : "Reload")}</span>
                    </button>
                  )}
                </Show>
                <button type="button" class="btn btn-sm" onClick={openBaseModal}>
                  <Settings size={13} />
                  <span>Base Domain</span>
                </button>
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => openNewModal()}
                >
                  <Plus size={13} />
                  <span>Publish App</span>
                </button>
              </div>
            )}
          </Show>
        </div>

        <div class="kv-grid">
          <div class="kv-item">
            <span class="kv-key">Default Domain</span>
            <span class="kv-val mono">
              {() => (status().base_domain ? `*.${status().base_domain}` : "—")}
            </span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Login Session Scope</span>
            <span class="kv-val mono">{() => status().cookie_domain || "—"}</span>
          </div>
        </div>

        <Show when={() => Boolean(status().last_error)}>
          {() => (
            <div class="panel-sub mono" style="color: var(--rose)">
              {() => status().last_error ?? ""}
            </div>
          )}
        </Show>
      </section>

      <CloudflareTlsCard />

      <section class="table-shell">
        <div class="table-bar">
          <input
            class="input"
            style="max-width: 300px"
            placeholder="Filter by hostname, workload, or IP…"
            value={search}
            onInput={(e: Event) => search.set((e.target as HTMLInputElement).value)}
          />
          <div class="pills">
            <button
              type="button"
              class={() => (authFilter() === "all" ? "pill active" : "pill")}
              onClick={() => authFilter.set("all")}
            >
              All
            </button>
            <button
              type="button"
              class={() => (authFilter() === "sso" ? "pill active" : "pill")}
              onClick={() => authFilter.set("sso")}
            >
              Authelia SSO
            </button>
            <button
              type="button"
              class={() => (authFilter() === "public" ? "pill active" : "pill")}
              onClick={() => authFilter.set("public")}
            >
              Public
            </button>
          </div>
        </div>

        <table>
          <thead>
            <tr>
              <th>Public HTTPS URL</th>
              <th>Workload</th>
              <th>Upstream</th>
              <th>Access Policy</th>
              <th>State</th>
              <th style="width: 150px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<PublishedRoute>
              each={filtered}
              by={(r) => {
                const wkState = r.workload_id
                  ? workloads().find((w) => w.id === r.workload_id)?.state ?? ""
                  : "";
                return `${r.hostname}:${r.enabled}:${r.protect_sso}:${r.workload_id ?? ""}:${r.upstream_scheme}:${r.upstream_host}:${r.upstream_port}:${r.tls_internal}:${r.tls_insecure_skip_verify}:${Boolean(r.wake_on_http)}:${r.idle_sleep_mins ?? 0}:${wkState}:${status().klyro_domain ?? ""}:${(status().cookie_domains ?? []).join(",")}:${isAdmin()}`;
              }}
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">No published HTTPS routes.</div>
                  </td>
                </tr>
              }
            >
              {(r) => (
                <tr>
                  <td>
                    <div class="row" style="gap: 8px; flex-wrap: nowrap">
                      <a
                        href={`https://${r.hostname}`}
                        target="_blank"
                        rel="noopener noreferrer"
                        class="mono"
                        style="font-weight: 700; color: var(--text); text-decoration: none; display: inline-flex; align-items: center; gap: 5px"
                      >
                        <span>{r.hostname}</span>
                        <ExternalLink size={12} color="#b4a7e8" />
                      </a>
                      <CopyChip value={`https://${r.hostname}`} label="" quiet />
                    </div>
                  </td>
                  <td>
                    {r.workload_id ? (
                      <Link
                        href={`/workloads/${encodeURIComponent(r.workload_id)}`}
                        class="badge badge-accent mono"
                        style="text-decoration: none"
                      >
                        {r.workload_id}
                      </Link>
                    ) : (
                      <span class="panel-sub">—</span>
                    )}
                  </td>
                  <td class="mono">
                    {`${r.upstream_scheme}://${r.upstream_host}:${r.upstream_port}`}
                  </td>
                  <td>
                    <div class="row" style="gap: 6px">
                      <button
                        type="button"
                        class={r.protect_sso ? "badge badge-accent" : "badge badge-sage"}
                        style="border: none; cursor: pointer"
                        title={isAdmin() ? "Click to toggle Authelia SSO protection" : undefined}
                        disabled={() => !isAdmin()}
                        onClick={() => void handleToggle(r, { protect_sso: !r.protect_sso })}
                      >
                        {r.protect_sso ? <ShieldCheck size={12} /> : <Shield size={12} />}
                        <span>{r.protect_sso ? "Authelia SSO" : "Public"}</span>
                      </button>
                      {(() => {
                        const warn = analyzeDomainSetup(r.hostname, r.protect_sso, status());
                        if (!warn || warn.severity !== "sso-mismatch") return null;
                        return (
                          <button
                            type="button"
                            class="badge badge-peach"
                            style="border: none; cursor: pointer"
                            title={`${warn.title} — click Edit for setup instructions`}
                            onClick={() => openEditModal(r)}
                          >
                            <AlertTriangle size={11} />
                            <span>SSO setup needed</span>
                          </button>
                        );
                      })()}
                    </div>
                  </td>
                  <td>
                    <div class="row" style="gap: 6px; flex-wrap: wrap">
                      <span class={r.enabled ? "badge badge-sage" : "badge badge-muted"}>
                        <span class={r.enabled ? "dot dot-sage" : "dot dot-dim"} />
                        <span>{r.enabled ? "Active" : "Paused"}</span>
                      </span>
                      {r.wake_on_http ? (
                        <span
                          class="badge badge-accent"
                          title="Auto-wakes linked workload on HTTP request"
                        >
                          <Moon size={11} />
                          <span>
                            {r.idle_sleep_mins ? `Sleepy (${r.idle_sleep_mins}m)` : "Wake-on-HTTP"}
                          </span>
                        </span>
                      ) : null}
                      {r.workload_id &&
                      workloads().find((w) => w.id === r.workload_id)?.state === "sleeping" ? (
                        <span class="badge badge-peach">Sleeping</span>
                      ) : null}
                    </div>
                  </td>
                  <td>
                    <Show when={isAdmin}>
                      {() => (
                        <div class="row" style="justify-content: flex-end; gap: 6px; flex-wrap: nowrap">
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            onClick={() => void handleToggle(r, { enabled: !r.enabled })}
                          >
                            {r.enabled ? "Pause" : "Enable"}
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            onClick={() => openEditModal(r)}
                          >
                            Edit
                          </button>
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            style="color: var(--rose)"
                            title="Unpublish route"
                            onClick={() => void handleDelete(r)}
                          >
                            <Trash2 size={14} />
                          </button>
                        </div>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      <PublishRouteModal draft={draft} />

      {/* Default Workload Base Domain Modal */}
      <Modal open={baseModalOpen} onOpenChange={(v) => baseModalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleSaveBaseDomain(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Default Workload Base Domain</h2>
                <p class="panel-sub">Leave blank to inherit the panel&apos;s root domain.</p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => baseModalOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field">
              <label class="field-label">Workload Base Domain (optional)</label>
              <input
                class="input mono"
                placeholder={() =>
                  status().klyro_domain ? "e.g. apps.otherdomain.com" : "e.g. apps.example.com"
                }
                value={customBaseInput}
                onInput={(e: Event) =>
                  customBaseInput.set((e.target as HTMLInputElement).value)
                }
              />
            </div>

            <Show when={() => baseDomainWarning() !== null}>
              {() => {
                const w = baseDomainWarning()!;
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
                  </div>
                );
              }}
            </Show>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => baseModalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={baseBusy}>
                {() => (baseBusy() ? "Saving…" : "Save Base Domain")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

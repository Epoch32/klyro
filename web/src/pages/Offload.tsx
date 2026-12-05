import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Modal } from "../components/Modal";
import { Cloud, Plus, Shield, Trash2 } from "lucide-react";
import { api, type OffloadProvider, type OffloadRouteInfo } from "../api";
import { askConfirm } from "../components/ConfirmDialog";
import { isAdmin, offloads, refreshCore, totalMonthlyCap, totalMonthlySpend } from "../store";

const PROVIDER_PRESETS = [
  {
    id: "r2",
    label: "Cloudflare R2",
    endpoint: "https://<account-id>.r2.cloudflarestorage.com",
    region: "auto"
  },
  {
    id: "b2",
    label: "Backblaze B2",
    endpoint: "https://s3.us-west-004.backblazeb2.com",
    region: "us-west-004"
  },
  {
    id: "aws",
    label: "AWS S3",
    endpoint: "https://s3.us-east-1.amazonaws.com",
    region: "us-east-1"
  },
  {
    id: "minio",
    label: "MinIO / Self-Hosted",
    endpoint: "http://10.0.0.50:9000",
    region: "us-east-1"
  }
];

export function OffloadPage() {
  // Add Provider modal
  const provOpen = signal(false);
  const provPreset = signal("r2");
  const provId = signal("");
  const provEndpoint = signal("https://<account-id>.r2.cloudflarestorage.com");
  const provRegion = signal("auto");
  const provAccess = signal("");
  const provSecret = signal("");

  // Add Offload Route modal
  const routeOpen = signal(false);
  const routeId = signal("");
  const routeEngine = signal("s3");
  const routeProvider = signal("");
  const routeBucket = signal("");
  const routeCache = signal("250GiB");
  const routeMode = signal("tier");
  const routeBudget = signal("10");
  const routeEgress = signal("500");
  const routeCapAction = signal("fallback_local");

  const busy = signal(false);

  function selectPreset(id: string) {
    provPreset.set(id);
    const p = PROVIDER_PRESETS.find((x) => x.id === id);
    if (p) {
      provEndpoint.set(p.endpoint);
      provRegion.set(p.region);
      if (!provId()) provId.set(`${p.id}_primary`);
    }
  }

  async function handleAddProvider(e: Event) {
    e.preventDefault();
    const id = provId().trim();
    if (!id) {
      toast.error("Provider ID is required");
      return;
    }
    busy.set(true);
    try {
      const res = await api.createProvider({
        id,
        endpoint: provEndpoint().trim(),
        region: provRegion().trim() || "auto",
        access_key: provAccess().trim(),
        secret_key: provSecret().trim()
      });
      provOpen.set(false);
      provId.set("");
      provAccess.set("");
      provSecret.set("");
      await refreshCore();
      toast.success(`Added provider '${res.id}' (credentials sealed at ${res.vault_uri})`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to add provider");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteProvider(id: string) {
    const ok = await askConfirm({
      title: `Remove cloud provider '${id}'?`,
      description: "Any offload routes referencing this provider will stop syncing to cloud storage.",
      confirmLabel: "Remove Provider",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteProvider(id);
      await refreshCore();
      toast.info(`Removed provider '${id}'`);
    } catch (err: any) {
      toast.error(err?.message || `Failed to remove provider '${id}'`);
    }
  }

  async function handleAddRoute(e: Event) {
    e.preventDefault();
    const id = routeId().trim();
    const providerId = routeProvider().trim() || offloads().providers[0]?.id || "";
    if (!id || !providerId) {
      toast.error("Route ID and an existing provider are required");
      return;
    }
    busy.set(true);
    try {
      await api.createOffload({
        id,
        engine: routeEngine(),
        provider_id: providerId,
        bucket: routeBucket().trim() || id,
        cache_size: routeCache().trim() || "250GiB",
        mode: routeMode(),
        monthly_budget_usd: routeBudget().trim() ? Number(routeBudget()) : null,
        max_egress_gb_month: routeEgress().trim() ? Number(routeEgress()) : null,
        on_budget_exceeded: routeCapAction()
      });
      routeOpen.set(false);
      routeId.set("");
      routeBucket.set("");
      await refreshCore();
      toast.success(`Created offload route '${id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create offload route");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteRoute(id: string) {
    const ok = await askConfirm({
      title: `Remove offload route '${id}'?`,
      description: "Deletes this cloud tiering/spillover policy from Raft cluster state.",
      confirmLabel: "Remove Route",
      danger: true
    });
    if (!ok) return;
    try {
      await api.deleteOffload(id);
      await refreshCore();
      toast.info(`Removed offload route '${id}'`);
    } catch (err: any) {
      toast.error(err?.message || `Failed to remove offload route '${id}'`);
    }
  }

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Cloud Offload</h1>
          <p class="page-subtitle">
            Transparent cloud tiering, GPU transcode spillover, and hard monthly spend guardrails.
          </p>
        </div>
        <div class="row">
          <span class="badge badge-accent mono">
            {() =>
              `$${totalMonthlySpend().toFixed(2)} / ${
                totalMonthlyCap() > 0 ? `$${totalMonthlyCap().toFixed(2)} cap` : "uncapped"
              }`
            }
          </span>
          <Show when={isAdmin}>
            {() => (
              <>
                <button type="button" class="btn" onClick={() => provOpen.set(true)}>
                  <Plus size={14} />
                  <span>Add Provider</span>
                </button>
                <button
                  type="button"
                  class="btn btn-primary"
                  onClick={() => {
                    if (!routeProvider() && offloads().providers[0]) {
                      routeProvider.set(offloads().providers[0]!.id);
                    }
                    routeOpen.set(true);
                  }}
                >
                  <Plus size={14} />
                  <span>New Offload Route</span>
                </button>
              </>
            )}
          </Show>
        </div>
      </header>

      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <Cloud size={15} />
            <span class="panel-title">Offload Routes &amp; Budget Guardrails</span>
          </div>
          <span class="panel-sub mono">{() => `${offloads().routes.length} route(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Route</th>
              <th>Engine &amp; Policy</th>
              <th>Budget Utilization</th>
              <th>Egress</th>
              <th>Cap Policy</th>
              <th style="width: 72px" />
            </tr>
          </thead>
          <tbody>
            <For<OffloadRouteInfo>
              each={() => offloads().routes}
              by={(r) => r.id}
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">
                      No cloud offload routes configured — add a provider first, then create a
                      cost-capped route.
                    </div>
                  </td>
                </tr>
              }
            >
              {(r) => {
                const cap = r.monthly_budget_usd ?? 0;
                const pct = cap > 0 ? Math.min(100, Math.round((r.monthly_spend_usd / cap) * 100)) : 0;
                const tone = pct >= 90 ? "rose" : pct >= 70 ? "peach" : "accent";
                return (
                  <tr>
                    <td>
                      <div class="mono" style="font-weight: 700">
                        {r.id}
                      </div>
                      <div class="panel-sub mono">{`${r.requests} req(s)`}</div>
                    </td>
                    <td>
                      <span class="badge badge-accent">{r.engine}</span>
                      <span class="panel-sub mono" style="margin-left: 8px">
                        {r.mode}
                      </span>
                    </td>
                    <td style="min-width: 190px">
                      <div class="meter-label mono">
                        <span>{`$${r.monthly_spend_usd.toFixed(2)}`}</span>
                        <span>{cap > 0 ? `/ $${cap.toFixed(2)}` : "uncapped"}</span>
                      </div>
                      {cap > 0 ? (
                        <div class="meter">
                          <div class={`meter-fill ${tone}`} style={`width: ${Math.max(pct, r.monthly_spend_usd > 0 ? 4 : 0)}%`} />
                        </div>
                      ) : null}
                    </td>
                    <td class="mono">
                      {r.max_egress_gb_month != null
                        ? `${r.monthly_egress_gb.toFixed(1)} / ${r.max_egress_gb_month} GB`
                        : `${r.monthly_egress_gb.toFixed(1)} GB`}
                    </td>
                    <td class="mono">{r.on_budget_exceeded}</td>
                    <td>
                      <Show when={isAdmin}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            style="color: var(--rose)"
                            title="Delete route"
                            onClick={() => void handleDeleteRoute(r.id)}
                          >
                            <Trash2 size={14} />
                          </button>
                        )}
                      </Show>
                    </td>
                  </tr>
                );
              }}
            </For>
          </tbody>
        </table>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <Shield size={15} />
            <span class="panel-title">Cloud Providers (Credentials Sealed in Vault)</span>
          </div>
          <span class="panel-sub mono">{() => `${offloads().providers.length} provider(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Provider ID</th>
              <th>Kind</th>
              <th>Endpoint / Target</th>
              <th style="width: 72px" />
            </tr>
          </thead>
          <tbody>
            <For<OffloadProvider>
              each={() => offloads().providers}
              by={(p) => p.id}
              fallback={
                <tr>
                  <td colSpan={4}>
                    <div class="empty">
                      No cloud providers registered — click <strong>Add Provider</strong> to connect
                      Cloudflare R2, Backblaze B2, AWS S3, or MinIO.
                    </div>
                  </td>
                </tr>
              }
            >
              {(p) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {p.id}
                  </td>
                  <td>
                    <span class="badge badge-muted">{p.kind}</span>
                  </td>
                  <td class="mono">{p.target}</td>
                  <td>
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          style="color: var(--rose)"
                          title="Delete provider"
                          onClick={() => void handleDeleteProvider(p.id)}
                        >
                          <Trash2 size={14} />
                        </button>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      {/* Add Provider Dialog with Presets */}
      <Modal open={provOpen} onOpenChange={(v) => provOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleAddProvider(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Add Cloud Provider</h2>
                <p class="panel-sub">
                  Pick a provider preset — access keys are encrypted with AES-256-GCM inside Nexus Vault.
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => provOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="pills">
              {PROVIDER_PRESETS.map((p) => (
                <button
                  type="button"
                  class={() => (provPreset() === p.id ? "pill active" : "pill")}
                  onClick={() => selectPreset(p.id)}
                >
                  {p.label}
                </button>
              ))}
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Provider ID</label>
                <input
                  class="input mono"
                  placeholder="r2_primary"
                  value={provId}
                  onInput={(e: Event) => provId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Region</label>
                <input
                  class="input mono"
                  placeholder="auto"
                  value={provRegion}
                  onInput={(e: Event) => provRegion.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="field">
              <label class="field-label">S3-Compatible Endpoint URL</label>
              <input
                class="input mono"
                value={provEndpoint}
                onInput={(e: Event) => provEndpoint.set((e.target as HTMLInputElement).value)}
              />
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Access Key ID</label>
                <input
                  class="input mono"
                  placeholder="AKIA…"
                  value={provAccess}
                  onInput={(e: Event) => provAccess.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Secret Access Key</label>
                <input
                  class="input mono"
                  type="password"
                  placeholder="••••••••"
                  value={provSecret}
                  onInput={(e: Event) => provSecret.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => provOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Sealing…" : "Save & Seal in Vault")}
              </button>
            </div>
          </form>
        )}
      </Modal>

      {/* New Offload Route Dialog */}
      <Modal open={routeOpen} onOpenChange={(v) => routeOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleAddRoute(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">New Offload Route</h2>
                <p class="panel-sub">
                  Bind a transparent S3 or Media offload route with hard monthly cost &amp; egress caps.
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => routeOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Route ID</label>
                <input
                  class="input mono"
                  placeholder="media_archive"
                  value={routeId}
                  onInput={(e: Event) => routeId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Engine</label>
                <select
                  class="input"
                  value={routeEngine}
                  onChange={(e: Event) => routeEngine.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="s3">S3 Gateway &amp; Tiering</option>
                  <option value="media">Media GPU Transcode</option>
                </select>
              </div>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Provider</label>
                <select
                  class="input mono"
                  value={routeProvider}
                  onChange={(e: Event) => routeProvider.set((e.target as HTMLSelectElement).value)}
                >
                  <For<OffloadProvider> each={() => offloads().providers} by={(p) => p.id}>
                    {(p) => <option value={p.id}>{`${p.id} (${p.kind})`}</option>}
                  </For>
                </select>
              </div>
              <div class="field">
                <label class="field-label">Bucket / Target</label>
                <input
                  class="input mono"
                  placeholder="nexus-cold-archive"
                  value={routeBucket}
                  onInput={(e: Event) => routeBucket.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="field-row">
              <div class="field">
                <label class="field-label">Monthly Cap (USD)</label>
                <input
                  class="input mono"
                  type="number"
                  min={0}
                  step="1"
                  value={routeBudget}
                  onInput={(e: Event) => routeBudget.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Max Egress (GB/mo)</label>
                <input
                  class="input mono"
                  type="number"
                  min={0}
                  step="10"
                  value={routeEgress}
                  onInput={(e: Event) => routeEgress.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">On Cap Exceeded</label>
                <select
                  class="input"
                  value={routeCapAction}
                  onChange={(e: Event) =>
                    routeCapAction.set((e.target as HTMLSelectElement).value)
                  }
                >
                  <option value="fallback_local">Fallback Local</option>
                  <option value="reject">Reject (503)</option>
                  <option value="alert_only">Alert Only</option>
                </select>
              </div>
            </div>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => routeOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Saving…" : "Create Offload Route")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}

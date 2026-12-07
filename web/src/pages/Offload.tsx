import { computed, For, Show, signal } from "@epoch32/visage";
import { Tabs, toast } from "@epoch32/visage/ui";
import {
  Cloud,
  Database,
  HardDrive,
  KeyRound,
  Layers,
  Plus,
  RotateCw,
  Shield,
  SlidersHorizontal,
  Trash2,
  Zap
} from "lucide-react";
import { api, type OffloadProvider, type OffloadRouteInfo } from "../api";
import { askConfirm } from "../components/ConfirmDialog";
import { CopyChip } from "../components/CopyChip";
import {
  fmtMem,
  isAdmin,
  offloads,
  refreshCore,
  totalMonthlyCap,
  totalMonthlySpend
} from "../store";
import { createUrlTab } from "../utils/urlTab";
import { BackupsPanel } from "./offload/BackupsPanel";
import { BucketBrowserModal } from "./offload/BucketBrowserModal";
import { CloudMountsPanel } from "./offload/CloudMountsPanel";
import { AddOffloadRouteModal, AddProviderModal } from "./offload/OffloadCreateModals";
import { RouteKeysModal } from "./offload/RouteKeysModal";

export function OffloadPage() {
  const { tab: activeTab, setTab: setActiveTab } = createUrlTab("routes", [
    "routes",
    "mounts",
    "backups"
  ]);
  const provOpen = signal(false);
  const editingProv = signal<OffloadProvider | null>(null);
  const routeOpen = signal(false);
  const keysRouteId = signal<string | null>(null);
  const browseRouteId = signal<string | null>(null);
  const testingProv = signal<string | null>(null);

  const cacheHitRate = computed(() => {
    const c = offloads().cache;
    if (!c) return null;
    const total = c.hits + c.misses;
    if (total === 0) return null;
    return Math.round((c.hits / total) * 100);
  });

  async function handleTestProvider(id: string) {
    testingProv.set(id);
    try {
      const res = await api.testProvider(id);
      if (res.ok) {
        toast.success(`${id}: ${res.message}`);
      } else {
        toast.error(`${id}: ${res.message}`);
      }
      await refreshCore();
    } catch (err: any) {
      toast.error(err?.message || `Connectivity test failed for '${id}'`);
      await refreshCore();
    } finally {
      testingProv.set(null);
    }
  }

  async function handleDeleteProvider(id: string) {
    const ok = await askConfirm({
      title: `Remove cloud provider '${id}'?`,
      description:
        "Any offload routes referencing this provider will stop syncing to cloud storage.",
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

  async function handleResetSpend(id: string) {
    const ok = await askConfirm({
      title: `Reset spend counter for '${id}'?`,
      description: "Resets this route's recorded monthly USD spend and egress counters back to zero.",
      confirmLabel: "Reset Counters"
    });
    if (!ok) return;
    try {
      await api.resetOffloadSpend(id);
      await refreshCore();
      toast.info(`Reset spend counters for '${id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to reset counters");
    }
  }

  return (
    <>
      <header class="page-top">
        <div>
          <h1 class="page-title">Cloud Offload</h1>
          <p class="page-subtitle">
            Transparent NVMe-cached S3 gateway on s3.offload.klyro:9000, client-side encryption, and
            persistent monthly spend guardrails.
          </p>
        </div>
        <Show when={isAdmin}>
          {() => (
            <div class="row">
              <button
                type="button"
                class="btn"
                onClick={() => {
                  editingProv.set(null);
                  provOpen.set(true);
                }}
              >
                <Plus size={14} />
                <span>Add Provider</span>
              </button>
              <button
                type="button"
                class="btn btn-primary"
                onClick={() => routeOpen.set(true)}
              >
                <Plus size={14} />
                <span>New Offload Route</span>
              </button>
            </div>
          )}
        </Show>
      </header>

      <section class="stat-strip">
        <div class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Monthly Spend</span>
            <Cloud size={14} color="#b4a7e8" />
          </div>
          <span class="stat-val mono">{() => `$${totalMonthlySpend().toFixed(2)}`}</span>
          <span class="stat-hint mono">
            {() =>
              totalMonthlyCap() > 0
                ? `Hard cap $${totalMonthlyCap().toFixed(2)}`
                : offloads().month_key || "Current month"
            }
          </span>
        </div>

        <div class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">NVMe S3 Cache</span>
            <HardDrive size={14} color="#9ed1b2" />
          </div>
          <span class="stat-val mono">
            {() => (cacheHitRate() !== null ? `${cacheHitRate()}% hit` : fmtMem(offloads().cache?.used_bytes ?? 0))}
          </span>
          <span class="stat-hint mono">
            {() =>
              offloads().cache
                ? `${fmtMem(offloads().cache!.used_bytes)} / ${fmtMem(offloads().cache!.max_bytes)}`
                : "Local LRU tier"
            }
          </span>
        </div>

        <div class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Active Routes</span>
            <Layers size={14} color="#e8c49e" />
          </div>
          <span class="stat-val mono">{() => offloads().routes.length}</span>
          <span class="stat-hint mono">
            <CopyChip value={offloads().s3_gateway_endpoint || "http://s3.offload.klyro:9000"} />
          </span>
        </div>

        <div class="stat-tile">
          <div class="row" style="justify-content: space-between">
            <span class="stat-label">Cloud Providers</span>
            <Shield size={14} color="#b4a7e8" />
          </div>
          <span class="stat-val mono">{() => offloads().providers.length}</span>
          <span class="stat-hint">Credentials sealed in Vault</span>
        </div>
      </section>

      <Tabs
        value={activeTab}
        onValueChange={(v) => setActiveTab(v)}
        listClass="v-tabs-list"
        triggerClass="v-tab-trigger"
        contentClass="v-tab-content"
        items={[
          {
            value: "routes",
            label: "Routes & Providers",
            content: () => (
              <div style="display: flex; flex-direction: column; gap: 18px">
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
              <th>Bucket</th>
              <th>Engine</th>
              <th>Stored</th>
              <th>Requests</th>
              <th>Budget Utilization</th>
              <th>Egress</th>
              <th>Cap Policy</th>
              <th style="width: 170px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<OffloadRouteInfo>
              each={() => offloads().routes}
              by={(r) =>
                `${r.id}:${r.requests}:${r.monthly_spend_usd}:${r.stored_bytes ?? 0}`
              }
              fallback={
                <tr>
                  <td colSpan={9}>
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
                const pct =
                  cap > 0 ? Math.min(100, Math.round((r.monthly_spend_usd / cap) * 100)) : 0;
                const tone = pct >= 90 ? "rose" : pct >= 70 ? "peach" : "accent";
                const isS3 = r.engine === "s3";
                return (
                  <tr>
                    <td class="mono" style="font-weight: 700">
                      {r.id}
                    </td>
                    <td class="mono panel-sub">{r.bucket || "—"}</td>
                    <td>
                      <span class="badge badge-accent">{r.engine}</span>
                    </td>
                    <td class="mono">
                      {r.stored_bytes ? fmtMem(r.stored_bytes) : "—"}
                    </td>
                    <td class="mono">{r.requests}</td>
                    <td style="min-width: 185px">
                      <div class="meter-label mono">
                        <span>{`$${r.monthly_spend_usd.toFixed(2)}`}</span>
                        <span>{cap > 0 ? `/ $${cap.toFixed(2)}` : "uncapped"}</span>
                      </div>
                      {cap > 0 ? (
                        <div class="meter">
                          <div
                            class={`meter-fill ${tone}`}
                            style={`width: ${Math.max(pct, r.monthly_spend_usd > 0 ? 4 : 0)}%`}
                          />
                        </div>
                      ) : null}
                      {(r.projected_monthly_storage_usd ?? 0) >= 0.005 ? (
                        <div class="panel-sub mono" style="font-size: 11px; margin-top: 3px">
                          {`~$${(r.projected_monthly_storage_usd ?? 0).toFixed(2)}/mo storage`}
                        </div>
                      ) : null}
                    </td>
                    <td class="mono">
                      {r.max_egress_gb_month != null
                        ? `${r.monthly_egress_gb.toFixed(2)} / ${r.max_egress_gb_month} GB`
                        : `${r.monthly_egress_gb.toFixed(2)} GB`}
                    </td>
                    <td class="mono">{r.on_budget_exceeded}</td>
                    <td>
                      <div class="row" style="justify-content: flex-end; gap: 4px; flex-wrap: nowrap">
                        {isS3 && isAdmin() ? (
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            title="Local S3 credentials & setup"
                            onClick={() => keysRouteId.set(r.id)}
                          >
                            <KeyRound size={14} />
                          </button>
                        ) : null}
                        {isS3 ? (
                          <button
                            type="button"
                            class="btn btn-ghost btn-icon"
                            title="Browse bucket objects & NVMe cache"
                            onClick={() => browseRouteId.set(r.id)}
                          >
                            <Database size={14} />
                          </button>
                        ) : null}
                        <Show when={isAdmin}>
                          {() => (
                            <>
                              <button
                                type="button"
                                class="btn btn-ghost btn-icon"
                                title="Reset monthly spend counter"
                                onClick={() => void handleResetSpend(r.id)}
                              >
                                <RotateCw size={13} />
                              </button>
                              <button
                                type="button"
                                class="btn btn-ghost btn-icon"
                                style="color: var(--rose)"
                                title="Delete route"
                                onClick={() => void handleDeleteRoute(r.id)}
                              >
                                <Trash2 size={14} />
                              </button>
                            </>
                          )}
                        </Show>
                      </div>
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
            <span class="panel-title">Cloud Providers</span>
          </div>
          <span class="panel-sub mono">{() => `${offloads().providers.length} provider(s)`}</span>
        </div>
        <table>
          <thead>
            <tr>
              <th>Provider ID</th>
              <th>Kind</th>
              <th>Endpoint / Target</th>
              <th>Circuit &amp; Latency</th>
              <th style="width: 210px; text-align: right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <For<OffloadProvider>
              each={() => offloads().providers}
              by={(p) =>
                `${p.id}:${p.target}:${p.region ?? ""}:${p.force_path_style ?? ""}:${p.health?.healthy}:${p.health?.tested}:${Math.round(p.health?.ema_rtt_ms ?? 0)}`
              }
              fallback={
                <tr>
                  <td colSpan={5}>
                    <div class="empty">
                      {"No cloud providers registered — click "}
                      <strong>Add Provider</strong>
                      {" to connect Cloudflare R2, Backblaze B2, AWS S3, or MinIO."}
                    </div>
                  </td>
                </tr>
              }
            >
              {(p) => {
                const h = p.health;
                return (
                  <tr>
                    <td class="mono" style="font-weight: 700">
                      {p.id}
                    </td>
                    <td>
                      <span class="badge badge-muted">{p.kind}</span>
                    </td>
                    <td class="mono">{p.target}</td>
                    <td>
                      {h?.circuit_open ? (
                        <span class="badge badge-rose">
                          <span class="dot dot-rose" />
                          <span>Circuit Open</span>
                        </span>
                      ) : h?.tested ? (
                        <span class="badge badge-sage mono">
                          <span class="dot dot-sage" />
                          <span>
                            {h.ema_rtt_ms !== null
                              ? `Healthy (${Math.round(h.ema_rtt_ms)} ms)`
                              : "Healthy"}
                          </span>
                        </span>
                      ) : (
                        <span class="badge badge-muted">Untested</span>
                      )}
                    </td>
                    <td>
                      <Show when={isAdmin}>
                        {() => (
                          <div class="row" style="justify-content: flex-end; gap: 6px; flex-wrap: nowrap">
                            <button
                              type="button"
                              class="btn btn-sm"
                              disabled={() => testingProv() === p.id}
                              onClick={() => void handleTestProvider(p.id)}
                            >
                              <Zap size={12} />
                              <span>{() => (testingProv() === p.id ? "Testing…" : "Test")}</span>
                            </button>
                            {p.kind === "s3" ? (
                              <button
                                type="button"
                                class="btn btn-sm"
                                title="Edit provider settings"
                                onClick={() => {
                                  editingProv.set(p);
                                  provOpen.set(true);
                                }}
                              >
                                <SlidersHorizontal size={12} />
                                <span>Edit</span>
                              </button>
                            ) : null}
                            <button
                              type="button"
                              class="btn btn-ghost btn-icon"
                              style="color: var(--rose)"
                              title="Delete provider"
                              onClick={() => void handleDeleteProvider(p.id)}
                            >
                              <Trash2 size={14} />
                            </button>
                          </div>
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
              </div>
            )
          },
          {
            value: "mounts",
            label: "Cloud Mounts",
            content: () => <CloudMountsPanel />
          },
          {
            value: "backups",
            label: "Backups & Schedules",
            content: () => <BackupsPanel />
          }
        ]}
      />

      <AddProviderModal open={provOpen} editing={editingProv} />
      <AddOffloadRouteModal open={routeOpen} />
      <RouteKeysModal routeId={keysRouteId} onClose={() => keysRouteId.set(null)} />
      <BucketBrowserModal routeId={browseRouteId} onClose={() => browseRouteId.set(null)} />
    </>
  );
}

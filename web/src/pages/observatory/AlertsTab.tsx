import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Bell, Plus, RefreshCw, Send, Trash2 } from "lucide-react";
import {
  alertsApi,
  type AlertEvent,
  type AlertRulesConfig,
  type AlertSeverity,
  type AlertsOverview,
  type NotificationChannelView
} from "../../api/alerts";
import { askConfirm } from "../../components/ConfirmDialog";
import { fmtAgo, isAdmin } from "../../store";
import { AlertChannelModal } from "./AlertChannelModal";

function sevBadgeClass(sev: AlertSeverity): string {
  if (sev === "critical") return "badge badge-rose";
  if (sev === "warning") return "badge badge-warn";
  return "badge badge-ok";
}

function providerLabel(kind: NotificationChannelView["kind"]): string {
  switch (kind) {
    case "discord":
      return "Discord";
    case "ntfy":
      return "ntfy";
    case "gotify":
      return "Gotify";
    case "telegram":
      return "Telegram";
    case "slack":
      return "Slack";
    case "webhook":
      return "Webhook";
  }
}

export function AlertsTab() {
  const overview = signal<AlertsOverview | null>(null);
  const loading = signal(true);
  const savingRules = signal(false);
  const testingId = signal<string | null>(null);
  const modalOpen = signal(false);
  const editingChannel = signal<NotificationChannelView | null>(null);

  const rulesEnabled = signal(true);
  const cooldownMins = signal(30);
  const quietEnabled = signal(false);
  const quietStart = signal(23);
  const quietEnd = signal(7);
  const tempWarn = signal(85);
  const diskWarn = signal(90);
  const upsAlerts = signal(true);
  const storageAlerts = signal(true);
  const backupAlerts = signal(true);
  const workloadAlerts = signal(true);
  const budgetAlerts = signal(true);

  function syncRulesForm(r: AlertRulesConfig) {
    rulesEnabled.set(r.enabled);
    cooldownMins.set(r.cooldown_minutes);
    quietEnabled.set(r.quiet_hours_enabled);
    quietStart.set(r.quiet_start_hour);
    quietEnd.set(r.quiet_end_hour);
    tempWarn.set(r.temp_warn_c);
    diskWarn.set(r.disk_usage_warn_pct);
    upsAlerts.set(r.ups_alerts);
    storageAlerts.set(r.storage_health_alerts);
    backupAlerts.set(r.backup_failure_alerts);
    workloadAlerts.set(r.workload_crash_alerts);
    budgetAlerts.set(r.budget_alerts);
  }

  async function refresh() {
    loading.set(true);
    try {
      const ov = await alertsApi.overview();
      overview.set(ov);
      syncRulesForm(ov.rules);
    } catch (err: any) {
      toast.error(err?.message || "Failed to load alerts");
    } finally {
      loading.set(false);
    }
  }

  async function saveRules(e: Event) {
    e.preventDefault();
    savingRules.set(true);
    try {
      const res = await alertsApi.updateRules({
        enabled: rulesEnabled(),
        cooldown_minutes: cooldownMins(),
        quiet_hours_enabled: quietEnabled(),
        quiet_start_hour: quietStart(),
        quiet_end_hour: quietEnd(),
        temp_warn_c: tempWarn(),
        disk_usage_warn_pct: diskWarn(),
        ups_alerts: upsAlerts(),
        storage_health_alerts: storageAlerts(),
        backup_failure_alerts: backupAlerts(),
        workload_crash_alerts: workloadAlerts(),
        budget_alerts: budgetAlerts()
      });
      syncRulesForm(res.rules);
      toast.success("Saved alert rules");
    } catch (err: any) {
      toast.error(err?.message || "Failed to save alert rules");
    } finally {
      savingRules.set(false);
    }
  }

  async function handleTest(ch: NotificationChannelView) {
    testingId.set(ch.id);
    try {
      const res = await alertsApi.testChannel(ch.id);
      toast.success(res.message);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || `Test failed for '${ch.name}'`);
      await refresh();
    } finally {
      testingId.set(null);
    }
  }

  async function handleDelete(ch: NotificationChannelView) {
    const ok = await askConfirm({
      title: `Delete channel '${ch.name}'?`,
      description: "Alerts will no longer be delivered to this destination.",
      confirmLabel: "Delete Channel",
      danger: true
    });
    if (!ok) return;
    try {
      await alertsApi.deleteChannel(ch.id);
      toast.info(`Deleted '${ch.name}'`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete channel");
    }
  }

  async function handleClearHistory() {
    try {
      await alertsApi.clearHistory();
      toast.info("Cleared alert history");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to clear alert history");
    }
  }

  void refresh();

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      {/* Notification Channels */}
      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 8px">
            <Bell size={16} />
            <div>
              <div class="panel-title">Notification Channels</div>
              <div class="panel-sub">
                Push alerts to Discord, ntfy, Gotify, Telegram, Slack, or custom webhooks (all secrets sealed in Vault)
              </div>
            </div>
          </div>
          <div class="row" style="gap: 8px">
            <button type="button" class="btn btn-sm" onClick={() => void refresh()}>
              <RefreshCw size={13} />
              <span>Refresh</span>
            </button>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => {
                    editingChannel.set(null);
                    modalOpen.set(true);
                  }}
                >
                  <Plus size={13} />
                  <span>Add Channel</span>
                </button>
              )}
            </Show>
          </div>
        </div>

        <Show
          when={() => (overview()?.channels.length ?? 0) > 0}
          fallback={
            <div class="empty">
              {() =>
                loading()
                  ? "Loading notification channels…"
                  : "No notification channels configured yet. Add Discord, ntfy, Gotify, Telegram, or Slack to receive proactive alerts."
              }
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Channel</th>
                    <th>Provider</th>
                    <th>Destination</th>
                    <th>Severity</th>
                    <th>Last Delivery</th>
                    <th style="text-align: right">Actions</th>
                  </tr>
                </thead>
                <tbody>
                  <For<NotificationChannelView>
                    each={() => overview()?.channels ?? []}
                    by={(ch) =>
                      `${ch.id}:${ch.name}:${ch.kind}:${ch.target_hint}:${ch.min_severity}:${ch.enabled}:${ch.last_sent_ms}:${ch.last_ok}`
                    }
                  >
                    {(ch) => (
                      <tr>
                        <td>
                          <div style="font-weight: 600">{ch.name}</div>
                          <div class="mono" style="font-size: 11px; color: var(--fg-muted)">
                            {ch.id}
                          </div>
                        </td>
                        <td>
                          <span class="badge">{providerLabel(ch.kind)}</span>
                        </td>
                        <td class="mono" style="font-size: 12px; color: var(--fg-muted)">
                          {ch.target_hint || "—"}
                        </td>
                        <td>
                          <span class={sevBadgeClass(ch.min_severity)}>{ch.min_severity}</span>
                          {!ch.enabled ? (
                            <span class="badge badge-muted" style="margin-left: 6px">
                              paused
                            </span>
                          ) : null}
                        </td>
                        <td style="font-size: 12px">
                          {ch.last_sent_ms ? (
                            <div>
                              <span class={ch.last_ok ? "badge badge-ok" : "badge badge-rose"}>
                                {ch.last_ok ? "Delivered" : "Failed"}
                              </span>
                              <span
                                class="mono"
                                style="margin-left: 6px; color: var(--fg-muted); font-size: 11px"
                              >
                                {fmtAgo(ch.last_sent_ms)}
                              </span>
                              {ch.last_error ? (
                                <div style="color: var(--err); font-size: 11px; margin-top: 2px">
                                  {ch.last_error}
                                </div>
                              ) : null}
                            </div>
                          ) : (
                            <span style="color: var(--fg-muted)">Never sent</span>
                          )}
                        </td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <div class="row" style="justify-content: flex-end; gap: 6px">
                                <button
                                  type="button"
                                  class="btn btn-sm"
                                  disabled={() => testingId() === ch.id}
                                  onClick={() => void handleTest(ch)}
                                >
                                  <Send size={12} />
                                  <span>{() => (testingId() === ch.id ? "Sending…" : "Test")}</span>
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-sm"
                                  onClick={() => {
                                    editingChannel.set(ch);
                                    modalOpen.set(true);
                                  }}
                                >
                                  Edit
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-sm btn-danger"
                                  onClick={() => void handleDelete(ch)}
                                >
                                  <Trash2 size={12} />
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
            </div>
          )}
        </Show>
      </section>

      {/* Alert Rules & Quiet Hours */}
      <Show when={isAdmin}>
        {() => (
          <section class="panel">
            <div class="panel-header">
              <div>
                <div class="panel-title">Alert Rules &amp; Quiet Hours</div>
                <div class="panel-sub">
                  Evaluated every 60 seconds plus immediate hooks on backup/restore and UPS shutdown events
                </div>
              </div>
            </div>
            <form
              style="display: flex; flex-direction: column; gap: 14px"
              onSubmit={(e: Event) => void saveRules(e)}
            >
              <label class="row" style="gap: 8px; cursor: pointer">
                <input
                  type="checkbox"
                  checked={rulesEnabled}
                  onChange={(e: Event) =>
                    rulesEnabled.set((e.target as HTMLInputElement).checked)
                  }
                />
                <span style="font-weight: 600">Enable automated alerting</span>
              </label>

              <div class="grid-2">
                <div class="field">
                  <label class="field-label">Temperature Warning Threshold (°C)</label>
                  <input
                    class="input mono"
                    type="number"
                    min="45"
                    max="115"
                    value={tempWarn}
                    onInput={(e: Event) =>
                      tempWarn.set(Number((e.target as HTMLInputElement).value) || 85)
                    }
                  />
                </div>
                <div class="field">
                  <label class="field-label">Filesystem Full Threshold (%)</label>
                  <input
                    class="input mono"
                    type="number"
                    min="50"
                    max="99"
                    value={diskWarn}
                    onInput={(e: Event) =>
                      diskWarn.set(Number((e.target as HTMLInputElement).value) || 90)
                    }
                  />
                </div>
              </div>

              <div class="grid-2">
                <div class="field">
                  <label class="field-label">Per-Alert Cooldown (minutes)</label>
                  <input
                    class="input mono"
                    type="number"
                    min="1"
                    max="1440"
                    value={cooldownMins}
                    onInput={(e: Event) =>
                      cooldownMins.set(Number((e.target as HTMLInputElement).value) || 30)
                    }
                  />
                </div>
                <div class="field">
                  <label class="field-label">Quiet Hours (UTC, Critical always delivers)</label>
                  <div class="row" style="gap: 8px; align-items: center">
                    <input
                      type="checkbox"
                      checked={quietEnabled}
                      onChange={(e: Event) =>
                        quietEnabled.set((e.target as HTMLInputElement).checked)
                      }
                    />
                    <input
                      class="input mono"
                      style="width: 72px"
                      type="number"
                      min="0"
                      max="23"
                      disabled={() => !quietEnabled()}
                      value={quietStart}
                      onInput={(e: Event) =>
                        quietStart.set(Number((e.target as HTMLInputElement).value) || 0)
                      }
                    />
                    <span style="color: var(--fg-muted)">to</span>
                    <input
                      class="input mono"
                      style="width: 72px"
                      type="number"
                      min="0"
                      max="23"
                      disabled={() => !quietEnabled()}
                      value={quietEnd}
                      onInput={(e: Event) =>
                        quietEnd.set(Number((e.target as HTMLInputElement).value) || 0)
                      }
                    />
                  </div>
                </div>
              </div>

              <div class="grid-2">
                <label class="row" style="gap: 8px; cursor: pointer">
                  <input
                    type="checkbox"
                    checked={upsAlerts}
                    onChange={(e: Event) =>
                      upsAlerts.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>UPS battery &amp; power-loss alerts</span>
                </label>
                <label class="row" style="gap: 8px; cursor: pointer">
                  <input
                    type="checkbox"
                    checked={storageAlerts}
                    onChange={(e: Event) =>
                      storageAlerts.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>ZFS pool health alerts</span>
                </label>
                <label class="row" style="gap: 8px; cursor: pointer">
                  <input
                    type="checkbox"
                    checked={backupAlerts}
                    onChange={(e: Event) =>
                      backupAlerts.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>Backup &amp; restore failure alerts</span>
                </label>
                <label class="row" style="gap: 8px; cursor: pointer">
                  <input
                    type="checkbox"
                    checked={workloadAlerts}
                    onChange={(e: Event) =>
                      workloadAlerts.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>Workload crash &amp; error alerts</span>
                </label>
                <label class="row" style="gap: 8px; cursor: pointer">
                  <input
                    type="checkbox"
                    checked={budgetAlerts}
                    onChange={(e: Event) =>
                      budgetAlerts.set((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span>Cloud offload budget alerts (85% / 100%)</span>
                </label>
              </div>

              <div class="row" style="justify-content: flex-end">
                <button type="submit" class="btn btn-primary" disabled={savingRules}>
                  {() => (savingRules() ? "Saving…" : "Save Rules")}
                </button>
              </div>
            </form>
          </section>
        )}
      </Show>

      {/* Alert History */}
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Recent Alerts</div>
            <div class="panel-sub">Last 200 triggered alerts and delivery outcomes</div>
          </div>
          <Show when={() => isAdmin() && (overview()?.history.length ?? 0) > 0}>
            {() => (
              <button type="button" class="btn btn-sm" onClick={() => void handleClearHistory()}>
                Clear History
              </button>
            )}
          </Show>
        </div>

        <Show
          when={() => (overview()?.history.length ?? 0) > 0}
          fallback={<div class="empty">No alerts have fired yet.</div>}
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Time</th>
                    <th>Severity</th>
                    <th>Category</th>
                    <th>Alert</th>
                    <th>Delivery</th>
                  </tr>
                </thead>
                <tbody>
                  <For<AlertEvent>
                    each={() => overview()?.history ?? []}
                    by={(ev) => `${ev.id}:${ev.ts_ms}:${ev.delivered_count}:${ev.failed_count}`}
                  >
                    {(ev) => (
                      <tr>
                        <td class="mono" style="font-size: 12px; white-space: nowrap">
                          {fmtAgo(ev.ts_ms)}
                        </td>
                        <td>
                          <span class={sevBadgeClass(ev.severity)}>{ev.severity}</span>
                        </td>
                        <td class="mono" style="font-size: 12px">
                          {ev.category}
                        </td>
                        <td>
                          <div style="font-weight: 600">{ev.title}</div>
                          <div style="font-size: 12px; color: var(--fg-muted)">{ev.message}</div>
                        </td>
                        <td style="font-size: 12px; white-space: nowrap">
                          {ev.suppressed_reason ? (
                            <span class="badge badge-muted">{ev.suppressed_reason}</span>
                          ) : ev.failed_count > 0 ? (
                            <span class="badge badge-warn">
                              {ev.delivered_count} ok · {ev.failed_count} failed
                            </span>
                          ) : (
                            <span class="badge badge-ok">{ev.delivered_count} delivered</span>
                          )}
                        </td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </div>
          )}
        </Show>
      </section>

      <AlertChannelModal
        open={modalOpen}
        editing={editingChannel}
        onClose={() => modalOpen.set(false)}
        onSaved={() => void refresh()}
      />
    </div>
  );
}

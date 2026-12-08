import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Radio, RefreshCw, Trash2 } from "lucide-react";
import {
  observatoryApi,
  type SyslogEntry,
  type SyslogStatus
} from "../../api/observatory";
import { CopyChip } from "../../components/CopyChip";
import { fmtAgo, isAdmin } from "../../store";
import { bindSelectValue } from "../../utils/selectSync";

function sevBadge(sev: number): string {
  if (sev <= 3) return "badge badge-rose";
  if (sev === 4) return "badge badge-peach";
  if (sev === 5) return "badge badge-accent";
  return "badge badge-muted";
}

export function SyslogTab() {
  const status = signal<SyslogStatus | null>(null);
  const entries = signal<SyslogEntry[]>([]);
  const loading = signal(true);
  const busy = signal(false);

  const enabled = signal(false);
  const udpPort = signal(5514);
  const bindAddr = signal("0.0.0.0");

  const search = signal("");
  const hostFilter = signal("");
  const sevFilter = signal("");

  const hostName = typeof window !== "undefined" ? window.location.hostname : "klyro";

  async function refresh(syncForm = false) {
    loading.set(true);
    try {
      const res = await observatoryApi.querySyslog({
        search: search(),
        host: hostFilter(),
        maxSeverity: sevFilter() === "" ? null : Number(sevFilter()),
        limit: 200
      });
      status.set(res.status);
      entries.set(res.entries);
      if (syncForm) {
        enabled.set(res.status.config.enabled);
        udpPort.set(res.status.config.udp_port);
        bindAddr.set(res.status.config.bind_addr);
      }
    } catch (err: any) {
      toast.error(err?.message || "Failed to load LAN syslog");
    } finally {
      loading.set(false);
    }
  }

  async function saveConfig(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      const res = await observatoryApi.updateSyslogConfig({
        enabled: enabled(),
        bind_addr: bindAddr().trim() || "0.0.0.0",
        udp_port: udpPort() || 5514,
        max_entries: status()?.config.max_entries ?? 2000
      });
      status.set(res.status);
      toast.success(
        enabled()
          ? `LAN Syslog UDP receiver active on port ${udpPort()}`
          : "LAN Syslog receiver stopped"
      );
      await refresh(false);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update syslog receiver");
    } finally {
      busy.set(false);
    }
  }

  async function handleClear() {
    busy.set(true);
    try {
      await observatoryApi.clearSyslog();
      entries.set([]);
      toast.info("Cleared syslog buffer");
    } catch (err: any) {
      toast.error(err?.message || "Failed to clear logs");
    } finally {
      busy.set(false);
    }
  }

  void refresh(true);

  return (
    <div style="display: flex; flex-direction: column; gap: 16px">
      <section class="panel" style="padding: 16px 18px">
        <div class="panel-header" style="margin-bottom: 12px">
          <div class="row" style="gap: 8px">
            <Radio size={15} color="#b4a7e8" />
            <div>
              <div class="panel-title">Built-in LAN Syslog Receiver (RFC 3164 / 5424)</div>
              <div class="panel-sub">Collect logs from switches, APs, routers, and servers directly into Klyro without Loki</div>
            </div>
          </div>
          <span
            class={() =>
              status()?.listening ? "badge badge-sage" : "badge badge-muted"
            }
          >
            {() =>
              status()?.listening
                ? `Listening UDP :${status()!.config.udp_port}`
                : "Stopped"
            }
          </span>
        </div>

        <Show when={() => Boolean(status()?.listen_error)}>
          {() => (
            <div class="panel-sub mono" style="color: var(--rose); margin-bottom: 10px">
              {() => status()!.listen_error!}
            </div>
          )}
        </Show>

        <form class="row" style="gap: 10px; flex-wrap: wrap; align-items: flex-end" onSubmit={(e: Event) => void saveConfig(e)}>
          <label class="row" style="gap: 6px; font-size: 13px; padding-bottom: 8px">
            <input
              type="checkbox"
              disabled={() => !isAdmin()}
              checked={enabled}
              onChange={(e: Event) => enabled.set((e.target as HTMLInputElement).checked)}
            />
            <span>Enable UDP Receiver</span>
          </label>
          <div class="field" style="width: 140px; margin: 0">
            <label class="field-label">Bind IP</label>
            <input
              class="input mono"
              disabled={() => !isAdmin()}
              value={bindAddr}
              onInput={(e: Event) => bindAddr.set((e.target as HTMLInputElement).value)}
            />
          </div>
          <div class="field" style="width: 110px; margin: 0">
            <label class="field-label">UDP Port</label>
            <input
              type="number"
              class="input mono"
              disabled={() => !isAdmin()}
              value={() => String(udpPort())}
              onInput={(e: Event) =>
                udpPort.set(Number((e.target as HTMLInputElement).value) || 5514)
              }
            />
          </div>
          <Show when={isAdmin}>
            {() => (
              <button type="submit" class="btn btn-primary btn-sm" disabled={busy}>
                Apply Receiver
              </button>
            )}
          </Show>
          <Show when={() => status()?.listening === true}>
            {() => (
              <div class="row" style="gap: 6px; align-items: center; margin-left: auto">
                <span class="panel-sub">rsyslog forward line:</span>
                <CopyChip value={() => `*.* @${hostName}:${status()!.config.udp_port}`} />
              </div>
            )}
          </Show>
        </form>
      </section>

      <section class="table-shell">
        <div class="table-bar" style="gap: 8px; flex-wrap: wrap">
          <div class="row" style="gap: 8px; flex-wrap: wrap">
            <input
              class="input"
              style="width: 210px"
              placeholder="Search message or app…"
              value={search}
              onInput={(e: Event) => search.set((e.target as HTMLInputElement).value)}
            />
            <select
              class="input"
              style="width: 140px"
              value={sevFilter}
              onChange={(e: Event) => {
                sevFilter.set((e.target as HTMLSelectElement).value);
                void refresh(false);
              }}
            >
              <option value="">All severities</option>
              <option value="3">Error &amp; higher</option>
              <option value="4">Warning &amp; higher</option>
              <option value="5">Notice &amp; higher</option>
            </select>
            <select
              class="input"
              style="width: 150px"
              ref={bindSelectValue(hostFilter)}
              value={hostFilter}
              onChange={(e: Event) => {
                hostFilter.set((e.target as HTMLSelectElement).value);
                void refresh(false);
              }}
            >
              <option value="">All hosts</option>
              <For<string> each={() => status()?.hosts ?? []} by={(h) => h}>
                {(h) => <option value={h}>{h}</option>}
              </For>
            </select>
          </div>
          <div class="row" style="gap: 6px">
            <button type="button" class="btn btn-sm" disabled={loading} onClick={() => void refresh(false)}>
              <RefreshCw size={12} />
              <span>Refresh</span>
            </button>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-ghost btn-sm"
                  style="color: var(--rose)"
                  disabled={busy}
                  onClick={() => void handleClear()}
                >
                  <Trash2 size={12} />
                  <span>Clear</span>
                </button>
              )}
            </Show>
          </div>
        </div>
        <table>
          <thead>
            <tr>
              <th style="width: 90px">Severity</th>
              <th style="width: 140px">Host</th>
              <th style="width: 120px">App</th>
              <th>Message</th>
              <th style="width: 90px">Age</th>
            </tr>
          </thead>
          <tbody>
            <For<SyslogEntry>
              each={entries}
              by={(e) => `${e.ts_ms}:${e.source_ip}:${e.severity}:${e.app}:${e.message.slice(0, 40)}`}
              fallback={
                <tr>
                  <td colSpan={5}>
                    <div class="empty">
                      No LAN syslog messages received yet. Enable the UDP receiver and point your switches, APs, or servers here.
                    </div>
                  </td>
                </tr>
              }
            >
              {(e) => (
                <tr>
                  <td>
                    <span class={sevBadge(e.severity)}>{e.severity_label.toUpperCase()}</span>
                  </td>
                  <td class="mono">{e.hostname}</td>
                  <td class="mono panel-sub">{e.app || "—"}</td>
                  <td class="mono" style="font-size: 12px; word-break: break-word">{e.message}</td>
                  <td class="mono panel-sub">{fmtAgo(e.ts_ms)}</td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>
    </div>
  );
}

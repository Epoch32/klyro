import { computed, For, onCleanup, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Activity, Download, Loader2, RefreshCw, Search, XCircle } from "lucide-react";
import {
  refreshRouter,
  routerApi,
  routerSnap,
  type ConntrackFlow,
  type ConntrackSnapshot
} from "../../api/router";
import { isAdmin, networks, workloads, installHostComponent } from "../../store";
import { downloadBlob, fmtBytes } from "../../utils/format";
import { bindSelectValue } from "../../utils/selectSync";
import { DnsQueryLogPanel } from "./DnsQueryLogPanel";
import { KernelTablesPanel } from "./RoutingPbrModals";

const BPF_PRESETS = [
  { label: "All traffic", filter: "" },
  { label: "DNS", filter: "port 53" },
  { label: "HTTP/S", filter: "tcp and (port 80 or port 443)" },
  { label: "SSH", filter: "tcp port 22" },
  { label: "ICMP / Ping", filter: "icmp" },
  { label: "WireGuard", filter: "udp port 51820" }
];

/** Unified Diagnostics tab: workload-aware Live Connections, Packet Capture, DNS Log, and Routes. */
export function DiagnosticsTab() {
  const busy = signal(false);

  // Packet capture state
  const capIface = signal("any");
  const capFilter = signal("");
  const capSecs = signal("5");
  const capPkts = signal("500");
  const capturing = signal(false);

  // Live connection tracker state
  const ctSnap = signal<ConntrackSnapshot | null>(null);
  const ctQuery = signal("");
  const autoRefresh = signal(false);

  const kernelRoutes = computed(() => routerSnap()?.kernel_routes ?? []);
  const kernelRules = computed(() => routerSnap()?.kernel_rules ?? []);

  const availableIfaces = computed(() => {
    const set = new Set<string>();
    const wan = routerSnap()?.detected_wan_iface;
    if (wan) set.add(wan);
    for (const v of routerSnap()?.vlans ?? []) set.add(v.bridge_name);
    for (const g of routerSnap()?.vpn_gateways ?? []) set.add(g.interface);
    for (const i of networks().interfaces) {
      if (i.name !== "lo" && !i.name.startsWith("veth") && !i.name.startsWith("nxtap")) {
        set.add(i.name);
      }
    }
    return Array.from(set);
  });

  const ipToWorkload = computed(() => {
    const map = new Map<string, string>();
    for (const n of networks().networks) {
      for (const a of n.allocations) map.set(a.ip, a.owner);
    }
    for (const w of workloads()) {
      if (w.ip) map.set(w.ip, w.id);
      if (w.dhcp_ip) map.set(w.dhcp_ip, w.id);
    }
    return map;
  });

  function formatEndpoint(ip: string, port?: number | null): string {
    const name = ipToWorkload().get(ip);
    const addr = port ? `${ip}:${port}` : ip;
    return name ? `${name} (${addr})` : addr;
  }

  async function refreshConntrack() {
    try {
      ctSnap.set(await routerApi.listConntrack(ctQuery(), 200));
    } catch {
      // ignore background poll errors
    }
  }

  const poll = setInterval(() => {
    if (autoRefresh() && !document.hidden) void refreshConntrack();
  }, 3000);
  onCleanup(() => clearInterval(poll));

  async function handleCapture(e: Event) {
    e.preventDefault();
    capturing.set(true);
    try {
      const { blob, filename } = await routerApi.capturePcap({
        interface: capIface(),
        filter: capFilter().trim(),
        duration_secs: Number(capSecs()) || 5,
        max_packets: Number(capPkts()) || 500
      });
      downloadBlob(filename, blob);
      toast.success(`Downloaded ${filename} (${fmtBytes(blob.size)})`);
    } catch (err: any) {
      toast.error(err?.message || "Packet capture failed");
    } finally {
      capturing.set(false);
    }
  }

  async function handleDropFlow(f: ConntrackFlow) {
    busy.set(true);
    try {
      await routerApi.dropConntrack({
        protocol: f.protocol,
        src_ip: f.src_ip,
        dst_ip: f.dst_ip,
        src_port: f.src_port,
        dst_port: f.dst_port
      });
      toast.info(`Closed ${f.protocol.toUpperCase()} connection ${f.src_ip} → ${f.dst_ip}`);
      await refreshConntrack();
    } catch (err: any) {
      toast.error(err?.message || "Failed to close connection");
    } finally {
      busy.set(false);
    }
  }

  void refreshRouter();
  void refreshConntrack();

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      {/* Live Connections */}
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">
              Live Connections
              <span class="badge mono" style="margin-left: 8px">
                {() => `${ctSnap()?.total_flows ?? 0} active`}
              </span>
            </div>
            <div class="panel-sub">Active kernel connection table with workload names resolved.</div>
          </div>
          <div class="row" style="gap: 8px; flex-wrap: wrap">
            <div class="row" style="position: relative">
              <Search
                size={13}
                style="position: absolute; left: 9px; color: var(--fg-muted); pointer-events: none"
              />
              <input
                class="input mono"
                style="padding-left: 28px; width: 210px; height: 30px; font-size: 12px"
                placeholder="Filter IP, port, tcp…"
                value={ctQuery}
                onInput={(e: Event) => {
                  ctQuery.set((e.target as HTMLInputElement).value);
                  void refreshConntrack();
                }}
              />
            </div>
            <button
              type="button"
              class={() => (autoRefresh() ? "btn btn-primary btn-sm" : "btn btn-sm")}
              onClick={() => {
                autoRefresh.set(!autoRefresh());
                if (autoRefresh()) void refreshConntrack();
              }}
            >
              <Activity size={13} />
              <span>{() => (autoRefresh() ? "Live (3s)" : "Auto-Refresh")}</span>
            </button>
            <button
              type="button"
              class="btn btn-sm"
              onClick={() => void refreshConntrack()}
            >
              <RefreshCw size={13} />
            </button>
          </div>
        </div>

        <Show
          when={() => (ctSnap()?.flows.length ?? 0) > 0}
          fallback={
            <div style="padding: 18px; text-align: center; color: var(--fg-muted); font-size: 13px">
              No matching active connections reported.
            </div>
          }
        >
          {() => (
            <div class="table-wrap" style="max-height: 360px; overflow-y: auto">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Protocol / State</th>
                    <th>Source</th>
                    <th>Destination</th>
                    <th>NAT</th>
                    <th>Traffic</th>
                    <th>Timeout</th>
                    <th style="width: 50px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<ConntrackFlow>
                    each={() => ctSnap()?.flows ?? []}
                    by={(f) =>
                      `${f.protocol}:${f.state}:${f.src_ip}:${f.src_port}:${f.dst_ip}:${f.dst_port}:${f.nat_active}:${f.reply_dst}:${f.packets}:${f.bytes}:${f.ttl_secs}`
                    }
                  >
                    {(f) => (
                      <tr>
                        <td>
                          <div class="row" style="gap: 6px">
                            <span class="badge mono">{f.protocol.toUpperCase()}</span>
                            <span class={f.state === "ESTABLISHED" ? "badge badge-ok" : "badge"}>
                              {f.state}
                            </span>
                          </div>
                        </td>
                        <td class="mono">{formatEndpoint(f.src_ip, f.src_port)}</td>
                        <td class="mono">{formatEndpoint(f.dst_ip, f.dst_port)}</td>
                        <td class="mono" style="font-size: 11px">
                          {f.nat_active ? (
                            <span class="badge badge-warn">{`NAT → ${f.reply_dst}`}</span>
                          ) : (
                            <span style="color: var(--fg-muted)">Direct</span>
                          )}
                        </td>
                        <td class="mono" style="font-size: 12px">
                          {f.bytes > 0 ? `${fmtBytes(f.bytes)} (${f.packets}p)` : "—"}
                        </td>
                        <td class="mono" style="color: var(--fg-muted)">{f.ttl_secs}s</td>
                        <td style="text-align: right">
                          <Show when={() => isAdmin() && Boolean(ctSnap()?.conntrack_cli_installed)}>
                            {() => (
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title="Close tracked connection"
                                disabled={busy}
                                onClick={() => void handleDropFlow(f)}
                              >
                                <XCircle size={13} />
                              </button>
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

      {/* Packet Capture */}
      <section class="panel">
        <div class="panel-header">
          <div class="panel-title">Packet Capture (.pcap)</div>
          <div class="row" style="gap: 8px">
            <span class={() => (ctSnap()?.tcpdump_installed ? "badge badge-ok" : "badge badge-warn")}>
              {() => (ctSnap()?.tcpdump_installed ? "tcpdump ready" : "tcpdump not installed")}
            </span>
            <Show when={() => isAdmin() && ctSnap() !== null && !ctSnap()!.tcpdump_installed}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => void installHostComponent("tcpdump")}
                >
                  <Download size={12} />
                  <span>Install tcpdump</span>
                </button>
              )}
            </Show>
          </div>
        </div>

        <form style="display: flex; flex-direction: column; gap: 12px" onSubmit={(e: Event) => void handleCapture(e)}>
          <div class="grid-2">
            <div class="field">
              <label class="field-label">Interface</label>
              <select
                class="input mono"
                ref={bindSelectValue(capIface, availableIfaces)}
                value={capIface}
                onChange={(e: Event) => capIface.set((e.target as HTMLSelectElement).value)}
              >
                <option value="any">any (all interfaces)</option>
                <For<string> each={availableIfaces} by={(i) => i}>
                  {(name) => <option value={name}>{name}</option>}
                </For>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Duration &amp; Max Packets</label>
              <div class="row" style="gap: 8px">
                <select
                  class="input mono"
                  value={capSecs}
                  onChange={(e: Event) => capSecs.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="3">3 sec</option>
                  <option value="5">5 sec</option>
                  <option value="10">10 sec</option>
                  <option value="20">20 sec</option>
                  <option value="30">30 sec</option>
                </select>
                <select
                  class="input mono"
                  value={capPkts}
                  onChange={(e: Event) => capPkts.set((e.target as HTMLSelectElement).value)}
                >
                  <option value="200">200 pkts</option>
                  <option value="500">500 pkts</option>
                  <option value="1500">1500 pkts</option>
                  <option value="5000">5000 pkts</option>
                </select>
              </div>
            </div>
          </div>

          <div class="field">
            <label class="field-label">Filter (optional)</label>
            <input
              class="input mono"
              placeholder="host 10.88.0.2 or port 443"
              value={capFilter}
              onInput={(e: Event) => capFilter.set((e.target as HTMLInputElement).value)}
            />
          </div>

          <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 10px">
            <div class="row" style="gap: 6px; flex-wrap: wrap">
              {BPF_PRESETS.map((p) => (
                <button
                  type="button"
                  class={() => (capFilter() === p.filter ? "btn btn-primary btn-sm" : "btn btn-sm")}
                  style="font-size: 11px; padding: 2px 8px"
                  onClick={() => capFilter.set(p.filter)}
                >
                  {p.label}
                </button>
              ))}
            </div>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="submit"
                  class="btn btn-primary btn-sm"
                  disabled={() => capturing() || !ctSnap()?.tcpdump_installed}
                >
                  {() => (capturing() ? <Loader2 size={13} /> : <Download size={13} />)}
                  <span>{() => (capturing() ? `Capturing (${capSecs()}s)…` : "Capture & Download .pcap")}</span>
                </button>
              )}
            </Show>
          </div>
        </form>
      </section>

      <DnsQueryLogPanel />
      <KernelTablesPanel kernelRoutes={kernelRoutes} kernelRules={kernelRules} />
    </div>
  );
}

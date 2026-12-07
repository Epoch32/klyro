import { computed, For, onCleanup, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  Activity,
  Download,
  Loader2,
  Plus,
  Power,
  RefreshCw,
  Search,
  Trash2,
  XCircle,
  Zap
} from "lucide-react";
import {
  refreshRouter,
  routerApi,
  routerSnap,
  type ConntrackFlow,
  type ConntrackSnapshot,
  type QosRuleView
} from "../../apiRouter";
import { isAdmin, networks } from "../../store";
import { QosShaperModal } from "./QosModal";

const BPF_PRESETS = [
  { label: "All traffic", filter: "" },
  { label: "DNS", filter: "port 53" },
  { label: "HTTP/S", filter: "tcp and (port 80 or port 443)" },
  { label: "SSH", filter: "tcp port 22" },
  { label: "ICMP / Ping", filter: "icmp" },
  { label: "WireGuard", filter: "udp port 51820" }
];

function fmtBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
}

export function QosDiagnosticsTab() {
  const busy = signal(false);

  // QoS modal state
  const qosOpen = signal(false);
  const qosIface = signal("");
  const qosMbps = signal("250");
  const qosDiffserv = signal("diffserv4");
  const qosNat = signal(true);
  const qosAck = signal(false);
  const qosWash = signal(false);
  const qosComment = signal("");

  // Packet capture state
  const capIface = signal("any");
  const capFilter = signal("");
  const capSecs = signal("5");
  const capPkts = signal("500");
  const capturing = signal(false);

  // Conntrack state
  const ctSnap = signal<ConntrackSnapshot | null>(null);
  const ctQuery = signal("");
  const autoRefresh = signal(false);

  const qosRules = computed(() => routerSnap()?.qos_rules ?? []);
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

  async function refreshConntrack() {
    try {
      ctSnap.set(await routerApi.listConntrack(ctQuery(), 200));
    } catch {
      // ignore background poll errors
    }
  }

  const poll = setInterval(() => {
    if (autoRefresh()) void refreshConntrack();
  }, 3000);
  onCleanup(() => clearInterval(poll));

  function openQosModal() {
    qosIface.set(routerSnap()?.detected_wan_iface || availableIfaces()[0] || "");
    qosMbps.set("250");
    qosDiffserv.set("diffserv4");
    qosNat.set(true);
    qosAck.set(false);
    qosWash.set(false);
    qosComment.set("");
    qosOpen.set(true);
  }

  async function handleAddQos(e: Event) {
    e.preventDefault();
    const bw = Number(qosMbps());
    if (!qosIface().trim() || !Number.isFinite(bw) || bw < 1) {
      toast.error("Select an interface and valid bandwidth cap (Mbps)");
      return;
    }
    busy.set(true);
    try {
      routerSnap.set(
        await routerApi.createQos({
          interface: qosIface().trim(),
          bandwidth_mbps: Math.round(bw),
          diffserv: qosDiffserv(),
          nat_aware: qosNat(),
          wash: qosWash(),
          ack_filter: qosAck(),
          comment: qosComment().trim()
        })
      );
      qosOpen.set(false);
      toast.success(`Applied CAKE QoS (${Math.round(bw)} Mbps) on ${qosIface().trim()}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to apply CAKE QoS");
    } finally {
      busy.set(false);
    }
  }

  async function handleToggleQos(r: QosRuleView) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.toggleQos(r.id));
      toast.info(`CAKE QoS on ${r.interface} ${r.enabled ? "disabled" : "enabled"}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle QoS");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteQos(r: QosRuleView) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deleteQos(r.id));
      toast.info(`Restored default qdisc on ${r.interface}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete QoS rule");
    } finally {
      busy.set(false);
    }
  }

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
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = filename;
      document.body.appendChild(a);
      a.click();
      a.remove();
      URL.revokeObjectURL(url);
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
      toast.info(`Dropped ${f.protocol.toUpperCase()} flow ${f.src_ip} → ${f.dst_ip}`);
      await refreshConntrack();
    } catch (err: any) {
      toast.error(err?.message || "Failed to drop flow");
    } finally {
      busy.set(false);
    }
  }

  if (!routerSnap()) void refreshRouter();
  void refreshConntrack();

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      {/* CAKE QoS Shapers */}
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">CAKE QoS &amp; Anti-Bufferbloat Shaping</div>
            <div class="panel-sub">
              Shape WAN uplinks or cap noisy VLANs with Linux `tc cake` so downloads and backups never lag SSH, VoIP, or game servers.
            </div>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button type="button" class="btn btn-primary btn-sm" onClick={openQosModal}>
                <Plus size={13} />
                <span>Add CAKE Shaper</span>
              </button>
            )}
          </Show>
        </div>

        <Show
          when={() => qosRules().length > 0}
          fallback={
            <div style="padding: 18px; text-align: center; color: var(--fg-muted); font-size: 13px">
              <Zap size={20} style="margin: 0 auto 6px; opacity: 0.65" />
              No CAKE QoS shapers configured yet. Add one on your WAN NIC or a VLAN bridge to eliminate bufferbloat.
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Interface</th>
                    <th>Rate Cap</th>
                    <th>Mode &amp; Flags</th>
                    <th>Live CAKE Stats</th>
                    <th>Comment</th>
                    <th style="width: 90px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<QosRuleView>
                    each={qosRules}
                    by={(r) =>
                      `${r.id}:${r.enabled}:${r.active}:${r.bandwidth_mbps}:${r.sent_bytes}:${r.dropped}`
                    }
                  >
                    {(r) => (
                      <tr style={r.enabled ? "" : "opacity: 0.55"}>
                        <td class="mono" style="font-weight: 500">{r.interface}</td>
                        <td class="mono">{`${r.bandwidth_mbps} Mbps`}</td>
                        <td>
                          <div class="row" style="gap: 4px; flex-wrap: wrap">
                            <span class="badge">{r.diffserv}</span>
                            {r.nat_aware ? <span class="badge">nat</span> : null}
                            {r.ack_filter ? <span class="badge">ack-filter</span> : null}
                            {r.wash ? <span class="badge">wash</span> : null}
                          </div>
                        </td>
                        <td>
                          <div class="row" style="gap: 8px; flex-wrap: wrap">
                            <span class={r.active ? "badge badge-ok" : "badge"}>
                              {r.active ? "Active" : r.enabled ? "Pending" : "Disabled"}
                            </span>
                            {r.active ? (
                              <span class="mono" style="font-size: 11px; color: var(--fg-muted)">
                                {`${fmtBytes(r.sent_bytes)} / ${r.dropped} drop / ${r.ecn_marked} ECN`}
                              </span>
                            ) : null}
                          </div>
                        </td>
                        <td style="color: var(--fg-muted)">{r.comment || "—"}</td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <div class="row" style="justify-content: flex-end; gap: 4px">
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title={r.enabled ? "Disable QoS" : "Enable QoS"}
                                  disabled={busy}
                                  onClick={() => void handleToggleQos(r)}
                                >
                                  <Power size={13} />
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  disabled={busy}
                                  onClick={() => void handleDeleteQos(r)}
                                >
                                  <Trash2 size={13} />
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

      {/* One-Click .pcap Packet Capture */}
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">One-Click Packet Capture (.pcap for Wireshark)</div>
            <div class="panel-sub">
              Capture live traffic on any NIC, VLAN bridge, SDN bridge, or WireGuard tunnel and download a Wireshark-ready `.pcap` directly from your browser.
            </div>
          </div>
          <span
            class={() =>
              ctSnap()?.tcpdump_installed ? "badge badge-ok" : "badge badge-warn"
            }
          >
            {() => (ctSnap()?.tcpdump_installed ? "tcpdump ready" : "tcpdump not installed")}
          </span>
        </div>

        <form
          style="display: flex; flex-direction: column; gap: 12px"
          onSubmit={(e: Event) => void handleCapture(e)}
        >
          <div class="grid-2">
            <div class="field">
              <label class="field-label">Capture Interface</label>
              <select
                class="input mono"
                value={capIface}
                onChange={(e: Event) =>
                  capIface.set((e.target as HTMLSelectElement).value)
                }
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
                  onChange={(e: Event) =>
                    capSecs.set((e.target as HTMLSelectElement).value)
                  }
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
                  onChange={(e: Event) =>
                    capPkts.set((e.target as HTMLSelectElement).value)
                  }
                >
                  <option value="200">200 pkts</option>
                  <option value="500">500 pkts</option>
                  <option value="2000">2,000 pkts</option>
                  <option value="5000">5,000 pkts</option>
                </select>
              </div>
            </div>
          </div>

          <div class="field">
            <label class="field-label">BPF Filter (optional)</label>
            <input
              class="input mono"
              placeholder="e.g. host 10.42.20.15 and port 443"
              value={capFilter}
              onInput={(e: Event) =>
                capFilter.set((e.target as HTMLInputElement).value)
              }
            />
            <div class="row" style="gap: 6px; flex-wrap: wrap; margin-top: 6px">
              {BPF_PRESETS.map((p) => (
                <button
                  type="button"
                  class={() =>
                    capFilter() === p.filter
                      ? "btn btn-primary btn-sm"
                      : "btn btn-sm"
                  }
                  style="font-size: 11px; padding: 2px 8px"
                  onClick={() => capFilter.set(p.filter)}
                >
                  {p.label}
                </button>
              ))}
            </div>
          </div>

          <div class="row" style="justify-content: flex-end">
            <Show when={isAdmin}>
              {() => (
                <button
                  type="submit"
                  class="btn btn-primary btn-sm"
                  disabled={() => capturing() || !ctSnap()?.tcpdump_installed}
                >
                  {() =>
                    capturing() ? <Loader2 size={13} class="spin" /> : <Download size={13} />
                  }
                  <span>
                    {() =>
                      capturing()
                        ? `Capturing (${capSecs()}s)…`
                        : "Capture & Download .pcap"
                    }
                  </span>
                </button>
              )}
            </Show>
          </div>
        </form>
      </section>

      {/* Live Connection Tracker (Conntrack) */}
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">
              Live Connection Tracker (Conntrack)
              <span class="badge mono" style="margin-left: 8px">
                {() => `${ctSnap()?.total_flows ?? 0} active`}
              </span>
            </div>
            <div class="panel-sub">
              Real-time NAT &amp; routed flows sorted by byte volume. Search by IP, port, protocol, or state.
            </div>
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
              No matching conntrack flows reported.
            </div>
          }
        >
          {() => (
            <div class="table-wrap" style="max-height: 380px; overflow-y: auto">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Proto / State</th>
                    <th>Source</th>
                    <th>Destination</th>
                    <th>NAT Translation</th>
                    <th>Traffic</th>
                    <th>TTL</th>
                    <th style="width: 50px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<ConntrackFlow>
                    each={() => ctSnap()?.flows ?? []}
                    by={(f) =>
                      `${f.protocol}:${f.src_ip}:${f.src_port}:${f.dst_ip}:${f.dst_port}:${f.bytes}:${f.ttl_secs}`
                    }
                  >
                    {(f) => (
                      <tr>
                        <td>
                          <div class="row" style="gap: 6px">
                            <span class="badge mono">{f.protocol.toUpperCase()}</span>
                            <span
                              class={
                                f.state === "ESTABLISHED"
                                  ? "badge badge-ok"
                                  : "badge"
                              }
                            >
                              {f.state}
                            </span>
                          </div>
                        </td>
                        <td class="mono">
                          {f.src_port ? `${f.src_ip}:${f.src_port}` : f.src_ip}
                        </td>
                        <td class="mono">
                          {f.dst_port ? `${f.dst_ip}:${f.dst_port}` : f.dst_ip}
                        </td>
                        <td class="mono" style="font-size: 11px">
                          {f.nat_active ? (
                            <span class="badge badge-warn">
                              {`NAT → ${f.reply_dst}`}
                            </span>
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
                                title="Drop tracked flow"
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

      <QosShaperModal
        open={qosOpen}
        busy={busy}
        interfaces={availableIfaces}
        iface={qosIface}
        bandwidthMbps={qosMbps}
        diffserv={qosDiffserv}
        natAware={qosNat}
        ackFilter={qosAck}
        wash={qosWash}
        comment={qosComment}
        onSubmit={(e) => void handleAddQos(e)}
      />
    </div>
  );
}

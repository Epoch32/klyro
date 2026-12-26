import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Plus, Power, Trash2, Zap } from "lucide-react";
import { refreshRouter, routerApi, routerSnap, type QosRuleView } from "../../api/router";
import { isAdmin, networks } from "../../store";
import { fmtBytes } from "../../utils/format";
import { QosShaperModal } from "./QosModal";

/** Bandwidth & latency shaping (CAKE) configuration panel. */
export function QosSection() {
  const busy = signal(false);
  const qosOpen = signal(false);
  const qosIface = signal("");
  const qosMbps = signal("250");
  const qosDiffserv = signal("diffserv4");
  const qosNat = signal(true);
  const qosAck = signal(false);
  const qosWash = signal(false);
  const qosComment = signal("");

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
      toast.success(`Applied bandwidth shaper (${Math.round(bw)} Mbps) on ${qosIface().trim()}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to apply bandwidth shaper");
      await refreshRouter();
    } finally {
      busy.set(false);
    }
  }

  async function handleToggleQos(r: QosRuleView) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.toggleQos(r.id));
      toast.info(`Shaper on ${r.interface} ${r.enabled ? "disabled" : "enabled"}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle shaper");
      await refreshRouter();
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteQos(r: QosRuleView) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deleteQos(r.id));
      toast.info(`Removed shaper on ${r.interface}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete shaper");
      await refreshRouter();
    } finally {
      busy.set(false);
    }
  }

  return (
    <>
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Bandwidth &amp; Latency Shaping</div>
            <div class="panel-sub">Cap uplink speed per port to reduce bufferbloat and lag spikes.</div>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button type="button" class="btn btn-primary btn-sm" onClick={openQosModal}>
                <Plus size={13} />
                <span>Add Shaper</span>
              </button>
            )}
          </Show>
        </div>

        <Show
          when={() => qosRules().length > 0}
          fallback={
            <div style="padding: 18px; text-align: center; color: var(--fg-muted); font-size: 13px">
              <Zap size={20} style="margin: 0 auto 6px; opacity: 0.65" />
              No bandwidth shapers configured yet.
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Port</th>
                    <th>Speed Cap</th>
                    <th>Options</th>
                    <th>Status &amp; Traffic</th>
                    <th>Comment</th>
                    <th style="width: 90px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<QosRuleView>
                    each={qosRules}
                    by={(r) =>
                      `${r.id}:${r.interface}:${r.enabled}:${r.active}:${r.bandwidth_mbps}:${r.diffserv}:${r.nat_aware}:${r.ack_filter}:${r.wash}:${r.sent_bytes}:${r.dropped}:${r.ecn_marked}:${r.comment}`
                    }
                  >
                    {(r) => (
                      <tr style={r.enabled ? "" : "opacity: 0.55"}>
                        <td class="mono" style="font-weight: 500">{r.interface}</td>
                        <td class="mono">{`${r.bandwidth_mbps} Mbps`}</td>
                        <td>
                          <div class="row" style="gap: 4px; flex-wrap: wrap">
                            <span class="badge">{r.diffserv}</span>
                            {r.nat_aware ? <span class="badge">host-fair</span> : null}
                            {r.ack_filter ? <span class="badge">ack-filter</span> : null}
                            {r.wash ? <span class="badge">clean-dscp</span> : null}
                          </div>
                        </td>
                        <td>
                          <div class="row" style="gap: 8px; flex-wrap: wrap">
                            <span class={r.active ? "badge badge-ok" : "badge"}>
                              {r.active ? "Active" : r.enabled ? "Pending" : "Disabled"}
                            </span>
                            {r.active ? (
                              <span class="mono" style="font-size: 11px; color: var(--fg-muted)">
                                {`${fmtBytes(r.sent_bytes)} / ${r.dropped} drop`}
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
                                  title={r.enabled ? "Disable shaper" : "Enable shaper"}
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
    </>
  );
}

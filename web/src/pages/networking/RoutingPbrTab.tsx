import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Globe, Plus, Power, ShieldCheck, Trash2, Zap } from "lucide-react";
import {
  cidrToSubnet,
  refreshRouter,
  routerApi,
  routerSnap,
  type PolicyRouteRule,
  type StaticRouteEntry,
  type VpnGatewayView
} from "../../apiRouter";
import { askConfirm } from "../../components/ConfirmDialog";
import { isAdmin } from "../../store";
import {
  KernelTablesPanel,
  PolicyRouteModal,
  StaticRouteModal,
  VpnGatewayModal
} from "./RoutingPbrModals";

function fmtBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
  return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GiB`;
}

export function RoutingPbrTab() {
  const busy = signal(false);

  const gwModalOpen = signal(false);
  const gwName = signal("");
  const gwConf = signal("");

  const pbrModalOpen = signal(false);
  const pbrName = signal("");
  const pbrSource = signal("10.42.40.0/24");
  const pbrGatewayId = signal("");
  const pbrKillSwitch = signal(true);
  const pbrPriority = signal("1000");

  const srModalOpen = signal(false);
  const srDest = signal("");
  const srGateway = signal("");
  const srIface = signal("");
  const srMetric = signal("");
  const srComment = signal("");

  const vpnGateways = computed(() => routerSnap()?.vpn_gateways ?? []);
  const policyRoutes = computed(() => routerSnap()?.policy_routes ?? []);
  const staticRoutes = computed(() => routerSnap()?.static_routes ?? []);
  const kernelRoutes = computed(() => routerSnap()?.kernel_routes ?? []);
  const kernelRules = computed(() => routerSnap()?.kernel_rules ?? []);
  const vlans = computed(() => routerSnap()?.vlans ?? []);

  function gatewayLabel(id: string): string {
    const gw = vpnGateways().find((g) => g.id === id);
    return gw ? `${gw.name} (${gw.interface})` : id;
  }

  async function handleAddGateway(e: Event) {
    e.preventDefault();
    if (!gwConf().trim()) {
      toast.error("Paste a WireGuard client .conf file");
      return;
    }
    busy.set(true);
    try {
      const snap = await routerApi.createVpnGateway({
        name: gwName().trim(),
        wg_conf: gwConf()
      });
      routerSnap.set(snap);
      gwModalOpen.set(false);
      gwName.set("");
      gwConf.set("");
      toast.success("WireGuard exit gateway configured in its own routing table");
    } catch (err: any) {
      toast.error(err?.message || "Failed to add WireGuard exit gateway");
    } finally {
      busy.set(false);
    }
  }

  async function handleToggleGateway(gw: VpnGatewayView) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.toggleVpnGateway(gw.id));
      toast.info(`${gw.name} ${gw.enabled ? "disabled" : "enabled"}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle VPN gateway");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteGateway(gw: VpnGatewayView) {
    const ok = await askConfirm({
      title: `Remove VPN exit gateway "${gw.name}"?`,
      description: `Tears down ${gw.interface} (table ${gw.table_id}) and removes any policy routes referencing it.`,
      confirmLabel: "Remove Gateway",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deleteVpnGateway(gw.id));
      toast.info(`Removed ${gw.name}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete VPN gateway");
    } finally {
      busy.set(false);
    }
  }

  function openPbrModal() {
    const firstGw = vpnGateways()[0]?.id ?? "";
    pbrGatewayId.set(firstGw);
    pbrName.set("");
    pbrSource.set(vlans()[0] ? cidrToSubnet(vlans()[0].cidr) : "10.88.0.10/32");
    pbrKillSwitch.set(true);
    pbrPriority.set(String(1000 + policyRoutes().length * 10));
    pbrModalOpen.set(true);
  }

  async function handleAddPolicyRoute(e: Event) {
    e.preventDefault();
    if (!pbrSource().trim() || !pbrGatewayId()) {
      toast.error("Source CIDR and target VPN exit gateway are required");
      return;
    }
    busy.set(true);
    try {
      const snap = await routerApi.createPolicyRoute({
        name: pbrName().trim(),
        source_cidr: pbrSource().trim(),
        gateway_id: pbrGatewayId(),
        kill_switch: pbrKillSwitch(),
        priority: Number(pbrPriority()) || 1000
      });
      routerSnap.set(snap);
      pbrModalOpen.set(false);
      toast.success("Policy route & kill-switch applied");
    } catch (err: any) {
      toast.error(err?.message || "Failed to add policy route");
    } finally {
      busy.set(false);
    }
  }

  async function handleTogglePolicyRoute(pr: PolicyRouteRule) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.togglePolicyRoute(pr.id));
      toast.info(`Policy route "${pr.name}" ${pr.enabled ? "paused" : "enabled"}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle policy route");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeletePolicyRoute(pr: PolicyRouteRule) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deletePolicyRoute(pr.id));
      toast.info(`Removed policy route ${pr.name}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete policy route");
    } finally {
      busy.set(false);
    }
  }

  async function handleAddStaticRoute(e: Event) {
    e.preventDefault();
    if (!srDest().trim() || !srGateway().trim()) {
      toast.error("Destination CIDR and Next-Hop Gateway IP are required");
      return;
    }
    busy.set(true);
    try {
      const parsedMetric = srMetric().trim() ? Number(srMetric().trim()) : null;
      const snap = await routerApi.createStaticRoute({
        destination: srDest().trim(),
        gateway: srGateway().trim(),
        interface: srIface().trim(),
        metric: parsedMetric && Number.isFinite(parsedMetric) ? parsedMetric : null,
        comment: srComment().trim()
      });
      routerSnap.set(snap);
      srModalOpen.set(false);
      srDest.set("");
      srGateway.set("");
      srIface.set("");
      srMetric.set("");
      srComment.set("");
      toast.success("Static route installed (proto 42)");
    } catch (err: any) {
      toast.error(err?.message || "Failed to add static route");
    } finally {
      busy.set(false);
    }
  }

  async function handleToggleStaticRoute(r: StaticRouteEntry) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.toggleStaticRoute(r.id));
      toast.info(`Route ${r.destination} ${r.enabled ? "disabled" : "enabled"}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle static route");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteStaticRoute(r: StaticRouteEntry) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deleteStaticRoute(r.id));
      toast.info(`Removed route ${r.destination}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete static route");
    } finally {
      busy.set(false);
    }
  }

  if (!routerSnap()) {
    void refreshRouter();
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Outbound WireGuard VPN Exit Gateways</div>
            <div class="panel-sub">
              Import Mullvad, ProtonVPN, IVPN, or VPS WireGuard configs into isolated routing tables (100–249) — zero risk to host SSH/HTTPS connectivity.
            </div>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => gwModalOpen.set(true)}
              >
                <Plus size={13} />
                <span>Add VPN Exit</span>
              </button>
            )}
          </Show>
        </div>

        <Show
          when={() => vpnGateways().length > 0}
          fallback={
            <div style="padding: 20px; text-align: center; color: var(--fg-muted); font-size: 13px">
              <Globe size={20} style="margin: 0 auto 6px; opacity: 0.65" />
              No outbound VPN exit gateways configured yet. Paste a WireGuard `.conf` to route specific VLANs or workloads through a VPN exit.
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Gateway</th>
                    <th>Interface / Table</th>
                    <th>Endpoint</th>
                    <th>Tunnel IP</th>
                    <th>Status &amp; Traffic</th>
                    <th style="width: 100px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<VpnGatewayView>
                    each={vpnGateways}
                    by={(g) => `${g.id}:${g.enabled}:${g.active}:${g.rx_bytes}:${g.tx_bytes}`}
                  >
                    {(g) => (
                      <tr>
                        <td style="font-weight: 500">{g.name}</td>
                        <td class="mono">
                          {`${g.interface} (tbl ${g.table_id})`}
                        </td>
                        <td class="mono">{g.endpoint}</td>
                        <td class="mono">{g.address}</td>
                        <td>
                          <div class="row" style="gap: 8px">
                            <span
                              class={
                                g.active
                                  ? "badge badge-ok"
                                  : g.enabled
                                    ? "badge badge-warn"
                                    : "badge"
                              }
                            >
                              {g.active ? "Up" : g.enabled ? "Configured" : "Disabled"}
                            </span>
                            {g.active ? (
                              <span class="mono" style="font-size: 11px; color: var(--fg-muted)">
                                {`↓ ${fmtBytes(g.rx_bytes)}  ↑ ${fmtBytes(g.tx_bytes)}`}
                              </span>
                            ) : null}
                          </div>
                        </td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <div class="row" style="justify-content: flex-end; gap: 4px">
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title={g.enabled ? "Disable tunnel" : "Enable tunnel"}
                                  disabled={busy}
                                  onClick={() => void handleToggleGateway(g)}
                                >
                                  <Power size={13} />
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title="Delete gateway"
                                  disabled={busy}
                                  onClick={() => void handleDeleteGateway(g)}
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

      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Policy-Based Routing (PBR) &amp; Kill-Switch</div>
            <div class="panel-sub">
              Steer specific VLAN subnets or individual workload IPs (/32) through a WireGuard exit gateway with an nftables WAN leak kill-switch.
            </div>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                disabled={() => vpnGateways().length === 0}
                onClick={openPbrModal}
              >
                <Zap size={13} />
                <span>Add Policy Route</span>
              </button>
            )}
          </Show>
        </div>

        <Show
          when={() => policyRoutes().length > 0}
          fallback={
            <div style="padding: 18px; text-align: center; color: var(--fg-muted); font-size: 13px">
              {() =>
                vpnGateways().length === 0
                  ? "Add an outbound WireGuard exit gateway above to create policy-based routes."
                  : "No policy routes configured yet — click Add Policy Route to steer a subnet or workload through a VPN exit."
              }
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Rule Name</th>
                    <th>Source CIDR</th>
                    <th>Exit Gateway</th>
                    <th>Kill-Switch</th>
                    <th>Priority</th>
                    <th style="width: 90px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<PolicyRouteRule>
                    each={policyRoutes}
                    by={(r) => `${r.id}:${r.source_cidr}:${r.gateway_id}:${r.kill_switch}:${r.enabled}`}
                  >
                    {(r) => (
                      <tr style={r.enabled ? "" : "opacity: 0.55"}>
                        <td style="font-weight: 500">
                          <div>{r.name}</div>
                          {!r.enabled ? (
                            <span class="badge" style="font-size: 10px">Paused</span>
                          ) : null}
                        </td>
                        <td class="mono">{r.source_cidr}</td>
                        <td class="mono">{gatewayLabel(r.gateway_id)}</td>
                        <td>
                          <span class={r.kill_switch && r.enabled ? "badge badge-ok" : "badge"}>
                            <ShieldCheck size={11} style="margin-right: 4px" />
                            {r.kill_switch ? "WAN Leak Blocked" : "Off"}
                          </span>
                        </td>
                        <td class="mono">{r.priority}</td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <div class="row" style="justify-content: flex-end; gap: 4px">
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title={r.enabled ? "Pause VPN routing" : "Enable VPN routing"}
                                  disabled={busy}
                                  onClick={() => void handleTogglePolicyRoute(r)}
                                >
                                  <Power size={13} />
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  disabled={busy}
                                  onClick={() => void handleDeletePolicyRoute(r)}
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

      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Static IPv4 Routes (proto 42)</div>
            <div class="panel-sub">
              Route to downstream lab routers, site-to-site VPNs, or homelab subnets without touching host DHCP/default routes.
            </div>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button
                type="button"
                class="btn btn-sm"
                onClick={() => srModalOpen.set(true)}
              >
                <Plus size={13} />
                <span>Add Static Route</span>
              </button>
            )}
          </Show>
        </div>

        <Show
          when={() => staticRoutes().length > 0}
          fallback={
            <div style="padding: 16px; text-align: center; color: var(--fg-muted); font-size: 13px">
              No Klyro-managed static routes configured.
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Destination</th>
                    <th>Next-Hop Gateway</th>
                    <th>Interface</th>
                    <th>Metric</th>
                    <th>Comment</th>
                    <th style="width: 90px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<StaticRouteEntry>
                    each={staticRoutes}
                    by={(r) => `${r.id}:${r.destination}:${r.gateway}:${r.enabled}`}
                  >
                    {(r) => (
                      <tr style={r.enabled ? "" : "opacity: 0.55"}>
                        <td class="mono">
                          <div>{r.destination}</div>
                          {!r.enabled ? (
                            <span class="badge" style="font-size: 10px">Disabled</span>
                          ) : null}
                        </td>
                        <td class="mono">{r.gateway}</td>
                        <td class="mono">{r.interface || "auto"}</td>
                        <td class="mono">{r.metric ?? "default"}</td>
                        <td style="color: var(--fg-muted)">{r.comment || "—"}</td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <div class="row" style="justify-content: flex-end; gap: 4px">
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title={r.enabled ? "Disable route" : "Enable route"}
                                  disabled={busy}
                                  onClick={() => void handleToggleStaticRoute(r)}
                                >
                                  <Power size={13} />
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  disabled={busy}
                                  onClick={() => void handleDeleteStaticRoute(r)}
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

      <KernelTablesPanel kernelRoutes={kernelRoutes} kernelRules={kernelRules} />

      <VpnGatewayModal
        open={gwModalOpen}
        busy={busy}
        gwName={gwName}
        gwConf={gwConf}
        onSubmit={(e) => void handleAddGateway(e)}
      />

      <PolicyRouteModal
        open={pbrModalOpen}
        busy={busy}
        vpnGateways={vpnGateways}
        pbrName={pbrName}
        pbrSource={pbrSource}
        pbrGatewayId={pbrGatewayId}
        pbrKillSwitch={pbrKillSwitch}
        pbrPriority={pbrPriority}
        onSubmit={(e) => void handleAddPolicyRoute(e)}
      />

      <StaticRouteModal
        open={srModalOpen}
        busy={busy}
        srDest={srDest}
        srGateway={srGateway}
        srIface={srIface}
        srMetric={srMetric}
        srComment={srComment}
        onSubmit={(e) => void handleAddStaticRoute(e)}
      />
    </div>
  );
}

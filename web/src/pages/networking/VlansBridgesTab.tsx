import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  AlertTriangle,
  Layers,
  Plus,
  Power,
  RotateCw,
  SlidersHorizontal,
  Trash2
} from "lucide-react";
import {
  refreshRouter,
  routerApi,
  routerSnap,
  vlanSdnName,
  type VlanBridgeConfig
} from "../../api/router";
import { askConfirm } from "../../components/ConfirmDialog";
import { isAdmin, networks, refreshNetworking } from "../../store";
import { VlanBridgeModal } from "./VlanBridgeModal";

export function VlansBridgesTab() {
  const modalOpen = signal(false);
  const editingVlan = signal<VlanBridgeConfig | null>(null);
  const busy = signal(false);
  const mode = signal<"vlan" | "isolated">("vlan");
  const name = signal("");
  const bridgeName = signal("br-vlan20");
  const parentIface = signal("");
  const vlanId = signal("20");
  const cidr = signal("10.42.20.1/24");
  const zone = signal("dmz");
  const natMasquerade = signal(true);
  const dhcpEnabled = signal(true);
  const dhcpStart = signal("");
  const dhcpEnd = signal("");
  const dhcpLease = signal("12h");
  const enabled = signal(true);

  const vlans = computed(() => routerSnap()?.vlans ?? []);
  const zones = computed(() => routerSnap()?.zones ?? []);
  const physicalNics = computed(() =>
    networks().interfaces.filter(
      (i) =>
        i.name !== "lo" &&
        !i.name.startsWith("veth") &&
        !i.name.startsWith("tap") &&
        !i.name.startsWith("nxtap") &&
        !i.name.startsWith("nxbr") &&
        !i.name.startsWith("br-") &&
        !i.name.startsWith("wg")
    )
  );

  function openCreateModal() {
    editingVlan.set(null);
    const nics = physicalNics();
    const defaultNic = routerSnap()?.detected_wan_iface || nics[0]?.name || "";
    const usedIds = new Set(vlans().map((v) => v.vlan_id).filter(Boolean));
    let nextVid = 20;
    while (usedIds.has(nextVid) && nextVid < 4000) nextVid += 10;

    mode.set("vlan");
    name.set(`VLAN ${nextVid}`);
    vlanId.set(String(nextVid));
    bridgeName.set(`br-vlan${nextVid}`);
    parentIface.set(defaultNic);
    cidr.set(`10.42.${nextVid % 250}.1/24`);
    zone.set(zones().find((z) => z.id === "dmz")?.id ?? zones()[0]?.id ?? "lan");
    natMasquerade.set(true);
    dhcpEnabled.set(true);
    dhcpStart.set("");
    dhcpEnd.set("");
    dhcpLease.set("12h");
    enabled.set(true);
    modalOpen.set(true);
  }

  function openEditModal(v: VlanBridgeConfig) {
    editingVlan.set(v);
    mode.set(v.parent_iface && v.vlan_id ? "vlan" : "isolated");
    name.set(v.name);
    bridgeName.set(v.bridge_name);
    parentIface.set(v.parent_iface);
    vlanId.set(v.vlan_id ? String(v.vlan_id) : "");
    cidr.set(v.cidr);
    zone.set(v.zone);
    natMasquerade.set(v.nat_masquerade);
    dhcpEnabled.set(Boolean(v.dhcp_enabled));
    dhcpStart.set(v.dhcp_range_start ?? "");
    dhcpEnd.set(v.dhcp_range_end ?? "");
    dhcpLease.set(v.dhcp_lease_time || "12h");
    enabled.set(v.enabled);
    modalOpen.set(true);
  }

  function switchMode(next: "vlan" | "isolated") {
    mode.set(next);
    if (next === "isolated") {
      const usedCidrs = new Set(vlans().map((v) => v.cidr.split(".")[2]));
      const usedBrs = new Set(vlans().map((v) => v.bridge_name));
      let octet = 90;
      while (usedCidrs.has(String(octet)) && octet < 250) octet += 1;
      let br = "br-lab";
      let idx = 2;
      while (usedBrs.has(br)) {
        br = `br-lab${idx}`;
        idx += 1;
      }
      name.set(br === "br-lab" ? "Isolated Lab" : `Isolated Lab ${idx - 1}`);
      bridgeName.set(br);
      cidr.set(`10.42.${octet}.1/24`);
      zone.set("lab");
    } else {
      const vid = Number(vlanId()) || 20;
      name.set(`VLAN ${vid}`);
      bridgeName.set(`br-vlan${vid}`);
      cidr.set(`10.42.${vid % 250}.1/24`);
    }
  }

  async function handleToggle(v: VlanBridgeConfig) {
    busy.set(true);
    try {
      const snap = await routerApi.updateVlan(v.id, {
        name: v.name,
        cidr: v.cidr,
        zone: v.zone,
        nat_masquerade: v.nat_masquerade,
        dhcp_enabled: Boolean(v.dhcp_enabled),
        dhcp_range_start: v.dhcp_range_start ?? "",
        dhcp_range_end: v.dhcp_range_end ?? "",
        dhcp_lease_time: v.dhcp_lease_time || "12h",
        enabled: !v.enabled
      });
      routerSnap.set(snap);
      await refreshNetworking();
      toast.info(`${v.bridge_name} ${v.enabled ? "disabled" : "enabled"}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle VLAN / bridge");
      await refreshRouter();
      await refreshNetworking();
    } finally {
      busy.set(false);
    }
  }

  async function handleCreate(e: Event) {
    e.preventDefault();
    const br = bridgeName().trim();
    const gw = cidr().trim();
    const editing = editingVlan();
    if (!gw || (!editing && !br)) {
      toast.error("Bridge name and Gateway IPv4 CIDR are required");
      return;
    }
    busy.set(true);
    try {
      if (editing) {
        const snap = await routerApi.updateVlan(editing.id, {
          name: name().trim() || editing.bridge_name,
          cidr: gw,
          zone: zone(),
          nat_masquerade: natMasquerade(),
          dhcp_enabled: dhcpEnabled(),
          dhcp_range_start: dhcpStart().trim(),
          dhcp_range_end: dhcpEnd().trim(),
          dhcp_lease_time: dhcpLease().trim() || "12h",
          enabled: enabled()
        });
        routerSnap.set(snap);
        modalOpen.set(false);
        await refreshNetworking();
        toast.success(`Updated ${editing.bridge_name}`);
        return;
      }
      const isVlan = mode() === "vlan";
      const parsedVid = isVlan ? Number(vlanId().trim()) : null;
      if (
        isVlan &&
        (!Number.isInteger(parsedVid) || (parsedVid as number) < 1 || (parsedVid as number) > 4094)
      ) {
        toast.error("VLAN ID must be an integer between 1 and 4094");
        return;
      }
      if (isVlan && !parentIface().trim()) {
        toast.error("Select a parent physical NIC for 802.1Q VLAN tagging");
        return;
      }
      const snap = await routerApi.createVlan({
        name: name().trim() || br,
        bridge_name: br,
        parent_iface: isVlan ? parentIface().trim() : "",
        vlan_id: isVlan ? parsedVid : null,
        cidr: gw,
        zone: zone(),
        nat_masquerade: natMasquerade(),
        dhcp_enabled: dhcpEnabled(),
        dhcp_range_start: dhcpStart().trim(),
        dhcp_range_end: dhcpEnd().trim(),
        dhcp_lease_time: dhcpLease().trim() || "12h",
        enabled: true
      });
      routerSnap.set(snap);
      modalOpen.set(false);
      await refreshNetworking();
      toast.success(`Configured ${br} (${gw}) — selectable as ${vlanSdnName(br)} for VMs & LXC`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to save VLAN / bridge");
      await refreshRouter();
      await refreshNetworking();
    } finally {
      busy.set(false);
    }
  }

  async function handleDelete(v: VlanBridgeConfig) {
    const ok = await askConfirm({
      title: `Remove ${v.bridge_name}?`,
      description: `Removes ${v.name} (${v.cidr}) from Klyro's router configuration and reloads NAT, DHCP, and zone firewall rules.`,
      confirmLabel: "Remove Bridge",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deleteVlan(v.id));
      await refreshNetworking();
      toast.info(`Removed ${v.bridge_name}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to remove VLAN / bridge");
      await refreshRouter();
      await refreshNetworking();
    } finally {
      busy.set(false);
    }
  }

  async function handleReapply() {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.apply());
      await refreshNetworking();
      toast.success("Re-applied VLANs, bridges, routes, QoS, and zone firewall");
    } catch (err: any) {
      toast.error(err?.message || "Router reconcile failed");
      await refreshRouter();
      await refreshNetworking();
    } finally {
      busy.set(false);
    }
  }

  void refreshRouter();

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <Show when={() => Boolean(routerSnap()?.last_error)}>
        {() => (
          <div class="alert alert-err" style="display: flex; align-items: center; gap: 10px">
            <AlertTriangle size={15} />
            <span class="mono">{() => routerSnap()?.last_error}</span>
          </div>
        )}
      </Show>

      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">VLANs &amp; Isolated Bridges</div>
            <div class="panel-sub">Segment traffic across tagged VLANs or private bridges.</div>
          </div>
          <div class="row" style="gap: 8px">
            <Show when={isAdmin}>
              {() => (
                <>
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={busy}
                    onClick={() => void handleReapply()}
                  >
                    <RotateCw size={13} />
                    <span>Re-apply</span>
                  </button>
                  <button
                    type="button"
                    class="btn btn-primary btn-sm"
                    onClick={openCreateModal}
                  >
                    <Plus size={13} />
                    <span>Add VLAN / Bridge</span>
                  </button>
                </>
              )}
            </Show>
          </div>
        </div>

        <Show
          when={() => vlans().length > 0}
          fallback={
            <div style="padding: 24px 16px; text-align: center; color: var(--fg-muted)">
              <Layers size={22} style="margin: 0 auto 8px; opacity: 0.65" />
              <div style="font-weight: 500; color: var(--fg)">No custom VLANs or isolated bridges yet</div>
              <div style="font-size: 13px; margin-top: 4px">
                Add a tagged VLAN on a physical port or an isolated bridge for segmented workloads.
              </div>
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Bridge / Workload Network</th>
                    <th>802.1Q Trunk</th>
                    <th>Gateway CIDR</th>
                    <th>Security Zone</th>
                    <th>Status &amp; Services</th>
                    <th style="width: 115px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<VlanBridgeConfig>
                    each={vlans}
                    by={(v) =>
                      `${v.id}:${v.name}:${v.bridge_name}:${v.parent_iface}:${v.vlan_id ?? ""}:${v.cidr}:${v.zone}:${v.nat_masquerade}:${v.dhcp_enabled}:${v.dhcp_range_start ?? ""}:${v.dhcp_range_end ?? ""}:${v.dhcp_lease_time ?? ""}:${v.enabled}`
                    }
                  >
                    {(v) => (
                      <tr style={v.enabled ? "" : "opacity: 0.55"}>
                        <td style="font-weight: 500">{v.name}</td>
                        <td>
                          <div class="mono">{v.bridge_name}</div>
                          <div class="mono" style="font-size: 11px; color: var(--fg-muted)">
                            {vlanSdnName(v.bridge_name)}
                          </div>
                        </td>
                        <td class="mono">
                          {v.parent_iface && v.vlan_id
                            ? `${v.parent_iface}.${v.vlan_id}`
                            : "Isolated (no trunk)"}
                        </td>
                        <td class="mono">{v.cidr}</td>
                        <td>
                          <span class="badge">{v.zone.toUpperCase()}</span>
                        </td>
                        <td>
                          <div class="row" style="gap: 6px; flex-wrap: wrap">
                            <span class={v.enabled ? "badge badge-ok" : "badge"}>
                              {v.enabled ? "Up" : "Disabled"}
                            </span>
                            <span class="badge">{v.nat_masquerade ? "NAT" : "Routed"}</span>
                            {v.dhcp_enabled ? <span class="badge badge-ok">DHCP</span> : null}
                          </div>
                        </td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <div class="row" style="justify-content: flex-end; gap: 4px">
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title={v.enabled ? "Disable bridge" : "Enable bridge"}
                                  disabled={busy}
                                  onClick={() => void handleToggle(v)}
                                >
                                  <Power size={13} />
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title="Edit VLAN / Bridge"
                                  disabled={busy}
                                  onClick={() => openEditModal(v)}
                                >
                                  <SlidersHorizontal size={13} />
                                </button>
                                <button
                                  type="button"
                                  class="btn btn-ghost btn-sm"
                                  title="Delete VLAN / Bridge"
                                  disabled={busy}
                                  onClick={() => void handleDelete(v)}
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

      <VlanBridgeModal
        open={modalOpen}
        busy={busy}
        editingVlan={editingVlan}
        mode={mode}
        name={name}
        bridgeName={bridgeName}
        parentIface={parentIface}
        vlanId={vlanId}
        cidr={cidr}
        zone={zone}
        natMasquerade={natMasquerade}
        dhcpEnabled={dhcpEnabled}
        dhcpStart={dhcpStart}
        dhcpEnd={dhcpEnd}
        dhcpLease={dhcpLease}
        physicalNics={physicalNics}
        zones={zones}
        onSwitchMode={switchMode}
        onSubmit={(e) => void handleCreate(e)}
      />
    </div>
  );
}

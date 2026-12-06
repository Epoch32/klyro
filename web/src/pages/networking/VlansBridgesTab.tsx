import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { AlertTriangle, Layers, Plus, Power, RotateCw, SlidersHorizontal, Trash2 } from "lucide-react";
import {
  refreshRouter,
  routerApi,
  routerSnap,
  vlanSdnName,
  type NetworkZone,
  type VlanBridgeConfig
} from "../../apiRouter";
import type { HostInterfaceInfo } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { Modal } from "../../components/Modal";
import { isAdmin, networks, refreshNetworking } from "../../store";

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
  const enabled = signal(true);

  const vlans = computed(() => routerSnap()?.vlans ?? []);
  const zones = computed(() => routerSnap()?.zones ?? []);
  const physicalNics = computed(() =>
    networks().interfaces.filter(
      (i) =>
        i.name !== "lo" &&
        !i.name.startsWith("veth") &&
        !i.name.startsWith("tap") &&
        !i.name.startsWith("br-") &&
        !i.name.startsWith("wg")
    )
  );

  function openCreateModal() {
    editingVlan.set(null);
    const nics = physicalNics();
    const defaultNic =
      routerSnap()?.detected_wan_iface || nics[0]?.name || "";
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
    enabled.set(v.enabled);
    modalOpen.set(true);
  }

  async function handleToggle(v: VlanBridgeConfig) {
    busy.set(true);
    try {
      const snap = await routerApi.updateVlan(v.id, {
        name: v.name,
        cidr: v.cidr,
        zone: v.zone,
        nat_masquerade: v.nat_masquerade,
        enabled: !v.enabled
      });
      routerSnap.set(snap);
      await refreshNetworking();
      toast.info(`${v.bridge_name} ${v.enabled ? "disabled" : "enabled"}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to toggle VLAN / bridge");
    } finally {
      busy.set(false);
    }
  }

  function switchMode(next: "vlan" | "isolated") {
    mode.set(next);
    if (next === "isolated") {
      name.set("Isolated Lab");
      bridgeName.set("br-lab");
      cidr.set("10.42.90.1/24");
      zone.set("lab");
    } else {
      const vid = Number(vlanId()) || 20;
      name.set(`VLAN ${vid}`);
      bridgeName.set(`br-vlan${vid}`);
      cidr.set(`10.42.${vid % 250}.1/24`);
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
        enabled: true
      });
      routerSnap.set(snap);
      modalOpen.set(false);
      await refreshNetworking();
      toast.success(`Configured ${br} (${gw}) — selectable as ${vlanSdnName(br)} for VMs & LXC`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to save VLAN / bridge");
    } finally {
      busy.set(false);
    }
  }

  async function handleDelete(v: VlanBridgeConfig) {
    const ok = await askConfirm({
      title: `Remove ${v.bridge_name}?`,
      description: `Removes ${v.name} (${v.cidr}) from Klyro's router configuration and reloads NAT & zone firewall rules.`,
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
    } finally {
      busy.set(false);
    }
  }

  async function handleReapply() {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.apply());
      await refreshNetworking();
      toast.success("Re-applied VLANs, bridges, routes, and zone firewall");
    } catch (err: any) {
      toast.error(err?.message || "Router reconcile failed");
    } finally {
      busy.set(false);
    }
  }

  if (!routerSnap()) {
    void refreshRouter();
  }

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
            <div class="panel-title">802.1Q VLANs &amp; Isolated Bridges</div>
            <div class="panel-sub">
              Create hardware-tagged VLAN bridges on physical trunk NICs or isolated internal L3 segments with automatic NAT and zone membership.
            </div>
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
                    <span>Re-apply Router</span>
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
            <div style="padding: 28px 16px; text-align: center; color: var(--fg-muted)">
              <Layers size={22} style="margin: 0 auto 8px; opacity: 0.65" />
              <div style="font-weight: 500; color: var(--fg)">No custom VLANs or isolated bridges yet</div>
              <div style="font-size: 13px; margin-top: 4px">
                Add an 802.1Q VLAN (e.g. VLAN 20 DMZ on your trunk NIC) or an isolated bridge (e.g. br-lab) without installing VyOS or OPNsense.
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
                    <th>Status &amp; NAT</th>
                    <th style="width: 115px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<VlanBridgeConfig>
                    each={vlans}
                    by={(v) =>
                      `${v.id}:${v.name}:${v.bridge_name}:${v.cidr}:${v.zone}:${v.nat_masquerade}:${v.enabled}`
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
                          <div class="row" style="gap: 6px">
                            <span class={v.enabled ? "badge badge-ok" : "badge"}>
                              {v.enabled ? "Up" : "Disabled"}
                            </span>
                            <span class="badge">
                              {v.nat_masquerade ? "NAT" : "Routed"}
                            </span>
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

      <Modal open={modalOpen} onOpenChange={(v) => modalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleCreate(e)}>
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">
                  {() =>
                    editingVlan()
                      ? `Edit Bridge: ${editingVlan()?.bridge_name}`
                      : "Add VLAN or Isolated Bridge"
                  }
                </h2>
                <p class="panel-sub">
                  Provisions a Linux bridge with its gateway IP, optional 802.1Q VLAN tag, security zone binding, and automatic workload SDN pool.
                </p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => modalOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <Show when={() => !editingVlan()}>
              {() => (
                <div class="row" style="gap: 8px">
                  <button
                    type="button"
                    class={() => (mode() === "vlan" ? "btn btn-primary btn-sm" : "btn btn-sm")}
                    onClick={() => switchMode("vlan")}
                  >
                    802.1Q Tagged VLAN
                  </button>
                  <button
                    type="button"
                    class={() => (mode() === "isolated" ? "btn btn-primary btn-sm" : "btn btn-sm")}
                    onClick={() => switchMode("isolated")}
                  >
                    Isolated Internal Bridge
                  </button>
                </div>
              )}
            </Show>

            <div class="grid-2">
              <div class="field">
                <label class="field-label">Display Name</label>
                <input
                  class="input"
                  placeholder="DMZ VLAN 20"
                  value={name}
                  onInput={(e: Event) => name.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Linux Bridge Name</label>
                <input
                  class="input mono"
                  placeholder="br-vlan20"
                  disabled={() => Boolean(editingVlan())}
                  value={bridgeName}
                  onInput={(e: Event) => bridgeName.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <Show when={() => !editingVlan() && mode() === "vlan"}>
              {() => (
                <div class="grid-2">
                  <div class="field">
                    <label class="field-label">Parent Physical NIC</label>
                    <select
                      class="input mono"
                      value={parentIface}
                      onChange={(e: Event) =>
                        parentIface.set((e.target as HTMLSelectElement).value)
                      }
                    >
                      <option value="">Select NIC…</option>
                      <For<HostInterfaceInfo> each={physicalNics} by={(i) => i.name}>
                        {(i) => (
                          <option value={i.name}>
                            {i.name} ({i.state})
                          </option>
                        )}
                      </For>
                    </select>
                  </div>
                  <div class="field">
                    <label class="field-label">802.1Q VLAN ID (1–4094)</label>
                    <input
                      class="input mono"
                      type="number"
                      min="1"
                      max="4094"
                      value={vlanId}
                      onInput={(e: Event) => {
                        const v = (e.target as HTMLInputElement).value;
                        vlanId.set(v);
                        if (/^\d+$/.test(v)) {
                          bridgeName.set(`br-vlan${v}`);
                        }
                      }}
                    />
                  </div>
                </div>
              )}
            </Show>

            <div class="grid-2">
              <div class="field">
                <label class="field-label">Gateway IPv4 CIDR</label>
                <input
                  class="input mono"
                  placeholder="10.42.20.1/24"
                  value={cidr}
                  onInput={(e: Event) => cidr.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Security Zone</label>
                <select
                  class="input"
                  value={zone}
                  onChange={(e: Event) => zone.set((e.target as HTMLSelectElement).value)}
                >
                  <For<NetworkZone> each={zones} by={(z) => `${z.id}:${z.label}`}>
                    {(z) => (
                      <option value={z.id}>
                        {z.label} ({z.id})
                      </option>
                    )}
                  </For>
                </select>
              </div>
            </div>

            <label class="row" style="gap: 8px; cursor: pointer; font-size: 13px">
              <input
                type="checkbox"
                checked={natMasquerade}
                onChange={(e: Event) =>
                  natMasquerade.set((e.target as HTMLInputElement).checked)
                }
              />
              <span>Enable outbound WAN NAT masquerade for this subnet</span>
            </label>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => modalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Applying…" : editingVlan() ? "Save & Apply" : "Create & Apply")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </div>
  );
}

import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { ArrowRight, FileCode2, Plus, SlidersHorizontal, Trash2 } from "lucide-react";
import {
  refreshRouter,
  routerApi,
  routerSnap,
  type NetworkZone,
  type ZonePolicyRule
} from "../../apiRouter";
import { askConfirm } from "../../components/ConfirmDialog";
import { isAdmin } from "../../store";
import { NftPreviewModal, ZoneEditModal, ZonePolicyModal } from "./ZoneMatrixModals";

export function ZoneMatrixTab() {
  const busy = signal(false);
  const nftOpen = signal(false);

  const policyOpen = signal(false);
  const fromZone = signal("dmz");
  const toZone = signal("lan");
  const ruleAction = signal<"allow" | "drop" | "established_only">("established_only");
  const ruleProto = signal<"any" | "tcp" | "udp" | "both" | "icmp">("any");
  const rulePort = signal("");
  const ruleComment = signal("");

  const zoneModalOpen = signal(false);
  const editingZoneId = signal<string | null>(null);
  const zoneIdInput = signal("");
  const zoneLabelInput = signal("");
  const zoneDescInput = signal("");
  const zoneIfacesInput = signal("");

  const zones = computed(() => routerSnap()?.zones ?? []);
  const policies = computed(() => routerSnap()?.zone_policies ?? []);
  const vlans = computed(() => routerSnap()?.vlans ?? []);
  const vpnGateways = computed(() => routerSnap()?.vpn_gateways ?? []);

  function wildcardPolicy(from: string, to: string): ZonePolicyRule | undefined {
    return policies().find(
      (p) => p.enabled && p.from_zone === from && p.to_zone === to && p.protocol === "any" && !p.port
    );
  }

  function portExceptions(from: string, to: string): ZonePolicyRule[] {
    return policies().filter(
      (p) =>
        p.enabled &&
        p.from_zone === from &&
        p.to_zone === to &&
        (p.protocol !== "any" || Boolean(p.port))
    );
  }

  function effectiveIfaces(z: NetworkZone): string[] {
    const set = new Set<string>(z.interfaces);
    for (const v of vlans()) {
      if (v.enabled && v.zone === z.id) set.add(v.bridge_name);
    }
    if (z.id === "vpn") {
      for (const gw of vpnGateways()) {
        if (gw.enabled) set.add(gw.interface);
      }
    }
    return Array.from(set);
  }

  function openCellModal(from: string, to: string) {
    if (!isAdmin() || from === to) return;
    const existing = wildcardPolicy(from, to);
    fromZone.set(from);
    toZone.set(to);
    ruleAction.set(existing?.action ?? "established_only");
    ruleProto.set("any");
    rulePort.set("");
    ruleComment.set("");
    policyOpen.set(true);
  }

  async function quickSetWildcard(action: "allow" | "drop" | "established_only") {
    busy.set(true);
    try {
      const snap = await routerApi.createZonePolicy({
        from_zone: fromZone(),
        to_zone: toZone(),
        action,
        protocol: "any",
        port: "",
        comment: `${fromZone().toUpperCase()} -> ${toZone().toUpperCase()} (${action})`,
        replace_wildcard: true
      });
      routerSnap.set(snap);
      policyOpen.set(false);
      toast.success(`Set ${fromZone().toUpperCase()} → ${toZone().toUpperCase()} to ${action}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update zone policy");
    } finally {
      busy.set(false);
    }
  }

  async function handleAddPolicy(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      const isWildcard = ruleProto() === "any" && !rulePort().trim();
      const snap = await routerApi.createZonePolicy({
        from_zone: fromZone(),
        to_zone: toZone(),
        action: ruleAction(),
        protocol: ruleProto(),
        port: rulePort().trim(),
        comment: ruleComment().trim(),
        replace_wildcard: isWildcard
      });
      routerSnap.set(snap);
      policyOpen.set(false);
      toast.success("Zone firewall policy applied");
    } catch (err: any) {
      toast.error(err?.message || "Failed to save zone policy");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeletePolicy(id: string) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deleteZonePolicy(id));
      toast.info("Zone policy removed");
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete zone policy");
    } finally {
      busy.set(false);
    }
  }

  function openNewZone() {
    editingZoneId.set(null);
    zoneIdInput.set("");
    zoneLabelInput.set("");
    zoneDescInput.set("");
    zoneIfacesInput.set("");
    zoneModalOpen.set(true);
  }

  function openEditZone(z: NetworkZone) {
    editingZoneId.set(z.id);
    zoneIdInput.set(z.id);
    zoneLabelInput.set(z.label);
    zoneDescInput.set(z.description);
    zoneIfacesInput.set(z.interfaces.join(", "));
    zoneModalOpen.set(true);
  }

  async function handleSaveZone(e: Event) {
    e.preventDefault();
    const ifaces = zoneIfacesInput()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    busy.set(true);
    try {
      const editId = editingZoneId();
      if (editId) {
        routerSnap.set(
          await routerApi.updateZone(editId, {
            label: zoneLabelInput().trim() || editId,
            description: zoneDescInput().trim(),
            interfaces: ifaces
          })
        );
        toast.success(`Updated zone ${editId}`);
      } else {
        const id = zoneIdInput().trim().toLowerCase();
        if (!id) {
          toast.error("Zone ID is required");
          return;
        }
        routerSnap.set(
          await routerApi.createZone({
            id,
            label: zoneLabelInput().trim() || id.toUpperCase(),
            description: zoneDescInput().trim(),
            interfaces: ifaces
          })
        );
        toast.success(`Created zone ${id}`);
      }
      zoneModalOpen.set(false);
    } catch (err: any) {
      toast.error(err?.message || "Failed to save security zone");
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteZone(z: NetworkZone) {
    const ok = await askConfirm({
      title: `Delete security zone "${z.label}"?`,
      description: "Removes this custom zone and any zone firewall rules referencing it.",
      confirmLabel: "Delete Zone",
      danger: true
    });
    if (!ok) return;
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deleteZone(z.id));
      toast.info(`Deleted zone ${z.id}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to delete zone");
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
            <div class="panel-title">Zone-Based Firewall Matrix (nftables)</div>
            <div class="panel-sub">
              Click any From → To cell to isolate zones (e.g. DMZ → LAN: Established Only) or punch port-specific exceptions. Compiled into isolated table inet klyro_router.
            </div>
          </div>
          <div class="row" style="gap: 8px">
            <button
              type="button"
              class="btn btn-sm"
              onClick={() => nftOpen.set(true)}
            >
              <FileCode2 size={13} />
              <span>Inspect nftables</span>
            </button>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => openCellModal("dmz", "lan")}
                >
                  <Plus size={13} />
                  <span>Add Zone Rule</span>
                </button>
              )}
            </Show>
          </div>
        </div>

        <div class="table-wrap">
          <table class="tbl">
            <thead>
              <tr>
                <th style="min-width: 140px">From \ To</th>
                <For<NetworkZone> each={zones} by={(z) => `${z.id}:${z.label}`}>
                  {(col) => <th style="text-align: center">{col.label}</th>}
                </For>
              </tr>
            </thead>
            <tbody>
              <For<NetworkZone>
                each={zones}
                by={(row) =>
                  `${row.id}:${row.label}:${policies().length}:${policies()
                    .map((p) => `${p.id}:${p.action}`)
                    .join(",")}`
                }
              >
                {(row) => (
                  <tr>
                    <td style="font-weight: 600">
                      <div>{row.label}</div>
                      <div class="mono" style="font-size: 11px; color: var(--fg-muted)">
                        {effectiveIfaces(row).join(", ") || "no interfaces"}
                      </div>
                    </td>
                    <For<NetworkZone>
                      each={zones}
                      by={(col) =>
                        `${row.id}->${col.id}:${wildcardPolicy(row.id, col.id)?.action ?? "def"}:${portExceptions(row.id, col.id).length}`
                      }
                    >
                      {(col) => {
                        if (row.id === col.id) {
                          return (
                            <td style="text-align: center; color: var(--fg-muted); font-size: 12px">
                              —
                            </td>
                          );
                        }
                        const wp = wildcardPolicy(row.id, col.id);
                        const exCount = portExceptions(row.id, col.id).length;
                        const badgeClass =
                          wp?.action === "drop"
                            ? "badge badge-err"
                            : wp?.action === "established_only"
                              ? "badge badge-warn"
                              : wp?.action === "allow"
                                ? "badge badge-ok"
                                : "badge";
                        const label =
                          wp?.action === "drop"
                            ? "DROP"
                            : wp?.action === "established_only"
                              ? "ESTAB ONLY"
                              : wp?.action === "allow"
                                ? "ALLOW"
                                : "Default";
                        return (
                          <td style="text-align: center; padding: 8px">
                            <button
                              type="button"
                              class="btn btn-ghost btn-sm"
                              style="width: 100%; justify-content: center; flex-direction: column; gap: 3px; height: auto; padding: 6px 8px"
                              onClick={() => openCellModal(row.id, col.id)}
                            >
                              <span class={badgeClass}>{label}</span>
                              {exCount > 0 ? (
                                <span class="mono" style="font-size: 10px; color: var(--fg-muted)">
                                  {`+${exCount} port rule${exCount === 1 ? "" : "s"}`}
                                </span>
                              ) : null}
                            </button>
                          </td>
                        );
                      }}
                    </For>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </div>
      </section>

      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Zone Policy Rules</div>
            <div class="panel-sub">
              Port-specific rules are always evaluated before wildcard zone policies.
            </div>
          </div>
        </div>
        <Show
          when={() => policies().length > 0}
          fallback={
            <div style="padding: 20px; text-align: center; color: var(--fg-muted); font-size: 13px">
              No explicit zone rules configured — forwarded traffic uses default accept until you click a matrix cell above.
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>Direction</th>
                    <th>Action</th>
                    <th>Protocol / Port</th>
                    <th>Comment</th>
                    <th style="width: 60px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<ZonePolicyRule>
                    each={policies}
                    by={(p) => `${p.id}:${p.action}:${p.protocol}:${p.port}`}
                  >
                    {(p) => (
                      <tr>
                        <td class="mono">
                          <span class="row" style="gap: 6px">
                            <span class="badge">{p.from_zone.toUpperCase()}</span>
                            <ArrowRight size={12} />
                            <span class="badge">{p.to_zone.toUpperCase()}</span>
                          </span>
                        </td>
                        <td>
                          <span
                            class={
                              p.action === "drop"
                                ? "badge badge-err"
                                : p.action === "established_only"
                                  ? "badge badge-warn"
                                  : "badge badge-ok"
                            }
                          >
                            {p.action === "established_only" ? "ESTAB ONLY" : p.action.toUpperCase()}
                          </span>
                        </td>
                        <td class="mono">
                          {p.port
                            ? `${p.protocol}/${p.port}`
                            : p.protocol === "any"
                              ? "all traffic"
                              : p.protocol}
                        </td>
                        <td style="color: var(--fg-muted)">{p.comment || "—"}</td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                disabled={busy}
                                onClick={() => void handleDeletePolicy(p.id)}
                              >
                                <Trash2 size={13} />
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

      <section class="panel">
        <div class="panel-header">
          <div>
            <div class="panel-title">Security Zones &amp; Interface Memberships</div>
            <div class="panel-sub">
              VLAN bridges and WireGuard exit gateways automatically join their assigned zones.
            </div>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button type="button" class="btn btn-sm" onClick={openNewZone}>
                <Plus size={13} />
                <span>New Custom Zone</span>
              </button>
            )}
          </Show>
        </div>
        <div class="table-wrap">
          <table class="tbl">
            <thead>
              <tr>
                <th>Zone</th>
                <th>Description</th>
                <th>Effective Interfaces</th>
                <th style="width: 110px"></th>
              </tr>
            </thead>
            <tbody>
              <For<NetworkZone>
                each={zones}
                by={(z) => `${z.id}:${z.label}:${effectiveIfaces(z).join(",")}`}
              >
                {(z) => (
                  <tr>
                    <td>
                      <div style="font-weight: 500">{z.label}</div>
                      <div class="mono" style="font-size: 11px; color: var(--fg-muted)">
                        {z.id}
                      </div>
                    </td>
                    <td style="color: var(--fg-muted)">{z.description || "—"}</td>
                    <td class="mono">{effectiveIfaces(z).join(", ") || "—"}</td>
                    <td style="text-align: right">
                      <Show when={isAdmin}>
                        {() => (
                          <div class="row" style="justify-content: flex-end; gap: 4px">
                            <button
                              type="button"
                              class="btn btn-ghost btn-sm"
                              title="Edit zone interfaces"
                              onClick={() => openEditZone(z)}
                            >
                              <SlidersHorizontal size={13} />
                            </button>
                            {!z.builtin ? (
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title="Delete custom zone"
                                onClick={() => void handleDeleteZone(z)}
                              >
                                <Trash2 size={13} />
                              </button>
                            ) : null}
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
      </section>

      <ZonePolicyModal
        open={policyOpen}
        busy={busy}
        zones={zones}
        fromZone={fromZone}
        toZone={toZone}
        ruleAction={ruleAction}
        ruleProto={ruleProto}
        rulePort={rulePort}
        ruleComment={ruleComment}
        existingWildcardId={() => wildcardPolicy(fromZone(), toZone())?.id ?? null}
        onQuickSet={(action) => void quickSetWildcard(action)}
        onClearWildcard={() => {
          const id = wildcardPolicy(fromZone(), toZone())?.id;
          if (id) {
            policyOpen.set(false);
            void handleDeletePolicy(id);
          }
        }}
        onSubmit={(e) => void handleAddPolicy(e)}
      />

      <ZoneEditModal
        open={zoneModalOpen}
        busy={busy}
        editingZoneId={editingZoneId}
        zoneIdInput={zoneIdInput}
        zoneLabelInput={zoneLabelInput}
        zoneDescInput={zoneDescInput}
        zoneIfacesInput={zoneIfacesInput}
        onSubmit={(e) => void handleSaveZone(e)}
      />

      <NftPreviewModal
        open={nftOpen}
        script={() => routerSnap()?.rendered_nft ?? ""}
      />
    </div>
  );
}

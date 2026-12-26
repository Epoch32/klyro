import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, Pin, Play, Plus, RefreshCw, Trash2 } from "lucide-react";
import { api } from "../../api";
import {
  refreshRouter,
  routerApi,
  routerSnap,
  type ActiveDhcpLease,
  type DhcpReservation
} from "../../api/router";
import { Modal } from "../../components/Modal";
import { installHostComponent, isAdmin, networks, refreshNetworking } from "../../store";

function fmtExpiry(epoch: number): string {
  if (!epoch) return "Static";
  const diff = epoch - Math.floor(Date.now() / 1000);
  if (diff <= 0) return "Expired";
  if (diff < 3600) return `${Math.ceil(diff / 60)}m`;
  return `${(diff / 3600).toFixed(1)}h`;
}

export function DhcpSection() {
  const leases = signal<ActiveDhcpLease[]>([]);
  const leaseTick = signal(0);
  const busy = signal(false);
  const modalOpen = signal(false);
  const mac = signal("");
  const ip = signal("");
  const hostname = signal("");
  const comment = signal("");

  const reservations = computed(() => routerSnap()?.dhcp_reservations ?? []);
  const dnsmasq = computed(() => networks().dnsmasq ?? null);

  async function toggleDefaultDhcp(nextEnabled: boolean) {
    busy.set(true);
    try {
      await api.updateDnsConfig({ enable_dhcp: nextEnabled });
      await refreshNetworking();
      await refreshLeases();
      toast.success(nextEnabled ? "Default network DHCP enabled" : "Default network DHCP disabled");
    } catch (err: any) {
      toast.error(err?.message || "Failed to update DHCP setting");
    } finally {
      busy.set(false);
    }
  }

  async function handleStartReloadDhcp() {
    busy.set(true);
    try {
      await api.reloadDns();
      await refreshNetworking();
      await refreshLeases();
      toast.success("DHCP service reloaded");
    } catch (err: any) {
      toast.error(err?.message || "Failed to reload DHCP service");
    } finally {
      busy.set(false);
    }
  }

  async function refreshLeases() {
    try {
      const res = await routerApi.listDhcpLeases();
      leases.set(res.leases);
      leaseTick.update((n) => n + 1);
    } catch {
      // Ignore if dnsmasq has not written dhcp.leases yet
    }
  }

  function openAdd(preset?: ActiveDhcpLease) {
    mac.set(preset?.mac ?? "");
    ip.set(preset?.ip ?? "");
    hostname.set(preset?.hostname ?? "");
    comment.set("");
    modalOpen.set(true);
  }

  async function handleSave(e: Event) {
    e.preventDefault();
    if (!mac().trim() || !ip().trim()) {
      toast.error("MAC address and static IPv4 address are required");
      return;
    }
    busy.set(true);
    try {
      const snap = await routerApi.createDhcpReservation({
        mac: mac().trim(),
        ip: ip().trim(),
        hostname: hostname().trim(),
        comment: comment().trim()
      });
      routerSnap.set(snap);
      modalOpen.set(false);
      await refreshNetworking();
      await refreshLeases();
      toast.success(`Reserved ${ip().trim()} for ${mac().trim()}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to save DHCP reservation");
      await refreshRouter();
    } finally {
      busy.set(false);
    }
  }

  async function handleDelete(r: DhcpReservation) {
    busy.set(true);
    try {
      routerSnap.set(await routerApi.deleteDhcpReservation(r.id));
      await refreshNetworking();
      await refreshLeases();
      toast.info(`Removed DHCP reservation ${r.mac}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to remove DHCP reservation");
      await refreshRouter();
    } finally {
      busy.set(false);
    }
  }

  void refreshLeases();

  return (
    <div style="display: flex; flex-direction: column; gap: 14px">
      <section class="panel" style="padding: 12px 16px">
        <div class="row" style="justify-content: space-between; flex-wrap: wrap; gap: 10px">
          <div class="row" style="gap: 10px; flex-wrap: wrap">
            <span style="font-weight: 600; font-size: 13px">DHCP Server</span>
            <span
              class={() => {
                const d = dnsmasq();
                if (d?.running) return "badge badge-ok";
                if (d && !d.installed) return "badge badge-warn";
                return "badge";
              }}
            >
              {() => {
                const d = dnsmasq();
                if (d?.running) return "Active";
                if (d && !d.installed) return "Not installed";
                return "Stopped";
              }}
            </span>
            <Show when={() => Boolean(dnsmasq())}>
              {() => (
                <label class="row" style="gap: 6px; cursor: pointer; font-size: 12.5px">
                  <input
                    type="checkbox"
                    disabled={() => !isAdmin() || busy()}
                    checked={() => dnsmasq()?.dhcp_enabled ?? false}
                    onChange={(e: Event) =>
                      void toggleDefaultDhcp((e.target as HTMLInputElement).checked)
                    }
                  />
                  <span class="panel-sub">Serve DHCP on default bridge (nxbr0)</span>
                </label>
              )}
            </Show>
            <Show when={() => Boolean(dnsmasq()?.last_error)}>
              {() => (
                <span class="mono" style="font-size: 11px; color: var(--err)">
                  {() => dnsmasq()?.last_error}
                </span>
              )}
            </Show>
          </div>
          <Show when={isAdmin}>
            {() => (
              <div class="row" style="gap: 8px">
                <Show
                  when={() => Boolean(dnsmasq() && !dnsmasq()?.installed)}
                  fallback={
                    <button
                      type="button"
                      class="btn btn-sm"
                      disabled={busy}
                      onClick={() => void handleStartReloadDhcp()}
                    >
                      <Play size={12} />
                      <span>{() => (dnsmasq()?.running ? "Reload DHCP" : "Start DHCP")}</span>
                    </button>
                  }
                >
                  {() => (
                    <button
                      type="button"
                      class="btn btn-primary btn-sm"
                      onClick={() => void installHostComponent("dnsmasq")}
                    >
                      <Download size={12} />
                      <span>Install DHCP Service</span>
                    </button>
                  )}
                </Show>
              </div>
            )}
          </Show>
        </div>
      </section>

      <div class="grid-2" style="align-items: start">
      <section class="panel">
        <div class="panel-header">
          <div class="panel-title">Static DHCP Reservations</div>
          <Show when={isAdmin}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => openAdd()}
              >
                <Plus size={13} />
                <span>Add Reservation</span>
              </button>
            )}
          </Show>
        </div>

        <Show
          when={() => reservations().length > 0}
          fallback={
            <div style="padding: 16px; text-align: center; color: var(--fg-muted); font-size: 13px">
              No static DHCP reservations yet. Add one manually or click Pin on any active lease.
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>MAC Address</th>
                    <th>Static IP</th>
                    <th>Hostname</th>
                    <th style="width: 50px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<DhcpReservation>
                    each={reservations}
                    by={(r) => `${r.id}:${r.mac}:${r.ip}:${r.hostname}`}
                  >
                    {(r) => (
                      <tr>
                        <td class="mono">{r.mac}</td>
                        <td class="mono">{r.ip}</td>
                        <td class="mono">{r.hostname || "—"}</td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                disabled={busy}
                                onClick={() => void handleDelete(r)}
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
          <div class="panel-title">Active DHCP Leases</div>
          <button
            type="button"
            class="btn btn-sm"
            onClick={() => void refreshLeases()}
          >
            <RefreshCw size={13} />
            <span>Refresh</span>
          </button>
        </div>

        <Show
          when={() => leases().length > 0}
          fallback={
            <div style="padding: 16px; text-align: center; color: var(--fg-muted); font-size: 13px">
              No active dynamic DHCP leases reported yet.
            </div>
          }
        >
          {() => (
            <div class="table-wrap">
              <table class="tbl">
                <thead>
                  <tr>
                    <th>IP</th>
                    <th>MAC</th>
                    <th>Hostname</th>
                    <th>TTL</th>
                    <th style="width: 50px"></th>
                  </tr>
                </thead>
                <tbody>
                  <For<ActiveDhcpLease>
                    each={leases}
                    by={(l) => `${leaseTick()}:${l.mac}:${l.ip}:${l.hostname}:${l.expires_epoch}`}
                  >
                    {(l) => (
                      <tr>
                        <td class="mono">{l.ip}</td>
                        <td class="mono">{l.mac}</td>
                        <td class="mono">{l.hostname || "—"}</td>
                        <td class="mono">{fmtExpiry(l.expires_epoch)}</td>
                        <td style="text-align: right">
                          <Show when={isAdmin}>
                            {() => (
                              <button
                                type="button"
                                class="btn btn-ghost btn-sm"
                                title="Pin as static reservation"
                                onClick={() => openAdd(l)}
                              >
                                <Pin size={13} />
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

      <Modal open={modalOpen} onOpenChange={(v) => modalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleSave(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Add Static DHCP Reservation</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => modalOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <div class="grid-2">
              <div class="field">
                <label class="field-label">MAC Address</label>
                <input
                  class="input mono"
                  placeholder="52:54:00:ab:cd:ef"
                  value={mac}
                  onInput={(e: Event) => mac.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">IPv4 Address</label>
                <input
                  class="input mono"
                  placeholder="10.42.20.50"
                  value={ip}
                  onInput={(e: Event) => ip.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="grid-2">
              <div class="field">
                <label class="field-label">Hostname (optional)</label>
                <input
                  class="input mono"
                  placeholder="proxmox-backup"
                  value={hostname}
                  onInput={(e: Event) => hostname.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Comment</label>
                <input
                  class="input"
                  placeholder="NAS management NIC"
                  value={comment}
                  onInput={(e: Event) => comment.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => modalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Saving…" : "Save Reservation")}
              </button>
            </div>
          </form>
        )}
      </Modal>
      </div>
    </div>
  );
}

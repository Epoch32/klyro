import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Plus, Power, Trash2 } from "lucide-react";
import { remoteAccessApi, type WolDevice } from "../../api/remoteAccess";
import { Modal } from "../../components/Modal";
import { canOperate, fmtAgo, isAdmin } from "../../store";

/** Wake-on-LAN device registry & power-on controls on the Machines page. */
export function WolDevicesPanel() {
  const devices = signal<WolDevice[]>([]);
  const busy = signal(false);
  const modalOpen = signal(false);
  const wId = signal("");
  const wName = signal("");
  const wMac = signal("");
  const wBcast = signal("255.255.255.255");
  const wNotes = signal("");

  async function refresh() {
    try {
      const ov = await remoteAccessApi.overview();
      devices.set(ov.wol_devices);
    } catch {
      // Non-fatal if remote access backend is still initializing
    }
  }

  function openAdd() {
    wId.set("");
    wName.set("");
    wMac.set("");
    wBcast.set("255.255.255.255");
    wNotes.set("");
    modalOpen.set(true);
  }

  async function handleSave(e: Event) {
    e.preventDefault();
    if (!wId().trim() || !wMac().trim()) {
      toast.error("Device ID and MAC address are required");
      return;
    }
    busy.set(true);
    try {
      await remoteAccessApi.upsertWol({
        id: wId().trim(),
        name: wName().trim() || wId().trim(),
        mac: wMac().trim(),
        broadcast_ip: wBcast().trim() || "255.255.255.255",
        port: 9,
        notes: wNotes().trim()
      });
      modalOpen.set(false);
      toast.success("Saved Wake-on-LAN device");
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save device");
    } finally {
      busy.set(false);
    }
  }

  async function wakeDevice(w: WolDevice) {
    busy.set(true);
    try {
      await remoteAccessApi.wakeWol(w.id);
      toast.success(`Sent Wake-on-LAN packet to ${w.name}`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Wake-on-LAN failed");
    } finally {
      busy.set(false);
    }
  }

  async function removeWol(id: string) {
    busy.set(true);
    try {
      await remoteAccessApi.deleteWol(id);
      toast.info(`Removed ${id}`);
      await refresh();
    } catch (err: any) {
      toast.error(err?.message || "Failed to remove device");
    } finally {
      busy.set(false);
    }
  }

  void refresh();

  return (
    <>
      <section class="table-shell" style="margin-top: 18px">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            <Power size={14} color="#9ed1b2" />
            <span class="panel-title">Wake-on-LAN Devices</span>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button type="button" class="btn btn-primary btn-sm" onClick={openAdd}>
                <Plus size={12} />
                <span>Add Device</span>
              </button>
            )}
          </Show>
        </div>

        <table>
          <thead>
            <tr>
              <th>Device</th>
              <th>MAC Address</th>
              <th>Last Woken</th>
              <th style="width: 130px; text-align: right">Action</th>
            </tr>
          </thead>
          <tbody>
            <For<WolDevice>
              each={devices}
              by={(w) => `${w.id}:${w.mac}:${w.last_woken_ms}:${canOperate()}:${isAdmin()}`}
              fallback={
                <tr>
                  <td colSpan={4}>
                    <div class="empty">
                      No Wake-on-LAN devices saved yet. Add a machine to wake it remotely.
                    </div>
                  </td>
                </tr>
              }
            >
              {(w) => (
                <tr>
                  <td>
                    <div style="font-weight: 700">{w.name}</div>
                    {w.notes ? <div class="panel-sub">{w.notes}</div> : null}
                  </td>
                  <td class="mono">{w.mac}</td>
                  <td class="mono panel-sub">
                    {w.last_woken_ms > 0 ? fmtAgo(w.last_woken_ms) : "Never"}
                  </td>
                  <td style="text-align: right">
                    <div class="row" style="gap: 4px; justify-content: flex-end">
                      <Show when={canOperate}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-primary btn-sm"
                            disabled={busy}
                            onClick={() => void wakeDevice(w)}
                          >
                            <Power size={12} />
                            <span>Wake</span>
                          </button>
                        )}
                      </Show>
                      <Show when={isAdmin}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-ghost btn-sm"
                            style="color: var(--rose)"
                            disabled={busy}
                            onClick={() => void removeWol(w.id)}
                          >
                            <Trash2 size={12} />
                          </button>
                        )}
                      </Show>
                    </div>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      <Modal open={modalOpen} onOpenChange={(v) => modalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleSave(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Add Wake-on-LAN Device</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => modalOpen.set(false)}
              >
                ✕
              </button>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">Device ID</label>
                <input
                  class="input mono"
                  placeholder="gaming-pc"
                  value={wId}
                  onInput={(e: Event) => wId.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Name</label>
                <input
                  class="input"
                  placeholder="Office Desktop"
                  value={wName}
                  onInput={(e: Event) => wName.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field-row">
              <div class="field">
                <label class="field-label">MAC Address</label>
                <input
                  class="input mono"
                  placeholder="AA:BB:CC:DD:EE:FF"
                  value={wMac}
                  onInput={(e: Event) => wMac.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Broadcast IP</label>
                <input
                  class="input mono"
                  value={wBcast}
                  onInput={(e: Event) => wBcast.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>
            <div class="field">
              <label class="field-label">Notes (optional)</label>
              <input
                class="input"
                value={wNotes}
                onInput={(e: Event) => wNotes.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => modalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                Save Device
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}

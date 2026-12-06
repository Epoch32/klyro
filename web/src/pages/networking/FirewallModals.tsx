import { For, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { api, type FirewallSnapshot, type WorkloadItem } from "../../api";
import { Modal } from "../../components/Modal";
import { workloads } from "../../store";

export function AddFirewallRuleModal({
  open,
  onSaved
}: {
  open: ReturnType<typeof signal<boolean>>;
  onSaved: (snap: FirewallSnapshot) => void;
}) {
  const dir = signal<"input" | "forward">("input");
  const action = signal<"accept" | "drop" | "reject">("accept");
  const proto = signal<"tcp" | "udp" | "both" | "icmp">("tcp");
  const port = signal("");
  const source = signal("");
  const comment = signal("");
  const busy = signal(false);

  async function handleSubmit(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      const next = await api.addFirewallRule({
        direction: dir(),
        action: action(),
        protocol: proto(),
        port: port().trim(),
        source_cidr: source().trim(),
        comment: comment().trim()
      });
      open.set(false);
      port.set("");
      source.set("");
      comment.set("");
      onSaved(next);
      toast.success("Firewall rule applied");
    } catch (err: any) {
      toast.error(err?.message || "Failed to add firewall rule");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal open={open} onOpenChange={(v) => open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={(e: Event) => void handleSubmit(e)}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Add Firewall Rule</h2>
              <p class="panel-sub">Adds an nftables rule to table inet klyro_fw.</p>
            </div>
            <button type="button" class="btn btn-ghost btn-sm" onClick={() => open.set(false)}>
              ✕
            </button>
          </div>
          <div class="field-row">
            <div class="field">
              <label class="field-label">Direction</label>
              <select
                class="input"
                value={dir}
                onChange={(e: Event) =>
                  dir.set((e.target as HTMLSelectElement).value as "input" | "forward")
                }
              >
                <option value="input">Input (Host)</option>
                <option value="forward">Forward (SDN / Routed)</option>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Action</label>
              <select
                class="input"
                value={action}
                onChange={(e: Event) =>
                  action.set(
                    (e.target as HTMLSelectElement).value as "accept" | "drop" | "reject"
                  )
                }
              >
                <option value="accept">Accept</option>
                <option value="drop">Drop</option>
                <option value="reject">Reject</option>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Protocol</label>
              <select
                class="input"
                value={proto}
                onChange={(e: Event) =>
                  proto.set(
                    (e.target as HTMLSelectElement).value as "tcp" | "udp" | "both" | "icmp"
                  )
                }
              >
                <option value="tcp">TCP</option>
                <option value="udp">UDP</option>
                <option value="both">TCP + UDP</option>
                <option value="icmp">ICMP</option>
              </select>
            </div>
          </div>
          <div class="field-row">
            <div class="field">
              <label class="field-label">Port or Range (optional)</label>
              <input
                class="input mono"
                placeholder="25565 or 60000-60100"
                value={port}
                onInput={(e: Event) => port.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Source IPv4 / CIDR (optional)</label>
              <input
                class="input mono"
                placeholder="10.0.0.0/8"
                value={source}
                onInput={(e: Event) => source.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>
          <div class="field">
            <label class="field-label">Comment</label>
            <input
              class="input"
              placeholder="Allow WireGuard VPN"
              value={comment}
              onInput={(e: Event) => comment.set((e.target as HTMLInputElement).value)}
            />
          </div>
          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={busy}>
              Save &amp; Apply Rule
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

export function AddPortForwardModal({
  open,
  onSaved
}: {
  open: ReturnType<typeof signal<boolean>>;
  onSaved: (snap: FirewallSnapshot) => void;
}) {
  const proto = signal<"tcp" | "udp" | "both">("tcp");
  const extPort = signal("");
  const workload = signal("");
  const targetIp = signal("");
  const targetPort = signal("");
  const comment = signal("");
  const busy = signal(false);

  function selectWorkload(wid: string) {
    workload.set(wid);
    const wk = workloads().find((w) => w.id === wid);
    if (wk?.ip) targetIp.set(wk.ip);
  }

  async function handleSubmit(e: Event) {
    e.preventDefault();
    const ext = Number(extPort());
    const dst = Number(targetPort() || extPort());
    if (!Number.isInteger(ext) || ext < 1 || ext > 65535) {
      toast.error("Enter a valid external port (1–65535)");
      return;
    }
    if (!Number.isInteger(dst) || dst < 1 || dst > 65535) {
      toast.error("Enter a valid target port (1–65535)");
      return;
    }
    busy.set(true);
    try {
      const next = await api.addPortForward({
        protocol: proto(),
        external_port: ext,
        target_ip: targetIp().trim(),
        target_port: dst,
        workload_id: workload() || null,
        comment: comment().trim()
      });
      open.set(false);
      extPort.set("");
      targetPort.set("");
      comment.set("");
      onSaved(next);
      toast.success(`Forwarded :${ext} to ${targetIp()}:${dst}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to add port forward");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal open={open} onOpenChange={(v) => open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={(e: Event) => void handleSubmit(e)}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Add Port Forward</h2>
              <p class="panel-sub">Forward a host TCP/UDP port directly to an SDN workload.</p>
            </div>
            <button type="button" class="btn btn-ghost btn-sm" onClick={() => open.set(false)}>
              ✕
            </button>
          </div>
          <div class="field">
            <label class="field-label">Target Workload (optional)</label>
            <select
              class="input mono"
              value={workload}
              onChange={(e: Event) => selectWorkload((e.target as HTMLSelectElement).value)}
            >
              <option value="">Manual IPv4 target</option>
              <For<WorkloadItem> each={workloads} by={(w) => w.id}>
                {(w) => <option value={w.id}>{`${w.id} (${w.ip || "no IP"})`}</option>}
              </For>
            </select>
          </div>
          <div class="field-row">
            <div class="field">
              <label class="field-label">Protocol</label>
              <select
                class="input"
                value={proto}
                onChange={(e: Event) =>
                  proto.set((e.target as HTMLSelectElement).value as "tcp" | "udp" | "both")
                }
              >
                <option value="tcp">TCP</option>
                <option value="udp">UDP</option>
                <option value="both">TCP + UDP</option>
              </select>
            </div>
            <div class="field">
              <label class="field-label">External Port</label>
              <input
                class="input mono"
                type="number"
                min={1}
                max={65535}
                placeholder="25565"
                value={extPort}
                onInput={(e: Event) => extPort.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>
          <div class="field-row">
            <div class="field">
              <label class="field-label">Target IPv4</label>
              <input
                class="input mono"
                placeholder="10.88.0.10"
                value={targetIp}
                onInput={(e: Event) => targetIp.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Target Port</label>
              <input
                class="input mono"
                type="number"
                min={1}
                max={65535}
                placeholder="Same as external"
                value={targetPort}
                onInput={(e: Event) => targetPort.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>
          <div class="field">
            <label class="field-label">Comment</label>
            <input
              class="input"
              placeholder="Game server or SSH jump"
              value={comment}
              onInput={(e: Event) => comment.set((e.target as HTMLInputElement).value)}
            />
          </div>
          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={busy}>
              Apply Port Forward
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

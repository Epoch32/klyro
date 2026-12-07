import { computed, effect, For, Show, signal } from "@epoch32/visage";
import { Link } from "@epoch32/visage/router";
import { toast } from "@epoch32/visage/ui";
import { AlertTriangle, Download, Plus, RotateCw, Shield, ShieldCheck, Trash2 } from "lucide-react";
import {
  api,
  type FirewallRule,
  type FirewallSnapshot,
  type PortForwardRule
} from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { hostRev, installHostComponent, isAdmin, networkingRev } from "../../store";
import { AddFirewallRuleModal, AddPortForwardModal } from "./FirewallModals";

export function FirewallTab() {
  const snap = signal<FirewallSnapshot | null>(null);
  const busy = signal(false);
  const ruleOpen = signal(false);
  const pfOpen = signal(false);

  const cfg = computed(() => snap()?.config ?? null);
  const st = computed(() => snap()?.status ?? null);

  async function refresh() {
    try {
      snap.set(await api.getFirewall());
    } catch (err: any) {
      toast.error(err?.message || "Failed to load firewall configuration");
    }
  }

  async function toggleEnabled(enabled: boolean) {
    const policy = cfg()?.default_input_policy ?? "accept";
    busy.set(true);
    try {
      snap.set(await api.updateFirewallConfig(enabled, policy));
      toast.success(enabled ? "Firewall enabled" : "Firewall disabled");
    } catch (err: any) {
      toast.error(err?.message || "Failed to update firewall state");
      await refresh();
    } finally {
      busy.set(false);
    }
  }

  async function setPolicy(policy: "accept" | "drop") {
    if (policy === "drop") {
      const ok = await askConfirm({
        title: "Switch default input policy to Drop?",
        description:
          "Blocks unsolicited inbound traffic except loopback, established connections, SDN bridge (nxbr0), SSH (22), HTTP (80), HTTPS (443), Klyro gRPC (50051), and your explicit Accept rules.",
        confirmLabel: "Set Default Drop"
      });
      if (!ok) return;
    }
    busy.set(true);
    try {
      snap.set(await api.updateFirewallConfig(cfg()?.enabled ?? true, policy));
      toast.success(`Default input policy set to ${policy}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update firewall policy");
      await refresh();
    } finally {
      busy.set(false);
    }
  }

  async function handleDeleteRule(id: string) {
    const ok = await askConfirm({
      title: "Delete firewall rule?",
      description: "Removes this rule and immediately reloads the nftables ruleset.",
      confirmLabel: "Delete Rule",
      danger: true
    });
    if (!ok) return;
    try {
      snap.set(await api.deleteFirewallRule(id));
      toast.info("Firewall rule removed");
    } catch (err: any) {
      toast.error(err?.message || "Failed to remove rule");
      await refresh();
    }
  }

  async function handleDeleteForward(pf: PortForwardRule) {
    const ok = await askConfirm({
      title: `Remove port forward :${pf.external_port}?`,
      description: `Stops forwarding external port ${pf.external_port} (${pf.protocol}) to ${pf.target_ip}:${pf.target_port}.`,
      confirmLabel: "Remove Forward",
      danger: true
    });
    if (!ok) return;
    try {
      snap.set(await api.deletePortForward(pf.id));
      toast.info(`Removed port forward :${pf.external_port}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to remove port forward");
      await refresh();
    }
  }

  async function handleApplyNow() {
    busy.set(true);
    try {
      snap.set(await api.applyFirewall());
      toast.success("Re-applied nftables ruleset");
    } catch (err: any) {
      toast.error(err?.message || "Failed to apply nftables ruleset");
      await refresh();
    } finally {
      busy.set(false);
    }
  }

  void refresh();
  let lastRevs = `${hostRev()}:${networkingRev()}`;
  effect(() => {
    const cur = `${hostRev()}:${networkingRev()}`;
    if (cur !== lastRevs) {
      lastRevs = cur;
      void refresh();
    }
  });

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 10px">
            <div class="panel-title">Host Firewall &amp; NAT Port Forwarding (nftables)</div>
            <span
              class={() =>
                cfg()?.enabled
                  ? "badge badge-sage"
                  : st()?.nft_installed
                    ? "badge badge-muted"
                    : "badge badge-peach"
              }
            >
              <span
                class={() =>
                  cfg()?.enabled
                    ? "dot dot-sage"
                    : st()?.nft_installed
                      ? "dot dot-dim"
                      : "dot dot-peach"
                }
              />
              <span>
                {() =>
                  !st()
                    ? "Checking…"
                    : !st()!.nft_installed
                      ? "nftables Not Installed"
                      : cfg()?.enabled
                        ? "Active"
                        : "Disabled"
                }
              </span>
            </span>
          </div>

          <Show when={isAdmin}>
            {() => (
              <div class="row" style="gap: 6px">
                <Show when={() => st() !== null && !st()!.nft_installed}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-primary btn-sm"
                      onClick={() => void installHostComponent("nftables")}
                    >
                      <Download size={13} />
                      <span>Install nftables</span>
                    </button>
                  )}
                </Show>
                <Show when={() => st()?.nft_installed ?? false}>
                  {() => (
                    <>
                      <button
                        type="button"
                        class="btn btn-sm"
                        disabled={busy}
                        onClick={() => void handleApplyNow()}
                      >
                        <RotateCw size={12} />
                        <span>Re-apply</span>
                      </button>
                      <button
                        type="button"
                        class={() => (cfg()?.enabled ? "btn btn-sm" : "btn btn-primary btn-sm")}
                        disabled={busy}
                        onClick={() => void toggleEnabled(!(cfg()?.enabled ?? false))}
                      >
                        {() => (cfg()?.enabled ? <Shield size={12} /> : <ShieldCheck size={12} />)}
                        <span>{() => (cfg()?.enabled ? "Disable Filter" : "Enable Filter")}</span>
                      </button>
                    </>
                  )}
                </Show>
              </div>
            )}
          </Show>
        </div>

        <div class="kv-grid">
          <div class="kv-item">
            <span class="kv-key">Default Input Policy</span>
            <div class="row" style="gap: 6px; margin-top: 2px">
              <button
                type="button"
                class={() => (cfg()?.default_input_policy === "accept" ? "pill active" : "pill")}
                disabled={() => !isAdmin() || busy()}
                onClick={() => void setPolicy("accept")}
              >
                Accept
              </button>
              <button
                type="button"
                class={() => (cfg()?.default_input_policy === "drop" ? "pill active" : "pill")}
                disabled={() => !isAdmin() || busy()}
                onClick={() => void setPolicy("drop")}
              >
                Drop (Lockout-Safe)
              </button>
            </div>
          </div>
          <div class="kv-item">
            <span class="kv-key">Protected Ports (Always Open)</span>
            <span class="kv-val mono">22, 80, 443, 50051, nxbr0</span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Managed nftables</span>
            <span class="kv-val mono">inet klyro_fw, ip klyro_nat</span>
          </div>
        </div>

        <Show when={() => Boolean(st()?.ufw_active)}>
          {() => (
            <div class="warn-banner">
              <div class="row" style="gap: 8px; align-items: center">
                <AlertTriangle size={14} />
                <span>
                  UFW is active on this host. Klyro uses isolated nftables tables, but UFW rules are
                  also evaluated.
                </span>
              </div>
            </div>
          )}
        </Show>

        <Show when={() => Boolean(st()?.last_error)}>
          {() => (
            <div class="panel-sub mono" style="color: var(--rose)">
              {() => st()?.last_error ?? ""}
            </div>
          )}
        </Show>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <div class="panel-title">Port Forwards (WAN to SDN)</div>
          <Show when={isAdmin}>
            {() => (
              <button
                type="button"
                class="btn btn-primary btn-sm"
                onClick={() => pfOpen.set(true)}
              >
                <Plus size={13} />
                <span>Add Port Forward</span>
              </button>
            )}
          </Show>
        </div>

        <table>
          <thead>
            <tr>
              <th>External Port</th>
              <th>Protocol</th>
              <th>Workload</th>
              <th>Target</th>
              <th>Comment</th>
              <th style="width: 64px" />
            </tr>
          </thead>
          <tbody>
            <For<PortForwardRule>
              each={() => cfg()?.port_forwards ?? []}
              by={(pf) =>
                `${pf.id}:${pf.external_port}:${pf.protocol}:${pf.workload_id ?? ""}:${pf.target_ip}:${pf.target_port}:${pf.comment}`
              }
              fallback={
                <tr>
                  <td colSpan={6}>
                    <div class="empty">No TCP/UDP port forwards configured.</div>
                  </td>
                </tr>
              }
            >
              {(pf) => (
                <tr>
                  <td class="mono" style="font-weight: 700">
                    {`:${pf.external_port}`}
                  </td>
                  <td>
                    <span class="badge badge-accent">{pf.protocol.toUpperCase()}</span>
                  </td>
                  <td>
                    {pf.workload_id ? (
                      <Link
                        href={`/workloads/${encodeURIComponent(pf.workload_id)}`}
                        class="badge badge-muted mono"
                        style="text-decoration: none"
                      >
                        {pf.workload_id}
                      </Link>
                    ) : (
                      <span class="panel-sub">—</span>
                    )}
                  </td>
                  <td class="mono">{`${pf.target_ip}:${pf.target_port}`}</td>
                  <td class="panel-sub">{pf.comment || "—"}</td>
                  <td>
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          style="color: var(--rose)"
                          title="Remove port forward"
                          onClick={() => void handleDeleteForward(pf)}
                        >
                          <Trash2 size={14} />
                        </button>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      <section class="table-shell">
        <div class="table-bar">
          <div class="panel-title">Host Filter Rules</div>
          <Show when={isAdmin}>
            {() => (
              <button type="button" class="btn btn-sm" onClick={() => ruleOpen.set(true)}>
                <Plus size={13} />
                <span>Add Rule</span>
              </button>
            )}
          </Show>
        </div>

        <table>
          <thead>
            <tr>
              <th>Direction</th>
              <th>Action</th>
              <th>Protocol</th>
              <th>Port</th>
              <th>Source</th>
              <th>Comment</th>
              <th style="width: 64px" />
            </tr>
          </thead>
          <tbody>
            <For<FirewallRule>
              each={() => cfg()?.rules ?? []}
              by={(r) =>
                `${r.id}:${r.direction}:${r.action}:${r.protocol}:${r.port ?? ""}:${r.source_cidr}:${r.comment}`
              }
              fallback={
                <tr>
                  <td colSpan={7}>
                    <div class="empty">No custom firewall rules defined yet.</div>
                  </td>
                </tr>
              }
            >
              {(r) => (
                <tr>
                  <td class="mono">{r.direction}</td>
                  <td>
                    <span
                      class={
                        r.action === "accept"
                          ? "badge badge-sage"
                          : r.action === "drop"
                            ? "badge badge-rose"
                            : "badge badge-peach"
                      }
                    >
                      {r.action}
                    </span>
                  </td>
                  <td class="mono">{r.protocol.toUpperCase()}</td>
                  <td class="mono">{r.port || "Any"}</td>
                  <td class="mono">{r.source_cidr || "Any"}</td>
                  <td class="panel-sub">{r.comment || "—"}</td>
                  <td>
                    <Show when={isAdmin}>
                      {() => (
                        <button
                          type="button"
                          class="btn btn-ghost btn-icon"
                          style="color: var(--rose)"
                          title="Delete firewall rule"
                          onClick={() => void handleDeleteRule(r.id)}
                        >
                          <Trash2 size={14} />
                        </button>
                      )}
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </section>

      <AddFirewallRuleModal open={ruleOpen} onSaved={(next) => snap.set(next)} />
      <AddPortForwardModal open={pfOpen} onSaved={(next) => snap.set(next)} />
    </div>
  );
}

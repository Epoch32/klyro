import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, Play, RotateCw, ShieldCheck } from "lucide-react";
import { api, type HostServiceInfo } from "../../api";
import {
  host,
  installHostComponent,
  isAdmin,
  missingComponents,
  refreshHost
} from "../../store";

export function ApplianceStackTab() {
  // HTTPS + Authelia SSO bootstrap state
  const ssoDomain = signal("");
  const ssoUser = signal("admin");
  const ssoEmail = signal("");
  const ssoPassword = signal("");
  const ssoBusy = signal(false);

  async function handleServiceAction(name: string, action: "start" | "restart") {
    try {
      const res = await api.controlService(name, action);
      toast.success(res.message);
      await refreshHost();
    } catch (err: any) {
      toast.error(err?.message || `Failed to ${action} ${name}`);
    }
  }

  async function handleBootstrapSso(e: Event) {
    e.preventDefault();
    const dom = (ssoDomain().trim() || host()?.hostname || "").trim();
    if (!dom || ssoPassword().length < 8) {
      toast.error("Enter a hostname/domain and an admin password (8+ characters)");
      return;
    }
    ssoBusy.set(true);
    try {
      const res = await api.bootstrapSso({
        domain: dom,
        admin_username: ssoUser().trim() || "admin",
        admin_email: ssoEmail().trim(),
        admin_password: ssoPassword()
      });
      ssoPassword.set("");
      toast.success(res.message);
      await refreshHost();
    } catch (err: any) {
      toast.error(err?.message || "Failed to configure HTTPS & Authelia SSO");
    } finally {
      ssoBusy.set(false);
    }
  }


  return (
              <div style="display: flex; flex-direction: column; gap: 18px">
                <section class="table-shell">
                  <div class="table-bar">
                    <div>
                      <div class="panel-title">Host Runtime &amp; Appliance Software</div>
                      <div class="panel-sub">
                        Cloud Hypervisor, QEMU/KVM, LXC, dnsmasq SDN DNS/DHCP, containerd, Caddy, Authelia, and Avahi mDNS.
                      </div>
                    </div>
                    <div class="row">
                      <button
                        type="button"
                        class="btn btn-sm"
                        onClick={() => void refreshHost()}
                      >
                        Re-scan
                      </button>
                      <Show when={() => isAdmin() && missingComponents().length > 0}>
                        {() => (
                          <button
                            type="button"
                            class="btn btn-primary btn-sm"
                            onClick={() => void installHostComponent("all")}
                          >
                            <Download size={13} />
                            <span>Install All Missing</span>
                          </button>
                        )}
                      </Show>
                    </div>
                  </div>
                  <table>
                    <thead>
                      <tr>
                        <th>Component</th>
                        <th>Unit / Binary</th>
                        <th>Status</th>
                        <th>Detail</th>
                        <th style="width: 140px" />
                      </tr>
                    </thead>
                    <tbody>
                      <For<HostServiceInfo>
                        each={() => host()?.services ?? []}
                        by={(s) => s.name}
                      >
                        {(s) => {
                          const ready = s.state === "active" || s.state === "available";
                          const isSystemdSvc =
                            s.name === "authelia" ||
                            s.name === "lldap" ||
                            s.name === "caddy" ||
                            s.name === "avahi-daemon" ||
                            s.name === "containerd";
                          return (
                            <tr>
                              <td style="font-weight: 700">{s.label}</td>
                              <td class="mono panel-sub">{s.name}</td>
                              <td>
                                <span
                                  class={
                                    ready
                                      ? "badge badge-sage"
                                      : s.state === "inactive"
                                        ? "badge badge-peach"
                                        : "badge badge-rose"
                                  }
                                >
                                  <span
                                    class={
                                      ready
                                        ? "dot dot-sage"
                                        : s.state === "inactive"
                                          ? "dot dot-peach"
                                          : "dot dot-rose"
                                    }
                                  />
                                  <span>{s.state}</span>
                                </span>
                              </td>
                              <td class="mono">{s.detail}</td>
                              <td>
                                {s.installable &&
                                (s.state === "missing" ||
                                  (!isSystemdSvc && s.state === "inactive")) &&
                                isAdmin() ? (
                                  <button
                                    type="button"
                                    class="btn btn-sm"
                                    onClick={() => void installHostComponent(s.name)}
                                  >
                                    <Download size={12} />
                                    <span>{s.state === "missing" ? "Install" : "Install FW"}</span>
                                  </button>
                                ) : isSystemdSvc && s.state === "inactive" && isAdmin() ? (
                                  <button
                                    type="button"
                                    class="btn btn-primary btn-sm"
                                    onClick={() => void handleServiceAction(s.name, "start")}
                                  >
                                    <Play size={12} />
                                    <span>Start</span>
                                  </button>
                                ) : isSystemdSvc && s.state === "active" && isAdmin() ? (
                                  <button
                                    type="button"
                                    class="btn btn-ghost btn-sm"
                                    onClick={() => void handleServiceAction(s.name, "restart")}
                                  >
                                    <RotateCw size={12} />
                                    <span>Restart</span>
                                  </button>
                                ) : null}
                              </td>
                            </tr>
                          );
                        }}
                      </For>
                    </tbody>
                  </table>
                </section>

                <Show when={isAdmin}>
                  {() => (
                    <section class="panel">
                      <div class="panel-header">
                        <div class="row" style="gap: 8px">
                          <ShieldCheck size={16} color="#b4a7e8" />
                          <div>
                            <div class="panel-title">HTTPS Reverse Proxy &amp; Authelia SSO</div>
                            <div class="panel-sub">
                              Automatically writes Caddyfile (internal TLS for .local or Let’s Encrypt
                              for public FQDNs), Authelia OIDC + PKCE config, and starts both services.
                            </div>
                          </div>
                        </div>
                      </div>

                      <form class="dialog-form" onSubmit={(e: Event) => void handleBootstrapSso(e)}>
                        <div class="field-row">
                          <div class="field">
                            <label class="field-label">Hostname or Public Domain</label>
                            <input
                              class="input mono"
                              placeholder={() => `${host()?.hostname ?? "nexus"}.local`}
                              value={ssoDomain}
                              onInput={(e: Event) =>
                                ssoDomain.set((e.target as HTMLInputElement).value)
                              }
                            />
                          </div>
                          <div class="field">
                            <label class="field-label">Admin Username</label>
                            <input
                              class="input mono"
                              placeholder="admin"
                              value={ssoUser}
                              onInput={(e: Event) =>
                                ssoUser.set((e.target as HTMLInputElement).value)
                              }
                            />
                          </div>
                        </div>
                        <div class="field-row">
                          <div class="field">
                            <label class="field-label">Admin Email (optional)</label>
                            <input
                              class="input mono"
                              placeholder="admin@example.com"
                              value={ssoEmail}
                              onInput={(e: Event) =>
                                ssoEmail.set((e.target as HTMLInputElement).value)
                              }
                            />
                          </div>
                          <div class="field">
                            <label class="field-label">Admin Password (8+ chars)</label>
                            <input
                              class="input"
                              type="password"
                              placeholder="Hashed with Argon2id on host"
                              value={ssoPassword}
                              onInput={(e: Event) =>
                                ssoPassword.set((e.target as HTMLInputElement).value)
                              }
                            />
                          </div>
                        </div>
                        <div class="row" style="justify-content: flex-end">
                          <button type="submit" class="btn btn-primary" disabled={ssoBusy}>
                            {() =>
                              ssoBusy() ? "Configuring & Starting…" : "Configure & Start HTTPS + SSO"
                            }
                          </button>
                        </div>
                      </form>
                    </section>
                  )}
                </Show>
              </div>
  );
}

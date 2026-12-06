import { computed, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import {
  ArrowRight,
  Box,
  Download,
  Network,
  Play,
  RefreshCw,
  RotateCw,
  ShieldCheck
} from "lucide-react";
import { api, type HostServiceInfo } from "../../api";
import { Modal } from "../../components/Modal";
import {
  host,
  installHostComponent,
  isAdmin,
  missingComponents,
  refreshHost,
  taskDrawerOpen
} from "../../store";

interface ServiceMeta {
  group: "compute" | "network" | "identity";
  summary: string;
  isDaemon?: boolean;
}

const SERVICE_META: Record<string, ServiceMeta> = {
  "cloud-hypervisor": {
    group: "compute",
    summary: "Lightweight microVMs with EDK2 UEFI"
  },
  qemu: {
    group: "compute",
    summary: "Full KVM virtual machines and ISO installs"
  },
  lxc: {
    group: "compute",
    summary: "Unprivileged Linux system containers"
  },
  containerd: {
    group: "compute",
    summary: "OCI container runtime (with youki)",
    isDaemon: true
  },
  caddy: {
    group: "network",
    summary: "Automatic HTTPS reverse proxy and TLS",
    isDaemon: true
  },
  dnsmasq: {
    group: "network",
    summary: "SDN bridge DNS and DHCP leases"
  },
  "avahi-daemon": {
    group: "network",
    summary: "Local .local mDNS host discovery",
    isDaemon: true
  },
  authelia: {
    group: "identity",
    summary: "OIDC login portal, 2FA, and passkeys",
    isDaemon: true
  },
  lldap: {
    group: "identity",
    summary: "Transactional LDAP user and group directory",
    isDaemon: true
  }
};

function statusLabel(s: HostServiceInfo): string {
  if (s.state === "active") return "Running";
  if (s.state === "available") return "Ready";
  if (s.state === "inactive") {
    return s.name === "cloud-hypervisor" ? "Missing Firmware" : "Stopped";
  }
  return "Not Installed";
}

function needsAttentionDetail(s: HostServiceInfo): string | null {
  if (s.state === "active" || s.state === "available" || s.state === "missing") return null;
  const d = (s.detail || "").trim();
  if (!d || d === "installed, not running" || d === "installed (systemd: inactive)") return null;
  return d;
}

export function ApplianceStackTab(props: { onOpenSso?: () => void }) {
  const busyService = signal<string | null>(null);
  const rescanning = signal(false);

  // HTTPS + Authelia initial bootstrap modal
  const httpsModalOpen = signal(false);
  const ssoDomain = signal("");
  const ssoUser = signal("admin");
  const ssoEmail = signal("");
  const ssoPassword = signal("");
  const ssoBusy = signal(false);

  const allServices = computed<HostServiceInfo[]>(() => host()?.services ?? []);
  const klyrodSvc = computed(() => allServices().find((s) => s.name === "klyrod"));
  const kvmSvc = computed(() => allServices().find((s) => s.name === "kvm"));

  const managedServices = computed(() =>
    allServices().filter((s) => s.name !== "klyrod" && s.name !== "kvm")
  );
  const readyCount = computed(
    () =>
      managedServices().filter((s) => s.state === "active" || s.state === "available").length
  );
  const ssoActive = computed(() => {
    const caddy = allServices().find((s) => s.name === "caddy");
    const authelia = allServices().find((s) => s.name === "authelia");
    return caddy?.state === "active" && authelia?.state === "active";
  });

  const byGroup = (group: "compute" | "network" | "identity") =>
    computed(() =>
      managedServices().filter((s) => SERVICE_META[s.name]?.group === group)
    );

  const computeServices = byGroup("compute");
  const networkServices = byGroup("network");
  const identityServices = byGroup("identity");
  const otherServices = computed(() =>
    managedServices().filter((s) => !SERVICE_META[s.name])
  );

  async function handleRescan() {
    rescanning.set(true);
    try {
      await refreshHost();
    } finally {
      rescanning.set(false);
    }
  }

  async function handleServiceAction(name: string, action: "start" | "restart") {
    busyService.set(name);
    try {
      const res = await api.controlService(name, action);
      toast.success(res.message);
      await refreshHost();
    } catch (err: any) {
      toast.error(err?.message || `Failed to ${action} ${name}`);
    } finally {
      busyService.set(null);
    }
  }

  async function handleInstall(name: string) {
    await installHostComponent(name);
    taskDrawerOpen.set(true);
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
      httpsModalOpen.set(false);
      toast.success(res.message);
      await refreshHost();
    } catch (err: any) {
      toast.error(err?.message || "Failed to configure HTTPS & Authelia SSO");
    } finally {
      ssoBusy.set(false);
    }
  }

  function renderGroup(
    title: string,
    icon: any,
    items: () => HostServiceInfo[],
    headerAction?: any
  ) {
    return (
      <section class="table-shell">
        <div class="table-bar">
          <div class="row" style="gap: 8px">
            {icon}
            <div class="panel-title">{title}</div>
          </div>
          {headerAction ?? null}
        </div>
        <table>
          <thead>
            <tr>
              <th>Component</th>
              <th style="width: 150px">Status</th>
              <th style="width: 140px; text-align: right">Action</th>
            </tr>
          </thead>
          <tbody>
            <For<HostServiceInfo>
              each={items}
              by={(s) => `${s.name}:${s.state}:${s.detail}`}
            >
              {(s) => {
                const meta = SERVICE_META[s.name];
                const isDaemon = Boolean(meta?.isDaemon);
                const ready = s.state === "active" || s.state === "available";
                const warnDetail = needsAttentionDetail(s);
                return (
                  <tr>
                    <td>
                      <div style="font-weight: 700">{s.label}</div>
                      <div class="panel-sub">{meta?.summary ?? s.detail}</div>
                      {warnDetail ? (
                        <div class="mono" style="font-size: 11.5px; color: var(--peach); margin-top: 3px">
                          {warnDetail}
                        </div>
                      ) : null}
                    </td>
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
                        <span>{statusLabel(s)}</span>
                      </span>
                    </td>
                    <td style="text-align: right">
                      {s.installable &&
                      (s.state === "missing" || (!isDaemon && s.state === "inactive")) &&
                      isAdmin() ? (
                        <button
                          type="button"
                          class="btn btn-sm"
                          onClick={() => void handleInstall(s.name)}
                        >
                          <Download size={12} />
                          <span>{s.state === "missing" ? "Install" : "Install FW"}</span>
                        </button>
                      ) : isDaemon && s.state === "inactive" && isAdmin() ? (
                        <button
                          type="button"
                          class="btn btn-primary btn-sm"
                          disabled={() => busyService() === s.name}
                          onClick={() => void handleServiceAction(s.name, "start")}
                        >
                          <Play size={12} />
                          <span>{() => (busyService() === s.name ? "Starting…" : "Start")}</span>
                        </button>
                      ) : isDaemon && s.state === "active" && isAdmin() ? (
                        <button
                          type="button"
                          class="btn btn-ghost btn-sm"
                          disabled={() => busyService() === s.name}
                          onClick={() => void handleServiceAction(s.name, "restart")}
                        >
                          <RotateCw size={12} />
                          <span>{() => (busyService() === s.name ? "Restarting…" : "Restart")}</span>
                        </button>
                      ) : (
                        <span class="panel-sub">—</span>
                      )}
                    </td>
                  </tr>
                );
              }}
            </For>
          </tbody>
        </table>
      </section>
    );
  }

  return (
    <div style="display: flex; flex-direction: column; gap: 18px">
      {/* Compact Host Readiness Summary */}
      <section class="panel">
        <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
          <div>
            <div class="panel-title">Appliance Stack</div>
            <div class="panel-sub">
              Core runtimes, edge networking, and identity services installed on this node.
            </div>
          </div>
          <div class="row" style="gap: 8px">
            <button
              type="button"
              class="btn btn-sm"
              disabled={rescanning}
              onClick={() => void handleRescan()}
            >
              <RefreshCw size={12} />
              <span>Re-scan</span>
            </button>
            <Show when={isAdmin}>
              {() => (
                <button
                  type="button"
                  class={() => (ssoActive() ? "btn btn-sm" : "btn btn-primary btn-sm")}
                  onClick={() => httpsModalOpen.set(true)}
                >
                  <ShieldCheck size={12} />
                  <span>{() => (ssoActive() ? "HTTPS Setup" : "Configure HTTPS & SSO")}</span>
                </button>
              )}
            </Show>
            <Show when={() => isAdmin() && missingComponents().length > 0}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary btn-sm"
                  onClick={() => void handleInstall("all")}
                >
                  <Download size={12} />
                  <span>{() => `Install Missing (${missingComponents().length})`}</span>
                </button>
              )}
            </Show>
          </div>
        </div>

        <div class="kv-grid">
          <div class="kv-item">
            <span class="kv-key">Stack Readiness</span>
            <span class="kv-val">
              <span
                class={() =>
                  readyCount() === managedServices().length && managedServices().length > 0
                    ? "badge badge-sage"
                    : "badge badge-peach"
                }
              >
                <span
                  class={() =>
                    readyCount() === managedServices().length && managedServices().length > 0
                      ? "dot dot-sage"
                      : "dot dot-peach"
                  }
                />
                <span>{() => `${readyCount()} / ${managedServices().length} Ready`}</span>
              </span>
            </span>
          </div>
          <div class="kv-item">
            <span class="kv-key">KVM Acceleration</span>
            <span class="kv-val">
              <span
                class={() =>
                  kvmSvc()?.state === "available" ? "badge badge-sage" : "badge badge-rose"
                }
              >
                <span
                  class={() =>
                    kvmSvc()?.state === "available" ? "dot dot-sage" : "dot dot-rose"
                  }
                />
                <span>
                  {() => (kvmSvc()?.state === "available" ? "/dev/kvm Ready" : "Unavailable")}
                </span>
              </span>
            </span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Control Plane</span>
            <span class="kv-val mono">
              {() => (klyrodSvc() ? `klyrod (${klyrodSvc()!.detail})` : "klyrod")}
            </span>
          </div>
        </div>
      </section>

      {renderGroup("Compute Runtimes", <Box size={15} color="#b4a7e8" />, computeServices)}

      {renderGroup("Networking & Edge", <Network size={15} color="#9ed1b2" />, networkServices)}

      {renderGroup(
        "Identity & Directory",
        <ShieldCheck size={15} color="#e8c49e" />,
        identityServices,
        props.onOpenSso ? (
          <button type="button" class="btn btn-sm" onClick={props.onOpenSso}>
            <span>Manage SSO</span>
            <ArrowRight size={12} />
          </button>
        ) : null
      )}

      <Show when={() => otherServices().length > 0}>
        {() => renderGroup("Additional Components", <Box size={15} color="#a8a8b5" />, otherServices)}
      </Show>

      {/* Initial HTTPS + Authelia Bootstrap Modal */}
      <Modal open={httpsModalOpen} onOpenChange={(v) => httpsModalOpen.set(v)}>
        {() => (
          <>
            <div>
              <div class="panel-title">Configure HTTPS &amp; Authelia SSO</div>
              <div class="panel-sub">
                Generates Caddyfile (internal TLS for .local or Let’s Encrypt for public domains),
                bootstraps Authelia OIDC, and starts both services.
              </div>
            </div>
            <form class="dialog-form" onSubmit={(e: Event) => void handleBootstrapSso(e)}>
              <Show when={ssoActive}>
                {() => (
                  <div class="warn-banner">
                    Caddy and Authelia are already active. Re-running bootstrap rewrites Caddyfile
                    and resets Authelia’s initial configuration. For day-to-day user, group, or OIDC
                    changes, use the Identity &amp; SSO tab instead.
                  </div>
                )}
              </Show>
              <div class="field-row">
                <div class="field">
                  <label class="field-label">Hostname or Public Domain</label>
                  <input
                    class="input mono"
                    placeholder={() => `${host()?.hostname ?? "klyro"}.local`}
                    value={ssoDomain}
                    onInput={(e: Event) => ssoDomain.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Admin Username</label>
                  <input
                    class="input mono"
                    placeholder="admin"
                    value={ssoUser}
                    onInput={(e: Event) => ssoUser.set((e.target as HTMLInputElement).value)}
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
                    onInput={(e: Event) => ssoEmail.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Admin Password (8+ chars)</label>
                  <input
                    class="input"
                    type="password"
                    placeholder="Hashed with Argon2id on host"
                    value={ssoPassword}
                    onInput={(e: Event) => ssoPassword.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              </div>
              <div class="dialog-actions">
                <button type="button" class="btn" onClick={() => httpsModalOpen.set(false)}>
                  Cancel
                </button>
                <button type="submit" class="btn btn-primary" disabled={ssoBusy}>
                  {() => (ssoBusy() ? "Configuring…" : "Configure & Start")}
                </button>
              </div>
            </form>
          </>
        )}
      </Modal>
    </div>
  );
}

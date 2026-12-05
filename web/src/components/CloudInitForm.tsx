import { Show, signal, type WritableSignal } from "@epoch32/visage";
import { ChevronDown, ChevronRight } from "lucide-react";
import type { CloudInitConfig } from "../api";

export interface CloudInitDraft {
  enabled: WritableSignal<boolean>;
  hostname: WritableSignal<string>;
  username: WritableSignal<string>;
  password: WritableSignal<string>;
  sshPwauth: WritableSignal<boolean>;
  sshKeysText: WritableSignal<string>;
  timezone: WritableSignal<string>;
  useDhcp: WritableSignal<boolean>;
  nameserversText: WritableSignal<string>;
  packagesText: WritableSignal<string>;
  runcmdText: WritableSignal<string>;
  customUserData: WritableSignal<string>;
}

export function buildCloudInitPayload(d: CloudInitDraft): CloudInitConfig {
  const splitLines = (s: string) =>
    s
      .split("\n")
      .map((x) => x.trim())
      .filter(Boolean);
  const splitCsv = (s: string) =>
    s
      .split(/[,\n]/)
      .map((x) => x.trim())
      .filter(Boolean);

  return {
    enabled: d.enabled(),
    hostname: d.hostname().trim(),
    username: d.username().trim(),
    password: d.password(),
    ssh_pwauth: d.sshPwauth(),
    ssh_authorized_keys: splitLines(d.sshKeysText()),
    timezone: d.timezone().trim(),
    use_dhcp: d.useDhcp(),
    nameservers: splitCsv(d.nameserversText()),
    packages: splitCsv(d.packagesText()),
    runcmd: splitLines(d.runcmdText()),
    custom_user_data: d.customUserData()
  };
}

export function hydrateCloudInitDraft(d: CloudInitDraft, cfg: CloudInitConfig | null | undefined) {
  if (!cfg) return;
  d.enabled.set(
    Boolean(cfg.enabled || cfg.username || cfg.password || cfg.ssh_authorized_keys?.length)
  );
  d.hostname.set(cfg.hostname || "");
  d.username.set(cfg.username || "");
  d.password.set(cfg.password || "");
  d.sshPwauth.set(cfg.ssh_pwauth !== false);
  d.sshKeysText.set((cfg.ssh_authorized_keys || []).join("\n"));
  d.timezone.set(cfg.timezone || "");
  d.useDhcp.set(Boolean(cfg.use_dhcp));
  d.nameserversText.set((cfg.nameservers || []).join(", "));
  d.packagesText.set((cfg.packages || []).join(", "));
  d.runcmdText.set((cfg.runcmd || []).join("\n"));
  d.customUserData.set(cfg.custom_user_data || "");
}

export function CloudInitFields(props: { draft: CloudInitDraft; alwaysExpanded?: boolean }) {
  const d = props.draft;
  const showAdvanced = signal(
    Boolean(
      props.alwaysExpanded ||
        d.packagesText().trim() ||
        d.runcmdText().trim() ||
        d.customUserData().trim() ||
        d.nameserversText().trim() ||
        d.useDhcp()
    )
  );

  return (
    <div style="display: flex; flex-direction: column; gap: 14px">
      <Show when={() => !props.alwaysExpanded}>
        {() => (
          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              type="checkbox"
              class="row-check"
              checked={d.enabled}
              onChange={(e: Event) => d.enabled.set((e.target as HTMLInputElement).checked)}
            />
            <span style="font-weight: 700">
              Enable Cloud-Init NoCloud Seed (user, password, SSH keys, static SDN IP)
            </span>
          </label>
        )}
      </Show>

      <Show when={() => Boolean(props.alwaysExpanded || d.enabled())}>
        {() => (
          <div style="display: flex; flex-direction: column; gap: 14px">
            <div class="field-row">
              <div class="field">
                <label class="field-label">Username</label>
                <input
                  class="input mono"
                  placeholder="nexus"
                  value={d.username}
                  onInput={(e: Event) => d.username.set((e.target as HTMLInputElement).value)}
                />
              </div>
              <div class="field">
                <label class="field-label">Password (optional if using SSH keys)</label>
                <input
                  class="input"
                  type="password"
                  placeholder="Sets user password & unlocks login"
                  value={d.password}
                  onInput={(e: Event) => d.password.set((e.target as HTMLInputElement).value)}
                />
              </div>
            </div>

            <div class="field">
              <label class="field-label">SSH Authorized Public Keys (one per line)</label>
              <textarea
                class="textarea mono"
                style="min-height: 76px"
                rows={2}
                placeholder="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA... user@laptop"
                value={d.sshKeysText}
                onInput={(e: Event) =>
                  d.sshKeysText.set((e.target as HTMLTextAreaElement).value)
                }
              />
            </div>

            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                class="row-check"
                checked={d.sshPwauth}
                onChange={(e: Event) => d.sshPwauth.set((e.target as HTMLInputElement).checked)}
              />
              <span class="panel-sub">Allow SSH password authentication (`ssh_pwauth: true`)</span>
            </label>

            {/* Progressive Disclosure: Advanced Network, Packages & Scripts */}
            <div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                style="padding-left: 4px"
                onClick={() => showAdvanced.update((v) => !v)}
              >
                {() => (showAdvanced() ? <ChevronDown size={14} /> : <ChevronRight size={14} />)}
                <span>Advanced Network, Hostname, Packages &amp; Scripts</span>
              </button>
            </div>

            <Show when={showAdvanced}>
              {() => (
                <div
                  style="display: flex; flex-direction: column; gap: 14px; padding: 14px; border-radius: var(--radius-control); border: 1px solid var(--border); background: var(--bg)"
                >
                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">Guest Hostname (optional)</label>
                      <input
                        class="input mono"
                        placeholder="Defaults to workload ID"
                        value={d.hostname}
                        onInput={(e: Event) =>
                          d.hostname.set((e.target as HTMLInputElement).value)
                        }
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Timezone</label>
                      <input
                        class="input mono"
                        placeholder="UTC or America/Chicago"
                        value={d.timezone}
                        onInput={(e: Event) =>
                          d.timezone.set((e.target as HTMLInputElement).value)
                        }
                      />
                    </div>
                  </div>

                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">Guest Network Mode</label>
                      <select
                        class="select"
                        value={() => (d.useDhcp() ? "dhcp" : "static")}
                        onChange={(e: Event) =>
                          d.useDhcp.set((e.target as HTMLSelectElement).value === "dhcp")
                        }
                      >
                        <option value="static">Static SDN IP (IPAM + Gateway + NAT)</option>
                        <option value="dhcp">DHCP (dhcp4: true via dnsmasq)</option>
                      </select>
                    </div>
                    <div class="field">
                      <label class="field-label">DNS Nameservers (blank = Auto SDN DNS)</label>
                      <input
                        class="input mono"
                        placeholder="Auto (SDN Gateway 10.88.0.1)"
                        value={d.nameserversText}
                        onInput={(e: Event) =>
                          d.nameserversText.set((e.target as HTMLInputElement).value)
                        }
                      />
                    </div>
                  </div>

                  <div class="field">
                    <label class="field-label">Packages to Install (comma-separated)</label>
                    <input
                      class="input mono"
                      placeholder="curl, git, htop, qemu-guest-agent"
                      value={d.packagesText}
                      onInput={(e: Event) =>
                        d.packagesText.set((e.target as HTMLInputElement).value)
                      }
                    />
                  </div>

                  <div class="field">
                    <label class="field-label">First-Boot Commands (`runcmd`, one per line)</label>
                    <textarea
                      class="textarea mono"
                      style="min-height: 76px"
                      rows={2}
                      placeholder="echo 'Ready!' > /etc/motd"
                      value={d.runcmdText}
                      onInput={(e: Event) =>
                        d.runcmdText.set((e.target as HTMLTextAreaElement).value)
                      }
                    />
                  </div>

                  <div class="field">
                    <label class="field-label">
                      Raw `#cloud-config` YAML (optional — appended or full override)
                    </label>
                    <textarea
                      class="textarea mono"
                      style="min-height: 92px"
                      rows={3}
                      placeholder="# optional extra cloud-config YAML"
                      value={d.customUserData}
                      onInput={(e: Event) =>
                        d.customUserData.set((e.target as HTMLTextAreaElement).value)
                      }
                    />
                  </div>
                </div>
              )}
            </Show>
          </div>
        )}
      </Show>
    </div>
  );
}

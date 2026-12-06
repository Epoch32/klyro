import { For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Plus, SlidersHorizontal, Trash2 } from "lucide-react";
import { api, type AutheliaAccessRule, type AutheliaSnapshot } from "../../api";

type PolicySection = "security" | "rules" | "notifier";

export function AutheliaPolicyCard(props: {
  snap: () => AutheliaSnapshot | null;
  onSaved: () => Promise<void>;
}) {
  const section = signal<PolicySection>("security");
  const savingCfg = signal(false);
  const defaultPolicy = signal("one_factor");
  const totpIssuer = signal("Nexus");
  const webauthnName = signal("Nexus Appliance");
  const maxRetries = signal("5");
  const findTime = signal("2m");
  const banTime = signal("5m");
  const notifierMode = signal("filesystem");
  const smtpAddr = signal("");
  const smtpUser = signal("");
  const smtpPass = signal("");
  const smtpSender = signal("");
  const rules = signal<AutheliaAccessRule[]>([]);
  const newRuleDomain = signal("");
  const newRulePolicy = signal("two_factor");
  const newRuleSubject = signal("");

  const syncedFor = signal("");

  function syncFromSnapshot() {
    const data = props.snap();
    if (!data) return;
    const sig = JSON.stringify(data.config);
    if (syncedFor() === sig) return;
    syncedFor.set(sig);
    defaultPolicy.set(data.config.default_policy || "one_factor");
    totpIssuer.set(data.config.totp_issuer || "Nexus");
    webauthnName.set(data.config.webauthn_display_name || "Nexus Appliance");
    maxRetries.set(String(data.config.regulation.max_retries || 5));
    findTime.set(data.config.regulation.find_time || "2m");
    banTime.set(data.config.regulation.ban_time || "5m");
    notifierMode.set(data.config.notifier.mode || "filesystem");
    smtpAddr.set(data.config.notifier.address || "");
    smtpUser.set(data.config.notifier.username || "");
    smtpPass.set("");
    smtpSender.set(data.config.notifier.sender || "");
    rules.set(data.config.access_rules.map((r) => ({ ...r })));
  }

  function addAccessRule() {
    const dom = newRuleDomain().trim();
    if (!dom) {
      toast.error("Enter a domain or wildcard (e.g. *.example.com)");
      return;
    }
    rules.set([
      ...rules(),
      { domain: dom, policy: newRulePolicy(), subject: newRuleSubject().trim() }
    ]);
    newRuleDomain.set("");
    newRuleSubject.set("");
  }

  async function handleSaveConfig(e: Event) {
    e.preventDefault();
    savingCfg.set(true);
    try {
      await api.updateAutheliaConfig({
        default_policy: defaultPolicy(),
        totp_issuer: totpIssuer().trim() || "Nexus",
        webauthn_display_name: webauthnName().trim() || "Nexus Appliance",
        regulation: {
          max_retries: Math.max(1, Number(maxRetries()) || 5),
          find_time: findTime().trim() || "2m",
          ban_time: banTime().trim() || "5m"
        },
        notifier: {
          mode: notifierMode(),
          address: smtpAddr().trim(),
          username: smtpUser().trim(),
          password: smtpPass(),
          sender: smtpSender().trim()
        },
        access_rules: rules()
      });
      smtpPass.set("");
      syncedFor.set("");
      await props.onSaved();
      toast.success("Validated & applied Authelia configuration");
    } catch (err: any) {
      toast.error(err?.message || "Failed to apply Authelia config");
    } finally {
      savingCfg.set(false);
    }
  }

  return (
    <section class="panel">
      <span style="display: none">
        {() => {
          syncFromSnapshot();
          return "";
        }}
      </span>
      <form
        style="display: flex; flex-direction: column; gap: 16px"
        onSubmit={(e: Event) => void handleSaveConfig(e)}
      >
        <div class="panel-header" style="flex-wrap: wrap; gap: 10px">
          <div class="row" style="gap: 8px">
            <SlidersHorizontal size={15} color="#b4a7e8" />
            <div>
              <div class="panel-title">Authelia Configuration</div>
              <div class="panel-sub">
                Validated with authelia validate-config before applying and restarting.
              </div>
            </div>
          </div>
          <button
            type="submit"
            class="btn btn-primary btn-sm"
            disabled={() => savingCfg() || !props.snap()?.authelia_configured}
          >
            {() => (savingCfg() ? "Validating…" : "Validate & Apply")}
          </button>
        </div>

        {/* Clean Segmented Sub-Navigation */}
        <div class="row" style="gap: 6px; padding-bottom: 12px; border-bottom: 1px solid var(--border)">
          <button
            type="button"
            class={() =>
              section() === "security" ? "v-tab-trigger" : "v-tab-trigger"
            }
            data-state={() => (section() === "security" ? "active" : "inactive")}
            onClick={() => section.set("security")}
          >
            Policy &amp; Security
          </button>
          <button
            type="button"
            class="v-tab-trigger"
            data-state={() => (section() === "rules" ? "active" : "inactive")}
            onClick={() => section.set("rules")}
          >
            <span>Access Rules</span>
            <Show when={() => rules().length > 0}>
              {() => (
                <span class="nav-count" style="margin-left: 6px">
                  {() => rules().length}
                </span>
              )}
            </Show>
          </button>
          <button
            type="button"
            class="v-tab-trigger"
            data-state={() => (section() === "notifier" ? "active" : "inactive")}
            onClick={() => section.set("notifier")}
          >
            Email &amp; Notifier
          </button>
        </div>

        <Show when={() => section() === "security"}>
          {() => (
            <div style="display: flex; flex-direction: column; gap: 14px">
              <div class="field-row">
                <div class="field">
                  <label class="field-label">Default Auth Policy</label>
                  <select
                    class="input"
                    value={defaultPolicy}
                    onChange={(e: Event) =>
                      defaultPolicy.set((e.target as HTMLSelectElement).value)
                    }
                  >
                    <option value="one_factor">One-Factor (Password)</option>
                    <option value="two_factor">Two-Factor (Password + TOTP / Passkey)</option>
                  </select>
                </div>
                <div class="field">
                  <label class="field-label">TOTP Issuer Name</label>
                  <input
                    class="input"
                    value={totpIssuer}
                    onInput={(e: Event) => totpIssuer.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Passkey / WebAuthn Label</label>
                  <input
                    class="input"
                    value={webauthnName}
                    onInput={(e: Event) => webauthnName.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              </div>

              <div class="field-row">
                <div class="field">
                  <label class="field-label">Brute-Force Max Retries</label>
                  <input
                    class="input mono"
                    type="number"
                    min={1}
                    max={50}
                    value={maxRetries}
                    onInput={(e: Event) => maxRetries.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Find Window (e.g. 2m)</label>
                  <input
                    class="input mono"
                    value={findTime}
                    onInput={(e: Event) => findTime.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field">
                  <label class="field-label">Ban Duration (e.g. 5m)</label>
                  <input
                    class="input mono"
                    value={banTime}
                    onInput={(e: Event) => banTime.set((e.target as HTMLInputElement).value)}
                  />
                </div>
              </div>
            </div>
          )}
        </Show>

        <Show when={() => section() === "rules"}>
          {() => (
            <div style="display: flex; flex-direction: column; gap: 12px">
              <div class="field-row" style="align-items: flex-end">
                <div class="field">
                  <label class="field-label">Domain or Wildcard</label>
                  <input
                    class="input mono"
                    placeholder="admin.example.com"
                    value={newRuleDomain}
                    onInput={(e: Event) => newRuleDomain.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <div class="field" style="max-width: 170px">
                  <label class="field-label">Policy</label>
                  <select
                    class="input"
                    value={newRulePolicy}
                    onChange={(e: Event) =>
                      newRulePolicy.set((e.target as HTMLSelectElement).value)
                    }
                  >
                    <option value="two_factor">two_factor</option>
                    <option value="one_factor">one_factor</option>
                    <option value="bypass">bypass</option>
                    <option value="deny">deny</option>
                  </select>
                </div>
                <div class="field">
                  <label class="field-label">Subject (optional)</label>
                  <input
                    class="input mono"
                    placeholder="group:nexus-admins"
                    value={newRuleSubject}
                    onInput={(e: Event) => newRuleSubject.set((e.target as HTMLInputElement).value)}
                  />
                </div>
                <button type="button" class="btn btn-sm" onClick={addAccessRule}>
                  <Plus size={12} />
                  <span>Add Rule</span>
                </button>
              </div>

              <div class="table-shell">
                <table>
                  <thead>
                    <tr>
                      <th>Domain</th>
                      <th style="width: 130px">Policy</th>
                      <th>Subject</th>
                      <th style="width: 56px" />
                    </tr>
                  </thead>
                  <tbody>
                    <For<AutheliaAccessRule>
                      each={rules}
                      by={(r) => `${r.domain}:${r.policy}:${r.subject}`}
                      fallback={
                        <tr>
                          <td colSpan={4}>
                            <div class="empty">
                              No per-domain overrides configured — all domains use the default
                              policy.
                            </div>
                          </td>
                        </tr>
                      }
                    >
                      {(r) => (
                        <tr>
                          <td class="mono">{r.domain}</td>
                          <td>
                            <span class="badge badge-accent">{r.policy}</span>
                          </td>
                          <td class="mono panel-sub">{r.subject || "Any user"}</td>
                          <td style="text-align: right">
                            <button
                              type="button"
                              class="btn btn-ghost btn-icon"
                              style="color: var(--rose)"
                              onClick={() =>
                                rules.set(
                                  rules().filter(
                                    (x) =>
                                      !(
                                        x.domain === r.domain &&
                                        x.policy === r.policy &&
                                        x.subject === r.subject
                                      )
                                  )
                                )
                              }
                            >
                              <Trash2 size={13} />
                            </button>
                          </td>
                        </tr>
                      )}
                    </For>
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </Show>

        <Show when={() => section() === "notifier"}>
          {() => (
            <div style="display: flex; flex-direction: column; gap: 12px">
              <div class="field-row">
                <div class="field" style="max-width: 260px">
                  <label class="field-label">2FA &amp; Password Reset Notifier</label>
                  <select
                    class="input"
                    value={notifierMode}
                    onChange={(e: Event) =>
                      notifierMode.set((e.target as HTMLSelectElement).value)
                    }
                  >
                    <option value="filesystem">Filesystem (Show Link in Nexus UI)</option>
                    <option value="smtp">SMTP Email Server</option>
                  </select>
                </div>
                <Show when={() => notifierMode() === "smtp"}>
                  {() => (
                    <>
                      <div class="field">
                        <label class="field-label">SMTP Address</label>
                        <input
                          class="input mono"
                          placeholder="submission://smtp.example.com:587"
                          value={smtpAddr}
                          onInput={(e: Event) =>
                            smtpAddr.set((e.target as HTMLInputElement).value)
                          }
                        />
                      </div>
                      <div class="field">
                        <label class="field-label">Sender</label>
                        <input
                          class="input mono"
                          placeholder="Nexus SSO <noreply@example.com>"
                          value={smtpSender}
                          onInput={(e: Event) =>
                            smtpSender.set((e.target as HTMLInputElement).value)
                          }
                        />
                      </div>
                    </>
                  )}
                </Show>
              </div>
              <Show when={() => notifierMode() === "smtp"}>
                {() => (
                  <div class="field-row">
                    <div class="field">
                      <label class="field-label">SMTP Username</label>
                      <input
                        class="input mono"
                        value={smtpUser}
                        onInput={(e: Event) => smtpUser.set((e.target as HTMLInputElement).value)}
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">SMTP Password</label>
                      <input
                        class="input"
                        type="password"
                        placeholder={
                          props.snap()?.config.notifier.has_password
                            ? "Leave blank to keep saved password"
                            : "••••••••"
                        }
                        value={smtpPass}
                        onInput={(e: Event) => smtpPass.set((e.target as HTMLInputElement).value)}
                      />
                    </div>
                  </div>
                )}
              </Show>
            </div>
          )}
        </Show>
      </form>
    </section>
  );
}

import { computed, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { AlertTriangle, Cloud, Download, KeyRound } from "lucide-react";
import { api } from "../../api";
import { Modal } from "../../components/Modal";
import { installHostComponent, isAdmin, publishedRoutes, refreshRoutes } from "../../store";

export function CloudflareTlsCard() {
  const modalOpen = signal(false);
  const enabled = signal(false);
  const wildcardDomain = signal("");
  const apiToken = signal("");
  const busy = signal(false);

  const status = computed(() => publishedRoutes().status);
  const dns01 = computed(() => status().dns01);

  function openModal() {
    const cur = dns01();
    enabled.set(Boolean(cur?.enabled));
    wildcardDomain.set(cur?.wildcard_domain ?? status().base_domain ?? "");
    apiToken.set("");
    modalOpen.set(true);
  }

  async function handleSave(e: Event) {
    e.preventDefault();
    busy.set(true);
    try {
      const res = await api.updateRoutesTls({
        enabled: enabled(),
        wildcard_domain: wildcardDomain().trim() || null,
        api_token: apiToken().trim() || null
      });
      modalOpen.set(false);
      apiToken.set("");
      await refreshRoutes();
      toast.success(res.message);
    } catch (err: any) {
      toast.error(err?.message || "Failed to update Cloudflare HTTPS settings");
    } finally {
      busy.set(false);
    }
  }

  return (
    <>
      <section class="panel">
        <div class="panel-header">
          <div class="row" style="gap: 10px; flex-wrap: wrap">
            <Cloud size={15} color="#b4a7e8" />
            <div class="panel-title">Cloudflare Wildcard HTTPS</div>
            <span class={() => (dns01()?.enabled ? "badge badge-sage" : "badge badge-muted")}>
              <span class={() => (dns01()?.enabled ? "dot dot-sage" : "dot dot-dim")} />
              <span>{() => (dns01()?.enabled ? "Wildcard Active" : "Standard HTTPS")}</span>
            </span>
            <Show when={() => Boolean(dns01()?.token_configured)}>
              {() => (
                <span class="badge badge-accent">
                  <KeyRound size={11} />
                  <span>API Token Saved</span>
                </span>
              )}
            </Show>
          </div>
          <Show when={isAdmin}>
            {() => (
              <button type="button" class="btn btn-sm" onClick={openModal}>
                Configure
              </button>
            )}
          </Show>
        </div>

        <div class="kv-grid">
          <div class="kv-item">
            <span class="kv-key">Wildcard Certificate</span>
            <span class="kv-val mono">
              {() =>
                dns01()?.enabled
                  ? dns01()?.wildcard_domain
                    ? `*.${dns01()!.wildcard_domain}`
                    : "Per-domain verification"
                  : "Disabled"
              }
            </span>
          </div>
          <div class="kv-item">
            <span class="kv-key">Caddy Cloudflare Plugin</span>
            <span class="kv-val mono">
              {() => (dns01()?.cloudflare_module_installed ? "dns.providers.cloudflare" : "Not detected")}
            </span>
          </div>
        </div>

        <Show when={() => !dns01()?.cloudflare_module_installed}>
          {() => (
            <div class="warn-banner" style="margin-top: 4px">
              <div
                class="row"
                style="gap: 10px; align-items: center; justify-content: space-between; flex-wrap: wrap"
              >
                <div class="row" style="gap: 8px; align-items: center">
                  <AlertTriangle size={14} />
                  <span>
                    Caddy does not include <code class="mono">dns.providers.cloudflare</code> yet.
                  </span>
                </div>
                <Show when={isAdmin}>
                  {() => (
                    <button
                      type="button"
                      class="btn btn-primary btn-sm"
                      onClick={() => void installHostComponent("caddy-cloudflare")}
                    >
                      <Download size={12} />
                      <span>Install Caddy + Cloudflare Plugin</span>
                    </button>
                  )}
                </Show>
              </div>
            </div>
          )}
        </Show>
      </section>

      <Modal open={modalOpen} onOpenChange={(v) => modalOpen.set(v)}>
        {() => (
          <form class="dialog-form" onSubmit={(e: Event) => void handleSave(e)}>
            <div class="dialog-head">
              <h2 class="panel-title">Cloudflare Wildcard HTTPS</h2>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => modalOpen.set(false)}
              >
                ✕
              </button>
            </div>

            <label class="row" style="gap: 8px; cursor: pointer">
              <input
                type="checkbox"
                checked={enabled}
                onChange={(e: Event) => enabled.set((e.target as HTMLInputElement).checked)}
              />
              <span>Use Cloudflare DNS verification for wildcard HTTPS certificates</span>
            </label>

            <Show when={enabled}>
              {() => (
                <>
                  <div class="field">
                    <label class="field-label">Wildcard Base Domain (optional)</label>
                    <input
                      class="input mono"
                      placeholder="example.com (issues *.example.com)"
                      value={wildcardDomain}
                      onInput={(e: Event) =>
                        wildcardDomain.set((e.target as HTMLInputElement).value)
                      }
                    />
                  </div>
                  <div class="field">
                    <label class="field-label">
                      {() =>
                        dns01()?.token_configured
                          ? "Cloudflare API Token (leave blank to keep stored Vault secret)"
                          : "Cloudflare API Token (Zone:DNS:Edit)"
                      }
                    </label>
                    <input
                      class="input mono"
                      type="password"
                      placeholder="cf_api_token..."
                      value={apiToken}
                      onInput={(e: Event) => apiToken.set((e.target as HTMLInputElement).value)}
                    />
                  </div>
                </>
              )}
            </Show>

            <div class="dialog-foot">
              <button type="button" class="btn" onClick={() => modalOpen.set(false)}>
                Cancel
              </button>
              <button type="submit" class="btn btn-primary" disabled={busy}>
                {() => (busy() ? "Applying…" : "Save & Reload Caddy")}
              </button>
            </div>
          </form>
        )}
      </Modal>
    </>
  );
}

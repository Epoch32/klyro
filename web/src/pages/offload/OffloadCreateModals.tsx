import { effect, For, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { api, type OffloadProvider } from "../../api";
import { Modal } from "../../components/Modal";
import { offloads, refreshCore } from "../../store";

function normalizeId(raw: string): string {
  return raw.trim().toLowerCase().replace(/\s+/g, "-");
}

const PROVIDER_PRESETS = [
  {
    id: "r2",
    label: "Cloudflare R2",
    endpoint: "https://<account-id>.r2.cloudflarestorage.com",
    region: "auto",
    pathStyle: true
  },
  {
    id: "b2",
    label: "Backblaze B2",
    endpoint: "https://s3.us-west-004.backblazeb2.com",
    region: "us-west-004",
    pathStyle: true
  },
  {
    id: "aws",
    label: "AWS S3",
    endpoint: "https://s3.us-east-1.amazonaws.com",
    region: "us-east-1",
    pathStyle: false
  },
  {
    id: "minio",
    label: "MinIO / Self-Hosted",
    endpoint: "http://10.0.0.50:9000",
    region: "us-east-1",
    pathStyle: true
  }
];

export function AddProviderModal({
  open,
  editing
}: {
  open: ReturnType<typeof signal<boolean>>;
  editing: ReturnType<typeof signal<OffloadProvider | null>>;
}) {
  const preset = signal("r2");
  const id = signal("");
  const endpoint = signal("https://<account-id>.r2.cloudflarestorage.com");
  const region = signal("auto");
  const pathStyle = signal(true);
  const access = signal("");
  const secret = signal("");
  const busy = signal(false);

  effect(() => {
    if (!open()) return;
    const target = editing();
    if (target) {
      id.set(target.id);
      endpoint.set(target.target || "");
      region.set(target.region || "auto");
      pathStyle.set(target.force_path_style ?? true);
      access.set("");
      secret.set("");
    } else {
      preset.set("r2");
      id.set("");
      endpoint.set("https://<account-id>.r2.cloudflarestorage.com");
      region.set("auto");
      pathStyle.set(true);
      access.set("");
      secret.set("");
    }
  });

  function selectPreset(pid: string) {
    preset.set(pid);
    const p = PROVIDER_PRESETS.find((x) => x.id === pid);
    if (p) {
      endpoint.set(p.endpoint);
      region.set(p.region);
      pathStyle.set(p.pathStyle);
      if (!editing() && !id()) id.set(`${p.id}_primary`);
    }
  }

  async function handleSubmit(e: Event) {
    e.preventDefault();
    const isEdit = editing() !== null;
    const provId = isEdit ? editing()!.id : normalizeId(id());
    if (!provId) {
      toast.error("Provider ID is required");
      return;
    }
    busy.set(true);
    try {
      const res = await api.createProvider({
        id: provId,
        endpoint: endpoint().trim(),
        region: region().trim() || "auto",
        access_key: access().trim(),
        secret_key: secret().trim(),
        force_path_style: pathStyle()
      });
      open.set(false);
      editing.set(null);
      id.set("");
      access.set("");
      secret.set("");
      await refreshCore();
      toast.success(
        isEdit
          ? `Updated provider '${res.id}'`
          : `Added provider '${res.id}' (credentials sealed in Vault)`
      );
    } catch (err: any) {
      toast.error(err?.message || (isEdit ? "Failed to update provider" : "Failed to add provider"));
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal
      open={open}
      onOpenChange={(v) => {
        open.set(v);
        if (!v) editing.set(null);
      }}
    >
      {() => (
        <form class="dialog-form" onSubmit={(e: Event) => void handleSubmit(e)}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">
                {() => (editing() ? `Edit Provider · ${editing()!.id}` : "Add Cloud Provider")}
              </h2>
              <p class="panel-sub">
                {() =>
                  editing()
                    ? "Update endpoint, region, or path-style mode. Leave keys blank to keep existing Vault credentials."
                    : "Credentials are encrypted with AES-256-GCM inside Nexus Vault and never exposed to workloads."
                }
              </p>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => {
                open.set(false);
                editing.set(null);
              }}
            >
              ✕
            </button>
          </div>

          <Show when={() => !editing()}>
            {() => (
              <div class="pills">
                {PROVIDER_PRESETS.map((p) => (
                  <button
                    type="button"
                    class={() => (preset() === p.id ? "pill active" : "pill")}
                    onClick={() => selectPreset(p.id)}
                  >
                    {p.label}
                  </button>
                ))}
              </div>
            )}
          </Show>

          <div class="field-row">
            <div class="field">
              <label class="field-label">Provider ID</label>
              <input
                class="input mono"
                placeholder="r2-backups"
                disabled={() => editing() !== null}
                value={id}
                onInput={(e: Event) => id.set((e.target as HTMLInputElement).value)}
              />
              <Show
                when={() =>
                  !editing() && Boolean(id().trim()) && normalizeId(id()) !== id().trim()
                }
              >
                {() => (
                  <span class="panel-sub mono">
                    {() => `Saved as: ${normalizeId(id())}`}
                  </span>
                )}
              </Show>
            </div>
            <div class="field">
              <label class="field-label">Region</label>
              <input
                class="input mono"
                placeholder="auto"
                value={region}
                onInput={(e: Event) => region.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>

          <div class="field">
            <label class="field-label">S3-Compatible Endpoint URL (base URL, without bucket name)</label>
            <input
              class="input mono"
              value={endpoint}
              onInput={(e: Event) => endpoint.set((e.target as HTMLInputElement).value)}
            />
          </div>

          <div class="field-row">
            <div class="field">
              <label class="field-label">
                {() => (editing() ? "New Access Key ID (optional)" : "Access Key ID")}
              </label>
              <input
                class="input mono"
                placeholder={editing() ? "Leave blank to keep existing" : "AKIA…"}
                value={access}
                onInput={(e: Event) => access.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">
                {() => (editing() ? "New Secret Access Key (optional)" : "Secret Access Key")}
              </label>
              <input
                class="input mono"
                type="password"
                placeholder={editing() ? "Leave blank to keep existing" : "••••••••"}
                value={secret}
                onInput={(e: Event) => secret.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>

          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              type="checkbox"
              checked={pathStyle}
              onChange={(e: Event) => pathStyle.set((e.target as HTMLInputElement).checked)}
            />
            <span class="panel-sub">
              Use path-style bucket URLs (recommended for Cloudflare R2, Backblaze B2, and MinIO)
            </span>
          </label>

          <div class="dialog-foot">
            <button
              type="button"
              class="btn"
              onClick={() => {
                open.set(false);
                editing.set(null);
              }}
            >
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={busy}>
              {() =>
                busy()
                  ? "Saving…"
                  : editing()
                    ? "Save Changes"
                    : "Save & Seal in Vault"
              }
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

export function AddOffloadRouteModal({
  open
}: {
  open: ReturnType<typeof signal<boolean>>;
}) {
  const id = signal("");
  const engine = signal("s3");
  const provider = signal("");
  const bucket = signal("");
  const cache = signal("250GiB");
  const mode = signal("tier");
  const budget = signal("10");
  const egress = signal("500");
  const capAction = signal("fallback_local");
  const busy = signal(false);

  async function handleSubmit(e: Event) {
    e.preventDefault();
    const routeId = normalizeId(id());
    const providerId = provider().trim() || offloads().providers[0]?.id || "";
    if (!routeId || !providerId) {
      toast.error("Route ID and an existing provider are required");
      return;
    }
    busy.set(true);
    try {
      await api.createOffload({
        id: routeId,
        engine: engine(),
        provider_id: providerId,
        bucket: bucket().trim() || routeId,
        cache_size: cache().trim() || "250GiB",
        mode: mode(),
        monthly_budget_usd: budget().trim() ? Number(budget()) : null,
        max_egress_gb_month: egress().trim() ? Number(egress()) : null,
        on_budget_exceeded: capAction()
      });
      open.set(false);
      id.set("");
      bucket.set("");
      await refreshCore();
      toast.success(`Created offload route '${routeId}' with local S3 keys`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to create offload route");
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
              <h2 class="panel-title">New Offload Route</h2>
              <p class="panel-sub">
                Bind an encrypted S3 gateway bucket on s3.offload.nexus:9000 with hard monthly cost
                &amp; egress caps.
              </p>
            </div>
            <button type="button" class="btn btn-ghost btn-sm" onClick={() => open.set(false)}>
              ✕
            </button>
          </div>

          <div class="field-row">
            <div class="field">
              <label class="field-label">Route ID</label>
              <input
                class="input mono"
                placeholder="media-archive"
                value={id}
                onInput={(e: Event) => id.set((e.target as HTMLInputElement).value)}
              />
              <Show when={() => Boolean(id().trim()) && normalizeId(id()) !== id().trim()}>
                {() => (
                  <span class="panel-sub mono">
                    {() => `Saved as: ${normalizeId(id())}`}
                  </span>
                )}
              </Show>
            </div>
            <div class="field">
              <label class="field-label">Engine</label>
              <select
                class="input"
                value={engine}
                onChange={(e: Event) => engine.set((e.target as HTMLSelectElement).value)}
              >
                <option value="s3">S3 Gateway &amp; Tiering</option>
                <option value="media">Media GPU Transcode</option>
              </select>
            </div>
          </div>

          <div class="field-row">
            <div class="field">
              <label class="field-label">Provider</label>
              <select
                class="input mono"
                value={provider}
                onChange={(e: Event) => provider.set((e.target as HTMLSelectElement).value)}
              >
                <For<OffloadProvider> each={() => offloads().providers} by={(p) => p.id}>
                  {(p) => <option value={p.id}>{p.id}</option>}
                </For>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Upstream Bucket Name</label>
              <input
                class="input mono"
                placeholder="nexus-cold-archive"
                value={bucket}
                onInput={(e: Event) => bucket.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>

          <div class="field-row">
            <div class="field">
              <label class="field-label">Monthly Cap (USD)</label>
              <input
                class="input mono"
                type="number"
                min={0}
                step="1"
                value={budget}
                onInput={(e: Event) => budget.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Max Egress (GB/mo)</label>
              <input
                class="input mono"
                type="number"
                min={0}
                step="10"
                value={egress}
                onInput={(e: Event) => egress.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">On Cap Exceeded</label>
              <select
                class="input"
                value={capAction}
                onChange={(e: Event) => capAction.set((e.target as HTMLSelectElement).value)}
              >
                <option value="fallback_local">Fallback Local</option>
                <option value="reject">Reject (503)</option>
                <option value="alert_only">Alert Only</option>
              </select>
            </div>
          </div>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={busy}>
              {() => (busy() ? "Creating…" : "Create Offload Route")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

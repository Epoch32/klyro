import { Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { RotateCw } from "lucide-react";
import { api, type RouteS3Credentials } from "../../api";
import { askConfirm } from "../../components/ConfirmDialog";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";

export function RouteKeysModal({
  routeId,
  onClose
}: {
  routeId: ReturnType<typeof signal<string | null>>;
  onClose: () => void;
}) {
  const creds = signal<RouteS3Credentials | null>(null);
  const loading = signal(false);
  const rotating = signal(false);

  async function load(id: string) {
    loading.set(true);
    creds.set(null);
    try {
      creds.set(await api.getOffloadCredentials(id));
    } catch (err: any) {
      toast.error(err?.message || `Failed to fetch S3 credentials for '${id}'`);
      onClose();
    } finally {
      loading.set(false);
    }
  }

  let lastLoaded: string | null = null;
  function ensureLoaded() {
    const id = routeId();
    if (id && id !== lastLoaded) {
      lastLoaded = id;
      void load(id);
    }
    if (!id) lastLoaded = null;
  }

  async function handleRotate() {
    const id = routeId();
    if (!id) return;
    const ok = await askConfirm({
      title: `Rotate local S3 keys for '${id}'?`,
      description:
        "Generates a new access key and secret key for this route. Apps using the previous local keys will need to be updated.",
      confirmLabel: "Rotate Keys",
      danger: true
    });
    if (!ok) return;
    rotating.set(true);
    try {
      creds.set(await api.rotateOffloadCredentials(id));
      toast.success(`Rotated S3 credentials for '${id}'`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to rotate keys");
    } finally {
      rotating.set(false);
    }
  }

  return (
    <Modal
      open={() => {
        ensureLoaded();
        return routeId() !== null;
      }}
      onOpenChange={(v) => {
        if (!v) onClose();
      }}
      size="wide"
    >
      {() => (
        <div class="dialog-form">
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Local SDN S3 Credentials</h2>
              <p class="panel-sub">
                Point VMs, LXC containers, or apps (Immich, Nextcloud, restic) at this local
                endpoint. Klyro handles NVMe caching, AES-256-GCM encryption, and cloud forwarding.
              </p>
            </div>
            <button type="button" class="btn btn-ghost btn-sm" onClick={onClose}>
              ✕
            </button>
          </div>

          <Show
            when={() => creds() !== null}
            fallback={
              <div class="empty">
                {() => (loading() ? "Unsealing per-route credentials from Vault…" : "No credentials.")}
              </div>
            }
          >
            {() => {
              const c = creds()!;
              const awsSnippet = `AWS_ACCESS_KEY_ID=${c.access_key_id} \\\nAWS_SECRET_ACCESS_KEY=${c.secret_access_key} \\\naws --endpoint-url ${c.endpoint} s3 ls s3://${c.bucket}/`;
              return (
                <>
                  <div class="kv-grid">
                    <div class="kv-item">
                      <span class="kv-key">SDN S3 Endpoint</span>
                      <span class="kv-val mono">
                        <CopyChip value={c.endpoint} />
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Direct Bridge IP</span>
                      <span class="kv-val mono">
                        <CopyChip value={c.sdn_ip_endpoint} />
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Bucket Name</span>
                      <span class="kv-val mono">
                        <CopyChip value={c.bucket} />
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Region / Style</span>
                      <span class="kv-val mono">{`${c.region} (path-style)`}</span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Access Key ID</span>
                      <span class="kv-val mono">
                        <CopyChip value={c.access_key_id} />
                      </span>
                    </div>
                    <div class="kv-item">
                      <span class="kv-key">Secret Access Key</span>
                      <span class="kv-val mono">
                        <CopyChip value={c.secret_access_key} />
                      </span>
                    </div>
                  </div>

                  <div class="field">
                    <div class="row" style="justify-content: space-between">
                      <label class="field-label">Quick Test from Any VM / LXC</label>
                      <CopyChip value={awsSnippet} label="Copy snippet" />
                    </div>
                    <pre class="code-box mono">{awsSnippet}</pre>
                  </div>
                </>
              );
            }}
          </Show>

          <div class="dialog-foot">
            <button
              type="button"
              class="btn"
              disabled={rotating}
              onClick={() => void handleRotate()}
            >
              <RotateCw size={12} />
              <span>{() => (rotating() ? "Rotating…" : "Rotate Keys")}</span>
            </button>
            <button type="button" class="btn btn-primary" onClick={onClose}>
              Done
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

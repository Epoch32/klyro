import { effect, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { nasFilesApi, type NasFileEntry } from "../../api/nasFiles";
import { CopyChip } from "../../components/CopyChip";
import { Modal } from "../../components/Modal";
import { isAdmin } from "../../store";

export function FilePreviewModal(props: {
  rootId: () => string;
  target: WritableSignal<NasFileEntry | null>;
  linkTarget: WritableSignal<NasFileEntry | null>;
  onSaved: () => void;
}) {
  const textContent = signal("");
  const loading = signal(false);
  const saving = signal(false);

  const ttlSec = signal(3600);
  const signedUrl = signal("");

  effect(() => {
    const f = props.target();
    if (!f) return;
    const isText =
      f.mime.startsWith("text/") ||
      f.mime.startsWith("application/json");
    if (isText) {
      loading.set(true);
      void nasFilesApi
        .read(props.rootId(), f.rel_path)
        .then((r) => textContent.set(r.content))
        .catch((err: any) => toast.error(err?.message || "Failed to read file"))
        .finally(() => loading.set(false));
    }
  });

  effect(() => {
    if (props.linkTarget()) {
      signedUrl.set("");
      ttlSec.set(3600);
    }
  });

  async function saveText() {
    const f = props.target();
    if (!f) return;
    saving.set(true);
    try {
      await nasFilesApi.write(props.rootId(), f.rel_path, textContent());
      toast.success(`Saved ${f.name}`);
      props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Save failed");
    } finally {
      saving.set(false);
    }
  }

  async function generateLink() {
    const f = props.linkTarget();
    if (!f) return;
    saving.set(true);
    try {
      const res = await nasFilesApi.signLink(props.rootId(), f.rel_path, ttlSec());
      const origin = typeof window !== "undefined" ? window.location.origin : "";
      signedUrl.set(`${origin}${res.url_path}`);
    } catch (err: any) {
      toast.error(err?.message || "Failed to sign link");
    } finally {
      saving.set(false);
    }
  }

  return (
    <>
      <Modal
        open={() => props.target() !== null}
        onOpenChange={(v) => {
          if (!v) props.target.set(null);
        }}
      >
        {() => {
          const f = props.target();
          if (!f) return null;
          const isImg = f.mime.startsWith("image/");
          const isVid = f.mime.startsWith("video/");
          const isText =
            f.mime.startsWith("text/") || f.mime.startsWith("application/json");
          const inlineUrl = nasFilesApi.downloadUrl(props.rootId(), f.rel_path, true);
          return (
            <div class="dialog-form" style="max-width: 720px">
              <div class="dialog-head">
                <div>
                  <h2 class="panel-title mono">{f.name}</h2>
                  <p class="panel-sub mono">{f.mime}</p>
                </div>
                <button
                  type="button"
                  class="btn btn-ghost btn-sm"
                  onClick={() => props.target.set(null)}
                >
                  ✕
                </button>
              </div>
              {isImg ? (
                <img
                  src={inlineUrl}
                  alt={f.name}
                  style="max-width: 100%; max-height: 460px; object-fit: contain; border-radius: 8px"
                />
              ) : isVid ? (
                <video
                  src={inlineUrl}
                  controls
                  style="max-width: 100%; max-height: 460px; border-radius: 8px"
                />
              ) : isText ? (
                <>
                  <textarea
                    class="input mono"
                    rows={16}
                    style="font-size: 12px; line-height: 1.45"
                    disabled={() => loading() || !isAdmin()}
                    value={textContent}
                    onInput={(e: Event) =>
                      textContent.set((e.target as HTMLTextAreaElement).value)
                    }
                  />
                  <Show when={isAdmin}>
                    {() => (
                      <div class="dialog-foot">
                        <button
                          type="button"
                          class="btn btn-primary"
                          disabled={saving}
                          onClick={() => void saveText()}
                        >
                          Save Changes
                        </button>
                      </div>
                    )}
                  </Show>
                </>
              ) : (
                <div class="empty">
                  Binary file preview is not supported inline — use Download instead.
                </div>
              )}
            </div>
          );
        }}
      </Modal>

      <Modal
        open={() => props.linkTarget() !== null}
        onOpenChange={(v) => {
          if (!v) props.linkTarget.set(null);
        }}
      >
        {() => (
          <div class="dialog-form">
            <div class="dialog-head">
              <div>
                <h2 class="panel-title">Create Temporary Signed Download Link</h2>
                <p class="panel-sub mono">{() => props.linkTarget()?.rel_path ?? ""}</p>
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => props.linkTarget.set(null)}
              >
                ✕
              </button>
            </div>
            <div class="field">
              <label class="field-label">Link Expiration</label>
              <select
                class="input"
                value={() => String(ttlSec())}
                onChange={(e: Event) =>
                  ttlSec.set(Number((e.target as HTMLSelectElement).value) || 3600)
                }
              >
                <option value="3600">1 hour</option>
                <option value="86400">24 hours</option>
                <option value="604800">7 days</option>
              </select>
            </div>
            <Show when={() => signedUrl().length > 0}>
              {() => (
                <div class="field">
                  <label class="field-label">Vault-Authenticated Download URL</label>
                  <CopyChip value={signedUrl} />
                </div>
              )}
            </Show>
            <div class="dialog-foot">
              <button
                type="button"
                class="btn"
                onClick={() => props.linkTarget.set(null)}
              >
                Close
              </button>
              <button
                type="button"
                class="btn btn-primary"
                disabled={saving}
                onClick={() => void generateLink()}
              >
                Generate Signed Link
              </button>
            </div>
          </div>
        )}
      </Modal>
    </>
  );
}

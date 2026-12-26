import { computed, Show, signal, type WritableSignal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Download, Loader2, Save, Terminal } from "lucide-react";
import { workloadExtrasApi } from "../../api/workloadExtras";
import { AnsiLogViewer, hasAnsiSequences } from "../../components/AnsiLogViewer";
import { Modal } from "../../components/Modal";

export function WorkloadFileEditorModal(props: {
  workloadId: string;
  rootId: () => string;
  open: WritableSignal<boolean>;
  path: WritableSignal<string>;
  content: WritableSignal<string>;
  savedContent: WritableSignal<string>;
  writable: WritableSignal<boolean>;
  onSaved: () => Promise<void>;
}) {
  const saving = signal(false);
  const showRawAnsi = signal(false);
  const dirty = computed(() => props.content() !== props.savedContent());
  const isAnsiLog = computed(() => !props.writable() && hasAnsiSequences(props.content()));
  const useAnsiView = computed(() => isAnsiLog() && !showRawAnsi());

  async function save() {
    if (!props.writable() || saving()) return;
    saving.set(true);
    try {
      await workloadExtrasApi.writeFile(
        props.workloadId,
        props.rootId(),
        props.path(),
        props.content()
      );
      props.savedContent.set(props.content());
      toast.success(`Saved ${props.path()}`);
      await props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save file");
    } finally {
      saving.set(false);
    }
  }

  function onKeyDown(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
      e.preventDefault();
      if (props.writable() && dirty()) {
        void save();
      }
    }
  }

  return (
    <Modal
      open={props.open}
      onOpenChange={(v) => {
        if (!v) showRawAnsi.set(false);
        props.open.set(v);
      }}
      size="wide"
    >
      {() => (
        <div class="dialog-form">
          <div class="dialog-head">
            <div>
              <div class="row" style="gap: 8px; align-items: center">
                <h2 class="panel-title mono">{() => `/${props.path()}`}</h2>
                <span class={() => (props.writable() ? "badge badge-sage" : "badge badge-muted")}>
                  {() => (props.writable() ? "Writable (Ctrl+S)" : "Read-only")}
                </span>
                <Show when={dirty}>{() => <span class="badge badge-warn">Unsaved</span>}</Show>
              </div>
            </div>
            <div class="row" style="gap: 6px">
              <Show when={isAnsiLog}>
                {() => (
                  <button
                    type="button"
                    class="btn btn-sm"
                    onClick={() => showRawAnsi.update((v) => !v)}
                  >
                    <Terminal size={12} />
                    <span>{() => (showRawAnsi() ? "Rendered ANSI" : "Raw Text")}</span>
                  </button>
                )}
              </Show>
              <button
                type="button"
                class="btn btn-ghost btn-sm"
                onClick={() => {
                  showRawAnsi.set(false);
                  props.open.set(false);
                }}
              >
                ✕
              </button>
            </div>
          </div>

          <Show
            when={useAnsiView}
            fallback={
              <textarea
                class="input mono"
                style="min-height: 440px; width: 100%; resize: vertical; font-size: 12px; line-height: 1.5; white-space: pre; overflow-x: auto"
                readOnly={() => !props.writable()}
                value={props.content}
                onInput={(e: Event) => props.content.set((e.target as HTMLTextAreaElement).value)}
                onKeyDown={(e: KeyboardEvent) => onKeyDown(e)}
              />
            }
          >
            {() => <AnsiLogViewer content={props.content} height="460px" />}
          </Show>

          <div class="dialog-foot">
            <a
              class="btn"
              href={() =>
                workloadExtrasApi.downloadUrl(props.workloadId, props.rootId(), props.path())
              }
              download
            >
              <Download size={12} />
              <span>Download</span>
            </a>
            <button
              type="button"
              class="btn"
              onClick={() => {
                showRawAnsi.set(false);
                props.open.set(false);
              }}
            >
              Close
            </button>
            <Show when={props.writable}>
              {() => (
                <button
                  type="button"
                  class="btn btn-primary"
                  disabled={() => saving() || !dirty()}
                  onClick={() => void save()}
                >
                  {() => (saving() ? <Loader2 size={12} class="spin" /> : <Save size={12} />)}
                  <span>{() => (saving() ? "Saving…" : "Save File")}</span>
                </button>
              )}
            </Show>
          </div>
        </div>
      )}
    </Modal>
  );
}

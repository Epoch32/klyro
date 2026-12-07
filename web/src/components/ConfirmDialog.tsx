import { computed, Show, signal } from "@epoch32/visage";
import { AlertTriangle } from "lucide-react";
import { Modal } from "./Modal";

export interface ConfirmOptions {
  title: string;
  description: string;
  confirmLabel?: string;
  danger?: boolean;
  /** When set, the user must type this exact string to unlock confirmation. */
  requireText?: string;
}

interface ActiveConfirm extends ConfirmOptions {
  resolve: (accepted: boolean) => void;
}

const activeConfirm = signal<ActiveConfirm | null>(null);
const typedText = signal("");

export function askConfirm(opts: ConfirmOptions): Promise<boolean> {
  const prev = activeConfirm();
  if (prev) {
    prev.resolve(false);
  }
  typedText.set("");
  return new Promise<boolean>((resolve) => {
    activeConfirm.set({ ...opts, resolve });
  });
}

function finish(accepted: boolean) {
  const cur = activeConfirm();
  activeConfirm.set(null);
  typedText.set("");
  if (cur) {
    cur.resolve(accepted);
  }
}

export function ConfirmHost() {
  const open = computed(() => activeConfirm() !== null);
  const canConfirm = computed(() => {
    const cur = activeConfirm();
    if (!cur) return false;
    if (!cur.requireText) return true;
    return typedText().trim() === cur.requireText;
  });

  function onSubmit(e: Event) {
    e.preventDefault();
    if (!canConfirm()) return;
    finish(true);
  }

  return (
    <Modal
      open={open}
      onOpenChange={(v) => {
        if (!v) finish(false);
      }}
      size="sm"
    >
      {() => (
        <Show when={() => activeConfirm() !== null}>
          {() => {
            const cur = activeConfirm()!;
            const isDanger = cur.danger ?? true;
            return (
              <form class="dialog-form" onSubmit={onSubmit}>
                <div class="dialog-head">
                  <div>
                    <h2 class="panel-title">{cur.title}</h2>
                    <p class="panel-sub" style="margin-top: 4px">
                      {cur.description}
                    </p>
                  </div>
                  <button
                    type="button"
                    class="btn btn-ghost btn-sm"
                    onClick={() => finish(false)}
                  >
                    ✕
                  </button>
                </div>

                <Show when={() => Boolean(cur.requireText)}>
                  {() => (
                    <>
                      <div class="confirm-banner">
                        <AlertTriangle size={16} style="flex-shrink: 0; margin-top: 2px" />
                        <span>
                          {"This action cannot be undone. Type "}
                          <strong class="mono">{cur.requireText}</strong>
                          {" below to confirm."}
                        </span>
                      </div>
                      <div class="field">
                        <input
                          class="input mono"
                          autofocus
                          placeholder={cur.requireText}
                          value={typedText}
                          onInput={(e: Event) =>
                            typedText.set((e.target as HTMLInputElement).value)
                          }
                        />
                      </div>
                    </>
                  )}
                </Show>

                <div class="dialog-foot">
                  <button type="button" class="btn" onClick={() => finish(false)}>
                    Cancel
                  </button>
                  <button
                    type="submit"
                    class={isDanger ? "btn btn-danger" : "btn btn-primary"}
                    disabled={() => !canConfirm()}
                  >
                    {cur.confirmLabel || "Confirm"}
                  </button>
                </div>
              </form>
            );
          }}
        </Show>
      )}
    </Modal>
  );
}

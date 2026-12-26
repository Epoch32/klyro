import { Show, type WritableSignal } from "@epoch32/visage";
import { AlertTriangle } from "lucide-react";
import { Modal } from "../../components/Modal";

export interface BaseDomainWarning {
  title: string;
  summary: string;
  steps: string[];
}

export function BaseDomainModal(props: {
  open: WritableSignal<boolean>;
  customBaseInput: WritableSignal<string>;
  klyroDomain: () => string | null | undefined;
  baseDomainWarning: () => BaseDomainWarning | null;
  baseBusy: () => boolean;
  onSave: (e: Event) => void;
}) {
  return (
    <Modal open={props.open} onOpenChange={(v) => props.open.set(v)}>
      {() => (
        <form class="dialog-form" onSubmit={props.onSave}>
          <div class="dialog-head">
            <div>
              <h2 class="panel-title">Default Workload Base Domain</h2>
              <p class="panel-sub">Leave blank to inherit the panel&apos;s root domain.</p>
            </div>
            <button
              type="button"
              class="btn btn-ghost btn-sm"
              onClick={() => props.open.set(false)}
            >
              ✕
            </button>
          </div>

          <div class="field">
            <label class="field-label">Workload Base Domain (optional)</label>
            <input
              class="input mono"
              placeholder={() =>
                props.klyroDomain() ? "e.g. apps.otherdomain.com" : "e.g. apps.example.com"
              }
              value={props.customBaseInput}
              onInput={(e: Event) =>
                props.customBaseInput.set((e.target as HTMLInputElement).value)
              }
            />
          </div>

          <Show when={() => props.baseDomainWarning() !== null}>
            {() => {
              const w = props.baseDomainWarning()!;
              return (
                <div class="warn-banner">
                  <div class="row" style="gap: 8px; align-items: flex-start; flex-wrap: nowrap">
                    <AlertTriangle size={15} style="flex-shrink: 0; margin-top: 2px" />
                    <div>
                      <div style="font-weight: 700">{w.title}</div>
                      <div style="opacity: 0.92; margin-top: 2px">{w.summary}</div>
                    </div>
                  </div>
                  <ol style="margin: 0; padding-left: 20px; display: flex; flex-direction: column; gap: 4px">
                    {w.steps.map((step) => (
                      <li>{step}</li>
                    ))}
                  </ol>
                </div>
              );
            }}
          </Show>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={() => props.open.set(false)}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={props.baseBusy}>
              {() => (props.baseBusy() ? "Saving…" : "Save Base Domain")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

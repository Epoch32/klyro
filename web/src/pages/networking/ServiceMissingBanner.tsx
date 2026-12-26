import { Show } from "@epoch32/visage";
import { Download } from "lucide-react";

export function ServiceMissingBanner(props: {
  title: string;
  description: string;
  installLabel: string;
  canInstall: () => boolean;
  installing: () => boolean;
  onInstall: () => void;
}) {
  return (
    <div class="col" style="gap: 10px; padding: 8px 0">
      <div style="font-weight: 700">{props.title}</div>
      <div class="panel-sub">{props.description}</div>
      <Show when={props.canInstall}>
        {() => (
          <div>
            <button
              type="button"
              class="btn btn-primary btn-sm"
              disabled={props.installing}
              onClick={props.onInstall}
            >
              <Download size={13} />
              <span>{() => (props.installing() ? "Installing…" : props.installLabel)}</span>
            </button>
          </div>
        )}
      </Show>
    </div>
  );
}

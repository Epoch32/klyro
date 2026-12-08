import { effect, Show, signal } from "@epoch32/visage";
import { toast } from "@epoch32/visage/ui";
import { Modal } from "../../components/Modal";
import {
  alertsApi,
  type AlertSeverity,
  type ChannelKind,
  type NotificationChannelView
} from "../../api/alerts";

export function AlertChannelModal(props: {
  open: () => boolean;
  editing: () => NotificationChannelView | null;
  onClose: () => void;
  onSaved: () => void;
}) {
  const id = signal("");
  const name = signal("");
  const kind = signal<ChannelKind>("discord");
  const url = signal("");
  const token = signal("");
  const chatId = signal("");
  const minSeverity = signal<AlertSeverity>("warning");
  const enabled = signal(true);
  const busy = signal(false);

  effect(() => {
    if (!props.open()) return;
    const ch = props.editing();
    if (ch) {
      id.set(ch.id);
      name.set(ch.name);
      kind.set(ch.kind);
      url.set("");
      token.set("");
      chatId.set("");
      minSeverity.set(ch.min_severity);
      enabled.set(ch.enabled);
    } else {
      id.set("");
      name.set("");
      kind.set("discord");
      url.set("");
      token.set("");
      chatId.set("");
      minSeverity.set("warning");
      enabled.set(true);
    }
  });

  async function onSubmit(e: Event) {
    e.preventDefault();
    const rawId =
      id().trim() ||
      name()
        .trim()
        .toLowerCase()
        .replace(/[^a-z0-9_-]+/g, "-")
        .replace(/^-+|-+$/g, "");
    if (!rawId) {
      toast.error("Enter a channel name or ID");
      return;
    }
    busy.set(true);
    try {
      await alertsApi.upsertChannel({
        id: rawId,
        name: name().trim() || rawId,
        kind: kind(),
        url: url().trim(),
        token: token().trim(),
        chat_id: chatId().trim(),
        min_severity: minSeverity(),
        enabled: enabled()
      });
      toast.success(props.editing() ? `Updated '${rawId}'` : `Added channel '${rawId}'`);
      props.onClose();
      props.onSaved();
    } catch (err: any) {
      toast.error(err?.message || "Failed to save notification channel");
    } finally {
      busy.set(false);
    }
  }

  return (
    <Modal
      open={props.open}
      onOpenChange={(v) => {
        if (!v) props.onClose();
      }}
    >
      {() => (
        <form class="dialog-form" onSubmit={(e: Event) => void onSubmit(e)}>
          <div class="dialog-head">
            <h2 class="panel-title">
              {() => (props.editing() ? "Edit Notification Channel" : "Add Notification Channel")}
            </h2>
            <button type="button" class="btn btn-ghost btn-sm" onClick={props.onClose}>
              ✕
            </button>
          </div>

          <div class="grid-2">
            <div class="field">
              <label class="field-label">Display Name</label>
              <input
                class="input"
                placeholder="Home Discord"
                value={name}
                onInput={(e: Event) => name.set((e.target as HTMLInputElement).value)}
              />
            </div>
            <div class="field">
              <label class="field-label">Channel ID</label>
              <input
                class="input mono"
                placeholder="home-discord"
                disabled={() => Boolean(props.editing())}
                value={id}
                onInput={(e: Event) => id.set((e.target as HTMLInputElement).value)}
              />
            </div>
          </div>

          <div class="grid-2">
            <div class="field">
              <label class="field-label">Provider</label>
              <select
                class="input"
                value={kind}
                onChange={(e: Event) =>
                  kind.set((e.target as HTMLSelectElement).value as ChannelKind)
                }
              >
                <option value="discord">Discord Webhook</option>
                <option value="ntfy">ntfy (Self-hosted or ntfy.sh)</option>
                <option value="gotify">Gotify</option>
                <option value="telegram">Telegram Bot</option>
                <option value="slack">Slack Webhook</option>
                <option value="webhook">Generic JSON Webhook</option>
              </select>
            </div>
            <div class="field">
              <label class="field-label">Minimum Severity</label>
              <select
                class="input"
                value={minSeverity}
                onChange={(e: Event) =>
                  minSeverity.set((e.target as HTMLSelectElement).value as AlertSeverity)
                }
              >
                <option value="info">All Alerts (Info+)</option>
                <option value="warning">Warnings &amp; Critical</option>
                <option value="critical">Critical Only</option>
              </select>
            </div>
          </div>

          <Show when={() => kind() !== "telegram"}>
            {() => (
              <div class="field">
                <label class="field-label">
                  {() =>
                    kind() === "ntfy"
                      ? "Topic URL (e.g. https://ntfy.sh/my-homelab)"
                      : kind() === "gotify"
                        ? "Gotify Server URL (e.g. https://gotify.home.arpa)"
                        : "Webhook URL (encrypted in Vault)"
                  }
                </label>
                <input
                  class="input mono"
                  type="password"
                  placeholder={() =>
                    props.editing()?.has_secret
                      ? "Leave blank to keep saved secret"
                      : "https://..."
                  }
                  value={url}
                  onInput={(e: Event) => url.set((e.target as HTMLInputElement).value)}
                />
              </div>
            )}
          </Show>

          <Show when={() => kind() === "ntfy" || kind() === "gotify" || kind() === "telegram" || kind() === "webhook"}>
            {() => (
              <div class="field">
                <label class="field-label">
                  {() =>
                    kind() === "telegram"
                      ? "Bot Token (from @BotFather)"
                      : kind() === "gotify"
                        ? "Gotify App Token"
                        : "Bearer Token (optional)"
                  }
                </label>
                <input
                  class="input mono"
                  type="password"
                  placeholder={() =>
                    props.editing()?.has_secret ? "Leave blank to keep saved token" : "Secret token"
                  }
                  value={token}
                  onInput={(e: Event) => token.set((e.target as HTMLInputElement).value)}
                />
              </div>
            )}
          </Show>

          <Show when={() => kind() === "telegram"}>
            {() => (
              <div class="field">
                <label class="field-label">Telegram Chat ID</label>
                <input
                  class="input mono"
                  placeholder="-1001234567890"
                  value={chatId}
                  onInput={(e: Event) => chatId.set((e.target as HTMLInputElement).value)}
                />
              </div>
            )}
          </Show>

          <label class="row" style="gap: 8px; cursor: pointer">
            <input
              type="checkbox"
              checked={enabled}
              onChange={(e: Event) => enabled.set((e.target as HTMLInputElement).checked)}
            />
            <span>Channel enabled</span>
          </label>

          <div class="dialog-foot">
            <button type="button" class="btn" onClick={props.onClose}>
              Cancel
            </button>
            <button type="submit" class="btn btn-primary" disabled={busy}>
              {() => (busy() ? "Saving…" : "Save Channel")}
            </button>
          </div>
        </form>
      )}
    </Modal>
  );
}

import { Show } from "@epoch32/visage";
import type { GuestLobbyInfo } from "../../api/party";

export function WatchPartyGuestGate(props: {
  loading: () => boolean;
  guestInfo: () => GuestLobbyInfo | null;
  joinError: () => string;
  username: () => string;
  onUsernameInput: (v: string) => void;
  pinInput: () => string;
  onPinInput: (v: string) => void;
  joining: () => boolean;
  onSubmit: (e: Event) => void;
}) {
  return (
    <div class="auth-gate">
      <div class="auth-card" style="max-width: 440px; width: 100%">
        <div class="brand" style="padding: 0">
          <span>watch party</span>
        </div>
        <Show
          when={() => !props.loading()}
          fallback={<div class="panel-sub">Checking your invite…</div>}
        >
          {() => (
            <Show
              when={() => Boolean(props.guestInfo()) && !props.joinError()}
              fallback={
                <div style="display: flex; flex-direction: column; gap: 10px">
                  <div class="panel-title">Party Not Found</div>
                  <div class="panel-sub">{() => props.joinError() || "That invite link isn't valid anymore."}</div>
                </div>
              }
            >
              {() => (
                <form
                  onSubmit={props.onSubmit}
                  style="display: flex; flex-direction: column; gap: 12px"
                >
                  <div>
                    <h1 class="page-title">{() => props.guestInfo()?.title}</h1>
                    <div class="panel-sub">
                      {() =>
                        `${props.guestInfo()?.participant_count ?? 0} watching • ${props.guestInfo()?.media_count ?? 0} movies`
                      }
                    </div>
                  </div>
                  <Show when={() => Boolean(props.guestInfo()?.locked)}>
                    {() => <div class="badge badge-warn">Party is locked by the host</div>}
                  </Show>
                  <label class="field">
                    <span>Your Name</span>
                    <input
                      class="input"
                      placeholder="e.g. Alex"
                      value={props.username}
                      onInput={(e: Event) =>
                        props.onUsernameInput((e.target as HTMLInputElement).value)
                      }
                    />
                  </label>
                  <Show when={() => Boolean(props.guestInfo()?.requires_pin)}>
                    {() => (
                      <label class="field">
                        <span>Room PIN</span>
                        <input
                          type="password"
                          class="input mono"
                          placeholder="Enter PIN"
                          value={props.pinInput}
                          onInput={(e: Event) =>
                            props.onPinInput((e.target as HTMLInputElement).value)
                          }
                        />
                      </label>
                    )}
                  </Show>
                  <button
                    type="submit"
                    class="btn btn-primary"
                    disabled={() => props.joining() || Boolean(props.guestInfo()?.locked)}
                  >
                    {() => (props.joining() ? "Joining…" : "Join Party")}
                  </button>
                </form>
              )}
            </Show>
          )}
        </Show>
      </div>
    </div>
  );
}

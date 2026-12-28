import { Show, signal } from "@epoch32/visage";
import { bootstrapApp } from "../store";
import { loginWithPasskey, passkeysSupported } from "../utils/passkeys";

export function AuthConnectingView() {
  return (
    <main class="auth-gate">
      <div class="auth-card" style="gap: 14px">
        <div class="brand" style="padding: 0">
          <span>klyro</span>
        </div>
        <div class="skeleton" style="height: 16px; width: 62%" />
        <div class="skeleton" style="height: 12px; width: 90%" />
        <span class="panel-sub">Connecting to Klyro control plane…</span>
      </div>
    </main>
  );
}

export function AuthSignInView() {
  const username = signal("");
  const password = signal("");
  const error = signal<string | null>(null);
  const busy = signal(false);

  const submitLogin = async (e: Event) => {
    e.preventDefault();
    const formEl =
      e.currentTarget instanceof HTMLFormElement
        ? e.currentTarget
        : e.target instanceof HTMLFormElement
          ? e.target
          : null;
    const form = formEl ? new FormData(formEl) : null;
    const u = String(form?.get("username") ?? username() ?? "").trim();
    const p = String(form?.get("password") ?? password() ?? "");
    error.set(null);
    busy.set(true);
    try {
      const res = await fetch("/auth/native/login", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "same-origin",
        body: JSON.stringify({ username: u, password: p })
      });
      if (!res.ok) {
        const body = (await res.json().catch(() => null)) as { error?: string } | null;
        if (res.status === 429) {
          error.set(body?.error ?? "Too many failed login attempts. Please wait and try again.");
        } else {
          error.set("Invalid username or password.");
        }
        return;
      }
      await bootstrapApp();
    } catch {
      error.set("Unable to reach Klyro authentication service.");
    } finally {
      busy.set(false);
    }
  };

  const submitPasskey = async () => {
    const u = username().trim();
    if (!u) {
      error.set("Enter your username first to sign in with a passkey.");
      return;
    }
    error.set(null);
    busy.set(true);
    try {
      await loginWithPasskey(u);
      await bootstrapApp();
    } catch (err) {
      error.set(err instanceof Error ? err.message : "Passkey sign-in failed.");
    } finally {
      busy.set(false);
    }
  };

  return (
    <main class="auth-gate">
      <div class="auth-card">
        <div class="brand" style="padding: 0">
          <span>klyro</span>
        </div>
        <div>
          <h1 class="page-title">Sign in to Klyro</h1>
        </div>
        <form style="display: flex; flex-direction: column; gap: 10px" onSubmit={submitLogin}>
          <label class="field">
            <span class="field-label">Username</span>
            <input
              class="input"
              type="text"
              name="username"
              autocomplete="username"
              value={username}
              onInput={(e: Event) => username.set((e.target as HTMLInputElement).value)}
              required
            />
          </label>
          <label class="field">
            <span class="field-label">Password</span>
            <input
              class="input"
              type="password"
              name="password"
              autocomplete="current-password"
              value={password}
              onInput={(e: Event) => password.set((e.target as HTMLInputElement).value)}
              required
            />
          </label>
          <Show when={() => Boolean(error())}>
            {() => (
              <div class="panel-sub" style="color: var(--danger, #f87171)">
                {error}
              </div>
            )}
          </Show>
          <button class="btn btn-primary" type="submit" disabled={busy}>
            {() => (busy() ? "Signing in…" : "Sign in")}
          </button>
        </form>
        <Show when={() => passkeysSupported()}>
          {() => (
            <button
              class="btn btn-ghost"
              type="button"
              disabled={busy}
              onClick={() => void submitPasskey()}
            >
              Sign in with Passkey
            </button>
          )}
        </Show>
      </div>
    </main>
  );
}

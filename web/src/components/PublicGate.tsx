import { lazy, Suspense } from "@epoch32/visage";
import { Router } from "@epoch32/visage/router";
import { ToastProvider, ToastViewport } from "@epoch32/visage/ui";

const WatchPartyGuestRoom = lazy(() =>
  import("../pages/party/WatchPartyRoom").then((m) => ({ default: m.WatchPartyRoom }))
);
const WallboardPublicPage = lazy(() =>
  import("../pages/Wallboard").then((m) => ({ default: m.WallboardPage }))
);
const PassPortalPage = lazy(() =>
  import("../pages/PassPortal").then((m) => ({ default: m.PassPortalPage }))
);

function parsePublicPartyRoute(): { id: string; invite: string } | null {
  const m = window.location.pathname.match(/^\/party\/([^/]+)\/?$/);
  if (!m) return null;
  const qs = new URLSearchParams(window.location.search);
  return { id: decodeURIComponent(m[1]), invite: qs.get("invite") || "" };
}

function parsePublicWallboardRoute(): string | null {
  if (!/^\/(tv|wallboard)\/?$/.test(window.location.pathname)) return null;
  const key = new URLSearchParams(window.location.search).get("key");
  return key && key.trim().length > 0 ? key.trim() : null;
}

function parsePublicPassRoute(): { id: string; key: string } | null {
  const m = window.location.pathname.match(/^\/pass\/([^/]+)\/?$/);
  if (!m) return null;
  const qs = new URLSearchParams(window.location.search);
  return { id: decodeURIComponent(m[1]), key: qs.get("key") || "" };
}

/** Renders capability-scoped public routes (`/party/:id?invite=...`, `/tv?key=...`) without Authelia login. */
export function resolvePublicRouteView() {
  const publicParty = parsePublicPartyRoute();
  if (publicParty) {
    return (
      <ToastProvider>
        {() => (
          <>
            <Suspense fallback={<div class="auth-gate">Loading Watch Party…</div>}>
              {() => (
                <Router>
                  {() => (
                    <WatchPartyGuestRoom
                      lobbyId={publicParty.id}
                      mode="guest"
                      inviteSecret={publicParty.invite}
                    />
                  )}
                </Router>
              )}
            </Suspense>
            <ToastViewport class="v-toast-viewport" />
          </>
        )}
      </ToastProvider>
    );
  }

  const publicWallboardKey = parsePublicWallboardRoute();
  if (publicWallboardKey) {
    return (
      <ToastProvider>
        {() => (
          <>
            <Suspense fallback={<div class="auth-gate">Loading Wallboard…</div>}>
              {() => <WallboardPublicPage kioskKey={publicWallboardKey} />}
            </Suspense>
            <ToastViewport class="v-toast-viewport" />
          </>
        )}
      </ToastProvider>
    );
  }

  const publicPass = parsePublicPassRoute();
  if (publicPass) {
    return (
      <ToastProvider>
        {() => (
          <>
            <Suspense fallback={<div class="auth-gate">Opening Guest Pass…</div>}>
              {() => <PassPortalPage passId={publicPass.id} passKey={publicPass.key} />}
            </Suspense>
            <ToastViewport class="v-toast-viewport" />
          </>
        )}
      </ToastProvider>
    );
  }

  return null;
}

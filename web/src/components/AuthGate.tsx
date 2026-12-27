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
  return (
    <main class="auth-gate">
      <div class="auth-card">
        <div class="brand" style="padding: 0">
          <span>klyro</span>
        </div>
        <div>
          <h1 class="page-title">Sign in to Klyro</h1>
        </div>
        <a class="btn btn-primary" href="/auth/login?return_to=/">
          Continue with Authelia →
        </a>
      </div>
    </main>
  );
}

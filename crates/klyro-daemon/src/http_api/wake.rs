use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::PublishedRoute;
use crate::workloads::WorkloadState;
use axum::Json;
use axum::extract::{Query, State};
use axum::http::header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE, HOST, LOCATION, RETRY_AFTER};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize, Default)]
pub(crate) struct WakeQuery {
    #[serde(default)]
    host: Option<String>,
}

fn resolve_target_hostname(headers: &HeaderMap, q_host: Option<&str>) -> Option<String> {
    let raw = headers
        .get("x-klyro-target-host")
        .or_else(|| headers.get(HOST))
        .and_then(|v| v.to_str().ok())
        .or(q_host)?;
    let host_only = raw.trim().split(':').next()?.trim_end_matches('.').to_ascii_lowercase();
    (!host_only.is_empty()).then_some(host_only)
}

fn find_wake_route(svc: &ControlService, hostname: &str) -> Option<PublishedRoute> {
    let r = svc.routes.get(hostname)?;
    (r.enabled && r.wake_on_http && r.workload_id.as_ref().is_some_and(|w| !w.is_empty()))
        .then_some(r)
}

fn render_waking_html(hostname: &str, workload_id: &str) -> String {
    let host_esc = hostname.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let wid_esc = workload_id.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <meta http-equiv="refresh" content="3" />
  <title>Waking {host_esc}…</title>
  <style>
    :root {{ color-scheme: dark; }}
    body {{
      margin: 0; min-height: 100vh; display: grid; place-items: center;
      background: #0e1017; color: #eceef6; font-family: system-ui, -apple-system, sans-serif;
    }}
    .card {{
      width: min(440px, 90vw); padding: 28px 26px; border-radius: 14px;
      background: #171a24; border: 1px solid rgba(180,167,232,.24);
      box-shadow: 0 24px 60px rgba(0,0,0,.45); text-align: center;
    }}
    .spinner {{
      width: 34px; height: 34px; margin: 0 auto 16px; border-radius: 50%;
      border: 3px solid rgba(180,167,232,.22); border-top-color: #b4a7e8;
      animation: spin .9s linear infinite;
    }}
    h1 {{ font-size: 18px; margin: 0 0 8px; font-weight: 650; }}
    p {{ margin: 0; font-size: 13.5px; color: #9aa3b8; line-height: 1.5; }}
    code {{ color: #d8d0f7; background: rgba(180,167,232,.12); padding: 2px 6px; border-radius: 6px; }}
    @keyframes spin {{ to {{ transform: rotate(360deg); }} }}
  </style>
</head>
<body>
  <div class="card">
    <div class="spinner"></div>
    <h1>Waking up <code>{host_esc}</code>…</h1>
    <p id="status">Restoring workload <code>{wid_esc}</code> from sleep. You will be connected automatically in a moment.</p>
  </div>
  <script>
    (function poll() {{
      fetch("/_klyro/wake-status?host=" + encodeURIComponent(location.hostname), {{ cache: "no-store" }})
        .then(function(r) {{
          if (!r.ok) throw new Error("not status endpoint");
          return r.json();
        }})
        .then(function(data) {{
          if (data && data.ready) {{
            location.reload();
          }} else {{
            setTimeout(poll, 450);
          }}
        }})
        .catch(function() {{
          // Caddy already switched upstream off wake handler: reload into live app.
          setTimeout(function() {{ location.reload(); }}, 150);
        }});
    }})();
  </script>
</body>
</html>"#
    )
}

/// Internal Caddy wake handler (`/_klyro/wake`): wakes the sleeping workload backing a
/// `wake_on_http` route, waits briefly for instant RAM restores, or serves an auto-reloading
/// browser splash page / Retry-After for API clients.
pub(crate) async fn http_wake_proxy_entry(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Query(q): Query<WakeQuery>,
) -> Response {
    let Some(hostname) = resolve_target_hostname(&headers, q.host.as_deref()) else {
        return api_err(StatusCode::BAD_REQUEST, "missing target host for wake").into_response();
    };
    let Some(route) = find_wake_route(&svc, &hostname) else {
        return api_err(
            StatusCode::NOT_FOUND,
            format!("no active wake-on-HTTP route matches '{hostname}'"),
        )
        .into_response();
    };
    let wid = route.workload_id.clone().unwrap_or_default();
    let wants_html = headers
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/html"));

    // For browsers wait briefly (~1.3s) so near-instant CH RAM restores complete invisibly;
    // for API / non-HTML clients wait up to 20s and then redirect to the live app.
    let wait = if wants_html {
        Duration::from_millis(1300)
    } else {
        Duration::from_secs(20)
    };

    match svc.wake_route_and_wait(&route, wait).await {
        Ok(true) if wants_html => (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8")),
                (CACHE_CONTROL, HeaderValue::from_static("no-store")),
            ],
            "<!doctype html><html><head><meta charset='utf-8'><script>location.replace(location.href);</script></head><body></body></html>".to_string(),
        )
            .into_response(),
        Ok(true) => (
            StatusCode::TEMPORARY_REDIRECT,
            [
                (LOCATION, format!("https://{hostname}/")),
                (CACHE_CONTROL, "no-store".to_string()),
            ],
            "",
        )
            .into_response(),
        Ok(false) if wants_html => (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8")),
                (CACHE_CONTROL, HeaderValue::from_static("no-store")),
                (RETRY_AFTER, HeaderValue::from_static("2")),
            ],
            render_waking_html(&hostname, &wid),
        )
            .into_response(),
        Ok(false) => (
            StatusCode::SERVICE_UNAVAILABLE,
            [
                (CONTENT_TYPE, HeaderValue::from_static("application/json")),
                (CACHE_CONTROL, HeaderValue::from_static("no-store")),
                (RETRY_AFTER, HeaderValue::from_static("2")),
            ],
            serde_json::json!({
                "status": "waking",
                "hostname": hostname,
                "workload_id": wid,
            })
            .to_string(),
        )
            .into_response(),
        Err(err) => api_err(StatusCode::BAD_GATEWAY, err).into_response(),
    }
}

/// Polled by the browser wake splash page until both the guest port is open and Caddy switched back.
pub(crate) async fn http_wake_status(
    State(svc): State<ControlService>,
    headers: HeaderMap,
    Query(q): Query<WakeQuery>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let hostname = resolve_target_hostname(&headers, q.host.as_deref())
        .ok_or_else(|| api_err(StatusCode::BAD_REQUEST, "missing host"))?;
    let route = find_wake_route(&svc, &hostname)
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "wake route not found"))?;
    let wid = route.workload_id.clone().unwrap_or_default();
    let state = svc.workloads.refresh_entry(&wid).state;
    let ready = if state == WorkloadState::Running {
        svc.sync_sleeping_routes().await;
        svc.is_route_upstream_ready(&route).await
    } else {
        false
    };
    Ok(Json(serde_json::json!({
        "hostname": hostname,
        "workload_id": wid,
        "state": state.as_str(),
        "ready": ready,
    })))
}

use crate::service::ControlService;
use klyro_auth::{AuthState, SESSION_COOKIE_NAME};
use klyro_ingress::tls::DynamicSniResolver;
use klyro_ingress::{AuthVerifier, BoxFuture, IngressRoute, IngressTable, WakeHandler};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

struct KlyroAuthVerifier {
    auth: AuthState,
}

impl AuthVerifier for KlyroAuthVerifier {
    fn verify_cookie_or_bearer(
        &self,
        cookie_header: Option<&str>,
        auth_header: Option<&str>,
    ) -> bool {
        if !self.auth.auth_required() {
            return true;
        }
        if let Some(auth_val) = auth_header {
            let trimmed = auth_val.trim();
            if let Some(token) = trimmed
                .strip_prefix("Bearer ")
                .or_else(|| trimmed.strip_prefix("bearer "))
            {
                let token = token.trim();
                if self.auth.tokens.verify_bearer(token).is_some()
                    || self.auth.signer.verify(token).is_ok()
                {
                    return true;
                }
            }
        }
        if let Some(cookie_val) = cookie_header {
            for part in cookie_val.split(';') {
                let part = part.trim();
                if let Some((name, val)) = part.split_once('=')
                    && name.trim() == SESSION_COOKIE_NAME
                    && self.auth.signer.verify(val.trim()).is_ok()
                {
                    return true;
                }
            }
        }
        false
    }
}

struct KlyroWakeHandler;

impl WakeHandler for KlyroWakeHandler {
    fn wake_and_wait<'a>(&'a self, route: &'a IngressRoute) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let _ = route;
            Ok(false)
        })
    }
}

fn ingress_enabled() -> bool {
    if std::env::var("KLYRO_INGRESS_DISABLE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return false;
    }
    if std::env::var("KLYRO_INGRESS_ENABLE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return true;
    }
    unsafe { libc::geteuid() == 0 }
}

fn parse_listen_env(key: &str, default: &str) -> SocketAddr {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse::<SocketAddr>().ok())
        .unwrap_or_else(|| default.parse().expect("valid default ingress socket addr"))
}

fn snapshot_routes(svc: &ControlService) -> Vec<IngressRoute> {
    svc.routes
        .list()
        .into_iter()
        .filter(|r| r.enabled)
        .map(|r| {
            let sleeping = svc.routes.is_route_sleeping(&r);
            IngressRoute {
                host: r.hostname,
                upstream_host: r.upstream_host,
                upstream_port: r.upstream_port,
                require_auth: r.protect_sso,
                wake_on_http: r.wake_on_http,
                workload_id: r.workload_id,
                sleeping,
            }
        })
        .collect()
}

pub fn spawn_embedded_ingress(svc: ControlService, http_listen: SocketAddr) {
    if !ingress_enabled() {
        return;
    }

    let http_addr = parse_listen_env("KLYRO_INGRESS_HTTP", "0.0.0.0:80");
    let https_addr = parse_listen_env("KLYRO_INGRESS_HTTPS", "0.0.0.0:443");

    let table = IngressTable::new();
    let sni_resolver = Arc::new(DynamicSniResolver::new());

    let cert_path = svc.data_dir.join("pki").join("server.crt");
    let key_path = svc.data_dir.join("pki").join("server.key");
    if let (Ok(cert_pem), Ok(key_pem)) = (
        std::fs::read_to_string(&cert_path),
        std::fs::read_to_string(&key_path),
    ) {
        if let Err(err) = sni_resolver.set_fallback_pem(&cert_pem, &key_pem) {
            warn!(error = %err, "failed to load fallback TLS cert for klyro-ingress");
        }
    } else {
        warn!(
            cert = %cert_path.display(),
            key = %key_path.display(),
            "fallback TLS cert/key missing for klyro-ingress"
        );
    }

    let auth_verifier = Arc::new(KlyroAuthVerifier {
        auth: svc.auth.clone(),
    });
    let wake_handler = Arc::new(KlyroWakeHandler);

    let default_port = http_listen.port();
    let table_sync = table.clone();
    let svc_sync = svc.clone();
    tokio::spawn(async move {
        table_sync
            .set_default_upstream("127.0.0.1", default_port)
            .await;
        table_sync.replace_all(snapshot_routes(&svc_sync)).await;
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            table_sync.replace_all(snapshot_routes(&svc_sync)).await;
        }
    });

    tokio::spawn(async move {
        info!(%http_addr, %https_addr, "starting embedded klyro-ingress reverse proxy");
        if let Err(err) = klyro_ingress::proxy::serve_ingress(
            http_addr,
            https_addr,
            table,
            sni_resolver,
            wake_handler,
            auth_verifier,
        )
        .await
        {
            warn!(error = %err, "embedded klyro-ingress stopped with error");
        }
    });
}

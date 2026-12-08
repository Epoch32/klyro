use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderName, HeaderValue, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use klyro_core::manifest::WafProfile;
use klyro_tunnel::TunnelRegistry;
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EdgeError {
    #[error("tunnel error: {0}")]
    Tunnel(#[from] klyro_tunnel::TunnelError),

    #[error("upstream HTTP parse error: {0}")]
    UpstreamParse(String),
}

#[derive(Debug, Clone)]
pub struct EdgeUpstreamRule {
    pub domain: String,
    pub path_prefix: String,
    pub tunnel_id: String,
    /// `host:port` dialed by the home `klyrod` peer on its local SDN.
    pub target_addr: String,
    pub preserve_host: bool,
}

#[derive(Debug, Clone)]
pub struct EdgeConfig {
    pub waf: WafProfile,
    pub cache_paths: Vec<String>,
    pub cache_ttl: Duration,
    pub upstreams: Vec<EdgeUpstreamRule>,
}

const MAX_CACHE_ENTRIES: usize = 1024;
const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone)]
struct CachedHttpResponse {
    status: StatusCode,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Vec<u8>,
    expires_at: Instant,
}

#[derive(Clone)]
pub struct EdgeProxyState {
    pub config: Arc<EdgeConfig>,
    pub tunnels: TunnelRegistry,
    cache: Arc<RwLock<BTreeMap<String, Arc<CachedHttpResponse>>>>,
}

impl EdgeProxyState {
    pub fn new(config: EdgeConfig, tunnels: TunnelRegistry) -> Self {
        Self {
            config: Arc::new(config),
            tunnels,
            cache: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    fn match_rule(&self, host: &str, path: &str) -> Option<&EdgeUpstreamRule> {
        self.config
            .upstreams
            .iter()
            .filter(|r| r.domain.eq_ignore_ascii_case(host) && path.starts_with(&r.path_prefix))
            .max_by_key(|r| r.path_prefix.len())
    }

    fn is_cacheable_path(&self, path: &str) -> bool {
        self.config.cache_paths.iter().any(|glob| {
            if let Some(prefix) = glob.strip_suffix('*') {
                path.starts_with(prefix)
            } else {
                path == glob
            }
        })
    }
}

fn waf_allows(waf: WafProfile, path: &str) -> bool {
    match waf {
        WafProfile::Off => true,
        WafProfile::Basic | WafProfile::Strict => {
            !path.contains("..") && !path.contains('\0') && !path.contains("%2e%2e")
        }
    }
}

fn build_response(
    status: StatusCode,
    headers: &[(HeaderName, HeaderValue)],
    body: Vec<u8>,
    cache_hdr: &'static str,
) -> Response {
    let mut resp = (status, body).into_response();
    let h = resp.headers_mut();
    for (k, v) in headers {
        if k != header::TRANSFER_ENCODING && k != header::CONNECTION && k != header::CONTENT_LENGTH {
            h.append(k.clone(), v.clone());
        }
    }
    h.insert("x-klyro-edge-cache", HeaderValue::from_static(cache_hdr));
    resp
}

struct ParsedHttpResponse {
    status: StatusCode,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Vec<u8>,
}

fn parse_http1_response(raw: &[u8]) -> Result<ParsedHttpResponse, EdgeError> {
    let mut header_buf = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Response::new(&mut header_buf);
    let body_offset = match parsed
        .parse(raw)
        .map_err(|e| EdgeError::UpstreamParse(e.to_string()))?
    {
        httparse::Status::Complete(n) => n,
        httparse::Status::Partial => {
            return Err(EdgeError::UpstreamParse("incomplete HTTP response from origin".into()));
        }
    };

    let code = parsed
        .code
        .ok_or_else(|| EdgeError::UpstreamParse("missing HTTP status code".into()))?;
    let status = StatusCode::from_u16(code)
        .map_err(|e| EdgeError::UpstreamParse(format!("invalid status code {code}: {e}")))?;

    let mut headers = Vec::new();
    for hdr in parsed.headers.iter() {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(hdr.name.as_bytes()),
            HeaderValue::from_bytes(hdr.value),
        ) {
            headers.push((name, val));
        }
    }

    Ok(ParsedHttpResponse {
        status,
        headers,
        body: raw[body_offset..].to_vec(),
    })
}

async fn handle_edge_request(
    State(state): State<EdgeProxyState>,
    req: Request<Body>,
) -> Response {
    let method = req.method().clone();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let path = req.uri().path().to_string();

    if !waf_allows(state.config.waf, &path) {
        return (StatusCode::FORBIDDEN, "blocked by Klyro Edge WAF").into_response();
    }

    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| h.split(':').next().unwrap_or(h).to_string())
        .unwrap_or_default();

    let Some(rule) = state.match_rule(&host, &path).cloned() else {
        return (StatusCode::NOT_FOUND, "unknown edge domain or route").into_response();
    };

    let cacheable = matches!(method, Method::GET | Method::HEAD) && state.is_cacheable_path(&path);
    let cache_key = format!("{host}:{path_and_query}");

    if cacheable {
        let now = Instant::now();
        let hit = state
            .cache
            .read()
            .expect("edge cache lock")
            .get(&cache_key)
            .cloned();
        if let Some(hit) = hit {
            if now < hit.expires_at {
                return build_response(hit.status, &hit.headers, hit.body.clone(), "HIT");
            }
            state.cache.write().expect("edge cache lock").remove(&cache_key);
        }
    }

    let (parts, body) = req.into_parts();
    let body_bytes = match axum::body::to_bytes(body, 16 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return (StatusCode::PAYLOAD_TOO_LARGE, "request body too large").into_response(),
    };

    let (mut send, mut recv) = match state
        .tunnels
        .open_proxy_stream(&rule.tunnel_id, &rule.target_addr)
        .await
    {
        Ok(streams) => streams,
        Err(e) => {
            return (StatusCode::BAD_GATEWAY, format!("origin tunnel unavailable: {e}")).into_response();
        }
    };

    let forward_host = if rule.preserve_host && !host.is_empty() {
        host.as_str()
    } else {
        rule.target_addr.as_str()
    };

    let mut wire = format!("{method} {path_and_query} HTTP/1.1\r\nHost: {forward_host}\r\nConnection: close\r\n");
    if !body_bytes.is_empty() {
        wire.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    }
    for (k, v) in &parts.headers {
        if k == header::HOST || k == header::CONNECTION || k == header::CONTENT_LENGTH {
            continue;
        }
        if let Ok(val) = v.to_str() {
            wire.push_str(&format!("{k}: {val}\r\n"));
        }
    }
    wire.push_str("\r\n");

    if send.write_all(wire.as_bytes()).await.is_err()
        || (!body_bytes.is_empty() && send.write_all(&body_bytes).await.is_err())
        || send.finish().is_err()
    {
        return (StatusCode::BAD_GATEWAY, "failed writing to origin tunnel").into_response();
    }

    let raw_resp = match recv.read_to_end(32 * 1024 * 1024).await {
        Ok(b) => b,
        Err(e) => {
            return (StatusCode::BAD_GATEWAY, format!("failed reading origin response: {e}")).into_response();
        }
    };

    let ParsedHttpResponse {
        status,
        headers,
        body: resp_body,
    } = match parse_http1_response(&raw_resp) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    };

    if cacheable && status == StatusCode::OK && resp_body.len() <= MAX_CACHE_BYTES {
        let now = Instant::now();
        let entry = Arc::new(CachedHttpResponse {
            status,
            headers,
            body: resp_body,
            expires_at: now + state.config.cache_ttl,
        });
        {
            let mut cache = state.cache.write().expect("edge cache lock");
            cache.retain(|_, v| v.expires_at > now);
            let mut total_bytes: usize = cache.values().map(|v| v.body.len()).sum();
            while cache.len() >= MAX_CACHE_ENTRIES || total_bytes + entry.body.len() > MAX_CACHE_BYTES {
                let Some(oldest_key) = cache
                    .iter()
                    .min_by_key(|(_, v)| v.expires_at)
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                if let Some(removed) = cache.remove(&oldest_key) {
                    total_bytes = total_bytes.saturating_sub(removed.body.len());
                }
            }
            cache.insert(cache_key, entry.clone());
        }
        return build_response(entry.status, &entry.headers, entry.body.clone(), "MISS");
    }

    build_response(
        status,
        &headers,
        resp_body,
        if cacheable { "MISS" } else { "BYPASS" },
    )
}

pub fn build_edge_router(state: EdgeProxyState) -> Router {
    Router::new()
        .fallback(handle_edge_request)
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use klyro_tunnel::{TunnelClient, TunnelServer, build_client_config, build_server_config};
    use klyro_vault::ClusterCa;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;
    use tower::ServiceExt;

    #[tokio::test]
    async fn edge_proxy_tunnels_caches_and_enforces_waf_over_mtls_quic() {
        // 1. Start mock home web app behind NAT with request counter
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let home_app = Router::new()
            .route(
                "/static/logo.txt",
                get({
                    let h = hits_clone.clone();
                    move || async move {
                        h.fetch_add(1, Ordering::SeqCst);
                        "klyro-static-logo"
                    }
                }),
            )
            .route(
                "/api/ping",
                get(move || async move {
                    let n = hits_clone.fetch_add(1, Ordering::SeqCst) + 1;
                    format!("live-pong-{n}")
                }),
            );

        let home_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let home_addr = home_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(home_listener, home_app).await;
        });

        // 2. Establish outbound PQ-hybrid mTLS QUIC tunnel from home -> remote Edge VPS
        let ca = ClusterCa::generate("klyro-edge-test").unwrap();
        let srv_cert = ca
            .issue_server_cert("edge-vps", vec!["localhost".into(), "127.0.0.1".into()])
            .unwrap();
        let cli_cert = ca.issue_client_cert("home-klyrod").unwrap();

        let srv_cfg =
            build_server_config(&ca.cert_pem(), &srv_cert.cert_pem, &srv_cert.key_pem).unwrap();
        let cli_cfg =
            build_client_config(&ca.cert_pem(), &cli_cert.cert_pem, &cli_cert.key_pem).unwrap();

        let tunnel_srv =
            Arc::new(TunnelServer::bind("127.0.0.1:0".parse().unwrap(), srv_cfg).unwrap());
        let edge_quic_addr = tunnel_srv.local_addr().unwrap();
        let registry = tunnel_srv.registry();
        let srv_runner = tunnel_srv.clone();
        tokio::spawn(async move { srv_runner.run().await });

        let tunnel_cli = Arc::new(
            TunnelClient::connect(
                edge_quic_addr,
                "localhost",
                cli_cfg,
                "home-node-1",
                "us-central",
                vec!["http_edge".into()],
                600,
            )
            .await
            .unwrap(),
        );
        let cli_runner = tunnel_cli.clone();
        tokio::spawn(async move { cli_runner.serve_incoming().await });

        // 3. Build HTTP Edge reverse proxy router
        let edge_app = build_edge_router(EdgeProxyState::new(
            EdgeConfig {
                waf: WafProfile::Basic,
                cache_paths: vec!["/static/*".into(), "/hls/*".into()],
                cache_ttl: Duration::from_secs(60),
                upstreams: vec![EdgeUpstreamRule {
                    domain: "app.example.com".into(),
                    path_prefix: "/".into(),
                    tunnel_id: "home-node-1".into(),
                    target_addr: home_addr.to_string(),
                    preserve_host: true,
                }],
            },
            registry,
        ));

        // First /static/logo.txt -> MISS -> tunnels to home app (hits = 1)
        let r1 = edge_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/static/logo.txt")
                    .header(header::HOST, "app.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.headers().get("x-klyro-edge-cache").unwrap(), "MISS");
        assert_eq!(
            axum::body::to_bytes(r1.into_body(), 1024).await.unwrap(),
            &b"klyro-static-logo"[..]
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Second /static/logo.txt -> HIT directly from Edge cache (home app untouched!)
        let r2 = edge_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/static/logo.txt")
                    .header(header::HOST, "app.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(r2.headers().get("x-klyro-edge-cache").unwrap(), "HIT");
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Dynamic /api/ping -> BYPASS -> tunnels live to home app (hits = 2)
        let r3 = edge_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/ping")
                    .header(header::HOST, "app.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        assert_eq!(r3.headers().get("x-klyro-edge-cache").unwrap(), "BYPASS");
        assert_eq!(
            axum::body::to_bytes(r3.into_body(), 1024).await.unwrap(),
            &b"live-pong-2"[..]
        );

        // WAF blocks path traversal before touching tunnel
        let r4 = edge_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/static/../../etc/passwd")
                    .header(header::HOST, "app.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r4.status(), StatusCode::FORBIDDEN);

        // Unknown domain -> 404
        let r5 = edge_app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::HOST, "unknown.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r5.status(), StatusCode::NOT_FOUND);

        tunnel_cli.close();
        tunnel_srv.close();
    }
}

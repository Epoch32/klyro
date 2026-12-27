use crate::tls::DynamicSniResolver;
use crate::{AuthVerifier, IngressTable, WakeHandler};
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{ACCEPT, AUTHORIZATION, COOKIE, HOST, HeaderName, HeaderValue, LOCATION, UPGRADE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::ServerConfig;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, warn};

pub type ProxyBody = BoxBody<Bytes, hyper::Error>;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

const X_FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const X_FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");
const X_FORWARDED_HOST: HeaderName = HeaderName::from_static("x-forwarded-host");

#[derive(Debug, Clone, Copy, Default)]
pub struct RequestMeta {
    pub client_ip: Option<IpAddr>,
    pub is_tls: bool,
}

fn full_body(msg: &'static str) -> ProxyBody {
    Full::new(Bytes::from_static(msg.as_bytes()))
        .map_err(|never| match never {})
        .boxed()
}

fn empty_body() -> ProxyBody {
    full_body("")
}

fn status_response(status: StatusCode, msg: &'static str) -> Response<ProxyBody> {
    let mut resp = Response::new(full_body(msg));
    *resp.status_mut() = status;
    resp
}

fn redirect_response(location: &str) -> Response<ProxyBody> {
    let mut resp = Response::new(empty_body());
    *resp.status_mut() = StatusCode::FOUND;
    if let Ok(val) = HeaderValue::from_str(location) {
        resp.headers_mut().insert(LOCATION, val);
    }
    resp
}

fn percent_encode_query_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

fn apply_forwarding_headers(req: &mut Request<Incoming>, host: &str, meta: RequestMeta) {
    if let Some(ip) = meta.client_ip {
        let new_val = match req
            .headers()
            .get(&X_FORWARDED_FOR)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(existing) => format!("{existing}, {ip}"),
            None => ip.to_string(),
        };
        if let Ok(hv) = HeaderValue::from_str(&new_val) {
            req.headers_mut().insert(X_FORWARDED_FOR, hv);
        }
    }
    if !req.headers().contains_key(&X_FORWARDED_PROTO) {
        let proto = if meta.is_tls { "https" } else { "http" };
        req.headers_mut()
            .insert(X_FORWARDED_PROTO, HeaderValue::from_static(proto));
    }
    if !host.is_empty() && !req.headers().contains_key(&X_FORWARDED_HOST)
        && let Ok(hv) = HeaderValue::from_str(host)
    {
        req.headers_mut().insert(X_FORWARDED_HOST, hv);
    }
}

pub async fn serve_ingress(
    http_addr: SocketAddr,
    https_addr: SocketAddr,
    table: IngressTable,
    sni_resolver: Arc<DynamicSniResolver>,
    wake_handler: Arc<dyn WakeHandler>,
    auth_verifier: Arc<dyn AuthVerifier>,
) -> anyhow::Result<()> {
    let http_listener = TcpListener::bind(http_addr).await?;
    let https_listener = TcpListener::bind(https_addr).await?;

    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    let mut kx = vec![rustls::crypto::aws_lc_rs::kx_group::X25519MLKEM768];
    kx.extend(provider.kx_groups);
    provider.kx_groups = kx;

    let mut tls_cfg = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_cert_resolver(sni_resolver);
    tls_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));

    let t1 = table.clone();
    let w1 = wake_handler.clone();
    let a1 = auth_verifier.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, peer_addr)) = http_listener.accept().await else {
                continue;
            };
            let io = TokioIo::new(stream);
            let t = t1.clone();
            let w = w1.clone();
            let a = a1.clone();
            let meta = RequestMeta {
                client_ip: Some(peer_addr.ip()),
                is_tls: false,
            };
            tokio::spawn(async move {
                let svc = service_fn(move |req| {
                    handle_request_with_meta(req, t.clone(), w.clone(), a.clone(), meta)
                });
                let _ = http1::Builder::new()
                    .preserve_header_case(true)
                    .serve_connection(io, svc)
                    .with_upgrades()
                    .await;
            });
        }
    });

    loop {
        let Ok((stream, peer_addr)) = https_listener.accept().await else {
            continue;
        };
        let acc = acceptor.clone();
        let t = table.clone();
        let w = wake_handler.clone();
        let a = auth_verifier.clone();
        let meta = RequestMeta {
            client_ip: Some(peer_addr.ip()),
            is_tls: true,
        };
        tokio::spawn(async move {
            let Ok(tls_stream) = acc.accept(stream).await else {
                return;
            };
            let io = TokioIo::new(tls_stream);
            let svc = service_fn(move |req| {
                handle_request_with_meta(req, t.clone(), w.clone(), a.clone(), meta)
            });
            let _ = http1::Builder::new()
                .preserve_header_case(true)
                .serve_connection(io, svc)
                .with_upgrades()
                .await;
        });
    }
}

pub async fn handle_request(
    req: Request<Incoming>,
    table: IngressTable,
    wake_handler: Arc<dyn WakeHandler>,
    auth_verifier: Arc<dyn AuthVerifier>,
) -> Result<Response<ProxyBody>, Infallible> {
    handle_request_with_meta(req, table, wake_handler, auth_verifier, RequestMeta::default()).await
}

pub async fn handle_request_with_meta(
    mut req: Request<Incoming>,
    table: IngressTable,
    wake_handler: Arc<dyn WakeHandler>,
    auth_verifier: Arc<dyn AuthVerifier>,
    meta: RequestMeta,
) -> Result<Response<ProxyBody>, Infallible> {
    let host = req
        .headers()
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let Some(route) = table.get(&host).await else {
        return Ok(status_response(StatusCode::NOT_FOUND, "klyro-ingress: unknown host"));
    };

    if route.require_auth {
        let cookie = req.headers().get(COOKIE).and_then(|v| v.to_str().ok());
        let auth = req
            .headers()
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        if !auth_verifier.verify_cookie_or_bearer(cookie, auth) {
            let wants_html = req
                .headers()
                .get(ACCEPT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|a| a.contains("text/html"));
            if wants_html && req.method() == hyper::Method::GET {
                let path = req.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/");
                let encoded = percent_encode_query_value(path);
                let loc = format!("/login?next={encoded}");
                return Ok(redirect_response(&loc));
            }
            return Ok(status_response(StatusCode::UNAUTHORIZED, "unauthorized"));
        }
    }

    if route.wake_on_http && route.sleeping {
        debug!(host = %route.host, "waking sleeping workload on HTTP request");
        if let Err(err) = wake_handler.wake_and_wait(&route).await {
            warn!(host = %route.host, error = %err, "wake-on-http failed");
            return Ok(status_response(StatusCode::BAD_GATEWAY, "upstream wake failed"));
        }
    }

    apply_forwarding_headers(&mut req, &host, meta);

    let upstream_addr = format!("{}:{}", route.upstream_host, route.upstream_port);
    let stream = match timeout(CONNECT_TIMEOUT, TcpStream::connect(&upstream_addr)).await {
        Ok(Ok(s)) => s,
        Ok(Err(err)) => {
            debug!(%upstream_addr, error = %err, "upstream connect failed");
            return Ok(status_response(StatusCode::BAD_GATEWAY, "upstream unreachable"));
        }
        Err(_) => {
            warn!(%upstream_addr, "upstream connect timed out");
            return Ok(status_response(StatusCode::GATEWAY_TIMEOUT, "upstream connect timeout"));
        }
    };

    let io = TokioIo::new(stream);
    let (mut sender, conn) = match timeout(
        HANDSHAKE_TIMEOUT,
        hyper::client::conn::http1::Builder::new()
            .preserve_header_case(true)
            .handshake(io),
    )
    .await
    {
        Ok(Ok(pair)) => pair,
        _ => {
            return Ok(status_response(
                StatusCode::BAD_GATEWAY,
                "upstream handshake failed",
            ));
        }
    };
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });

    let is_upgrade = req.headers().contains_key(UPGRADE);
    if is_upgrade {
        let client_upgrade = hyper::upgrade::on(&mut req);
        let mapped_req = req.map(|b| b.boxed());
        let Ok(Ok(mut upstream_resp)) =
            timeout(REQUEST_TIMEOUT, sender.send_request(mapped_req)).await
        else {
            return Ok(status_response(StatusCode::BAD_GATEWAY, "upstream upgrade failed"));
        };
        if upstream_resp.status() == StatusCode::SWITCHING_PROTOCOLS {
            let upstream_upgrade = hyper::upgrade::on(&mut upstream_resp);
            tokio::spawn(async move {
                if let (Ok(c), Ok(u)) = (client_upgrade.await, upstream_upgrade.await) {
                    let mut c_io = TokioIo::new(c);
                    let mut u_io = TokioIo::new(u);
                    let _ = tokio::io::copy_bidirectional(&mut c_io, &mut u_io).await;
                }
            });
        }
        return Ok(upstream_resp.map(|b| b.boxed()));
    }

    let mapped_req = req.map(|b| b.boxed());
    match timeout(REQUEST_TIMEOUT, sender.send_request(mapped_req)).await {
        Ok(Ok(resp)) => Ok(resp.map(|b| b.boxed())),
        Ok(Err(_)) => Ok(status_response(
            StatusCode::BAD_GATEWAY,
            "upstream request failed",
        )),
        Err(_) => Ok(status_response(
            StatusCode::GATEWAY_TIMEOUT,
            "upstream request timeout",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BoxFuture, IngressRoute};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct TestAuth(bool);
    impl AuthVerifier for TestAuth {
        fn verify_cookie_or_bearer(
            &self,
            _cookie_header: Option<&str>,
            auth_header: Option<&str>,
        ) -> bool {
            self.0 || auth_header == Some("Bearer ok")
        }
    }

    struct TestWake(Arc<AtomicBool>);
    impl WakeHandler for TestWake {
        fn wake_and_wait<'a>(
            &'a self,
            _route: &'a IngressRoute,
        ) -> BoxFuture<'a, Result<bool, String>> {
            Box::pin(async move {
                self.0.store(true, Ordering::SeqCst);
                Ok(true)
            })
        }
    }

    #[tokio::test]
    async fn proxies_and_wakes_sleeping_route_and_enforces_auth() {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = upstream.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = upstream.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let svc = service_fn(|_req: Request<Incoming>| async {
                        Ok::<_, Infallible>(Response::new(full_body("hello from upstream")))
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(s), svc)
                        .await;
                });
            }
        });

        let table = IngressTable::new();
        table
            .replace_all(vec![IngressRoute {
                host: "app.klyro.local".into(),
                upstream_host: "127.0.0.1".into(),
                upstream_port: up_port,
                require_auth: true,
                wake_on_http: true,
                workload_id: Some("vm-1".into()),
                sleeping: true,
            }])
            .await;

        let woke = Arc::new(AtomicBool::new(false));
        let wake_h = Arc::new(TestWake(woke.clone()));
        let auth_v = Arc::new(TestAuth(false));

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((s, _)) = proxy_listener.accept().await else {
                    break;
                };
                let t = table.clone();
                let w = wake_h.clone();
                let a = auth_v.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |req| {
                        handle_request(req, t.clone(), w.clone(), a.clone())
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(s), svc)
                        .await;
                });
            }
        });

        // 1. Unauthenticated -> 401
        let stream = TcpStream::connect(proxy_addr).await.unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = Request::builder()
            .header(HOST, "app.klyro.local")
            .body(empty_body())
            .unwrap();
        let resp = sender.send_request(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(!woke.load(Ordering::SeqCst));

        // 2. Authenticated -> wakes sleeping route & proxies 200
        let stream2 = TcpStream::connect(proxy_addr).await.unwrap();
        let (mut sender2, conn2) = hyper::client::conn::http1::handshake(TokioIo::new(stream2))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn2.await;
        });
        let req2 = Request::builder()
            .header(HOST, "app.klyro.local")
            .header(AUTHORIZATION, "Bearer ok")
            .body(empty_body())
            .unwrap();
        let resp2 = sender2.send_request(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert!(woke.load(Ordering::SeqCst));
        let body_bytes = resp2.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body_bytes[..], b"hello from upstream");
    }

    #[test]
    fn percent_encodes_redirect_query_values() {
        assert_eq!(
            percent_encode_query_value("/settings?tab=users&a=1"),
            "%2Fsettings%3Ftab%3Dusers%26a%3D1"
        );
    }

    #[tokio::test]
    async fn forwards_client_ip_proto_and_host_headers() {
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = upstream.local_addr().unwrap().port();
        tokio::spawn(async move {
            let Ok((s, _)) = upstream.accept().await else {
                return;
            };
            let svc = service_fn(|req: Request<Incoming>| async move {
                let xff = req.headers().get(&X_FORWARDED_FOR).and_then(|v| v.to_str().ok()).unwrap_or("");
                let xfp = req.headers().get(&X_FORWARDED_PROTO).and_then(|v| v.to_str().ok()).unwrap_or("");
                let xfh = req.headers().get(&X_FORWARDED_HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
                let msg = format!("{xff}|{xfp}|{xfh}");
                Ok::<_, Infallible>(Response::new(Full::new(Bytes::from(msg)).map_err(|n| match n {}).boxed()))
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(s), svc)
                .await;
        });

        let table = IngressTable::new();
        table
            .replace_all(vec![IngressRoute {
                host: "app.example.com".into(),
                upstream_host: "127.0.0.1".into(),
                upstream_port: up_port,
                require_auth: false,
                wake_on_http: false,
                workload_id: None,
                sleeping: false,
            }])
            .await;

        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        tokio::spawn(async move {
            let Ok((s, _)) = proxy_listener.accept().await else {
                return;
            };
            let meta = RequestMeta {
                client_ip: Some("203.0.113.42".parse().unwrap()),
                is_tls: true,
            };
            let wake_h = Arc::new(TestWake(Arc::new(AtomicBool::new(false))));
            let auth_v = Arc::new(TestAuth(true));
            let svc = service_fn(move |req| {
                handle_request_with_meta(req, table.clone(), wake_h.clone(), auth_v.clone(), meta)
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(s), svc)
                .await;
        });

        let stream = TcpStream::connect(proxy_addr).await.unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = Request::builder()
            .header(HOST, "app.example.com")
            .body(empty_body())
            .unwrap();
        let resp = sender.send_request(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"203.0.113.42|https|app.example.com");
    }
}

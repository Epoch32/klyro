use crate::tls::DynamicSniResolver;
use crate::{AuthVerifier, IngressTable, WakeHandler};
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{ACCEPT, AUTHORIZATION, COOKIE, HOST, LOCATION, UPGRADE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::ServerConfig;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tracing::{debug, warn};

pub type ProxyBody = BoxBody<Bytes, hyper::Error>;

fn full_body(msg: &'static str) -> ProxyBody {
    Full::new(Bytes::from_static(msg.as_bytes()))
        .map_err(|never| match never {})
        .boxed()
}

fn empty_body() -> ProxyBody {
    full_body("")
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
            let Ok((stream, _)) = http_listener.accept().await else {
                continue;
            };
            let io = TokioIo::new(stream);
            let t = t1.clone();
            let w = w1.clone();
            let a = a1.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req| {
                    handle_request(req, t.clone(), w.clone(), a.clone())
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
        let Ok((stream, _)) = https_listener.accept().await else {
            continue;
        };
        let acc = acceptor.clone();
        let t = table.clone();
        let w = wake_handler.clone();
        let a = auth_verifier.clone();
        tokio::spawn(async move {
            let Ok(tls_stream) = acc.accept(stream).await else {
                return;
            };
            let io = TokioIo::new(tls_stream);
            let svc = service_fn(move |req| {
                handle_request(req, t.clone(), w.clone(), a.clone())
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
    mut req: Request<Incoming>,
    table: IngressTable,
    wake_handler: Arc<dyn WakeHandler>,
    auth_verifier: Arc<dyn AuthVerifier>,
) -> Result<Response<ProxyBody>, Infallible> {
    let host = req
        .headers()
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let Some(route) = table.get(&host).await else {
        return Ok(Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(full_body("klyro-ingress: unknown host"))
            .unwrap());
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
                let loc = format!("/login?next={path}");
                return Ok(Response::builder()
                    .status(StatusCode::FOUND)
                    .header(LOCATION, loc)
                    .body(empty_body())
                    .unwrap());
            }
            return Ok(Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(full_body("unauthorized"))
                .unwrap());
        }
    }

    if route.wake_on_http && route.sleeping {
        debug!(host = %route.host, "waking sleeping workload on HTTP request");
        if let Err(err) = wake_handler.wake_and_wait(&route).await {
            warn!(host = %route.host, error = %err, "wake-on-http failed");
            return Ok(Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(full_body("upstream wake failed"))
                .unwrap());
        }
    }

    let upstream_addr = format!("{}:{}", route.upstream_host, route.upstream_port);
    let Ok(stream) = TcpStream::connect(&upstream_addr).await else {
        return Ok(Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(full_body("upstream unreachable"))
            .unwrap());
    };

    let io = TokioIo::new(stream);
    let Ok((mut sender, conn)) = hyper::client::conn::http1::Builder::new()
        .preserve_header_case(true)
        .handshake(io)
        .await
    else {
        return Ok(Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(full_body("upstream handshake failed"))
            .unwrap());
    };
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });

    let is_upgrade = req.headers().contains_key(UPGRADE);
    if is_upgrade {
        let client_upgrade = hyper::upgrade::on(&mut req);
        let mapped_req = req.map(|b| b.boxed());
        let Ok(mut upstream_resp) = sender.send_request(mapped_req).await else {
            return Ok(Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(full_body("upstream upgrade failed"))
                .unwrap());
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
    match sender.send_request(mapped_req).await {
        Ok(resp) => Ok(resp.map(|b| b.boxed())),
        Err(_) => Ok(Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(full_body("upstream request failed"))
            .unwrap()),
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
}

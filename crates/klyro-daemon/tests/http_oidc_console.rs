use axum::Router;
use klyro_auth::AuthState;
use klyro_daemon::{DaemonConfig, build_http_router, init_control_service, system};
use tokio::net::TcpListener;

#[tokio::test]
async fn authelia_oidc_pkce_cookie_and_rbac_end_to_end() {
    use axum::body::Body;
    use axum::http::{Request as HttpRequest, StatusCode, header};
    use axum::routing::{get, post};
    use axum::Json;
    use http_body_util::BodyExt;
    use klyro_auth::{GroupRoleMapping, OidcConfig};
    use tower::ServiceExt;

    // 1. Spin up a local mock Authelia OIDC provider
    let idp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let idp_addr = idp_listener.local_addr().unwrap();
    let issuer = format!("http://{idp_addr}");
    let issuer_for_disc = issuer.clone();

    let idp_router = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get(move || {
                let iss = issuer_for_disc.clone();
                async move {
                    Json(serde_json::json!({
                        "issuer": iss,
                        "authorization_endpoint": format!("{iss}/api/oidc/authorization"),
                        "token_endpoint": format!("{iss}/api/oidc/token"),
                        "userinfo_endpoint": format!("{iss}/api/oidc/userinfo"),
                    }))
                }
            }),
        )
        .route(
            "/api/oidc/token",
            post(|headers: axum::http::HeaderMap, body: String| async move {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                assert!(
                    auth.starts_with("Basic "),
                    "expected client_secret_basic Authorization header, got '{auth}'"
                );
                assert!(body.contains("code_verifier="));
                assert!(body.contains("code=test-auth-code"));
                Json(serde_json::json!({ "access_token": "mock-authelia-access-token" }))
            }),
        )
        .route(
            "/api/oidc/userinfo",
            get(|headers: axum::http::HeaderMap| async move {
                let auth = headers.get(header::AUTHORIZATION).unwrap().to_str().unwrap();
                assert_eq!(auth, "Bearer mock-authelia-access-token");
                Json(serde_json::json!({
                    "sub": "authelia-user-1",
                    "preferred_username": "hazel",
                    "email": "hazel@klyro.local",
                    "groups": ["klyro-admins"]
                }))
            }),
        );
    tokio::spawn(async move {
        let _ = axum::serve(idp_listener, idp_router).await;
    });

    // 2. Initialize klyrod ControlService with enforced OIDC auth
    let base_dir = std::env::temp_dir().join("klyro_oidc_e2e_test");
    let _ = std::fs::remove_dir_all(&base_dir);
    let cfg = DaemonConfig {
        node_id: 1,
        data_dir: base_dir.clone(),
        grpc_listen: "127.0.0.1:0".parse().unwrap(),
        http_listen: None,
        insecure: true,
        bootstrap_self: true,
        demo_nodes: 0,
    };
    let (mut svc, _) = init_control_service(&cfg).await.unwrap();
    svc.auth = AuthState::new(
        b"test-cluster-session-key",
        Some(OidcConfig {
            issuer_url: issuer,
            internal_url: None,
            client_id: "klyro-ui".into(),
            client_secret: "secret".into(),
            redirect_uri: "http://127.0.0.1:8080/auth/callback".into(),
            scopes: vec!["openid".into(), "profile".into(), "email".into(), "groups".into()],
            group_mapping: GroupRoleMapping::default(),
            cookie_secure: false,
        }),
        true,
    );
    let raft = svc.raft.clone();
    let app = build_http_router(svc);

    // 3. Unauthenticated /v1/status must be rejected (401)
    let unauth = app
        .clone()
        .oneshot(HttpRequest::get("/v1/status").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 4. Begin login -> 302 redirect to Authelia with PKCE S256 & state
    let login = app
        .clone()
        .oneshot(HttpRequest::get("/auth/login").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::FOUND);
    let loc = login.headers().get(header::LOCATION).unwrap().to_str().unwrap();
    assert!(loc.contains("code_challenge_method=S256"));
    let state = loc
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();

    // 5. Complete callback -> receives signed HttpOnly klyro_session cookie
    let cb = app
        .clone()
        .oneshot(
            HttpRequest::get(format!("/auth/callback?code=test-auth-code&state={state}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cb.status(), StatusCode::FOUND);
    let set_cookie = cb
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

    // 6. Authenticated /v1/status with session cookie -> 200 OK as admin
    let authed = app
        .clone()
        .oneshot(
            HttpRequest::get("/v1/status")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(authed.status(), StatusCode::OK);
    let status_bytes = authed.into_body().collect().await.unwrap().to_bytes();
    let status_json: serde_json::Value = serde_json::from_slice(&status_bytes).unwrap();
    assert_eq!(status_json["caller"], "hazel");
    assert_eq!(status_json["role"], "admin");

    // 7. Create a viewer API token and verify RBAC blocks admin route (403)
    let tok_resp = app
        .clone()
        .oneshot(
            HttpRequest::post("/v1/tokens")
                .header(header::COOKIE, &cookie_pair)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"label":"dash","role":"viewer"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tok_resp.status(), StatusCode::OK);
    let tok_bytes = tok_resp.into_body().collect().await.unwrap().to_bytes();
    let tok_json: serde_json::Value = serde_json::from_slice(&tok_bytes).unwrap();
    let viewer_token = tok_json["token"].as_str().unwrap();

    let viewer_ok = app
        .clone()
        .oneshot(
            HttpRequest::get("/v1/workloads")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_ok.status(), StatusCode::OK);

    let viewer_denied = app
        .clone()
        .oneshot(
            HttpRequest::get("/v1/tokens")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(viewer_denied.status(), StatusCode::FORBIDDEN);

    raft.shutdown().await;
    let _ = std::fs::remove_dir_all(&base_dir);
}

#[tokio::test]
async fn host_networking_storage_join_token_and_pty_console_end_to_end() {
    use axum::body::Body;
    use axum::http::{Request as HttpRequest, StatusCode, header};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let base_dir = std::env::temp_dir().join(format!(
        "klyro-real-service-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let cfg = DaemonConfig {
        node_id: 1,
        data_dir: base_dir.clone(),
        grpc_listen: "127.0.0.1:0".parse().unwrap(),
        http_listen: None,
        insecure: true,
        bootstrap_self: true,
        demo_nodes: 0,
    };
    let (svc, _) = init_control_service(&cfg).await.unwrap();
    let raft = svc.raft.clone();
    let app = build_http_router(svc.clone());

    // 1. Real Linux host introspection
    let host_resp = app
        .clone()
        .oneshot(HttpRequest::get("/v1/host").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(host_resp.status(), StatusCode::OK);
    let host_json: serde_json::Value =
        serde_json::from_slice(&host_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert!(!host_json["hostname"].as_str().unwrap_or("").is_empty());
    assert!(host_json["cpu_cores"].as_u64().unwrap_or(0) >= 1);
    assert!(host_json["mem_total_bytes"].as_u64().unwrap_or(0) > 0);

    // 2. SDN Network create & list
    let net_create = app
        .clone()
        .oneshot(
            HttpRequest::post("/v1/networks")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":"sdn.lab","cidr":"10.89.0.0/24"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(net_create.status(), StatusCode::OK);

    let nets = app
        .clone()
        .oneshot(HttpRequest::get("/v1/networks").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let nets_json: serde_json::Value =
        serde_json::from_slice(&nets.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(
        nets_json["networks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "sdn.lab" && n["gateway"] == "10.89.0.1")
    );
    assert_eq!(nets_json["dnsmasq"]["domain"], "klyro");

    // 2b. Custom DNS record upsert -> visible in /v1/networks -> delete
    let dns_add = app
        .clone()
        .oneshot(
            HttpRequest::post("/v1/networks/dns/records")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"fqdn":"nas","ip":"192.168.1.50"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dns_add.status(), StatusCode::OK);
    let nets_after = app
        .clone()
        .oneshot(HttpRequest::get("/v1/networks").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let nets_after_json: serde_json::Value =
        serde_json::from_slice(&nets_after.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert!(
        nets_after_json["dns_records"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["fqdn"] == "nas.klyro" && r["ip"] == "192.168.1.50" && r["source"] == "custom")
    );
    let dns_del = app
        .clone()
        .oneshot(
            HttpRequest::delete("/v1/networks/dns/records/nas.klyro")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dns_del.status(), StatusCode::OK);

    // 2c. Published HTTPS Route upsert -> list -> toggle -> delete
    let route_add = app
        .clone()
        .oneshot(
            HttpRequest::post("/v1/routes")
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"hostname":"app.example.com","upstream_host":"10.88.0.2","upstream_port":8080,"protect_sso":true}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(route_add.status(), StatusCode::OK);
    let routes_list = app
        .clone()
        .oneshot(HttpRequest::get("/v1/routes").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let routes_json: serde_json::Value =
        serde_json::from_slice(&routes_list.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert!(
        routes_json["routes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["hostname"] == "app.example.com" && r["protect_sso"] == true)
    );
    let route_del = app
        .clone()
        .oneshot(
            HttpRequest::delete("/v1/routes/app.example.com")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(route_del.status(), StatusCode::OK);

    // 3. Storage pools & curated catalog
    let st_resp = app
        .clone()
        .oneshot(HttpRequest::get("/v1/storage").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(st_resp.status(), StatusCode::OK);
    let st_json: serde_json::Value =
        serde_json::from_slice(&st_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert!(!st_json["catalog"].as_array().unwrap().is_empty());

    // 4. Guided Join Token
    let jt_resp = app
        .clone()
        .oneshot(
            HttpRequest::post("/v1/cluster/join-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(jt_resp.status(), StatusCode::OK);
    let jt_json: serde_json::Value =
        serde_json::from_slice(&jt_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert!(jt_json["command"].as_str().unwrap().contains("cluster join"));

    // 5. Real POSIX PTY console session: execute a command and read output
    let sess = svc
        .console
        .create_session("host", None, 80, 24)
        .expect("spawn pty");
    let (_, mut rx) = svc.console.subscribe(&sess.id).expect("subscribe pty");
    svc.console
        .write_input(&sess.id, "echo KLYRO_PTY_OK\r")
        .expect("write pty");
    let mut collected = String::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline && !collected.contains("KLYRO_PTY_OK") {
        if let Ok(Ok(system::ConsoleEvent::Output { data })) =
            tokio::time::timeout(std::time::Duration::from_millis(300), rx.recv()).await
        {
            collected.push_str(&data);
        }
    }
    assert!(
        collected.contains("KLYRO_PTY_OK"),
        "expected PTY output to contain marker, got: {collected:?}"
    );
    assert!(svc.console.close(&sess.id));

    raft.shutdown().await;
    let _ = std::fs::remove_dir_all(&base_dir);
}

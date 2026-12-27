use axum::body::Body;
use axum::http::{Request as HttpRequest, StatusCode, header};
use http_body_util::BodyExt;
use klyro_daemon::{DaemonConfig, build_http_router, init_control_service};
use tower::ServiceExt;

async fn json_request(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let mut builder = HttpRequest::builder().method(method).uri(uri);
    let req = match body {
        Some(v) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            builder.body(Body::from(v.to_string())).unwrap()
        }
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

#[tokio::test]
async fn sealed_boot_http_lifecycle_end_to_end() {
    let base_dir = std::env::temp_dir().join(format!(
        "klyro_vault_sealed_boot_e2e_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base_dir);
    let cfg = DaemonConfig {
        node_id: 1,
        data_dir: base_dir.clone(),
        grpc_listen: "127.0.0.1:0".parse().unwrap(),
        insecure: true,
        bootstrap_self: true,
        demo_nodes: 0,
    };
    let (svc, _) = init_control_service(&cfg).await.unwrap();
    let app = build_http_router(svc.clone());

    // Starts unsealed on plaintext_file backend
    let (st, vs) = json_request(&app, "GET", "/v1/vault/status", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vs["sealed"], false);
    assert_eq!(vs["sealed_boot"], false);
    assert_eq!(vs["backend"], "plaintext_file");

    // Put a secret while unsealed
    let (st, _) = json_request(
        &app,
        "POST",
        "/v1/secrets",
        Some(serde_json::json!({ "path": "test/api_key", "value": "secret-123" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Enable Sealed Boot
    let (st, vs) = json_request(
        &app,
        "POST",
        "/v1/vault/sealed-boot/enable",
        Some(serde_json::json!({ "passphrase": "correct-horse-battery" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vs["sealed_boot"], true);
    assert_eq!(vs["sealed"], false);
    assert!(!base_dir.join("master.key").exists());
    assert!(base_dir.join("master.key.sealed").is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(base_dir.join("master.key.sealed"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Seal live
    let (st, vs) = json_request(&app, "POST", "/v1/vault/seal", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vs["sealed"], true);

    // /v1/status reflects vault_sealed and /v1/secrets rejects with 423 Locked
    let (st, status_json) = json_request(&app, "GET", "/v1/status", None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(status_json["vault_sealed"], true);
    assert_eq!(status_json["sealed_boot"], true);

    let (st, _) = json_request(
        &app,
        "POST",
        "/v1/secrets",
        Some(serde_json::json!({ "path": "test/blocked", "value": "nope" })),
    )
    .await;
    assert_eq!(st, StatusCode::LOCKED);

    // Wrong passphrase returns 401
    let (st, _) = json_request(
        &app,
        "POST",
        "/v1/vault/unseal",
        Some(serde_json::json!({ "passphrase": "wrong-passphrase" })),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    // Right passphrase unseals and allows reading existing secret
    let (st, vs) = json_request(
        &app,
        "POST",
        "/v1/vault/unseal",
        Some(serde_json::json!({ "passphrase": "correct-horse-battery" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vs["sealed"], false);

    let raft_state = svc.raft.state();
    let sealed_secret = raft_state.secrets.get("test/api_key").unwrap();
    assert_eq!(
        svc.vault.unseal("test/api_key", sealed_secret).unwrap(),
        b"secret-123"
    );

    // Disable Sealed Boot restores master.key and removes sealed bundle
    let (st, vs) = json_request(
        &app,
        "POST",
        "/v1/vault/sealed-boot/disable",
        Some(serde_json::json!({
            "passphrase": "correct-horse-battery",
            "prefer_systemd_creds": false
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(vs["sealed_boot"], false);
    assert_eq!(vs["backend"], "plaintext_file");
    assert!(!base_dir.join("master.key.sealed").exists());
    assert!(base_dir.join("master.key").is_file());

    let _ = std::fs::remove_dir_all(&base_dir);
}

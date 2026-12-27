use axum::body::Body;
use axum::http::{Request as HttpRequest, StatusCode, header};
use http_body_util::BodyExt;
use klyro_auth::{AuthState, Role};
use klyro_daemon::{DaemonConfig, build_http_router, init_control_service};
use tower::ServiceExt;

async fn read_json(resp: axum::response::Response) -> serde_json::Value {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn managed_databases_crud_vault_sealing_and_rbac() {
    let base_dir = std::env::temp_dir().join(format!("klyro_db_http_test_{}", std::process::id()));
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
    let auth = AuthState::new(b"db-test-master-key", None, true);
    let (viewer_tok, _) = auth.tokens.create("viewer-ci", Role::Viewer);
    let (op_tok, _) = auth.tokens.create("op-ci", Role::Operator);
    let (admin_tok, _) = auth.tokens.create("admin-ci", Role::Admin);
    let mut svc = svc;
    svc.auth = auth;
    let app = build_http_router(svc.clone());

    // 1. Catalog works for Viewer
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/v1/databases/catalog")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cat = read_json(resp).await;
    let presets = cat["presets"].as_array().unwrap();
    assert_eq!(presets.len(), 3);

    // 2. Viewer cannot create a database
    let create_body = serde_json::json!({
        "id": "orders-pg",
        "name": "Orders DB",
        "engine": "postgres",
        "version": "17-alpine",
        "tls_enabled": true
    })
    .to_string();
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/databases")
                .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(create_body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 3. Operator creates database -> 201, password sealed in Vault, redacted in view
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/v1/databases")
                .header(header::AUTHORIZATION, format!("Bearer {op_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(create_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created = read_json(resp).await;
    assert_eq!(created["database"]["id"], "orders-pg");
    assert_eq!(created["database"]["port"], 5432);
    assert!(created["database"]["connection_uri_redacted"]
        .as_str()
        .unwrap()
        .contains("••••••••"));
    assert!(svc.raft.state().secrets.contains_key("databases/orders-pg/password"));

    // 4. Operator cannot reveal credentials (Admin only)
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/v1/databases/orders-pg/credentials")
                .header(header::AUTHORIZATION, format!("Bearer {op_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    // 5. Admin reveals credentials
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/v1/databases/orders-pg/credentials")
                .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let creds = read_json(resp).await;
    let pw = creds["password"].as_str().unwrap().to_string();
    assert_eq!(pw.len(), 24);
    assert!(creds["uri"].as_str().unwrap().contains(&pw));
    assert!(creds["uri"].as_str().unwrap().contains("sslmode=require"));

    // Ensure plaintext password never appears in registry.json
    let reg_raw = std::fs::read_to_string(base_dir.join("databases/registry.json")).unwrap();
    assert!(!reg_raw.contains(&pw));

    // 6. Operator updates display name
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("PUT")
                .uri("/v1/databases/orders-pg")
                .header(header::AUTHORIZATION, format!("Bearer {op_tok}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":"Orders Primary"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let updated = read_json(resp).await;
    assert_eq!(updated["name"], "Orders Primary");

    // 7. Operator deletes database and removes Vault secret
    let resp = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("DELETE")
                .uri("/v1/databases/orders-pg?purge=true")
                .header(header::AUTHORIZATION, format!("Bearer {op_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(!svc.raft.state().secrets.contains_key("databases/orders-pg/password"));

    let _ = std::fs::remove_dir_all(&base_dir);
}

use super::*;

#[test]
fn session_hmac_roundtrip_and_tamper_rejection() {
    let signer = SessionSigner::from_master_key_bytes(b"cluster-master-key-32bytes-test!");
    let user = AuthenticatedUser {
        sub: "u-1".into(),
        username: "hazel".into(),
        email: "hazel@klyro.local".into(),
        role: Role::Admin,
        groups: vec!["klyro-admins".into()],
        auth_method: "native".into(),
    };
    let token = signer.issue(&user, 3600).unwrap();
    assert_eq!(signer.verify(&token).unwrap(), user);

    let tampered = format!("{token}x");
    assert!(signer.verify(&tampered).is_err());

    let other_signer = SessionSigner::from_master_key_bytes(b"different-key");
    assert!(other_signer.verify(&token).is_err());
}

#[test]
fn api_tokens_and_rbac_enforcement() {
    let auth = AuthState::new(b"master-key", None, true);
    let (viewer_tok, rec) = auth.tokens.create("monitoring", Role::Viewer);
    let (admin_tok, _) = auth.tokens.create("automation", Role::Admin);

    let mut viewer_headers = HeaderMap::new();
    viewer_headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {viewer_tok}")).unwrap(),
    );
    assert!(auth.authorize(&viewer_headers, Role::Viewer).is_ok());
    assert!(auth.authorize(&viewer_headers, Role::Operator).is_err());

    let mut admin_headers = HeaderMap::new();
    admin_headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {admin_tok}")).unwrap(),
    );
    assert!(auth.authorize(&admin_headers, Role::Admin).is_ok());

    assert!(auth.tokens.revoke(&rec.id));
    assert!(auth.authorize(&viewer_headers, Role::Viewer).is_err());
}

#[test]
fn api_token_store_persists_across_reopen_with_0600_mode() {
    let dir = std::env::temp_dir().join(format!(
        "klyro_token_persist_{}_{}",
        std::process::id(),
        session::random_hex_secret(4)
    ));
    let _ = std::fs::remove_dir_all(&dir);

    let store = ApiTokenStore::open(&dir);
    let (tok_keep, rec_keep) = store.create("ci-deploy", Role::Operator);
    let (tok_revoke, rec_revoke) = store.create("temp-script", Role::Viewer);

    let public_json = serde_json::to_string(&rec_keep).unwrap();
    assert!(!public_json.contains("secret_sha256"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(dir.join("auth").join("api_tokens.json")).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }

    assert!(store.revoke(&rec_revoke.id));
    drop(store);

    let reopened = ApiTokenStore::open(&dir);
    assert_eq!(reopened.list().len(), 1);
    let user = reopened
        .verify_bearer(&tok_keep)
        .expect("persisted token must verify");
    assert_eq!(user.role, Role::Operator);
    assert_eq!(user.username, "token:ci-deploy");
    assert!(reopened.verify_bearer(&tok_revoke).is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn renders_native_caddyfile_without_external_sso_proxy() {
    let caddy_local = render_caddyfile("klyro");
    assert!(caddy_local.contains("klyro.local {"));
    assert!(caddy_local.contains("tls internal"));
    assert!(caddy_local.contains("reverse_proxy 127.0.0.1:8080"));
    assert!(caddy_local.contains(":80 {"));
    assert!(caddy_local.contains("import /etc/caddy/conf.d/*.caddy"));
    assert!(!caddy_local.contains("9091"));

    let caddy_pub = render_caddyfile("klyro.example.com");
    assert!(caddy_pub.contains("klyro.example.com {"));
    assert!(!caddy_pub.contains("tls internal"));
    assert_eq!(session_cookie_domain("klyro.example.com"), "example.com");
}

#[tokio::test]
async fn verify_endpoint_supports_forward_auth_headers_and_redirects() {
    let auth = AuthState::new(b"verify-master-key", None, true);
    let (tok, _) = auth.tokens.create("proxy-check", Role::Operator);

    // Unauthenticated API request -> 401
    let resp = handle_verify(State(auth.clone()), HeaderMap::new()).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    // Unauthenticated browser HTML request -> 302 redirect to /
    let mut html_headers = HeaderMap::new();
    html_headers.insert(axum::http::header::ACCEPT, HeaderValue::from_static("text/html"));
    let resp = handle_verify(State(auth.clone()), html_headers).await;
    assert_eq!(resp.status(), StatusCode::FOUND);
    assert_eq!(resp.headers().get(LOCATION).unwrap(), "/");

    // Authenticated request -> 200 with Remote-* headers
    let mut auth_headers = HeaderMap::new();
    auth_headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {tok}")).unwrap(),
    );
    let resp = handle_verify(State(auth), auth_headers).await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers().get("Remote-User").unwrap(), "token:proxy-check");
    assert_eq!(resp.headers().get("Remote-Groups").unwrap(), "role:operator");
    assert!(resp.headers().get("Remote-Email").is_some());
}

#[test]
fn oidc_client_rewrites_issuer_urls_to_internal_loopback() {
    let client = OidcClient::new(OidcConfig {
        issuer_url: "https://klyro.example.com/oidc".into(),
        internal_url: Some("http://127.0.0.1:9091/oidc".into()),
        client_id: "klyro-ui".into(),
        client_secret: "secret".into(),
        redirect_uri: "https://klyro.example.com/auth/callback".into(),
        scopes: vec!["openid".into()],
        group_mapping: GroupRoleMapping::default(),
        cookie_secure: true,
    });
    let (target, fwd) = client
        .resolve_backend_target("https://klyro.example.com/oidc/api/oidc/token");
    assert_eq!(target, "http://127.0.0.1:9091/oidc/api/oidc/token");
    assert_eq!(fwd, Some(("klyro.example.com".into(), "https".into())));

    let (other, other_fwd) =
        client.resolve_backend_target("https://other.example.com/oidc/api/oidc/token");
    assert_eq!(other, "https://other.example.com/oidc/api/oidc/token");
    assert_eq!(other_fwd, None);

    let (prefix_clash, clash_fwd) =
        client.resolve_backend_target("https://klyro.example.com/oidc2/token");
    assert_eq!(prefix_clash, "https://klyro.example.com/oidc2/token");
    assert_eq!(clash_fwd, None);
}

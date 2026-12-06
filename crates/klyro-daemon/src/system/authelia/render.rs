use super::config::{AutheliaManagedConfig, ExtractedSecrets, NOTIFICATION_TXT_PATH};
use super::lldap::{LLDAP_LDAP_URL, LldapStoredState};
use klyro_auth::{normalize_appliance_domain, session_cookie_domain};

pub fn yaml_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Renders a complete, Authelia v4.39-valid `configuration.yml` combining existing secrets +
/// managed policy, access rules, SMTP/filesystem notifier, built-in `klyro-ui` OIDC client,
/// and all user-registered custom OIDC clients.
pub fn render_managed_configuration(
    cfg: &AutheliaManagedConfig,
    secrets: &ExtractedSecrets,
    rsa_pem: &str,
    lldap: Option<&LldapStoredState>,
) -> Result<String, String> {
    let domain = if cfg.domain.trim().is_empty() {
        secrets
            .domain
            .clone()
            .ok_or_else(|| "Authelia is not bootstrapped yet — run initial HTTPS + SSO setup first".to_string())?
    } else {
        normalize_appliance_domain(&cfg.domain)
    };
    let klyro_url = secrets
        .klyro_url
        .clone()
        .unwrap_or_else(|| format!("https://{domain}"));
    let authelia_url = secrets
        .authelia_url
        .clone()
        .unwrap_or_else(|| format!("https://{domain}/authelia"));
    let cookie_domain = session_cookie_domain(&domain);
    let jwt_secret = secrets
        .jwt_secret
        .as_deref()
        .ok_or_else(|| "existing Authelia jwt_secret missing — bootstrap SSO first".to_string())?;
    let session_secret = secrets
        .session_secret
        .as_deref()
        .ok_or_else(|| "existing Authelia session secret missing".to_string())?;
    let storage_key = secrets
        .storage_key
        .as_deref()
        .ok_or_else(|| "existing Authelia storage encryption_key missing".to_string())?;
    let oidc_hmac = secrets
        .oidc_hmac
        .as_deref()
        .ok_or_else(|| "existing Authelia OIDC hmac_secret missing".to_string())?;
    let klyro_digest = secrets
        .klyro_client_digest
        .as_deref()
        .ok_or_else(|| "existing klyro-ui OIDC client secret digest missing".to_string())?;

    let default_policy = if cfg.default_policy == "two_factor" {
        "two_factor"
    } else {
        "one_factor"
    };

    let mut rules_yaml = String::new();
    if !cfg.access_rules.is_empty() {
        rules_yaml.push_str("  rules:\n");
        for r in &cfg.access_rules {
            let pol = match r.policy.as_str() {
                "bypass" | "one_factor" | "two_factor" | "deny" => r.policy.as_str(),
                _ => "one_factor",
            };
            rules_yaml.push_str(&format!(
                "    - domain: {}\n      policy: {}\n",
                yaml_single_quote(r.domain.trim()),
                yaml_single_quote(pol),
            ));
            if !r.subject.trim().is_empty() {
                rules_yaml.push_str(&format!(
                    "      subject: {}\n",
                    yaml_single_quote(r.subject.trim())
                ));
            }
        }
    }

    let notifier_yaml = if cfg.notifier.mode == "smtp" && !cfg.notifier.address.trim().is_empty() {
        let sender = if cfg.notifier.sender.trim().is_empty() {
            format!("Klyro SSO <noreply@{cookie_domain}>")
        } else {
            cfg.notifier.sender.trim().to_string()
        };
        let mut s = format!(
            "notifier:\n  smtp:\n    address: {}\n    sender: {}\n",
            yaml_single_quote(cfg.notifier.address.trim()),
            yaml_single_quote(&sender),
        );
        if !cfg.notifier.username.trim().is_empty() {
            s.push_str(&format!(
                "    username: {}\n",
                yaml_single_quote(cfg.notifier.username.trim())
            ));
        }
        if !cfg.notifier.password.is_empty() {
            s.push_str(&format!(
                "    password: {}\n",
                yaml_single_quote(&cfg.notifier.password)
            ));
        }
        s
    } else {
        format!(
            "notifier:\n  filesystem:\n    filename: '{}'\n",
            NOTIFICATION_TXT_PATH
        )
    };

    let indented_pem = rsa_pem
        .trim()
        .lines()
        .map(|l| format!("          {l}"))
        .collect::<Vec<_>>()
        .join("\n");

    let primary_cid = secrets
        .klyro_client_id
        .as_deref()
        .unwrap_or("klyro-ui");
    let redirect = format!("{}/auth/callback", klyro_url.trim_end_matches('/'));
    let mut clients_yaml = format!(
        "      - client_id: '{}'\n\
         \x20       client_name: 'Klyro Control Plane'\n\
         \x20       client_secret: {}\n\
         \x20       public: false\n\
         \x20       authorization_policy: '{}'\n\
         \x20       require_pkce: true\n\
         \x20       pkce_challenge_method: 'S256'\n\
         \x20       redirect_uris:\n\
         \x20         - '{}'\n\
         \x20       scopes:\n\
         \x20         - 'openid'\n\
         \x20         - 'profile'\n\
         \x20         - 'email'\n\
         \x20         - 'groups'\n\
         \x20       userinfo_signed_response_alg: 'none'\n\
         \x20       token_endpoint_auth_method: 'client_secret_basic'\n",
        primary_cid,
        yaml_single_quote(klyro_digest),
        default_policy,
        redirect,
    );

    for c in &cfg.oidc_clients {
        if c.client_id == "klyro-ui" || c.client_id == "nexus-ui" {
            continue;
        }
        let pol = if c.authorization_policy == "two_factor" {
            "two_factor"
        } else {
            "one_factor"
        };
        clients_yaml.push_str(&format!(
            "      - client_id: {}\n        client_name: {}\n",
            yaml_single_quote(&c.client_id),
            yaml_single_quote(&c.client_name),
        ));
        if c.public {
            clients_yaml.push_str("        public: true\n");
        } else {
            clients_yaml.push_str(&format!(
                "        public: false\n        client_secret: {}\n",
                yaml_single_quote(&c.client_secret_digest)
            ));
        }
        clients_yaml.push_str(&format!(
            "        authorization_policy: '{pol}'\n        require_pkce: {}\n",
            c.require_pkce
        ));
        if c.require_pkce {
            clients_yaml.push_str("        pkce_challenge_method: 'S256'\n");
        }
        clients_yaml.push_str("        redirect_uris:\n");
        for uri in &c.redirect_uris {
            clients_yaml.push_str(&format!("          - {}\n", yaml_single_quote(uri.trim())));
        }
        clients_yaml.push_str("        scopes:\n");
        for sc in &c.scopes {
            clients_yaml.push_str(&format!("          - {}\n", yaml_single_quote(sc.trim())));
        }
        clients_yaml.push_str("        userinfo_signed_response_alg: 'none'\n");
        if !c.public {
            clients_yaml.push_str("        token_endpoint_auth_method: 'client_secret_basic'\n");
        }
    }

    let auth_backend_yaml = if let Some(ld) = lldap {
        format!(
            "authentication_backend:\n  ldap:\n    implementation: 'lldap'\n    address: '{LLDAP_LDAP_URL}'\n    base_dn: {}\n    user: {}\n    password: {}\n    timeout: '5s'\n",
            yaml_single_quote(&ld.base_dn),
            yaml_single_quote(&format!("uid={},ou=people,{}", ld.bind_username, ld.base_dn)),
            yaml_single_quote(&ld.bind_password),
        )
    } else {
        "authentication_backend:\n  file:\n    path: '/etc/authelia/users_database.yml'\n    watch: true\n    password:\n      algorithm: argon2\n".to_string()
    };

    Ok(format!(
        "---\n\
theme: auto\n\n\
server:\n  address: 'tcp://127.0.0.1:9091/authelia'\n\n\
log:\n  level: info\n\n\
totp:\n  issuer: {}\n\n\
webauthn:\n  display_name: {}\n\n\
identity_validation:\n  reset_password:\n    jwt_secret: {}\n\n\
{auth_backend_yaml}\n\
access_control:\n  default_policy: {default_policy}\n{rules_yaml}\n\
session:\n  secret: {}\n  cookies:\n    - domain: '{cookie_domain}'\n      authelia_url: '{}'\n      default_redirection_url: '{}'\n\n\
regulation:\n  max_retries: {}\n  find_time: {}\n  ban_time: {}\n\n\
storage:\n  encryption_key: {}\n  local:\n    path: '/var/lib/authelia/db.sqlite3'\n\n\
{notifier_yaml}\n\
identity_providers:\n  oidc:\n    hmac_secret: {}\n    jwks:\n      - key_id: 'klyro-default'\n        algorithm: 'RS256'\n        use: 'sig'\n        key: |\n{indented_pem}\n    clients:\n{clients_yaml}",
        yaml_single_quote(&cfg.totp_issuer),
        yaml_single_quote(&cfg.webauthn_display_name),
        yaml_single_quote(jwt_secret),
        yaml_single_quote(session_secret),
        authelia_url.trim_end_matches('/'),
        klyro_url.trim_end_matches('/'),
        cfg.regulation.max_retries.max(1),
        yaml_single_quote(&cfg.regulation.find_time),
        yaml_single_quote(&cfg.regulation.ban_time),
        yaml_single_quote(storage_key),
        yaml_single_quote(oidc_hmac),
    ))
}

#[cfg(test)]
mod tests {
    use super::render_managed_configuration;
    use crate::system::authelia::config::{
        AutheliaAccessRule, AutheliaManagedConfig, AutheliaOidcClient, default_scopes,
        extract_existing_secrets,
    };
    use crate::system::authelia::lldap::LldapStoredState;

    #[test]
    fn extracts_existing_secrets_and_renders_managed_config_with_custom_oidc() {
        let existing = "---\nidentity_validation:\n  reset_password:\n    jwt_secret: 'jwt12345678901234567890'\nsession:\n  secret: 'sess12345678901234567890'\n  cookies:\n    - domain: 'example.com'\n      authelia_url: 'https://klyro.example.com/authelia'\n      default_redirection_url: 'https://klyro.example.com'\nstorage:\n  encryption_key: 'stor12345678901234567890'\nidentity_providers:\n  oidc:\n    hmac_secret: 'hmac12345678901234567890'\n    clients:\n      - client_id: 'klyro-ui'\n        client_secret: '$pbkdf2-sha512$digest'\n";
        let sec = extract_existing_secrets(existing);
        assert_eq!(sec.domain.as_deref(), Some("klyro.example.com"));
        assert_eq!(sec.storage_key.as_deref(), Some("stor12345678901234567890"));
        assert_eq!(sec.klyro_client_digest.as_deref(), Some("$pbkdf2-sha512$digest"));

        let mut cfg = AutheliaManagedConfig {
            domain: "klyro.example.com".into(),
            default_policy: "two_factor".into(),
            ..Default::default()
        };
        cfg.access_rules.push(AutheliaAccessRule {
            domain: "public.example.com".into(),
            policy: "bypass".into(),
            subject: String::new(),
        });
        cfg.oidc_clients.push(AutheliaOidcClient {
            client_id: "grafana".into(),
            client_name: "Grafana".into(),
            client_secret_digest: "$pbkdf2$graf".into(),
            public: false,
            authorization_policy: "one_factor".into(),
            require_pkce: true,
            redirect_uris: vec!["https://grafana.example.com/login/generic_oauth".into()],
            scopes: default_scopes(),
        });

        let lldap = LldapStoredState {
            base_dn: "dc=klyro,dc=example,dc=com".into(),
            admin_username: "admin".into(),
            admin_password: "secret".into(),
            bind_username: "authelia_bind".into(),
            bind_password: "bindpass".into(),
        };
        let rendered = render_managed_configuration(
            &cfg,
            &sec,
            "-----BEGIN RSA-----\nabc\n-----END RSA-----",
            Some(&lldap),
        )
        .unwrap();
        assert!(rendered.contains("implementation: 'lldap'"));
        assert!(rendered.contains("uid=authelia_bind,ou=people,dc=klyro,dc=example,dc=com"));
        assert!(rendered.contains("default_policy: two_factor"));
        assert!(rendered.contains("client_id: 'klyro-ui'"));
        assert!(rendered.contains("client_id: 'grafana'"));
        assert!(rendered.contains("domain: 'public.example.com'"));
        assert!(rendered.contains("encryption_key: 'stor12345678901234567890'"));
    }
}

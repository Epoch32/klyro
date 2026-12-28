pub const CADDY_LOCAL_CA_PATH: &str =
    "/var/lib/caddy/.local/share/caddy/pki/authorities/local/root.crt";

/// Returns true for local/LAN hostnames that should use an internal CA
/// rather than public Let's Encrypt ACME.
pub fn is_local_domain(domain: &str) -> bool {
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    !d.contains('.')
        || d.ends_with(".local")
        || d.ends_with(".lan")
        || d.ends_with(".home.arpa")
        || d.ends_with(".internal")
        || d.ends_with(".localhost")
}

/// Normalizes a user-entered node hostname (e.g. `klyro`) into an HTTPS-ready domain (`klyro.local`),
/// while preserving any full domain the user explicitly entered (e.g. `klyro.example.com`).
pub fn normalize_appliance_domain(hostname_or_domain: &str) -> String {
    let trimmed = hostname_or_domain.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        return "klyro.local".into();
    }
    if trimmed.contains('.') {
        trimmed.to_ascii_lowercase()
    } else {
        format!("{}.local", trimmed.to_ascii_lowercase())
    }
}

/// Computes the shared cookie domain for sibling subdomains (e.g. `app.example.com`
/// alongside `klyro.example.com`).
pub fn session_cookie_domain(domain: &str) -> String {
    let clean = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if is_local_domain(&clean) {
        return clean;
    }
    let parts: Vec<&str> = clean.split('.').collect();
    if parts.len() >= 3 {
        parts[1..].join(".")
    } else {
        clean
    }
}

/// Renders `/etc/caddy/Caddyfile` terminating HTTPS for the appliance hostname and
/// reverse-proxying `/` to `klyrod` (`127.0.0.1:8080`) with native auth.
pub fn render_caddyfile(domain: &str) -> String {
    let domain = normalize_appliance_domain(domain);
    let tls_directive = if is_local_domain(&domain) {
        "    tls internal\n\n"
    } else {
        ""
    };
    format!(
        r#"# Managed by Klyro
{domain} {{
{tls}    encode zstd gzip

    header {{
        Strict-Transport-Security "max-age=31536000; includeSubDomains"
        X-Content-Type-Options "nosniff"
        X-Frame-Options "SAMEORIGIN"
        Referrer-Policy "strict-origin-when-cross-origin"
    }}

    reverse_proxy 127.0.0.1:8080 {{
        flush_interval -1
    }}
}}

:80 {{
    encode zstd gzip
    reverse_proxy 127.0.0.1:8080 {{
        flush_interval -1
    }}
}}

import /etc/caddy/conf.d/*.caddy
"#,
        domain = domain,
        tls = tls_directive,
    )
}

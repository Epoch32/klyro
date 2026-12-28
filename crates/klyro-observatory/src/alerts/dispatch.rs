//! Outbound notification payload formatting and HTTP delivery for Discord,
//! ntfy, Gotify, Telegram, Slack, and generic webhooks.

use super::{AlertSeverity, ChannelKind, ChannelSecret};
use std::sync::OnceLock;
use std::time::Duration;

static ALERT_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

#[derive(Debug, Clone)]
pub(crate) struct OutboundRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct AlertMessage<'a> {
    pub hostname: &'a str,
    pub severity: AlertSeverity,
    pub category: &'a str,
    pub title: &'a str,
    pub message: &'a str,
    pub ts_ms: u64,
}

/// Builds the HTTP request (URL, headers, and payload) for a notification channel.
pub(crate) fn build_outbound_request(
    kind: ChannelKind,
    secret: &ChannelSecret,
    msg: AlertMessage<'_>,
) -> Result<OutboundRequest, String> {
    let AlertMessage {
        hostname,
        severity,
        category,
        title,
        message,
        ts_ms,
    } = msg;
    let sev_label = severity.label();
    let full_title = format!("[Klyro · {hostname}] {title}");

    match kind {
        ChannelKind::Discord => {
            validate_http_url(&secret.url, "Discord webhook URL")?;
            let color: u32 = match severity {
                AlertSeverity::Critical => 0xE65C73,
                AlertSeverity::Warning => 0xE8B46E,
                AlertSeverity::Info => 0x9ED1B2,
            };
            let payload = serde_json::json!({
                "username": "Klyro Alerts",
                "embeds": [{
                    "title": full_title,
                    "description": message,
                    "color": color,
                    "fields": [
                        { "name": "Severity", "value": sev_label, "inline": true },
                        { "name": "Category", "value": category, "inline": true },
                        { "name": "Host", "value": hostname, "inline": true }
                    ]
                }]
            });
            Ok(OutboundRequest {
                url: secret.url.clone(),
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: payload.to_string(),
            })
        }
        ChannelKind::Slack => {
            validate_http_url(&secret.url, "Slack webhook URL")?;
            let color = match severity {
                AlertSeverity::Critical => "#e65c73",
                AlertSeverity::Warning => "#e8b46e",
                AlertSeverity::Info => "#9ed1b2",
            };
            let payload = serde_json::json!({
                "text": format!("[{sev_label}] {full_title}"),
                "attachments": [{
                    "color": color,
                    "title": full_title,
                    "text": message,
                    "footer": format!("klyro · {hostname} · {category}")
                }]
            });
            Ok(OutboundRequest {
                url: secret.url.clone(),
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: payload.to_string(),
            })
        }
        ChannelKind::Ntfy => {
            validate_http_url(&secret.url, "ntfy topic URL")?;
            let (priority, tags) = match severity {
                AlertSeverity::Critical => ("5", "rotating_light,klyro"),
                AlertSeverity::Warning => ("4", "warning,klyro"),
                AlertSeverity::Info => ("3", "white_check_mark,klyro"),
            };
            let mut headers = vec![
                ("Title".into(), sanitize_header_value(&full_title)),
                ("Priority".into(), priority.into()),
                ("Tags".into(), tags.into()),
            ];
            if !secret.token.trim().is_empty() {
                headers.push((
                    "Authorization".into(),
                    format!("Bearer {}", sanitize_header_value(secret.token.trim())),
                ));
            }
            Ok(OutboundRequest {
                url: secret.url.clone(),
                headers,
                body: format!("{message}\n({category} on {hostname})"),
            })
        }
        ChannelKind::Gotify => {
            validate_http_url(&secret.url, "Gotify server URL")?;
            if secret.token.trim().is_empty() {
                return Err("Gotify app token is required".into());
            }
            let priority: u8 = match severity {
                AlertSeverity::Critical => 9,
                AlertSeverity::Warning => 6,
                AlertSeverity::Info => 3,
            };
            let base = secret.url.trim_end_matches('/');
            let url = if base.ends_with("/message") {
                base.to_string()
            } else {
                format!("{base}/message")
            };
            let payload = serde_json::json!({
                "title": full_title,
                "message": format!("{message}\n[{sev_label} · {category} · {hostname}]"),
                "priority": priority
            });
            Ok(OutboundRequest {
                url,
                headers: vec![
                    ("Content-Type".into(), "application/json".into()),
                    ("X-Gotify-Key".into(), sanitize_header_value(secret.token.trim())),
                ],
                body: payload.to_string(),
            })
        }
        ChannelKind::Telegram => {
            let token = secret.token.trim();
            let chat_id = secret.chat_id.trim();
            if token.is_empty() || chat_id.is_empty() {
                return Err("Telegram bot token and chat ID are required".into());
            }
            let icon = match severity {
                AlertSeverity::Critical => "🚨",
                AlertSeverity::Warning => "⚠️",
                AlertSeverity::Info => "ℹ️",
            };
            let payload = serde_json::json!({
                "chat_id": chat_id,
                "text": format!("{icon} {full_title}\n\n{message}\n\nSeverity: {sev_label} · Category: {category}")
            });
            Ok(OutboundRequest {
                url: format!("https://api.telegram.org/bot{token}/sendMessage"),
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: payload.to_string(),
            })
        }
        ChannelKind::Webhook => {
            validate_http_url(&secret.url, "Webhook URL")?;
            let payload = serde_json::json!({
                "source": "klyro",
                "hostname": hostname,
                "severity": sev_label.to_ascii_lowercase(),
                "category": category,
                "title": title,
                "message": message,
                "timestamp_ms": ts_ms
            });
            let mut headers = vec![("Content-Type".into(), "application/json".into())];
            if !secret.token.trim().is_empty() {
                headers.push((
                    "Authorization".into(),
                    format!("Bearer {}", sanitize_header_value(secret.token.trim())),
                ));
            }
            Ok(OutboundRequest {
                url: secret.url.clone(),
                headers,
                body: payload.to_string(),
            })
        }
    }
}

pub(crate) fn validate_http_url(raw: &str, label: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err(format!("{label} must start with https:// or http://"));
    }
    if trimmed.contains('\n') || trimmed.contains('\r') || trimmed.contains(' ') {
        return Err(format!("{label} contains invalid whitespace"));
    }
    Ok(())
}

fn sanitize_header_value(v: &str) -> String {
    v.chars()
        .filter(|c| !matches!(c, '\r' | '\n' | '\0'))
        .collect()
}

/// Sends an outbound notification over HTTP/HTTPS via a shared `reqwest::Client`.
pub(crate) async fn send_outbound(req: &OutboundRequest) -> Result<(), String> {
    let client = ALERT_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(12))
            .build()
            .expect("alerts reqwest client init")
    });
    let mut builder = client.post(&req.url).body(req.body.clone());
    for (k, v) in &req.headers {
        builder = builder.header(k.as_str(), v.as_str());
    }
    let resp = builder
        .send()
        .await
        .map_err(|e| format!("HTTP delivery failed: {e}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let msg = body.trim();
        return Err(if msg.is_empty() {
            format!("HTTP delivery failed ({status})")
        } else {
            format!("HTTP delivery failed ({status}): {msg}")
        });
    }
    Ok(())
}

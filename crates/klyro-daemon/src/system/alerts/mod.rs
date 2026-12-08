//! Unified Alerting & Notification Hub with Vault-sealed channel credentials,
//! per-key cooldown deduplication, quiet hours, and recent alert history.

pub mod dispatch;
pub mod evaluator;
mod types;

pub use types::{
    AlertEvent, AlertRulesConfig, AlertSeverity, AlertsOverview, ChannelKind, NotificationChannel,
    NotificationChannelView, UpsertChannelRequest,
};

use crate::system::host::read_hostname;
use crate::system::now_unix_ms;
use klyro_vault::{SealedSecret, Vault};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use types::AlertsPersisted;
pub(crate) use types::ChannelSecret;

const MAX_HISTORY_EVENTS: usize = 200;

#[derive(Clone)]
pub struct AlertManager {
    file_path: PathBuf,
    vault: Arc<Vault>,
    state: Arc<RwLock<AlertsPersisted>>,
    dedup_last_ms: Arc<RwLock<HashMap<String, u64>>>,
}

impl AlertManager {
    pub fn open(data_dir: &std::path::Path, vault: Arc<Vault>) -> Self {
        let file_path = data_dir.join("alerts.json");
        let persisted: AlertsPersisted = klyro_core::util::load_json_or_default(&file_path);
        Self {
            file_path,
            vault,
            state: Arc::new(RwLock::new(persisted)),
            dedup_last_ms: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn persist_locked(&self, st: &AlertsPersisted) -> Result<(), String> {
        klyro_core::util::save_json_atomic(&self.file_path, st, Some(0o600))
    }

    pub fn overview(&self) -> AlertsOverview {
        let st = self.state.read().expect("alerts read");
        let channels = st
            .channels
            .iter()
            .map(channel_to_view)
            .collect();
        let history = st.history.iter().cloned().collect();
        AlertsOverview {
            rules: st.rules.clone(),
            channels,
            history,
        }
    }

    pub fn rules(&self) -> AlertRulesConfig {
        self.state.read().expect("alerts read").rules.clone()
    }

    pub fn update_rules(&self, mut rules: AlertRulesConfig) -> Result<AlertRulesConfig, String> {
        rules.cooldown_minutes = rules.cooldown_minutes.clamp(1, 1440);
        rules.quiet_start_hour %= 24;
        rules.quiet_end_hour %= 24;
        rules.temp_warn_c = rules.temp_warn_c.clamp(45.0, 115.0);
        rules.disk_usage_warn_pct = rules.disk_usage_warn_pct.clamp(50.0, 99.0);
        let mut st = self.state.write().expect("alerts write");
        st.rules = rules.clone();
        self.persist_locked(&st)?;
        Ok(rules)
    }

    pub fn upsert_channel(&self, req: UpsertChannelRequest) -> Result<NotificationChannelView, String> {
        let id = validate_channel_id(&req.id)?;
        let name = if req.name.trim().is_empty() {
            id.clone()
        } else {
            req.name.trim().to_string()
        };

        let mut st = self.state.write().expect("alerts write");
        let existing = st.channels.iter().find(|c| c.id == id).cloned();

        let has_new_secret = !req.url.trim().is_empty()
            || !req.token.trim().is_empty()
            || !req.chat_id.trim().is_empty();

        let (secret_sealed, target_hint) = if has_new_secret {
            let mut merged = existing
                .as_ref()
                .and_then(|c| c.secret_sealed.as_ref())
                .and_then(|s| unseal_secret(&self.vault, &id, s).ok())
                .unwrap_or_default();
            if !req.url.trim().is_empty() {
                merged.url = req.url.trim().to_string();
            }
            if !req.token.trim().is_empty() {
                merged.token = req.token.trim().to_string();
            }
            if !req.chat_id.trim().is_empty() {
                merged.chat_id = req.chat_id.trim().to_string();
            }
            validate_channel_secret(req.kind, &merged)?;
            let hint = build_target_hint(req.kind, &merged);
            let raw = serde_json::to_vec(&merged).map_err(|e| e.to_string())?;
            let sealed = self
                .vault
                .seal(&secret_vault_path(&id), &raw)
                .map_err(|e| format!("vault seal failed: {e}"))?;
            (Some(sealed), hint)
        } else if let Some(prev) = &existing {
            (prev.secret_sealed.clone(), prev.target_hint.clone())
        } else {
            return Err("channel destination URL or credentials are required".into());
        };

        let channel = NotificationChannel {
            id: id.clone(),
            name,
            kind: req.kind,
            target_hint,
            min_severity: req.min_severity,
            enabled: req.enabled,
            secret_sealed,
            last_sent_ms: existing.as_ref().and_then(|c| c.last_sent_ms),
            last_ok: existing.as_ref().and_then(|c| c.last_ok),
            last_error: existing.as_ref().and_then(|c| c.last_error.clone()),
        };
        let view = channel_to_view(&channel);
        if let Some(pos) = st.channels.iter().position(|c| c.id == id) {
            st.channels[pos] = channel;
        } else {
            st.channels.push(channel);
        }
        self.persist_locked(&st)?;
        Ok(view)
    }

    pub fn delete_channel(&self, id: &str) -> Result<String, String> {
        let valid = validate_channel_id(id)?;
        let mut st = self.state.write().expect("alerts write");
        let before = st.channels.len();
        st.channels.retain(|c| c.id != valid);
        if st.channels.len() == before {
            return Err(format!("notification channel '{valid}' not found"));
        }
        self.persist_locked(&st)?;
        Ok(format!("Deleted notification channel '{valid}'"))
    }

    pub fn clear_history(&self) -> Result<(), String> {
        let mut st = self.state.write().expect("alerts write");
        st.history.clear();
        self.persist_locked(&st)
    }

    /// Sends a test notification to a single configured channel, bypassing cooldown and quiet hours.
    pub async fn send_test(&self, channel_id: &str) -> Result<String, String> {
        let valid = validate_channel_id(channel_id)?;
        let channel = {
            let st = self.state.read().expect("alerts read");
            st.channels
                .iter()
                .find(|c| c.id == valid)
                .cloned()
                .ok_or_else(|| format!("notification channel '{valid}' not found"))?
        };
        let sealed = channel
            .secret_sealed
            .as_ref()
            .ok_or_else(|| "channel has no saved credentials".to_string())?;
        let secret = unseal_secret(&self.vault, &channel.id, sealed)?;
        let hostname = read_hostname();
        let ts_ms = now_unix_ms();
        let req = dispatch::build_outbound_request(
            channel.kind,
            &secret,
            dispatch::AlertMessage {
                hostname: &hostname,
                severity: AlertSeverity::Info,
                category: "test",
                title: "Test notification from Klyro",
                message: "Your notification channel is configured and reachable.",
                ts_ms,
            },
        )?;
        let result = dispatch::send_outbound(&req).await;
        self.record_channel_delivery(&channel.id, ts_ms, result.as_ref().err().cloned());
        self.push_history(AlertEvent {
            id: format!("evt-{ts_ms}"),
            ts_ms,
            severity: AlertSeverity::Info,
            category: "test".into(),
            dedup_key: format!("test:{valid}"),
            title: format!("Test notification ({})", channel.name),
            message: match &result {
                Ok(()) => "Delivered test alert successfully.".into(),
                Err(e) => format!("Test delivery failed: {e}"),
            },
            delivered_count: usize::from(result.is_ok()),
            failed_count: usize::from(result.is_err()),
            suppressed_reason: None,
        });
        result.map(|()| format!("Test notification delivered to '{}'", channel.name))
    }

    /// Emits an alert event, applying rules, per-key cooldown, and quiet hours before dispatching.
    pub async fn emit(
        &self,
        category: &str,
        dedup_key: &str,
        severity: AlertSeverity,
        title: impl Into<String>,
        message: impl Into<String>,
    ) {
        let title = title.into();
        let message = message.into();
        let ts_ms = now_unix_ms();

        let (rules, targets) = {
            let st = self.state.read().expect("alerts read");
            if !st.rules.enabled {
                return;
            }
            let targets: Vec<NotificationChannel> = st
                .channels
                .iter()
                .filter(|c| c.enabled && severity >= c.min_severity)
                .cloned()
                .collect();
            (st.rules.clone(), targets)
        };

        let cooldown_ms = u64::from(rules.cooldown_minutes) * 60_000;
        {
            let mut dedup = self.dedup_last_ms.write().expect("dedup write");
            if let Some(&prev) = dedup.get(dedup_key)
                && ts_ms.saturating_sub(prev) < cooldown_ms
            {
                return;
            }
            dedup.insert(dedup_key.to_string(), ts_ms);
        }

        // Quiet hours suppress Info & Warning alerts; Critical alerts always punch through.
        if rules.quiet_hours_enabled
            && severity < AlertSeverity::Critical
            && is_in_quiet_hours(current_utc_hour(ts_ms), rules.quiet_start_hour, rules.quiet_end_hour)
        {
            self.push_history(AlertEvent {
                id: format!("evt-{ts_ms}"),
                ts_ms,
                severity,
                category: category.into(),
                dedup_key: dedup_key.into(),
                title,
                message,
                delivered_count: 0,
                failed_count: 0,
                suppressed_reason: Some("quiet_hours".into()),
            });
            return;
        }

        if targets.is_empty() {
            self.push_history(AlertEvent {
                id: format!("evt-{ts_ms}"),
                ts_ms,
                severity,
                category: category.into(),
                dedup_key: dedup_key.into(),
                title,
                message,
                delivered_count: 0,
                failed_count: 0,
                suppressed_reason: Some("no_matching_channels".into()),
            });
            return;
        }

        let hostname = read_hostname();
        let mut join_set = tokio::task::JoinSet::new();
        for ch in targets {
            let vault = self.vault.clone();
            let host = hostname.clone();
            let cat = category.to_string();
            let t = title.clone();
            let m = message.clone();
            join_set.spawn(async move {
                let res = match ch.secret_sealed.as_ref() {
                    Some(sealed) => match unseal_secret(&vault, &ch.id, sealed) {
                        Ok(secret) => match dispatch::build_outbound_request(
                            ch.kind,
                            &secret,
                            dispatch::AlertMessage {
                                hostname: &host,
                                severity,
                                category: &cat,
                                title: &t,
                                message: &m,
                                ts_ms,
                            },
                        ) {
                            Ok(req) => dispatch::send_outbound(&req).await,
                            Err(e) => Err(e),
                        },
                        Err(e) => Err(e),
                    },
                    None => Err("missing sealed credentials".into()),
                };
                (ch.id, res)
            });
        }

        let mut delivered = 0usize;
        let mut failed = 0usize;
        while let Some(joined) = join_set.join_next().await {
            if let Ok((ch_id, res)) = joined {
                match res {
                    Ok(()) => {
                        delivered += 1;
                        self.record_channel_delivery(&ch_id, ts_ms, None);
                    }
                    Err(err) => {
                        failed += 1;
                        self.record_channel_delivery(&ch_id, ts_ms, Some(err));
                    }
                }
            }
        }

        self.push_history(AlertEvent {
            id: format!("evt-{ts_ms}"),
            ts_ms,
            severity,
            category: category.into(),
            dedup_key: dedup_key.into(),
            title,
            message,
            delivered_count: delivered,
            failed_count: failed,
            suppressed_reason: None,
        });
    }

    fn record_channel_delivery(&self, channel_id: &str, ts_ms: u64, err: Option<String>) {
        let mut st = self.state.write().expect("alerts write");
        if let Some(ch) = st.channels.iter_mut().find(|c| c.id == channel_id) {
            ch.last_sent_ms = Some(ts_ms);
            ch.last_ok = Some(err.is_none());
            ch.last_error = err;
            let _ = self.persist_locked(&st);
        }
    }

    fn push_history(&self, event: AlertEvent) {
        let mut st = self.state.write().expect("alerts write");
        st.history.push_front(event);
        while st.history.len() > MAX_HISTORY_EVENTS {
            st.history.pop_back();
        }
        let _ = self.persist_locked(&st);
    }
}

fn secret_vault_path(id: &str) -> String {
    format!("alerts/channels/{id}/secret")
}

fn unseal_secret(vault: &Vault, id: &str, sealed: &SealedSecret) -> Result<ChannelSecret, String> {
    let raw = vault
        .unseal(&secret_vault_path(id), sealed)
        .map_err(|e| format!("vault unseal failed: {e}"))?;
    serde_json::from_slice(&raw).map_err(|e| format!("corrupt channel secret: {e}"))
}

fn channel_to_view(c: &NotificationChannel) -> NotificationChannelView {
    NotificationChannelView {
        id: c.id.clone(),
        name: c.name.clone(),
        kind: c.kind,
        target_hint: c.target_hint.clone(),
        min_severity: c.min_severity,
        enabled: c.enabled,
        has_secret: c.secret_sealed.is_some(),
        last_sent_ms: c.last_sent_ms,
        last_ok: c.last_ok,
        last_error: c.last_error.clone(),
    }
}

pub fn validate_channel_id(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty()
        || s.len() > 40
        || !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("channel id must be 1-40 lowercase chars [a-z0-9_-]".into());
    }
    Ok(s)
}

fn validate_channel_secret(kind: ChannelKind, s: &ChannelSecret) -> Result<(), String> {
    match kind {
        ChannelKind::Discord => dispatch::validate_http_url(&s.url, "Discord webhook URL"),
        ChannelKind::Slack => dispatch::validate_http_url(&s.url, "Slack webhook URL"),
        ChannelKind::Ntfy => dispatch::validate_http_url(&s.url, "ntfy topic URL"),
        ChannelKind::Webhook => dispatch::validate_http_url(&s.url, "Webhook URL"),
        ChannelKind::Gotify => {
            dispatch::validate_http_url(&s.url, "Gotify server URL")?;
            if s.token.trim().is_empty() {
                return Err("Gotify app token is required".into());
            }
            Ok(())
        }
        ChannelKind::Telegram => {
            if s.token.trim().is_empty() || s.chat_id.trim().is_empty() {
                return Err("Telegram bot token and chat ID are required".into());
            }
            Ok(())
        }
    }
}

fn build_target_hint(kind: ChannelKind, s: &ChannelSecret) -> String {
    match kind {
        ChannelKind::Telegram => format!("chat_id: {}", s.chat_id.trim()),
        ChannelKind::Discord | ChannelKind::Slack => redact_url_tail(&s.url),
        ChannelKind::Ntfy | ChannelKind::Gotify | ChannelKind::Webhook => {
            let trimmed = s.url.trim();
            if let Some((before_q, _)) = trimmed.split_once('?') {
                format!("{before_q}?…")
            } else {
                trimmed.to_string()
            }
        }
    }
}

fn redact_url_tail(url: &str) -> String {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host = without_scheme.split('/').next().unwrap_or("webhook");
    let suffix: String = trimmed
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{host}/…{suffix}")
}

fn current_utc_hour(ts_ms: u64) -> u8 {
    ((ts_ms / 1000) / 3600 % 24) as u8
}

pub(crate) fn is_in_quiet_hours(hour: u8, start: u8, end: u8) -> bool {
    if start == end {
        return false;
    }
    if start < end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_vault::MasterKey;

    #[test]
    fn quiet_hours_handles_overnight_and_daytime_windows() {
        assert!(is_in_quiet_hours(23, 23, 7));
        assert!(is_in_quiet_hours(2, 23, 7));
        assert!(!is_in_quiet_hours(7, 23, 7));
        assert!(!is_in_quiet_hours(14, 23, 7));
        assert!(is_in_quiet_hours(10, 9, 17));
        assert!(!is_in_quiet_hours(18, 9, 17));
        assert!(!is_in_quiet_hours(12, 12, 12));
    }

    #[test]
    fn builds_valid_payloads_for_all_channel_kinds() {
        let discord = dispatch::build_outbound_request(
            ChannelKind::Discord,
            &ChannelSecret {
                url: "https://discord.com/api/webhooks/123/secret".into(),
                ..Default::default()
            },
            dispatch::AlertMessage {
                hostname: "klyro-node",
                severity: AlertSeverity::Critical,
                category: "ups",
                title: "Power lost",
                message: "UPS switched to battery",
                ts_ms: 1_700_000_000_000,
            },
        )
        .unwrap();
        assert!(discord.body.contains("embeds"));
        assert!(discord.body.contains("Power lost"));

        let tg = dispatch::build_outbound_request(
            ChannelKind::Telegram,
            &ChannelSecret {
                token: "123:abc".into(),
                chat_id: "-10099".into(),
                ..Default::default()
            },
            dispatch::AlertMessage {
                hostname: "klyro-node",
                severity: AlertSeverity::Warning,
                category: "storage",
                title: "Disk hot",
                message: "NVMe at 86C",
                ts_ms: 1_700_000_000_000,
            },
        )
        .unwrap();
        assert!(tg.url.contains("api.telegram.org/bot123:abc/sendMessage"));
        assert!(tg.body.contains("-10099"));

        let ntfy = dispatch::build_outbound_request(
            ChannelKind::Ntfy,
            &ChannelSecret {
                url: "https://ntfy.sh/klyro-alerts".into(),
                token: "tk_secret".into(),
                ..Default::default()
            },
            dispatch::AlertMessage {
                hostname: "klyro-node",
                severity: AlertSeverity::Info,
                category: "test",
                title: "Hello",
                message: "Body",
                ts_ms: 1_700_000_000_000,
            },
        )
        .unwrap();
        assert!(ntfy.headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer tk_secret"));
    }

    #[test]
    fn seals_channel_secrets_and_redacts_views() {
        let dir = std::env::temp_dir().join(format!("klyro_alerts_test_{}", now_unix_ms()));
        let _ = std::fs::remove_dir_all(&dir);
        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let mgr = AlertManager::open(&dir, vault);
        let view = mgr
            .upsert_channel(UpsertChannelRequest {
                id: "home-discord".into(),
                name: "Home Discord".into(),
                kind: ChannelKind::Discord,
                url: "https://discord.com/api/webhooks/1111/supersecret9876".into(),
                token: String::new(),
                chat_id: String::new(),
                min_severity: AlertSeverity::Warning,
                enabled: true,
            })
            .unwrap();
        assert!(view.has_secret);
        assert_eq!(view.target_hint, "discord.com/…9876");
        let on_disk = std::fs::read_to_string(dir.join("alerts.json")).unwrap();
        assert!(!on_disk.contains("supersecret9876"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

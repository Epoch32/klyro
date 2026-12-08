use klyro_vault::SealedSecret;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSeverity {
    #[default]
    Info,
    Warning,
    Critical,
}

impl AlertSeverity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Warning => "Warning",
            Self::Critical => "Critical",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Discord,
    Ntfy,
    Gotify,
    Telegram,
    Slack,
    Webhook,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct ChannelSecret {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationChannel {
    pub id: String,
    pub name: String,
    pub kind: ChannelKind,
    #[serde(default)]
    pub target_hint: String,
    #[serde(default)]
    pub min_severity: AlertSeverity,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_sealed: Option<SealedSecret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sent_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Safe public view of a notification channel with secrets redacted.
#[derive(Debug, Clone, Serialize)]
pub struct NotificationChannelView {
    pub id: String,
    pub name: String,
    pub kind: ChannelKind,
    pub target_hint: String,
    pub min_severity: AlertSeverity,
    pub enabled: bool,
    pub has_secret: bool,
    pub last_sent_ms: Option<u64>,
    pub last_ok: Option<bool>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertChannelRequest {
    pub id: String,
    pub name: String,
    pub kind: ChannelKind,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub chat_id: String,
    #[serde(default)]
    pub min_severity: AlertSeverity,
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRulesConfig {
    #[serde(default = "klyro_core::default_true")]
    pub enabled: bool,
    #[serde(default = "default_cooldown_minutes")]
    pub cooldown_minutes: u32,
    #[serde(default)]
    pub quiet_hours_enabled: bool,
    #[serde(default = "default_quiet_start")]
    pub quiet_start_hour: u8,
    #[serde(default = "default_quiet_end")]
    pub quiet_end_hour: u8,
    #[serde(default = "default_temp_warn_c")]
    pub temp_warn_c: f32,
    #[serde(default = "default_disk_warn_pct")]
    pub disk_usage_warn_pct: f32,
    #[serde(default = "klyro_core::default_true")]
    pub ups_alerts: bool,
    #[serde(default = "klyro_core::default_true")]
    pub storage_health_alerts: bool,
    #[serde(default = "klyro_core::default_true")]
    pub backup_failure_alerts: bool,
    #[serde(default = "klyro_core::default_true")]
    pub workload_crash_alerts: bool,
    #[serde(default = "klyro_core::default_true")]
    pub budget_alerts: bool,
}

fn default_cooldown_minutes() -> u32 {
    30
}
fn default_quiet_start() -> u8 {
    23
}
fn default_quiet_end() -> u8 {
    7
}
fn default_temp_warn_c() -> f32 {
    85.0
}
fn default_disk_warn_pct() -> f32 {
    90.0
}

impl Default for AlertRulesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cooldown_minutes: default_cooldown_minutes(),
            quiet_hours_enabled: false,
            quiet_start_hour: default_quiet_start(),
            quiet_end_hour: default_quiet_end(),
            temp_warn_c: default_temp_warn_c(),
            disk_usage_warn_pct: default_disk_warn_pct(),
            ups_alerts: true,
            storage_health_alerts: true,
            backup_failure_alerts: true,
            workload_crash_alerts: true,
            budget_alerts: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertEvent {
    pub id: String,
    pub ts_ms: u64,
    pub severity: AlertSeverity,
    pub category: String,
    pub dedup_key: String,
    pub title: String,
    pub message: String,
    pub delivered_count: usize,
    pub failed_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suppressed_reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct AlertsPersisted {
    #[serde(default)]
    pub channels: Vec<NotificationChannel>,
    #[serde(default)]
    pub rules: AlertRulesConfig,
    #[serde(default)]
    pub history: VecDeque<AlertEvent>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AlertsOverview {
    pub rules: AlertRulesConfig,
    pub channels: Vec<NotificationChannelView>,
    pub history: Vec<AlertEvent>,
}

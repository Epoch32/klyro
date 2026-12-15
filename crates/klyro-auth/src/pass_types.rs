use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PassScope {
    WatchParty {
        lobby_id: String,
    },
    Wallboard,
    GameServer {
        server_id: String, // "*" for all servers or specific server id
        #[serde(default = "klyro_core::default_true")]
        allow_wake: bool,
    },
    NasFolder {
        path: String,
        #[serde(default)]
        allow_upload: bool,
        #[serde(default = "default_nas_pass_max_bytes")]
        max_file_bytes: u64,
    },
    CarDevice {
        #[serde(default = "klyro_core::default_true")]
        allow_vm_wake: bool,
        #[serde(default)]
        allow_dashcam_upload: bool,
    },
}

fn default_nas_pass_max_bytes() -> u64 {
    20 * 1024 * 1024 * 1024
}

impl PassScope {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::WatchParty { .. } => "watch_party",
            Self::Wallboard => "wallboard",
            Self::GameServer { .. } => "game_server",
            Self::NasFolder { .. } => "nas_folder",
            Self::CarDevice { .. } => "car_device",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestPassRecord {
    pub id: String,
    pub label: String,
    pub scope: PassScope,
    pub secret: String,
    pub pin_hash: Option<String>,
    pub expires_ms: Option<u64>,
    pub max_uses: Option<u64>,
    pub uses: u64,
    pub revoked: bool,
    pub created_at_ms: u64,
    pub last_used_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GuestPassSummary {
    pub id: String,
    pub label: String,
    pub scope: PassScope,
    pub secret: String,
    pub has_pin: bool,
    pub expires_ms: Option<u64>,
    pub max_uses: Option<u64>,
    pub uses: u64,
    pub revoked: bool,
    pub expired: bool,
    pub exhausted: bool,
    pub active: bool,
    pub created_at_ms: u64,
    pub last_used_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GuestPassPublicInfo {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub requires_pin: bool,
    pub active: bool,
    pub allow_upload: bool,
    pub allow_wake: bool,
    pub max_file_bytes: u64,
    pub expires_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuestPassSessionClaims {
    #[serde(default)]
    pub pass_id: String,
    pub scope: PassScope,
    pub subject_id: String,
    pub display_name: String,
    pub is_admin: bool,
    pub expires_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CreateGuestPassRequest {
    pub label: String,
    pub scope: PassScope,
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub expires_in_hours: Option<u64>,
    #[serde(default)]
    pub max_uses: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UpdateGuestPassRequest {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub clear_pin: Option<bool>,
    #[serde(default)]
    pub expires_in_hours: Option<u64>,
    #[serde(default)]
    pub clear_expiry: Option<bool>,
    #[serde(default)]
    pub max_uses: Option<u64>,
    #[serde(default)]
    pub clear_max_uses: Option<bool>,
    #[serde(default)]
    pub revoked: Option<bool>,
}

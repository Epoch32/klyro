use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer = 1,
    Operator = 2,
    Admin = 3,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Operator => "operator",
            Self::Admin => "admin",
        }
    }

    pub fn satisfies(self, required: Role) -> bool {
        self >= required
    }
}

impl FromStr for Role {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "viewer" | "read" | "readonly" => Ok(Self::Viewer),
            "operator" | "ops" => Ok(Self::Operator),
            "admin" | "administrator" => Ok(Self::Admin),
            other => Err(format!("invalid role '{other}' (expected viewer, operator, or admin)")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupRoleMapping {
    pub admins: String,
    pub operators: String,
    pub viewers: String,
}

impl Default for GroupRoleMapping {
    fn default() -> Self {
        Self {
            admins: "klyro-admins".into(),
            operators: "klyro-operators".into(),
            viewers: "klyro-viewers".into(),
        }
    }
}

impl GroupRoleMapping {
    /// Resolves the highest granted Klyro role from OIDC `groups` claims
    /// (also accepts legacy `nexus-*` group names for seamless upgrades).
    pub fn resolve(&self, groups: &[String]) -> Option<Role> {
        if groups.iter().any(|g| g == &self.admins || g == "nexus-admins") {
            return Some(Role::Admin);
        }
        if groups.iter().any(|g| g == &self.operators || g == "nexus-operators") {
            return Some(Role::Operator);
        }
        if groups.iter().any(|g| g == &self.viewers || g == "nexus-viewers") {
            return Some(Role::Viewer);
        }
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthenticatedUser {
    pub sub: String,
    pub username: String,
    pub email: String,
    pub role: Role,
    pub groups: Vec<String>,
    pub auth_method: String,
}

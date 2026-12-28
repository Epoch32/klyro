use crate::ui;
use anyhow::Result;
use clap::Subcommand;
use comfy_table::{ContentArrangement, Table, presets::UTF8_HORIZONTAL_ONLY};
use klyro_rbac::{AccessCheckRequest, LegacyRole, RbacManager, ResourceKind, Subject};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum RbacAction {
    /// List built-in and custom roles.
    Roles {
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// List projects, environments, and quotas.
    Projects {
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// List role bindings and time gates.
    Bindings {
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// List delegated access grants.
    Delegations {
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// Evaluate a permission check and print the full decision trace.
    Check {
        #[arg(long)]
        user: String,
        #[arg(long)]
        permission: String,
        #[arg(long, default_value = "viewer")]
        legacy_role: String,
        #[arg(long)]
        project: Option<String>,
        /// Optional `<kind>/<id>` (e.g. `database/orders-pg`).
        #[arg(long)]
        resource: Option<String>,
        #[arg(long)]
        ip: Option<String>,
        /// Optional simulated Unix timestamp in milliseconds.
        #[arg(long)]
        at: Option<u64>,
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
    /// Inspect recent RBAC audit entries.
    Audit {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, default_value = "/var/lib/klyro")]
        data_dir: PathBuf,
    },
}

fn parse_resource(raw: Option<&str>) -> (ResourceKind, Option<String>) {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return (ResourceKind::Any, None);
    };
    let (kind_s, id_opt) = match s.split_once('/') {
        Some((k, id)) => (k, Some(id.to_string())),
        None => (s, None),
    };
    let kind = match kind_s.to_ascii_lowercase().as_str() {
        "workload" | "workloads" => ResourceKind::Workload,
        "database" | "databases" | "db" => ResourceKind::Database,
        "route" | "routes" => ResourceKind::Route,
        "secret" | "secrets" => ResourceKind::Secret,
        "storage" => ResourceKind::Storage,
        "game" | "games" => ResourceKind::Game,
        "function" | "functions" => ResourceKind::Function,
        "host" => ResourceKind::Host,
        "project" | "projects" => ResourceKind::Project,
        "rbac" => ResourceKind::Rbac,
        _ => ResourceKind::Any,
    };
    (kind, id_opt)
}

fn parse_legacy_role(raw: &str) -> LegacyRole {
    match raw.trim().to_ascii_lowercase().as_str() {
        "admin" => LegacyRole::Admin,
        "operator" => LegacyRole::Operator,
        _ => LegacyRole::Viewer,
    }
}

pub async fn run(action: RbacAction, json: bool) -> Result<bool> {
    match action {
        RbacAction::Roles { data_dir } => {
            let roles: Vec<_> = RbacManager::open(&data_dir).snapshot().roles.into_values().collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&roles)?);
                return Ok(true);
            }
            let mut tbl = Table::new();
            tbl.load_preset(UTF8_HORIZONTAL_ONLY)
                .set_content_arrangement(ContentArrangement::Dynamic)
                .set_header(["ID", "Name", "Type", "Allow", "Deny", "Max Depth"]);
            for r in roles {
                tbl.add_row([
                    r.id,
                    r.name,
                    if r.builtin { "builtin".into() } else { "custom".into() },
                    r.allow.len().to_string(),
                    r.deny.len().to_string(),
                    r.max_delegation_depth.to_string(),
                ]);
            }
            println!("{tbl}");
            Ok(true)
        }
        RbacAction::Projects { data_dir } => {
            let projs: Vec<_> = RbacManager::open(&data_dir).snapshot().projects.into_values().collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&projs)?);
                return Ok(true);
            }
            let mut tbl = Table::new();
            tbl.load_preset(UTF8_HORIZONTAL_ONLY)
                .set_content_arrangement(ContentArrangement::Dynamic)
                .set_header(["ID", "Name", "Env", "Protected", "Quota (CPU/MiB/DBs)"]);
            for p in projs {
                tbl.add_row([
                    p.id,
                    p.name,
                    p.environment,
                    if p.protected { "yes".into() } else { "no".into() },
                    format!("{}/{}/{}", p.quota.max_cpus, p.quota.max_mem_mib, p.quota.max_databases),
                ]);
            }
            println!("{tbl}");
            Ok(true)
        }
        RbacAction::Bindings { data_dir } => {
            let bindings = RbacManager::open(&data_dir).snapshot().bindings;
            if json {
                println!("{}", serde_json::to_string_pretty(&bindings)?);
                return Ok(true);
            }
            if bindings.is_empty() {
                println!("{}", ui::dim("No explicit role bindings configured."));
                return Ok(true);
            }
            let mut tbl = Table::new();
            tbl.load_preset(UTF8_HORIZONTAL_ONLY)
                .set_content_arrangement(ContentArrangement::Dynamic)
                .set_header(["ID", "Principal", "Role", "Enabled", "Time Gate"]);
            for b in bindings {
                tbl.add_row([
                    b.id,
                    b.principal.display(),
                    b.role_id,
                    if b.enabled { "yes".into() } else { "no".into() },
                    if b.time_gate.is_some() { "yes".into() } else { "—".into() },
                ]);
            }
            println!("{tbl}");
            Ok(true)
        }
        RbacAction::Delegations { data_dir } => {
            let dels = RbacManager::open(&data_dir).snapshot().delegations;
            if json {
                println!("{}", serde_json::to_string_pretty(&dels)?);
                return Ok(true);
            }
            if dels.is_empty() {
                println!("{}", ui::dim("No delegated access grants."));
                return Ok(true);
            }
            let mut tbl = Table::new();
            tbl.load_preset(UTF8_HORIZONTAL_ONLY)
                .set_content_arrangement(ContentArrangement::Dynamic)
                .set_header(["ID", "Grantor", "Grantee", "Perms", "Uses", "Revoked"]);
            for d in dels {
                let uses = match d.max_uses {
                    Some(m) => format!("{}/{m}", d.uses_count),
                    None => d.uses_count.to_string(),
                };
                tbl.add_row([
                    d.id,
                    d.grantor,
                    d.grantee.display(),
                    d.permissions.join(","),
                    uses,
                    if d.revoked { "yes".into() } else { "no".into() },
                ]);
            }
            println!("{tbl}");
            Ok(true)
        }
        RbacAction::Check {
            user,
            permission,
            legacy_role,
            project,
            resource,
            ip,
            at,
            data_dir,
        } => {
            let (resource_kind, resource_id) = parse_resource(resource.as_deref());
            let dec = RbacManager::open(&data_dir).evaluate(&AccessCheckRequest {
                subject: Subject {
                    username: user,
                    groups: vec![],
                    legacy_role: parse_legacy_role(&legacy_role),
                    token_id: None,
                    source_ip: ip,
                },
                permission,
                resource_kind,
                resource_id,
                project_id: project,
                now_ms: at,
                consume_use: false,
            });
            if json {
                println!("{}", serde_json::to_string_pretty(&dec)?);
                return Ok(dec.allowed);
            }
            let verdict = if dec.allowed {
                ui::ok("ALLOW")
            } else if dec.time_gate_blocked {
                ui::warn("TIME_GATED")
            } else {
                ui::err("DENY")
            };
            println!("{verdict} — {}", dec.reason);
            for t in dec.trace {
                println!("  [{}] {}: {}", t.outcome, t.source, t.detail);
            }
            Ok(dec.allowed)
        }
        RbacAction::Audit { limit, data_dir } => {
            let entries = RbacManager::open(&data_dir).list_audit(limit);
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
                return Ok(true);
            }
            if entries.is_empty() {
                println!("{}", ui::dim("No RBAC audit entries."));
                return Ok(true);
            }
            let mut tbl = Table::new();
            tbl.load_preset(UTF8_HORIZONTAL_ONLY)
                .set_content_arrangement(ContentArrangement::Dynamic)
                .set_header(["Actor", "Action", "Target", "Decision", "Reason"]);
            for e in entries {
                tbl.add_row([e.actor, e.action, e.target, e.decision, e.reason]);
            }
            println!("{tbl}");
            Ok(true)
        }
    }
}

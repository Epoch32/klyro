use anyhow::{Context, Result};
use nexus_auth::{
    AutheliaBootstrapConfig, render_authelia_configuration, render_authelia_users_db,
    render_caddyfile, render_nexus_oidc_env,
};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterMode {
    BootstrapNew,
    JoinExisting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageBackend {
    Directory,
    Zfs,
    LvmThin,
}

impl StorageBackend {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Directory => "Local Directory / NVMe",
            Self::Zfs => "ZFS Pool (snapshots & checksums)",
            Self::LvmThin => "LVM-thin Volume Group",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Directory => Self::Zfs,
            Self::Zfs => Self::LvmThin,
            Self::LvmThin => Self::Directory,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Directory => Self::LvmThin,
            Self::Zfs => Self::Directory,
            Self::LvmThin => Self::Zfs,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SetupAnswers {
    pub node_id: u64,
    pub hostname: String,
    pub cluster_mode: ClusterMode,
    pub seed_url: String,
    pub storage_backend: StorageBackend,
    pub local_pool: String,
    pub cache_size: String,
    pub enable_s3_offload: bool,
    pub s3_endpoint: String,
    pub s3_region: String,
    pub s3_bucket: String,
    pub s3_monthly_budget_usd: f64,
}

impl Default for SetupAnswers {
    fn default() -> Self {
        Self {
            node_id: 1,
            hostname: "nexus".into(),
            cluster_mode: ClusterMode::BootstrapNew,
            seed_url: "https://10.0.0.10:50051".into(),
            storage_backend: StorageBackend::Zfs,
            local_pool: "nvme-fast".into(),
            cache_size: "250GiB".into(),
            enable_s3_offload: false,
            s3_endpoint: "https://account-id.r2.cloudflarestorage.com".into(),
            s3_region: "auto".into(),
            s3_bucket: "nexus-offload".into(),
            s3_monthly_budget_usd: 10.0,
        }
    }
}

pub struct GeneratedConfigs {
    pub nexusd_env: String,
    pub providers_toml: Option<String>,
    pub offloads_toml: Option<String>,
}

pub fn render_configs(ans: &SetupAnswers) -> GeneratedConfigs {
    let mut env = format!(
        "NEXUS_NODE_ID={}\nNEXUS_STORAGE_BACKEND={:?}\nNEXUS_LOCAL_POOL={}\n",
        ans.node_id, ans.storage_backend, ans.local_pool
    );
    if ans.cluster_mode == ClusterMode::JoinExisting {
        env.push_str(&format!("NEXUS_JOIN_SEED={}\n", ans.seed_url));
    }

    let (providers_toml, offloads_toml) = if ans.enable_s3_offload {
        let providers = format!(
            "schema_version = \"v1\"\n\n\
             [provider.primary_s3]\n\
             kind = \"s3\"\n\
             endpoint = \"{}\"\n\
             region = \"{}\"\n\
             credentials = \"vault://providers/primary_s3\"\n",
            ans.s3_endpoint, ans.s3_region
        );
        let offloads = format!(
            "schema_version = \"v1\"\n\n\
             [offload.default_objects]\n\
             engine = \"s3\"\n\
             listen_host = \"s3.offload.nexus\"\n\
             bucket = \"{}\"\n\
             client_encryption = true\n\n\
             [offload.default_objects.cache]\n\
             local_pool = \"{}\"\n\
             max_size = \"{}\"\n\
             eviction = \"lru\"\n\
             write_mode = \"write_back\"\n\n\
             [offload.default_objects.policy]\n\
             mode = \"tier\"\n\
             hot_backend = \"local\"\n\
             cold_backend = \"provider.primary_s3\"\n\
             monthly_budget_usd = {:.2}\n\
             on_budget_exceeded = \"fallback_local\"\n",
            ans.s3_bucket, ans.local_pool, ans.cache_size, ans.s3_monthly_budget_usd
        );
        (Some(providers), Some(offloads))
    } else {
        (None, None)
    };

    GeneratedConfigs {
        nexusd_env: env,
        providers_toml,
        offloads_toml,
    }
}

/// Writes validated Nexus appliance configuration files and marks first-boot setup complete.
pub fn write_setup_output(
    etc_dir: &Path,
    state_dir: &Path,
    ans: &SetupAnswers,
) -> Result<Vec<String>> {
    let rendered = render_configs(ans);
    fs::create_dir_all(etc_dir).with_context(|| format!("create {}", etc_dir.display()))?;
    fs::create_dir_all(state_dir).with_context(|| format!("create {}", state_dir.display()))?;

    let mut files_to_validate = Vec::new();
    let mut written = Vec::new();

    let env_path = etc_dir.join("nexusd.env");
    fs::write(&env_path, &rendered.nexusd_env)?;
    written.push(env_path.display().to_string());

    // Generate bundled Caddy (HTTPS reverse proxy) + Authelia (OIDC/2FA) wired under one hostname
    let authelia_cfg = AutheliaBootstrapConfig::for_domain(&ans.hostname);
    let authelia_dir = etc_dir.join("authelia");
    let caddy_dir = etc_dir.join("caddy");
    fs::create_dir_all(&authelia_dir)?;
    fs::create_dir_all(&caddy_dir)?;
    let authelia_yml = authelia_dir.join("configuration.yml");
    let authelia_users = authelia_dir.join("users_database.yml");
    let caddyfile = caddy_dir.join("Caddyfile");
    let oidc_env = etc_dir.join("oidc.env");
    fs::write(&authelia_yml, render_authelia_configuration(&authelia_cfg))?;
    fs::write(&authelia_users, render_authelia_users_db(&authelia_cfg))?;
    fs::write(&caddyfile, render_caddyfile(&authelia_cfg))?;
    fs::write(&oidc_env, render_nexus_oidc_env(&authelia_cfg))?;
    written.push(oidc_env.display().to_string());
    written.push(caddyfile.display().to_string());
    written.push(authelia_yml.display().to_string());
    written.push(authelia_users.display().to_string());

    if let (Some(prov), Some(off)) = (&rendered.providers_toml, &rendered.offloads_toml) {
        let p_path = etc_dir.join("providers.toml");
        let o_path = etc_dir.join("offloads.toml");
        files_to_validate.push((p_path.clone(), prov.clone()));
        files_to_validate.push((o_path.clone(), off.clone()));

        // Validate generated manifests with nexus-core before committing them to /etc/nexus!
        let bundle = nexus_core::validate::ConfigBundle::load_in_memory(&files_to_validate)?;
        let report = bundle.validate();
        if !report.is_ok() {
            let errs: Vec<String> = report.errors().map(|d| d.to_string()).collect();
            anyhow::bail!("generated config failed validation:\n{}", errs.join("\n"));
        }

        fs::write(&p_path, prov)?;
        fs::write(&o_path, off)?;
        written.push(p_path.display().to_string());
        written.push(o_path.display().to_string());
    }

    let sentinel = state_dir.join(".setup-complete");
    fs::write(&sentinel, format!("hostname={}\nnode_id={}\n", ans.hostname, ans.node_id))?;
    written.push(sentinel.display().to_string());

    Ok(written)
}

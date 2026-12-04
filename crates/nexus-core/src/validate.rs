use crate::error::NexusError;
use crate::manifest::{
    OffloadRoute, OffloadsManifest, Provider, ProvidersManifest, RoutingMode, RoutingPolicy,
    WorkerCapability, Workload, WorkloadsManifest,
};
use crate::policy_expr::parse_policy_expr;
use crate::types::Identifier;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub file: Option<PathBuf>,
    pub subject: String,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = match self.severity {
            Severity::Error => "ERROR",
            Severity::Warning => "WARN",
        };
        if let Some(file) = &self.file {
            write!(f, "[{level}] {} ({}): {}", file.display(), self.subject, self.message)
        } else {
            write!(f, "[{level}] ({}): {}", self.subject, self.message)
        }
    }
}

/// Aggregated cross-file validation result.
#[derive(Debug, Default)]
pub struct ValidationReport {
    pub files_checked: Vec<PathBuf>,
    pub providers_count: usize,
    pub offloads_count: usize,
    pub workloads_count: usize,
    pub diagnostics: Vec<Diagnostic>,
}

impl ValidationReport {
    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Warning)
    }

    pub fn is_ok(&self) -> bool {
        self.errors().next().is_none()
    }

    fn error(&mut self, file: Option<PathBuf>, subject: impl Into<String>, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Error,
            file,
            subject: subject.into(),
            message: message.into(),
        });
    }

    fn warn(&mut self, file: Option<PathBuf>, subject: impl Into<String>, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            file,
            subject: subject.into(),
            message: message.into(),
        });
    }
}

/// Loaded multi-file Nexus configuration bundle ready for cross-file semantic validation.
#[derive(Debug, Default)]
pub struct ConfigBundle {
    pub files: Vec<PathBuf>,
    pub providers: BTreeMap<Identifier, (PathBuf, Provider)>,
    pub offloads: BTreeMap<Identifier, (PathBuf, OffloadRoute)>,
    pub workloads: BTreeMap<Identifier, (PathBuf, Workload)>,
    pub duplicate_diagnostics: Vec<Diagnostic>,
}

impl ConfigBundle {
    /// Discovers and parses all Nexus TOML manifest files under the provided paths.
    pub fn load_paths(paths: &[PathBuf]) -> Result<Self, NexusError> {
        let mut toml_files = Vec::new();
        for p in paths {
            if p.is_dir() {
                for entry in WalkDir::new(p).into_iter().filter_map(Result::ok) {
                    let path = entry.path();
                    if path.is_file()
                        && path.extension().and_then(|e| e.to_str()) == Some("toml")
                        && path.file_name().and_then(|n| n.to_str()) != Some("Cargo.toml")
                        && path.file_name().and_then(|n| n.to_str()) != Some("taplo.toml")
                    {
                        toml_files.push(path.to_path_buf());
                    }
                }
            } else {
                toml_files.push(p.clone());
            }
        }
        toml_files.sort();
        toml_files.dedup();

        let mut bundle = ConfigBundle::default();
        for file in toml_files {
            bundle.load_file(&file)?;
        }
        Ok(bundle)
    }

    fn load_file(&mut self, path: &Path) -> Result<(), NexusError> {
        let raw = fs::read_to_string(path).map_err(|source| NexusError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let table: toml::Table = toml::from_str(&raw).map_err(|source| NexusError::TomlParse {
            path: path.to_path_buf(),
            source,
        })?;

        self.files.push(path.to_path_buf());

        if table.contains_key("provider") {
            let parsed: ProvidersManifest =
                toml::from_str(&raw).map_err(|source| NexusError::TomlParse {
                    path: path.to_path_buf(),
                    source,
                })?;
            for (id, prov) in parsed.provider.iter() {
                if let Some((prev, _)) = self
                    .providers
                    .insert(id.clone(), (path.to_path_buf(), prov.clone()))
                {
                    self.duplicate_diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        file: Some(path.to_path_buf()),
                        subject: format!("provider.{id}"),
                        message: format!("duplicate provider ID (already defined in {})", prev.display()),
                    });
                }
            }
            return Ok(());
        }

        if table.contains_key("offload") {
            let parsed: OffloadsManifest =
                toml::from_str(&raw).map_err(|source| NexusError::TomlParse {
                    path: path.to_path_buf(),
                    source,
                })?;
            for (id, route) in parsed.offload.iter() {
                if let Some((prev, _)) = self
                    .offloads
                    .insert(id.clone(), (path.to_path_buf(), route.clone()))
                {
                    self.duplicate_diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        file: Some(path.to_path_buf()),
                        subject: format!("offload.{id}"),
                        message: format!("duplicate offload ID (already defined in {})", prev.display()),
                    });
                }
            }
            return Ok(());
        }

        if table.contains_key("workload") {
            let parsed: WorkloadsManifest =
                toml::from_str(&raw).map_err(|source| NexusError::TomlParse {
                    path: path.to_path_buf(),
                    source,
                })?;
            for (id, wk) in parsed.workload.iter() {
                if let Some((prev, _)) = self
                    .workloads
                    .insert(id.clone(), (path.to_path_buf(), wk.clone()))
                {
                    self.duplicate_diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        file: Some(path.to_path_buf()),
                        subject: format!("workload.{id}"),
                        message: format!("duplicate workload ID (already defined in {})", prev.display()),
                    });
                }
            }
            return Ok(());
        }

        Err(NexusError::UnknownManifestKind {
            path: path.to_path_buf(),
        })
    }

    /// Runs Layer 2 cross-file semantic validation across all loaded manifests.
    pub fn validate(&self) -> ValidationReport {
        let mut report = ValidationReport {
            files_checked: self.files.clone(),
            providers_count: self.providers.len(),
            offloads_count: self.offloads.len(),
            workloads_count: self.workloads.len(),
            diagnostics: self.duplicate_diagnostics.clone(),
        };

        self.validate_providers(&mut report);
        self.validate_offloads(&mut report);
        self.validate_workloads(&mut report);

        report
    }

    fn validate_providers(&self, report: &mut ValidationReport) {
        let mut seen_tunnels: BTreeMap<&str, &Identifier> = BTreeMap::new();

        for (id, (file, prov)) in &self.providers {
            let subject = format!("provider.{id}");
            match prov {
                Provider::S3(s3) => {
                    if !s3.endpoint.starts_with("http://") && !s3.endpoint.starts_with("https://") {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            format!("S3 endpoint '{}' must start with http:// or https://", s3.endpoint),
                        );
                    }
                }
                Provider::NexusWorker(w) => {
                    if w.capabilities.is_empty() {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            "nexus_worker must declare at least one capability",
                        );
                    }
                    if let Some(other) = seen_tunnels.insert(w.tunnel_id.as_str(), id) {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            format!("duplicate tunnel_id '{}' (already used by provider.{other})", w.tunnel_id),
                        );
                    }
                }
                Provider::Provisioner(p) => {
                    if p.max_nodes < 1 {
                        report.error(Some(file.clone()), &subject, "max_nodes must be >= 1");
                    }
                    if p.min_nodes > p.max_nodes {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            format!("min_nodes ({}) cannot exceed max_nodes ({})", p.min_nodes, p.max_nodes),
                        );
                    }
                    if p.idle_shutdown_seconds < 30 {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            "idle_shutdown_seconds must be at least 30 seconds",
                        );
                    }
                    if p.deadman_timeout_seconds < 60 {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            "deadman_timeout_seconds must be at least 60 seconds",
                        );
                    }
                    if p.driver.as_str().starts_with("wasm://") && p.allowed_domains.is_empty() {
                        report.warn(
                            Some(file.clone()),
                            &subject,
                            "WASM provisioner has no allowed_domains set; outbound HTTP calls will be blocked by the sandbox",
                        );
                    }
                }
                Provider::Serverless(s) => {
                    if s.driver.as_str().starts_with("wasm://") && s.allowed_domains.is_empty() {
                        report.warn(
                            Some(file.clone()),
                            &subject,
                            "WASM serverless adapter has no allowed_domains set; outbound HTTP calls will be blocked by the sandbox",
                        );
                    }
                }
            }
        }
    }

    fn validate_routing_policy(
        &self,
        file: &Path,
        subject: &str,
        policy: &RoutingPolicy,
        report: &mut ValidationReport,
    ) {
        let mut uses_cloud_provider = false;

        for backend in policy.referenced_backends() {
            if let Some(prov_id) = backend.provider_id() {
                uses_cloud_provider = true;
                let parsed_id = Identifier::parse(prov_id).ok();
                if parsed_id
                    .as_ref()
                    .is_none_or(|id| !self.providers.contains_key(id))
                {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        format!("references unknown provider '{backend}'"),
                    );
                }
            }
        }

        if let Some(budget) = policy.monthly_budget_usd {
            if budget < 0.0 || !budget.is_finite() {
                report.error(Some(file.to_path_buf()), subject, "monthly_budget_usd must be >= 0");
            }
        } else if uses_cloud_provider {
            report.warn(
                Some(file.to_path_buf()),
                subject,
                "route offloads to a cloud provider without a monthly_budget_usd cap",
            );
        }

        match policy.mode {
            RoutingMode::Pin => {
                if policy.primary.is_none() {
                    report.error(Some(file.to_path_buf()), subject, "mode 'pin' requires 'primary'");
                }
            }
            RoutingMode::Tier => {
                if policy.hot_backend.is_none() || policy.cold_backend.is_none() {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        "mode 'tier' requires both 'hot_backend' and 'cold_backend'",
                    );
                }
            }
            RoutingMode::Spillover => {
                if policy.primary.is_none() || policy.secondary.is_none() {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        "mode 'spillover' requires both 'primary' and 'secondary'",
                    );
                }
                match &policy.spillover_when {
                    Some(expr) => {
                        if let Err(err) = parse_policy_expr(expr) {
                            report.error(
                                Some(file.to_path_buf()),
                                subject,
                                format!("invalid spillover_when expression: {err}"),
                            );
                        }
                    }
                    None if policy.policy_plugin.is_none() => {
                        report.error(
                            Some(file.to_path_buf()),
                            subject,
                            "mode 'spillover' requires 'spillover_when' (or a custom 'policy_plugin')",
                        );
                    }
                    None => {}
                }
            }
            RoutingMode::Failover | RoutingMode::LowestLatency | RoutingMode::LowestCost => {
                let has_list = policy.backends.as_ref().is_some_and(|b| !b.is_empty());
                let has_pair = policy.primary.is_some() && policy.secondary.is_some();
                if !has_list && !has_pair {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        format!(
                            "mode '{:?}' requires 'backends' or both 'primary' and 'secondary'",
                            policy.mode
                        ),
                    );
                }
            }
        }
    }

    fn validate_offloads(&self, report: &mut ValidationReport) {
        let mut s3_bindings: BTreeSet<(String, String, String)> = BTreeSet::new();

        for (id, (file, route)) in &self.offloads {
            let subject = format!("offload.{id}");
            match route {
                OffloadRoute::S3(s3) => {
                    self.validate_routing_policy(file, &subject, &s3.policy, report);
                    let key = (
                        s3.listen_host.as_str().to_string(),
                        s3.bucket.clone(),
                        s3.key_prefix.clone().unwrap_or_default(),
                    );
                    if !s3_bindings.insert(key) {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            format!(
                                "duplicate S3 route for listen_host='{}', bucket='{}', key_prefix='{}'",
                                s3.listen_host,
                                s3.bucket,
                                s3.key_prefix.as_deref().unwrap_or("")
                            ),
                        );
                    }
                }
                OffloadRoute::StorageBlock(blk) => {
                    self.validate_routing_policy(file, &subject, &blk.policy, report);
                    if blk.chunk_size.as_bytes() > blk.logical_size.as_bytes() {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            "chunk_size cannot be larger than logical_size",
                        );
                    }
                }
                OffloadRoute::StorageFile(fs_route) => {
                    self.validate_routing_policy(file, &subject, &fs_route.policy, report);
                }
                OffloadRoute::Media(media) => {
                    self.validate_routing_policy(file, &subject, &media.policy, report);
                    if let Some(seg) = &media.segment_storage {
                        let target_id = Identifier::parse(seg.offload_id()).ok();
                        match target_id.as_ref().and_then(|k| self.offloads.get(k)) {
                            Some((_, OffloadRoute::S3(_))) => {}
                            Some((_, other)) => {
                                report.error(
                                    Some(file.clone()),
                                    &subject,
                                    format!(
                                        "segment_storage '{seg}' must reference an 's3' offload route (found '{}')",
                                        other.engine_name()
                                    ),
                                );
                            }
                            None => {
                                report.error(
                                    Some(file.clone()),
                                    &subject,
                                    format!("segment_storage references unknown offload route '{seg}'"),
                                );
                            }
                        }
                    }
                }
                OffloadRoute::HttpEdge(edge) => {
                    if let Some(policy) = &edge.policy {
                        self.validate_routing_policy(file, &subject, policy, report);
                    }
                    for pref in &edge.edge_providers {
                        match pref.provider_id().and_then(|s| Identifier::parse(s).ok()) {
                            Some(pid) => match self.providers.get(&pid) {
                                Some((_, Provider::NexusWorker(w))) => {
                                    if !w.capabilities.contains(&WorkerCapability::HttpEdge) {
                                        report.error(
                                            Some(file.clone()),
                                            &subject,
                                            format!(
                                                "edge provider '{pref}' does not advertise capability 'http_edge'"
                                            ),
                                        );
                                    }
                                }
                                Some((_, Provider::S3(_))) => {
                                    report.error(
                                        Some(file.clone()),
                                        &subject,
                                        format!("edge provider '{pref}' cannot be an 's3' storage provider"),
                                    );
                                }
                                Some(_) => {}
                                None => {
                                    report.error(
                                        Some(file.clone()),
                                        &subject,
                                        format!("references unknown edge provider '{pref}'"),
                                    );
                                }
                            },
                            None => {
                                report.error(
                                    Some(file.clone()),
                                    &subject,
                                    format!("edge_providers entry '{pref}' must be a 'provider.<id>' reference"),
                                );
                            }
                        }
                    }
                    let declared_domains: BTreeSet<&str> =
                        edge.domains.iter().map(|d| d.as_str()).collect();
                    for upstream in &edge.upstreams {
                        if !declared_domains.contains(upstream.domain.as_str()) {
                            report.error(
                                Some(file.clone()),
                                &subject,
                                format!(
                                    "upstream domain '{}' is not listed in http_edge 'domains'",
                                    upstream.domain
                                ),
                            );
                        }
                    }
                }
            }
        }
    }

    fn validate_mounts_and_hooks(
        &self,
        file: &Path,
        subject: &str,
        mounts: &crate::types::MountMap<crate::manifest::MountSpec>,
        hooks: &crate::manifest::OffloadHooks,
        report: &mut ValidationReport,
    ) {
        for (path, spec) in mounts.iter() {
            if let Some(off_id) = spec.source.strip_prefix("offload.") {
                match Identifier::parse(off_id)
                    .ok()
                    .and_then(|k| self.offloads.get(&k))
                {
                    Some((_, OffloadRoute::StorageFile(_))) => {}
                    Some((_, other)) => {
                        report.error(
                            Some(file.to_path_buf()),
                            subject,
                            format!(
                                "mount '{path}' source '{}' must reference a 'storage_file' offload (found '{}')",
                                spec.source,
                                other.engine_name()
                            ),
                        );
                    }
                    None => {
                        report.error(
                            Some(file.to_path_buf()),
                            subject,
                            format!("mount '{path}' references unknown offload '{}'", spec.source),
                        );
                    }
                }
            }
        }

        if let Some(ffmpeg) = &hooks.ffmpeg_shim {
            match Identifier::parse(ffmpeg.offload_id())
                .ok()
                .and_then(|k| self.offloads.get(&k))
            {
                Some((_, OffloadRoute::Media(m))) if m.enable_ffmpeg_shim => {}
                Some((_, OffloadRoute::Media(_))) => {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        format!("offload_hooks.ffmpeg_shim references '{ffmpeg}', which has enable_ffmpeg_shim = false"),
                    );
                }
                Some((_, other)) => {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        format!(
                            "offload_hooks.ffmpeg_shim '{}' must reference a 'media' offload (found '{}')",
                            ffmpeg,
                            other.engine_name()
                        ),
                    );
                }
                None => {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        format!("offload_hooks.ffmpeg_shim references unknown offload '{ffmpeg}'"),
                    );
                }
            }
        }

        if let Some(s3) = &hooks.s3_env_inject {
            match Identifier::parse(s3.offload_id())
                .ok()
                .and_then(|k| self.offloads.get(&k))
            {
                Some((_, OffloadRoute::S3(_))) => {}
                Some((_, other)) => {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        format!(
                            "offload_hooks.s3_env_inject '{}' must reference an 's3' offload (found '{}')",
                            s3,
                            other.engine_name()
                        ),
                    );
                }
                None => {
                    report.error(
                        Some(file.to_path_buf()),
                        subject,
                        format!("offload_hooks.s3_env_inject references unknown offload '{s3}'"),
                    );
                }
            }
        }
    }

    fn validate_workloads(&self, report: &mut ValidationReport) {
        let mut seen_dns: BTreeMap<&str, &Identifier> = BTreeMap::new();

        for (id, (file, wk)) in &self.workloads {
            let subject = format!("workload.{id}");
            if let Some(dns) = wk.dns_name() {
                if let Some(other) = seen_dns.insert(dns.as_str(), id) {
                    report.error(
                        Some(file.clone()),
                        &subject,
                        format!("duplicate dns_name '{dns}' (already assigned to workload.{other})"),
                    );
                }
            }

            match wk {
                Workload::Vm(vm) => {
                    if vm.resources.vcpus == 0 {
                        report.error(Some(file.clone()), &subject, "resources.vcpus must be >= 1");
                    }
                    self.validate_mounts_and_hooks(file, &subject, &vm.mounts, &vm.offload_hooks, report);
                    for disk in &vm.disks {
                        if let Some(off_id) = disk.source.strip_prefix("offload.") {
                            match Identifier::parse(off_id)
                                .ok()
                                .and_then(|k| self.offloads.get(&k))
                            {
                                Some((_, OffloadRoute::StorageBlock(_))) => {}
                                Some((_, other)) => {
                                    report.error(
                                        Some(file.clone()),
                                        &subject,
                                        format!(
                                            "disk '{}' source '{}' must reference a 'storage_block' offload (found '{}')",
                                            disk.name,
                                            disk.source,
                                            other.engine_name()
                                        ),
                                    );
                                }
                                None => {
                                    report.error(
                                        Some(file.clone()),
                                        &subject,
                                        format!(
                                            "disk '{}' references unknown offload '{}'",
                                            disk.name, disk.source
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }
                Workload::Lxc(lxc) => {
                    if lxc.resources.vcpus == 0 {
                        report.error(Some(file.clone()), &subject, "resources.vcpus must be >= 1");
                    }
                    self.validate_mounts_and_hooks(file, &subject, &lxc.mounts, &lxc.offload_hooks, report);
                }
                Workload::Oci(oci) => {
                    if oci.resources.vcpus == 0 {
                        report.error(Some(file.clone()), &subject, "resources.vcpus must be >= 1");
                    }
                    self.validate_mounts_and_hooks(file, &subject, &oci.mounts, &oci.offload_hooks, report);
                }
                Workload::Kubernetes(k8s) => {
                    if !matches!(k8s.control_plane_nodes, 1 | 3 | 5) {
                        report.error(
                            Some(file.clone()),
                            &subject,
                            format!(
                                "control_plane_nodes must be 1, 3, or 5 for etcd quorum (got {})",
                                k8s.control_plane_nodes
                            ),
                        );
                    }
                    if let Some(edge) = &k8s.edge_offload {
                        match Identifier::parse(edge.offload_id())
                            .ok()
                            .and_then(|k| self.offloads.get(&k))
                        {
                            Some((_, OffloadRoute::HttpEdge(_))) => {}
                            Some((_, other)) => {
                                report.error(
                                    Some(file.clone()),
                                    &subject,
                                    format!(
                                        "edge_offload '{edge}' must reference an 'http_edge' offload (found '{}')",
                                        other.engine_name()
                                    ),
                                );
                            }
                            None => {
                                report.error(
                                    Some(file.clone()),
                                    &subject,
                                    format!("edge_offload references unknown offload '{edge}'"),
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

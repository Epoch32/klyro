use crate::error::KlyroError;
use crate::manifest::{
    MountSpec, OffloadHooks, OffloadRoute, OffloadsManifest, Provider, ProvidersManifest,
    RoutingMode, RoutingPolicy, WorkerCapability, Workload, WorkloadsManifest,
};
use crate::policy_expr::parse_policy_expr;
use crate::types::{Identifier, MountMap, NamedMap};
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
        match &self.file {
            Some(file) => write!(f, "[{level}] {} ({}): {}", file.display(), self.subject, self.message),
            None => write!(f, "[{level}] ({}): {}", self.subject, self.message),
        }
    }
}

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
        self.diagnostics.iter().filter(|d| d.severity == Severity::Error)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter().filter(|d| d.severity == Severity::Warning)
    }

    pub fn is_ok(&self) -> bool {
        self.errors().next().is_none()
    }

    fn push(&mut self, severity: Severity, file: &Path, subject: &str, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity,
            file: Some(file.to_path_buf()),
            subject: subject.to_string(),
            message: message.into(),
        });
    }

    fn error(&mut self, file: &Path, subject: &str, message: impl Into<String>) {
        self.push(Severity::Error, file, subject, message);
    }

    fn warn(&mut self, file: &Path, subject: &str, message: impl Into<String>) {
        self.push(Severity::Warning, file, subject, message);
    }
}

#[derive(Debug, Default)]
pub struct ConfigBundle {
    pub files: Vec<PathBuf>,
    pub providers: BTreeMap<Identifier, (PathBuf, Provider)>,
    pub offloads: BTreeMap<Identifier, (PathBuf, OffloadRoute)>,
    pub workloads: BTreeMap<Identifier, (PathBuf, Workload)>,
    pub duplicate_diagnostics: Vec<Diagnostic>,
}

fn insert_entries<T: Clone>(
    target: &mut BTreeMap<Identifier, (PathBuf, T)>,
    dups: &mut Vec<Diagnostic>,
    kind: &str,
    file: &Path,
    entries: &NamedMap<T>,
) {
    for (id, item) in entries.iter() {
        if let Some((prev, _)) = target.insert(id.clone(), (file.to_path_buf(), item.clone())) {
            dups.push(Diagnostic {
                severity: Severity::Error,
                file: Some(file.to_path_buf()),
                subject: format!("{kind}.{id}"),
                message: format!("duplicate {kind} ID (already defined in {})", prev.display()),
            });
        }
    }
}

impl ConfigBundle {
    pub fn load_paths(paths: &[PathBuf]) -> Result<Self, KlyroError> {
        let mut toml_files = Vec::new();
        for p in paths {
            if p.is_dir() {
                for entry in WalkDir::new(p).into_iter().filter_map(Result::ok) {
                    let path = entry.path();
                    let name = path.file_name().and_then(|n| n.to_str());
                    if path.is_file()
                        && path.extension().and_then(|e| e.to_str()) == Some("toml")
                        && !matches!(name, Some("Cargo.toml" | "taplo.toml"))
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

        let mut bundle = Self::default();
        for file in toml_files {
            let raw = fs::read_to_string(&file).map_err(|source| KlyroError::Io {
                path: file.clone(),
                source,
            })?;
            bundle.load_str(&file, &raw)?;
        }
        Ok(bundle)
    }

    pub fn load_in_memory(files: &[(PathBuf, String)]) -> Result<Self, KlyroError> {
        let mut bundle = Self::default();
        for (path, raw) in files {
            bundle.load_str(path, raw)?;
        }
        Ok(bundle)
    }

    fn load_str(&mut self, path: &Path, raw: &str) -> Result<(), KlyroError> {
        let parse_err = |source| KlyroError::TomlParse {
            path: path.to_path_buf(),
            source,
        };
        let table: toml::Table = toml::from_str(raw).map_err(parse_err)?;
        self.files.push(path.to_path_buf());

        if table.contains_key("provider") {
            let parsed: ProvidersManifest = toml::from_str(raw).map_err(parse_err)?;
            insert_entries(&mut self.providers, &mut self.duplicate_diagnostics, "provider", path, &parsed.provider);
        } else if table.contains_key("offload") {
            let parsed: OffloadsManifest = toml::from_str(raw).map_err(parse_err)?;
            insert_entries(&mut self.offloads, &mut self.duplicate_diagnostics, "offload", path, &parsed.offload);
        } else if table.contains_key("workload") {
            let parsed: WorkloadsManifest = toml::from_str(raw).map_err(parse_err)?;
            insert_entries(&mut self.workloads, &mut self.duplicate_diagnostics, "workload", path, &parsed.workload);
        } else {
            return Err(KlyroError::UnknownManifestKind { path: path.to_path_buf() });
        }
        Ok(())
    }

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

    fn lookup_offload<'a>(
        &'a self,
        file: &Path,
        subject: &str,
        context: &str,
        offload_ref: &str,
        expected_engine: &str,
        report: &mut ValidationReport,
    ) -> Option<&'a OffloadRoute> {
        let id = offload_ref
            .strip_prefix("offload.")
            .and_then(|s| Identifier::parse(s).ok());
        match id.and_then(|k| self.offloads.get(&k)) {
            Some((_, route)) if route.engine_name() == expected_engine => Some(route),
            Some((_, other)) => {
                report.error(
                    file,
                    subject,
                    format!(
                        "{context} '{offload_ref}' must reference a '{expected_engine}' offload (found '{}')",
                        other.engine_name()
                    ),
                );
                None
            }
            None => {
                report.error(file, subject, format!("{context} references unknown offload '{offload_ref}'"));
                None
            }
        }
    }

    fn validate_providers(&self, report: &mut ValidationReport) {
        let mut seen_tunnels: BTreeMap<&str, &Identifier> = BTreeMap::new();

        for (id, (file, prov)) in &self.providers {
            let subject = format!("provider.{id}");
            match prov {
                Provider::S3(s3) => {
                    if !s3.endpoint.starts_with("http://") && !s3.endpoint.starts_with("https://") {
                        report.error(file, &subject, format!("S3 endpoint '{}' must be http:// or https://", s3.endpoint));
                    }
                }
                Provider::KlyroWorker(w) => {
                    if w.capabilities.is_empty() {
                        report.error(file, &subject, "klyro_worker must declare at least one capability");
                    }
                    if let Some(other) = seen_tunnels.insert(w.tunnel_id.as_str(), id) {
                        report.error(file, &subject, format!("duplicate tunnel_id '{}' (used by provider.{other})", w.tunnel_id));
                    }
                }
                Provider::Provisioner(p) => {
                    if p.max_nodes < 1 {
                        report.error(file, &subject, "max_nodes must be >= 1");
                    }
                    if p.min_nodes > p.max_nodes {
                        report.error(file, &subject, format!("min_nodes ({}) exceeds max_nodes ({})", p.min_nodes, p.max_nodes));
                    }
                    if p.idle_shutdown_seconds < 30 {
                        report.error(file, &subject, "idle_shutdown_seconds must be >= 30");
                    }
                    if p.deadman_timeout_seconds < 60 {
                        report.error(file, &subject, "deadman_timeout_seconds must be >= 60");
                    }
                    if p.driver.as_str().starts_with("wasm://") && p.allowed_domains.is_empty() {
                        report.warn(file, &subject, "WASM provisioner has no allowed_domains; outbound HTTP will be blocked");
                    }
                }
                Provider::Serverless(s) => {
                    if s.driver.as_str().starts_with("wasm://") && s.allowed_domains.is_empty() {
                        report.warn(file, &subject, "WASM serverless adapter has no allowed_domains; outbound HTTP will be blocked");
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
        let mut uses_cloud = false;
        for backend in policy.referenced_backends() {
            if let Some(prov_id) = backend.provider_id() {
                uses_cloud = true;
                let exists = Identifier::parse(prov_id)
                    .ok()
                    .is_some_and(|id| self.providers.contains_key(&id));
                if !exists {
                    report.error(file, subject, format!("references unknown provider '{backend}'"));
                }
            }
        }

        match policy.monthly_budget_usd {
            Some(b) if b < 0.0 || !b.is_finite() => report.error(file, subject, "monthly_budget_usd must be >= 0"),
            None if uses_cloud => report.warn(file, subject, "route offloads to cloud without a monthly_budget_usd cap"),
            _ => {}
        }

        match policy.mode {
            RoutingMode::Pin if policy.primary.is_none() => {
                report.error(file, subject, "mode 'pin' requires 'primary'");
            }
            RoutingMode::Tier if policy.hot_backend.is_none() || policy.cold_backend.is_none() => {
                report.error(file, subject, "mode 'tier' requires both 'hot_backend' and 'cold_backend'");
            }
            RoutingMode::Spillover => {
                if policy.primary.is_none() || policy.secondary.is_none() {
                    report.error(file, subject, "mode 'spillover' requires both 'primary' and 'secondary'");
                }
                match &policy.spillover_when {
                    Some(expr) => {
                        if let Err(err) = parse_policy_expr(expr) {
                            report.error(file, subject, format!("invalid spillover_when: {err}"));
                        }
                    }
                    None if policy.policy_plugin.is_none() => {
                        report.error(file, subject, "mode 'spillover' requires 'spillover_when' or 'policy_plugin'");
                    }
                    None => {}
                }
            }
            RoutingMode::Failover | RoutingMode::LowestLatency | RoutingMode::LowestCost => {
                let has_list = policy.backends.as_ref().is_some_and(|b| !b.is_empty());
                if !has_list && (policy.primary.is_none() || policy.secondary.is_none()) {
                    report.error(file, subject, format!("mode '{:?}' requires 'backends' or primary+secondary", policy.mode));
                }
            }
            _ => {}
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
                        report.error(file, &subject, format!("duplicate S3 route for {}/{}", s3.listen_host, s3.bucket));
                    }
                }
                OffloadRoute::StorageBlock(blk) => {
                    self.validate_routing_policy(file, &subject, &blk.policy, report);
                    if blk.chunk_size.as_bytes() > blk.logical_size.as_bytes() {
                        report.error(file, &subject, "chunk_size cannot exceed logical_size");
                    }
                }
                OffloadRoute::StorageFile(fs_route) => {
                    self.validate_routing_policy(file, &subject, &fs_route.policy, report);
                }
                OffloadRoute::Media(media) => {
                    self.validate_routing_policy(file, &subject, &media.policy, report);
                    if let Some(seg) = &media.segment_storage {
                        self.lookup_offload(file, &subject, "segment_storage", seg.as_str(), "s3", report);
                    }
                }
                OffloadRoute::HttpEdge(edge) => {
                    if let Some(policy) = &edge.policy {
                        self.validate_routing_policy(file, &subject, policy, report);
                    }
                    for pref in &edge.edge_providers {
                        match pref.provider_id().and_then(|s| Identifier::parse(s).ok()) {
                            Some(pid) => match self.providers.get(&pid) {
                                Some((_, Provider::KlyroWorker(w)))
                                    if !w.capabilities.contains(&WorkerCapability::HttpEdge) =>
                                {
                                    report.error(file, &subject, format!("edge provider '{pref}' lacks 'http_edge' capability"));
                                }
                                Some((_, Provider::S3(_))) => {
                                    report.error(file, &subject, format!("edge provider '{pref}' cannot be an 's3' provider"));
                                }
                                None => report.error(file, &subject, format!("references unknown edge provider '{pref}'")),
                                _ => {}
                            },
                            None => report.error(file, &subject, format!("edge provider '{pref}' must be 'provider.<id>'")),
                        }
                    }
                    let domains: BTreeSet<&str> = edge.domains.iter().map(|d| d.as_str()).collect();
                    for upstream in &edge.upstreams {
                        if !domains.contains(upstream.domain.as_str()) {
                            report.error(file, &subject, format!("upstream domain '{}' is not listed in 'domains'", upstream.domain));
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
        vcpus: u32,
        mounts: &MountMap<MountSpec>,
        hooks: &OffloadHooks,
        report: &mut ValidationReport,
    ) {
        if vcpus == 0 {
            report.error(file, subject, "resources.vcpus must be >= 1");
        }
        for (path, spec) in mounts.iter() {
            if spec.source.starts_with("offload.") {
                self.lookup_offload(file, subject, &format!("mount '{path}'"), &spec.source, "storage_file", report);
            }
        }
        if let Some(ffmpeg) = &hooks.ffmpeg_shim {
            if let Some(OffloadRoute::Media(m)) =
                self.lookup_offload(file, subject, "offload_hooks.ffmpeg_shim", ffmpeg.as_str(), "media", report)
            {
                if !m.enable_ffmpeg_shim {
                    report.error(file, subject, format!("'{ffmpeg}' has enable_ffmpeg_shim = false"));
                }
            }
        }
        if let Some(s3) = &hooks.s3_env_inject {
            self.lookup_offload(file, subject, "offload_hooks.s3_env_inject", s3.as_str(), "s3", report);
        }
    }

    fn validate_workloads(&self, report: &mut ValidationReport) {
        let mut seen_dns: BTreeMap<&str, &Identifier> = BTreeMap::new();

        for (id, (file, wk)) in &self.workloads {
            let subject = format!("workload.{id}");
            if let Some(dns) = wk.dns_name() {
                if let Some(other) = seen_dns.insert(dns.as_str(), id) {
                    report.error(file, &subject, format!("duplicate dns_name '{dns}' (used by workload.{other})"));
                }
            }

            match wk {
                Workload::Vm(vm) => {
                    self.validate_mounts_and_hooks(file, &subject, vm.resources.vcpus, &vm.mounts, &vm.offload_hooks, report);
                    for disk in &vm.disks {
                        if disk.source.starts_with("offload.") {
                            self.lookup_offload(file, &subject, &format!("disk '{}'", disk.name), &disk.source, "storage_block", report);
                        }
                    }
                }
                Workload::Lxc(lxc) => {
                    self.validate_mounts_and_hooks(file, &subject, lxc.resources.vcpus, &lxc.mounts, &lxc.offload_hooks, report);
                }
                Workload::Oci(oci) => {
                    self.validate_mounts_and_hooks(file, &subject, oci.resources.vcpus, &oci.mounts, &oci.offload_hooks, report);
                }
                Workload::Kubernetes(k8s) => {
                    if !matches!(k8s.control_plane_nodes, 1 | 3 | 5) {
                        report.error(file, &subject, format!("control_plane_nodes must be 1, 3, or 5 (got {})", k8s.control_plane_nodes));
                    }
                    if let Some(edge) = &k8s.edge_offload {
                        self.lookup_offload(file, &subject, "edge_offload", edge.as_str(), "http_edge", report);
                    }
                }
            }
        }
    }
}

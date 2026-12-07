pub mod edge;

pub use edge::{
    CompiledEdgeModule, EdgeLimits, EdgeRequest, EdgeResponse, EdgeTemplate, EdgeWorkerHost,
    starter_templates,
};

use klyro_core::policy_expr::TelemetrySnapshot;
use klyro_offload_router::{
    BudgetState, PolicyPluginEvaluator, RouteAction, RouteDecision, RouteRequest,
};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use thiserror::Error;
use wasmtime::component::{Component, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};

pub mod policy_bindings {
    wasmtime::component::bindgen!({
        path: "../../wit/klyro-offload.wit",
        world: "policy-only-plugin",
    });
}

#[derive(Debug, Error)]
pub enum WasmHostError {
    #[error("wasmtime engine error: {0}")]
    Engine(String),

    #[error("failed to load plugin '{uri}': {message}")]
    LoadFailed { uri: String, message: String },

    #[error("plugin '{0}' is not loaded")]
    NotLoaded(String),

    #[error("outbound domain '{host}' is not permitted by plugin allowlist")]
    DomainBlocked { host: String },
}

/// Hard resource caps enforced on every sandboxed plugin invocation.
#[derive(Debug, Clone, Copy)]
pub struct PluginLimits {
    pub max_fuel: u64,
    pub max_memory_bytes: usize,
}

impl Default for PluginLimits {
    fn default() -> Self {
        Self {
            max_fuel: 5_000_000,
            max_memory_bytes: 32 * 1024 * 1024,
        }
    }
}

struct StoreState {
    limits: StoreLimits,
}

/// Validates an outbound HTTP URL's hostname against a plugin's manifest-declared `allowed_domains`.
pub fn check_allowed_domain(url: &str, allowed_domains: &[String]) -> Result<String, WasmHostError> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| WasmHostError::DomainBlocked {
            host: url.to_string(),
        })?;
    let authority = rest.split('/').next().unwrap_or("");
    let host = authority
        .split('@')
        .next_back()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();

    let permitted = !host.is_empty()
        && allowed_domains.iter().any(|allowed| {
            let pat = allowed.to_ascii_lowercase();
            if let Some(suffix) = pat.strip_prefix("*.") {
                host.ends_with(&format!(".{suffix}"))
            } else {
                host == pat
            }
        });

    if permitted {
        Ok(host)
    } else {
        Err(WasmHostError::DomainBlocked { host })
    }
}

/// Pre-compiled `wasmtime` Component Model host for sandboxed offload plugins.
#[derive(Clone)]
pub struct WasmPluginHost {
    engine: Engine,
    limits: PluginLimits,
    policy_plugins: Arc<RwLock<BTreeMap<String, policy_bindings::PolicyOnlyPluginPre<StoreState>>>>,
}

impl WasmPluginHost {
    pub fn new(limits: PluginLimits) -> Result<Self, WasmHostError> {
        let mut cfg = Config::new();
        cfg.wasm_component_model(true);
        cfg.consume_fuel(true);
        let engine = Engine::new(&cfg).map_err(|e| WasmHostError::Engine(e.to_string()))?;
        Ok(Self {
            engine,
            limits,
            policy_plugins: Arc::new(RwLock::new(BTreeMap::new())),
        })
    }

    fn new_store(&self) -> Result<Store<StoreState>, WasmHostError> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.limits.max_memory_bytes)
            .build();
        let mut store = Store::new(&self.engine, StoreState { limits });
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(self.limits.max_fuel)
            .map_err(|e| WasmHostError::Engine(e.to_string()))?;
        Ok(store)
    }

    /// Compiles a `policy-only-plugin` WASM component once and caches its `InstancePre`.
    pub fn load_policy_plugin(
        &self,
        uri: impl Into<String>,
        wasm_bytes: &[u8],
    ) -> Result<policy_bindings::exports::klyro::offload::plugin_meta::PluginInfo, WasmHostError> {
        let uri = uri.into();
        let component =
            Component::new(&self.engine, wasm_bytes).map_err(|e| WasmHostError::LoadFailed {
                uri: uri.clone(),
                message: e.to_string(),
            })?;
        let linker = Linker::new(&self.engine);
        let instance_pre =
            linker
                .instantiate_pre(&component)
                .map_err(|e| WasmHostError::LoadFailed {
                    uri: uri.clone(),
                    message: e.to_string(),
                })?;
        let typed_pre = policy_bindings::PolicyOnlyPluginPre::new(instance_pre).map_err(|e| {
            WasmHostError::LoadFailed {
                uri: uri.clone(),
                message: e.to_string(),
            }
        })?;

        let mut store = self.new_store()?;
        let instance = typed_pre
            .instantiate(&mut store)
            .map_err(|e| WasmHostError::LoadFailed {
                uri: uri.clone(),
                message: e.to_string(),
            })?;
        let info = instance
            .klyro_offload_plugin_meta()
            .call_info(&mut store)
            .map_err(|e| WasmHostError::LoadFailed {
                uri: uri.clone(),
                message: e.to_string(),
            })?;

        self.policy_plugins
            .write()
            .expect("wasm registry lock")
            .insert(uri, typed_pre);
        Ok(info)
    }

    pub fn policy_plugin_config_schema(&self, uri: &str) -> Result<String, WasmHostError> {
        let pre = self
            .policy_plugins
            .read()
            .expect("wasm registry lock")
            .get(uri)
            .cloned()
            .ok_or_else(|| WasmHostError::NotLoaded(uri.to_string()))?;
        let mut store = self.new_store()?;
        let instance = pre
            .instantiate(&mut store)
            .map_err(|e| WasmHostError::Engine(e.to_string()))?;
        instance
            .klyro_offload_plugin_meta()
            .call_config_schema(&mut store)
            .map_err(|e| WasmHostError::Engine(e.to_string()))
    }
}

impl PolicyPluginEvaluator for WasmPluginHost {
    fn evaluate_plugin(
        &self,
        plugin_uri: &str,
        req: &RouteRequest,
        metrics: &TelemetrySnapshot,
        budget: BudgetState,
    ) -> Result<RouteDecision, String> {
        let pre = self
            .policy_plugins
            .read()
            .expect("wasm registry lock")
            .get(plugin_uri)
            .cloned()
            .ok_or_else(|| format!("WASM policy plugin '{plugin_uri}' is not loaded"))?;

        let mut store = self.new_store().map_err(|e| e.to_string())?;
        let instance = pre
            .instantiate(&mut store)
            .map_err(|e| format!("failed to instantiate '{plugin_uri}': {e}"))?;

        use policy_bindings::klyro::offload::types as wit;
        let ctx = wit::RequestContext {
            route_id: req.route_id.clone(),
            engine: req.engine.clone(),
            operation: req.operation.clone(),
            content_length: req.content_length,
            headers: req.headers.clone(),
        };
        let snap = wit::MetricSnapshot {
            local_cpu_pct: metrics.local_cpu_util as f32,
            local_gpu_pct: metrics.local_gpu_util as f32,
            local_gpu_sessions: metrics.local_gpu_sessions as u32,
            local_disk_pct: metrics.local_disk_util as f32,
            monthly_spend_usd: budget.monthly_spend_usd,
            monthly_budget_usd: budget.monthly_budget_usd,
            monthly_egress_gb: budget.monthly_egress_gb,
            max_egress_gb: budget.max_egress_gb,
        };

        let decision = instance
            .klyro_offload_policy_plugin()
            .call_evaluate(&mut store, &ctx, snap)
            .map_err(|e| format!("WASM evaluation trap in '{plugin_uri}': {e}"))?;

        let action = match decision.action {
            wit::RouteAction::ExecuteLocal => RouteAction::ExecuteLocal,
            wit::RouteAction::RouteBackend => RouteAction::RouteBackend(
                decision
                    .backend_id
                    .ok_or_else(|| "plugin returned route-backend without backend-id".to_string())?,
            ),
            wit::RouteAction::Throttle => RouteAction::Throttle,
            wit::RouteAction::Reject => RouteAction::Reject,
        };

        Ok(RouteDecision {
            action,
            estimated_cost_usd: decision.estimated_cost_usd,
            budget_alert: false,
            reason: decision.reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_allowlist_blocks_ssrf_and_exfiltration() {
        let allowed = vec!["api.runpod.io".into(), "*.modal.run".into()];
        assert_eq!(
            check_allowed_domain("https://api.runpod.io/v2/run", &allowed).unwrap(),
            "api.runpod.io"
        );
        assert_eq!(
            check_allowed_domain("https://klyro--transcode.modal.run/job", &allowed).unwrap(),
            "klyro--transcode.modal.run"
        );
        // Reject exact suffix match without subdomain dot, internal IPs, and non-allowed hosts
        assert!(check_allowed_domain("https://modal.run/job", &allowed).is_err());
        assert!(check_allowed_domain("http://169.254.169.254/latest/meta-data", &allowed).is_err());
        assert!(check_allowed_domain("https://evil.example.com/steal", &allowed).is_err());
    }

    #[test]
    fn wasm_host_initializes_with_fuel_and_memory_limits() {
        let host = WasmPluginHost::new(PluginLimits::default()).unwrap();
        assert!(host.policy_plugin_config_schema("wasm://missing.wasm").is_err());
    }
}

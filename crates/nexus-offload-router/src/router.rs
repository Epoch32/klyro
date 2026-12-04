use crate::circuit::HealthTracker;
use nexus_core::manifest::{
    BudgetExceededAction, OffloadRoute, Provider, RoutingMode, RoutingPolicy,
};
use nexus_core::policy_expr::{Expr, TelemetrySnapshot, parse_policy_expr};
use nexus_core::types::ProviderRef;
use nexus_telemetry::{SpendLedger, TelemetryHandle, estimate_cost};
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RouterError {
    #[error("unknown offload route '{0}'")]
    UnknownRoute(String),

    #[error("route '{route_id}' has no routing policy")]
    MissingPolicy { route_id: String },

    #[error("invalid policy expression in route '{route_id}': {source}")]
    InvalidExpr {
        route_id: String,
        #[source]
        source: Box<nexus_core::error::NexusError>,
    },

    #[error("policy plugin '{plugin}' failed: {message}")]
    PluginFailed { plugin: String, message: String },
}

#[derive(Debug, Clone)]
pub struct RouteRequest {
    pub route_id: String,
    pub engine: String,
    pub operation: String,
    pub content_length: Option<u64>,
    pub headers: Vec<(String, String)>,
    pub estimated_compute_secs: f64,
    pub estimated_egress_bytes: u64,
    pub is_write_op: bool,
}

impl RouteRequest {
    pub fn simple(route_id: impl Into<String>, engine: impl Into<String>, operation: impl Into<String>) -> Self {
        Self {
            route_id: route_id.into(),
            engine: engine.into(),
            operation: operation.into(),
            content_length: None,
            headers: Vec::new(),
            estimated_compute_secs: 0.0,
            estimated_egress_bytes: 0,
            is_write_op: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteAction {
    ExecuteLocal,
    RouteBackend(String),
    Throttle,
    Reject,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteDecision {
    pub action: RouteAction,
    pub estimated_cost_usd: f64,
    pub budget_alert: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Copy)]
pub struct BudgetState {
    pub monthly_spend_usd: f64,
    pub monthly_budget_usd: f64,
    pub monthly_egress_gb: f64,
    pub max_egress_gb: Option<f64>,
}

/// Extension hook allowing `nexus-wasm-host` (or gRPC drivers) to evaluate custom `policy_plugin`s.
pub trait PolicyPluginEvaluator: Send + Sync {
    fn evaluate_plugin(
        &self,
        plugin_uri: &str,
        req: &RouteRequest,
        metrics: &TelemetrySnapshot,
        budget: BudgetState,
    ) -> Result<RouteDecision, String>;
}

#[derive(Debug, Clone)]
struct CompiledRoute {
    policy: RoutingPolicy,
    spillover_expr: Option<Expr>,
}

#[derive(Default)]
struct RoutingTable {
    providers: BTreeMap<String, Provider>,
    routes: BTreeMap<String, CompiledRoute>,
}

/// Lock-free-read smart offload router enforcing telemetry spillover, circuit breakers, and cost caps.
#[derive(Clone)]
pub struct OffloadRouter {
    table: Arc<RwLock<RoutingTable>>,
    telemetry: TelemetryHandle,
    ledger: SpendLedger,
    health: HealthTracker,
    plugin_host: Option<Arc<dyn PolicyPluginEvaluator>>,
}

impl OffloadRouter {
    pub fn new(telemetry: TelemetryHandle, ledger: SpendLedger, health: HealthTracker) -> Self {
        Self {
            table: Arc::new(RwLock::new(RoutingTable::default())),
            telemetry,
            ledger,
            health,
            plugin_host: None,
        }
    }

    pub fn with_plugin_host(mut self, host: Arc<dyn PolicyPluginEvaluator>) -> Self {
        self.plugin_host = Some(host);
        self
    }

    pub fn telemetry_snapshot(&self) -> TelemetrySnapshot {
        self.telemetry.snapshot()
    }

    pub fn route_usage(&self, route_id: &str) -> nexus_telemetry::RouteUsage {
        self.ledger.usage(route_id)
    }

    pub fn ledger(&self) -> &SpendLedger {
        &self.ledger
    }

    pub fn health(&self) -> &HealthTracker {
        &self.health
    }

    pub fn reload(
        &self,
        providers: BTreeMap<String, Provider>,
        offloads: BTreeMap<String, OffloadRoute>,
    ) -> Result<(), RouterError> {
        let mut routes = BTreeMap::new();
        for (id, offload) in offloads {
            let policy = match offload {
                OffloadRoute::S3(s) => Some(s.policy),
                OffloadRoute::StorageBlock(b) => Some(b.policy),
                OffloadRoute::StorageFile(f) => Some(f.policy),
                OffloadRoute::Media(m) => Some(m.policy),
                OffloadRoute::HttpEdge(e) => e.policy,
            };
            let Some(policy) = policy else {
                continue;
            };
            let spillover_expr = match &policy.spillover_when {
                Some(raw) => Some(parse_policy_expr(raw).map_err(|source| RouterError::InvalidExpr {
                    route_id: id.clone(),
                    source: Box::new(source),
                })?),
                None => None,
            };
            routes.insert(id, CompiledRoute { policy, spillover_expr });
        }

        let mut guard = self.table.write().expect("routing table lock");
        guard.providers = providers;
        guard.routes = routes;
        Ok(())
    }

    pub fn route(&self, req: &RouteRequest) -> Result<RouteDecision, RouterError> {
        let guard = self.table.read().expect("routing table lock");
        let compiled = guard
            .routes
            .get(&req.route_id)
            .ok_or_else(|| RouterError::UnknownRoute(req.route_id.clone()))?;
        let policy = &compiled.policy;

        let usage = self.ledger.usage(&req.route_id);
        let mut snap = self.telemetry.snapshot();
        if let Some(budget) = policy.monthly_budget_usd.filter(|b| *b > 0.0) {
            snap.budget_used_pct = (usage.spend_usd / budget * 100.0).min(999.0);
        }

        // Custom WASM/gRPC policy plugin overrides built-in routing heuristics if configured.
        if let (Some(plugin_uri), Some(host)) = (&policy.policy_plugin, &self.plugin_host) {
            let mut decision = host
                .evaluate_plugin(
                    plugin_uri.as_str(),
                    req,
                    &snap,
                    BudgetState {
                        monthly_spend_usd: usage.spend_usd,
                        monthly_budget_usd: policy.monthly_budget_usd.unwrap_or(f64::INFINITY),
                        monthly_egress_gb: usage.egress_gb(),
                        max_egress_gb: policy.max_egress_gb_month,
                    },
                )
                .map_err(|message| RouterError::PluginFailed {
                    plugin: plugin_uri.as_str().to_string(),
                    message,
                })?;
            // Hard budget cap still acts as a non-bypassable circuit breaker over plugin choices.
            if let RouteAction::RouteBackend(ref target) = decision.action {
                if let Some(guarded) = self.enforce_budget(policy, &usage, decision.estimated_cost_usd, req, target) {
                    decision = guarded;
                }
            }
            return Ok(decision);
        }

        let (selected, reason) = self.select_target(&guard.providers, compiled, &snap, req)?;

        if selected.is_local() {
            return Ok(RouteDecision {
                action: RouteAction::ExecuteLocal,
                estimated_cost_usd: 0.0,
                budget_alert: false,
                reason,
            });
        }

        let target_id = selected.as_str().to_string();
        let est_cost = self.estimate_backend_cost(&guard.providers, &selected, req);

        if let Some(guarded) = self.enforce_budget(policy, &usage, est_cost, req, &target_id) {
            return Ok(guarded);
        }

        Ok(RouteDecision {
            action: RouteAction::RouteBackend(target_id),
            estimated_cost_usd: est_cost,
            budget_alert: false,
            reason,
        })
    }

    fn enforce_budget(
        &self,
        policy: &RoutingPolicy,
        usage: &nexus_telemetry::RouteUsage,
        est_cost: f64,
        req: &RouteRequest,
        target_id: &str,
    ) -> Option<RouteDecision> {
        let over_usd = policy
            .monthly_budget_usd
            .is_some_and(|cap| usage.spend_usd + est_cost > cap);
        let req_egress_gb = req.estimated_egress_bytes as f64 / 1_000_000_000.0;
        let over_egress = policy
            .max_egress_gb_month
            .is_some_and(|cap| usage.egress_gb() + req_egress_gb > cap);

        if !over_usd && !over_egress {
            return None;
        }

        let cause = if over_usd {
            "monthly USD budget cap reached"
        } else {
            "monthly egress GB cap reached"
        };

        let decision = match policy.on_budget_exceeded {
            BudgetExceededAction::FallbackLocal => RouteDecision {
                action: RouteAction::ExecuteLocal,
                estimated_cost_usd: 0.0,
                budget_alert: true,
                reason: format!("{cause}; falling back to local"),
            },
            BudgetExceededAction::Throttle => RouteDecision {
                action: RouteAction::Throttle,
                estimated_cost_usd: 0.0,
                budget_alert: true,
                reason: format!("{cause}; throttling offload"),
            },
            BudgetExceededAction::Reject => RouteDecision {
                action: RouteAction::Reject,
                estimated_cost_usd: 0.0,
                budget_alert: true,
                reason: format!("{cause}; rejecting offload"),
            },
            BudgetExceededAction::AlertOnly => RouteDecision {
                action: RouteAction::RouteBackend(target_id.to_string()),
                estimated_cost_usd: est_cost,
                budget_alert: true,
                reason: format!("{cause}; continuing (alert_only)"),
            },
        };
        Some(decision)
    }

    fn select_target(
        &self,
        providers: &BTreeMap<String, Provider>,
        compiled: &CompiledRoute,
        snap: &TelemetrySnapshot,
        req: &RouteRequest,
    ) -> Result<(ProviderRef, String), RouterError> {
        let p = &compiled.policy;
        let local_default = ProviderRef::parse("local").expect("valid local ref");

        match p.mode {
            RoutingMode::Pin => {
                let target = p.primary.clone().unwrap_or(local_default);
                Ok((target, "pinned route".into()))
            }
            RoutingMode::Tier => {
                let target = p
                    .cold_backend
                    .clone()
                    .or_else(|| p.hot_backend.clone())
                    .unwrap_or(local_default);
                Ok((target, "tiered storage backend".into()))
            }
            RoutingMode::Spillover => {
                let primary = p.primary.clone().unwrap_or_else(|| local_default.clone());
                let secondary = p.secondary.clone().unwrap_or_else(|| primary.clone());
                let triggered = compiled.spillover_expr.as_ref().is_some_and(|e| e.eval(snap));
                if triggered && self.health.is_healthy(secondary.as_str()) {
                    Ok((secondary, "spillover threshold exceeded".into()))
                } else {
                    Ok((primary, "within local capacity".into()))
                }
            }
            RoutingMode::Failover => {
                let candidates = candidate_list(p);
                for c in &candidates {
                    if c.is_local() || self.health.is_healthy(c.as_str()) {
                        return Ok((c.clone(), "healthy failover target".into()));
                    }
                }
                Ok((
                    candidates.into_iter().next().unwrap_or(local_default),
                    "all failover backends degraded; trying primary".into(),
                ))
            }
            RoutingMode::LowestLatency => {
                let candidates = candidate_list(p);
                let best = candidates
                    .into_iter()
                    .filter(|c| c.is_local() || self.health.is_healthy(c.as_str()))
                    .min_by(|a, b| {
                        let la = self.effective_latency_ms(providers, a);
                        let lb = self.effective_latency_ms(providers, b);
                        la.total_cmp(&lb)
                    })
                    .unwrap_or(local_default);
                Ok((best, "lowest effective latency".into()))
            }
            RoutingMode::LowestCost => {
                let candidates = candidate_list(p);
                let best = candidates
                    .into_iter()
                    .filter(|c| c.is_local() || self.health.is_healthy(c.as_str()))
                    .min_by(|a, b| {
                        let ca = self.estimate_backend_cost(providers, a, req);
                        let cb = self.estimate_backend_cost(providers, b, req);
                        ca.total_cmp(&cb)
                    })
                    .unwrap_or(local_default);
                Ok((best, "lowest estimated cost".into()))
            }
        }
    }

    fn effective_latency_ms(&self, providers: &BTreeMap<String, Provider>, target: &ProviderRef) -> f64 {
        if target.is_local() {
            return 0.5;
        }
        let base = self.health.rtt_ms(target.as_str());
        let cold = target
            .provider_id()
            .and_then(|id| providers.get(id))
            .map(|p| match p {
                Provider::Serverless(s) => s.cold_start_ms as f64,
                _ => 0.0,
            })
            .unwrap_or(0.0);
        base + cold
    }

    fn estimate_backend_cost(
        &self,
        providers: &BTreeMap<String, Provider>,
        target: &ProviderRef,
        req: &RouteRequest,
    ) -> f64 {
        let Some(id) = target.provider_id() else {
            return 0.0;
        };
        let pricing = providers.get(id).and_then(|p| match p {
            Provider::S3(s) => s.pricing.as_ref(),
            Provider::NexusWorker(w) => w.pricing.as_ref(),
            Provider::Provisioner(pr) => pr.pricing.as_ref(),
            Provider::Serverless(sl) => sl.pricing.as_ref(),
        });
        pricing
            .map(|p| estimate_cost(p, req.estimated_compute_secs, req.estimated_egress_bytes, req.is_write_op))
            .unwrap_or(0.0)
    }
}

fn candidate_list(policy: &RoutingPolicy) -> Vec<ProviderRef> {
    if let Some(list) = &policy.backends {
        return list.clone();
    }
    [policy.primary.clone(), policy.secondary.clone()]
        .into_iter()
        .flatten()
        .collect()
}

use klyro_core::manifest::ProvisionerProvider;
use klyro_telemetry::SpendLedger;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use thiserror::Error;
use tracing::info;

#[derive(Debug, Error)]
pub enum ProvisionerError {
    #[error("unknown provisioner pool '{0}'")]
    UnknownPool(String),

    #[error("pool '{pool}' already at max_nodes ({max})")]
    MaxNodesReached { pool: String, max: u32 },

    #[error("driver error: {0}")]
    Driver(String),
}

#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub provider_id: String,
    pub region: Option<String>,
    pub bootstrap_token: String,
    pub tunnel_endpoint: String,
    pub deadman_timeout_seconds: u32,
    pub config_json: String,
}

#[derive(Debug, Clone)]
pub struct SpawnedInstance {
    pub instance_id: String,
    pub hourly_cost_usd: f64,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Driver trait implemented by WASM (`cloud-provisioner`) or gRPC cloud provisioners.
pub trait CloudProvisionerDriver: Send + Sync {
    fn spawn_worker(&self, spec: SpawnSpec) -> BoxFuture<'_, Result<SpawnedInstance, ProvisionerError>>;
    fn terminate_worker(&self, instance_id: &str) -> BoxFuture<'_, Result<(), ProvisionerError>>;
    fn health_check(&self, instance_id: &str) -> BoxFuture<'_, Result<bool, ProvisionerError>>;
}

#[derive(Debug, Clone)]
pub struct ActiveWorker {
    pub instance_id: String,
    pub provider_id: String,
    pub hourly_cost_usd: f64,
    pub spawned_at: Instant,
    pub last_activity: Instant,
}

struct PoolEntry {
    cfg: ProvisionerProvider,
    driver: Arc<dyn CloudProvisionerDriver>,
    workers: Vec<ActiveWorker>,
}

/// Manages scale-to-zero cloud worker pools with hard `max_nodes` caps and idle reaping.
#[derive(Clone)]
pub struct ProvisionerManager {
    tunnel_endpoint: String,
    ledger: SpendLedger,
    pools: Arc<RwLock<BTreeMap<String, PoolEntry>>>,
}

impl ProvisionerManager {
    pub fn new(tunnel_endpoint: impl Into<String>, ledger: SpendLedger) -> Self {
        Self {
            tunnel_endpoint: tunnel_endpoint.into(),
            ledger,
            pools: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    pub fn register_pool(
        &self,
        provider_id: impl Into<String>,
        cfg: ProvisionerProvider,
        driver: Arc<dyn CloudProvisionerDriver>,
    ) {
        self.pools.write().expect("provisioner lock").insert(
            provider_id.into(),
            PoolEntry {
                cfg,
                driver,
                workers: Vec::new(),
            },
        );
    }

    pub fn active_count(&self, provider_id: &str) -> usize {
        self.pools
            .read()
            .expect("provisioner lock")
            .get(provider_id)
            .map(|p| p.workers.len())
            .unwrap_or(0)
    }

    pub fn touch_activity(&self, provider_id: &str, instance_id: &str) {
        if let Some(pool) = self
            .pools
            .write()
            .expect("provisioner lock")
            .get_mut(provider_id)
        {
            if let Some(w) = pool.workers.iter_mut().find(|w| w.instance_id == instance_id) {
                w.last_activity = Instant::now();
            }
        }
    }

    /// Ensures at least one warm worker exists (up to `max_nodes`), returning an active instance ID.
    pub async fn acquire_worker(
        &self,
        provider_id: &str,
        bootstrap_token: impl Into<String>,
    ) -> Result<String, ProvisionerError> {
        let (driver, spec) = {
            let mut guard = self.pools.write().expect("provisioner lock");
            let pool = guard
                .get_mut(provider_id)
                .ok_or_else(|| ProvisionerError::UnknownPool(provider_id.to_string()))?;

            if let Some(existing) = pool.workers.first_mut() {
                existing.last_activity = Instant::now();
                return Ok(existing.instance_id.clone());
            }

            if pool.cfg.max_nodes == 0 {
                return Err(ProvisionerError::MaxNodesReached {
                    pool: provider_id.to_string(),
                    max: pool.cfg.max_nodes,
                });
            }

            let config_json = serde_json::to_string(&pool.cfg.config).unwrap_or_else(|_| "{}".into());
            (
                pool.driver.clone(),
                SpawnSpec {
                    provider_id: provider_id.to_string(),
                    region: pool.cfg.region.clone(),
                    bootstrap_token: bootstrap_token.into(),
                    tunnel_endpoint: self.tunnel_endpoint.clone(),
                    deadman_timeout_seconds: pool.cfg.deadman_timeout_seconds,
                    config_json,
                },
            )
        };

        let spawned = driver.spawn_worker(spec).await?;
        let now = Instant::now();
        info!(
            "provisioned ephemeral worker '{}' in pool '{provider_id}' (${:.3}/hr)",
            spawned.instance_id, spawned.hourly_cost_usd
        );

        let mut guard = self.pools.write().expect("provisioner lock");
        if let Some(pool) = guard.get_mut(provider_id) {
            pool.workers.push(ActiveWorker {
                instance_id: spawned.instance_id.clone(),
                provider_id: provider_id.to_string(),
                hourly_cost_usd: spawned.hourly_cost_usd,
                spawned_at: now,
                last_activity: now,
            });
        }
        Ok(spawned.instance_id)
    }

    /// Terminates ephemeral workers idle longer than `idle_shutdown_seconds` (preserving `min_nodes`).
    pub async fn reap_idle(&self, now: Instant) -> Result<Vec<String>, ProvisionerError> {
        let mut to_terminate = Vec::new();
        {
            let mut guard = self.pools.write().expect("provisioner lock");
            for (pool_id, pool) in guard.iter_mut() {
                let idle_limit = Duration::from_secs(pool.cfg.idle_shutdown_seconds as u64);
                let min_nodes = pool.cfg.min_nodes as usize;
                let mut remaining = pool.workers.len();
                if remaining <= min_nodes {
                    continue;
                }
                pool.workers.retain(|worker| {
                    let idle_for = now.saturating_duration_since(worker.last_activity);
                    if idle_for >= idle_limit && remaining > min_nodes {
                        remaining -= 1;
                        let runtime_secs = now.saturating_duration_since(worker.spawned_at).as_secs_f64();
                        let spend = (runtime_secs / 3600.0) * worker.hourly_cost_usd;
                        self.ledger.record(pool_id, spend, 0, runtime_secs);
                        to_terminate.push((pool.driver.clone(), worker.instance_id.clone()));
                        false
                    } else {
                        true
                    }
                });
            }
        }

        let mut terminated = Vec::new();
        for (driver, id) in to_terminate {
            driver.terminate_worker(&id).await?;
            info!("reaped idle ephemeral worker '{id}' (scale-to-zero)");
            terminated.push(id);
        }
        Ok(terminated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use klyro_core::types::{DriverUri, VaultUri};
    use std::sync::atomic::{AtomicU32, Ordering};

    struct MockDriver {
        seq: AtomicU32,
        terminated: Arc<RwLock<Vec<String>>>,
    }

    impl CloudProvisionerDriver for MockDriver {
        fn spawn_worker(&self, spec: SpawnSpec) -> BoxFuture<'_, Result<SpawnedInstance, ProvisionerError>> {
            let n = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move {
                Ok(SpawnedInstance {
                    instance_id: format!("{}-gpu-{n}", spec.provider_id),
                    hourly_cost_usd: 0.44,
                })
            })
        }

        fn terminate_worker(&self, instance_id: &str) -> BoxFuture<'_, Result<(), ProvisionerError>> {
            let id = instance_id.to_string();
            let list = self.terminated.clone();
            Box::pin(async move {
                list.write().expect("term lock").push(id);
                Ok(())
            })
        }

        fn health_check(&self, _instance_id: &str) -> BoxFuture<'_, Result<bool, ProvisionerError>> {
            Box::pin(async { Ok(true) })
        }
    }

    #[tokio::test]
    async fn scales_up_from_zero_and_reaps_idle_back_to_zero() {
        let ledger = SpendLedger::new();
        let mgr = ProvisionerManager::new("quic://home.example.com:7443", ledger.clone());
        let terminated = Arc::new(RwLock::new(Vec::new()));
        let driver = Arc::new(MockDriver {
            seq: AtomicU32::new(0),
            terminated: terminated.clone(),
        });

        mgr.register_pool(
            "runpod_gpu",
            ProvisionerProvider {
                driver: DriverUri::parse("wasm://drivers/runpod.wasm").unwrap(),
                credentials: VaultUri::parse("vault://providers/runpod").unwrap(),
                region: Some("US-TX-3".into()),
                min_nodes: 0,
                max_nodes: 2,
                idle_shutdown_seconds: 300,
                deadman_timeout_seconds: 600,
                worker_bootstrap: None,
                allowed_domains: vec!["api.runpod.io".into()],
                pricing: None,
                config: BTreeMap::new(),
            },
            driver,
        );

        assert_eq!(mgr.active_count("runpod_gpu"), 0);
        let id1 = mgr.acquire_worker("runpod_gpu", "tok-1").await.unwrap();
        assert_eq!(id1, "runpod_gpu-gpu-1");
        assert_eq!(mgr.active_count("runpod_gpu"), 1);

        // Reusing warm worker does not spawn a second node
        let id2 = mgr.acquire_worker("runpod_gpu", "tok-2").await.unwrap();
        assert_eq!(id1, id2);

        // Not idle yet at +100s
        let reaped_early = mgr
            .reap_idle(Instant::now() + Duration::from_secs(100))
            .await
            .unwrap();
        assert!(reaped_early.is_empty());

        // Past 300s idle -> scaled back to zero!
        let reaped = mgr
            .reap_idle(Instant::now() + Duration::from_secs(305))
            .await
            .unwrap();
        assert_eq!(reaped, vec!["runpod_gpu-gpu-1"]);
        assert_eq!(mgr.active_count("runpod_gpu"), 0);
        assert_eq!(terminated.read().unwrap().len(), 1);
        assert!(ledger.usage("runpod_gpu").spend_usd > 0.0);
    }

    #[tokio::test]
    async fn reap_idle_respects_per_pool_min_nodes_independently() {
        let mgr = ProvisionerManager::new("quic://home.example.com:7443", SpendLedger::new());
        let terminated = Arc::new(RwLock::new(Vec::new()));
        let driver = Arc::new(MockDriver {
            seq: AtomicU32::new(0),
            terminated: terminated.clone(),
        });
        let base_cfg = ProvisionerProvider {
            driver: DriverUri::parse("wasm://drivers/runpod.wasm").unwrap(),
            credentials: VaultUri::parse("vault://providers/runpod").unwrap(),
            region: None,
            min_nodes: 0,
            max_nodes: 2,
            idle_shutdown_seconds: 60,
            deadman_timeout_seconds: 120,
            worker_bootstrap: None,
            allowed_domains: Vec::new(),
            pricing: None,
            config: BTreeMap::new(),
        };
        mgr.register_pool("pool_a", base_cfg.clone(), driver.clone());
        mgr.register_pool(
            "pool_b",
            ProvisionerProvider { min_nodes: 1, ..base_cfg },
            driver,
        );

        mgr.acquire_worker("pool_a", "t1").await.unwrap();
        mgr.acquire_worker("pool_b", "t2").await.unwrap();

        let reaped = mgr
            .reap_idle(Instant::now() + Duration::from_secs(120))
            .await
            .unwrap();
        assert_eq!(reaped, vec!["pool_a-gpu-1"]);
        assert_eq!(mgr.active_count("pool_a"), 0);
        assert_eq!(mgr.active_count("pool_b"), 1);
    }
}

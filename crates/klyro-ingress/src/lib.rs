pub mod proxy;
pub mod tls;

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::RwLock;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone)]
pub struct IngressRoute {
    pub host: String,
    pub upstream_host: String,
    pub upstream_port: u16,
    pub require_auth: bool,
    pub wake_on_http: bool,
    pub workload_id: Option<String>,
    pub sleeping: bool,
}

#[derive(Clone, Default)]
pub struct IngressTable {
    inner: Arc<RwLock<BTreeMap<String, IngressRoute>>>,
    default_upstream: Arc<RwLock<Option<(String, u16)>>>,
}

impl IngressTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn set_default_upstream(&self, host: impl Into<String>, port: u16) {
        *self.default_upstream.write().await = Some((host.into(), port));
    }

    pub async fn replace_all(&self, routes: Vec<IngressRoute>) {
        let mut map = BTreeMap::new();
        for r in routes {
            map.insert(r.host.to_ascii_lowercase(), r);
        }
        *self.inner.write().await = map;
    }

    pub async fn get(&self, host: &str) -> Option<IngressRoute> {
        let clean = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
        if let Some(r) = self.inner.read().await.get(&clean).cloned() {
            return Some(r);
        }
        self.default_upstream
            .read()
            .await
            .as_ref()
            .map(|(uh, up)| IngressRoute {
                host: clean,
                upstream_host: uh.clone(),
                upstream_port: *up,
                require_auth: false,
                wake_on_http: false,
                workload_id: None,
                sleeping: false,
            })
    }
}

pub trait WakeHandler: Send + Sync + 'static {
    fn wake_and_wait<'a>(&'a self, route: &'a IngressRoute) -> BoxFuture<'a, Result<bool, String>>;
}

pub trait AuthVerifier: Send + Sync + 'static {
    fn verify_cookie_or_bearer(&self, cookie_header: Option<&str>, auth_header: Option<&str>) -> bool;
}

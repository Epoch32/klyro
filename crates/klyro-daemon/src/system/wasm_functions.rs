use super::now_unix_ms;
use klyro_wasm_host::{CompiledEdgeModule, EdgeLimits, EdgeRequest, EdgeResponse, EdgeWorkerHost};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WasmFunctionSpec {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub source_wat: String,
    #[serde(default)]
    pub public_edge: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub vault_bindings: BTreeMap<String, String>,
    #[serde(default)]
    pub kv: BTreeMap<String, String>,
    #[serde(default)]
    pub invocations: u64,
    #[serde(default)]
    pub avg_duration_us: u64,
    #[serde(default)]
    pub last_status: Option<u16>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub created_at_ms: u64,
    #[serde(default)]
    pub updated_at_ms: u64,
}

fn default_true() -> bool {
    true
}

#[derive(Clone)]
pub struct WasmFunctionsManager {
    store_path: PathBuf,
    host: EdgeWorkerHost,
    specs: Arc<RwLock<BTreeMap<String, WasmFunctionSpec>>>,
    compiled: Arc<RwLock<BTreeMap<String, CompiledEdgeModule>>>,
}

impl WasmFunctionsManager {
    pub fn new(data_dir: &Path) -> Self {
        let store_path = data_dir.join("wasm-functions.json");
        let host = EdgeWorkerHost::new(EdgeLimits::default()).expect("wasm edge host init");
        let loaded = fs::read_to_string(&store_path)
            .ok()
            .and_then(|s| serde_json::from_str::<BTreeMap<String, WasmFunctionSpec>>(&s).ok())
            .unwrap_or_default();
        let mut compiled = BTreeMap::new();
        for (id, spec) in &loaded {
            if let Ok(m) = host.compile(spec.source_wat.as_bytes()) {
                compiled.insert(id.clone(), m);
            }
        }
        Self {
            store_path,
            host,
            specs: Arc::new(RwLock::new(loaded)),
            compiled: Arc::new(RwLock::new(compiled)),
        }
    }

    pub fn list(&self) -> Vec<WasmFunctionSpec> {
        self.specs
            .read()
            .expect("wasm specs read")
            .values()
            .cloned()
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<WasmFunctionSpec> {
        self.specs.read().expect("wasm specs read").get(id).cloned()
    }

    pub fn upsert(&self, mut spec: WasmFunctionSpec) -> Result<WasmFunctionSpec, String> {
        let id = validate_fn_id(&spec.id)?;
        spec.id = id.clone();
        if spec.name.trim().is_empty() {
            spec.name = id.clone();
        }
        let module = self.host.compile(spec.source_wat.as_bytes())?;
        let now = now_unix_ms();
        if spec.created_at_ms == 0 {
            spec.created_at_ms = self.get(&id).map(|s| s.created_at_ms).unwrap_or(now);
        }
        spec.updated_at_ms = now;
        spec.last_error = None;

        let mut map = self.specs.write().expect("wasm specs write");
        map.insert(id.clone(), spec.clone());
        self.save_map(&map)?;
        self.compiled.write().expect("wasm compiled write").insert(id, module);
        Ok(spec)
    }

    pub fn delete(&self, id: &str) -> Result<bool, String> {
        let mut map = self.specs.write().expect("wasm specs write");
        let removed = map.remove(id).is_some();
        if removed {
            self.save_map(&map)?;
            self.compiled.write().expect("wasm compiled write").remove(id);
        }
        Ok(removed)
    }

    pub fn invoke(
        &self,
        id: &str,
        req: EdgeRequest,
        extra_env: BTreeMap<String, String>,
    ) -> Result<EdgeResponse, String> {
        let spec = self
            .get(id)
            .ok_or_else(|| format!("edge function '{id}' not found"))?;
        if !spec.enabled {
            return Err(format!("edge function '{id}' is paused"));
        }
        let module = {
            let guard = self.compiled.read().expect("wasm compiled read");
            match guard.get(id) {
                Some(m) => m.clone(),
                None => self.host.compile(spec.source_wat.as_bytes())?,
            }
        };

        let mut env = spec.env.clone();
        env.extend(extra_env);
        let res = self.host.invoke(&module, req, env, spec.kv.clone());

        let mut map = self.specs.write().expect("wasm specs write");
        if let Some(entry) = map.get_mut(id) {
            match &res {
                Ok(resp) => {
                    let prev_n = entry.invocations;
                    entry.invocations = prev_n.saturating_add(1);
                    entry.avg_duration_us = if prev_n == 0 {
                        resp.duration_us
                    } else {
                        ((entry.avg_duration_us * prev_n.min(20)) + resp.duration_us)
                            / (prev_n.min(20) + 1)
                    };
                    entry.last_status = Some(resp.status);
                    entry.last_error = None;
                    for (k, v) in &resp.kv_updates {
                        entry.kv.insert(k.clone(), v.clone());
                    }
                    let _ = self.save_map(&map);
                }
                Err(err) => {
                    entry.last_error = Some(err.clone());
                    let _ = self.save_map(&map);
                }
            }
        }
        res
    }

    fn save_map(&self, map: &BTreeMap<String, WasmFunctionSpec>) -> Result<(), String> {
        if let Some(p) = self.store_path.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
        let tmp = self.store_path.with_extension("json.tmp");
        fs::write(&tmp, body).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &self.store_path).map_err(|e| e.to_string())
    }
}

pub fn validate_fn_id(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty()
        || s.len() > 48
        || !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err("function ID must be 1–48 lowercase letters, digits, '-' or '_'".into());
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deploys_invokes_and_persists_kv_in_wasm_function() {
        let dir = std::env::temp_dir().join(format!("klyro-wasm-fn-{}", now_unix_ms()));
        let _ = fs::remove_dir_all(&dir);
        let mgr = WasmFunctionsManager::new(&dir);
        let tpl = &klyro_wasm_host::starter_templates()[2];

        mgr.upsert(WasmFunctionSpec {
            id: "ping_kv".into(),
            name: "KV Ping".into(),
            description: String::new(),
            source_wat: tpl.wat.into(),
            public_edge: true,
            enabled: true,
            env: BTreeMap::new(),
            vault_bindings: BTreeMap::new(),
            kv: BTreeMap::new(),
            invocations: 0,
            avg_duration_us: 0,
            last_status: None,
            last_error: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        })
        .unwrap();

        let resp = mgr
            .invoke("ping_kv", EdgeRequest::default(), BTreeMap::new())
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(String::from_utf8_lossy(&resp.body), "kv: seen");

        let reloaded = WasmFunctionsManager::new(&dir);
        let spec = reloaded.get("ping_kv").unwrap();
        assert_eq!(spec.invocations, 1);
        assert_eq!(spec.kv.get("last").map(String::as_str), Some("seen"));
        let _ = fs::remove_dir_all(&dir);
    }
}

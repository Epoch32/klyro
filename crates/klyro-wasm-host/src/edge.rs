use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use wasmtime::{
    Caller, Config, Engine, InstancePre, Linker, Module, Store, StoreLimits, StoreLimitsBuilder,
};

#[derive(Debug, Clone)]
pub struct EdgeLimits {
    pub max_fuel: u64,
    pub max_memory_bytes: usize,
}

impl Default for EdgeLimits {
    fn default() -> Self {
        Self {
            max_fuel: 10_000_000,
            max_memory_bytes: 16 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct EdgeRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct EdgeResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    pub duration_us: u64,
    pub fuel_consumed: u64,
    pub kv_updates: BTreeMap<String, String>,
}

struct EdgeState {
    limits: StoreLimits,
    req: EdgeRequest,
    env: BTreeMap<String, String>,
    kv: BTreeMap<String, String>,
    kv_updates: BTreeMap<String, String>,
    status: u16,
    content_type: String,
    resp_body: Vec<u8>,
}

#[derive(Clone)]
pub struct CompiledEdgeModule(InstancePre<EdgeState>);

#[derive(Clone)]
pub struct EdgeWorkerHost {
    engine: Engine,
    linker: Arc<Linker<EdgeState>>,
    limits: EdgeLimits,
}

impl EdgeWorkerHost {
    pub fn new(limits: EdgeLimits) -> Result<Self, String> {
        let mut cfg = Config::new();
        cfg.consume_fuel(true);
        let engine = Engine::new(&cfg).map_err(|e| format!("wasmtime engine init: {e}"))?;
        let mut linker: Linker<EdgeState> = Linker::new(&engine);
        bind_host_fns(&mut linker)?;
        Ok(Self {
            engine,
            linker: Arc::new(linker),
            limits,
        })
    }

    /// Compiles and pre-links raw `.wasm` bytes or WAT text into a validated `CompiledEdgeModule`.
    pub fn compile(&self, wasm_or_wat: &[u8]) -> Result<CompiledEdgeModule, String> {
        let module = Module::new(&self.engine, wasm_or_wat)
            .map_err(|e| format!("WASM/WAT compile error: {e}"))?;
        if module.get_export("handle").is_none() {
            return Err("WASM module must export a `handle` function (`(export \"handle\" ...)`)".into());
        }
        let pre = self
            .linker
            .instantiate_pre(&module)
            .map_err(|e| format!("WASM link error: {e}"))?;
        Ok(CompiledEdgeModule(pre))
    }

    pub fn invoke(
        &self,
        module: &CompiledEdgeModule,
        req: EdgeRequest,
        env: BTreeMap<String, String>,
        kv: BTreeMap<String, String>,
    ) -> Result<EdgeResponse, String> {
        let start = Instant::now();
        let limits = StoreLimitsBuilder::new()
            .memory_size(self.limits.max_memory_bytes)
            .build();
        let state = EdgeState {
            limits,
            req,
            env,
            kv,
            kv_updates: BTreeMap::new(),
            status: 200,
            content_type: "text/plain; charset=utf-8".into(),
            resp_body: Vec::new(),
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(self.limits.max_fuel)
            .map_err(|e| format!("set_fuel failed: {e}"))?;

        let instance = module
            .0
            .instantiate(&mut store)
            .map_err(|e| format!("WASM instantiate error: {e}"))?;
        let handle = instance
            .get_typed_func::<(), i32>(&mut store, "handle")
            .map_err(|e| format!("invalid `handle` signature (expected `() -> i32`): {e}"))?;

        let ret_code = handle
            .call(&mut store, ())
            .map_err(|e| format!("WASM trap: {e}"))?;

        let remaining_fuel = store.get_fuel().unwrap_or(0);
        let fuel_consumed = self.limits.max_fuel.saturating_sub(remaining_fuel);
        let duration_us = start.elapsed().as_micros() as u64;
        let data = store.into_data();
        let status = if (100..=599).contains(&ret_code) {
            ret_code as u16
        } else {
            data.status
        };

        Ok(EdgeResponse {
            status,
            content_type: data.content_type,
            body: data.resp_body,
            duration_us,
            fuel_consumed,
            kv_updates: data.kv_updates,
        })
    }
}

fn guest_slice(mem: &[u8], ptr: i32, len: i32) -> Option<&[u8]> {
    if ptr < 0 || !(0..=1_048_576).contains(&len) {
        return None;
    }
    let start = ptr as usize;
    let end = start.checked_add(len as usize)?;
    mem.get(start..end)
}

fn write_from_state(
    caller: &mut Caller<'_, EdgeState>,
    ptr: i32,
    cap: i32,
    select: impl FnOnce(&EdgeState) -> Option<&[u8]>,
) -> i32 {
    if ptr < 0 || cap <= 0 {
        return -1;
    }
    let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
        return -1;
    };
    let (mem_bytes, state) = mem.data_and_store_mut(caller);
    let Some(src) = select(state) else {
        return -1;
    };
    let n = src.len().min(cap as usize);
    let start = ptr as usize;
    let Some(dst) = mem_bytes.get_mut(start..start.saturating_add(n)) else {
        return -1;
    };
    dst.copy_from_slice(&src[..n]);
    n as i32
}

fn lookup_to_guest(
    caller: &mut Caller<'_, EdgeState>,
    k_ptr: i32,
    k_len: i32,
    out_ptr: i32,
    out_cap: i32,
    map_fn: impl FnOnce(&EdgeState) -> &BTreeMap<String, String>,
) -> i32 {
    if out_ptr < 0 || out_cap <= 0 {
        return -1;
    }
    let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
        return -1;
    };
    let (mem_bytes, state) = mem.data_and_store_mut(caller);
    let Some(k_bytes) = guest_slice(mem_bytes, k_ptr, k_len) else {
        return -1;
    };
    let Ok(key) = std::str::from_utf8(k_bytes) else {
        return -1;
    };
    let Some(val) = map_fn(state).get(key) else {
        return -1;
    };
    let n = val.len().min(out_cap as usize);
    let start = out_ptr as usize;
    let Some(dst) = mem_bytes.get_mut(start..start.saturating_add(n)) else {
        return -1;
    };
    dst.copy_from_slice(&val.as_bytes()[..n]);
    n as i32
}

fn bind_host_fns(linker: &mut Linker<EdgeState>) -> Result<(), String> {
    linker
        .func_wrap("klyro", "resp_status", |mut c: Caller<'_, EdgeState>, code: i32| {
            if (100..=599).contains(&code) {
                c.data_mut().status = code as u16;
            }
        })
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap("klyro", "resp_content_type", |mut c: Caller<'_, EdgeState>, ptr: i32, len: i32| {
            if let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) {
                let (mem_bytes, state) = mem.data_and_store_mut(&mut c);
                if let Some(bytes) = guest_slice(mem_bytes, ptr, len)
                    && let Ok(s) = std::str::from_utf8(bytes)
                {
                    state.content_type = s.to_owned();
                }
            }
        })
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap("klyro", "resp_write", |mut c: Caller<'_, EdgeState>, ptr: i32, len: i32| {
            if let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) {
                let (mem_bytes, state) = mem.data_and_store_mut(&mut c);
                if let Some(bytes) = guest_slice(mem_bytes, ptr, len)
                    && state.resp_body.len().saturating_add(bytes.len()) <= 4 * 1024 * 1024
                {
                    state.resp_body.extend_from_slice(bytes);
                }
            }
        })
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap("klyro", "req_method", |mut c: Caller<'_, EdgeState>, ptr: i32, cap: i32| -> i32 {
            write_from_state(&mut c, ptr, cap, |s| Some(s.req.method.as_bytes()))
        })
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap("klyro", "req_path", |mut c: Caller<'_, EdgeState>, ptr: i32, cap: i32| -> i32 {
            write_from_state(&mut c, ptr, cap, |s| Some(s.req.path.as_bytes()))
        })
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap("klyro", "req_body", |mut c: Caller<'_, EdgeState>, ptr: i32, cap: i32| -> i32 {
            write_from_state(&mut c, ptr, cap, |s| Some(s.req.body.as_slice()))
        })
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap(
            "klyro",
            "env_get",
            |mut c: Caller<'_, EdgeState>, k_ptr: i32, k_len: i32, out_ptr: i32, out_cap: i32| -> i32 {
                lookup_to_guest(&mut c, k_ptr, k_len, out_ptr, out_cap, |s| &s.env)
            },
        )
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap(
            "klyro",
            "kv_get",
            |mut c: Caller<'_, EdgeState>, k_ptr: i32, k_len: i32, out_ptr: i32, out_cap: i32| -> i32 {
                lookup_to_guest(&mut c, k_ptr, k_len, out_ptr, out_cap, |s| &s.kv)
            },
        )
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap(
            "klyro",
            "kv_set",
            |mut c: Caller<'_, EdgeState>, k_ptr: i32, k_len: i32, v_ptr: i32, v_len: i32| -> i32 {
                let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else {
                    return -1;
                };
                let (mem_bytes, state) = mem.data_and_store_mut(&mut c);
                let (Some(k_bytes), Some(v_bytes)) =
                    (guest_slice(mem_bytes, k_ptr, k_len), guest_slice(mem_bytes, v_ptr, v_len))
                else {
                    return -1;
                };
                let (Ok(key), Ok(val)) = (std::str::from_utf8(k_bytes), std::str::from_utf8(v_bytes))
                else {
                    return -1;
                };
                let key = key.to_owned();
                let val = val.to_owned();
                state.kv.insert(key.clone(), val.clone());
                state.kv_updates.insert(key, val);
                0
            },
        )
        .map_err(|e| e.to_string())?;

    linker
        .func_wrap("klyro", "now_ms", || -> i64 {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
        })
        .map_err(|e| e.to_string())?;

    Ok(())
}

pub struct EdgeTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub wat: &'static str,
}

pub fn starter_templates() -> &'static [EdgeTemplate] {
    &[
        EdgeTemplate {
            id: "hello_json",
            name: "Hello JSON API",
            description: "Sub-millisecond JSON health/status endpoint.",
            wat: r#"(module
  (import "klyro" "resp_content_type" (func $ct (param i32 i32)))
  (import "klyro" "resp_write" (func $write (param i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "application/json")
  (data (i32.const 32) "{\"ok\":true,\"runtime\":\"klyro-wasm-edge\",\"message\":\"Hello from WebAssembly!\"}")
  (func (export "handle") (result i32)
    (call $ct (i32.const 0) (i32.const 16))
    (call $write (i32.const 32) (i32.const 75))
    (i32.const 200)
  )
)"#,
        },
        EdgeTemplate {
            id: "echo_body",
            name: "Webhook Echo",
            description: "Reads incoming request body and echoes it back.",
            wat: r#"(module
  (import "klyro" "req_body" (func $req_body (param i32 i32) (result i32)))
  (import "klyro" "resp_write" (func $write (param i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "echo: ")
  (func (export "handle") (result i32)
    (local $n i32)
    (call $write (i32.const 0) (i32.const 6))
    (local.set $n (call $req_body (i32.const 64) (i32.const 4096)))
    (if (i32.gt_s (local.get $n) (i32.const 0))
      (then (call $write (i32.const 64) (local.get $n)))
    )
    (i32.const 200)
  )
)"#,
        },
        EdgeTemplate {
            id: "kv_store",
            name: "Persistent KV Ping",
            description: "Reads and writes the per-function persistent KV store.",
            wat: r#"(module
  (import "klyro" "kv_get" (func $kv_get (param i32 i32 i32 i32) (result i32)))
  (import "klyro" "kv_set" (func $kv_set (param i32 i32 i32 i32) (result i32)))
  (import "klyro" "resp_write" (func $write (param i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 0) "last")
  (data (i32.const 16) "seen")
  (data (i32.const 32) "kv: ")
  (func (export "handle") (result i32)
    (local $n i32)
    (drop (call $kv_set (i32.const 0) (i32.const 4) (i32.const 16) (i32.const 4)))
    (local.set $n (call $kv_get (i32.const 0) (i32.const 4) (i32.const 64) (i32.const 128)))
    (call $write (i32.const 32) (i32.const 4))
    (if (i32.gt_s (local.get $n) (i32.const 0))
      (then (call $write (i32.const 64) (local.get $n)))
    )
    (i32.const 200)
  )
)"#,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_wat_hello_json_and_kv_and_traps_infinite_loop() {
        let host = EdgeWorkerHost::new(EdgeLimits::default()).unwrap();
        let hello_mod = host.compile(starter_templates()[0].wat.as_bytes()).unwrap();
        let resp = host
            .invoke(&hello_mod, EdgeRequest::default(), BTreeMap::new(), BTreeMap::new())
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.content_type, "application/json");
        assert!(String::from_utf8_lossy(&resp.body).contains("klyro-wasm-edge"));

        let kv_mod = host.compile(starter_templates()[2].wat.as_bytes()).unwrap();
        let kv_resp = host
            .invoke(&kv_mod, EdgeRequest::default(), BTreeMap::new(), BTreeMap::new())
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&kv_resp.body), "kv: seen");
        assert_eq!(kv_resp.kv_updates.get("last").map(String::as_str), Some("seen"));

        let loop_wat = r#"(module (func (export "handle") (result i32) (loop $l (br $l)) (i32.const 200)))"#;
        let loop_mod = host.compile(loop_wat.as_bytes()).unwrap();
        let err = host
            .invoke(&loop_mod, EdgeRequest::default(), BTreeMap::new(), BTreeMap::new())
            .unwrap_err();
        assert!(err.contains("fuel") || err.contains("trap"), "unexpected err: {err}");
    }
}

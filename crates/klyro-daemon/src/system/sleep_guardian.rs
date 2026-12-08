use super::now_unix_ms;
use super::router::diagnostics::{ConntrackFlow, read_all_conntrack_flows};
use super::routes::PublishedRoute;
use crate::service::{ControlService, WorkloadOpErr};
use crate::workloads::{WorkloadState, WorkloadSummary};
use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpStream;
use tracing::{info, warn};

impl ControlService {
    /// Syncs the set of sleeping workloads with `PublishedRoutesManager` and reloads Caddy
    /// whenever any `wake_on_http` route flips between sleeping and awake.
    pub async fn sync_sleeping_routes(&self) {
        let state = self.raft.state();
        let sleeping = self.workloads.sleeping_workload_ids(&state.workloads);
        if self.routes.set_sleeping_workloads(sleeping)
            && let Err(e) = self.routes.apply_to_caddy().await
        {
            warn!(error = %e, "failed to reload Caddy after sleeping route change");
        }
    }

    pub(crate) async fn sleep_workload_op(
        &self,
        id: &str,
    ) -> Result<WorkloadSummary, WorkloadOpErr> {
        let wk = self
            .raft
            .state()
            .workloads
            .get(id)
            .cloned()
            .ok_or_else(|| WorkloadOpErr::NotFound(format!("workload '{id}' not found")))?;

        match self.workloads.sleep_workload(id, &wk).await {
            Ok(summary) => {
                self.sync_sleeping_routes().await;
                self.tasks.record_instant(
                    "workload.sleep",
                    format!("Sleep workload '{id}'"),
                    id,
                    true,
                    &summary.message,
                );
                self.tasks.notify_state_changed("workloads");
                Ok(summary)
            }
            Err(e) => {
                self.tasks.record_instant(
                    "workload.sleep",
                    format!("Sleep workload '{id}'"),
                    id,
                    false,
                    &e,
                );
                Err(WorkloadOpErr::Failed(e))
            }
        }
    }

    pub(crate) async fn wake_workload_op(
        &self,
        id: &str,
    ) -> Result<WorkloadSummary, WorkloadOpErr> {
        let wk = self
            .raft
            .state()
            .workloads
            .get(id)
            .cloned()
            .ok_or_else(|| WorkloadOpErr::NotFound(format!("workload '{id}' not found")))?;

        // Sleeping never removes static dnsmasq entries, so refresh dnsmasq asynchronously
        // instead of stalling wake latency before VM launch.
        let dns_svc = self.clone();
        tokio::spawn(async move {
            let _ = dns_svc.sync_dnsmasq().await;
        });
        match self.workloads.wake_workload(id, &wk, &self.dns_zone).await {
            Ok(summary) => {
                self.sync_sleeping_routes().await;
                self.tasks.record_instant(
                    "workload.wake",
                    format!("Wake workload '{id}'"),
                    id,
                    true,
                    &summary.message,
                );
                self.tasks.notify_state_changed("workloads");
                Ok(summary)
            }
            Err(e) => {
                self.tasks.record_instant(
                    "workload.wake",
                    format!("Wake workload '{id}'"),
                    id,
                    false,
                    &e,
                );
                Err(WorkloadOpErr::Failed(e))
            }
        }
    }

    /// Probes TCP reachability to the route's upstream and checks that Caddy has switched
    /// the route back from the wake handler.
    pub(crate) async fn is_route_upstream_ready(&self, route: &PublishedRoute) -> bool {
        let Some(ref wid) = route.workload_id else {
            return false;
        };
        if self.workloads.refresh_entry(wid).state != WorkloadState::Running {
            return false;
        }
        let target = format!("{}:{}", route.upstream_host, route.upstream_port);
        let Ok(addr) = target.parse::<SocketAddr>() else {
            // Hostname upstream: try direct connect
            return tokio::time::timeout(
                Duration::from_millis(350),
                TcpStream::connect((route.upstream_host.as_str(), route.upstream_port)),
            )
            .await
            .is_ok_and(|r| r.is_ok())
                && !self.routes.is_route_sleeping(route);
        };
        let connected = tokio::time::timeout(Duration::from_millis(350), TcpStream::connect(addr))
            .await
            .is_ok_and(|r| r.is_ok());
        connected && !self.routes.is_route_sleeping(route)
    }

    /// Ensures the route's workload is waking/awake, waits up to `timeout` for both guest
    /// TCP reachability and Caddy reload, and returns `true` once ready.
    pub(crate) async fn wake_route_and_wait(
        &self,
        route: &PublishedRoute,
        timeout: Duration,
    ) -> Result<bool, String> {
        let Some(ref wid) = route.workload_id else {
            return Err("route has no linked workload".into());
        };
        if self.is_route_upstream_ready(route).await {
            return Ok(true);
        }

        // Kick off or coalesce wake in background so returning early on browser splash
        // still finishes waking + Caddy reload without cancelling on client disconnect.
        let svc_bg = self.clone();
        let wid_bg = wid.clone();
        let mut wake_handle = tokio::spawn(async move {
            let res = svc_bg.wake_workload_op(&wid_bg).await;
            svc_bg.sync_sleeping_routes().await;
            res
        });

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Ok(done) = tokio::time::timeout(Duration::from_millis(180), &mut wake_handle).await
            {
                match done {
                    Ok(Ok(_)) => break,
                    Ok(Err(WorkloadOpErr::NotFound(m) | WorkloadOpErr::Failed(m))) => return Err(m),
                    Err(e) => return Err(format!("wake task failed: {e}")),
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(false);
            }
        }

        // Now poll upstream TCP readiness & make sure Caddy switched off `/_klyro/wake`.
        self.sync_sleeping_routes().await;
        while tokio::time::Instant::now() < deadline {
            if self.is_route_upstream_ready(route).await {
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_millis(180)).await;
        }
        Ok(false)
    }
}

/// Computes effective idle sleep timeout (max non-zero `idle_sleep_mins`) per workload ID
/// combining both enabled `wake_on_http` routes and workload-level sleep policies.
pub(crate) fn idle_timeouts_by_workload(
    routes: &[PublishedRoute],
    workload_policies: &BTreeMap<String, u32>,
) -> BTreeMap<String, u32> {
    let mut out: BTreeMap<String, u32> = workload_policies
        .iter()
        .filter(|(_, m)| **m > 0)
        .map(|(k, m)| (k.clone(), *m))
        .collect();
    for r in routes {
        if !r.enabled || !r.wake_on_http {
            continue;
        }
        let Some(wid) = r.workload_id.as_ref().filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(mins) = r.idle_sleep_mins.filter(|&m| m > 0) else {
            continue;
        };
        out.entry(wid.clone())
            .and_modify(|cur| *cur = (*cur).max(mins))
            .or_insert(mins);
    }
    out
}

fn conntrack_ips_with_active_flows(flows: &[ConntrackFlow]) -> HashSet<String> {
    let mut active = HashSet::new();
    for f in flows {
        // Ignore dead TIME_WAIT / CLOSE TCP sockets so finished HTTP requests let idle timers decay.
        if f.protocol == "tcp" && matches!(f.state.as_str(), "TIME_WAIT" | "CLOSE" | "CLOSE_WAIT") {
            continue;
        }
        if !f.src_ip.is_empty() {
            active.insert(f.src_ip.clone());
        }
        if !f.dst_ip.is_empty() {
            active.insert(f.dst_ip.clone());
        }
    }
    active
}

/// Spawns a lightweight background guardian that checks conntrack activity for workloads
/// configured with `idle_sleep_mins` and puts truly idle workloads to sleep automatically.
pub fn spawn_sleep_guardian(svc: ControlService) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(30));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let routes = svc.routes.list();
            let wk_policies = svc.workloads.all_idle_sleep_mins();
            let timeouts = idle_timeouts_by_workload(&routes, &wk_policies);
            if timeouts.is_empty() {
                continue;
            }

            let state = svc.raft.state();
            let running_targets: Vec<(String, u32, Vec<String>)> = timeouts
                .into_iter()
                .filter_map(|(wid, mins)| {
                    let wk = state.workloads.get(&wid)?;
                    if let klyro_core::manifest::Workload::Vm(vm) = wk
                        && vm.resources.memory.as_bytes() > crate::workloads::sleep::MAX_VM_SLEEP_MEMORY_BYTES
                    {
                        return None;
                    }
                    if svc.workloads.refresh_entry(&wid).state != WorkloadState::Running {
                        return None;
                    }
                    let Ok(plan) = svc.workloads.plan(&wid, wk) else {
                        return None;
                    };
                    let mut ips = vec![plan.ip.to_string()];
                    for nic in plan.extra_nics {
                        ips.push(nic.ip.to_string());
                    }
                    Some((wid, mins, ips))
                })
                .collect();

            if running_targets.is_empty() {
                continue;
            }

            let flows = read_all_conntrack_flows().await;
            let active_ips = conntrack_ips_with_active_flows(&flows);
            let now = now_unix_ms();

            for (wid, mins, ips) in running_targets {
                if ips.iter().any(|ip| active_ips.contains(ip)) {
                    svc.workloads.touch_activity(&wid);
                    continue;
                }
                let last = svc.workloads.last_activity_ms_for(&wid);
                if last == 0 {
                    svc.workloads.touch_activity(&wid);
                    continue;
                }
                let idle_ms = u64::from(mins) * 60_000;
                if now.saturating_sub(last) >= idle_ms {
                    info!(workload = %wid, idle_mins = mins, "auto-sleeping idle workload");
                    if let Err(e) = svc.sleep_workload_op(&wid).await {
                        let msg = match e {
                            WorkloadOpErr::NotFound(m) | WorkloadOpErr::Failed(m) => m,
                        };
                        warn!(workload = %wid, "auto-sleep skipped: {msg}");
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_route(host: &str, wid: Option<&str>, wake: bool, idle: Option<u32>) -> PublishedRoute {
        PublishedRoute {
            hostname: host.into(),
            workload_id: wid.map(str::to_string),
            upstream_host: "10.88.0.2".into(),
            upstream_port: 8080,
            upstream_scheme: "http".into(),
            tls_insecure_skip_verify: false,
            protect_sso: false,
            tls_internal: false,
            enabled: true,
            wake_on_http: wake,
            idle_sleep_mins: idle,
            created_at_ms: 0,
        }
    }

    #[test]
    fn idle_timeouts_takes_max_per_workload_and_ignores_disabled() {
        let routes = vec![
            test_route("a.example.com", Some("vm1"), true, Some(5)),
            test_route("b.example.com", Some("vm1"), true, Some(20)),
            test_route("c.example.com", Some("vm2"), false, Some(10)),
            PublishedRoute {
                enabled: false,
                ..test_route("d.example.com", Some("vm3"), true, Some(5))
            },
        ];
        let map = idle_timeouts_by_workload(&routes, &BTreeMap::new());
        assert_eq!(map.get("vm1"), Some(&20));
        assert!(!map.contains_key("vm2"));
        assert!(!map.contains_key("vm3"));

        let mut wk = BTreeMap::new();
        wk.insert("vm2".into(), 15);
        wk.insert("vm1".into(), 30);
        let merged = idle_timeouts_by_workload(&routes, &wk);
        assert_eq!(merged.get("vm1"), Some(&30));
        assert_eq!(merged.get("vm2"), Some(&15));
    }
}

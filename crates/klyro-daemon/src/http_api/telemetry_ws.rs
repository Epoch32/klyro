use crate::service::ControlService;
use crate::system::HostSnapshot;
use crate::system::host_manage::disk_ops::read_disk_io_stats;
use crate::system::host_manage::list_host_processes;
use axum::extract::State;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::response::IntoResponse;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const CACHE_TTL: Duration = Duration::from_millis(1500);
const TICK_STEP: Duration = Duration::from_millis(500);
const MAX_SUBSCRIPTIONS: usize = 32;

static SAMPLE_CACHE: OnceLock<Mutex<HashMap<String, (Instant, serde_json::Value)>>> =
    OnceLock::new();

fn sample_cache() -> &'static Mutex<HashMap<String, (Instant, serde_json::Value)>> {
    SAMPLE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Deserialize)]
struct ClientMsg {
    #[serde(default)]
    op: String,
    #[serde(default)]
    channels: Vec<String>,
}

pub(crate) fn channel_interval(channel: &str) -> Option<Duration> {
    if channel == "telemetry" {
        Some(Duration::from_millis(2500))
    } else if channel == "host" {
        Some(Duration::from_secs(15))
    } else if channel == "disk_io" {
        Some(Duration::from_millis(2000))
    } else if channel == "processes" {
        Some(Duration::from_secs(5))
    } else if let Some(wid) = channel.strip_prefix("workload:")
        && !wid.is_empty()
        && wid.len() <= 64
    {
        Some(Duration::from_millis(2500))
    } else {
        None
    }
}

pub(crate) fn normalize_subscriptions(raw: &[String]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for ch in raw {
        let trimmed = ch.trim();
        if channel_interval(trimmed).is_some() {
            out.insert(trimmed.to_string());
            if out.len() >= MAX_SUBSCRIPTIONS {
                break;
            }
        }
    }
    out
}

async fn collect_channel_uncached(
    svc: &ControlService,
    channel: &str,
) -> Option<serde_json::Value> {
    if channel == "telemetry" {
        let snap = svc.router.telemetry_snapshot();
        return Some(serde_json::json!({
            "cpu_util": snap.local_cpu_util,
            "ram_util": snap.local_ram_util,
            "disk_util": snap.local_disk_util,
            "gpu_util": snap.local_gpu_util,
            "gpu_sessions": snap.local_gpu_sessions,
        }));
    }
    if channel == "host" {
        let snap = tokio::task::spawn_blocking(HostSnapshot::collect).await.ok()?;
        return serde_json::to_value(snap).ok();
    }
    if channel == "disk_io" {
        let snap = tokio::task::spawn_blocking(read_disk_io_stats).await.ok()?;
        return serde_json::to_value(snap).ok();
    }
    if channel == "processes" {
        let procs = list_host_processes().await.ok()?;
        return Some(serde_json::json!({ "processes": procs }));
    }
    if let Some(wid) = channel.strip_prefix("workload:") {
        let wk = svc.raft.state().workloads.get(wid).cloned()?;
        let snap = svc.workloads.sample_metrics(wid, &wk);
        return serde_json::to_value(snap).ok();
    }
    None
}

async fn sample_channel(svc: &ControlService, channel: &str) -> Option<serde_json::Value> {
    {
        let cache = sample_cache().lock().await;
        if let Some((ts, val)) = cache.get(channel)
            && ts.elapsed() < CACHE_TTL
        {
            return Some(val.clone());
        }
    }

    let val = collect_channel_uncached(svc, channel).await?;
    let mut cache = sample_cache().lock().await;
    cache.retain(|_, (ts, _)| ts.elapsed() < Duration::from_secs(30));
    cache.insert(channel.to_string(), (Instant::now(), val.clone()));
    Some(val)
}

async fn push_due_channels<S>(
    ws_tx: &mut S,
    svc: &ControlService,
    subs: &BTreeSet<String>,
    last_sent: &mut HashMap<String, Instant>,
    force_new_only: bool,
) -> bool
where
    S: futures_util::Sink<WsMessage> + Unpin,
{
    last_sent.retain(|ch, _| subs.contains(ch));
    let now = Instant::now();
    for ch in subs {
        let Some(interval) = channel_interval(ch) else {
            continue;
        };
        let due = match last_sent.get(ch) {
            None => true,
            Some(_) if force_new_only => false,
            Some(prev) => now.saturating_duration_since(*prev) >= interval,
        };
        if !due {
            continue;
        }
        if let Some(data) = sample_channel(svc, ch).await {
            let payload = serde_json::json!({
                "channel": ch,
                "data": data,
            })
            .to_string();
            if ws_tx.send(WsMessage::Text(payload.into())).await.is_err() {
                return false;
            }
            last_sent.insert(ch.clone(), Instant::now());
        }
    }
    true
}

/// Multiplexed telemetry WebSocket (`GET /v1/telemetry/ws`). Clients send
/// `{ "op": "subscribe", "channels": ["telemetry", "host", "disk_io", "processes", "workload:<id>"] }`
/// and receive channel-scoped JSON snapshots on each channel's cadence without HTTP poll spam.
pub(crate) async fn http_telemetry_ws(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_telemetry_ws(svc, socket))
}

async fn handle_telemetry_ws(svc: ControlService, socket: WebSocket) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut subs: BTreeSet<String> = BTreeSet::new();
    let mut last_sent: HashMap<String, Instant> = HashMap::new();
    let mut ticker = tokio::time::interval(TICK_STEP);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if !subs.is_empty() && !push_due_channels(&mut ws_tx, &svc, &subs, &mut last_sent, false).await {
                    break;
                }
            }
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(WsMessage::Text(txt))) => {
                        if let Ok(msg) = serde_json::from_str::<ClientMsg>(&txt)
                            && matches!(msg.op.as_str(), "subscribe" | "set" | "")
                        {
                            subs = normalize_subscriptions(&msg.channels);
                            if !push_due_channels(&mut ws_tx, &svc, &subs, &mut last_sent, true).await {
                                break;
                            }
                        }
                    }
                    Some(Ok(WsMessage::Ping(p))) => {
                        if ws_tx.send(WsMessage::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_allowed_channels_and_cadences() {
        assert_eq!(channel_interval("telemetry"), Some(Duration::from_millis(2500)));
        assert_eq!(channel_interval("host"), Some(Duration::from_secs(15)));
        assert_eq!(channel_interval("disk_io"), Some(Duration::from_millis(2000)));
        assert_eq!(channel_interval("processes"), Some(Duration::from_secs(5)));
        assert_eq!(channel_interval("workload:vm_1"), Some(Duration::from_millis(2500)));
        assert_eq!(channel_interval("workload:"), None);
        assert_eq!(channel_interval("unknown"), None);

        let subs = normalize_subscriptions(&[
            " telemetry ".into(),
            "host".into(),
            "bad".into(),
            "workload:web".into(),
            "telemetry".into(),
        ]);
        assert_eq!(subs.len(), 3);
        assert!(subs.contains("telemetry"));
        assert!(subs.contains("host"));
        assert!(subs.contains("workload:web"));
    }
}

use crate::http_api::{ApiErr, api_err};
use crate::service::ControlService;
use crate::system::observatory::sensors::{
    PowerPricingConfig, compute_power_summary, load_power_pricing, poll_smart_plug_watts,
    sample_rapl_watts, save_power_pricing, scan_hwmon_sensors, scan_nvidia_sensors,
};
use crate::system::observatory::syslog::SyslogConfig;
use crate::system::observatory::ups::{
    UpsConfig, detect_local_ups_devices, load_ups_config, probe_ups_status, save_ups_config,
};
use axum::extract::{Query, State};
use axum::http::{StatusCode};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct HistoryQuery {
    #[serde(default = "default_range")]
    range: String,
}

fn default_range() -> String {
    "24h".to_string()
}

#[derive(Debug, Deserialize)]
struct SyslogQuery {
    search: Option<String>,
    max_severity: Option<u8>,
    host: Option<String>,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    200
}

pub(crate) fn observatory_router() -> Router<ControlService> {
    Router::new()
        .route("/v1/observatory/overview", get(http_observatory_overview))
        .route("/v1/observatory/power-config", put(http_update_power_config))
        .route("/v1/observatory/ups-config", put(http_update_ups_config))
        .route("/v1/observatory/ups/detect", post(http_detect_ups))
        .route("/v1/observatory/history", get(http_metrics_history))
        .route(
            "/v1/observatory/syslog",
            get(http_query_syslog).delete(http_clear_syslog),
        )
        .route("/v1/observatory/syslog/config", put(http_update_syslog_config))
}

async fn http_observatory_overview(
    State(svc): State<ControlService>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let mut sensors = scan_hwmon_sensors();
    let gpu_sensors = scan_nvidia_sensors().await;
    sensors.extend(gpu_sensors);

    let rapl_w = sample_rapl_watts().unwrap_or(0.0);
    if rapl_w > 0.0 {
        sensors.push(crate::system::observatory::sensors::SensorReading {
            chip: "intel-rapl".into(),
            label: "CPU Package".into(),
            kind: "power".into(),
            value: rapl_w,
            unit: "W".into(),
            high: None,
            crit: None,
        });
    }
    let sensor_watts: f64 = sensors
        .iter()
        .filter(|s| s.kind == "power")
        .map(|s| s.value)
        .sum();

    let pricing = load_power_pricing(&svc.data_dir);
    let ups_cfg = load_ups_config(&svc.data_dir);
    let ups_status = probe_ups_status(&ups_cfg).await;
    let plug_watts = if ups_status.realpower_watts.is_none() && !pricing.smart_plug_url.is_empty() {
        poll_smart_plug_watts(&pricing.smart_plug_url).await
    } else {
        None
    };
    let power = compute_power_summary(&pricing, ups_status.realpower_watts, plug_watts, sensor_watts);
    let syslog_status = svc.syslog.status();

    Ok(Json(serde_json::json!({
        "sensors": sensors,
        "power": power,
        "power_config": pricing,
        "ups": ups_status,
        "ups_config": ups_cfg,
        "syslog": syslog_status
    })))
}

async fn http_update_power_config(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<PowerPricingConfig>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let saved = save_power_pricing(&svc.data_dir, body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "power_config": saved })))
}

async fn http_update_ups_config(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<UpsConfig>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let saved = save_ups_config(&svc.data_dir, body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    let upsmon_synced = crate::system::sync_nut_upsmon(&svc.data_dir, &saved)
        .await
        .unwrap_or(false);
    let status = probe_ups_status(&saved).await;
    Ok(Json(serde_json::json!({
        "ok": true,
        "ups_config": saved,
        "ups": status,
        "upsmon_synced": upsmon_synced
    })))
}

async fn http_detect_ups(
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let res = detect_local_ups_devices().await;
    Ok(Json(serde_json::to_value(res).unwrap_or_default()))
}

async fn http_metrics_history(
    State(svc): State<ControlService>,
    Query(q): Query<HistoryQuery>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let points = svc.metrics_history.query(&q.range);
    Ok(Json(serde_json::json!({
        "range": q.range,
        "points": points
    })))
}

async fn http_query_syslog(
    State(svc): State<ControlService>,
    Query(q): Query<SyslogQuery>,
    _auth: super::RequireViewer,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let status = svc.syslog.status();
    let entries = svc.syslog.query(
        q.search.as_deref(),
        q.max_severity,
        q.host.as_deref(),
        q.limit,
    );
    Ok(Json(serde_json::json!({
        "status": status,
        "entries": entries
    })))
}

async fn http_update_syslog_config(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
    Json(body): Json<SyslogConfig>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let status = svc
        .syslog
        .update_config(body)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(serde_json::json!({ "ok": true, "status": status })))
}

async fn http_clear_syslog(
    State(svc): State<ControlService>,
    _auth: super::RequireAdmin,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.syslog.clear();
    Ok(Json(serde_json::json!({ "ok": true })))
}

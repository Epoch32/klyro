use crate::transcode::{TranscodeDecision, TranscodeDispatcher};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use klyro_engine_s3::{ObjectBackend, StoredObject};
use serde::Deserialize;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, RwLock};

const MAX_LOCAL_SEGMENTS: usize = 512;
const MAX_LOCAL_BYTES: usize = 256 * 1024 * 1024;

#[derive(Default)]
struct SegmentCache {
    entries: BTreeMap<(String, String), Bytes>,
    order: VecDeque<(String, String)>,
    total_bytes: usize,
}

impl SegmentCache {
    fn insert(&mut self, key: (String, String), bytes: Bytes) {
        if bytes.len() > MAX_LOCAL_BYTES {
            return;
        }
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.len());
        }
        while self.entries.len() >= MAX_LOCAL_SEGMENTS
            || self.total_bytes + bytes.len() > MAX_LOCAL_BYTES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.len());
            }
        }
        self.total_bytes += bytes.len();
        self.entries.insert(key.clone(), bytes);
        self.order.push_back(key);
    }

    fn remove(&mut self, key: &(String, String)) {
        if let Some(prev) = self.entries.remove(key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.len());
        }
    }
}

#[derive(Clone)]
pub struct MediaOriginState {
    pub dispatcher: Arc<TranscodeDispatcher>,
    pub cloud_segments: Option<(String, Arc<dyn ObjectBackend>)>,
    segments: Arc<RwLock<SegmentCache>>,
}

impl MediaOriginState {
    pub fn new(
        dispatcher: Arc<TranscodeDispatcher>,
        cloud_segments: Option<(String, Arc<dyn ObjectBackend>)>,
    ) -> Self {
        Self {
            dispatcher,
            cloud_segments,
            segments: Arc::new(RwLock::new(SegmentCache::default())),
        }
    }

    pub fn evict_local(&self, stream_id: &str, segment: &str) {
        self.segments
            .write()
            .expect("hls lock")
            .remove(&(stream_id.to_string(), segment.to_string()));
    }

    fn cache_local(&self, stream_id: String, segment: String, bytes: Bytes) {
        self.segments
            .write()
            .expect("hls lock")
            .insert((stream_id, segment), bytes);
    }
}

fn segment_content_type(name: &str) -> &'static str {
    if name.ends_with(".m3u8") {
        "application/vnd.apple.mpegurl"
    } else if name.ends_with(".ts") {
        "video/mp2t"
    } else if name.ends_with(".m4s") || name.ends_with(".mp4") {
        "video/iso.segment"
    } else {
        "application/octet-stream"
    }
}

async fn ingest_segment(
    State(state): State<MediaOriginState>,
    Path((stream_id, segment)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    state.cache_local(stream_id.clone(), segment.clone(), body.clone());

    if let Some((bucket, backend)) = &state.cloud_segments {
        let key = format!("hls/{stream_id}/{segment}");
        let _ = backend
            .put(
                bucket,
                &key,
                StoredObject {
                    bytes: body.to_vec(),
                    content_type: segment_content_type(&segment).into(),
                    etag: format!("\"{segment}\""),
                },
            )
            .await;
    }

    StatusCode::OK.into_response()
}

async fn get_segment(
    State(state): State<MediaOriginState>,
    Path((stream_id, segment)): Path<(String, String)>,
) -> Response {
    let ct = segment_content_type(&segment);

    if let Some(bytes) = state
        .segments
        .read()
        .expect("hls lock")
        .entries
        .get(&(stream_id.clone(), segment.clone()))
        .cloned()
    {
        return build_media_resp(bytes, ct, "local");
    }

    if let Some((bucket, backend)) = &state.cloud_segments {
        let key = format!("hls/{stream_id}/{segment}");
        if let Ok(Some(obj)) = backend.get(bucket, &key).await {
            let bytes = Bytes::from(obj.bytes);
            state.cache_local(stream_id, segment, bytes.clone());
            return build_media_resp(bytes, ct, "cloud");
        }
    }

    (StatusCode::NOT_FOUND, "stream segment not found").into_response()
}

fn build_media_resp(bytes: Bytes, content_type: &'static str, source: &'static str) -> Response {
    let mut resp = (StatusCode::OK, bytes).into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert("x-klyro-media-source", HeaderValue::from_static(source));
    resp
}

#[derive(Debug, Deserialize)]
struct PlanTranscodeBody {
    route_id: String,
    args: Vec<String>,
    #[serde(default = "default_duration")]
    estimated_duration_secs: f64,
}

fn default_duration() -> f64 {
    60.0
}

async fn plan_transcode_endpoint(
    State(state): State<MediaOriginState>,
    Json(body): Json<PlanTranscodeBody>,
) -> Result<Json<TranscodeDecision>, (StatusCode, String)> {
    state
        .dispatcher
        .plan_transcode(&body.route_id, &body.args, body.estimated_duration_secs)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}

pub fn build_media_router(state: MediaOriginState) -> Router {
    Router::new()
        .route("/ingest/{stream_id}/{segment}", put(ingest_segment))
        .route("/live/{stream_id}/{segment}", get(get_segment))
        .route("/v1/transcode/plan", post(plan_transcode_endpoint))
        .with_state(state)
}

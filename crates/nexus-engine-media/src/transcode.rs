use crate::MediaError;
use nexus_offload_router::{OffloadRouter, RouteAction, RouteRequest};
use nexus_provisioner::ProvisionerManager;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedFfmpegJob {
    pub input: Option<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub output: Option<String>,
    pub args: Vec<String>,
}

/// Extracts key transcode parameters from standard `ffmpeg` CLI arguments.
pub fn parse_ffmpeg_args(args: &[String]) -> ParsedFfmpegJob {
    let mut input = None;
    let mut video_codec = None;
    let mut audio_codec = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-i" => {
                input = args.get(i + 1).cloned();
                i += 2;
            }
            "-c:v" | "-vcodec" => {
                video_codec = args.get(i + 1).cloned();
                i += 2;
            }
            "-c:a" | "-acodec" => {
                audio_codec = args.get(i + 1).cloned();
                i += 2;
            }
            _ => i += 1,
        }
    }
    let output = args
        .last()
        .filter(|a| !a.starts_with('-'))
        .cloned();
    ParsedFfmpegJob {
        input,
        video_codec,
        audio_codec,
        output,
        args: args.to_vec(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum TranscodeDecision {
    Local {
        real_ffmpeg: String,
    },
    RemoteWorker {
        provider_id: String,
        instance_id: Option<String>,
        job_id: String,
    },
    Throttled {
        reason: String,
    },
    Rejected {
        reason: String,
    },
}

/// Routes `ffmpeg` and live stream transcodes between local GPU and ephemeral/static cloud GPU workers.
pub struct TranscodeDispatcher {
    router: OffloadRouter,
    provisioner: Option<ProvisionerManager>,
    real_ffmpeg: String,
    job_seq: AtomicU64,
}

impl TranscodeDispatcher {
    pub fn new(
        router: OffloadRouter,
        provisioner: Option<ProvisionerManager>,
        real_ffmpeg: impl Into<String>,
    ) -> Self {
        Self {
            router,
            provisioner,
            real_ffmpeg: real_ffmpeg.into(),
            job_seq: AtomicU64::new(0),
        }
    }

    pub async fn plan_transcode(
        &self,
        route_id: &str,
        ffmpeg_args: &[String],
        estimated_duration_secs: f64,
    ) -> Result<TranscodeDecision, MediaError> {
        let parsed = parse_ffmpeg_args(ffmpeg_args);
        let mut req = RouteRequest::simple(route_id, "media", "transcode");
        req.estimated_compute_secs = estimated_duration_secs;
        if let Some(codec) = parsed.video_codec {
            req.headers.push(("x-nexus-vcodec".into(), codec));
        }

        let decision = self.router.route(&req)?;
        match decision.action {
            RouteAction::ExecuteLocal => Ok(TranscodeDecision::Local {
                real_ffmpeg: self.real_ffmpeg.clone(),
            }),
            RouteAction::Throttle => Ok(TranscodeDecision::Throttled {
                reason: decision.reason,
            }),
            RouteAction::Reject => Ok(TranscodeDecision::Rejected {
                reason: decision.reason,
            }),
            RouteAction::RouteBackend(backend_id) => {
                let job_id = format!("tx-{}", self.job_seq.fetch_add(1, Ordering::SeqCst) + 1);
                let pool_name = backend_id.strip_prefix("provider.").unwrap_or(&backend_id);
                let instance_id = if let Some(prov) = &self.provisioner {
                    prov.acquire_worker(pool_name, format!("tok-{job_id}")).await.ok()
                } else {
                    None
                };
                Ok(TranscodeDecision::RemoteWorker {
                    provider_id: backend_id,
                    instance_id,
                    job_id,
                })
            }
        }
    }
}

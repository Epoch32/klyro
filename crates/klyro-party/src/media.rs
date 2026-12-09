use super::protocol::{MediaResolutionInfo, PartyMediaItem, SubtitleTrack};
use klyro_host_ops::host::binary_exists;
use serde::Deserialize;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

/// Returns free bytes available to non-root processes on the filesystem backing `dir`.
pub fn available_disk_bytes(dir: &Path) -> Result<u64, String> {
    let check_path = if dir.exists() {
        dir.to_path_buf()
    } else {
        dir.parent()
            .filter(|p| p.exists())
            .unwrap_or_else(|| Path::new("/"))
            .to_path_buf()
    };
    let cpath = CString::new(check_path.as_os_str().as_bytes())
        .map_err(|_| "invalid storage directory path".to_string())?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(cpath.as_ptr(), &mut stat) };
    if rc != 0 {
        return Err(format!(
            "failed to inspect free disk space at {}",
            check_path.display()
        ));
    }
    Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// Sanitizes an uploaded filename while preserving its extension cleanly.
pub fn sanitize_media_filename(raw: &str) -> String {
    let leaf = Path::new(raw.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("movie.mp4");
    let cleaned: String = leaf
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "movie.mp4".into()
    } else {
        trimmed.chars().take(160).collect()
    }
}

pub fn mime_for_media_filename(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("mp4" | "m4v" | "mov") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("ogg" | "ogv") => "video/ogg",
        Some("vtt") => "text/vtt; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[derive(Deserialize)]
struct FfprobeOut {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    format_name: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeStream {
    index: usize,
    codec_type: Option<String>,
    codec_name: Option<String>,
    pix_fmt: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    sample_aspect_ratio: Option<String>,
    display_aspect_ratio: Option<String>,
    r_frame_rate: Option<String>,
    tags: Option<FfprobeTags>,
}

#[derive(Deserialize)]
struct FfprobeTags {
    language: Option<String>,
    title: Option<String>,
}

fn parse_ratio_pair(raw: &str, sep: char) -> Option<(f64, f64)> {
    let (a, b) = raw.split_once(sep)?;
    let num: f64 = a.trim().parse().ok()?;
    let den: f64 = b.trim().parse().ok()?;
    if num > 0.0 && den > 0.0 {
        Some((num, den))
    } else {
        None
    }
}

fn parse_fps(raw: &str) -> f64 {
    if let Some((a, b)) = parse_ratio_pair(raw, '/') {
        ((a / b) * 1000.0).round() / 1000.0
    } else {
        raw.parse::<f64>().unwrap_or(0.0)
    }
}

fn compute_resolution_info(vs: &FfprobeStream) -> MediaResolutionInfo {
    let cw = vs.width.unwrap_or(0);
    let ch = vs.height.unwrap_or(0);
    let sar = vs
        .sample_aspect_ratio
        .as_deref()
        .filter(|s| !s.is_empty() && *s != "0:1")
        .unwrap_or("1:1")
        .to_string();
    let sar_ratio = parse_ratio_pair(&sar, ':')
        .map(|(n, d)| n / d)
        .unwrap_or(1.0);
    let dw = if cw > 0 {
        ((cw as f64) * sar_ratio).round() as u32
    } else {
        0
    };
    let dh = ch;
    let dar_ratio = vs
        .display_aspect_ratio
        .as_deref()
        .and_then(|d| parse_ratio_pair(d, ':').map(|(n, den)| n / den))
        .unwrap_or_else(|| if dw > 0 && dh > 0 { dw as f64 / dh as f64 } else { 16.0 / 9.0 });
    let dar = vs
        .display_aspect_ratio
        .clone()
        .filter(|s| !s.is_empty() && s != "0:1")
        .unwrap_or_else(|| {
            if dw > 0 && dh > 0 {
                format!("{dw}:{dh}")
            } else {
                "16:9".into()
            }
        });
    let fps = vs
        .r_frame_rate
        .as_deref()
        .map(parse_fps)
        .unwrap_or(0.0);
    MediaResolutionInfo {
        coded_width: cw,
        coded_height: ch,
        display_width: dw,
        display_height: dh,
        sar,
        dar,
        dar_ratio,
        fps,
    }
}

fn is_browser_direct_playable(
    filename: &str,
    format_name: &str,
    video_codec: &str,
    pix_fmt: &str,
    audio_codec: &str,
) -> bool {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let pix_ok = pix_fmt.is_empty() || matches!(pix_fmt, "yuv420p" | "yuvj420p" | "nv12");
    let webm_ok = ext == "webm"
        && pix_ok
        && matches!(video_codec, "vp8" | "vp9" | "av1")
        && (audio_codec.is_empty() || matches!(audio_codec, "opus" | "vorbis"));
    let mp4_container = matches!(ext.as_str(), "mp4" | "m4v" | "mov")
        && format_name.contains("mp4");
    let mp4_ok = mp4_container
        && pix_ok
        && matches!(video_codec, "h264" | "vp9" | "av1")
        && (audio_codec.is_empty() || matches!(audio_codec, "aac" | "mp3" | "opus" | "flac"));
    webm_ok || mp4_ok
}

fn is_text_subtitle_codec(codec: &str) -> bool {
    matches!(
        codec,
        "subrip" | "srt" | "ass" | "ssa" | "webvtt" | "mov_text" | "text"
    )
}

/// Probes uploaded movie metadata (`ffprobe`), extracts text subtitles to WebVTT,
/// and remuxes or transcodes non-browser-compatible formats to `.web.mp4`.
pub async fn probe_and_prepare_media<F>(
    lobby_dir: PathBuf,
    mut item: PartyMediaItem,
    mut on_update: F,
) where
    F: FnMut(PartyMediaItem) + Send,
{
    let input_path = lobby_dir.join(&item.original_file);
    if !binary_exists("ffprobe") {
        item.status = "ready".into();
        item.stream_file = item.original_file.clone();
        item.stream_mime = mime_for_media_filename(&item.original_file).into();
        item.prepare_pct = 100;
        item.status_note =
            "ffprobe not installed — serving raw file directly (install ffmpeg stack for MKV remux/resolution metadata)."
                .into();
        on_update(item);
        return;
    }

    let out = Command::new("ffprobe")
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(&input_path)
        .output()
        .await;

    let Ok(out) = out else {
        item.status = "ready".into();
        item.stream_file = item.original_file.clone();
        item.stream_mime = mime_for_media_filename(&item.original_file).into();
        item.prepare_pct = 100;
        item.status_note = "ffprobe invocation failed; serving raw upload.".into();
        on_update(item);
        return;
    };

    let Ok(parsed) = serde_json::from_slice::<FfprobeOut>(&out.stdout) else {
        item.status = "ready".into();
        item.stream_file = item.original_file.clone();
        item.stream_mime = mime_for_media_filename(&item.original_file).into();
        item.prepare_pct = 100;
        item.status_note = "Could not parse media metadata; attempting direct playback.".into();
        on_update(item);
        return;
    };

    let format_name = parsed
        .format
        .as_ref()
        .and_then(|f| f.format_name.clone())
        .unwrap_or_default()
        .to_ascii_lowercase();
    item.duration_secs = parsed
        .format
        .as_ref()
        .and_then(|f| f.duration.as_deref())
        .and_then(|d| d.parse::<f64>().ok())
        .unwrap_or(0.0);

    let mut pix_fmt = String::new();
    if let Some(vs) = parsed
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("video"))
    {
        item.video_codec = vs.codec_name.clone().unwrap_or_default().to_ascii_lowercase();
        pix_fmt = vs.pix_fmt.clone().unwrap_or_default().to_ascii_lowercase();
        item.resolution = compute_resolution_info(vs);
    }
    if let Some(aus) = parsed
        .streams
        .iter()
        .find(|s| s.codec_type.as_deref() == Some("audio"))
    {
        item.audio_codec = aus.codec_name.clone().unwrap_or_default().to_ascii_lowercase();
    }

    // Extract embedded text subtitles into WebVTT sidecar files if ffmpeg is installed.
    if binary_exists("ffmpeg") {
        let mut sub_idx = 0usize;
        for st in parsed
            .streams
            .iter()
            .filter(|s| s.codec_type.as_deref() == Some("subtitle"))
        {
            let codec = st.codec_name.as_deref().unwrap_or("").to_ascii_lowercase();
            if !is_text_subtitle_codec(&codec) {
                continue;
            }
            let vtt_name = format!("{}.sub.{sub_idx}.vtt", item.id);
            let vtt_path = lobby_dir.join(&vtt_name);
            let map_spec = format!("0:{}", st.index);
            let sub_out = Command::new("ffmpeg")
                .args(["-y", "-v", "error", "-i"])
                .arg(&input_path)
                .args(["-map", &map_spec, "-f", "webvtt"])
                .arg(&vtt_path)
                .output()
                .await;
            if sub_out.is_ok_and(|o| o.status.success()) {
                let lang = st
                    .tags
                    .as_ref()
                    .and_then(|t| t.language.clone())
                    .unwrap_or_else(|| format!("track-{}", sub_idx + 1));
                let title = st
                    .tags
                    .as_ref()
                    .and_then(|t| t.title.clone())
                    .unwrap_or_else(|| lang.clone());
                item.subtitles.push(SubtitleTrack {
                    index: sub_idx,
                    language: lang,
                    title,
                    vtt_file: vtt_name,
                });
                sub_idx += 1;
            }
        }
    }

    if is_browser_direct_playable(
        &item.original_file,
        &format_name,
        &item.video_codec,
        &pix_fmt,
        &item.audio_codec,
    ) {
        item.stream_file = item.original_file.clone();
        item.stream_mime = mime_for_media_filename(&item.original_file).into();
        item.status = "ready".into();
        item.prepare_pct = 100;
        item.status_note = "Direct browser playback ready".into();
        on_update(item);
        return;
    }

    if !binary_exists("ffmpeg") {
        item.stream_file = item.original_file.clone();
        item.stream_mime = mime_for_media_filename(&item.original_file).into();
        item.status = "ready".into();
        item.prepare_pct = 100;
        item.status_note =
            "Container/codec may require ffmpeg on host to remux (serving direct fallback).".into();
        on_update(item);
        return;
    }

    let pix_ok = pix_fmt.is_empty() || matches!(pix_fmt.as_str(), "yuv420p" | "yuvj420p" | "nv12");
    let can_copy_video = pix_ok && matches!(item.video_codec.as_str(), "h264" | "vp9" | "av1");
    let can_copy_audio = matches!(item.audio_codec.as_str(), "" | "aac" | "mp3" | "opus" | "flac");
    item.status = "transcoding".into();
    item.prepare_pct = 10;
    item.status_note = if can_copy_video {
        format!(
            "Remuxing {} ({} -> browser MP4)...",
            item.video_codec, item.audio_codec
        )
    } else {
        format!(
            "Transcoding {} -> H.264/AAC MP4 for universal browser playback...",
            item.video_codec
        )
    };
    on_update(item.clone());

    let web_name = format!("{}.web.mp4", item.id);
    let tmp_name = format!("{}.web.tmp.mp4", item.id);
    let web_path = lobby_dir.join(&web_name);
    let tmp_path = lobby_dir.join(&tmp_name);

    let mut args: Vec<String> = vec!["-y".into(), "-v".into(), "error".into(), "-i".into()];
    args.push(input_path.to_string_lossy().to_string());
    args.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0?".into()]);
    if can_copy_video {
        args.extend(["-c:v".into(), "copy".into()]);
    } else {
        args.extend([
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "veryfast".into(),
            "-crf".into(),
            "20".into(),
            "-pix_fmt".into(),
            "yuv420p".into(),
        ]);
    }
    if item.audio_codec.is_empty() {
        args.push("-an".into());
    } else if can_copy_audio {
        args.extend(["-c:a".into(), "copy".into()]);
    } else {
        args.extend([
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            "192k".into(),
            "-ac".into(),
            "2".into(),
        ]);
    }
    args.extend([
        "-movflags".into(),
        "+faststart".into(),
        "-progress".into(),
        "pipe:1".into(),
        "-nostats".into(),
    ]);
    args.push(tmp_path.to_string_lossy().to_string());

    let spawn_res = Command::new("ffmpeg")
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    match spawn_res {
        Ok(mut child) => {
            let total_us = (item.duration_secs * 1_000_000.0).max(1.0);
            let mut last_push = Instant::now();
            if let Some(stdout) = child.stdout.take() {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if let Some(raw_us) = line.strip_prefix("out_time_us=")
                        && let Ok(us) = raw_us.trim().parse::<f64>()
                    {
                        let pct = (10.0 + (us / total_us) * 88.0).clamp(10.0, 98.0) as u8;
                        if pct != item.prepare_pct && last_push.elapsed() >= Duration::from_millis(1200)
                        {
                            item.prepare_pct = pct;
                            on_update(item.clone());
                            last_push = Instant::now();
                        }
                    }
                }
            }
            let out = child.wait_with_output().await;
            match out {
                Ok(o)
                    if o.status.success()
                        && tokio::fs::rename(&tmp_path, &web_path).await.is_ok() =>
                {
                    item.stream_file = web_name;
                    item.stream_mime = "video/mp4".into();
                    item.status = "ready".into();
                    item.prepare_pct = 100;
                    item.status_note = if can_copy_video {
                        "Remuxed cleanly to browser-compatible MP4".into()
                    } else {
                        "Transcoded cleanly to H.264/AAC MP4".into()
                    };
                }
                Ok(o) => {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    item.stream_file = item.original_file.clone();
                    item.stream_mime = mime_for_media_filename(&item.original_file).into();
                    item.status = "ready".into();
                    item.prepare_pct = 100;
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    item.status_note =
                        format!("FFmpeg prep fallback ({err}); attempting direct stream.");
                }
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    item.stream_file = item.original_file.clone();
                    item.stream_mime = mime_for_media_filename(&item.original_file).into();
                    item.status = "ready".into();
                    item.prepare_pct = 100;
                    item.status_note =
                        format!("FFmpeg wait failed ({e}); attempting direct stream.");
                }
            }
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&tmp_path).await;
            item.stream_file = item.original_file.clone();
            item.stream_mime = mime_for_media_filename(&item.original_file).into();
            item.status = "ready".into();
            item.prepare_pct = 100;
            item.status_note = format!("FFmpeg spawn failed ({e}); attempting direct stream.");
        }
    }
    on_update(item);
}

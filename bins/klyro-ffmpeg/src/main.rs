use klyro_engine_media::parse_ffmpeg_args;
use std::env;
use std::process::{Command, ExitCode};

/// Drop-in replacement for `/usr/local/bin/ffmpeg` mounted into LXCs, OCI containers, and VMs.
/// Inspects `KLYRO_FFMPEG_ROUTE` and transparently execs local `ffmpeg` when local capacity allows.
fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let route = env::var("KLYRO_FFMPEG_ROUTE").unwrap_or_else(|_| "video_transcode".into());
    let real_ffmpeg = env::var("KLYRO_REAL_FFMPEG").unwrap_or_else(|_| "/usr/bin/ffmpeg".into());

    if args.first().map(String::as_str) == Some("--klyro-inspect") {
        let parsed = parse_ffmpeg_args(&args[1..]);
        let out = serde_json::json!({
            "route": route,
            "real_ffmpeg": real_ffmpeg,
            "job": parsed,
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        return ExitCode::SUCCESS;
    }

    match Command::new(&real_ffmpeg).args(&args).status() {
        Ok(status) => ExitCode::from(status.code().unwrap_or(1) as u8),
        Err(err) => {
            eprintln!("klyro-ffmpeg: failed to execute '{real_ffmpeg}' (route '{route}'): {err}");
            ExitCode::FAILURE
        }
    }
}

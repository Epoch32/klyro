//! OCI container (`containerd`) + systemd lifecycle and UDP A2S_INFO server query for game servers.

use super::{A2sStatus, GameServerRecord, server_dir};
use crate::system::TaskHub;
use crate::system::host::{resolve_binary, systemd_active};
use crate::system::progress::run_ctr_pull_with_progress;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::process::Command;

pub fn unit_name(id: &str) -> String {
    format!("klyro-game-{id}.service")
}

pub fn container_name(id: &str) -> String {
    format!("game-{id}")
}

pub fn unit_file_path(id: &str) -> PathBuf {
    PathBuf::from(format!("/etc/systemd/system/{}", unit_name(id)))
}

pub fn probe_server_state(id: &str) -> String {
    match systemd_active(&unit_name(id)).as_deref() {
        Some("active") => "running".into(),
        Some("activating") | Some("reloading") => "starting".into(),
        Some("failed") => "failed".into(),
        _ => "stopped".into(),
    }
}

pub fn render_env_file(rec: &GameServerRecord) -> String {
    let mut out = String::new();
    for (k, v) in &rec.env {
        let key = k.trim();
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            continue;
        }
        let clean_v = v.replace(['\r', '\n'], "");
        out.push_str(&format!("{key}={clean_v}\n"));
    }
    out
}

pub fn render_custom_launch_script(rec: &GameServerRecord) -> String {
    let branch_flag = if rec.steam_branch.trim().is_empty() {
        String::new()
    } else {
        format!(" -beta {}", rec.steam_branch.trim())
    };
    let launch = if rec.startup_cmd.trim().is_empty() {
        "echo '[klyro] SteamCMD install complete — set a Startup Command in Overview & Settings to launch the server.' && sleep infinity".to_string()
    } else {
        rec.startup_cmd.trim().to_string()
    };
    let escaped_launch = launch.replace('\'', "'\\''");
    format!(
        "#!/bin/sh\n\
set -e\n\
if [ \"$(id -u)\" = \"0\" ] && id steam >/dev/null 2>&1; then\n\
  mkdir -p /server/steamapps /home/steam/Steam\n\
  STEAM_UID=$(id -u steam)\n\
  if [ \"$(stat -c %u /server 2>/dev/null || echo 0)\" != \"$STEAM_UID\" ]; then\n\
    chown -R steam:steam /server 2>/dev/null || true\n\
  fi\n\
  chown -R steam:steam /home/steam/Steam /home/steam/steamcmd 2>/dev/null || true\n\
  exec su -s /bin/sh steam /klyro-launch.sh\n\
fi\n\
if [ \"$(id -un 2>/dev/null)\" = \"steam\" ]; then\n\
  export HOME=/home/steam\n\
elif [ ! -w \"${{HOME:-/}}\" ]; then\n\
  export HOME=/server/.steam-home\n\
fi\n\
mkdir -p /server/steamapps \"$HOME\"\n\
echo \"[klyro] SteamCMD AppID {appid} (user=$(id -un 2>/dev/null || echo unknown), HOME=$HOME, free=$(df -h /server | awk 'NR==2 {{print $4}}'))\"\n\
if [ -n \"$STEAM_USER\" ]; then\n\
  /home/steam/steamcmd/steamcmd.sh +force_install_dir /server +login \"$STEAM_USER\" \"$STEAM_PASS\" +app_update {appid}{branch_flag} validate +quit\n\
else\n\
  /home/steam/steamcmd/steamcmd.sh +force_install_dir /server +login anonymous +app_update {appid}{branch_flag} validate +quit\n\
fi\n\
cd /server\n\
exec /bin/sh -c '{escaped_launch}'\n",
        appid = rec.server_appid,
    )
}

pub fn render_systemd_unit(
    data_dir: &Path,
    rec: &GameServerRecord,
    ctr_bin: &Path,
) -> String {
    let sdir = server_dir(data_dir, &rec.id);
    let env_path = sdir.join("server.env");
    let log_path = sdir.join("server.log");
    let cid = container_name(&rec.id);
    let ctr = ctr_bin.display();

    let mut run_args = vec![
        format!("{ctr}"),
        "-n".into(),
        "klyro".into(),
        "run".into(),
        "--rm".into(),
        "--net-host".into(),
        "--env-file".into(),
        env_path.display().to_string(),
    ];
    if rec.mem_mib > 0 {
        run_args.push("--memory-limit".into());
        run_args.push((rec.mem_mib * 1024 * 1024).to_string());
    }
    if rec.cpus > 0 {
        // 100ms CFS period -> quota = cpus * 100_000
        run_args.push("--cpu-period".into());
        run_args.push("100000".into());
        run_args.push("--cpu-quota".into());
        run_args.push((rec.cpus as u64 * 100_000).to_string());
    }
    for m in &rec.mounts {
        let host_path = sdir.join(&m.host_subdir);
        run_args.push("--mount".into());
        run_args.push(format!(
            "type=bind,src={},dst={},options=rbind:rw",
            host_path.display(),
            m.container_path
        ));
    }
    if rec.preset_id == "custom" {
        let steam_home = sdir.join("steam-home");
        let launch_script = sdir.join("klyro-launch.sh");
        run_args.push("--mount".into());
        run_args.push(format!(
            "type=bind,src={},dst=/home/steam/Steam,options=rbind:rw",
            steam_home.display()
        ));
        run_args.push("--mount".into());
        run_args.push(format!(
            "type=bind,src={},dst=/klyro-launch.sh,options=rbind:ro",
            launch_script.display()
        ));
    }
    run_args.push(rec.oci_image.clone());
    run_args.push(cid.clone());

    if rec.preset_id == "custom" {
        run_args.push("/bin/sh".into());
        run_args.push("/klyro-launch.sh".into());
    }

    let exec_start = run_args.join(" ");
    format!(
        "[Unit]\n\
Description=Klyro Game Server: {} ({})\n\
After=network-online.target containerd.service\n\
Wants=network-online.target containerd.service\n\
StartLimitIntervalSec=120\n\
StartLimitBurst=3\n\n\
[Service]\n\
Type=simple\n\
ExecStartPre=/bin/sh -c '{ctr} -n klyro tasks kill -s SIGKILL {cid} >/dev/null 2>&1 || true; {ctr} -n klyro tasks rm -f {cid} >/dev/null 2>&1 || true; {ctr} -n klyro containers rm {cid} >/dev/null 2>&1 || true'\n\
ExecStart={exec_start}\n\
ExecStop=/bin/sh -c '{ctr} -n klyro tasks kill -s SIGTERM {cid} >/dev/null 2>&1 || true'\n\
ExecStopPost=/bin/sh -c '{ctr} -n klyro tasks rm -f {cid} >/dev/null 2>&1 || true; {ctr} -n klyro containers rm {cid} >/dev/null 2>&1 || true'\n\
TimeoutStopSec=35\n\
Restart=on-failure\n\
RestartSec=10s\n\
StandardOutput=append:{}\n\
StandardError=append:{}\n\n\
[Install]\n\
WantedBy=multi-user.target\n",
        rec.name,
        rec.game_name,
        log_path.display(),
        log_path.display()
    )
}

pub fn sync_server_files_and_unit(data_dir: &Path, rec: &GameServerRecord) -> Result<(), String> {
    let ctr_bin = resolve_binary("ctr")
        .ok_or_else(|| "containerd (ctr) is not installed — install it in Settings → Appliance Stack".to_string())?;
    let sdir = server_dir(data_dir, &rec.id);
    fs::create_dir_all(&sdir).map_err(|e| format!("mkdir {}: {e}", sdir.display()))?;
    for m in &rec.mounts {
        let p = sdir.join(&m.host_subdir);
        let existed = p.exists();
        fs::create_dir_all(&p).map_err(|e| format!("mkdir {}: {e}", p.display()))?;
        #[cfg(unix)]
        if !existed {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o777));
        }
    }
    if rec.preset_id == "custom" {
        let steam_home = sdir.join("steam-home");
        let existed = steam_home.exists();
        fs::create_dir_all(&steam_home).map_err(|e| format!("mkdir steam-home: {e}"))?;
        #[cfg(unix)]
        if !existed {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&steam_home, fs::Permissions::from_mode(0o777));
        }
        let launch_path = sdir.join("klyro-launch.sh");
        fs::write(&launch_path, render_custom_launch_script(rec))
            .map_err(|e| format!("write klyro-launch.sh: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&launch_path, fs::Permissions::from_mode(0o755));
        }
    }
    let env_path = sdir.join("server.env");
    fs::write(&env_path, render_env_file(rec)).map_err(|e| format!("write server.env: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&env_path, fs::Permissions::from_mode(0o600));
    }
    let unit = render_systemd_unit(data_dir, rec, &ctr_bin);
    fs::write(unit_file_path(&rec.id), unit).map_err(|e| format!("write systemd unit: {e}"))?;
    Ok(())
}

async fn run_systemctl(args: &[&str]) -> Result<(), String> {
    let out = Command::new("systemctl")
        .args(args)
        .output()
        .await
        .map_err(|e| format!("systemctl failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("systemctl {} exited with {}", args.join(" "), out.status)
        } else {
            stderr
        });
    }
    Ok(())
}

/// Pulls the game server's OCI image in a background task with real progress, generates the systemd unit,
/// and optionally starts the server immediately.
pub fn spawn_pull_and_prepare(
    data_dir: PathBuf,
    tasks: TaskHub,
    rec: GameServerRecord,
    auto_start: bool,
) -> String {
    let title = format!("Deploy {} ({})", rec.name, rec.game_name);
    let task_id = tasks.start_task("game.deploy", title, &rec.id);
    let tid = task_id.clone();

    tokio::spawn(async move {
        tasks.append_log(&tid, format!("$ ctr -n klyro images pull {}", rec.oci_image), None);
        if let Err(err) = run_ctr_pull_with_progress(&tasks, &tid, &rec.oci_image).await {
            tasks.append_log(&tid, err.clone(), None);
            tasks.finish_task(&tid, false, err);
            tasks.notify_state_changed("games");
            return;
        }
        if let Err(err) = sync_server_files_and_unit(&data_dir, &rec) {
            tasks.append_log(&tid, err.clone(), None);
            tasks.finish_task(&tid, false, err);
            tasks.notify_state_changed("games");
            return;
        }
        let _ = run_systemctl(&["daemon-reload"]).await;
        let unit = unit_name(&rec.id);
        if rec.autostart {
            let _ = run_systemctl(&["enable", &unit]).await;
        }
        if auto_start {
            tasks.append_log(&tid, format!("Starting {unit}…"), None);
            let _ = run_systemctl(&["reset-failed", &unit]).await;
            if let Err(err) = run_systemctl(&["start", &unit]).await {
                tasks.append_log(&tid, err.clone(), None);
                tasks.finish_task(&tid, false, err);
                tasks.notify_state_changed("games");
                return;
            }
        }
        tasks.finish_task(
            &tid,
            true,
            if auto_start {
                format!("{} deployed and started (SteamCMD downloading game files in logs)", rec.name)
            } else {
                format!("{} image pulled and ready to start", rec.name)
            },
        );
        tasks.notify_state_changed("games");
    });

    task_id
}

async fn oci_image_present(oci_image: &str) -> bool {
    let Some(ctr) = resolve_binary("ctr") else {
        return false;
    };
    let Ok(out) = Command::new(ctr)
        .args(["-n", "klyro", "images", "ls", "-q"])
        .output()
        .await
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l.trim() == oci_image)
}

pub async fn control_game_server(
    data_dir: &Path,
    tasks: &TaskHub,
    rec: &GameServerRecord,
    action: &str,
) -> Result<(String, Option<String>), String> {
    let unit = unit_name(&rec.id);
    match action {
        "start" | "restart" => {
            if !oci_image_present(&rec.oci_image).await {
                let tid = spawn_pull_and_prepare(
                    data_dir.to_path_buf(),
                    tasks.clone(),
                    rec.clone(),
                    true,
                );
                return Ok((
                    format!("Pulling {} and starting '{}'", rec.oci_image, rec.name),
                    Some(tid),
                ));
            }
            sync_server_files_and_unit(data_dir, rec)?;
            run_systemctl(&["daemon-reload"]).await?;
            let _ = run_systemctl(&["reset-failed", &unit]).await;
            if rec.autostart {
                let _ = run_systemctl(&["enable", &unit]).await;
            }
            let verb = if action == "restart" { "restart" } else { "start" };
            run_systemctl(&[verb, &unit]).await?;
            tasks.notify_state_changed("games");
            Ok((
                format!(
                    "{} '{}'",
                    if action == "restart" { "Restarted" } else { "Started" },
                    rec.name
                ),
                None,
            ))
        }
        "stop" => {
            run_systemctl(&["stop", &unit]).await?;
            tasks.notify_state_changed("games");
            Ok((format!("Stopped '{}'", rec.name), None))
        }
        "update" => {
            let was_running = probe_server_state(&rec.id) == "running";
            let tid = tasks.start_task(
                "game.update",
                format!("Update & Validate {}", rec.name),
                &rec.id,
            );
            let tid_c = tid.clone();
            let dd = data_dir.to_path_buf();
            let rec_c = rec.clone();
            let th = tasks.clone();
            tokio::spawn(async move {
                let u = unit_name(&rec_c.id);
                if was_running {
                    th.append_log(&tid_c, format!("Stopping {u} gracefully…"), None);
                    let _ = run_systemctl(&["stop", &u]).await;
                }
                th.append_log(&tid_c, format!("Pulling latest {}…", rec_c.oci_image), None);
                if let Err(err) = run_ctr_pull_with_progress(&th, &tid_c, &rec_c.oci_image).await {
                    th.finish_task(&tid_c, false, err);
                    th.notify_state_changed("games");
                    return;
                }
                if let Err(err) = sync_server_files_and_unit(&dd, &rec_c) {
                    th.finish_task(&tid_c, false, err);
                    th.notify_state_changed("games");
                    return;
                }
                let _ = run_systemctl(&["daemon-reload"]).await;
                let _ = run_systemctl(&["start", &u]).await;
                th.finish_task(
                    &tid_c,
                    true,
                    format!("Updated OCI image & started {} (SteamCMD validating files)", rec_c.name),
                );
                th.notify_state_changed("games");
            });
            Ok((format!("Updating '{}' in background", rec.name), Some(tid)))
        }
        _ => Err(format!("unsupported action '{action}'")),
    }
}

pub async fn teardown_server(data_dir: &Path, id: &str, purge_data: bool) {
    let unit = unit_name(id);
    let _ = run_systemctl(&["disable", "--now", &unit]).await;
    let _ = fs::remove_file(unit_file_path(id));
    let _ = run_systemctl(&["daemon-reload"]).await;
    if let Some(ctr) = resolve_binary("ctr") {
        let cid = container_name(id);
        let _ = Command::new(&ctr)
            .args(["-n", "klyro", "tasks", "kill", "-s", "SIGKILL", &cid])
            .output()
            .await;
        let _ = Command::new(&ctr)
            .args(["-n", "klyro", "tasks", "rm", "-f", &cid])
            .output()
            .await;
        let _ = Command::new(&ctr)
            .args(["-n", "klyro", "containers", "rm", &cid])
            .output()
            .await;
    }
    if purge_data {
        let _ = fs::remove_dir_all(server_dir(data_dir, id));
    }
}

/// Probes a running game server on `127.0.0.1:<port>` using the Steam/Source UDP A2S_INFO protocol
/// (including Valve's 0x41 challenge token handshake). Returns `None` if unreachable within 350ms.
pub async fn query_a2s_info(port: u16) -> Option<A2sStatus> {
    let sock = UdpSocket::bind("127.0.0.1:0").await.ok()?;
    sock.connect(("127.0.0.1", port)).await.ok()?;
    let req: &[u8] = b"\xFF\xFF\xFF\xFFTSource Engine Query\0";
    sock.send(req).await.ok()?;
    let mut buf = [0u8; 1400];
    let mut n = tokio::time::timeout(Duration::from_millis(350), sock.recv(&mut buf))
        .await
        .ok()?
        .ok()?;
    // Challenge response (0x41): resend query with the 4-byte challenge appended
    if n >= 9 && &buf[0..4] == b"\xFF\xFF\xFF\xFF" && buf[4] == 0x41 {
        let mut req2 = Vec::with_capacity(req.len() + 4);
        req2.extend_from_slice(req);
        req2.extend_from_slice(&buf[5..9]);
        sock.send(&req2).await.ok()?;
        n = tokio::time::timeout(Duration::from_millis(350), sock.recv(&mut buf))
            .await
            .ok()?
            .ok()?;
    }
    parse_a2s_info_packet(&buf[..n])
}

pub fn parse_a2s_info_packet(pkt: &[u8]) -> Option<A2sStatus> {
    if pkt.len() < 12 || &pkt[0..4] != b"\xFF\xFF\xFF\xFF" || pkt[4] != 0x49 {
        return None;
    }
    let mut i = 6; // skip header (4) + 0x49 (1) + protocol byte (1)
    let read_cstr = |idx: &mut usize| -> Option<String> {
        let start = *idx;
        while *idx < pkt.len() && pkt[*idx] != 0 {
            *idx += 1;
        }
        if *idx >= pkt.len() {
            return None;
        }
        let s = String::from_utf8_lossy(&pkt[start..*idx]).to_string();
        *idx += 1;
        Some(s)
    };
    let server_name = read_cstr(&mut i)?;
    let map = read_cstr(&mut i)?;
    let _folder = read_cstr(&mut i)?;
    let _game = read_cstr(&mut i)?;
    if i + 4 > pkt.len() {
        return None;
    }
    i += 2; // Steam AppID (u16 LE)
    let players = pkt[i];
    let max_players = pkt[i + 1];
    // skip bots, server_type, env, visibility, vac (5 bytes) to read version
    let version = if i + 7 < pkt.len() {
        i += 7;
        read_cstr(&mut i).unwrap_or_default()
    } else {
        String::new()
    };
    Some(A2sStatus {
        reachable: true,
        server_name,
        map,
        players,
        max_players,
        version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::games::presets::{builtin_presets, parse_steamcmd_info_json};
    use std::collections::BTreeMap;

    #[test]
    fn parses_a2s_info_and_steamcmd_metadata_and_renders_unit() {
        // Synthetic A2S_INFO packet
        let mut pkt = vec![0xFF, 0xFF, 0xFF, 0xFF, 0x49, 17];
        pkt.extend_from_slice(b"Klyro Valheim\0Midgard\0valheim\0Valheim\0");
        pkt.extend_from_slice(&[0x00, 0x00, 4, 10, 0, b'd', b'l', 1, 1]);
        pkt.extend_from_slice(b"0.219.16\0");
        let a2s = parse_a2s_info_packet(&pkt).expect("valid a2s");
        assert_eq!(a2s.server_name, "Klyro Valheim");
        assert_eq!(a2s.map, "Midgard");
        assert_eq!(a2s.players, 4);
        assert_eq!(a2s.max_players, 10);
        assert_eq!(a2s.version, "0.219.16");

        // SteamCMD metadata JSON with parent game appid
        let sample = br#"{"data":{"2394010":{"common":{"name":"Palworld Dedicated Server","type":"Tool","parent":"1623730"}}}}"#;
        let info = parse_steamcmd_info_json(2394010, sample).unwrap();
        assert_eq!(info.parent_appid, 1623730);
        assert!(info.artwork.header_url.contains("/1623730/header.jpg"));

        // Presets + systemd unit rendering
        let presets = builtin_presets();
        assert_eq!(presets.len(), 5);
        let pal = presets.into_iter().find(|p| p.id == "palworld").unwrap();
        let mut env = BTreeMap::new();
        env.insert("SERVER_NAME".into(), "Test Pal".into());
        let rec = GameServerRecord {
            id: "pal-main".into(),
            name: "Main Palworld".into(),
            preset_id: pal.id,
            game_name: pal.name,
            game_appid: pal.game_appid,
            server_appid: pal.server_appid,
            oci_image: pal.oci_image,
            runtime_badge: pal.runtime_badge,
            cpus: 4,
            mem_mib: 16384,
            ports: pal.ports,
            mounts: pal.mounts,
            env,
            startup_cmd: String::new(),
            steam_branch: String::new(),
            autostart: true,
            created_at_ms: 1,
        };
        let unit = render_systemd_unit(Path::new("/var/lib/klyro"), &rec, Path::new("/usr/bin/ctr"));
        assert!(unit.contains("--net-host"));
        assert!(unit.contains("--env-file /var/lib/klyro/games/pal-main/server.env"));
        assert!(unit.contains("dst=/palworld"));
    }
}

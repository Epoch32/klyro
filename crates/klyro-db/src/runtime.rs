//! OCI container (`containerd`) + systemd lifecycle, Cluster PKI TLS, and health probing for managed databases.

use crate::{DbEngine, DbHealthStatus, DbInstanceRecord, DbStorageBackend, instance_dir, resolve_client_host};
use klyro_host_ops::TaskHub;
use klyro_host_ops::host::{resolve_binary, systemd_active};
use klyro_host_ops::progress::run_ctr_pull_with_progress;
use klyro_vault::ClusterCa;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::process::Command;

pub fn unit_name(id: &str) -> String {
    format!("klyro-db-{id}.service")
}

pub fn container_name(id: &str) -> String {
    format!("db-{id}")
}

pub fn unit_file_path(id: &str) -> PathBuf {
    PathBuf::from(format!("/etc/systemd/system/{}", unit_name(id)))
}

pub fn probe_db_state(id: &str) -> String {
    match systemd_active(&unit_name(id)).as_deref() {
        Some("active") => "running".into(),
        Some("activating") | Some("reloading") => "starting".into(),
        Some("failed") => "failed".into(),
        _ => "stopped".into(),
    }
}

#[cfg(unix)]
fn set_file_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path, _mode: u32) {}

pub fn ensure_tls_certs(data_dir: &Path, rec: &DbInstanceRecord) -> Result<PathBuf, String> {
    let pki_dir = data_dir.join("pki");
    let ca = ClusterCa::load_or_create(&pki_dir, "klyro")
        .map_err(|e| format!("failed to load cluster CA: {e}"))?;
    let mut sans = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        format!("{}.klyro.local", rec.id),
    ];
    let bind = rec.host_bind.trim();
    if !bind.is_empty() && bind != "0.0.0.0" && bind != "::" && !sans.iter().any(|s| s == bind) {
        sans.push(bind.to_string());
    }
    let issued = ca
        .issue_server_cert(&rec.id, sans)
        .map_err(|e| format!("failed to issue DB TLS certificate: {e}"))?;

    let tls_dir = instance_dir(data_dir, &rec.id).join("tls");
    fs::create_dir_all(&tls_dir).map_err(|e| format!("mkdir {}: {e}", tls_dir.display()))?;
    let ca_path = tls_dir.join("ca.crt");
    let cert_path = tls_dir.join("server.crt");
    let key_path = tls_dir.join("server.key");

    fs::write(&ca_path, ca.cert_pem()).map_err(|e| format!("write ca.crt: {e}"))?;
    fs::write(&cert_path, &issued.cert_pem).map_err(|e| format!("write server.crt: {e}"))?;
    fs::write(&key_path, &issued.key_pem).map_err(|e| format!("write server.key: {e}"))?;
    set_file_mode(&ca_path, 0o644);
    set_file_mode(&cert_path, 0o644);
    set_file_mode(&key_path, 0o600);
    Ok(tls_dir)
}

pub fn render_env_file(rec: &DbInstanceRecord, password: &str) -> String {
    let clean_pw = password.replace(['\r', '\n'], "");
    match rec.engine {
        DbEngine::Postgres => format!(
            "POSTGRES_USER={}\nPOSTGRES_PASSWORD={clean_pw}\nPOSTGRES_DB={}\nPGDATA=/var/lib/postgresql/data/pgdata\n",
            rec.username, rec.database
        ),
        DbEngine::Mariadb => format!(
            "MARIADB_ROOT_PASSWORD={clean_pw}\nMARIADB_USER={}\nMARIADB_PASSWORD={clean_pw}\nMARIADB_DATABASE={}\n",
            rec.username, rec.database
        ),
        DbEngine::Valkey => format!("VALKEY_PORT={}\n", rec.port),
    }
}

pub fn render_valkey_conf(rec: &DbInstanceRecord, password: &str) -> String {
    let clean_pw = password.replace(['\r', '\n'], "");
    let policy = if rec.maxmemory_policy.trim().is_empty() {
        "allkeys-lru"
    } else {
        rec.maxmemory_policy.trim()
    };
    let mut lines = vec![
        format!("bind {}", rec.host_bind),
        "dir /data".to_string(),
        "appendonly yes".to_string(),
        format!("maxmemory-policy {policy}"),
        format!("requirepass {clean_pw}"),
    ];
    if rec.mem_mib > 0 {
        let cap_mib = (rec.mem_mib * 80) / 100;
        if cap_mib > 0 {
            lines.push(format!("maxmemory {cap_mib}mb"));
        }
    }
    if rec.tls_enabled {
        lines.push("port 0".to_string());
        lines.push(format!("tls-port {}", rec.port));
        lines.push("tls-cert-file /etc/klyro-tls/server.crt".to_string());
        lines.push("tls-key-file /etc/klyro-tls/server.key".to_string());
        lines.push("tls-ca-cert-file /etc/klyro-tls/ca.crt".to_string());
        lines.push("tls-auth-clients no".to_string());
    } else {
        lines.push(format!("port {}", rec.port));
    }
    format!("{}\n", lines.join("\n"))
}

fn render_pg_tls_start_script(rec: &DbInstanceRecord) -> String {
    let max_conn = if rec.max_connections > 0 {
        rec.max_connections
    } else {
        100
    };
    format!(
        "#!/bin/sh\n\
set -e\n\
cp /etc/klyro-tls/server.key /tmp/pg-server.key\n\
chmod 600 /tmp/pg-server.key\n\
if id postgres >/dev/null 2>&1; then chown postgres:postgres /tmp/pg-server.key; fi\n\
exec docker-entrypoint.sh postgres -p {} -c listen_addresses={} -c max_connections={max_conn} \\\n\
  -c ssl=on -c ssl_cert_file=/etc/klyro-tls/server.crt \\\n\
  -c ssl_key_file=/tmp/pg-server.key -c ssl_ca_file=/etc/klyro-tls/ca.crt\n",
        rec.port, rec.host_bind
    )
}

pub fn render_systemd_unit(data_dir: &Path, rec: &DbInstanceRecord, ctr_bin: &Path) -> String {
    let sdir = instance_dir(data_dir, &rec.id);
    let env_path = sdir.join("db.env");
    let log_path = sdir.join("db.log");
    let data_path = sdir.join("data");
    let cid = container_name(&rec.id);
    let ctr = ctr_bin.display();

    let mut run_args = vec![
        ctr.to_string(),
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
        run_args.push("--cpu-period".into());
        run_args.push("100000".into());
        run_args.push("--cpu-quota".into());
        run_args.push((rec.cpus as u64 * 100_000).to_string());
    }
    run_args.push("--mount".into());
    run_args.push(format!(
        "type=bind,src={},dst={},options=rbind:rw",
        data_path.display(),
        rec.engine.data_mount_path()
    ));
    if rec.engine == DbEngine::Valkey {
        let conf_path = sdir.join("config").join("valkey.conf");
        run_args.push("--mount".into());
        run_args.push(format!(
            "type=bind,src={},dst=/etc/valkey/valkey.conf,options=rbind:ro",
            conf_path.display()
        ));
    }
    if rec.tls_enabled {
        let tls_dir = sdir.join("tls");
        run_args.push("--mount".into());
        run_args.push(format!(
            "type=bind,src={},dst=/etc/klyro-tls,options=rbind:ro",
            tls_dir.display()
        ));
        if rec.engine == DbEngine::Postgres {
            let script = sdir.join("config").join("pg-tls-start.sh");
            run_args.push("--mount".into());
            run_args.push(format!(
                "type=bind,src={},dst=/klyro-pg-tls.sh,options=rbind:ro",
                script.display()
            ));
        }
    }

    run_args.push(rec.oci_image.clone());
    run_args.push(cid.clone());

    let max_conn = if rec.max_connections > 0 {
        rec.max_connections
    } else {
        100
    };
    match rec.engine {
        DbEngine::Postgres if rec.tls_enabled => {
            run_args.extend(["/bin/sh".into(), "/klyro-pg-tls.sh".into()]);
        }
        DbEngine::Postgres => {
            run_args.extend([
                "docker-entrypoint.sh".into(),
                "postgres".into(),
                "-p".into(),
                rec.port.to_string(),
                "-c".into(),
                format!("listen_addresses={}", rec.host_bind),
                "-c".into(),
                format!("max_connections={max_conn}"),
            ]);
        }
        DbEngine::Valkey => {
            run_args.extend(["valkey-server".into(), "/etc/valkey/valkey.conf".into()]);
        }
        DbEngine::Mariadb => {
            run_args.extend([
                "mariadbd".into(),
                format!("--port={}", rec.port),
                format!("--bind-address={}", rec.host_bind),
                format!("--max-connections={max_conn}"),
            ]);
            if rec.tls_enabled {
                run_args.extend([
                    "--ssl-ca=/etc/klyro-tls/ca.crt".into(),
                    "--ssl-cert=/etc/klyro-tls/server.crt".into(),
                    "--ssl-key=/etc/klyro-tls/server.key".into(),
                ]);
            }
        }
    }

    let exec_start = run_args.join(" ");
    format!(
        "[Unit]\n\
Description=Klyro Managed Database: {} ({} {})\n\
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
TimeoutStopSec=45\n\
Restart=on-failure\n\
RestartSec=10s\n\
StandardOutput=append:{}\n\
StandardError=append:{}\n\n\
[Install]\n\
WantedBy=multi-user.target\n",
        rec.name,
        rec.engine.display_name(),
        rec.version,
        log_path.display(),
        log_path.display()
    )
}

pub fn sync_db_files_and_unit(
    data_dir: &Path,
    rec: &DbInstanceRecord,
    password: &str,
) -> Result<(), String> {
    let ctr_bin = resolve_binary("ctr").ok_or_else(|| {
        "containerd (ctr) is not installed — install it in Settings → Appliance Stack".to_string()
    })?;
    let sdir = instance_dir(data_dir, &rec.id);
    let data_path = sdir.join("data");
    let cfg_path = sdir.join("config");
    let backups_path = sdir.join("backups");
    fs::create_dir_all(&data_path).map_err(|e| format!("mkdir {}: {e}", data_path.display()))?;
    fs::create_dir_all(&cfg_path).map_err(|e| format!("mkdir {}: {e}", cfg_path.display()))?;
    fs::create_dir_all(&backups_path)
        .map_err(|e| format!("mkdir {}: {e}", backups_path.display()))?;

    let env_path = sdir.join("db.env");
    fs::write(&env_path, render_env_file(rec, password))
        .map_err(|e| format!("write db.env: {e}"))?;
    set_file_mode(&env_path, 0o600);

    if rec.engine == DbEngine::Valkey {
        let vk_path = cfg_path.join("valkey.conf");
        fs::write(&vk_path, render_valkey_conf(rec, password))
            .map_err(|e| format!("write valkey.conf: {e}"))?;
        set_file_mode(&vk_path, 0o600);
    }
    if rec.tls_enabled {
        ensure_tls_certs(data_dir, rec)?;
        if rec.engine == DbEngine::Postgres {
            let script_path = cfg_path.join("pg-tls-start.sh");
            fs::write(&script_path, render_pg_tls_start_script(rec))
                .map_err(|e| format!("write pg-tls-start.sh: {e}"))?;
            set_file_mode(&script_path, 0o755);
        }
    }

    let unit = render_systemd_unit(data_dir, rec, &ctr_bin);
    fs::write(unit_file_path(&rec.id), unit).map_err(|e| format!("write systemd unit: {e}"))?;
    Ok(())
}

pub(crate) async fn run_systemctl(args: &[&str]) -> Result<(), String> {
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

pub async fn oci_image_present(oci_image: &str) -> bool {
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
    out.status.success()
        && String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|l| l.trim() == oci_image)
}

pub async fn create_zfs_dataset_if_needed(
    data_dir: &Path,
    rec: &DbInstanceRecord,
) -> Result<(), String> {
    if rec.storage_backend != DbStorageBackend::ZfsDataset {
        return Ok(());
    }
    let Some(ds) = rec.zfs_dataset.as_deref() else {
        return Ok(());
    };
    let zfs = resolve_binary("zfs").ok_or_else(|| "zfs binary not found".to_string())?;
    let mountpoint = instance_dir(data_dir, &rec.id).join("data");
    fs::create_dir_all(&mountpoint).map_err(|e| format!("mkdir {}: {e}", mountpoint.display()))?;
    let out = Command::new(zfs)
        .args([
            "create",
            "-p",
            "-o",
            "compression=zstd",
            "-o",
            &format!("mountpoint={}", mountpoint.display()),
            ds,
        ])
        .output()
        .await
        .map_err(|e| format!("zfs create failed: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if !stderr.contains("dataset already exists") {
            return Err(format!("zfs create {ds}: {stderr}"));
        }
    }
    Ok(())
}

pub fn spawn_deploy_db(
    data_dir: PathBuf,
    tasks: TaskHub,
    rec: DbInstanceRecord,
    password: String,
    auto_start: bool,
) -> String {
    let title = format!("Deploy {} ({} {})", rec.name, rec.engine.display_name(), rec.version);
    let task_id = tasks.start_task("db.deploy", title, &rec.id);
    let tid = task_id.clone();

    tokio::spawn(async move {
        if let Err(err) = create_zfs_dataset_if_needed(&data_dir, &rec).await {
            tasks.append_log(&tid, err.clone(), None);
            tasks.finish_task(&tid, false, err);
            tasks.notify_state_changed("databases");
            return;
        }
        tasks.append_log(&tid, format!("$ ctr -n klyro images pull {}", rec.oci_image), None);
        if let Err(err) = run_ctr_pull_with_progress(&tasks, &tid, &rec.oci_image).await {
            tasks.append_log(&tid, err.clone(), None);
            tasks.finish_task(&tid, false, err);
            tasks.notify_state_changed("databases");
            return;
        }
        if let Err(err) = sync_db_files_and_unit(&data_dir, &rec, &password) {
            tasks.append_log(&tid, err.clone(), None);
            tasks.finish_task(&tid, false, err);
            tasks.notify_state_changed("databases");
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
                tasks.notify_state_changed("databases");
                return;
            }
        }
        tasks.finish_task(
            &tid,
            true,
            if auto_start {
                format!("{} deployed and started on port {}", rec.name, rec.port)
            } else {
                format!("{} image pulled and ready to start", rec.name)
            },
        );
        tasks.notify_state_changed("databases");
    });

    task_id
}

pub async fn control_db(
    data_dir: &Path,
    tasks: &TaskHub,
    rec: &DbInstanceRecord,
    password: &str,
    action: &str,
) -> Result<(String, Option<String>), String> {
    let unit = unit_name(&rec.id);
    match action {
        "start" | "restart" => {
            if !oci_image_present(&rec.oci_image).await {
                let tid = spawn_deploy_db(
                    data_dir.to_path_buf(),
                    tasks.clone(),
                    rec.clone(),
                    password.to_string(),
                    true,
                );
                return Ok((
                    format!("Pulling {} and starting '{}'", rec.oci_image, rec.name),
                    Some(tid),
                ));
            }
            create_zfs_dataset_if_needed(data_dir, rec).await?;
            sync_db_files_and_unit(data_dir, rec, password)?;
            run_systemctl(&["daemon-reload"]).await?;
            let _ = run_systemctl(&["reset-failed", &unit]).await;
            if rec.autostart {
                let _ = run_systemctl(&["enable", &unit]).await;
            }
            let verb = if action == "restart" { "restart" } else { "start" };
            run_systemctl(&[verb, &unit]).await?;
            tasks.notify_state_changed("databases");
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
            tasks.notify_state_changed("databases");
            Ok((format!("Stopped '{}'", rec.name), None))
        }
        "update" => {
            let was_running = probe_db_state(&rec.id) == "running";
            let tid = tasks.start_task("db.update", format!("Update {}", rec.name), &rec.id);
            let tid_c = tid.clone();
            let dd = data_dir.to_path_buf();
            let rec_c = rec.clone();
            let pw_c = password.to_string();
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
                    th.notify_state_changed("databases");
                    return;
                }
                if let Err(err) = sync_db_files_and_unit(&dd, &rec_c, &pw_c) {
                    th.finish_task(&tid_c, false, err);
                    th.notify_state_changed("databases");
                    return;
                }
                let _ = run_systemctl(&["daemon-reload"]).await;
                let _ = run_systemctl(&["start", &u]).await;
                th.finish_task(&tid_c, true, format!("Updated OCI image & started {}", rec_c.name));
                th.notify_state_changed("databases");
            });
            Ok((format!("Updating '{}' in background", rec.name), Some(tid)))
        }
        _ => Err(format!("unsupported action '{action}'")),
    }
}

pub async fn teardown_db(data_dir: &Path, rec: &DbInstanceRecord, purge_data: bool) {
    let unit = unit_name(&rec.id);
    let _ = run_systemctl(&["disable", "--now", &unit]).await;
    let _ = fs::remove_file(unit_file_path(&rec.id));
    let _ = run_systemctl(&["daemon-reload"]).await;
    if let Some(ctr) = resolve_binary("ctr") {
        let cid = container_name(&rec.id);
        let _ = Command::new(&ctr).args(["-n", "klyro", "tasks", "kill", "-s", "SIGKILL", &cid]).output().await;
        let _ = Command::new(&ctr).args(["-n", "klyro", "tasks", "rm", "-f", &cid]).output().await;
        let _ = Command::new(&ctr).args(["-n", "klyro", "containers", "rm", &cid]).output().await;
    }
    if purge_data {
        if rec.storage_backend == DbStorageBackend::ZfsDataset
            && let (Some(ds), Some(zfs)) = (rec.zfs_dataset.as_deref(), resolve_binary("zfs"))
        {
            let _ = Command::new(zfs).args(["destroy", "-r", ds]).output().await;
        }
        let _ = fs::remove_dir_all(instance_dir(data_dir, &rec.id));
    }
}

fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            total = total.saturating_add(dir_size_bytes(&entry.path()));
        }
    }
    total
}

pub async fn probe_db_health(rec: &DbInstanceRecord, data_dir: &Path) -> DbHealthStatus {
    let host = resolve_client_host(&rec.host_bind);
    let target = format!("{host}:{}", rec.port);
    let start = Instant::now();
    let reachable = tokio::time::timeout(Duration::from_millis(300), TcpStream::connect(&target))
        .await
        .is_ok_and(|res| res.is_ok());
    let latency_ms = if reachable {
        start.elapsed().as_millis() as u64
    } else {
        0
    };
    let data_dir_path = instance_dir(data_dir, &rec.id).join("data");
    let data_size_bytes = dir_size_bytes(&data_dir_path);
    DbHealthStatus {
        reachable,
        latency_ms,
        data_size_bytes,
    }
}

pub fn tail_db_logs(data_dir: &Path, id: &str, lines: usize) -> String {
    let log_path = instance_dir(data_dir, id).join("db.log");
    let Ok(content) = fs::read_to_string(&log_path) else {
        return String::new();
    };
    let cap = lines.clamp(10, 2000);
    let all: Vec<&str> = content.lines().collect();
    let start = all.len().saturating_sub(cap);
    all[start..].join("\n")
}

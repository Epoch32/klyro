use super::host::read_hostname;
use super::{TaskHub, configure_sso_files_and_start, now_unix_ms};
use std::path::Path;

/// Spawns a background installation task for one or all missing appliance components on Debian/Linux.
pub fn spawn_component_install(tasks: TaskHub, component: String) -> Result<String, String> {
    let normalized = component.trim().to_ascii_lowercase();
    let valid = matches!(
        normalized.as_str(),
        "all"
            | "cloud-hypervisor"
            | "authelia"
            | "caddy"
            | "avahi-daemon"
            | "qemu"
            | "lxc"
            | "containerd"
            | "dnsmasq"
    );
    if !valid {
        return Err(format!(
            "unknown component '{component}' (expected all, cloud-hypervisor, authelia, caddy, avahi-daemon, qemu, lxc, containerd, or dnsmasq)"
        ));
    }

    let title = if normalized == "all" {
        "Install full Nexus appliance stack".to_string()
    } else {
        format!("Install component '{normalized}'")
    };
    let task_id = tasks.start_task("host.install", title, &normalized);
    let task_id_clone = task_id.clone();

    tokio::spawn(async move {
        let targets: Vec<&str> = if normalized == "all" {
            vec![
                "cloud-hypervisor",
                "qemu",
                "lxc",
                "dnsmasq",
                "containerd",
                "caddy",
                "avahi-daemon",
                "authelia",
            ]
        } else {
            vec![normalized.as_str()]
        };

        let mut apt_pkgs: Vec<&str> = Vec::new();
        let mut enable_units: Vec<&str> = Vec::new();
        let mut want_ch = false;
        let mut want_authelia = false;

        for t in &targets {
            match *t {
                "cloud-hypervisor" => want_ch = true,
                "authelia" => want_authelia = true,
                "caddy" => {
                    apt_pkgs.push("caddy");
                    enable_units.push("caddy");
                }
                "avahi-daemon" => {
                    apt_pkgs.extend(["avahi-daemon", "libnss-mdns"]);
                    enable_units.push("avahi-daemon");
                }
                "qemu" => apt_pkgs.extend(["qemu-system-x86", "qemu-utils", "ovmf"]),
                "lxc" => apt_pkgs.push("lxc"),
                "dnsmasq" => apt_pkgs.push("dnsmasq-base"),
                "containerd" => {
                    apt_pkgs.push("containerd");
                    enable_units.push("containerd");
                }
                _ => {}
            }
        }

        let mut failed: Vec<String> = Vec::new();

        // 1. Debian APT packages (if any requested)
        if !apt_pkgs.is_empty() {
            tasks.append_log(
                &task_id_clone,
                format!("$ apt-get update && apt-get install -y {}", apt_pkgs.join(" ")),
                Some(20),
            );
            let _ = tokio::process::Command::new("apt-get")
                .env("DEBIAN_FRONTEND", "noninteractive")
                .args(["update", "-qq"])
                .output()
                .await;
            let mut cmd = tokio::process::Command::new("apt-get");
            cmd.env("DEBIAN_FRONTEND", "noninteractive")
                .args(["install", "-y", "--no-install-recommends"])
                .args(&apt_pkgs);
            match cmd.output().await {
                Ok(o) if o.status.success() => {
                    tasks.append_log(
                        &task_id_clone,
                        format!("Installed APT packages: {}", apt_pkgs.join(", ")),
                        Some(50),
                    );
                    for u in &enable_units {
                        let _ = tokio::process::Command::new("systemctl")
                            .args(["enable", "--now", u])
                            .output()
                            .await;
                    }
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tasks.append_log(&task_id_clone, err.clone(), Some(50));
                    failed.push(format!("apt-get failed: {err}"));
                }
                Err(e) => {
                    tasks.append_log(&task_id_clone, format!("apt-get error: {e}"), Some(50));
                    failed.push(format!("apt-get unavailable: {e}"));
                }
            }
        }

        // 2. Cloud Hypervisor static VMM + official EDK2 UEFI firmware (CLOUDHV.fd)
        if want_ch {
            let arch = std::env::consts::ARCH;
            let (ch_bin, remote_bin, fw_asset) = if arch == "aarch64" {
                (
                    "cloud-hypervisor-static-aarch64",
                    "ch-remote-static-aarch64",
                    "CLOUDHV_EFI.fd",
                )
            } else {
                ("cloud-hypervisor-static", "ch-remote-static", "CLOUDHV.fd")
            };
            let ch_url = format!(
                "https://github.com/cloud-hypervisor/cloud-hypervisor/releases/download/v44.0/{ch_bin}"
            );
            let remote_url = format!(
                "https://github.com/cloud-hypervisor/cloud-hypervisor/releases/download/v44.0/{remote_bin}"
            );
            let fw_url =
                format!("https://github.com/cloud-hypervisor/edk2/releases/latest/download/{fw_asset}");

            tasks.append_log(
                &task_id_clone,
                format!("Downloading Cloud Hypervisor v44.0 + EDK2 UEFI ({fw_asset}) for {arch}…"),
                Some(65),
            );
            let script = format!(
                "set -e; mkdir -p /usr/local/bin /usr/share/cloud-hypervisor; \
                 curl -fsSL '{ch_url}' -o /usr/local/bin/cloud-hypervisor.tmp && chmod 0755 /usr/local/bin/cloud-hypervisor.tmp && mv /usr/local/bin/cloud-hypervisor.tmp /usr/local/bin/cloud-hypervisor; \
                 curl -fsSL '{remote_url}' -o /usr/local/bin/ch-remote.tmp && chmod 0755 /usr/local/bin/ch-remote.tmp && mv /usr/local/bin/ch-remote.tmp /usr/local/bin/ch-remote; \
                 curl -fsSL '{fw_url}' -o /usr/share/cloud-hypervisor/CLOUDHV.fd.tmp && chmod 0644 /usr/share/cloud-hypervisor/CLOUDHV.fd.tmp && mv /usr/share/cloud-hypervisor/CLOUDHV.fd.tmp /usr/share/cloud-hypervisor/CLOUDHV.fd"
            );
            match tokio::process::Command::new("sh")
                .args(["-c", &script])
                .output()
                .await
            {
                Ok(o) if o.status.success() => {
                    tasks.append_log(
                        &task_id_clone,
                        "Installed /usr/local/bin/cloud-hypervisor, ch-remote, and EDK2 CLOUDHV.fd",
                        Some(80),
                    );
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tasks.append_log(&task_id_clone, err.clone(), Some(80));
                    failed.push(format!("cloud-hypervisor download failed: {err}"));
                }
                Err(e) => {
                    failed.push(format!("cloud-hypervisor install error: {e}"));
                }
            }
        }

        // 3. Official Authelia release binary (tarball from GitHub Releases + systemd unit)
        if want_authelia {
            let deb_arch = if std::env::consts::ARCH == "aarch64" {
                "arm64"
            } else {
                "amd64"
            };
            tasks.append_log(
                &task_id_clone,
                format!("Resolving latest official Authelia ({deb_arch}) release from GitHub…"),
                Some(88),
            );
            let script = format!(
                r#"set -e
ARCH="{deb_arch}"
URL=$(curl -fsSL https://api.github.com/repos/authelia/authelia/releases/latest \
  | grep -oE "https://github.com/authelia/authelia/releases/download/[^\"']+linux-${{ARCH}}\.tar\.gz" \
  | grep -v -E 'musl|fips' | head -n 1 || true)
if [ -z "$URL" ]; then
  URL="https://github.com/authelia/authelia/releases/download/v4.38.18/authelia-v4.38.18-linux-${{ARCH}}.tar.gz"
fi
TMP_DIR=$(mktemp -d /tmp/authelia.XXXXXX)
trap 'rm -rf "$TMP_DIR"' EXIT
curl -fsSL "$URL" -o "$TMP_DIR/authelia.tar.gz"
tar -xzf "$TMP_DIR/authelia.tar.gz" -C "$TMP_DIR"
BIN=$(find "$TMP_DIR" -maxdepth 2 -type f -name 'authelia*' ! -name '*.tar.gz' ! -name '*.sha256' | head -n 1)
if [ -z "$BIN" ]; then
  echo "authelia binary not found in archive" >&2
  exit 1
fi
mkdir -p /usr/local/bin /etc/authelia /var/lib/authelia
install -m 0755 "$BIN" /usr/local/bin/authelia
ln -sf /usr/local/bin/authelia /usr/bin/authelia
if [ ! -f /lib/systemd/system/authelia.service ] && [ ! -f /etc/systemd/system/authelia.service ]; then
  cat > /etc/systemd/system/authelia.service <<'UNIT'
[Unit]
Description=Authelia OIDC & Authentication Portal (Nexus Bundled)
After=network-online.target
Wants=network-online.target
ConditionPathExists=/etc/authelia/configuration.yml

[Service]
Type=simple
ExecStartPre=/bin/sh -c 'test -f /etc/authelia/oidc_rsa.pem || (openssl genrsa -out /etc/authelia/oidc_rsa.pem 2048 && chmod 0600 /etc/authelia/oidc_rsa.pem)'
ExecStart=/usr/bin/authelia --config /etc/authelia/configuration.yml
Restart=on-failure
RestartSec=3s
StateDirectory=authelia
ConfigurationDirectory=authelia

[Install]
WantedBy=multi-user.target
UNIT
  systemctl daemon-reload >/dev/null 2>&1 || true
fi
"#
            );
            match tokio::process::Command::new("sh")
                .args(["-c", &script])
                .output()
                .await
            {
                Ok(o) if o.status.success() => {
                    tasks.append_log(
                        &task_id_clone,
                        "Installed /usr/local/bin/authelia and authelia.service",
                        Some(92),
                    );
                    if !Path::new("/etc/authelia/configuration.yml").exists() {
                        let host_name = read_hostname();
                        let initial_pw = format!("Nexus-{}!", now_unix_ms() % 1_000_000);
                        tasks.append_log(
                            &task_id_clone,
                            format!(
                                "Bootstrapping default Authelia + Caddy SSO for {host_name}.local (admin / {initial_pw})"
                            ),
                            Some(95),
                        );
                        if let Err(e) = configure_sso_files_and_start(
                            &host_name,
                            "admin",
                            "",
                            &initial_pw,
                        )
                        .await
                        {
                            tasks.append_log(&task_id_clone, format!("SSO auto-bootstrap note: {e}"), Some(98));
                        } else {
                            tasks.append_log(
                                &task_id_clone,
                                format!("Authelia & Caddy active for https://{host_name}.local"),
                                Some(98),
                            );
                        }
                    }
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    tasks.append_log(&task_id_clone, err.clone(), Some(96));
                    failed.push(format!("authelia install failed: {err}"));
                }
                Err(e) => {
                    failed.push(format!("authelia install error: {e}"));
                }
            }
        }

        if failed.is_empty() {
            tasks.finish_task(
                &task_id_clone,
                true,
                format!("Installed {} cleanly", targets.join(", ")),
            );
        } else {
            tasks.finish_task(&task_id_clone, false, failed.join("; "));
        }
        tasks.notify_state_changed("host");
    });

    Ok(task_id)
}


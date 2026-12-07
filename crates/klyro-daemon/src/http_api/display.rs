use super::{ApiErr, api_err};
use crate::service::ControlService;
use crate::workloads::WorkloadState;
use axum::Json;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use klyro_auth::Role;
use klyro_core::manifest::{VmmKind, Workload};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpStream, UnixStream};

#[derive(Deserialize, Default)]
pub(crate) struct DisplayQuery {
    #[serde(default = "default_mode")]
    pub mode: String, // "auto" | "qemu" | "guest"
    #[serde(default = "default_port")]
    pub port: u16,
}

fn default_mode() -> String {
    "auto".into()
}
fn default_port() -> u16 {
    5900
}

#[derive(Serialize)]
struct DisplayInfo {
    available: bool,
    running: bool,
    vmm: String,
    mode: String, // "qemu_unix" | "guest_tcp" | "unavailable"
    target: String,
    guest_ip: String,
    default_port: u16,
    hint: String,
}

enum VncBackendTarget {
    Unix(PathBuf),
    Tcp(SocketAddr),
}

async fn resolve_display_target(
    svc: &ControlService,
    id: &str,
    mode: &str,
    port: u16,
) -> Result<(DisplayInfo, Option<VncBackendTarget>), ApiErr> {
    let wk = svc
        .raft
        .state()
        .workloads
        .get(id)
        .cloned()
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, format!("workload '{id}' not found")))?;

    let summary = svc
        .workloads
        .summary(id, &wk)
        .map_err(|e| api_err(StatusCode::PRECONDITION_FAILED, e))?;
    let running = summary.state == WorkloadState::Running;
    let guest_ip = summary.ip.clone();

    let vmm_name = match &wk {
        Workload::Vm(vm) => match vm.vmm {
            VmmKind::Qemu => "qemu",
            VmmKind::CloudHypervisor => "cloud_hypervisor",
        },
        Workload::Lxc(_) => "lxc",
        Workload::Oci(_) => "oci",
        Workload::Kubernetes(_) => "kubernetes",
    };

    let vnc_sock = svc.data_dir.join("run").join("vmm").join(format!("{id}.vnc.sock"));
    let has_unix = vmm_name == "qemu" && vnc_sock.exists();

    if !running {
        return Ok((
            DisplayInfo {
                available: false,
                running: false,
                vmm: vmm_name.into(),
                mode: "unavailable".into(),
                target: String::new(),
                guest_ip,
                default_port: port,
                hint: "Start the workload first to connect to its graphical display.".into(),
            },
            None,
        ));
    }

    if (mode == "auto" || mode == "qemu") && has_unix {
        return Ok((
            DisplayInfo {
                available: true,
                running: true,
                vmm: vmm_name.into(),
                mode: "qemu_unix".into(),
                target: format!("QEMU VirtIO-VGA ({id}.vnc.sock)"),
                guest_ip,
                default_port: port,
                hint: "Hardware-level QEMU VirtIO-VGA + USB tablet framebuffer.".into(),
            },
            Some(VncBackendTarget::Unix(vnc_sock)),
        ));
    }

    if let Ok(ip) = guest_ip.parse::<IpAddr>() {
        let addr = SocketAddr::new(ip, port);
        let reachable = tokio::time::timeout(Duration::from_millis(300), TcpStream::connect(addr))
            .await
            .map(|r| r.is_ok())
            .unwrap_or(false);
        let hint = if reachable {
            format!("Connected to guest VNC server on {addr} over private SDN.")
        } else if vmm_name == "cloud_hypervisor" {
            format!(
                "Cloud Hypervisor is headless — enable the Desktop/VNC preset in Cloud-Init (or run tigervnc/wayvnc on {addr}) to stream its display, or switch this VM to QEMU for pre-boot graphical display."
            )
        } else {
            format!("No VNC server listening on {addr} (and no QEMU VNC socket found — restart the VM to attach VirtIO-VGA).")
        };
        return Ok((
            DisplayInfo {
                available: reachable,
                running: true,
                vmm: vmm_name.into(),
                mode: "guest_tcp".into(),
                target: addr.to_string(),
                guest_ip,
                default_port: port,
                hint,
            },
            Some(VncBackendTarget::Tcp(addr)),
        ));
    }

    Ok((
        DisplayInfo {
            available: false,
            running: true,
            vmm: vmm_name.into(),
            mode: "unavailable".into(),
            target: String::new(),
            guest_ip,
            default_port: port,
            hint: "Workload has no VNC socket or SDN IP available.".into(),
        },
        None,
    ))
}

pub(crate) async fn http_workload_display_info(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<DisplayQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let port = if q.port == 0 { 5900 } else { q.port };
    let (info, _) = resolve_display_target(&svc, &id, q.mode.trim(), port).await?;
    Ok(Json(serde_json::to_value(info).unwrap_or_default()))
}

pub(crate) async fn http_workload_display_ws(
    State(svc): State<ControlService>,
    Path(id): Path<String>,
    Query(q): Query<DisplayQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiErr> {
    svc.auth.authorize(&headers, Role::Operator)?;
    let port = if q.port == 0 { 5900 } else { q.port };
    let (info, target) = resolve_display_target(&svc, &id, q.mode.trim(), port).await?;
    let Some(target) = target else {
        return Err(api_err(StatusCode::PRECONDITION_FAILED, info.hint));
    };
    Ok(ws.on_upgrade(move |socket| async move {
        match target {
            VncBackendTarget::Unix(path) => {
                if let Ok(stream) = UnixStream::connect(&path).await {
                    let (r, w) = stream.into_split();
                    bridge_ws_rfb(socket, r, w).await;
                }
            }
            VncBackendTarget::Tcp(addr) => {
                if let Ok(Ok(stream)) =
                    tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(addr)).await
                {
                    let _ = stream.set_nodelay(true);
                    let (r, w) = stream.into_split();
                    bridge_ws_rfb(socket, r, w).await;
                }
            }
        }
    }))
}

async fn bridge_ws_rfb<R, W>(socket: WebSocket, mut reader: R, mut writer: W)
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut buf = vec![0u8; 64 * 1024];

    loop {
        tokio::select! {
            read_res = reader.read(&mut buf) => {
                match read_res {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if ws_tx.send(WsMessage::Binary(buf[..n].to_vec().into())).await.is_err() {
                            break;
                        }
                    }
                }
            }
            ws_msg = ws_rx.next() => {
                match ws_msg {
                    Some(Ok(WsMessage::Binary(data))) => {
                        if writer.write_all(&data).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
    let _ = ws_tx.close().await;
}

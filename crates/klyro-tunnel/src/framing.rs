use crate::TunnelError;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_HEADER_BYTES: usize = 64 * 1024;

/// Control header sent once at the start of every QUIC bidirectional stream; raw payload follows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamHeader {
    Register {
        tunnel_id: String,
        region: String,
        capabilities: Vec<String>,
        deadman_timeout_secs: u32,
    },
    RegisterAck {
        accepted: bool,
        heartbeat_interval_secs: u32,
    },
    Heartbeat {
        tunnel_id: String,
        cpu_pct: f32,
        gpu_pct: f32,
        active_tasks: u32,
    },
    HeartbeatAck {
        keep_alive: bool,
        drain: bool,
    },
    /// Requests the peer to dial `target_addr` locally and bridge bytes bidirectionally on this stream.
    ProxyTcp {
        target_addr: String,
    },
    Echo,
}

pub async fn write_header<W: AsyncWrite + Unpin>(
    writer: &mut W,
    header: &StreamHeader,
) -> Result<(), TunnelError> {
    let bytes = serde_json::to_vec(header)?;
    if bytes.len() > MAX_HEADER_BYTES {
        return Err(TunnelError::Protocol("stream header exceeds 64 KiB".into()));
    }
    writer.write_all(&(bytes.len() as u32).to_be_bytes()).await?;
    writer.write_all(&bytes).await?;
    Ok(())
}

pub async fn read_header<R: AsyncRead + Unpin>(reader: &mut R) -> Result<StreamHeader, TunnelError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_HEADER_BYTES {
        return Err(TunnelError::Protocol(format!("invalid header length {len}")));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    Ok(serde_json::from_slice(&buf)?)
}

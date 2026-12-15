use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteWorkload {
    pub id: String,
    pub state: String,
    pub sleeping: bool,
}

/// Parses either a base server URL (`https://nexus.hzel.org`) or a full Car Pass link
/// (`https://nexus.hzel.org/pass/<id>?key=<secret>`).
pub fn parse_server_or_pass_input(
    raw: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return (None, None, None);
    }
    if let Some((base_and_path, query)) = trimmed.split_once('?')
        && let Some((base, pass_id)) = base_and_path.split_once("/pass/")
    {
        let secret = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("key="))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        return (
            Some(base.trim_end_matches('/').to_string()),
            Some(pass_id.trim().to_string()),
            secret,
        );
    }
    (Some(trimmed.to_string()), None, None)
}

async fn curl_json(
    method: &str,
    url: &str,
    bearer: Option<&str>,
    body: Option<&serde_json::Value>,
) -> anyhow::Result<serde_json::Value> {
    let mut cmd = Command::new("curl");
    cmd.args(["-fsSL", "--connect-timeout", "5", "--max-time", "10", "-X", method]);
    if let Some(tok) = bearer {
        cmd.args(["-H", &format!("Authorization: Bearer {tok}")]);
    }
    if let Some(payload) = body {
        cmd.args(["-H", "Content-Type: application/json", "-d", &payload.to_string()]);
    }
    cmd.arg(url);
    let out = cmd.output().await?;
    if !out.status.success() {
        anyhow::bail!(
            "curl {method} {url} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(serde_json::from_slice(&out.stdout)?)
}

pub async fn redeem_car_pass(
    server_url: &str,
    pass_id: &str,
    secret: &str,
) -> anyhow::Result<String> {
    let url = format!("{}/v1/passes/{}/redeem", server_url.trim_end_matches('/'), pass_id);
    let body = serde_json::json!({ "key": secret, "guest_name": "klyro-car" });
    let resp = curl_json("POST", &url, None, Some(&body)).await?;
    resp.get("session_token")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .ok_or_else(|| anyhow::anyhow!("missing session_token in redeem response"))
}

pub async fn send_heartbeat(
    server_url: &str,
    pass_id: &str,
    token: &str,
    driver_present: bool,
    locked: bool,
    network_mode: &str,
    rssi_dbm: Option<i32>,
) -> anyhow::Result<()> {
    let url = format!(
        "{}/v1/passes/{}/car/heartbeat",
        server_url.trim_end_matches('/'),
        pass_id
    );
    let body = serde_json::json!({
        "driver_present": driver_present,
        "locked": locked,
        "network_mode": network_mode,
        "rssi_dbm": rssi_dbm,
    });
    curl_json("POST", &url, Some(token), Some(&body)).await?;
    Ok(())
}

pub async fn fetch_status(
    server_url: &str,
    pass_id: &str,
    token: &str,
) -> anyhow::Result<Vec<RemoteWorkload>> {
    let url = format!(
        "{}/v1/passes/{}/car/status",
        server_url.trim_end_matches('/'),
        pass_id
    );
    let resp = curl_json("GET", &url, Some(token), None).await?;
    let list = resp
        .get("workloads")
        .cloned()
        .unwrap_or_else(|| serde_json::Value::Array(Vec::new()));
    Ok(serde_json::from_value(list)?)
}

pub async fn wake_workload(
    server_url: &str,
    pass_id: &str,
    token: &str,
    wid: &str,
) -> anyhow::Result<()> {
    let url = format!(
        "{}/v1/passes/{}/car/workloads/{}/wake",
        server_url.trim_end_matches('/'),
        pass_id,
        wid
    );
    curl_json("POST", &url, Some(token), Some(&serde_json::json!({}))).await?;
    Ok(())
}

pub async fn request_pairing(
    server_url: &str,
    device_name: &str,
) -> anyhow::Result<(String, String)> {
    let url = format!("{}/v1/car/pair/request", server_url.trim_end_matches('/'));
    let body = serde_json::json!({ "device_name": device_name });
    let resp = curl_json("POST", &url, None, Some(&body)).await?;
    let req_id = resp
        .get("request_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing request_id"))?
        .to_string();
    let code = resp
        .get("code")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing code"))?
        .to_string();
    Ok((req_id, code))
}

#[derive(Debug, Deserialize)]
pub struct PairPollResult {
    pub status: String,
    pub pass_id: Option<String>,
    pub pass_secret: Option<String>,
}

pub async fn poll_pairing(server_url: &str, request_id: &str) -> anyhow::Result<PairPollResult> {
    let url = format!(
        "{}/v1/car/pair/{}",
        server_url.trim_end_matches('/'),
        request_id
    );
    let resp = curl_json("GET", &url, None, None).await?;
    Ok(serde_json::from_value(resp)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_base_url_and_full_pass_link() {
        let (u, id, sec) = parse_server_or_pass_input("https://nexus.hzel.org/");
        assert_eq!(u.as_deref(), Some("https://nexus.hzel.org"));
        assert!(id.is_none());
        assert!(sec.is_none());

        let (u2, id2, sec2) =
            parse_server_or_pass_input("https://nexus.hzel.org/pass/pass-123?key=secret-abc");
        assert_eq!(u2.as_deref(), Some("https://nexus.hzel.org"));
        assert_eq!(id2.as_deref(), Some("pass-123"));
        assert_eq!(sec2.as_deref(), Some("secret-abc"));
    }
}

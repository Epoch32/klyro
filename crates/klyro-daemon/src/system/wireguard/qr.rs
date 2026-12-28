//! QR code matrix generator for WireGuard client configs backed by the `qrcode` crate.

use qrcode::{Color, QrCode};

/// Encodes `text` into a square QR matrix represented as rows of `'#'` (dark) and `'.'` (light).
pub fn encode_qr_matrix(text: &str) -> Result<Vec<String>, String> {
    let code = QrCode::new(text.as_bytes()).map_err(|e| format!("QR encode failed: {e}"))?;
    let width = code.width();
    let colors = code.to_colors();
    Ok(colors
        .chunks_exact(width)
        .map(|row| {
            row.iter()
                .map(|c| match c {
                    Color::Dark => '#',
                    Color::Light => '.',
                })
                .collect()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_wireguard_config_into_square_qr_matrix() {
        let sample = "[Interface]\nPrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAddress = 10.89.0.2/32\nDNS = 10.88.0.1\n\n[Peer]\nPublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=\nEndpoint = klyro.example.com:51820\nAllowedIPs = 10.88.0.0/24, 10.89.0.0/24\nPersistentKeepalive = 25\n";
        let rows = encode_qr_matrix(sample).unwrap();
        assert!(rows.len() >= 45);
        assert_eq!(rows.len(), rows[0].len());
        // Top-left finder pattern top border must be 7 consecutive dark modules
        assert!(rows[0].starts_with("#######."));
    }
}

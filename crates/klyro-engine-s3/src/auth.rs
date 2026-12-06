use crate::sigv4::{S3Credentials, hmac_sha256};
use axum::http::HeaderMap;
use sha2::{Digest, Sha256};

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn canonicalize_query(raw_query: &str) -> String {
    if raw_query.is_empty() {
        return String::new();
    }
    let mut pairs: Vec<(&str, &str)> = raw_query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|part| match part.split_once('=') {
            Some((k, v)) => (k, v),
            None => (part, ""),
        })
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Verifies an incoming AWS Signature Version 4 `Authorization` header against
/// a route's local Klyro S3 credentials.
pub fn verify_incoming_sigv4(
    method: &str,
    uri_path: &str,
    raw_query: &str,
    headers: &HeaderMap,
    payload: &[u8],
    expected: &S3Credentials,
) -> Result<(), &'static str> {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .ok_or("MissingAuthorization")?;
    let rest = auth
        .strip_prefix("AWS4-HMAC-SHA256 ")
        .ok_or("UnsupportedAuthScheme")?;

    let mut credential = "";
    let mut signed_headers = "";
    let mut provided_sig = "";
    for part in rest.split(',') {
        let p = part.trim();
        if let Some(v) = p.strip_prefix("Credential=") {
            credential = v.trim();
        } else if let Some(v) = p.strip_prefix("SignedHeaders=") {
            signed_headers = v.trim();
        } else if let Some(v) = p.strip_prefix("Signature=") {
            provided_sig = v.trim();
        }
    }
    if credential.is_empty() || signed_headers.is_empty() || provided_sig.is_empty() {
        return Err("MalformedAuthorization");
    }

    let mut cred_parts = credential.split('/');
    let access_key = cred_parts.next().unwrap_or("");
    let date_stamp = cred_parts.next().unwrap_or("");
    let region = cred_parts.next().unwrap_or("");
    let service = cred_parts.next().unwrap_or("");
    let terminator = cred_parts.next().unwrap_or("");

    if !ct_eq(access_key.as_bytes(), expected.access_key_id.as_bytes()) {
        return Err("InvalidAccessKeyId");
    }
    if date_stamp.len() != 8 || service != "s3" || terminator != "aws4_request" {
        return Err("InvalidCredentialScope");
    }

    let amz_date = headers
        .get("x-amz-date")
        .and_then(|v| v.to_str().ok())
        .ok_or("MissingAmzDate")?;

    let payload_hash = match headers
        .get("x-amz-content-sha256")
        .and_then(|v| v.to_str().ok())
    {
        Some("UNSIGNED-PAYLOAD") => "UNSIGNED-PAYLOAD".to_string(),
        Some(h) if !h.is_empty() => {
            let computed = hex_lower(&Sha256::digest(payload));
            if !ct_eq(h.as_bytes(), computed.as_bytes()) {
                return Err("XAmzContentSHA256Mismatch");
            }
            computed
        }
        _ => hex_lower(&Sha256::digest(payload)),
    };

    let mut canonical_headers = String::new();
    for hname in signed_headers.split(';').filter(|s| !s.is_empty()) {
        let lc = hname.to_ascii_lowercase();
        let val = headers
            .get(lc.as_str())
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim();
        canonical_headers.push_str(&lc);
        canonical_headers.push(':');
        canonical_headers.push_str(val);
        canonical_headers.push('\n');
    }

    let canonical_query = canonicalize_query(raw_query);
    let canonical_request = format!(
        "{method}\n{uri_path}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let canonical_hash = hex_lower(&Sha256::digest(canonical_request.as_bytes()));
    let scope = format!("{date_stamp}/{region}/s3/aws4_request");
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{canonical_hash}");

    let k_date = hmac_sha256(
        format!("AWS4{}", expected.secret_access_key).as_bytes(),
        date_stamp.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let expected_sig = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    if ct_eq(provided_sig.as_bytes(), expected_sig.as_bytes()) {
        Ok(())
    } else {
        Err("SignatureDoesNotMatch")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sigv4::{SigV4Request, sign_s3_request};
    use axum::http::HeaderValue;

    #[test]
    fn verifies_valid_and_rejects_tampered_sigv4() {
        let creds = S3Credentials {
            access_key_id: "nx_media_01234567".into(),
            secret_access_key: "super-secret-local-route-key-9999".into(),
        };
        let payload = b"hello klyro s3";
        let sig = sign_s3_request(
            &SigV4Request {
                method: "PUT",
                host: "s3.offload.klyro:9000",
                canonical_uri: "/photos/cat.jpg",
                canonical_query: "",
                payload,
                region: "klyro",
                amz_date: "20261205T140000Z",
            },
            &creds,
        );

        let mut hdrs = HeaderMap::new();
        hdrs.insert("host", HeaderValue::from_static("s3.offload.klyro:9000"));
        hdrs.insert("x-amz-date", HeaderValue::from_str(&sig.amz_date).unwrap());
        hdrs.insert(
            "x-amz-content-sha256",
            HeaderValue::from_str(&sig.content_sha256).unwrap(),
        );
        hdrs.insert(
            "authorization",
            HeaderValue::from_str(&sig.authorization).unwrap(),
        );

        assert!(verify_incoming_sigv4("PUT", "/photos/cat.jpg", "", &hdrs, payload, &creds).is_ok());
        assert_eq!(
            verify_incoming_sigv4("PUT", "/photos/cat.jpg", "", &hdrs, b"tampered", &creds),
            Err("XAmzContentSHA256Mismatch")
        );

        let wrong_creds = S3Credentials {
            access_key_id: creds.access_key_id.clone(),
            secret_access_key: "wrong-secret".into(),
        };
        assert_eq!(
            verify_incoming_sigv4("PUT", "/photos/cat.jpg", "", &hdrs, payload, &wrong_creds),
            Err("SignatureDoesNotMatch")
        );
    }
}

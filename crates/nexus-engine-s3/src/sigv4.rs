use crate::S3Error;
use crate::upstream::{BoxFuture, ObjectBackend, ObjectSummary, StoredObject};
use bytes::Bytes;
use chrono::Utc;
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper::header::{CONTENT_TYPE, HOST};
use hyper::{Method, Request, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

/// Pure-Rust RFC 2104 HMAC-SHA256 (zero external crate bloat).
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block_key = [0u8; 64];
    if key.len() > 64 {
        let hashed = Sha256::digest(key);
        block_key[..32].copy_from_slice(&hashed);
    } else {
        block_key[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= block_key[i];
        opad[i] ^= block_key[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, Deserialize)]
pub struct S3Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl S3Credentials {
    /// Parses credentials stored in Nexus Vault as JSON or `access_key:secret_key`.
    pub fn parse_vault_bytes(raw: &[u8]) -> Result<Self, S3Error> {
        let text = std::str::from_utf8(raw)
            .map_err(|e| S3Error::Upstream(format!("non-UTF8 S3 credentials: {e}")))?
            .trim();
        if text.starts_with('{') {
            return Ok(serde_json::from_str(text)?);
        }
        let (access, secret) = text.split_once(':').ok_or_else(|| {
            S3Error::Upstream("S3 credentials must be JSON or 'access_key_id:secret_access_key'".into())
        })?;
        Ok(Self {
            access_key_id: access.trim().to_string(),
            secret_access_key: secret.trim().to_string(),
        })
    }
}

pub struct SigV4Request<'a> {
    pub method: &'a str,
    pub host: &'a str,
    pub canonical_uri: &'a str,
    pub canonical_query: &'a str,
    pub payload: &'a [u8],
    pub region: &'a str,
    pub amz_date: &'a str,
}

pub struct SigV4Headers {
    pub amz_date: String,
    pub content_sha256: String,
    pub authorization: String,
}

/// Computes AWS Signature Version 4 headers for an S3 HTTP request.
pub fn sign_s3_request(req: &SigV4Request<'_>, creds: &S3Credentials) -> SigV4Headers {
    let date_stamp = &req.amz_date[..8];
    let payload_hash = hex_lower(&Sha256::digest(req.payload));

    let canonical_headers = format!(
        "host:{}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{}\n",
        req.host, req.amz_date
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{}\n{}\n{}\n{canonical_headers}\n{signed_headers}\n{payload_hash}",
        req.method, req.canonical_uri, req.canonical_query
    );
    let canonical_hash = hex_lower(&Sha256::digest(canonical_request.as_bytes()));

    let scope = format!("{date_stamp}/{}/s3/aws4_request", req.region);
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{}\n{scope}\n{canonical_hash}", req.amz_date);

    let k_date = hmac_sha256(format!("AWS4{}", creds.secret_access_key).as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, req.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
        creds.access_key_id
    );

    SigV4Headers {
        amz_date: req.amz_date.to_string(),
        content_sha256: payload_hash,
        authorization,
    }
}

/// Real HTTP/HTTPS S3-compatible upstream client speaking AWS SigV4 (Cloudflare R2, B2, S3, MinIO).
#[derive(Clone)]
pub struct HttpS3Backend {
    endpoint: String,
    region: String,
    creds: S3Credentials,
    force_path_style: bool,
    tls_connector: TlsConnector,
}

impl HttpS3Backend {
    pub fn new(
        endpoint: impl Into<String>,
        region: impl Into<String>,
        creds: S3Credentials,
        force_path_style: bool,
    ) -> Result<Self, S3Error> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut roots = RootCertStore::empty();
        for ca_path in [
            "/etc/ssl/certs/ca-certificates.crt",
            "/etc/ssl/cert.pem",
            "/etc/pki/tls/certs/ca-bundle.crt",
        ] {
            if let Ok(pem) = std::fs::read(ca_path) {
                let mut cursor = std::io::Cursor::new(pem);
                for cert in rustls_pemfile::certs(&mut cursor).flatten() {
                    let _ = roots.add(cert);
                }
                break;
            }
        }
        let tls_cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| S3Error::Upstream(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();

        Ok(Self {
            endpoint: endpoint.into().trim_end_matches('/').to_string(),
            region: region.into(),
            creds,
            force_path_style,
            tls_connector: TlsConnector::from(Arc::new(tls_cfg)),
        })
    }

    async fn send(
        &self,
        method: Method,
        bucket: &str,
        key: Option<&str>,
        query: &str,
        content_type: Option<&str>,
        body: Vec<u8>,
    ) -> Result<(StatusCode, String, Vec<u8>, String), S3Error> {
        let base: Uri = self
            .endpoint
            .parse()
            .map_err(|e| S3Error::Upstream(format!("invalid S3 endpoint: {e}")))?;
        let scheme = base.scheme_str().unwrap_or("https");
        let base_host = base
            .host()
            .ok_or_else(|| S3Error::Upstream("S3 endpoint missing host".into()))?;
        let port = base
            .port_u16()
            .unwrap_or(if scheme == "https" { 443 } else { 80 });

        let (connect_host, host_hdr, canonical_uri) = if self.force_path_style {
            let path = match key {
                Some(k) => format!("/{bucket}/{}", k.trim_start_matches('/')),
                None => format!("/{bucket}"),
            };
            let hdr = if base.port_u16().is_some() {
                format!("{base_host}:{port}")
            } else {
                base_host.to_string()
            };
            (base_host.to_string(), hdr, path)
        } else {
            let vhost = format!("{bucket}.{base_host}");
            let hdr = if base.port_u16().is_some() {
                format!("{vhost}:{port}")
            } else {
                vhost.clone()
            };
            let path = match key {
                Some(k) => format!("/{}", k.trim_start_matches('/')),
                None => "/".to_string(),
            };
            (vhost, hdr, path)
        };

        let amz_date = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let sig = sign_s3_request(
            &SigV4Request {
                method: method.as_str(),
                host: &host_hdr,
                canonical_uri: &canonical_uri,
                canonical_query: query,
                payload: &body,
                region: &self.region,
                amz_date: &amz_date,
            },
            &self.creds,
        );

        let req_uri = if query.is_empty() {
            canonical_uri.clone()
        } else {
            format!("{canonical_uri}?{query}")
        };

        let mut builder = Request::builder()
            .method(method)
            .uri(&req_uri)
            .header(HOST, &host_hdr)
            .header("x-amz-date", &sig.amz_date)
            .header("x-amz-content-sha256", &sig.content_sha256)
            .header("authorization", &sig.authorization);
        if let Some(ct) = content_type {
            builder = builder.header(CONTENT_TYPE, ct);
        }
        let req = builder
            .body(Full::new(Bytes::from(body)))
            .map_err(|e| S3Error::Upstream(e.to_string()))?;

        let tcp = TcpStream::connect((connect_host.as_str(), port)).await?;
        let resp = if scheme == "https" {
            let server_name = ServerName::try_from(connect_host.clone())
                .map_err(|e| S3Error::Upstream(format!("invalid TLS SNI: {e}")))?;
            let tls_stream = self.tls_connector.connect(server_name, tcp).await?;
            let (mut sender, conn) = http1::handshake(TokioIo::new(tls_stream))
                .await
                .map_err(|e| S3Error::Upstream(e.to_string()))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            sender
                .send_request(req)
                .await
                .map_err(|e| S3Error::Upstream(e.to_string()))?
        } else {
            let (mut sender, conn) = http1::handshake(TokioIo::new(tcp))
                .await
                .map_err(|e| S3Error::Upstream(e.to_string()))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            sender
                .send_request(req)
                .await
                .map_err(|e| S3Error::Upstream(e.to_string()))?
        };

        let status = resp.status();
        let ct = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_string();
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let collected = resp
            .into_body()
            .collect()
            .await
            .map_err(|e| S3Error::Upstream(e.to_string()))?
            .to_bytes()
            .to_vec();

        Ok((status, ct, collected, etag))
    }
}

impl ObjectBackend for HttpS3Backend {
    fn put(&self, bucket: &str, key: &str, obj: StoredObject) -> BoxFuture<'_, Result<(), S3Error>> {
        let bucket = bucket.to_string();
        let key = key.to_string();
        Box::pin(async move {
            let (status, _, body, _) = self
                .send(
                    Method::PUT,
                    &bucket,
                    Some(&key),
                    "",
                    Some(&obj.content_type),
                    obj.bytes,
                )
                .await?;
            if status.is_success() {
                Ok(())
            } else {
                Err(S3Error::Upstream(format!(
                    "S3 PUT failed ({status}): {}",
                    String::from_utf8_lossy(&body)
                )))
            }
        })
    }

    fn get(&self, bucket: &str, key: &str) -> BoxFuture<'_, Result<Option<StoredObject>, S3Error>> {
        let bucket = bucket.to_string();
        let key = key.to_string();
        Box::pin(async move {
            let (status, content_type, bytes, etag) = self
                .send(Method::GET, &bucket, Some(&key), "", None, Vec::new())
                .await?;
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if !status.is_success() {
                return Err(S3Error::Upstream(format!("S3 GET failed ({status})")));
            }
            Ok(Some(StoredObject {
                bytes,
                content_type,
                etag,
            }))
        })
    }

    fn delete(&self, bucket: &str, key: &str) -> BoxFuture<'_, Result<(), S3Error>> {
        let bucket = bucket.to_string();
        let key = key.to_string();
        Box::pin(async move {
            let (status, _, _, _) = self
                .send(Method::DELETE, &bucket, Some(&key), "", None, Vec::new())
                .await?;
            if status.is_success() || status == StatusCode::NOT_FOUND {
                Ok(())
            } else {
                Err(S3Error::Upstream(format!("S3 DELETE failed ({status})")))
            }
        })
    }

    fn list(
        &self,
        bucket: &str,
        prefix: &str,
    ) -> BoxFuture<'_, Result<Vec<ObjectSummary>, S3Error>> {
        let bucket = bucket.to_string();
        let prefix = prefix.to_string();
        Box::pin(async move {
            let query = if prefix.is_empty() {
                "list-type=2".to_string()
            } else {
                format!("list-type=2&prefix={prefix}")
            };
            let (status, _, body, _) = self
                .send(Method::GET, &bucket, None, &query, None, Vec::new())
                .await?;
            if !status.is_success() {
                return Err(S3Error::Upstream(format!("S3 LIST failed ({status})")));
            }
            Ok(parse_list_bucket_xml(&String::from_utf8_lossy(&body)))
        })
    }
}

fn parse_list_bucket_xml(xml: &str) -> Vec<ObjectSummary> {
    let mut items = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<Contents>") {
        let after = &rest[start + 10..];
        let Some(end) = after.find("</Contents>") else {
            break;
        };
        let block = &after[..end];
        let key = extract_tag(block, "Key").unwrap_or_default();
        let size = extract_tag(block, "Size")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let etag = extract_tag(block, "ETag").unwrap_or_default();
        if !key.is_empty() {
            items.push(ObjectSummary { key, size, etag });
        }
        rest = &after[end + 11..];
    }
    items
}

fn extract_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&close)?;
    Some(xml[s..s + e].to_string())
}

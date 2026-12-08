use crate::S3Error;
use crate::upstream::{BoxFuture, ObjectBackend, ObjectSummary, StoredObject};
use bytes::Bytes;
use chrono::Utc;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper::header::{CONTENT_TYPE, HOST};
use hyper::{Method, Request, Response, StatusCode, Uri};
use hyper_util::rt::TokioIo;
use klyro_core::util::hex_encode;
pub use klyro_vault::hmac_sha256;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

#[derive(Debug, Clone, Deserialize)]
pub struct S3Credentials {
    pub access_key_id: String,
    pub secret_access_key: String,
}

impl S3Credentials {
    /// Parses credentials stored in Klyro Vault as JSON or `access_key:secret_key`.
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

/// Derives the AWS SigV4 `s3` signing key (`kSigning`) for a given date stamp and region.
pub(crate) fn derive_sigv4_signing_key(
    secret_access_key: &str,
    date_stamp: &str,
    region: &str,
) -> [u8; 32] {
    let mut prefixed = Vec::with_capacity(4 + secret_access_key.len());
    prefixed.extend_from_slice(b"AWS4");
    prefixed.extend_from_slice(secret_access_key.as_bytes());
    let k_date = hmac_sha256(&prefixed, date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    hmac_sha256(&k_service, b"aws4_request")
}

/// Computes AWS Signature Version 4 headers for an S3 HTTP request.
pub fn sign_s3_request(req: &SigV4Request<'_>, creds: &S3Credentials) -> SigV4Headers {
    let date_stamp = &req.amz_date[..8];
    let payload_hash = hex_encode(&Sha256::digest(req.payload));

    let canonical_headers = format!(
        "host:{}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{}\n",
        req.host, req.amz_date
    );
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{}\n{}\n{}\n{canonical_headers}\n{signed_headers}\n{payload_hash}",
        req.method, req.canonical_uri, req.canonical_query
    );
    let canonical_hash = hex_encode(&Sha256::digest(canonical_request.as_bytes()));

    let scope = format!("{date_stamp}/{}/s3/aws4_request", req.region);
    let string_to_sign = format!("AWS4-HMAC-SHA256\n{}\n{scope}\n{canonical_hash}", req.amz_date);

    let k_signing = derive_sigv4_signing_key(&creds.secret_access_key, date_stamp, req.region);
    let signature = hex_encode(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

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

#[derive(Debug, Clone, serde::Serialize)]
pub struct S3ProbeResult {
    pub ok: bool,
    pub status_code: u16,
    pub latency_ms: f64,
    pub buckets_found: Vec<String>,
    pub message: String,
}

static S3_TLS_CONNECTOR: OnceLock<Result<TlsConnector, String>> = OnceLock::new();

fn shared_tls_connector() -> Result<TlsConnector, S3Error> {
    S3_TLS_CONNECTOR
        .get_or_init(|| {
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
                .map_err(|e| e.to_string())?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(TlsConnector::from(Arc::new(tls_cfg)))
        })
        .clone()
        .map_err(S3Error::Upstream)
}

async fn handshake_http1<S>(io: S) -> Result<http1::SendRequest<Full<Bytes>>, S3Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (sender, conn) = http1::handshake(TokioIo::new(io))
        .await
        .map_err(|e| S3Error::Upstream(e.to_string()))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    Ok(sender)
}

const MAX_IDLE_CONNS_PER_HOST: usize = 8;

#[derive(Clone)]
struct ParsedEndpoint {
    is_https: bool,
    host: String,
    port: u16,
    explicit_port: bool,
}

/// Real HTTP/HTTPS S3-compatible upstream client speaking AWS SigV4 (Cloudflare R2, B2, S3, MinIO).
#[derive(Clone)]
pub struct HttpS3Backend {
    endpoint: ParsedEndpoint,
    region: String,
    creds: S3Credentials,
    force_path_style: bool,
    tls_connector: TlsConnector,
    pool: Arc<Mutex<HashMap<String, Vec<http1::SendRequest<Full<Bytes>>>>>>,
}

impl HttpS3Backend {
    pub fn new(
        endpoint: impl Into<String>,
        region: impl Into<String>,
        creds: S3Credentials,
        force_path_style: bool,
    ) -> Result<Self, S3Error> {
        let raw = endpoint.into();
        let trimmed = raw.trim_end_matches('/');
        let base: Uri = trimmed
            .parse()
            .map_err(|e| S3Error::Upstream(format!("invalid S3 endpoint: {e}")))?;
        let scheme = base.scheme_str().unwrap_or("https");
        let is_https = scheme == "https";
        let host = base
            .host()
            .ok_or_else(|| S3Error::Upstream("S3 endpoint missing host".into()))?
            .to_string();
        let port = base.port_u16().unwrap_or(if is_https { 443 } else { 80 });

        Ok(Self {
            endpoint: ParsedEndpoint {
                is_https,
                host,
                port,
                explicit_port: base.port_u16().is_some(),
            },
            region: region.into(),
            creds,
            force_path_style,
            tls_connector: shared_tls_connector()?,
            pool: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    fn take_pooled(&self, host: &str) -> Option<http1::SendRequest<Full<Bytes>>> {
        let mut guard = self.pool.lock().ok()?;
        let list = guard.get_mut(host)?;
        while let Some(sender) = list.pop() {
            if !sender.is_closed() {
                return Some(sender);
            }
        }
        None
    }

    fn return_pooled(&self, host: &str, sender: http1::SendRequest<Full<Bytes>>) {
        if sender.is_closed() {
            return;
        }
        if let Ok(mut guard) = self.pool.lock() {
            let list = guard.entry(host.to_string()).or_default();
            if list.len() < MAX_IDLE_CONNS_PER_HOST {
                list.push(sender);
            }
        }
    }

    async fn dial_http1(
        &self,
        connect_host: &str,
    ) -> Result<http1::SendRequest<Full<Bytes>>, S3Error> {
        let tcp = TcpStream::connect((connect_host, self.endpoint.port)).await?;
        if self.endpoint.is_https {
            let server_name = ServerName::try_from(connect_host.to_string())
                .map_err(|e| S3Error::Upstream(format!("invalid TLS SNI: {e}")))?;
            let tls_stream = self.tls_connector.connect(server_name, tcp).await?;
            handshake_http1(tls_stream).await
        } else {
            handshake_http1(tcp).await
        }
    }

    async fn execute_http<F>(
        &self,
        connect_host: &str,
        build_req: F,
    ) -> Result<(Response<Incoming>, http1::SendRequest<Full<Bytes>>), S3Error>
    where
        F: Fn() -> Result<Request<Full<Bytes>>, S3Error>,
    {
        if let Some(mut sender) = self.take_pooled(connect_host)
            && sender.ready().await.is_ok()
            && let Ok(resp) = sender.send_request(build_req()?).await
        {
            return Ok((resp, sender));
        }

        let mut sender = self.dial_http1(connect_host).await?;
        sender
            .ready()
            .await
            .map_err(|e| S3Error::Upstream(e.to_string()))?;
        let resp = sender
            .send_request(build_req()?)
            .await
            .map_err(|e| S3Error::Upstream(e.to_string()))?;
        Ok((resp, sender))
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
        let base_host = &self.endpoint.host;
        let port = self.endpoint.port;

        let (connect_host, host_hdr, canonical_uri) = if self.force_path_style {
            let path = match key {
                Some(k) => format!("/{bucket}/{}", k.trim_start_matches('/')),
                None => format!("/{bucket}"),
            };
            let hdr = if self.endpoint.explicit_port {
                format!("{base_host}:{port}")
            } else {
                base_host.clone()
            };
            (base_host.clone(), hdr, path)
        } else {
            let vhost = format!("{bucket}.{base_host}");
            let hdr = if self.endpoint.explicit_port {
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

        let body_bytes = Bytes::from(body);
        let (resp, sender) = self
            .execute_http(&connect_host, || {
                let mut builder = Request::builder()
                    .method(method.clone())
                    .uri(&req_uri)
                    .header(HOST, &host_hdr)
                    .header("x-amz-date", &sig.amz_date)
                    .header("x-amz-content-sha256", &sig.content_sha256)
                    .header("authorization", &sig.authorization);
                if let Some(ct) = content_type {
                    builder = builder.header(CONTENT_TYPE, ct);
                }
                builder
                    .body(Full::new(body_bytes.clone()))
                    .map_err(|e| S3Error::Upstream(e.to_string()))
            })
            .await?;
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
        self.return_pooled(&connect_host, sender);

        Ok((status, ct, collected, etag))
    }

    /// Probes live connectivity and SigV4 credentials against the upstream S3 endpoint.
    pub async fn probe_connectivity(&self) -> Result<S3ProbeResult, S3Error> {
        let t0 = std::time::Instant::now();
        let base_host = &self.endpoint.host;
        let port = self.endpoint.port;
        let host_hdr = if self.endpoint.explicit_port {
            format!("{base_host}:{port}")
        } else {
            base_host.clone()
        };

        let amz_date = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let sig = sign_s3_request(
            &SigV4Request {
                method: "GET",
                host: &host_hdr,
                canonical_uri: "/",
                canonical_query: "",
                payload: &[],
                region: &self.region,
                amz_date: &amz_date,
            },
            &self.creds,
        );

        let timeout = std::time::Duration::from_secs(10);
        let fut = async {
            let (resp, sender) = self
                .execute_http(base_host, || {
                    Request::builder()
                        .method(Method::GET)
                        .uri("/")
                        .header(HOST, &host_hdr)
                        .header("x-amz-date", &sig.amz_date)
                        .header("x-amz-content-sha256", &sig.content_sha256)
                        .header("authorization", &sig.authorization)
                        .body(Full::new(Bytes::new()))
                        .map_err(|e| S3Error::Upstream(e.to_string()))
                })
                .await?;
            let status = resp.status();
            let body = resp
                .into_body()
                .collect()
                .await
                .map_err(|e| S3Error::Upstream(e.to_string()))?
                .to_bytes();
            self.return_pooled(base_host, sender);
            Ok::<_, S3Error>((status, body))
        };

        let (status, body) = tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| S3Error::Upstream("connection timed out after 10s".into()))??;
        let latency_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let xml = String::from_utf8_lossy(&body);
        let buckets_found = parse_bucket_names_xml(&xml);
        let ok = status.is_success();
        let message = if ok {
            format!(
                "Connected ({} bucket(s) accessible) in {:.0} ms",
                buckets_found.len(),
                latency_ms
            )
        } else if status == StatusCode::FORBIDDEN {
            // Scoped bucket tokens (e.g. R2 bucket-scoped tokens) often return 403 on ListBuckets
            format!(
                "Endpoint reachable ({:.0} ms), ListBuckets returned 403 (normal for single-bucket scoped tokens)",
                latency_ms
            )
        } else {
            format!(
                "Endpoint returned HTTP {} ({:.0} ms)",
                status.as_u16(),
                latency_ms
            )
        };
        Ok(S3ProbeResult {
            ok: ok || status == StatusCode::FORBIDDEN,
            status_code: status.as_u16(),
            latency_ms,
            buckets_found,
            message,
        })
    }
}

fn parse_bucket_names_xml(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<Bucket>") {
        let after = &rest[start + 8..];
        let Some(end) = after.find("</Bucket>") else {
            break;
        };
        if let Some(name) = extract_tag(&after[..end], "Name") {
            if !name.is_empty() {
                out.push(name);
            }
        }
        rest = &after[end + 9..];
    }
    out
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

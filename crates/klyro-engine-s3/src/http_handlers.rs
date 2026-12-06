use crate::auth::verify_incoming_sigv4;
use crate::gateway::{BucketConfig, S3GatewayState};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::Utc;
use serde::Deserialize;
use std::collections::BTreeSet;

const MAX_S3_BODY_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct ListQuery {
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    delimiter: String,
}

fn xml_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn s3_error_xml(status: StatusCode, code: &str, message: &str) -> Response {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{}</Code><Message>{}</Message></Error>",
        xml_escape(code),
        xml_escape(message)
    );
    (status, [(header::CONTENT_TYPE, "application/xml")], body).into_response()
}

fn check_bucket_auth(
    bcfg: &BucketConfig,
    method: &str,
    uri: &Uri,
    headers: &HeaderMap,
    payload: &[u8],
) -> Result<(), Response> {
    let Some(ref creds) = bcfg.local_credentials else {
        return Ok(());
    };
    verify_incoming_sigv4(
        method,
        uri.path(),
        uri.query().unwrap_or(""),
        headers,
        payload,
        creds,
    )
    .map_err(|code| s3_error_xml(StatusCode::FORBIDDEN, code, "S3 SigV4 authentication failed"))
}

/// Parses a single HTTP `Range: bytes=start-end` header against a body of `total_len` bytes.
pub(crate) fn parse_byte_range(header_val: &str, total_len: usize) -> Option<(usize, usize)> {
    let spec = header_val.trim().strip_prefix("bytes=")?;
    let first = spec.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;
    if total_len == 0 {
        return None;
    }
    if start_s.is_empty() {
        let suffix: usize = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }
    let start: usize = start_s.parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        end_s.parse::<usize>().ok()?.min(total_len - 1)
    };
    (start <= end).then_some((start, end))
}

async fn head_bucket(
    State(state): State<S3GatewayState>,
    Path(bucket): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "HEAD", &uri, &headers, &[]) {
        return resp;
    }
    StatusCode::OK.into_response()
}

async fn head_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "HEAD", &uri, &headers, &[]) {
        return resp;
    }
    match state.get_bucket_object(&bucket, &key).await {
        Ok(obj) => {
            let mut resp = StatusCode::OK.into_response();
            let h = resp.headers_mut();
            if let Ok(v) = HeaderValue::from_str(&obj.content_type) {
                h.insert(header::CONTENT_TYPE, v);
            }
            if let Ok(v) = HeaderValue::from_str(&obj.etag) {
                h.insert(header::ETAG, v);
            }
            if let Ok(v) = HeaderValue::from_str(&obj.bytes.len().to_string()) {
                h.insert(header::CONTENT_LENGTH, v);
            }
            if let Ok(v) = HeaderValue::from_str(&Utc::now().to_rfc2822()) {
                h.insert(header::LAST_MODIFIED, v);
            }
            h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            h.insert("x-klyro-cache", HeaderValue::from_static(obj.cache_status));
            resp
        }
        Err((status, _, _)) => status.into_response(),
    }
}

async fn put_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "PUT", &uri, &headers, &body) {
        return resp;
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_string();

    match state
        .put_bucket_object(&bucket, &key, content_type, body.to_vec())
        .await
    {
        Ok((etag, backend_header)) => {
            let mut resp = StatusCode::OK.into_response();
            let h = resp.headers_mut();
            if let Ok(v) = HeaderValue::from_str(&etag) {
                h.insert(header::ETAG, v);
            }
            if let Ok(v) = HeaderValue::from_str(&backend_header) {
                h.insert("x-klyro-backend", v);
            }
            resp
        }
        Err((st, code, msg)) => s3_error_xml(st, code, &msg),
    }
}

async fn get_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "GET", &uri, &headers, &[]) {
        return resp;
    }
    match state.get_bucket_object(&bucket, &key).await {
        Ok(obj) => {
            let total = obj.bytes.len();
            let range_hdr = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
            let (status, payload, content_range) = if let Some(rh) = range_hdr {
                if let Some((start, end)) = parse_byte_range(rh, total) {
                    (
                        StatusCode::PARTIAL_CONTENT,
                        obj.bytes[start..=end].to_vec(),
                        Some(format!("bytes {start}-{end}/{total}")),
                    )
                } else {
                    return s3_error_xml(
                        StatusCode::RANGE_NOT_SATISFIABLE,
                        "InvalidRange",
                        "requested range is not satisfiable",
                    );
                }
            } else {
                (StatusCode::OK, obj.bytes, None)
            };

            let mut resp = (status, payload).into_response();
            let h = resp.headers_mut();
            if let Ok(v) = HeaderValue::from_str(&obj.content_type) {
                h.insert(header::CONTENT_TYPE, v);
            }
            if let Ok(v) = HeaderValue::from_str(&obj.etag) {
                h.insert(header::ETAG, v);
            }
            if let Some(cr) = content_range
                && let Ok(v) = HeaderValue::from_str(&cr)
            {
                h.insert(header::CONTENT_RANGE, v);
            }
            if let Ok(v) = HeaderValue::from_str(&Utc::now().to_rfc2822()) {
                h.insert(header::LAST_MODIFIED, v);
            }
            h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            h.insert("x-klyro-cache", HeaderValue::from_static(obj.cache_status));
            if let Ok(v) = HeaderValue::from_str(&obj.backend) {
                h.insert("x-klyro-backend", v);
            }
            resp
        }
        Err((st, code, msg)) => s3_error_xml(st, code, &msg),
    }
}

async fn delete_object(
    State(state): State<S3GatewayState>,
    Path((bucket, key)): Path<(String, String)>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "DELETE", &uri, &headers, &[]) {
        return resp;
    }
    match state.delete_bucket_object(&bucket, &key).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err((st, code, msg)) => s3_error_xml(st, code, &msg),
    }
}

async fn list_objects(
    State(state): State<S3GatewayState>,
    Path(bucket): Path<String>,
    Query(query): Query<ListQuery>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let Some(bcfg) = state.bucket(&bucket) else {
        return s3_error_xml(StatusCode::NOT_FOUND, "NoSuchBucket", "bucket not configured");
    };
    if let Err(resp) = check_bucket_auth(&bcfg, "GET", &uri, &headers, &[]) {
        return resp;
    }
    match state.list_bucket_entries(&bucket, &query.prefix).await {
        Ok(entries) => {
            let mut contents = Vec::new();
            let mut common_prefixes = BTreeSet::new();
            for item in entries {
                if !query.delimiter.is_empty() {
                    let rest = item.key.strip_prefix(&query.prefix).unwrap_or(&item.key);
                    if let Some(idx) = rest.find(&query.delimiter) {
                        let cp = format!(
                            "{}{}{}",
                            query.prefix,
                            &rest[..idx],
                            query.delimiter
                        );
                        common_prefixes.insert(cp);
                        continue;
                    }
                }
                contents.push(item);
            }
            let last_mod = Utc::now().format("%Y-%m-%dT%H:%M:%S.000Z").to_string();
            let key_count = contents.len() + common_prefixes.len();
            let mut xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>{}</Name><Prefix>{}</Prefix><KeyCount>{key_count}</KeyCount><MaxKeys>1000</MaxKeys><IsTruncated>false</IsTruncated>",
                xml_escape(&bucket),
                xml_escape(&query.prefix),
            );
            if !query.delimiter.is_empty() {
                xml.push_str(&format!("<Delimiter>{}</Delimiter>", xml_escape(&query.delimiter)));
            }
            for item in contents {
                xml.push_str(&format!(
                    "<Contents><Key>{}</Key><LastModified>{last_mod}</LastModified><ETag>{}</ETag><Size>{}</Size><StorageClass>STANDARD</StorageClass></Contents>",
                    xml_escape(&item.key),
                    xml_escape(&item.etag),
                    item.size,
                ));
            }
            for cp in common_prefixes {
                xml.push_str(&format!(
                    "<CommonPrefixes><Prefix>{}</Prefix></CommonPrefixes>",
                    xml_escape(&cp)
                ));
            }
            xml.push_str("</ListBucketResult>");
            (StatusCode::OK, [(header::CONTENT_TYPE, "application/xml")], xml).into_response()
        }
        Err((st, code, msg)) => s3_error_xml(st, code, &msg),
    }
}

pub fn build_s3_router(state: S3GatewayState) -> Router {
    Router::new()
        .route("/{bucket}", get(list_objects).head(head_bucket))
        .route(
            "/{bucket}/{*key}",
            get(get_object)
                .head(head_object)
                .put(put_object)
                .delete(delete_object),
        )
        .layer(DefaultBodyLimit::max(MAX_S3_BODY_BYTES))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::parse_byte_range;

    #[test]
    fn parses_standard_and_suffix_byte_ranges() {
        assert_eq!(parse_byte_range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(parse_byte_range("bytes=50-", 100), Some((50, 99)));
        assert_eq!(parse_byte_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_byte_range("bytes=90-500", 100), Some((90, 99)));
        assert_eq!(parse_byte_range("bytes=100-120", 100), None);
    }
}

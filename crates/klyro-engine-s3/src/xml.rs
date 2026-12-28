use crate::upstream::ObjectSummary;
use serde::Deserialize;

#[derive(Debug, Deserialize, Default)]
struct ListAllMyBucketsResult {
    #[serde(rename = "Buckets", default)]
    buckets: BucketsNode,
}

#[derive(Debug, Deserialize, Default)]
struct BucketsNode {
    #[serde(rename = "Bucket", default)]
    items: Vec<BucketEntry>,
}

#[derive(Debug, Deserialize)]
struct BucketEntry {
    #[serde(rename = "Name", default)]
    name: String,
}

#[derive(Debug, Deserialize, Default)]
struct ListBucketResult {
    #[serde(rename = "Contents", default)]
    contents: Vec<ContentEntry>,
}

#[derive(Debug, Deserialize)]
struct ContentEntry {
    #[serde(rename = "Key", default)]
    key: String,
    #[serde(rename = "Size", default)]
    size: String,
    #[serde(rename = "ETag", default)]
    etag: String,
}

pub(crate) fn parse_bucket_names_xml(xml: &str) -> Vec<String> {
    let Ok(parsed) = quick_xml::de::from_str::<ListAllMyBucketsResult>(xml) else {
        return Vec::new();
    };
    parsed
        .buckets
        .items
        .into_iter()
        .map(|b| b.name)
        .filter(|n| !n.is_empty())
        .collect()
}

pub(crate) fn parse_list_bucket_xml(xml: &str) -> Vec<ObjectSummary> {
    let Ok(parsed) = quick_xml::de::from_str::<ListBucketResult>(xml) else {
        return Vec::new();
    };
    parsed
        .contents
        .into_iter()
        .filter(|c| !c.key.is_empty())
        .map(|c| ObjectSummary {
            key: c.key,
            size: c.size.trim().parse::<u64>().unwrap_or(0),
            etag: c.etag,
        })
        .collect()
}

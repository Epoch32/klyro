use crate::upstream::ObjectSummary;

pub(crate) fn parse_bucket_names_xml(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<Bucket>") {
        let after = &rest[start + 8..];
        let Some(end) = after.find("</Bucket>") else {
            break;
        };
        if let Some(name) = extract_tag(&after[..end], "Name")
            && !name.is_empty()
        {
            out.push(name);
        }
        rest = &after[end + 9..];
    }
    out
}

pub(crate) fn parse_list_bucket_xml(xml: &str) -> Vec<ObjectSummary> {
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

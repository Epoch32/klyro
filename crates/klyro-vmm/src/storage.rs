use crate::VmmError;

/// Resolves a Klyro disk URI (`zfs://`, `lvm://`, `offload.<id>`, or image path) to a Linux block/image path.
pub fn resolve_disk_source(source: &str, images_dir: &str) -> Result<String, VmmError> {
    if let Some(dataset) = source.strip_prefix("zfs://") {
        if dataset.is_empty() || dataset.contains("..") {
            return Err(VmmError::InvalidDiskSource(source.into()));
        }
        return Ok(format!("/dev/zvol/{dataset}"));
    }
    if let Some(lv) = source.strip_prefix("lvm://") {
        if lv.is_empty() || lv.contains("..") {
            return Err(VmmError::InvalidDiskSource(source.into()));
        }
        return Ok(format!("/dev/{lv}"));
    }
    if let Some(offload_id) = source.strip_prefix("offload.") {
        if offload_id.is_empty() {
            return Err(VmmError::InvalidDiskSource(source.into()));
        }
        return Ok(format!("/dev/klyro-ublk/{offload_id}"));
    }
    if source.starts_with('/') {
        return Ok(source.to_string());
    }
    let direct = std::path::Path::new(images_dir).join(source);
    if direct.is_file()
        || source.ends_with(".raw")
        || source.ends_with(".qcow2")
        || source.ends_with(".img")
        || source.ends_with(".iso")
    {
        return Ok(direct.display().to_string());
    }
    for ext in ["raw", "qcow2", "img", "iso"] {
        let candidate = std::path::Path::new(images_dir).join(format!("{source}.{ext}"));
        if candidate.is_file() {
            return Ok(candidate.display().to_string());
        }
    }
    Ok(format!("{images_dir}/{source}.raw"))
}

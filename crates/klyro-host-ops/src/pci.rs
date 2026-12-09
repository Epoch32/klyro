use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct PciDeviceInfo {
    pub address: String,
    pub vendor_id: String,
    pub device_id: String,
    pub class_code: String,
    pub class_name: String,
    pub description: String,
    pub driver: Option<String>,
    pub iommu_group: Option<u32>,
    pub vfio_bound: bool,
    pub is_gpu: bool,
    pub is_usb: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostPciSnapshot {
    pub iommu_enabled: bool,
    pub vfio_loaded: bool,
    pub devices: Vec<PciDeviceInfo>,
}

/// Validates and normalizes a PCI BDF address (`DDDD:BB:DD.F` or `BB:DD.F` -> `0000:BB:DD.F`).
pub fn validate_pci_address(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let full = if trimmed.matches(':').count() == 1 {
        format!("0000:{trimmed}")
    } else {
        trimmed
    };
    let parts: Vec<&str> = full.split(':').collect();
    if parts.len() != 3 {
        return Err(format!("invalid PCI address '{raw}' (expected DDDD:BB:DD.F)"));
    }
    let domain = parts[0];
    let bus = parts[1];
    let mut dev_fn = parts[2].split('.');
    let Some(dev) = dev_fn.next() else {
        return Err(format!("invalid PCI address '{raw}'"));
    };
    let Some(func) = dev_fn.next() else {
        return Err(format!("invalid PCI address '{raw}'"));
    };
    if dev_fn.next().is_some()
        || domain.len() != 4
        || bus.len() != 2
        || dev.len() != 2
        || func.len() != 1
        || !domain.chars().all(|c| c.is_ascii_hexdigit())
        || !bus.chars().all(|c| c.is_ascii_hexdigit())
        || !dev.chars().all(|c| c.is_ascii_hexdigit())
        || !func.chars().all(|c| matches!(c, '0'..='7'))
    {
        return Err(format!("invalid PCI address '{raw}' (expected DDDD:BB:DD.F)"));
    }
    Ok(full)
}

pub fn classify_pci_class(class_hex: &str) -> (&'static str, bool, bool) {
    let clean = class_hex.trim().trim_start_matches("0x").to_ascii_lowercase();
    let prefix4 = clean.get(0..4).unwrap_or("");
    let prefix2 = clean.get(0..2).unwrap_or("");
    match prefix4 {
        "0300" => ("VGA Controller", true, false),
        "0302" => ("3D GPU Controller", true, false),
        "0380" => ("Display Controller", true, false),
        "0c03" => ("USB Controller", false, true),
        "0403" => ("Audio Device", false, false),
        "0108" => ("NVMe Controller", false, false),
        "0106" => ("SATA Controller", false, false),
        "0200" => ("Ethernet Controller", false, false),
        "0280" => ("Wireless Controller", false, false),
        _ => match prefix2 {
            "01" => ("Storage Controller", false, false),
            "02" => ("Network Controller", false, false),
            "03" => ("Display Controller", true, false),
            "04" => ("Multimedia Device", false, false),
            "06" => ("PCI Bridge", false, false),
            "0c" => ("Serial Bus Controller", false, false),
            _ => ("PCI Device", false, false),
        },
    }
}

/// Parses `lspci -mm -D` lines into a map of `address -> "Vendor Device"`.
pub fn parse_lspci_mm(output: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in output.lines() {
        let mut fields = Vec::new();
        let mut cur = String::new();
        let mut in_quotes = false;
        for ch in line.chars() {
            match ch {
                '"' => in_quotes = !in_quotes,
                ' ' if !in_quotes => {
                    if !cur.is_empty() {
                        fields.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(ch),
            }
        }
        if !cur.is_empty() {
            fields.push(cur);
        }
        if fields.len() >= 4 {
            let addr = fields[0].to_ascii_lowercase();
            let desc = format!("{} {}", fields[2].trim(), fields[3].trim())
                .trim()
                .to_string();
            if !desc.is_empty() {
                map.insert(addr, desc);
            }
        }
    }
    map
}

fn read_lspci_descriptions() -> BTreeMap<String, String> {
    let Ok(out) = Command::new("lspci").args(["-mm", "-D"]).output() else {
        return BTreeMap::new();
    };
    if !out.status.success() {
        return BTreeMap::new();
    }
    parse_lspci_mm(&String::from_utf8_lossy(&out.stdout))
}

pub fn list_host_pci_devices() -> HostPciSnapshot {
    let iommu_dir = Path::new("/sys/kernel/iommu_groups");
    let iommu_enabled = fs::read_dir(iommu_dir)
        .ok()
        .and_then(|mut it| it.next())
        .is_some();
    let vfio_loaded = Path::new("/sys/bus/pci/drivers/vfio-pci").exists();
    let descriptions = read_lspci_descriptions();

    let mut devices = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") {
        for entry in entries.flatten() {
            let addr = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let dev_path = entry.path();
            let vendor_id = read_hex_trim(&dev_path.join("vendor"));
            let device_id = read_hex_trim(&dev_path.join("device"));
            let class_code = read_hex_trim(&dev_path.join("class"));
            let (class_name, is_gpu, is_usb) = classify_pci_class(&class_code);

            // Skip uninteresting host/PCI bridges unless already bound to vfio-pci
            let driver = fs::read_link(dev_path.join("driver"))
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            let vfio_bound = driver.as_deref() == Some("vfio-pci");
            if class_name == "PCI Bridge" && !vfio_bound {
                continue;
            }

            let iommu_group = fs::read_link(dev_path.join("iommu_group"))
                .ok()
                .and_then(|p| p.file_name().and_then(|n| n.to_str()?.parse::<u32>().ok()));

            let description = descriptions
                .get(&addr)
                .cloned()
                .unwrap_or_else(|| format!("{class_name} [{vendor_id}:{device_id}]"));

            devices.push(PciDeviceInfo {
                address: addr,
                vendor_id,
                device_id,
                class_code,
                class_name: class_name.to_string(),
                description,
                driver,
                iommu_group,
                vfio_bound,
                is_gpu,
                is_usb,
            });
        }
    }

    devices.sort_by(|a, b| {
        b.vfio_bound
            .cmp(&a.vfio_bound)
            .then_with(|| b.is_gpu.cmp(&a.is_gpu))
            .then_with(|| b.is_usb.cmp(&a.is_usb))
            .then_with(|| a.address.cmp(&b.address))
    });

    HostPciSnapshot {
        iommu_enabled,
        vfio_loaded,
        devices,
    }
}

fn read_hex_trim(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().trim_start_matches("0x").to_ascii_lowercase())
        .unwrap_or_default()
}

/// Binds or unbinds a PCI device to/from `vfio-pci` via sysfs `driver_override`.
pub fn set_pci_vfio_binding(raw_addr: &str, bind: bool) -> Result<String, String> {
    let addr = validate_pci_address(raw_addr)?;
    let dev_dir = Path::new("/sys/bus/pci/devices").join(&addr);
    if !dev_dir.exists() {
        return Err(format!("PCI device '{addr}' not found in /sys/bus/pci/devices"));
    }

    if bind {
        let _ = Command::new("modprobe").arg("vfio-pci").status();
        if !Path::new("/sys/bus/pci/drivers/vfio-pci").exists() {
            return Err("vfio-pci kernel module is not available on this host".into());
        }
        // Unbind current driver if different from vfio-pci
        let cur_driver = fs::read_link(dev_dir.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        if cur_driver.as_deref() == Some("vfio-pci") {
            return Ok(format!("PCI device {addr} is already bound to vfio-pci"));
        }
        if cur_driver.is_some() {
            fs::write(dev_dir.join("driver/unbind"), &addr)
                .map_err(|e| format!("failed to unbind current driver for {addr}: {e}"))?;
        }
        fs::write(dev_dir.join("driver_override"), "vfio-pci")
            .map_err(|e| format!("failed to set driver_override for {addr}: {e}"))?;
        fs::write("/sys/bus/pci/drivers_probe", &addr)
            .map_err(|e| format!("failed to probe vfio-pci for {addr}: {e}"))?;
        Ok(format!("Bound PCI device {addr} to vfio-pci"))
    } else {
        if dev_dir.join("driver").exists() {
            let _ = fs::write(dev_dir.join("driver/unbind"), &addr);
        }
        fs::write(dev_dir.join("driver_override"), "")
            .map_err(|e| format!("failed to clear driver_override for {addr}: {e}"))?;
        let _ = fs::write("/sys/bus/pci/drivers_probe", &addr);
        Ok(format!("Released PCI device {addr} from vfio-pci"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_normalizes_pci_addresses() {
        assert_eq!(validate_pci_address("01:00.0").unwrap(), "0000:01:00.0");
        assert_eq!(validate_pci_address("0000:0A:00.1").unwrap(), "0000:0a:00.1");
        assert!(validate_pci_address("0000:01:00.9").is_err());
        assert!(validate_pci_address("../etc/passwd").is_err());
    }

    #[test]
    fn classifies_gpu_and_usb_classes() {
        assert_eq!(classify_pci_class("0x030000"), ("VGA Controller", true, false));
        assert_eq!(classify_pci_class("0x030200"), ("3D GPU Controller", true, false));
        assert_eq!(classify_pci_class("0x0c0330"), ("USB Controller", false, true));
    }

    #[test]
    fn parses_lspci_machine_readable_output() {
        let sample = "0000:01:00.0 \"VGA compatible controller\" \"NVIDIA Corporation\" \"GA106 [GeForce RTX 3060]\" -ra1\n";
        let map = parse_lspci_mm(sample);
        assert_eq!(
            map.get("0000:01:00.0").map(String::as_str),
            Some("NVIDIA Corporation GA106 [GeForce RTX 3060]")
        );
    }
}

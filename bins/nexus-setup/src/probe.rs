use std::fs;
use std::net::UdpSocket;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct HardwareSummary {
    pub cpu_cores: usize,
    pub total_ram_gib: u64,
    pub kvm_available: bool,
    pub gpu_detected: bool,
    pub disks: Vec<String>,
    pub primary_ip: String,
}

impl HardwareSummary {
    pub fn probe() -> Self {
        let cpu_cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1);
        let total_ram_gib = read_total_ram_gib();
        let kvm_available = Path::new("/dev/kvm").exists();
        let gpu_detected = Path::new("/dev/dri/renderD128").exists()
            || Path::new("/dev/nvidia0").exists();
        let disks = detect_block_disks();
        let primary_ip = detect_primary_ip().unwrap_or_else(|| "127.0.0.1".into());
        Self {
            cpu_cores,
            total_ram_gib,
            kvm_available,
            gpu_detected,
            disks,
            primary_ip,
        }
    }
}

fn read_total_ram_gib() -> u64 {
    let Ok(raw) = fs::read_to_string("/proc/meminfo") else {
        return 0;
    };
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kib: u64 = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            return kib / (1024 * 1024);
        }
    }
    0
}

fn detect_block_disks() -> Vec<String> {
    let mut disks = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/block") else {
        return disks;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("sd") || name.starts_with("nvme") || name.starts_with("vd") {
            disks.push(format!("/dev/{name}"));
        }
    }
    disks.sort();
    disks
}

fn detect_primary_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    Some(sock.local_addr().ok()?.ip().to_string())
}

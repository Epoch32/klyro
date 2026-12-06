use super::disks::NvmeSmartInfo;
use std::fs::OpenOptions;
use std::os::unix::io::AsRawFd;

/// Linux `<linux/nvme_ioctl.h>` `struct nvme_passthru_cmd` (`nvme_admin_cmd`), 72 bytes.
#[repr(C)]
#[derive(Default)]
struct NvmeAdminCmd {
    opcode: u8,
    flags: u8,
    rsvd1: u16,
    nsid: u32,
    cdw2: u32,
    cdw3: u32,
    metadata: u64,
    addr: u64,
    metadata_len: u32,
    data_len: u32,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
    cdw13: u32,
    cdw14: u32,
    cdw15: u32,
    timeout_ms: u32,
    result: u32,
}

/// `_IOWR('N', 0x41, struct nvme_admin_cmd)` on Linux x86_64 / aarch64.
const NVME_IOCTL_ADMIN_CMD: libc::c_ulong = 0xC048_4E41;
const NVME_ADMIN_GET_LOG_PAGE: u8 = 0x02;
const NVME_LOG_SMART: u32 = 0x02;
const NVME_NSID_ALL: u32 = 0xFFFF_FFFF;

fn read_u128_le(buf: &[u8], offset: usize) -> u64 {
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&buf[offset..offset + 16]);
    let val = u128::from_le_bytes(bytes);
    val.min(u128::from(u64::MAX)) as u64
}

/// Decode a standard 512-byte NVMe SMART / Health Information Log (Log Page 0x02)
/// into `NvmeSmartInfo`.
pub fn merge_nvme_smart_bytes(info: &mut NvmeSmartInfo, buf: &[u8; 512]) {
    let cw = u64::from(buf[0]);
    info.critical_warning = Some(cw);
    info.smart_healthy = Some(cw == 0);

    let temp_k = u16::from_le_bytes([buf[1], buf[2]]);
    if temp_k > 200 {
        info.temperature_c = Some(i32::from(temp_k) - 273);
    }

    info.available_spare = Some(buf[3].min(100));
    info.available_spare_threshold = Some(buf[4].min(100));
    info.percentage_used = Some(buf[5]);

    let units_read = read_u128_le(buf, 32);
    let units_written = read_u128_le(buf, 48);
    // NVMe spec: 1 data unit = 1,000 * 512 bytes = 512,000 bytes
    info.data_read_bytes = Some(units_read.saturating_mul(512_000));
    info.data_written_bytes = Some(units_written.saturating_mul(512_000));

    info.power_cycles = Some(read_u128_le(buf, 112));
    info.power_on_hours = Some(read_u128_le(buf, 128));
    info.unsafe_shutdowns = Some(read_u128_le(buf, 144));
    info.media_errors = Some(read_u128_le(buf, 160));
}

/// Issue a direct Linux `NVME_IOCTL_ADMIN_CMD` Get Log Page (0x02) to read NVMe SMART
/// telemetry without requiring `nvme-cli` or `smartmontools`.
#[cfg(target_os = "linux")]
pub fn probe_nvme_smart_ioctl(dev_path: &str, info: &mut NvmeSmartInfo) -> bool {
    let Ok(file) = OpenOptions::new().read(true).open(dev_path) else {
        return false;
    };
    let mut buf = [0u8; 512];
    // NUMDL = (512 / 4) - 1 = 127 dwords in bits 27:16, LID = 0x02 in bits 7:0
    let numdl: u32 = (512 / 4) - 1;
    let mut cmd = NvmeAdminCmd {
        opcode: NVME_ADMIN_GET_LOG_PAGE,
        nsid: NVME_NSID_ALL,
        addr: buf.as_mut_ptr() as u64,
        data_len: 512,
        cdw10: NVME_LOG_SMART | (numdl << 16),
        timeout_ms: 5_000,
        ..Default::default()
    };

    let rc = unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            NVME_IOCTL_ADMIN_CMD as libc::Ioctl,
            &mut cmd as *mut NvmeAdminCmd,
        )
    };
    if rc == 0 {
        merge_nvme_smart_bytes(info, &buf);
        true
    } else {
        false
    }
}

#[cfg(not(target_os = "linux"))]
pub fn probe_nvme_smart_ioctl(_dev_path: &str, _info: &mut NvmeSmartInfo) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_cmd_size_matches_linux_uapi() {
        assert_eq!(std::mem::size_of::<NvmeAdminCmd>(), 72);
    }

    #[test]
    fn decodes_raw_512b_nvme_smart_page() {
        let mut buf = [0u8; 512];
        buf[0] = 0; // critical_warning = 0 (healthy)
        let temp_k: u16 = 308; // 35 C
        buf[1..3].copy_from_slice(&temp_k.to_le_bytes());
        buf[3] = 100; // available_spare
        buf[4] = 10; // spare_threshold
        buf[5] = 3; // percentage_used = 3%
        buf[32..48].copy_from_slice(&1_000_000u128.to_le_bytes());
        buf[48..64].copy_from_slice(&2_000_000u128.to_le_bytes());
        buf[112..128].copy_from_slice(&27u128.to_le_bytes());
        buf[128..144].copy_from_slice(&4510u128.to_le_bytes());
        buf[144..160].copy_from_slice(&2u128.to_le_bytes());
        buf[160..176].copy_from_slice(&0u128.to_le_bytes());

        let mut info = NvmeSmartInfo {
            controller: "nvme1".into(),
            ..Default::default()
        };
        merge_nvme_smart_bytes(&mut info, &buf);
        assert_eq!(info.smart_healthy, Some(true));
        assert_eq!(info.temperature_c, Some(35));
        assert_eq!(info.available_spare, Some(100));
        assert_eq!(info.percentage_used, Some(3));
        assert_eq!(info.data_read_bytes, Some(512_000_000_000));
        assert_eq!(info.data_written_bytes, Some(1_024_000_000_000));
        assert_eq!(info.power_cycles, Some(27));
        assert_eq!(info.power_on_hours, Some(4510));
        assert_eq!(info.unsafe_shutdowns, Some(2));
        assert_eq!(info.media_errors, Some(0));
    }
}

const SECTOR_SIZE: usize = 2048;

fn write_both_u16(buf: &mut [u8], off: usize, val: u16) {
    buf[off..off + 2].copy_from_slice(&val.to_le_bytes());
    buf[off + 2..off + 4].copy_from_slice(&val.to_be_bytes());
}

fn write_both_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
    buf[off + 4..off + 8].copy_from_slice(&val.to_be_bytes());
}

fn encode_utf16be(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 2);
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

fn iso9660_short_name(name: &str) -> Vec<u8> {
    let mut base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .take(8)
        .collect();
    base.push_str(".;1");
    base.into_bytes()
}

fn build_dir_record(lba: u32, size: u32, is_dir: bool, file_id: &[u8]) -> Vec<u8> {
    let mut len = 33 + file_id.len();
    if len % 2 != 0 {
        len += 1;
    }
    let mut rec = vec![0u8; len];
    rec[0] = len as u8;
    write_both_u32(&mut rec, 2, lba);
    write_both_u32(&mut rec, 10, size);
    // Recording date: 2026-01-01 00:00:00 UTC
    rec[18] = 126; // years since 1900
    rec[19] = 1;
    rec[20] = 1;
    rec[25] = if is_dir { 0x02 } else { 0x00 };
    write_both_u16(&mut rec, 28, 1); // volume sequence number
    rec[32] = file_id.len() as u8;
    rec[33..33 + file_id.len()].copy_from_slice(file_id);
    rec
}

fn build_path_table(root_lba: u32, big_endian: bool) -> Vec<u8> {
    let mut pt = vec![0u8; 10];
    pt[0] = 1; // name length = 1 (root)
    pt[1] = 0; // ext attr len
    if big_endian {
        pt[2..6].copy_from_slice(&root_lba.to_be_bytes());
        pt[6..8].copy_from_slice(&1u16.to_be_bytes());
    } else {
        pt[2..6].copy_from_slice(&root_lba.to_le_bytes());
        pt[6..8].copy_from_slice(&1u16.to_le_bytes());
    }
    pt[8] = 0; // root identifier
    pt[9] = 0; // pad
    pt
}

/// Pure-Rust ISO 9660 + Joliet (Level 3) single-directory image builder for NoCloud `cidata` ISOs.
pub(crate) fn build_joliet_iso(volume_label: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
    const PVD_LBA: u32 = 16;
    const SVD_LBA: u32 = 17;
    const TERM_LBA: u32 = 18;
    const PRI_ROOT_LBA: u32 = 19;
    const JOL_ROOT_LBA: u32 = 20;
    const PRI_PT_L_LBA: u32 = 21;
    const PRI_PT_M_LBA: u32 = 22;
    const JOL_PT_L_LBA: u32 = 23;
    const JOL_PT_M_LBA: u32 = 24;
    const FIRST_DATA_LBA: u32 = 25;

    let mut file_extents: Vec<(&str, &[u8], u32)> = Vec::with_capacity(files.len());
    let mut next_lba = FIRST_DATA_LBA;
    for &(name, data) in files {
        let sectors = data.len().div_ceil(SECTOR_SIZE).max(1) as u32;
        file_extents.push((name, data, next_lba));
        next_lba += sectors;
    }
    let total_sectors = next_lba;

    let mut pri_root = vec![0u8; SECTOR_SIZE];
    let mut jol_root = vec![0u8; SECTOR_SIZE];

    let mut pri_pos = 0usize;
    let mut jol_pos = 0usize;

    for rec in [
        build_dir_record(PRI_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x00]),
        build_dir_record(PRI_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x01]),
    ] {
        pri_root[pri_pos..pri_pos + rec.len()].copy_from_slice(&rec);
        pri_pos += rec.len();
    }
    for rec in [
        build_dir_record(JOL_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x00]),
        build_dir_record(JOL_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x01]),
    ] {
        jol_root[jol_pos..jol_pos + rec.len()].copy_from_slice(&rec);
        jol_pos += rec.len();
    }

    for &(name, data, lba) in &file_extents {
        let pri_id = iso9660_short_name(name);
        let pri_rec = build_dir_record(lba, data.len() as u32, false, &pri_id);
        pri_root[pri_pos..pri_pos + pri_rec.len()].copy_from_slice(&pri_rec);
        pri_pos += pri_rec.len();

        let jol_id = encode_utf16be(name);
        let jol_rec = build_dir_record(lba, data.len() as u32, false, &jol_id);
        jol_root[jol_pos..jol_pos + jol_rec.len()].copy_from_slice(&jol_rec);
        jol_pos += jol_rec.len();
    }

    let mut img = vec![0u8; total_sectors as usize * SECTOR_SIZE];

    // Primary Volume Descriptor (sector 16)
    {
        let pvd = &mut img[PVD_LBA as usize * SECTOR_SIZE..(PVD_LBA as usize + 1) * SECTOR_SIZE];
        pvd[0] = 0x01;
        pvd[1..6].copy_from_slice(b"CD001");
        pvd[6] = 0x01;
        pvd[8..40].fill(b' ');
        pvd[8..13].copy_from_slice(b"LINUX");
        pvd[40..72].fill(b' ');
        let label_bytes = volume_label.as_bytes();
        let l_len = label_bytes.len().min(32);
        pvd[40..40 + l_len].copy_from_slice(&label_bytes[..l_len]);
        write_both_u32(pvd, 80, total_sectors);
        write_both_u16(pvd, 120, 1);
        write_both_u16(pvd, 124, 1);
        write_both_u16(pvd, 128, SECTOR_SIZE as u16);
        write_both_u32(pvd, 132, 10);
        pvd[140..144].copy_from_slice(&PRI_PT_L_LBA.to_le_bytes());
        pvd[148..152].copy_from_slice(&PRI_PT_M_LBA.to_be_bytes());
        let root_rec = build_dir_record(PRI_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x00]);
        pvd[156..156 + root_rec.len()].copy_from_slice(&root_rec);
        pvd[881] = 0x01;
    }

    // Supplementary Volume Descriptor — Joliet Level 3 (sector 17)
    {
        let svd = &mut img[SVD_LBA as usize * SECTOR_SIZE..(SVD_LBA as usize + 1) * SECTOR_SIZE];
        svd[0] = 0x02;
        svd[1..6].copy_from_slice(b"CD001");
        svd[6] = 0x01;
        for i in (8..72).step_by(2) {
            svd[i] = 0x00;
            svd[i + 1] = b' ';
        }
        let sys_u16 = encode_utf16be("LINUX");
        svd[8..8 + sys_u16.len()].copy_from_slice(&sys_u16);
        let label_u16 = encode_utf16be(volume_label);
        let l_len = label_u16.len().min(32);
        svd[40..40 + l_len].copy_from_slice(&label_u16[..l_len]);
        write_both_u32(svd, 80, total_sectors);
        svd[88..91].copy_from_slice(&[0x25, 0x2F, 0x45]);
        write_both_u16(svd, 120, 1);
        write_both_u16(svd, 124, 1);
        write_both_u16(svd, 128, SECTOR_SIZE as u16);
        write_both_u32(svd, 132, 10);
        svd[140..144].copy_from_slice(&JOL_PT_L_LBA.to_le_bytes());
        svd[148..152].copy_from_slice(&JOL_PT_M_LBA.to_be_bytes());
        let root_rec = build_dir_record(JOL_ROOT_LBA, SECTOR_SIZE as u32, true, &[0x00]);
        svd[156..156 + root_rec.len()].copy_from_slice(&root_rec);
        svd[881] = 0x01;
    }

    // Volume Descriptor Set Terminator (sector 18)
    {
        let term = &mut img[TERM_LBA as usize * SECTOR_SIZE..(TERM_LBA as usize + 1) * SECTOR_SIZE];
        term[0] = 0xFF;
        term[1..6].copy_from_slice(b"CD001");
        term[6] = 0x01;
    }

    img[PRI_ROOT_LBA as usize * SECTOR_SIZE..(PRI_ROOT_LBA as usize + 1) * SECTOR_SIZE]
        .copy_from_slice(&pri_root);
    img[JOL_ROOT_LBA as usize * SECTOR_SIZE..(JOL_ROOT_LBA as usize + 1) * SECTOR_SIZE]
        .copy_from_slice(&jol_root);

    let pri_pt_l = build_path_table(PRI_ROOT_LBA, false);
    let pri_pt_m = build_path_table(PRI_ROOT_LBA, true);
    let jol_pt_l = build_path_table(JOL_ROOT_LBA, false);
    let jol_pt_m = build_path_table(JOL_ROOT_LBA, true);

    img[PRI_PT_L_LBA as usize * SECTOR_SIZE..PRI_PT_L_LBA as usize * SECTOR_SIZE + pri_pt_l.len()]
        .copy_from_slice(&pri_pt_l);
    img[PRI_PT_M_LBA as usize * SECTOR_SIZE..PRI_PT_M_LBA as usize * SECTOR_SIZE + pri_pt_m.len()]
        .copy_from_slice(&pri_pt_m);
    img[JOL_PT_L_LBA as usize * SECTOR_SIZE..JOL_PT_L_LBA as usize * SECTOR_SIZE + jol_pt_l.len()]
        .copy_from_slice(&jol_pt_l);
    img[JOL_PT_M_LBA as usize * SECTOR_SIZE..JOL_PT_M_LBA as usize * SECTOR_SIZE + jol_pt_m.len()]
        .copy_from_slice(&jol_pt_m);

    for &(_, data, lba) in &file_extents {
        let start = lba as usize * SECTOR_SIZE;
        img[start..start + data.len()].copy_from_slice(data);
    }

    img
}

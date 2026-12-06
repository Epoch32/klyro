//! QR code matrix generator for WireGuard client configs.
//! Prefers `qrencode` when installed on the host, with a pure-Rust ISO/IEC 18004
//! byte-mode (EC Level L, Versions 1..=20) fallback so QR codes always work offline.

use crate::system::host::resolve_binary;
use std::io::Write;
use std::process::{Command, Stdio};

/// Encodes `text` into a square QR matrix represented as rows of `'#'` (dark) and `'.'` (light).
pub fn encode_qr_matrix(text: &str) -> Result<Vec<String>, String> {
    if let Some(bin) = resolve_binary("qrencode")
        && let Ok(rows) = run_qrencode_ascii(&bin, text)
    {
        return Ok(rows);
    }
    encode_qr_pure_rust(text.as_bytes())
}

fn run_qrencode_ascii(bin: &std::path::Path, text: &str) -> Result<Vec<String>, String> {
    let mut child = Command::new(bin)
        .args(["-t", "ASCII", "-m", "0", "-l", "M", "-o", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("qrencode exited non-zero".into());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut rows = Vec::new();
    for line in stdout.lines() {
        if line.is_empty() {
            continue;
        }
        let bytes = line.as_bytes();
        let mut row = String::with_capacity(bytes.len() / 2);
        let mut i = 0;
        while i + 1 < bytes.len() {
            row.push(if bytes[i] == b'#' { '#' } else { '.' });
            i += 2;
        }
        if !row.is_empty() {
            rows.push(row);
        }
    }
    if rows.is_empty() || rows.len() != rows[0].len() {
        return Err("invalid qrencode output".into());
    }
    Ok(rows)
}

// --- Pure-Rust ISO/IEC 18004 Byte-Mode EC-L QR Encoder (Versions 1..=20) ---

struct VersionSpec {
    version: usize,
    total_data_cw: usize,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data_cw: usize,
    g2_blocks: usize,
    g2_data_cw: usize,
    align: &'static [usize],
}

// ISO/IEC 18004 Table 9 (EC Level L) for Versions 1..=20 (up to 858 bytes in byte mode).
const SPECS_L: &[VersionSpec] = &[
    VersionSpec { version: 1, total_data_cw: 19, ec_per_block: 7, g1_blocks: 1, g1_data_cw: 19, g2_blocks: 0, g2_data_cw: 0, align: &[] },
    VersionSpec { version: 2, total_data_cw: 34, ec_per_block: 10, g1_blocks: 1, g1_data_cw: 34, g2_blocks: 0, g2_data_cw: 0, align: &[6, 18] },
    VersionSpec { version: 3, total_data_cw: 55, ec_per_block: 15, g1_blocks: 1, g1_data_cw: 55, g2_blocks: 0, g2_data_cw: 0, align: &[6, 22] },
    VersionSpec { version: 4, total_data_cw: 80, ec_per_block: 20, g1_blocks: 1, g1_data_cw: 80, g2_blocks: 0, g2_data_cw: 0, align: &[6, 26] },
    VersionSpec { version: 5, total_data_cw: 108, ec_per_block: 26, g1_blocks: 1, g1_data_cw: 108, g2_blocks: 0, g2_data_cw: 0, align: &[6, 30] },
    VersionSpec { version: 6, total_data_cw: 136, ec_per_block: 18, g1_blocks: 2, g1_data_cw: 68, g2_blocks: 0, g2_data_cw: 0, align: &[6, 34] },
    VersionSpec { version: 7, total_data_cw: 156, ec_per_block: 20, g1_blocks: 2, g1_data_cw: 78, g2_blocks: 0, g2_data_cw: 0, align: &[6, 22, 38] },
    VersionSpec { version: 8, total_data_cw: 194, ec_per_block: 24, g1_blocks: 2, g1_data_cw: 97, g2_blocks: 0, g2_data_cw: 0, align: &[6, 24, 42] },
    VersionSpec { version: 9, total_data_cw: 232, ec_per_block: 30, g1_blocks: 2, g1_data_cw: 116, g2_blocks: 0, g2_data_cw: 0, align: &[6, 26, 46] },
    VersionSpec { version: 10, total_data_cw: 274, ec_per_block: 18, g1_blocks: 2, g1_data_cw: 68, g2_blocks: 2, g2_data_cw: 69, align: &[6, 28, 50] },
    VersionSpec { version: 11, total_data_cw: 324, ec_per_block: 20, g1_blocks: 4, g1_data_cw: 81, g2_blocks: 0, g2_data_cw: 0, align: &[6, 30, 54] },
    VersionSpec { version: 12, total_data_cw: 370, ec_per_block: 24, g1_blocks: 2, g1_data_cw: 92, g2_blocks: 2, g2_data_cw: 93, align: &[6, 32, 58] },
    VersionSpec { version: 13, total_data_cw: 428, ec_per_block: 26, g1_blocks: 4, g1_data_cw: 107, g2_blocks: 0, g2_data_cw: 0, align: &[6, 34, 62] },
    VersionSpec { version: 14, total_data_cw: 461, ec_per_block: 30, g1_blocks: 3, g1_data_cw: 115, g2_blocks: 1, g2_data_cw: 116, align: &[6, 26, 46, 66] },
    VersionSpec { version: 15, total_data_cw: 523, ec_per_block: 22, g1_blocks: 5, g1_data_cw: 87, g2_blocks: 1, g2_data_cw: 88, align: &[6, 26, 48, 70] },
    VersionSpec { version: 16, total_data_cw: 589, ec_per_block: 24, g1_blocks: 5, g1_data_cw: 98, g2_blocks: 1, g2_data_cw: 99, align: &[6, 26, 50, 74] },
    VersionSpec { version: 17, total_data_cw: 647, ec_per_block: 28, g1_blocks: 1, g1_data_cw: 107, g2_blocks: 5, g2_data_cw: 108, align: &[6, 30, 54, 78] },
    VersionSpec { version: 18, total_data_cw: 721, ec_per_block: 30, g1_blocks: 5, g1_data_cw: 120, g2_blocks: 1, g2_data_cw: 121, align: &[6, 30, 56, 82] },
    VersionSpec { version: 19, total_data_cw: 795, ec_per_block: 28, g1_blocks: 3, g1_data_cw: 113, g2_blocks: 4, g2_data_cw: 114, align: &[6, 30, 58, 86] },
    VersionSpec { version: 20, total_data_cw: 861, ec_per_block: 28, g1_blocks: 3, g1_data_cw: 107, g2_blocks: 5, g2_data_cw: 108, align: &[6, 34, 62, 90] },
];

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1d;
        }
        b >>= 1;
    }
    p
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], degree: usize) -> Vec<u8> {
    let gen_poly = rs_generator(degree);
    let mut rem = vec![0u8; degree];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[degree - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(&gen_poly[1..]) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

fn encode_data_codewords(payload: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let mut bits = Vec::with_capacity(spec.total_data_cw * 8);
    let push_bits = |bits: &mut Vec<bool>, val: usize, len: usize| {
        for i in (0..len).rev() {
            bits.push(((val >> i) & 1) != 0);
        }
    };
    // Byte mode indicator (0100) + character count (8 bits for v1..9, 16 bits for v10..40)
    push_bits(&mut bits, 0b0100, 4);
    let count_bits = if spec.version <= 9 { 8 } else { 16 };
    push_bits(&mut bits, payload.len(), count_bits);
    for &b in payload {
        push_bits(&mut bits, b as usize, 8);
    }
    let cap_bits = spec.total_data_cw * 8;
    let term = (cap_bits.saturating_sub(bits.len())).min(4);
    push_bits(&mut bits, 0, term);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut cw = Vec::with_capacity(spec.total_data_cw);
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        cw.push(byte);
    }
    let mut pad_toggle = false;
    while cw.len() < spec.total_data_cw {
        cw.push(if pad_toggle { 0x11 } else { 0xEC });
        pad_toggle = !pad_toggle;
    }
    cw
}

fn interleave_blocks(data_cw: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let mut data_blocks: Vec<&[u8]> = Vec::new();
    let mut ec_blocks: Vec<Vec<u8>> = Vec::new();
    let mut offset = 0;
    for _ in 0..spec.g1_blocks {
        let blk = &data_cw[offset..offset + spec.g1_data_cw];
        offset += spec.g1_data_cw;
        ec_blocks.push(rs_remainder(blk, spec.ec_per_block));
        data_blocks.push(blk);
    }
    for _ in 0..spec.g2_blocks {
        let blk = &data_cw[offset..offset + spec.g2_data_cw];
        offset += spec.g2_data_cw;
        ec_blocks.push(rs_remainder(blk, spec.ec_per_block));
        data_blocks.push(blk);
    }
    let max_data = spec.g1_data_cw.max(spec.g2_data_cw);
    let mut out = Vec::new();
    for i in 0..max_data {
        for blk in &data_blocks {
            if i < blk.len() {
                out.push(blk[i]);
            }
        }
    }
    for i in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            out.push(ec[i]);
        }
    }
    out
}

fn bch_format_bits(mask: u32) -> u32 {
    // EC Level L = 01
    let data = (0b01u32 << 3) | (mask & 0b111);
    let mut rem = data << 10;
    for i in (0..5).rev() {
        if (rem >> (i + 10)) & 1 != 0 {
            rem ^= 0x537 << i;
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

fn bch_version_bits(version: usize) -> u32 {
    let data = version as u32;
    let mut rem = data << 12;
    for i in (0..6).rev() {
        if (rem >> (i + 12)) & 1 != 0 {
            rem ^= 0x1F25 << i;
        }
    }
    (data << 12) | rem
}

fn encode_qr_pure_rust(payload: &[u8]) -> Result<Vec<String>, String> {
    let spec = SPECS_L
        .iter()
        .find(|s| {
            let overhead = if s.version <= 9 { 2 } else { 3 };
            payload.len() + overhead <= s.total_data_cw
        })
        .ok_or_else(|| "QR payload exceeds maximum supported length (858 bytes)".to_string())?;

    let size = spec.version * 4 + 17;
    let mut modules = vec![vec![false; size]; size];
    let mut is_fn = vec![vec![false; size]; size];

    // Finder patterns + separators
    for (fr, fc) in [(0usize, 0usize), (0, size - 7), (size - 7, 0)] {
        for dr in -1isize..=7 {
            for dc in -1isize..=7 {
                let r = fr as isize + dr;
                let c = fc as isize + dc;
                if r < 0 || c < 0 || r >= size as isize || c >= size as isize {
                    continue;
                }
                let in_outer = (0..=6).contains(&dr) && (0..=6).contains(&dc);
                let dark = in_outer
                    && (dr == 0
                        || dr == 6
                        || dc == 0
                        || dc == 6
                        || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
                modules[r as usize][c as usize] = dark;
                is_fn[r as usize][c as usize] = true;
            }
        }
    }

    // Timing patterns
    for i in 8..(size - 8) {
        let dark = i % 2 == 0;
        modules[6][i] = dark;
        is_fn[6][i] = true;
        modules[i][6] = dark;
        is_fn[i][6] = true;
    }

    // Alignment patterns
    for &ar in spec.align {
        for &ac in spec.align {
            if is_fn[ar][ac] {
                continue;
            }
            for dr in -2isize..=2 {
                for dc in -2isize..=2 {
                    let dist = dr.abs().max(dc.abs());
                    let r = (ar as isize + dr) as usize;
                    let c = (ac as isize + dc) as usize;
                    modules[r][c] = dist != 1;
                    is_fn[r][c] = true;
                }
            }
        }
    }

    // Reserve format areas + dark module
    for i in 0..9 {
        if i != 6 {
            is_fn[8][i] = true;
            is_fn[i][8] = true;
        }
    }
    for i in 0..8 {
        is_fn[8][size - 1 - i] = true;
        is_fn[size - 1 - i][8] = true;
    }
    modules[size - 8][8] = true;
    is_fn[size - 8][8] = true;

    // Version info for v >= 7
    if spec.version >= 7 {
        let vbits = bch_version_bits(spec.version);
        for i in 0..18 {
            let dark = ((vbits >> i) & 1) != 0;
            let a = size - 11 + (i % 3);
            let b = i / 3;
            modules[a][b] = dark;
            is_fn[a][b] = true;
            modules[b][a] = dark;
            is_fn[b][a] = true;
        }
    }

    // Place interleaved data + EC codewords in zigzag scan
    let codewords = interleave_blocks(&encode_data_codewords(payload, spec), spec);
    let mut bit_idx = 0usize;
    let total_bits = codewords.len() * 8;
    let mut upward = true;
    let mut col = size as isize - 1;
    while col >= 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let row = if upward { size - 1 - step } else { step };
            for offset in 0..2 {
                let c = (col - offset) as usize;
                if !is_fn[row][c] {
                    let dark = if bit_idx < total_bits {
                        let byte = codewords[bit_idx / 8];
                        ((byte >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    modules[row][c] = dark;
                    bit_idx += 1;
                }
            }
        }
        upward = !upward;
        col -= 2;
    }

    // Apply mask 0 ((r + c) % 2 == 0) — deterministic & scanner-friendly
    let mask_id = 0u32;
    for r in 0..size {
        for c in 0..size {
            if !is_fn[r][c] && (r + c) % 2 == 0 {
                modules[r][c] = !modules[r][c];
            }
        }
    }

    // Write format info bits for mask 0, EC level L
    let fmt = bch_format_bits(mask_id);
    for (i, cell) in modules[8].iter_mut().enumerate().take(6) {
        *cell = ((fmt >> (14 - i)) & 1) != 0;
    }
    modules[8][7] = ((fmt >> 8) & 1) != 0;
    modules[8][8] = ((fmt >> 7) & 1) != 0;
    modules[7][8] = ((fmt >> 6) & 1) != 0;
    for i in 9..15 {
        modules[14 - i][8] = ((fmt >> (14 - i)) & 1) != 0;
    }
    for i in 0..8 {
        modules[8][size - 1 - i] = ((fmt >> i) & 1) != 0;
    }
    for i in 0..7 {
        modules[size - 1 - i][8] = ((fmt >> (14 - i)) & 1) != 0;
    }

    Ok(modules
        .into_iter()
        .map(|row| row.into_iter().map(|b| if b { '#' } else { '.' }).collect())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_wireguard_config_into_square_qr_matrix() {
        let sample = "[Interface]\nPrivateKey = AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\nAddress = 10.89.0.2/32\nDNS = 10.88.0.1\n\n[Peer]\nPublicKey = BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=\nEndpoint = klyro.example.com:51820\nAllowedIPs = 10.88.0.0/24, 10.89.0.0/24\nPersistentKeepalive = 25\n";
        let rows = encode_qr_pure_rust(sample.as_bytes()).unwrap();
        assert!(rows.len() >= 45);
        assert_eq!(rows.len(), rows[0].len());
        // Top-left finder pattern top border must be 7 consecutive dark modules
        assert!(rows[0].starts_with("#######."));
    }
}

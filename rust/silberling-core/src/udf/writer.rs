//! Minimal UDF 1.02 image writer – test infrastructure only. Builds DVD-Video-like images
//! (VRS, main + reserve VDS, anchor at 256, one physical partition, FE/EFE, short_ad) so the
//! reader can be tested on layouts `mkudffs` cannot produce without root. Its output is
//! cross-checked with `7z l` / `udfinfo` (see `examples/make_test_image.rs`).

use super::descriptors::crc_itu;
use crate::source::SECTOR;

pub struct ImageFile {
    /// `DIR/NAME` for files, `DIR/` for an (empty) directory.
    pub path: String,
    pub data: Vec<u8>,
}

impl ImageFile {
    /// `data` is zero-padded up to `min_len` bytes.
    pub fn new(path: &str, mut data: Vec<u8>, min_len: usize) -> Self {
        if data.len() < min_len {
            data.resize(min_len, 0);
        }
        ImageFile { path: path.to_string(), data }
    }
}

const PARTITION_START: u32 = 257;
const MAIN_VDS: u32 = 32;
const RESERVE_VDS: u32 = 48;

struct Node {
    name: String,
    is_dir: bool,
    data: Vec<u8>,
    children: Vec<usize>,
    parent: usize,
    fe_block: u32,
    data_block: u32,
    efe: bool,
}

/// Builds the image. `ifo_as_efe`: IFO files get Extended File Entries (exercises that path).
pub fn build_image(volume_id: &str, files: &[ImageFile], ifo_as_efe: bool) -> Vec<u8> {
    // Tree.
    let mut nodes = vec![Node { name: String::new(), is_dir: true, data: Vec::new(), children: Vec::new(), parent: 0, fe_block: 0, data_block: 0, efe: false }];
    for f in files {
        let mut cur = 0;
        let parts: Vec<&str> = f.path.split('/').collect();
        for (i, part) in parts.iter().enumerate() {
            if part.is_empty() {
                continue;
            }
            let last = i == parts.len() - 1;
            let existing = nodes[cur].children.iter().copied().find(|&c| nodes[c].name == *part);
            cur = match existing {
                Some(c) => c,
                None => {
                    let is_dir = !last;
                    let efe = ifo_as_efe && part.to_ascii_uppercase().ends_with(".IFO");
                    let data = if last { f.data.clone() } else { Vec::new() };
                    nodes.push(Node { name: part.to_string(), is_dir, data, children: Vec::new(), parent: cur, fe_block: 0, data_block: 0, efe });
                    let id = nodes.len() - 1;
                    nodes[cur].children.push(id);
                    id
                }
            };
        }
    }

    // Partition-relative allocation: 0 FSD, 1 TD, then all FEs, then directory data, then file data.
    let mut next = 2u32;
    for n in nodes.iter_mut() {
        n.fe_block = next;
        next += 1;
    }
    let dir_ids: Vec<usize> = (0..nodes.len()).filter(|&i| nodes[i].is_dir).collect();
    for &d in &dir_ids {
        let fids = dir_fids(&nodes, d, 0);
        nodes[d].data_block = next;
        nodes[d].data = fids;
        next += (nodes[d].data.len().div_ceil(SECTOR)) as u32;
    }
    for n in nodes.iter_mut().filter(|n| !n.is_dir) {
        n.data_block = next;
        next += n.data.len().div_ceil(SECTOR) as u32;
    }
    // Directory data again, now with the right tag locations.
    for &d in &dir_ids {
        let block = nodes[d].data_block;
        nodes[d].data = dir_fids(&nodes, d, block);
    }
    let partition_len = next;
    let total = (PARTITION_START + partition_len + 1).max(600);
    let mut img = vec![0u8; total as usize * SECTOR];

    // Volume Recognition Sequence.
    for (i, id) in ["BEA01", "NSR02", "TEA01"].iter().enumerate() {
        let s = sector(&mut img, 16 + i as u32);
        s[1..6].copy_from_slice(id.as_bytes());
        s[6] = 1;
    }
    for base in [MAIN_VDS, RESERVE_VDS] {
        write_pvd(sector(&mut img, base), base, volume_id);
        write_pd(sector(&mut img, base + 1), base + 1, partition_len);
        write_lvd(sector(&mut img, base + 2), base + 2, volume_id);
        finish_tag(sector(&mut img, base + 3), 8, base + 3, 512);
    }
    for lba in [256, total - 1] {
        let s = sector(&mut img, lba);
        put32(s, 16, 16 * SECTOR as u32);
        put32(s, 20, MAIN_VDS);
        put32(s, 24, 16 * SECTOR as u32);
        put32(s, 28, RESERVE_VDS);
        finish_tag(s, 2, lba, 512);
    }

    // File set.
    let root_fe = nodes[0].fe_block;
    {
        let s = sector(&mut img, PARTITION_START);
        timestamp(&mut s[16..28]);
        put16(s, 28, 3);
        put16(s, 30, 3);
        put32(s, 32, 1);
        put32(s, 36, 1);
        charspec(&mut s[48..112]);
        dstring(&mut s[112..240], volume_id);
        charspec(&mut s[240..304]);
        dstring(&mut s[304..336], volume_id);
        long_ad(&mut s[400..416], SECTOR as u32, root_fe);
        regid(&mut s[416..448], "*OSTA UDF Compliant", &[0x02, 0x01, 0x03]);
        finish_tag(s, 256, 0, 512);
        finish_tag(sector(&mut img, PARTITION_START + 1), 8, 1, 512);
    }

    // File entries and data.
    for (i, n) in nodes.iter().enumerate() {
        let data_sectors = n.data.len().div_ceil(SECTOR) as u32;
        {
            let s = sector(&mut img, PARTITION_START + n.fe_block);
            write_fe(s, n, i as u64 + 16, data_sectors);
        }
        let start = (PARTITION_START + n.data_block) as usize * SECTOR;
        img[start..start + n.data.len()].copy_from_slice(&n.data);
    }
    img
}

fn dir_fids(nodes: &[Node], dir: usize, data_block: u32) -> Vec<u8> {
    let mut out = Vec::new();
    push_fid(&mut out, data_block, 0x0A, "", nodes[nodes[dir].parent].fe_block);
    for &c in &nodes[dir].children {
        push_fid(&mut out, data_block, if nodes[c].is_dir { 0x02 } else { 0 }, &nodes[c].name, nodes[c].fe_block);
    }
    out
}

fn push_fid(out: &mut Vec<u8>, data_block: u32, characteristics: u8, name: &str, icb_block: u32) {
    let name_bytes: Vec<u8> = if name.is_empty() { Vec::new() } else { std::iter::once(8u8).chain(name.bytes()).collect() };
    let len = (38 + name_bytes.len()).div_ceil(4) * 4;
    let mut fid = vec![0u8; len];
    put16(&mut fid, 16, 1);
    fid[18] = characteristics;
    fid[19] = name_bytes.len() as u8;
    long_ad(&mut fid[20..36], SECTOR as u32, icb_block);
    fid[38..38 + name_bytes.len()].copy_from_slice(&name_bytes);
    let location = data_block + (out.len() / SECTOR) as u32;
    finish_tag(&mut fid, 257, location, len);
    out.extend_from_slice(&fid);
}

fn write_fe(s: &mut [u8], n: &Node, unique_id: u64, data_sectors: u32) {
    // ICB tag.
    put16(s, 20, 4);
    put16(s, 24, 1);
    s[27] = if n.is_dir { 4 } else { 5 };
    put16(s, 34, 0); // short_ad
    put32(s, 36, u32::MAX);
    put32(s, 40, u32::MAX);
    put32(s, 44, 0x14A5);
    put16(s, 48, 1);
    put64(s, 56, n.data.len() as u64);
    let (blocks_off, mod_off, impl_off, uid_off, l_ea_off) = if n.efe { (72, 92, 168, 200, 208) } else { (64, 84, 128, 160, 168) };
    if n.efe {
        put64(s, 64, n.data.len() as u64); // object size
    }
    put64(s, blocks_off, data_sectors as u64);
    timestamp(&mut s[mod_off..mod_off + 12]);
    regid(&mut s[impl_off..impl_off + 32], "*Silberling Test", &[]);
    put64(s, uid_off, unique_id);
    let l_ad = if n.data.is_empty() { 0 } else { 8 };
    put32(s, l_ea_off, 0);
    put32(s, l_ea_off + 4, l_ad);
    if l_ad > 0 {
        put32(s, l_ea_off + 8, n.data.len() as u32);
        put32(s, l_ea_off + 12, n.data_block);
    }
    finish_tag(s, if n.efe { 266 } else { 261 }, n.fe_block, l_ea_off + 8 + l_ad as usize);
}

fn write_pvd(s: &mut [u8], lba: u32, volume_id: &str) {
    put32(s, 16, 1);
    dstring(&mut s[24..56], volume_id);
    put16(s, 56, 1);
    put16(s, 58, 1);
    put16(s, 60, 2);
    put16(s, 62, 2);
    put32(s, 64, 1);
    put32(s, 68, 1);
    dstring(&mut s[72..200], &format!("0000000000000000{volume_id}"));
    charspec(&mut s[200..264]);
    charspec(&mut s[264..328]);
    regid(&mut s[344..376], "*Silberling Test", &[]);
    timestamp(&mut s[376..388]);
    regid(&mut s[388..420], "*Silberling Test", &[]);
    finish_tag(s, 1, lba, 512);
}

fn write_pd(s: &mut [u8], lba: u32, partition_len: u32) {
    put32(s, 16, 2);
    put16(s, 20, 1);
    put16(s, 22, 0);
    regid(&mut s[24..56], "+NSR02", &[]);
    put32(s, 184, 1);
    put32(s, 188, PARTITION_START);
    put32(s, 192, partition_len);
    regid(&mut s[196..228], "*Silberling Test", &[]);
    finish_tag(s, 5, lba, 512);
}

fn write_lvd(s: &mut [u8], lba: u32, volume_id: &str) {
    put32(s, 16, 3);
    charspec(&mut s[20..84]);
    dstring(&mut s[84..212], volume_id);
    put32(s, 212, SECTOR as u32);
    regid(&mut s[216..248], "*OSTA UDF Compliant", &[0x02, 0x01, 0x03]);
    long_ad(&mut s[248..264], SECTOR as u32, 0);
    put32(s, 264, 6);
    put32(s, 268, 1);
    regid(&mut s[272..304], "*Silberling Test", &[]);
    s[440] = 1;
    s[441] = 6;
    put16(s, 442, 1);
    put16(s, 444, 0);
    finish_tag(s, 6, lba, 446);
}

fn sector(img: &mut [u8], lba: u32) -> &mut [u8] {
    &mut img[lba as usize * SECTOR..(lba as usize + 1) * SECTOR]
}

fn finish_tag(d: &mut [u8], id: u16, location: u32, desc_len: usize) {
    put16(d, 0, id);
    put16(d, 2, 2);
    let crc = crc_itu(&d[16..desc_len]);
    put16(d, 8, crc);
    put16(d, 10, (desc_len - 16) as u16);
    put32(d, 12, location);
    d[4] = 0;
    d[4] = d[..16].iter().fold(0u8, |a, &b| a.wrapping_add(b));
}

fn dstring(d: &mut [u8], s: &str) {
    let bytes = s.as_bytes();
    let n = bytes.len().min(d.len() - 2);
    d[0] = 8;
    d[1..1 + n].copy_from_slice(&bytes[..n]);
    let last = d.len() - 1;
    d[last] = (n + 1) as u8;
}

fn charspec(d: &mut [u8]) {
    d[0] = 0;
    d[1..24].copy_from_slice(b"OSTA Compressed Unicode");
}

fn regid(d: &mut [u8], id: &str, suffix: &[u8]) {
    d[1..1 + id.len()].copy_from_slice(id.as_bytes());
    d[24..24 + suffix.len()].copy_from_slice(suffix);
}

fn long_ad(d: &mut [u8], length: u32, block: u32) {
    put32(d, 0, length);
    put32(d, 4, block);
}

fn timestamp(d: &mut [u8]) {
    put16(d, 0, 0x1000);
    put16(d, 2, 2026);
    d[4..9].copy_from_slice(&[9, 21, 12, 0, 0]);
}

fn put16(d: &mut [u8], o: usize, v: u16) {
    d[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

fn put32(d: &mut [u8], o: usize, v: u32) {
    d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn put64(d: &mut [u8], o: usize, v: u64) {
    d[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

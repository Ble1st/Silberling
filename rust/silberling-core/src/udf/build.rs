//! Production UDF 1.02 layout for burning a folder (Phase 8.1/8.4): plans where every
//! descriptor and every file goes, builds the **metadata** in memory and leaves the file
//! **data** to be streamed from the source files while burning ([`crate::image::folder`]).
//!
//! Layout (sectors):
//!
//! | where | what |
//! |---|---|
//! | 16–18 | ISO 9660 bridge (8.5): PVD, Joliet SVD, terminator |
//! | 19–21 | UDF Volume Recognition Sequence: BEA01, NSR02, TEA01 |
//! | 32–37 | Main VDS: PVD, IUVD, PD, LVD, USD, TD |
//! | 48–53 | Reserve VDS (same) |
//! | 64–65 | Logical Volume Integrity Descriptor (closed) + TD |
//! | 256 | Anchor (AVDP) |
//! | 257.. | Partition: FSD, TD, one File Entry per file/folder, folder contents (FIDs), the ISO 9660 path tables and directories, then the file data |
//! | last | Anchor (AVDP) |
//!
//! File data follows in one piece per file: `VIDEO_TS` first in the order DVD players need
//! (VIDEO_TS.IFO/VOB/BUP, then per title set IFO, menu VOB, title VOBs, BUP – contiguous, no
//! gaps: the IFOs address VOBs by their offset from the IFO), then everything else, folder by
//! folder. A file larger than one short_ad can describe (just under 1 GiB) gets several.
//!
//! The ISO 9660 + Joliet tree ([`crate::iso9660::bridge`]) points at the same file data; it lies
//! inside the UDF partition as space UDF simply does not reference.
//!
//! Everything read-only (partition access type 1), no space bitmaps – a finalised disc.
//! Names in OSTA CS0: 8-bit where every character fits into Latin-1, else 16-bit.

use std::collections::BTreeMap;

use log::{debug, info, warn};
use serde::Serialize;

use super::descriptors::crc_itu;
use crate::iso9660::bridge::{self, BridgeNode};
use crate::source::SECTOR;

pub const PARTITION_START: u32 = 257;
const MAIN_VDS: u32 = 32;
const RESERVE_VDS: u32 = 48;
const LVID: u32 = 64;
/// Largest extent one short_ad can hold, a whole number of sectors (30-bit length field).
pub const MAX_EXTENT: u64 = 0x3FFF_F800;
/// Total size is rounded up to this (one DVD ECC block), with the closing anchor in the last sector.
const ALIGN: u32 = 16;
/// Longest name in bytes (a FID's name length field is one byte, the compression id included).
const MAX_NAME_BYTES: usize = 255;
const IMPL_ID: &str = "*Silberling";
const DIR_PERMISSIONS: u32 = 0x14A5; // r-x for owner, group, other
const FILE_PERMISSIONS: u32 = 0x1084; // r-- for owner, group, other

/// One file or folder of the source tree, as the scan found it.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct TreeEntry {
    /// Relative path with `/`, e.g. `Fotos/2024/Strand.jpg`.
    pub path: String,
    pub is_dir: bool,
    #[serde(default)]
    pub size: u64,
    /// Last modification, milliseconds since 1970 (UTC). 0 = unknown.
    #[serde(default)]
    pub mtime_ms: i64,
}

/// Where a file's data lies in the image.
#[derive(Debug, Clone, Serialize)]
pub struct Placement {
    /// Index into the entries the plan was made from (what the opener gets).
    pub entry: usize,
    pub lba: u32,
    pub size: u64,
}

impl Placement {
    pub fn sectors(&self) -> u32 {
        self.size.div_ceil(SECTOR as u64) as u32
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoTsInfo {
    pub files: usize,
    pub title_sets: usize,
    pub has_audio_ts: bool,
}

#[derive(Debug)]
pub struct UdfLayout {
    pub volume_id: String,
    pub total_sectors: u32,
    /// Sectors `0..front.len()/2048`: everything up to the first file's data.
    pub front: Vec<u8>,
    /// The closing anchor (sector `total_sectors - 1`).
    pub tail_anchor: Vec<u8>,
    /// File data, ascending by LBA.
    pub files: Vec<Placement>,
    pub file_count: usize,
    pub dir_count: usize,
    pub data_bytes: u64,
    pub video_ts: Option<VideoTsInfo>,
    /// Names the ISO 9660 tree had to change (upper case, 8.3 characters, clashes).
    pub iso_renamed: usize,
    pub warnings: Vec<String>,
}

impl UdfLayout {
    pub fn front_sectors(&self) -> u32 {
        (self.front.len() / SECTOR) as u32
    }

    /// For the UI preview and the log.
    pub fn summary(&self) -> LayoutSummary {
        LayoutSummary {
            volume_id: self.volume_id.clone(),
            sectors: self.total_sectors,
            files: self.file_count,
            dirs: self.dir_count,
            data_bytes: self.data_bytes,
            metadata_sectors: self.front_sectors(),
            video_ts: self.video_ts.clone(),
            iso_bridge: true,
            iso_renamed: self.iso_renamed,
            warnings: self.warnings.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LayoutSummary {
    pub volume_id: String,
    pub sectors: u32,
    pub files: usize,
    pub dirs: usize,
    pub data_bytes: u64,
    pub metadata_sectors: u32,
    pub video_ts: Option<VideoTsInfo>,
    pub iso_bridge: bool,
    pub iso_renamed: usize,
    pub warnings: Vec<String>,
}

struct Node {
    name: String,
    is_dir: bool,
    size: u64,
    mtime_ms: i64,
    entry: Option<usize>,
    parent: usize,
    children: Vec<usize>,
    unique_id: u64,
    /// Partition-relative block of the File Entry.
    fe_block: u32,
    /// Partition-relative block of the data (folder FIDs or file data).
    data_block: u32,
    /// Folder contents (FIDs), built in two passes.
    fids: Vec<u8>,
}

/// OSTA CS0: `(compression id, bytes)`; Latin-1 when possible.
pub fn cs0(s: &str) -> Vec<u8> {
    if s.chars().all(|c| (c as u32) <= 0xFF) {
        std::iter::once(8u8).chain(s.chars().map(|c| c as u8)).collect()
    } else {
        std::iter::once(16u8).chain(s.encode_utf16().flat_map(|u| u.to_be_bytes())).collect()
    }
}

/// Days since 1970-01-01 → (year, month, day), proleptic Gregorian (H. Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Milliseconds since 1970 → (year, month, day, hour, minute, second), UTC.
pub(crate) fn utc(ms: i64) -> (i64, u32, u32, u32, u32, u32) {
    let secs = ms.div_euclid(1000);
    let (y, mo, d) = civil(secs.div_euclid(86_400));
    let tod = secs.rem_euclid(86_400);
    (y, mo, d, (tod / 3600) as u32, (tod / 60 % 60) as u32, (tod % 60) as u32)
}

/// ECMA-167 timestamp, UTC (type 1, offset 0).
fn timestamp(d: &mut [u8], ms: i64) {
    let secs = ms.div_euclid(1000);
    let (y, mo, day) = civil(secs.div_euclid(86_400));
    let tod = secs.rem_euclid(86_400);
    put16(d, 0, 0x1000);
    put16(d, 2, y.clamp(1, 9999) as u16);
    d[4] = mo as u8;
    d[5] = day as u8;
    d[6] = (tod / 3600) as u8;
    d[7] = (tod / 60 % 60) as u8;
    d[8] = (tod % 60) as u8;
    let centis = ms.rem_euclid(1000) / 10;
    d[9] = centis as u8;
    d[10] = 0;
    d[11] = 0;
}

/// The DVD-Video order of a file in VIDEO_TS: `Some(key)` for the files a player expects.
fn dvd_order(name: &str) -> Option<(u32, u32)> {
    let n = name.to_ascii_uppercase();
    match n.as_str() {
        "VIDEO_TS.IFO" => return Some((0, 0)),
        "VIDEO_TS.VOB" => return Some((0, 1)),
        "VIDEO_TS.BUP" => return Some((0, 99)),
        _ => {}
    }
    let b = n.as_bytes();
    if n.len() != 12 || !n.starts_with("VTS_") || b[6] != b'_' || b[8] != b'.' {
        return None;
    }
    let vts: u32 = n[4..6].parse().ok()?;
    let part = (b[7] as char).to_digit(10)?;
    match (&n[9..], part) {
        ("IFO", 0) => Some((vts, 0)),
        ("VOB", p) => Some((vts, 1 + p)),
        ("BUP", 0) => Some((vts, 99)),
        _ => None,
    }
}

pub fn plan(volume_id: &str, entries: &[TreeEntry], now_ms: i64) -> Result<UdfLayout, String> {
    let volume_id: String = volume_id.trim().chars().take(30).collect();
    let volume_id = if volume_id.is_empty() { "SILBERLING".to_string() } else { volume_id };
    let mut warnings = Vec::new();

    // Tree.
    let mut nodes = vec![Node { name: String::new(), is_dir: true, size: 0, mtime_ms: now_ms, entry: None, parent: 0, children: Vec::new(), unique_id: 0, fe_block: 0, data_block: 0, fids: Vec::new() }];
    for (i, e) in entries.iter().enumerate() {
        let parts: Vec<&str> = e.path.split('/').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            continue;
        }
        let mut cur = 0;
        for (k, part) in parts.iter().enumerate() {
            let last = k + 1 == parts.len();
            if cs0(part).len() > MAX_NAME_BYTES {
                return Err(format!("Name zu lang für UDF (max. 254 Latin-1- bzw. 127 andere Zeichen): „{part}“"));
            }
            let found = nodes[cur].children.iter().copied().find(|&c| nodes[c].name == *part);
            cur = match found {
                Some(c) if !nodes[c].is_dir || (last && !e.is_dir) => return Err(format!("„{}“ ist doppelt im Ordner", parts[..=k].join("/"))),
                Some(c) => c,
                None => {
                    let is_dir = !last || e.is_dir;
                    nodes.push(Node {
                        name: part.to_string(),
                        is_dir,
                        size: if is_dir { 0 } else { e.size },
                        mtime_ms: if e.mtime_ms > 0 && last { e.mtime_ms } else { now_ms },
                        entry: (last && !e.is_dir).then_some(i),
                        parent: cur,
                        children: Vec::new(),
                        unique_id: 0,
                        fe_block: 0,
                        data_block: 0,
                        fids: Vec::new(),
                    });
                    let id = nodes.len() - 1;
                    nodes[cur].children.push(id);
                    id
                }
            };
        }
    }

    // 8.4: DVD-Video.
    let root_dir = |nodes: &[Node], name: &str| nodes[0].children.iter().copied().find(|&c| nodes[c].is_dir && nodes[c].name.eq_ignore_ascii_case(name));
    let video_ts = root_dir(&nodes, "VIDEO_TS");
    let mut video_info = None;
    if let Some(vt) = video_ts {
        for name in ["VIDEO_TS", "AUDIO_TS"] {
            if let Some(d) = root_dir(&nodes, name)
                && nodes[d].name != name
            {
                info!("VIDEO_TS: Ordnername „{}“ → „{name}“ (Player erwarten Großbuchstaben)", nodes[d].name);
                nodes[d].name = name.to_string();
            }
        }
        let mut kids = nodes[vt].children.clone();
        let mut unknown = Vec::new();
        for &k in &kids {
            let upper = nodes[k].name.to_ascii_uppercase();
            if nodes[k].name != upper {
                info!("VIDEO_TS: „{}“ → „{upper}“", nodes[k].name);
                nodes[k].name = upper;
            }
            if nodes[k].is_dir || dvd_order(&nodes[k].name).is_none() {
                unknown.push(nodes[k].name.clone());
            } else if nodes[k].size % SECTOR as u64 != 0 {
                warnings.push(format!("VIDEO_TS/{}: Größe {} ist kein Vielfaches von 2048 – keine gültige DVD-Datei?", nodes[k].name, nodes[k].size));
            }
        }
        kids.sort_by_key(|&k| (dvd_order(&nodes[k].name).unwrap_or((u32::MAX, 0)), nodes[k].name.clone()));
        nodes[vt].children = kids;
        let names: Vec<String> = nodes[vt].children.iter().map(|&k| nodes[k].name.clone()).collect();
        if !names.iter().any(|n| n == "VIDEO_TS.IFO") {
            warnings.push("VIDEO_TS ohne VIDEO_TS.IFO – das wird keine abspielbare DVD-Video.".into());
        }
        if !unknown.is_empty() {
            warnings.push(format!("In VIDEO_TS liegen Dinge, die kein Player erwartet: {}", unknown.join(", ")));
        }
        let title_sets = names.iter().filter(|n| n.ends_with("_0.IFO") && n.starts_with("VTS_")).count();
        let has_audio_ts = root_dir(&nodes, "AUDIO_TS").is_some();
        if !has_audio_ts {
            info!("VIDEO_TS: leerer AUDIO_TS-Ordner ergänzt (manche Player erwarten ihn)");
            nodes.push(Node { name: "AUDIO_TS".into(), is_dir: true, size: 0, mtime_ms: now_ms, entry: None, parent: 0, children: Vec::new(), unique_id: 0, fe_block: 0, data_block: 0, fids: Vec::new() });
            let id = nodes.len() - 1;
            nodes[0].children.push(id);
        }
        info!("VIDEO_TS erkannt: UDF 1.02, {} Dateien, {title_sets} Titelsätze, Reihenfolge: {}", names.len(), names.join(", "));
        video_info = Some(VideoTsInfo { files: names.len(), title_sets, has_audio_ts });
    }

    // Unique ids: root 0, the rest from 16 (UDF 3.2.1.1: 1..15 are reserved).
    for (i, n) in nodes.iter_mut().enumerate().skip(1) {
        n.unique_id = 15 + i as u64;
    }

    // Partition-relative allocation: 0 FSD, 1 TD, FEs, folder contents, file data.
    let mut next = 2u32;
    for n in nodes.iter_mut() {
        n.fe_block = next;
        next += 1;
    }
    // Folders breadth first, so a folder's contents sit near its parent's.
    let mut dirs = vec![0usize];
    let mut i = 0;
    while i < dirs.len() {
        let d = dirs[i];
        dirs.extend(nodes[d].children.iter().copied().filter(|&c| nodes[c].is_dir));
        i += 1;
    }
    for &d in &dirs {
        let len = fids(&nodes, d, 0).len();
        nodes[d].data_block = next;
        next += len.div_ceil(SECTOR).max(1) as u32;
    }
    for &d in &dirs {
        let block = nodes[d].data_block;
        nodes[d].fids = fids(&nodes, d, block);
    }
    // 8.5: the ISO 9660 region; its size does not depend on where things go, so measure first.
    let bridge_nodes = |nodes: &[Node]| -> Vec<BridgeNode> {
        nodes
            .iter()
            .map(|n| BridgeNode { name: n.name.clone(), is_dir: n.is_dir, size: n.size, mtime_ms: n.mtime_ms, parent: n.parent, children: n.children.clone(), lba: PARTITION_START + n.data_block })
            .collect()
    };
    let iso_block = next;
    let iso_sectors = (bridge::build(&bridge_nodes(&nodes), &volume_id, 0, 0, now_ms).region.len() / SECTOR) as u32;
    next += iso_sectors;
    let first_data_block = next;
    // File data: VIDEO_TS first, then folder by folder.
    let mut order: Vec<usize> = Vec::new();
    if let Some(vt) = video_ts {
        order.extend(nodes[vt].children.iter().copied().filter(|&c| !nodes[c].is_dir));
    }
    for &d in &dirs {
        if Some(d) != video_ts {
            order.extend(nodes[d].children.iter().copied().filter(|&c| !nodes[c].is_dir));
        }
    }
    let mut data_bytes = 0u64;
    for &f in &order {
        nodes[f].data_block = next;
        let sectors = nodes[f].size.div_ceil(SECTOR as u64);
        data_bytes += nodes[f].size;
        next = u32::try_from(next as u64 + sectors).map_err(|_| "Ordner zu groß für ein UDF-Image".to_string())?;
    }
    // Round the whole image up to ALIGN; the closing anchor takes the last sector.
    let min_total = PARTITION_START as u64 + next as u64 + 1;
    let total = u32::try_from(min_total.div_ceil(ALIGN as u64) * ALIGN as u64).map_err(|_| "Ordner zu groß".to_string())?;
    let partition_len = total - 1 - PARTITION_START;

    let file_count = order.len();
    let dir_count = dirs.len();
    let front_sectors = PARTITION_START + first_data_block;
    let mut front = vec![0u8; front_sectors as usize * SECTOR];
    let sector = |_: &mut Vec<u8>, lba: u32| lba as usize * SECTOR..(lba as usize + 1) * SECTOR;

    // ISO 9660 bridge: descriptors at 16–18, tree in the partition, same file data.
    let iso = bridge::build(&bridge_nodes(&nodes), &volume_id, PARTITION_START + iso_block, total, now_ms);
    for (lba, d) in &iso.descriptors {
        let r = sector(&mut front, *lba);
        front[r].copy_from_slice(d);
    }
    let iso_start = (PARTITION_START + iso_block) as usize * SECTOR;
    front[iso_start..iso_start + iso.region.len()].copy_from_slice(&iso.region);
    info!("ISO-Brücke: ISO 9660 + Joliet, {iso_sectors} Sektoren ab {}, {} Namen angepasst", PARTITION_START + iso_block, iso.renamed);
    warnings.extend(iso.warnings.iter().cloned());

    // UDF Volume Recognition Sequence, right after the ISO terminator.
    for (k, id) in ["BEA01", "NSR02", "TEA01"].iter().enumerate() {
        let r = sector(&mut front, 16 + bridge::DESCRIPTOR_SECTORS + k as u32);
        let s = &mut front[r];
        s[1..6].copy_from_slice(id.as_bytes());
        s[6] = 1;
    }
    // Volume Descriptor Sequences.
    for base in [MAIN_VDS, RESERVE_VDS] {
        let r = sector(&mut front, base);
        write_pvd(&mut front[r], base, &volume_id, now_ms);
        let r = sector(&mut front, base + 1);
        write_iuvd(&mut front[r], base + 1, &volume_id);
        let r = sector(&mut front, base + 2);
        write_pd(&mut front[r], base + 2, partition_len);
        let r = sector(&mut front, base + 3);
        write_lvd(&mut front[r], base + 3, &volume_id);
        let r = sector(&mut front, base + 4);
        write_usd(&mut front[r], base + 4);
        let r = sector(&mut front, base + 5);
        finish_tag(&mut front[r], 8, base + 5, 16);
    }
    // Integrity: closed, with the counts.
    {
        let r = sector(&mut front, LVID);
        let next_uid = 16 + nodes.len() as u64;
        write_lvid(&mut front[r], LVID, now_ms, next_uid, partition_len, file_count as u32, dir_count as u32);
        let r = sector(&mut front, LVID + 1);
        finish_tag(&mut front[r], 8, LVID + 1, 16);
    }
    let r = sector(&mut front, 256);
    write_avdp(&mut front[r], 256);
    let mut tail_anchor = vec![0u8; SECTOR];
    write_avdp(&mut tail_anchor, total - 1);

    // File Set Descriptor + TD.
    {
        let r = sector(&mut front, PARTITION_START);
        write_fsd(&mut front[r], &volume_id, nodes[0].fe_block, now_ms);
        let r = sector(&mut front, PARTITION_START + 1);
        finish_tag(&mut front[r], 8, 1, 16);
    }
    // File Entries and folder contents.
    let mut big = 0usize;
    for n in &nodes {
        let r = sector(&mut front, PARTITION_START + n.fe_block);
        let ads = write_fe(&mut front[r], n, &nodes);
        if ads > 1 {
            big += 1;
            info!("große Datei: „{}“ {} B, {ads} Allocation Descriptors", n.name, n.size);
        }
        if n.is_dir {
            let start = (PARTITION_START + n.data_block) as usize * SECTOR;
            front[start..start + n.fids.len()].copy_from_slice(&n.fids);
        }
    }

    let files: Vec<Placement> = order.iter().map(|&f| Placement { entry: nodes[f].entry.expect("Datei ohne Eintrag"), lba: PARTITION_START + nodes[f].data_block, size: nodes[f].size }).collect();
    info!(
        "Layout: „{volume_id}“, {file_count} Dateien, {dir_count} Ordner, {:.0} MiB Daten, {total} Sektoren ({:.0} MiB), Verwaltung {front_sectors} Sektoren, {big} Datei(en) mit mehreren Extents",
        data_bytes as f64 / 1_048_576.0,
        total as f64 / 512.0
    );
    for w in &warnings {
        warn!("Layout: {w}");
    }
    debug!("Layout: Partition {PARTITION_START}+{partition_len}, erste Datei bei {}, Anker 256 und {}", PARTITION_START + first_data_block, total - 1);
    Ok(UdfLayout { volume_id, total_sectors: total, front, tail_anchor, files, file_count, dir_count, data_bytes, video_ts: video_info, iso_renamed: iso.renamed, warnings })
}

fn fids(nodes: &[Node], dir: usize, data_block: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let parent = &nodes[nodes[dir].parent];
    push_fid(&mut out, data_block, 0x0A, None, parent.fe_block, parent.unique_id);
    for &c in &nodes[dir].children {
        let n = &nodes[c];
        push_fid(&mut out, data_block, if n.is_dir { 0x02 } else { 0 }, Some(&n.name), n.fe_block, n.unique_id);
    }
    out
}

fn push_fid(out: &mut Vec<u8>, data_block: u32, characteristics: u8, name: Option<&str>, icb_block: u32, unique_id: u64) {
    let name_bytes = name.map(cs0).unwrap_or_default();
    let len = (38 + name_bytes.len()).div_ceil(4) * 4;
    let mut fid = vec![0u8; len];
    put16(&mut fid, 16, 1); // file version number
    fid[18] = characteristics;
    fid[19] = name_bytes.len() as u8;
    long_ad(&mut fid[20..36], SECTOR as u32, icb_block);
    // long_ad implementation use: flags (2) + UDF unique id (4).
    put32(&mut fid, 20 + 12, unique_id as u32);
    fid[38..38 + name_bytes.len()].copy_from_slice(&name_bytes);
    let location = data_block + (out.len() / SECTOR) as u32;
    finish_tag(&mut fid, 257, location, len);
    out.extend_from_slice(&fid);
}

/// Returns the number of allocation descriptors written.
fn write_fe(s: &mut [u8], n: &Node, nodes: &[Node]) -> usize {
    // ICB tag: strategy 4, one entry, file type, short_ad.
    put16(s, 20, 4);
    put16(s, 24, 1);
    s[27] = if n.is_dir { 4 } else { 5 };
    put16(s, 34, 0);
    put32(s, 36, u32::MAX); // uid
    put32(s, 40, u32::MAX); // gid
    put32(s, 44, if n.is_dir { DIR_PERMISSIONS } else { FILE_PERMISSIONS });
    let links = if n.is_dir { 1 + n.children.iter().filter(|&&c| nodes[c].is_dir).count() as u16 } else { 1 };
    put16(s, 48, links);
    let size = if n.is_dir { n.fids.len() as u64 } else { n.size };
    put64(s, 56, size);
    put64(s, 64, size.div_ceil(SECTOR as u64));
    timestamp(&mut s[72..84], n.mtime_ms); // access
    timestamp(&mut s[84..96], n.mtime_ms); // modification
    timestamp(&mut s[96..108], n.mtime_ms); // attribute
    put32(s, 108, 1); // checkpoint
    regid(&mut s[128..160], IMPL_ID, &[]);
    put64(s, 160, n.unique_id);
    put32(s, 168, 0); // L_EA
    let mut ads = 0usize;
    let mut left = size;
    let mut block = n.data_block;
    while left > 0 {
        let len = left.min(MAX_EXTENT);
        let o = 176 + ads * 8;
        put32(s, o, len as u32);
        put32(s, o + 4, block);
        block += len.div_ceil(SECTOR as u64) as u32;
        left -= len;
        ads += 1;
    }
    put32(s, 172, (ads * 8) as u32);
    finish_tag(s, 261, n.fe_block, 176 + ads * 8);
    ads
}

fn write_pvd(s: &mut [u8], lba: u32, volume_id: &str, now_ms: i64) {
    put32(s, 16, 1); // VDS number
    put32(s, 20, 0); // PVD number
    dstring(&mut s[24..56], volume_id);
    put16(s, 56, 1);
    put16(s, 58, 1);
    put16(s, 60, 2);
    put16(s, 62, 2);
    put32(s, 64, 1);
    put32(s, 68, 1);
    // Volume set id: 16 hex digits of something unique, then free text (UDF 2.2.2.5).
    dstring(&mut s[72..200], &format!("{:016X}{volume_id}", now_ms as u64));
    charspec(&mut s[200..264]);
    charspec(&mut s[264..328]);
    regid(&mut s[344..376], IMPL_ID, &[]);
    timestamp(&mut s[376..388], now_ms);
    regid(&mut s[388..420], IMPL_ID, &[]);
    finish_tag(s, 1, lba, 512);
}

fn write_iuvd(s: &mut [u8], lba: u32, volume_id: &str) {
    put32(s, 16, 2);
    regid(&mut s[20..52], "*UDF LV Info", &[0x02, 0x01]);
    charspec(&mut s[52..116]);
    dstring(&mut s[116..244], volume_id);
    regid(&mut s[352..384], IMPL_ID, &[]);
    finish_tag(s, 4, lba, 512);
}

fn write_pd(s: &mut [u8], lba: u32, partition_len: u32) {
    put32(s, 16, 3);
    put16(s, 20, 1); // allocated
    put16(s, 22, 0); // partition number
    regid(&mut s[24..56], "+NSR02", &[]);
    put32(s, 184, 1); // read-only
    put32(s, 188, PARTITION_START);
    put32(s, 192, partition_len);
    regid(&mut s[196..228], IMPL_ID, &[]);
    finish_tag(s, 5, lba, 512);
}

fn write_lvd(s: &mut [u8], lba: u32, volume_id: &str) {
    put32(s, 16, 4);
    charspec(&mut s[20..84]);
    dstring(&mut s[84..212], volume_id);
    put32(s, 212, SECTOR as u32);
    regid(&mut s[216..248], "*OSTA UDF Compliant", &[0x02, 0x01, 0x00]);
    long_ad(&mut s[248..264], SECTOR as u32, 0); // FSD at partition block 0
    put32(s, 264, 6);
    put32(s, 268, 1);
    regid(&mut s[272..304], IMPL_ID, &[]);
    put32(s, 432, 2 * SECTOR as u32); // integrity sequence
    put32(s, 436, LVID);
    s[440] = 1; // type 1 partition map
    s[441] = 6;
    put16(s, 442, 1);
    put16(s, 444, 0);
    finish_tag(s, 6, lba, 446);
}

fn write_usd(s: &mut [u8], lba: u32) {
    put32(s, 16, 5);
    put32(s, 20, 0);
    finish_tag(s, 7, lba, 24);
}

fn write_lvid(s: &mut [u8], lba: u32, now_ms: i64, next_uid: u64, partition_len: u32, files: u32, dirs: u32) {
    timestamp(&mut s[16..28], now_ms);
    put32(s, 28, 1); // close
    put64(s, 40, next_uid); // logical volume header: next unique id
    put32(s, 72, 1); // partitions
    put32(s, 76, 46); // implementation use length
    put32(s, 80, 0); // free space
    put32(s, 84, partition_len); // size
    regid(&mut s[88..120], IMPL_ID, &[]);
    put32(s, 120, files);
    put32(s, 124, dirs);
    put16(s, 128, 0x0102);
    put16(s, 130, 0x0102);
    put16(s, 132, 0x0102);
    finish_tag(s, 9, lba, 134);
}

fn write_avdp(s: &mut [u8], lba: u32) {
    put32(s, 16, 16 * SECTOR as u32);
    put32(s, 20, MAIN_VDS);
    put32(s, 24, 16 * SECTOR as u32);
    put32(s, 28, RESERVE_VDS);
    finish_tag(s, 2, lba, 512);
}

fn write_fsd(s: &mut [u8], volume_id: &str, root_fe: u32, now_ms: i64) {
    timestamp(&mut s[16..28], now_ms);
    put16(s, 28, 3);
    put16(s, 30, 3);
    put32(s, 32, 1);
    put32(s, 36, 1);
    charspec(&mut s[48..112]);
    dstring(&mut s[112..240], volume_id);
    charspec(&mut s[240..304]);
    dstring(&mut s[304..336], volume_id);
    long_ad(&mut s[400..416], SECTOR as u32, root_fe);
    regid(&mut s[416..448], "*OSTA UDF Compliant", &[0x02, 0x01, 0x00]);
    finish_tag(s, 256, 0, 512);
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
    let mut bytes = cs0(s);
    let max = d.len() - 1;
    if bytes.len() > max {
        let step = if bytes[0] == 16 { 2 } else { 1 };
        bytes.truncate(1 + (max - 1) / step * step);
    }
    d[..bytes.len()].copy_from_slice(&bytes);
    let last = d.len() - 1;
    d[last] = bytes.len() as u8;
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

fn put16(d: &mut [u8], o: usize, v: u16) {
    d[o..o + 2].copy_from_slice(&v.to_le_bytes());
}

fn put32(d: &mut [u8], o: usize, v: u32) {
    d[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn put64(d: &mut [u8], o: usize, v: u64) {
    d[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

/// The whole image in memory – tests and the PC example only.
pub fn render(layout: &UdfLayout, data: &dyn Fn(usize) -> Vec<u8>) -> Vec<u8> {
    let mut img = vec![0u8; layout.total_sectors as usize * SECTOR];
    img[..layout.front.len()].copy_from_slice(&layout.front);
    let tail = (layout.total_sectors as usize - 1) * SECTOR;
    img[tail..tail + SECTOR].copy_from_slice(&layout.tail_anchor);
    for p in &layout.files {
        let bytes = data(p.entry);
        let start = p.lba as usize * SECTOR;
        img[start..start + bytes.len()].copy_from_slice(&bytes);
    }
    img
}

/// Folder names → sizes, for the log line of a scan.
pub fn describe_tree(entries: &[TreeEntry]) -> String {
    let mut per_top: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
    for e in entries.iter().filter(|e| !e.is_dir) {
        let top = e.path.split('/').next().unwrap_or("");
        let top = if e.path.contains('/') { top } else { "(Wurzel)" };
        let v = per_top.entry(top).or_default();
        v.0 += 1;
        v.1 += e.size;
    }
    per_top.iter().map(|(k, (n, b))| format!("{k}: {n} Dateien, {:.1} MiB", *b as f64 / 1_048_576.0)).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests;

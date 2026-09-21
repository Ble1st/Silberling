//! ECMA-167 / OSTA UDF on-disc structures, as far as a DVD-Video reader needs them. Offsets are
//! from ECMA-167 3rd ed. (part 3 = volume structure, part 4 = file structure). Ported from
//! Connectias `udf/UdfDescriptors.kt` and extended with Extended File Entries, long_ad and
//! embedded allocation, continuation extents and descriptor CRC checks.

use log::{trace, warn};
use serde::Serialize;

pub const TAG_PVD: u16 = 1;
pub const TAG_AVDP: u16 = 2;
pub const TAG_VDP: u16 = 3;
pub const TAG_IUVD: u16 = 4;
pub const TAG_PD: u16 = 5;
pub const TAG_LVD: u16 = 6;
pub const TAG_USD: u16 = 7;
pub const TAG_TD: u16 = 8;
pub const TAG_LVID: u16 = 9;
pub const TAG_FSD: u16 = 256;
pub const TAG_FID: u16 = 257;
pub const TAG_AED: u16 = 258;
pub const TAG_FE: u16 = 261;
pub const TAG_EFE: u16 = 266;

pub fn tag_name(id: u16) -> &'static str {
    match id {
        TAG_PVD => "Primary Volume Descriptor",
        TAG_AVDP => "Anchor Volume Descriptor Pointer",
        TAG_VDP => "Volume Descriptor Pointer",
        TAG_IUVD => "Implementation Use Volume Descriptor",
        TAG_PD => "Partition Descriptor",
        TAG_LVD => "Logical Volume Descriptor",
        TAG_USD => "Unallocated Space Descriptor",
        TAG_TD => "Terminating Descriptor",
        TAG_LVID => "Logical Volume Integrity Descriptor",
        TAG_FSD => "File Set Descriptor",
        TAG_FID => "File Identifier Descriptor",
        TAG_AED => "Allocation Extent Descriptor",
        TAG_FE => "File Entry",
        TAG_EFE => "Extended File Entry",
        _ => "?",
    }
}

pub(crate) fn u16le(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}

pub(crate) fn u32le(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

pub(crate) fn u64le(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}

/// CRC-ITU-T (x^16 + x^12 + x^5 + 1, init 0), ECMA-167 §3/7.2.6.
pub fn crc_itu(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc
}

/// Descriptor tag (16 bytes), ECMA-167 3/7.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub id: u16,
    pub version: u16,
    pub serial: u16,
    pub crc: u16,
    pub crc_len: u16,
    pub location: u32,
}

/// Parses and validates the tag checksum. The CRC is checked too but only logged, because
/// some mastering tools write sloppy CRCs and readers (Linux, Windows) accept them.
pub fn parse_tag(d: &[u8]) -> Option<Tag> {
    if d.len() < 16 {
        return None;
    }
    let sum = d[..16].iter().enumerate().filter(|&(i, _)| i != 4).fold(0u8, |acc, (_, &b)| acc.wrapping_add(b));
    if sum != d[4] {
        return None;
    }
    let tag = Tag { id: u16le(d, 0), version: u16le(d, 2), serial: u16le(d, 6), crc: u16le(d, 8), crc_len: u16le(d, 10), location: u32le(d, 12) };
    let end = 16 + tag.crc_len as usize;
    if end <= d.len() {
        let crc = crc_itu(&d[16..end]);
        if crc != tag.crc {
            warn!("UDF: CRC-Abweichung in {} bei Block {}: gespeichert 0x{:04X}, berechnet 0x{crc:04X}", tag_name(tag.id), tag.location, tag.crc);
        }
    } else {
        trace!("UDF: CRC-Länge {} reicht über den Puffer ({} B), nicht geprüft", tag.crc_len, d.len());
    }
    Some(tag)
}

/// OSTA CS0 d-characters: compression id 8 = one byte per char (Latin-1), 16 = UCS-2 BE.
pub fn decode_dchars(d: &[u8]) -> String {
    match d.split_first() {
        None => String::new(),
        Some((8 | 254, rest)) => rest.iter().map(|&b| b as char).collect(),
        Some((16 | 255, rest)) => char::decode_utf16(rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c))).map(|r| r.unwrap_or('\u{FFFD}')).collect(),
        Some((id, _)) => format!("<Kompression {id}?>"),
    }
}

/// Fixed-size dstring: the last byte holds the used length (including the compression id).
pub fn decode_dstring(d: &[u8]) -> String {
    let Some(&used) = d.last() else { return String::new() };
    let used = (used as usize).min(d.len() - 1);
    decode_dchars(&d[..used])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ExtentAd {
    pub length: u32,
    pub location: u32,
}

pub fn extent_ad(d: &[u8], o: usize) -> ExtentAd {
    ExtentAd { length: u32le(d, o), location: u32le(d, o + 4) }
}

/// long_ad (ECMA-167 4/14.14.2): 30-bit length + 2-bit extent type, lb_addr.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LongAd {
    pub length: u32,
    pub extent_type: u8,
    pub block: u32,
    pub partition_ref: u16,
}

pub fn long_ad(d: &[u8], o: usize) -> LongAd {
    let raw = u32le(d, o);
    LongAd { length: raw & 0x3FFF_FFFF, extent_type: (raw >> 30) as u8, block: u32le(d, o + 4), partition_ref: u16le(d, o + 8) }
}

#[derive(Debug, Clone, Serialize)]
pub struct PrimaryVolume {
    pub volume_id: String,
    pub volume_set_id: String,
    pub recorded: String,
    pub application: String,
    pub implementation: String,
}

pub fn parse_pvd(d: &[u8]) -> PrimaryVolume {
    PrimaryVolume {
        volume_id: decode_dstring(&d[24..56]),
        volume_set_id: decode_dstring(&d[72..200]),
        recorded: timestamp(&d[376..388]),
        application: regid(&d[344..376]),
        implementation: regid(&d[388..420]),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Partition {
    pub number: u16,
    pub contents: String,
    pub access_type: u32,
    pub start: u32,
    pub length: u32,
}

pub fn parse_pd(d: &[u8]) -> Partition {
    Partition { number: u16le(d, 22), contents: regid(&d[24..56]), access_type: u32le(d, 184), start: u32le(d, 188), length: u32le(d, 192) }
}

#[derive(Debug, Clone, Serialize)]
pub enum PartitionMap {
    /// Type 1: plain physical partition.
    Physical { partition_number: u16 },
    /// Type 2 (virtual/sparable/metadata, UDF 1.50+) – not needed for DVD-Video.
    Other { identifier: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct LogicalVolume {
    pub id: String,
    pub block_size: u32,
    pub domain: String,
    pub fsd: LongAd,
    pub maps: Vec<PartitionMap>,
}

pub fn parse_lvd(d: &[u8]) -> LogicalVolume {
    let map_table_len = u32le(d, 264) as usize;
    let map_count = u32le(d, 268);
    let mut maps = Vec::new();
    let mut pos = 440;
    let end = (440 + map_table_len).min(d.len());
    for _ in 0..map_count {
        if pos + 2 > end {
            break;
        }
        let (kind, len) = (d[pos], d[pos + 1] as usize);
        if len == 0 {
            break;
        }
        maps.push(match kind {
            1 if len >= 6 && pos + 6 <= end => PartitionMap::Physical { partition_number: u16le(d, pos + 4) },
            _ => PartitionMap::Other { identifier: if pos + 36 <= end { regid(&d[pos + 4..pos + 36]) } else { format!("Typ {kind}") } },
        });
        pos += len;
    }
    LogicalVolume { id: decode_dstring(&d[84..212]), block_size: u32le(d, 212), domain: regid(&d[216..248]), fsd: long_ad(d, 248), maps }
}

#[derive(Debug, Clone, Serialize)]
pub struct FileSet {
    pub logical_volume_id: String,
    pub file_set_id: String,
    pub recorded: String,
    pub root: LongAd,
}

pub fn parse_fsd(d: &[u8]) -> FileSet {
    FileSet { recorded: timestamp(&d[16..28]), logical_volume_id: decode_dstring(&d[112..240]), file_set_id: decode_dstring(&d[304..336]), root: long_ad(d, 400) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum AllocType {
    Short,
    Long,
    Extended,
    Embedded,
}

/// File Entry (tag 261) or Extended File Entry (tag 266): the parts we need.
#[derive(Debug, Clone, Serialize)]
pub struct FileEntry {
    pub extended: bool,
    pub file_type: u8,
    pub alloc: AllocType,
    pub size: u64,
    pub modified: String,
    /// Raw allocation descriptors (or the embedded file data for [AllocType::Embedded]).
    #[serde(skip)]
    pub ad_bytes: Vec<u8>,
}

impl FileEntry {
    pub fn is_dir(&self) -> bool {
        self.file_type == 4
    }
}

pub fn parse_file_entry(d: &[u8], tag_id: u16) -> Option<FileEntry> {
    let extended = tag_id == TAG_EFE;
    // ICB tag at 16..36: file type at 27, flags at 34.
    let file_type = d[27];
    let alloc = match u16le(d, 34) & 0x7 {
        0 => AllocType::Short,
        1 => AllocType::Long,
        2 => AllocType::Extended,
        3 => AllocType::Embedded,
        other => {
            warn!("UDF: unbekannter Allocation-Typ {other}");
            return None;
        }
    };
    let (mod_off, l_ea_off) = if extended { (92, 208) } else { (84, 168) };
    let l_ea = u32le(d, l_ea_off) as usize;
    let l_ad = u32le(d, l_ea_off + 4) as usize;
    let ad_start = l_ea_off + 8 + l_ea;
    if ad_start + l_ad > d.len() {
        warn!("UDF: Allocation-Deskriptoren ({l_ad} B ab {ad_start}) passen nicht in den Block");
        return None;
    }
    Some(FileEntry { extended, file_type, alloc, size: u64le(d, 56), modified: timestamp(&d[mod_off..mod_off + 12]), ad_bytes: d[ad_start..ad_start + l_ad].to_vec() })
}

/// File Identifier Descriptor entry (ECMA-167 4/14.4).
#[derive(Debug, Clone, Serialize)]
pub struct Fid {
    pub name: String,
    pub is_dir: bool,
    pub is_parent: bool,
    pub is_deleted: bool,
    pub is_hidden: bool,
    pub icb: LongAd,
}

/// Walks the FIDs of a directory's data; stops at the first invalid tag.
pub fn parse_fids(data: &[u8]) -> Vec<Fid> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 38 <= data.len() {
        let Some(tag) = parse_tag(&data[pos..]) else {
            if data[pos..].iter().any(|&b| b != 0) {
                warn!("UDF: ungültiger FID-Tag an Offset {pos} im Verzeichnis, Rest ignoriert");
            }
            break;
        };
        if tag.id != TAG_FID {
            warn!("UDF: Tag {} statt FID an Offset {pos}", tag.id);
            break;
        }
        let characteristics = data[pos + 18];
        let l_fi = data[pos + 19] as usize;
        let l_iu = u16le(data, pos + 36) as usize;
        let name_start = pos + 38 + l_iu;
        if name_start + l_fi > data.len() {
            warn!("UDF: FID an Offset {pos} ragt über das Verzeichnisende");
            break;
        }
        out.push(Fid {
            name: decode_dchars(&data[name_start..name_start + l_fi]),
            is_hidden: characteristics & 0x01 != 0,
            is_dir: characteristics & 0x02 != 0,
            is_deleted: characteristics & 0x04 != 0,
            is_parent: characteristics & 0x08 != 0,
            icb: long_ad(data, pos + 20),
        });
        pos += (38 + l_iu + l_fi).div_ceil(4) * 4;
    }
    out
}

pub fn regid(d: &[u8]) -> String {
    let id: String = d[1..24].iter().take_while(|&&b| b != 0).map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' }).collect();
    id.trim().to_string()
}

/// ECMA-167 1/7.3 timestamp → "YYYY-MM-DD HH:MM:SS".
pub fn timestamp(d: &[u8]) -> String {
    let year = u16le(d, 2);
    if year == 0 {
        return "-".into();
    }
    format!("{year:04}-{:02}-{:02} {:02}:{:02}:{:02}", d[4], d[5], d[6], d[7], d[8])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_ecma_example() {
        // ECMA-167 3/7.2.6 example: CRC of bytes 70 6A 77 is 0x3299.
        assert_eq!(crc_itu(&[0x70, 0x6A, 0x77]), 0x3299);
    }

    #[test]
    fn strings() {
        assert_eq!(decode_dchars(&[8, b'V', b'I', b'D']), "VID");
        assert_eq!(decode_dchars(&[16, 0, b'A', 0x00, 0xE4]), "Aä");
        let mut ds = [0u8; 32];
        ds[0] = 8;
        ds[1..5].copy_from_slice(b"DISC");
        ds[31] = 5;
        assert_eq!(decode_dstring(&ds), "DISC");
    }

    #[test]
    fn tag_checksum_rejects_garbage() {
        assert!(parse_tag(&[0u8; 16]).is_some()); // all-zero sums to 0 == checksum 0
        let mut t = [0u8; 16];
        t[0] = 2;
        assert!(parse_tag(&t).is_none());
        t[4] = 2;
        assert_eq!(parse_tag(&t).unwrap().id, 2);
    }
}

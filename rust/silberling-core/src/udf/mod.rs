//! UDF reader (ECMA-167 / OSTA UDF 1.02 as used on DVD-Video): anchor → volume descriptor
//! sequence → partition + logical volume → file set → directories and files with their
//! extents. Port of Connectias `udf/UdfVolume.kt`, fixed and extended:
//! - Extended File Entries (tag 266) with their own field offsets,
//! - short_ad, long_ad and embedded data, unrecorded extents, continuation extents (AED),
//! - fallback anchors (N-1, N-257) and reserve volume descriptor sequence,
//! - every descriptor logged with its location, so a broken disc is diagnosable from the log.
//!
//! Extents are returned as absolute LBAs, which is what DVD-Video needs (VOBs are addressed
//! by sector, and CSS title keys are looked up by sector range).

pub mod build;
pub mod descriptors;
/// Test-image writer (host tests and `examples/make_test_image.rs`).
pub mod writer;

use log::{debug, info, trace, warn};
use serde::Serialize;

use crate::source::{ReadError, SECTOR, SectorSource};
use descriptors::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum UdfError {
    Read(ReadError),
    NoAnchor(String),
    Missing(String),
    Invalid(String),
}

impl From<ReadError> for UdfError {
    fn from(e: ReadError) -> Self {
        UdfError::Read(e)
    }
}

impl std::fmt::Display for UdfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UdfError::Read(e) => write!(f, "{e}"),
            UdfError::NoAnchor(detail) => write!(f, "kein UDF-Dateisystem gefunden ({detail})"),
            UdfError::Missing(what) => write!(f, "UDF: {what} fehlt"),
            UdfError::Invalid(what) => write!(f, "UDF ungültig: {what}"),
        }
    }
}

type Result<T> = std::result::Result<T, UdfError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Extent {
    /// Absolute sector number on the disc.
    pub lba: u32,
    /// Length in bytes.
    pub length: u32,
    /// false for "allocated but not recorded" / "not allocated" (reads as zeros).
    pub recorded: bool,
}

impl Extent {
    pub fn sectors(&self) -> u32 {
        self.length.div_ceil(SECTOR as u32)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: String,
    pub extents: Vec<Extent>,
    pub icb: LongAd,
    pub alloc: AllocType,
    pub extended_fe: bool,
}

impl DirEntry {
    /// First sector of the data, if it lives in a recorded extent.
    pub fn start_lba(&self) -> Option<u32> {
        self.extents.iter().find(|e| e.recorded && e.length > 0).map(|e| e.lba)
    }

    /// True if all recorded extents follow each other without gaps (DVD-Video requires this).
    pub fn is_contiguous(&self) -> bool {
        self.extents.windows(2).all(|w| w[0].lba + w[0].sectors() == w[1].lba)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UdfVolume {
    pub anchor_lba: u32,
    pub primary: Option<PrimaryVolume>,
    pub partition: Partition,
    pub logical: LogicalVolume,
    pub file_set: FileSet,
    pub iso9660_bridge: bool,
    pub nsr: Option<String>,
}

const MAX_VDS_BLOCKS: u32 = 64;
const MAX_AED_CHAIN: usize = 32;
/// Directories on DVDs are tiny; this guards against garbage sizes.
const MAX_DIR_BYTES: u64 = 4 * 1024 * 1024;

fn read_sector(src: &mut dyn SectorSource, lba: u32) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; SECTOR];
    src.read(lba, 1, &mut buf)?;
    Ok(buf)
}

impl UdfVolume {
    pub fn open(src: &mut dyn SectorSource) -> Result<UdfVolume> {
        let total = src.sector_count();
        info!("UDF: öffne {} ({total} Sektoren)", src.describe());
        let (iso9660_bridge, nsr) = Self::volume_recognition(src);

        let mut candidates = vec![256u32];
        if total > 512 {
            candidates.extend([(total - 1) as u32, (total - 257) as u32]);
        }
        let mut anchor = None;
        let mut tried = Vec::new();
        for lba in candidates {
            match read_sector(src, lba) {
                Ok(d) => match parse_tag(&d) {
                    Some(t) if t.id == TAG_AVDP => {
                        anchor = Some((lba, extent_ad(&d, 16), extent_ad(&d, 24)));
                        break;
                    }
                    other => tried.push(format!("{lba}: Tag {:?}", other.map(|t| t.id))),
                },
                Err(e) => tried.push(format!("{lba}: {e}")),
            }
        }
        let (anchor_lba, main_vds, reserve_vds) = anchor.ok_or_else(|| {
            warn!("UDF: kein Anchor gefunden: {}", tried.join("; "));
            UdfError::NoAnchor(tried.join("; "))
        })?;
        info!("UDF: Anchor bei {anchor_lba}, Haupt-VDS {}+{} B, Reserve-VDS {}+{} B", main_vds.location, main_vds.length, reserve_vds.location, reserve_vds.length);

        let (primary, partition, logical) = match Self::read_vds(src, main_vds) {
            Ok(v) => v,
            Err(e) => {
                warn!("UDF: Haupt-VDS unbrauchbar ({e}), versuche Reserve-VDS");
                Self::read_vds(src, reserve_vds)?
            }
        };
        if logical.block_size != SECTOR as u32 {
            return Err(UdfError::Invalid(format!("Blockgröße {} statt {SECTOR}", logical.block_size)));
        }
        match logical.maps.first() {
            Some(PartitionMap::Physical { partition_number }) if *partition_number == partition.number => {}
            other => warn!("UDF: Partition-Map 0 ist {other:?}, Partition-Deskriptor hat Nummer {} – nehme ihn trotzdem", partition.number),
        }
        if logical.maps.len() > 1 {
            warn!("UDF: {} Partition-Maps, nur Map 0 wird unterstützt: {:?}", logical.maps.len(), logical.maps);
        }

        let fsd_lba = partition.start + logical.fsd.block;
        let d = read_sector(src, fsd_lba)?;
        match parse_tag(&d) {
            Some(t) if t.id == TAG_FSD => {}
            other => return Err(UdfError::Invalid(format!("kein File Set Descriptor bei {fsd_lba} (Tag {:?})", other.map(|t| t.id)))),
        }
        let file_set = parse_fsd(&d);
        info!(
            "UDF: File Set „{}“ / Volume „{}“, aufgenommen {}, Root-ICB Block {} (LBA {})",
            file_set.file_set_id,
            file_set.logical_volume_id,
            file_set.recorded,
            file_set.root.block,
            partition.start + file_set.root.block
        );
        Ok(UdfVolume { anchor_lba, primary, partition, logical, file_set, iso9660_bridge, nsr })
    }

    /// Volume Recognition Sequence (sectors 16…): purely informational.
    fn volume_recognition(src: &mut dyn SectorSource) -> (bool, Option<String>) {
        let mut iso = false;
        let mut nsr = None;
        let mut ids = Vec::new();
        for lba in 16..32 {
            let Ok(d) = read_sector(src, lba) else { break };
            let id = String::from_utf8_lossy(&d[1..6]).to_string();
            match id.as_str() {
                "CD001" => iso = true,
                "NSR02" | "NSR03" => nsr = Some(id.clone()),
                "BEA01" | "TEA01" | "BOOT2" | "CDW02" => {}
                _ => break,
            }
            ids.push(format!("{lba}:{id}"));
        }
        info!("UDF: Erkennungssequenz [{}] → ISO9660-Brücke={iso}, {}", ids.join(" "), nsr.as_deref().unwrap_or("kein NSR"));
        (iso, nsr)
    }

    fn read_vds(src: &mut dyn SectorSource, vds: ExtentAd) -> Result<(Option<PrimaryVolume>, Partition, LogicalVolume)> {
        let mut primary = None;
        let mut partition = None;
        let mut logical = None;
        let blocks = (vds.length / SECTOR as u32).clamp(1, MAX_VDS_BLOCKS);
        for i in 0..blocks {
            let lba = vds.location + i;
            let d = read_sector(src, lba)?;
            let Some(tag) = parse_tag(&d) else {
                debug!("UDF: VDS-Block {lba} ohne gültigen Tag, Ende");
                break;
            };
            debug!("UDF: VDS {lba}: {} (Tag {}, Version {}, Ort {})", tag_name(tag.id), tag.id, tag.version, tag.location);
            if tag.location != lba {
                debug!("UDF: Tag-Ort {} ≠ Block {lba}", tag.location);
            }
            match tag.id {
                TAG_PVD => {
                    let p = parse_pvd(&d);
                    info!("UDF: Volume „{}“, Set „{}“, aufgenommen {}, Programm „{}“, Implementierung „{}“", p.volume_id, p.volume_set_id, p.recorded, p.application, p.implementation);
                    primary.get_or_insert(p);
                }
                TAG_PD => {
                    let p = parse_pd(&d);
                    info!("UDF: Partition {} „{}“ ab LBA {}, {} Blöcke, Zugriff {}", p.number, p.contents, p.start, p.length, p.access_type);
                    partition.get_or_insert(p);
                }
                TAG_LVD => {
                    let l = parse_lvd(&d);
                    info!("UDF: Logical Volume „{}“, Domäne „{}“, Blockgröße {}, Maps {:?}, FSD Block {}", l.id, l.domain, l.block_size, l.maps, l.fsd.block);
                    logical.get_or_insert(l);
                }
                TAG_TD => break,
                TAG_VDP => warn!("UDF: Volume Descriptor Pointer (VDS-Fortsetzung) wird nicht verfolgt"),
                _ => {}
            }
        }
        Ok((
            primary,
            partition.ok_or_else(|| UdfError::Missing("Partition Descriptor".into()))?,
            logical.ok_or_else(|| UdfError::Missing("Logical Volume Descriptor".into()))?,
        ))
    }

    pub fn root(&self) -> LongAd {
        self.file_set.root
    }

    fn lba_of(&self, block: u32, partition_ref: u16) -> u32 {
        if partition_ref != 0 {
            warn!("UDF: Partition-Referenz {partition_ref} ≠ 0, nehme trotzdem Partition 0");
        }
        self.partition.start + block
    }

    pub fn file_entry(&self, src: &mut dyn SectorSource, icb: &LongAd) -> Result<FileEntry> {
        let lba = self.lba_of(icb.block, icb.partition_ref);
        let d = read_sector(src, lba)?;
        let tag = parse_tag(&d).ok_or_else(|| UdfError::Invalid(format!("kein gültiger Tag bei LBA {lba}")))?;
        if tag.id != TAG_FE && tag.id != TAG_EFE {
            return Err(UdfError::Invalid(format!("{} statt File Entry bei LBA {lba}", tag_name(tag.id))));
        }
        let fe = parse_file_entry(&d, tag.id).ok_or_else(|| UdfError::Invalid(format!("File Entry bei LBA {lba} nicht lesbar")))?;
        trace!("UDF: FE LBA {lba}: {} Typ {} {:?} {} B, {} B ADs", if fe.extended { "EFE" } else { "FE" }, fe.file_type, fe.alloc, fe.size, fe.ad_bytes.len());
        Ok(fe)
    }

    /// Resolves the allocation descriptors of `fe` into absolute extents (following AED chains).
    pub fn extents(&self, src: &mut dyn SectorSource, fe: &FileEntry) -> Result<Vec<Extent>> {
        let step = match fe.alloc {
            AllocType::Short => 8,
            AllocType::Long => 16,
            AllocType::Embedded => return Ok(Vec::new()),
            AllocType::Extended => return Err(UdfError::Invalid("extended_ad-Allokation wird nicht unterstützt".into())),
        };
        let mut out = Vec::new();
        let mut ads = fe.ad_bytes.clone();
        for depth in 0..=MAX_AED_CHAIN {
            let mut next = None;
            for ad in ads.chunks_exact(step) {
                let raw = u32le(ad, 0);
                let (length, kind) = (raw & 0x3FFF_FFFF, (raw >> 30) as u8);
                if length == 0 {
                    break;
                }
                let (block, pref) = if step == 8 { (u32le(ad, 4), 0) } else { (u32le(ad, 4), u16le(ad, 8)) };
                match kind {
                    3 => {
                        next = Some(self.lba_of(block, pref));
                        break;
                    }
                    _ => out.push(Extent { lba: self.lba_of(block, pref), length, recorded: kind == 0 }),
                }
            }
            let Some(aed_lba) = next else { return Ok(out) };
            if depth == MAX_AED_CHAIN {
                break;
            }
            let d = read_sector(src, aed_lba)?;
            match parse_tag(&d) {
                Some(t) if t.id == TAG_AED => {
                    let l_ad = (u32le(&d, 20) as usize).min(SECTOR - 24);
                    debug!("UDF: Fortsetzungs-Deskriptoren bei LBA {aed_lba}, {l_ad} B");
                    ads = d[24..24 + l_ad].to_vec();
                }
                other => return Err(UdfError::Invalid(format!("Allocation Extent Descriptor bei {aed_lba} erwartet, Tag {:?}", other.map(|t| t.id)))),
            }
        }
        Err(UdfError::Invalid(format!("mehr als {MAX_AED_CHAIN} verkettete Allocation Extents")))
    }

    /// Reads a whole (small) file or directory into memory.
    pub fn read_data(&self, src: &mut dyn SectorSource, fe: &FileEntry, max: u64) -> Result<Vec<u8>> {
        if fe.size > max {
            return Err(UdfError::Invalid(format!("Datei mit {} B größer als erlaubt ({max} B)", fe.size)));
        }
        if fe.alloc == AllocType::Embedded {
            let mut data = fe.ad_bytes.clone();
            data.truncate(fe.size as usize);
            return Ok(data);
        }
        let mut data = Vec::with_capacity(fe.size as usize);
        for ext in self.extents(src, fe)? {
            let want = (ext.length as u64).min(fe.size - data.len() as u64) as usize;
            if want == 0 {
                break;
            }
            if ext.recorded {
                let mut buf = vec![0u8; ext.sectors() as usize * SECTOR];
                src.read(ext.lba, ext.sectors(), &mut buf)?;
                data.extend_from_slice(&buf[..want]);
            } else {
                data.resize(data.len() + want, 0);
            }
        }
        if (data.len() as u64) < fe.size {
            warn!("UDF: Extents decken nur {} von {} B ab", data.len(), fe.size);
        }
        Ok(data)
    }

    pub fn read_dir(&self, src: &mut dyn SectorSource, icb: &LongAd) -> Result<Vec<DirEntry>> {
        let fe = self.file_entry(src, icb)?;
        if !fe.is_dir() {
            return Err(UdfError::Invalid(format!("Block {} ist kein Verzeichnis (Typ {})", icb.block, fe.file_type)));
        }
        let data = self.read_data(src, &fe, MAX_DIR_BYTES)?;
        let mut entries = Vec::new();
        for fid in parse_fids(&data) {
            if fid.is_parent {
                continue;
            }
            if fid.is_deleted {
                debug!("UDF: gelöschter Eintrag „{}“ übersprungen", fid.name);
                continue;
            }
            let child = self.file_entry(src, &fid.icb)?;
            let extents = self.extents(src, &child)?;
            let entry = DirEntry {
                name: fid.name,
                is_dir: fid.is_dir || child.is_dir(),
                hidden: fid.is_hidden,
                size: child.size,
                modified: child.modified.clone(),
                extents,
                icb: fid.icb,
                alloc: child.alloc,
                extended_fe: child.extended,
            };
            debug!(
                "UDF: {}{} {} B, {:?}, {} Extent(s) ab LBA {:?}{}",
                entry.name,
                if entry.is_dir { "/" } else { "" },
                entry.size,
                entry.alloc,
                entry.extents.len(),
                entry.start_lba(),
                if entry.is_contiguous() { "" } else { ", NICHT zusammenhängend" }
            );
            entries.push(entry);
        }
        Ok(entries)
    }

    /// Case-insensitive lookup of a path like `VIDEO_TS/VIDEO_TS.IFO`.
    pub fn lookup(&self, src: &mut dyn SectorSource, path: &str) -> Result<DirEntry> {
        let mut icb = self.root();
        let mut found = None;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let entries = self.read_dir(src, &icb)?;
            let entry = entries.into_iter().find(|e| e.name.eq_ignore_ascii_case(part)).ok_or_else(|| UdfError::Missing(format!("„{path}“")))?;
            icb = entry.icb;
            found = Some(entry);
        }
        found.ok_or_else(|| UdfError::Missing("leerer Pfad".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::iso::IsoFileSource;
    use crate::source::mem::MemSource;
    use writer::{ImageFile, build_image};

    #[test]
    fn opens_mkudffs_image() {
        // Empty UDF 1.02 image made with `mkudffs --media-type=dvd --udfrev=1.02 --label=SILBERTEST`.
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mkudffs-empty-udf102.udf");
        let mut src = IsoFileSource::open(&path).unwrap();
        let vol = UdfVolume::open(&mut src).unwrap();
        assert_eq!(vol.logical.id, "SILBERTEST");
        assert_eq!(vol.primary.as_ref().unwrap().volume_id, "SILBERTEST");
        assert_eq!(vol.nsr.as_deref(), Some("NSR02"));
        let root = vol.read_dir(&mut src, &vol.root()).unwrap();
        assert!(root.is_empty(), "{root:?}");
    }

    #[test]
    fn reads_dvd_video_layout_from_own_writer() {
        let files = vec![
            ImageFile::new("VIDEO_TS/VIDEO_TS.IFO", b"DVDVIDEO-VMG".to_vec(), 3000),
            ImageFile::new("VIDEO_TS/VTS_01_0.IFO", b"DVDVIDEO-VTS".to_vec(), 5000),
            ImageFile::new("VIDEO_TS/VTS_01_1.VOB", vec![7u8; 3 * SECTOR + 5], 0),
            ImageFile::new("AUDIO_TS/", Vec::new(), 0),
        ];
        let mut src = MemSource::new(build_image("TESTDISC", &files, true));
        let vol = UdfVolume::open(&mut src).unwrap();
        assert_eq!(vol.logical.id, "TESTDISC");
        let root = vol.read_dir(&mut src, &vol.root()).unwrap();
        let names: Vec<&str> = root.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["VIDEO_TS", "AUDIO_TS"]);
        let vob = vol.lookup(&mut src, "video_ts/vts_01_1.vob").unwrap();
        assert_eq!(vob.size, 3 * SECTOR as u64 + 5);
        assert_eq!(vob.extents[0].sectors(), 4);
        let ifo = vol.lookup(&mut src, "VIDEO_TS/VIDEO_TS.IFO").unwrap();
        let fe = vol.file_entry(&mut src, &ifo.icb).unwrap();
        assert!(fe.extended, "Writer benutzt für IFOs Extended File Entries");
        let data = vol.read_data(&mut src, &fe, 1 << 20).unwrap();
        assert_eq!(&data[..12], b"DVDVIDEO-VMG");
        assert_eq!(data.len(), 3000);
    }

    #[test]
    fn missing_anchor_is_reported() {
        let mut src = MemSource::new(vec![0u8; 600 * SECTOR]);
        assert!(matches!(UdfVolume::open(&mut src), Err(UdfError::NoAnchor(_))));
    }
}

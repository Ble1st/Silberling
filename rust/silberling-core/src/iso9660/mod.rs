//! ISO 9660 reader (ECMA-119) with Joliet – what nearly every data CD carries, and what DVDs
//! carry next to UDF as a "bridge". Read-only, used by the file explorer (`fs::DiscFs`).
//!
//! - Volume descriptors from sector 16 up to the terminator: the primary one (plain ISO 9660,
//!   8.3 names in upper case) and, if present, a Joliet supplementary one (escape sequence
//!   `%/@`, `%/C` or `%/E`; names in UCS-2, up to 64 characters). Joliet wins when both exist.
//! - Directory records never span a sector; a zero length byte means "rest of this sector is
//!   padding". `.` and `..` are skipped, `;1` version suffixes and a trailing dot are removed.
//! - Multi-extent files (flag bit 7, files > 4 GiB) are merged into one entry with several extents.
//!
//! Rock Ridge (POSIX names in the system use area) is not interpreted; a disc with Rock Ridge
//! almost always has Joliet too.

pub mod bridge;
pub mod writer;

use log::{debug, info, warn};
use serde::Serialize;

use crate::source::{ReadError, SECTOR, SectorSource};
use crate::udf::Extent;

/// Volume descriptors are looked for in sectors 16..16+this.
const MAX_DESCRIPTORS: u32 = 32;
/// Guards against garbage directory sizes.
const MAX_DIR_BYTES: u32 = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IsoError {
    Read(ReadError),
    NotIso(String),
    Invalid(String),
}

impl From<ReadError> for IsoError {
    fn from(e: ReadError) -> Self {
        IsoError::Read(e)
    }
}

impl std::fmt::Display for IsoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IsoError::Read(e) => write!(f, "{e}"),
            IsoError::NotIso(why) => write!(f, "kein ISO-9660-Dateisystem ({why})"),
            IsoError::Invalid(why) => write!(f, "ISO 9660 ungültig: {why}"),
        }
    }
}

type Result<T> = std::result::Result<T, IsoError>;

/// A directory as the reader addresses it: where its records are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DirRef {
    pub lba: u32,
    pub size: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct IsoEntry {
    pub name: String,
    pub is_dir: bool,
    pub hidden: bool,
    pub size: u64,
    /// "YYYY-MM-DD HH:MM:SS" (local time of the recording, as stored).
    pub modified: String,
    pub extents: Vec<Extent>,
}

impl IsoEntry {
    pub fn dir_ref(&self) -> Option<DirRef> {
        (self.is_dir && !self.extents.is_empty()).then(|| DirRef { lba: self.extents[0].lba, size: self.extents[0].length })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct IsoVolume {
    pub volume_id: String,
    pub system_id: String,
    pub publisher: String,
    pub application: String,
    pub created: String,
    /// Sectors according to the primary descriptor.
    pub volume_sectors: u32,
    /// `Some(level)` when names come from a Joliet descriptor.
    pub joliet: Option<u8>,
    pub root: DirRef,
}

fn read_sector(src: &mut dyn SectorSource, lba: u32) -> Result<Vec<u8>> {
    let mut buf = vec![0u8; SECTOR];
    src.read(lba, 1, &mut buf)?;
    Ok(buf)
}

fn u32le(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

fn u16le(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}

/// Space-padded a-/d-characters.
fn text(d: &[u8]) -> String {
    String::from_utf8_lossy(d).trim_end_matches([' ', '\0']).to_string()
}

/// UCS-2 big endian, space-padded (Joliet descriptor fields and names).
fn ucs2(d: &[u8]) -> String {
    let units: Vec<u16> = d.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
    String::from_utf16_lossy(&units).trim_end_matches([' ', '\0']).to_string()
}

/// 17-byte descriptor date "YYYYMMDDHHMMSScc" + offset.
fn long_date(d: &[u8]) -> String {
    let s = String::from_utf8_lossy(&d[..14]).to_string();
    if s.bytes().all(|b| b == b'0' || b == 0) {
        return "-".into();
    }
    format!("{}-{}-{} {}:{}:{}", &s[0..4], &s[4..6], &s[6..8], &s[8..10], &s[10..12], &s[12..14])
}

/// 7-byte directory record date.
fn short_date(d: &[u8]) -> String {
    if d[..6].iter().all(|&b| b == 0) {
        return "-".into();
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", 1900 + d[0] as u32, d[1], d[2], d[3], d[4], d[5])
}

/// "README.TXT;1" → "README.TXT", "DIR." → "DIR".
fn clean_name(raw: &str) -> String {
    let base = raw.split(';').next().unwrap_or(raw);
    base.strip_suffix('.').unwrap_or(base).to_string()
}

impl IsoVolume {
    pub fn open(src: &mut dyn SectorSource) -> Result<IsoVolume> {
        let mut primary = None;
        let mut joliet = None;
        for lba in 16..16 + MAX_DESCRIPTORS {
            let d = match read_sector(src, lba) {
                Ok(d) => d,
                Err(e) if lba == 16 => return Err(e),
                Err(e) => {
                    warn!("ISO 9660: Deskriptor bei {lba} nicht lesbar ({e}) – Suche beendet");
                    break;
                }
            };
            if &d[1..6] != b"CD001" {
                if lba == 16 {
                    return Err(IsoError::NotIso("keine Kennung „CD001“ in Sektor 16".into()));
                }
                debug!("ISO 9660: Sektor {lba} ist kein Volume-Deskriptor – Ende der Folge");
                break;
            }
            match d[0] {
                1 => {
                    debug!("ISO 9660: Primary Volume Descriptor bei {lba}");
                    primary = Some(d);
                }
                2 => {
                    let level = match &d[88..91] {
                        b"%/@" => Some(1),
                        b"%/C" => Some(2),
                        b"%/E" => Some(3),
                        _ => None,
                    };
                    match level {
                        Some(l) => {
                            debug!("ISO 9660: Joliet-Deskriptor (Stufe {l}) bei {lba}");
                            joliet.get_or_insert((l, d));
                        }
                        None => debug!("ISO 9660: Zusatz-Deskriptor ohne Joliet-Kennung bei {lba}"),
                    }
                }
                0 => debug!("ISO 9660: Boot Record bei {lba} (El Torito)"),
                255 => {
                    debug!("ISO 9660: Terminator bei {lba}");
                    break;
                }
                t => debug!("ISO 9660: Deskriptor-Typ {t} bei {lba} übergangen"),
            }
        }
        let p = primary.ok_or_else(|| IsoError::NotIso("kein Primary Volume Descriptor".into()))?;
        let block = u16le(&p, 128);
        if block as usize != SECTOR {
            return Err(IsoError::Invalid(format!("Blockgröße {block} statt {SECTOR}")));
        }
        let (names_from, level) = match &joliet {
            Some((l, d)) => (d.as_slice(), Some(*l)),
            None => (p.as_slice(), None),
        };
        let root_rec = &names_from[156..190];
        let root = DirRef { lba: u32le(root_rec, 2), size: u32le(root_rec, 10) };
        let v = IsoVolume {
            volume_id: if level.is_some() { ucs2(&names_from[40..72]) } else { text(&p[40..72]) },
            system_id: text(&p[8..40]),
            publisher: text(&p[318..446]),
            application: text(&p[574..702]),
            created: long_date(&p[813..830]),
            volume_sectors: u32le(&p, 80),
            joliet: level,
            root,
        };
        info!(
            "ISO 9660: Volume „{}“, {} Sektoren, erstellt {}, Programm „{}“, {}, Wurzel bei {} ({} B)",
            v.volume_id,
            v.volume_sectors,
            v.created,
            v.application,
            match level {
                Some(l) => format!("Joliet-Namen (Stufe {l})"),
                None => "nur ISO-9660-Namen".into(),
            },
            root.lba,
            root.size
        );
        Ok(v)
    }

    pub fn root(&self) -> DirRef {
        self.root
    }

    pub fn read_dir(&self, src: &mut dyn SectorSource, dir: DirRef) -> Result<Vec<IsoEntry>> {
        if dir.size > MAX_DIR_BYTES {
            return Err(IsoError::Invalid(format!("Verzeichnis bei {} mit {} B", dir.lba, dir.size)));
        }
        let sectors = dir.size.div_ceil(SECTOR as u32).max(1);
        let mut data = vec![0u8; sectors as usize * SECTOR];
        src.read(dir.lba, sectors, &mut data)?;
        data.truncate(dir.size as usize);
        let mut out: Vec<IsoEntry> = Vec::new();
        let mut pos = 0usize;
        // A multi-extent file continues in the next record with the same name.
        let mut continuing = false;
        while pos < data.len() {
            let len = data[pos] as usize;
            if len == 0 {
                // Padding up to the next sector.
                pos = (pos / SECTOR + 1) * SECTOR;
                continue;
            }
            if len < 34 || pos + len > data.len() {
                warn!("ISO 9660: kaputter Verzeichniseintrag bei {}+{pos} (Länge {len}) – Rest übergangen", dir.lba);
                break;
            }
            let r = &data[pos..pos + len];
            pos += len;
            let id_len = r[32] as usize;
            if 33 + id_len > len {
                warn!("ISO 9660: Name länger als der Eintrag bei {}+{} – übergangen", dir.lba, pos - len);
                continue;
            }
            let id = &r[33..33 + id_len];
            if id_len == 1 && (id[0] == 0 || id[0] == 1) {
                continue;
            }
            let flags = r[25];
            let ext_attr = r[1] as u32;
            let extent = Extent { lba: u32le(r, 2) + ext_attr, length: u32le(r, 10), recorded: true };
            if continuing && let Some(last) = out.last_mut() {
                last.size += extent.length as u64;
                last.extents.push(extent);
                continuing = flags & 0x80 != 0;
                continue;
            }
            let raw = if self.joliet.is_some() { ucs2(id) } else { String::from_utf8_lossy(id).to_string() };
            let entry = IsoEntry {
                name: clean_name(&raw),
                is_dir: flags & 0x02 != 0,
                hidden: flags & 0x01 != 0,
                size: extent.length as u64,
                modified: short_date(&r[18..25]),
                extents: vec![extent],
            };
            continuing = flags & 0x80 != 0;
            out.push(entry);
        }
        for e in &out {
            debug!(
                "ISO 9660: {}{} {} B, {} Extent(s) ab LBA {}",
                e.name,
                if e.is_dir { "/" } else { "" },
                e.size,
                e.extents.len(),
                e.extents.first().map(|x| x.lba).unwrap_or(0)
            );
        }
        Ok(out)
    }

    /// Case-insensitive lookup of a directory path like `DOCS/2024`.
    pub fn dir_at(&self, src: &mut dyn SectorSource, path: &str) -> Result<DirRef> {
        let mut dir = self.root;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            let entries = self.read_dir(src, dir)?;
            let e = entries
                .iter()
                .find(|e| e.is_dir && e.name.eq_ignore_ascii_case(part))
                .ok_or_else(|| IsoError::Invalid(format!("Verzeichnis „{part}“ in „{path}“ fehlt")))?;
            dir = e.dir_ref().ok_or_else(|| IsoError::Invalid(format!("„{part}“ ohne Daten")))?;
        }
        Ok(dir)
    }
}

#[cfg(test)]
mod tests {
    use super::writer::{IsoFile, build_iso};
    use super::*;
    use crate::source::mem::MemSource;

    fn sample(joliet: bool) -> MemSource {
        let files = vec![
            IsoFile::file("README.TXT", b"Hallo Silberling\n".to_vec()),
            IsoFile::file("Urlaubsfotos 2024/Strand am Meer.jpg", vec![0xAB; 5000]),
            IsoFile::file("Urlaubsfotos 2024/Berge/Gipfel.jpg", vec![0xCD; 3 * 2048]),
            IsoFile::dir("LEER"),
        ];
        MemSource::new(build_iso("TESTDISC", &files, joliet))
    }

    #[test]
    fn joliet_gives_long_names_and_nested_directories() {
        let mut src = sample(true);
        let v = IsoVolume::open(&mut src).unwrap();
        assert_eq!(v.joliet, Some(3));
        assert_eq!(v.volume_id, "TESTDISC");
        let root = v.read_dir(&mut src, v.root()).unwrap();
        let names: Vec<&str> = root.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["LEER", "README.TXT", "Urlaubsfotos 2024"]);
        let readme = &root[1];
        assert_eq!(readme.size, 17);
        assert!(!readme.is_dir);
        let fotos = v.dir_at(&mut src, "urlaubsfotos 2024").unwrap();
        let inner = v.read_dir(&mut src, fotos).unwrap();
        assert_eq!(inner.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Berge", "Strand am Meer.jpg"]);
        let berge_dir = v.dir_at(&mut src, "Urlaubsfotos 2024/Berge").unwrap();
        let berge = v.read_dir(&mut src, berge_dir).unwrap();
        assert_eq!(berge[0].name, "Gipfel.jpg");
        assert_eq!(berge[0].size, 3 * 2048);
    }

    #[test]
    fn without_joliet_the_8_3_names_come_out_clean() {
        let mut src = sample(false);
        let v = IsoVolume::open(&mut src).unwrap();
        assert_eq!(v.joliet, None);
        let root = v.read_dir(&mut src, v.root()).unwrap();
        assert!(root.iter().any(|e| e.name == "README.TXT"), "{root:?}");
        assert!(root.iter().all(|e| !e.name.contains(';')));
    }

    #[test]
    fn file_data_is_where_the_extent_says() {
        let mut src = sample(true);
        let v = IsoVolume::open(&mut src).unwrap();
        let root = v.read_dir(&mut src, v.root()).unwrap();
        let readme = root.iter().find(|e| e.name == "README.TXT").unwrap();
        let mut buf = vec![0u8; SECTOR];
        src.read(readme.extents[0].lba, 1, &mut buf).unwrap();
        assert_eq!(&buf[..17], b"Hallo Silberling\n");
    }

    #[test]
    fn a_udf_only_image_is_not_iso() {
        let img = crate::udf::writer::build_image("X", &[], false);
        let mut src = MemSource::new(img);
        assert!(matches!(IsoVolume::open(&mut src), Err(IsoError::NotIso(_))));
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("README.TXT;1"), "README.TXT");
        assert_eq!(clean_name("DIR."), "DIR");
        assert_eq!(clean_name("A.B"), "A.B");
    }
}

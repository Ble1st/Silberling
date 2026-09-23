//! DVD-Video level on top of UDF: the VIDEO_TS listing with its sector extents, sanity checks
//! against the DVD-Video layout rules (naming, contiguity, IFO < VOB < BUP order, IFO magic)
//! and a read test that measures throughput and finds CSS-scrambled areas.

use std::time::Instant;

use log::{debug, info, warn};
use serde::Serialize;

use crate::source::budget::ErrorBudget;
use crate::source::cache::CachedSource;
use crate::source::{ReadError, SECTOR, SectorSource, is_scrambled_sector};
use crate::udf::{DirEntry, UdfVolume};

#[derive(Debug, Clone, Serialize)]
pub struct VideoTsFile {
    pub name: String,
    pub size: u64,
    pub lba: Option<u32>,
    pub sectors: u64,
    pub extents: usize,
    pub contiguous: bool,
    /// 0 = VMG (VIDEO_TS.*), 1–99 = title set.
    pub title_set: Option<u8>,
    pub kind: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscListing {
    pub source: String,
    pub volume_id: String,
    pub logical_volume_id: String,
    pub application: String,
    pub recorded: String,
    pub total_sectors: u64,
    pub partition_start: u32,
    pub partition_sectors: u32,
    pub root: Vec<String>,
    pub has_video_ts: bool,
    pub has_audio_ts: bool,
    pub files: Vec<VideoTsFile>,
    pub title_sets: Option<u16>,
    /// Regions VIDEO_TS.IFO allows (1–8), from the VMG category.
    pub regions: Option<Vec<u8>>,
    pub provider: Option<String>,
    pub warnings: Vec<String>,
    pub duration_ms: u64,
    pub cache: crate::source::cache::CacheStats,
}

fn classify_name(name: &str) -> (Option<u8>, String) {
    let upper = name.to_ascii_uppercase();
    let Some((stem, ext)) = upper.rsplit_once('.') else { return (None, "?".into()) };
    if !matches!(ext, "IFO" | "BUP" | "VOB") {
        return (None, "?".into());
    }
    if stem == "VIDEO_TS" {
        return (Some(0), ext.to_string());
    }
    // VTS_nn_m
    let b = stem.as_bytes();
    if b.len() == 8 && stem.starts_with("VTS_") && b[6] == b'_' && b[4..6].iter().all(u8::is_ascii_digit) && b[7].is_ascii_digit() {
        let set: u8 = stem[4..6].parse().unwrap_or(0);
        let part = b[7] - b'0';
        let kind = match (ext, part) {
            ("VOB", 0) => "VOB (Menü)".to_string(),
            ("VOB", n) => format!("VOB (Titel {n})"),
            (e, 0) => e.to_string(),
            _ => return (None, "?".into()),
        };
        if (1..=99).contains(&set) {
            return (Some(set), kind);
        }
    }
    (None, "?".into())
}

/// Sort key inside a title set: IFO, menu VOB, title VOBs 1–9, BUP.
fn order_key(f: &VideoTsFile) -> (u8, u8) {
    let rank = if f.kind == "IFO" {
        0
    } else if f.kind.starts_with("VOB (Menü)") {
        1
    } else if f.kind.starts_with("VOB (Titel") {
        2 + f.name.as_bytes().get(7).map(|c| c - b'0').unwrap_or(0)
    } else if f.kind == "VOB" {
        1
    } else {
        20
    };
    (f.title_set.unwrap_or(255), rank)
}

/// Medium errors in a row, before anything was readable, after which the listing gives up.
const UNREADABLE_LIMIT: u32 = 2;
const UNREADABLE: &str = "Disc nicht lesbar: schon die ersten Verwaltungssektoren liefern nur Lesefehler. \
Falls das ein Rohling ist, auf dem gerade simuliert wurde: das Laufwerk zeigt dann eine Scheinspur – \
Laufwerk kurz vom Strom trennen, danach ist der Rohling wieder leer.";

pub fn list(src: &mut dyn SectorSource) -> Result<DiscListing, String> {
    let started = Instant::now();
    let source = src.describe();
    info!("=== DVD-Auflistung von {source} ===");
    let total_sectors = src.sector_count();
    if total_sectors <= 16 {
        info!("Nur {total_sectors} Sektor(en) – leere Disc, nichts aufzulisten");
        return Err(crate::discfs::EMPTY_DISC.into());
    }
    // Opening is where a disc that cannot be read at all shows it; don't grind through every
    // retry of every anchor candidate (see `source::budget`).
    let vol = {
        let mut budget = ErrorBudget::new(src, UNREADABLE_LIMIT);
        let opened = UdfVolume::open(&mut CachedSource::new(&mut budget, 64));
        match opened {
            Ok(v) => v,
            Err(e) if budget.exhausted() => {
                warn!("Auflistung aufgegeben: {e}");
                return Err(UNREADABLE.into());
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let mut cache = CachedSource::new(src, 64);
    let root = vol.read_dir(&mut cache, &vol.root()).map_err(|e| e.to_string())?;
    let root_names: Vec<String> = root.iter().map(|e| format!("{}{}", e.name, if e.is_dir { "/" } else { "" })).collect();
    info!("Wurzelverzeichnis: {}", root_names.join(", "));

    let mut warnings = Vec::new();
    let find_dir = |name: &str| root.iter().find(|e| e.is_dir && e.name.eq_ignore_ascii_case(name));
    let has_audio_ts = find_dir("AUDIO_TS").is_some();
    let video_ts: Vec<DirEntry> = match find_dir("VIDEO_TS") {
        Some(dir) => vol.read_dir(&mut cache, &dir.icb).map_err(|e| e.to_string())?,
        None => {
            warnings.push("Kein VIDEO_TS-Verzeichnis – keine DVD-Video".into());
            Vec::new()
        }
    };
    if !has_audio_ts && !video_ts.is_empty() {
        debug!("AUDIO_TS fehlt (für DVD-Video optional)");
    }

    let mut files: Vec<VideoTsFile> = video_ts
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| {
            let (title_set, kind) = classify_name(&e.name);
            VideoTsFile {
                name: e.name.clone(),
                size: e.size,
                lba: e.start_lba(),
                sectors: e.size.div_ceil(SECTOR as u64),
                extents: e.extents.len(),
                contiguous: e.is_contiguous(),
                title_set,
                kind,
                note: None,
            }
        })
        .collect();
    files.sort_by_key(|f| (order_key(f), f.name.clone()));

    // Checks.
    for f in &mut files {
        if f.title_set.is_none() {
            warnings.push(format!("{}: Name passt nicht zum DVD-Video-Schema", f.name));
        }
        if !f.contiguous {
            warnings.push(format!("{}: liegt in {} nicht zusammenhängenden Stücken (DVD-Video verlangt zusammenhängend)", f.name, f.extents));
        }
        if f.size > 0 && f.lba.is_none() {
            warnings.push(format!("{}: keine aufgezeichneten Daten", f.name));
        }
    }
    let sets: std::collections::BTreeSet<u8> = files.iter().filter_map(|f| f.title_set).collect();
    for set in &sets {
        let in_set: Vec<&VideoTsFile> = files.iter().filter(|f| f.title_set == Some(*set)).collect();
        let label = if *set == 0 { "VIDEO_TS".to_string() } else { format!("VTS_{set:02}") };
        for needed in ["IFO", "BUP"] {
            if !in_set.iter().any(|f| f.kind == needed) {
                warnings.push(format!("{label}: {needed} fehlt"));
            }
        }
        let lbas: Vec<(u32, &str)> = in_set.iter().filter_map(|f| f.lba.map(|l| (l, f.name.as_str()))).collect();
        if lbas.windows(2).any(|w| w[0].0 > w[1].0) {
            warnings.push(format!("{label}: Reihenfolge auf der Disc weicht von IFO < VOB < BUP ab: {lbas:?}"));
        }
        for w in in_set.windows(2) {
            if let (Some(a), Some(b)) = (w[0].lba, w[1].lba) {
                let end = a as u64 + w[0].sectors;
                if end != b as u64 {
                    debug!("{label}: Lücke/Überlappung zwischen {} (Ende {end}) und {} (Start {b})", w[0].name, w[1].name);
                }
            }
        }
    }

    // IFO headers.
    let mut title_sets = None;
    let mut regions = None;
    let mut provider = None;
    for f in files.iter_mut().filter(|f| f.kind == "IFO" || f.kind == "BUP") {
        let Some(lba) = f.lba else { continue };
        let mut sector = vec![0u8; SECTOR];
        match cache.read(lba, 1, &mut sector) {
            Ok(()) => {
                let magic = String::from_utf8_lossy(&sector[..12]).to_string();
                let expected = if f.title_set == Some(0) { "DVDVIDEO-VMG" } else { "DVDVIDEO-VTS" };
                let last_rel = u32::from_be_bytes(sector[12..16].try_into().unwrap());
                let version = u16::from_be_bytes([sector[0x20], sector[0x21]]);
                if magic != expected {
                    f.note = Some(format!("Kopf „{magic}“ statt {expected}"));
                    warnings.push(format!("{}: Kopf „{magic}“ statt „{expected}“", f.name));
                } else {
                    f.note = Some(format!("{magic}, Version {}.{}", version >> 4 & 0xF, version & 0xF));
                }
                info!("{}: Kopf „{magic}“, letzter Sektor (relativ) {last_rel}, Version 0x{version:04X}", f.name);
                if f.title_set == Some(0) && f.kind == "IFO" && magic == expected {
                    let category = sector[0x23];
                    let n = u16::from_be_bytes([sector[0x3E], sector[0x3F]]);
                    let r: Vec<u8> = (0..8).filter(|b| category & (1 << b) == 0).map(|b| b + 1).collect();
                    let p = String::from_utf8_lossy(&sector[0x40..0x60]).trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string();
                    info!("VMG: {n} Titelsets, Regionen {r:?}, Anbieter „{p}“");
                    title_sets = Some(n);
                    regions = Some(r);
                    provider = Some(p).filter(|p| !p.is_empty());
                    let vts_found = sets.iter().filter(|&&s| s > 0).count();
                    if vts_found != n as usize {
                        warnings.push(format!("VIDEO_TS.IFO nennt {n} Titelsets, gefunden: {vts_found}"));
                    }
                }
            }
            Err(e) => {
                f.note = Some(format!("nicht lesbar: {e}"));
                warnings.push(format!("{}: {e}", f.name));
            }
        }
    }

    for f in &files {
        info!(
            "  {:<14} {:>12} B  LBA {:>9}  {:>8} Sektoren  {}{}{}",
            f.name,
            f.size,
            f.lba.map(|l| l.to_string()).unwrap_or("-".into()),
            f.sectors,
            f.kind,
            if f.contiguous { "" } else { " [zerstückelt]" },
            f.note.as_deref().map(|n| format!(" – {n}")).unwrap_or_default()
        );
    }
    for w in &warnings {
        warn!("DVD-Prüfung: {w}");
    }
    let stats = cache.stats().clone();
    let duration_ms = started.elapsed().as_millis() as u64;
    info!("=== Auflistung fertig: {} Dateien, {} Warnungen, {duration_ms} ms, Cache {:?} ===", files.len(), warnings.len(), stats);
    let pvd = vol.primary.as_ref();
    Ok(DiscListing {
        source,
        volume_id: pvd.map(|p| p.volume_id.clone()).unwrap_or_default(),
        logical_volume_id: vol.logical.id.clone(),
        application: pvd.map(|p| p.application.clone()).unwrap_or_default(),
        recorded: vol.file_set.recorded.clone(),
        total_sectors,
        partition_start: vol.partition.start,
        partition_sectors: vol.partition.length,
        root: root_names,
        has_video_ts: find_dir("VIDEO_TS").is_some(),
        has_audio_ts,
        files,
        title_sets,
        regions,
        provider,
        warnings,
        duration_ms,
        cache: stats,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadRegion {
    pub name: String,
    pub start: u32,
    pub requested: u64,
    pub read_ok: u64,
    pub scrambled_refused: u64,
    /// Sectors that were delivered but carry CSS scrambling bits (encrypted ISO).
    pub scrambled_bits: u64,
    pub errors: u64,
    pub first_scrambled: Option<u32>,
    pub seconds: f64,
    pub mib_per_s: f64,
    pub stopped: Option<String>,
    /// CSS: sectors decrypted with a title key / scrambled but without key.
    pub descrambled: u64,
    pub no_key: u64,
    /// Plausibility: scrambled sectors whose payload contains MPEG start codes before and after
    /// decryption. Encrypted ≈ 0 %, correctly decrypted ≈ 100 %.
    pub start_codes_before: u64,
    pub start_codes_after: u64,
}

/// The VOB files of a listing as input for CSS key retrieval.
pub fn vob_files(listing: &DiscListing) -> Vec<crate::css::VobFile> {
    listing
        .files
        .iter()
        .filter(|f| f.name.ends_with(".VOB"))
        .filter_map(|f| Some(crate::css::VobFile { name: f.name.clone(), lba: f.lba?, sectors: f.sectors as u32 }))
        .collect()
}

const TEST_CHUNK: u32 = 32;
const MAX_ERRORS: u64 = 5;
/// After this many refused chunks in a row the rest of the region is assumed encrypted.
const MAX_SCRAMBLED_RUN: u32 = 64;

/// With `keys`, scrambled sectors are decrypted and checked for plausibility.
pub fn read_test(src: &mut dyn SectorSource, listing: Option<&DiscListing>, keys: Option<&crate::css::CssKeys>) -> Vec<ReadRegion> {
    info!("=== LESETEST auf {} (CSS-Schlüssel: {}) ===", src.describe(), if keys.is_some() { "ja" } else { "nein" });
    let total = src.sector_count();
    let mut regions = vec![("Anfang der Disc (Dateisystem, IFOs)".to_string(), 0u32, 8192u64)];
    if let Some(vob) = listing.and_then(|l| l.files.iter().filter(|f| f.kind.starts_with("VOB (Titel") && f.lba.is_some()).max_by_key(|f| f.size)) {
        regions.push((format!("Film-Daten ({})", vob.name), vob.lba.unwrap_or(0), vob.sectors.min(32768)));
    }
    let mut out = Vec::new();
    for (name, start, len) in regions {
        let len = if total > 0 { len.min(total.saturating_sub(start as u64)) } else { len };
        out.push(read_region(src, &name, start, len, keys));
    }
    info!("=== LESETEST fertig ===");
    out
}

fn read_region(src: &mut dyn SectorSource, name: &str, start: u32, len: u64, keys: Option<&crate::css::CssKeys>) -> ReadRegion {
    let mut r = ReadRegion {
        name: name.to_string(),
        start,
        requested: len,
        read_ok: 0,
        scrambled_refused: 0,
        scrambled_bits: 0,
        errors: 0,
        first_scrambled: None,
        seconds: 0.0,
        mib_per_s: 0.0,
        stopped: None,
        descrambled: 0,
        no_key: 0,
        start_codes_before: 0,
        start_codes_after: 0,
    };
    let mut css_stats = crate::source::css::CssStats::default();
    let mut logged_sample = false;
    let mut buf = vec![0u8; TEST_CHUNK as usize * SECTOR];
    let started = Instant::now();
    let mut ok_time = 0.0f64;
    let mut scrambled_run = 0;
    let mut pos = 0u64;
    info!("Lesetest „{name}“: ab LBA {start}, {len} Sektoren ({:.1} MiB)", len as f64 * SECTOR as f64 / 1_048_576.0);
    while pos < len {
        let n = (len - pos).min(TEST_CHUNK as u64) as u32;
        let lba = start + pos as u32;
        let t = Instant::now();
        match src.read(lba, n, &mut buf[..n as usize * SECTOR]) {
            Ok(()) => {
                ok_time += t.elapsed().as_secs_f64();
                r.read_ok += n as u64;
                scrambled_run = 0;
                let data = &mut buf[..n as usize * SECTOR];
                let mut scrambled_here = Vec::new();
                for (i, s) in data.as_chunks::<SECTOR>().0.iter().enumerate() {
                    if is_scrambled_sector(s) {
                        r.scrambled_bits += 1;
                        r.first_scrambled.get_or_insert(lba + i as u32);
                        scrambled_here.push(i);
                        if crate::source::css::payload_has_start_code(s) {
                            r.start_codes_before += 1;
                        }
                    }
                }
                if let Some(keys) = keys
                    && !scrambled_here.is_empty()
                {
                    let first = scrambled_here[0];
                    let before = crate::hex::bytes(&data[first * SECTOR + 0x80..first * SECTOR + 0xA0]);
                    crate::source::css::descramble(keys, lba, data, &mut css_stats);
                    let sectors = data.as_chunks::<SECTOR>().0;
                    for &i in &scrambled_here {
                        if crate::source::css::payload_has_start_code(&sectors[i]) {
                            r.start_codes_after += 1;
                        }
                    }
                    if !logged_sample {
                        logged_sample = true;
                        info!(
                            "Lesetest „{name}“: erster verschlüsselter Sektor {} – Nutzdaten ab 0x80 vorher {before}, nachher {}; Kopf {}",
                            lba + first as u32,
                            crate::hex::bytes(&sectors[first][0x80..0xA0]),
                            crate::hex::bytes(&sectors[first][..0x20])
                        );
                    }
                }
            }
            Err(ReadError::Scrambled { lba: at }) => {
                r.scrambled_refused += n as u64;
                r.first_scrambled.get_or_insert(at);
                scrambled_run += 1;
                if scrambled_run >= MAX_SCRAMBLED_RUN {
                    r.stopped = Some(format!("ab LBA {} durchgehend verschlüsselt, Rest übersprungen", lba + n - scrambled_run * TEST_CHUNK));
                    break;
                }
            }
            Err(e @ (ReadError::Disconnected | ReadError::NotReady { .. })) => {
                r.errors += 1;
                r.stopped = Some(e.hint());
                break;
            }
            Err(e) => {
                r.errors += 1;
                warn!("Lesetest „{name}“: {e}");
                if r.errors >= MAX_ERRORS {
                    r.stopped = Some(format!("abgebrochen nach {} Fehlern, zuletzt: {e}", r.errors));
                    break;
                }
            }
        }
        pos += n as u64;
    }
    r.descrambled = css_stats.descrambled;
    r.no_key = css_stats.no_key;
    if r.scrambled_bits > 0 {
        info!(
            "Lesetest „{name}“: CSS {} verschlüsselte Sektoren geliefert, {} entschlüsselt, {} ohne Schlüssel; MPEG-Startcodes in den Nutzdaten: vorher {} ({:.0} %), nachher {} ({:.0} %), Entschlüsseln {:.1} ms",
            r.scrambled_bits,
            r.descrambled,
            r.no_key,
            r.start_codes_before,
            100.0 * r.start_codes_before as f64 / r.scrambled_bits as f64,
            r.start_codes_after,
            if r.descrambled > 0 { 100.0 * r.start_codes_after as f64 / r.descrambled as f64 } else { 0.0 },
            css_stats.decrypt_ms
        );
    }
    r.seconds = started.elapsed().as_secs_f64();
    r.mib_per_s = if ok_time > 0.0 { r.read_ok as f64 * SECTOR as f64 / 1_048_576.0 / ok_time } else { 0.0 };
    info!(
        "Lesetest „{name}“: {} ok, {} verschlüsselt verweigert, {} mit Verschlüsselungs-Bits, {} Fehler, {:.2} MiB/s, {:.1} s{}{}",
        r.read_ok,
        r.scrambled_refused,
        r.scrambled_bits,
        r.errors,
        r.mib_per_s,
        r.seconds,
        r.first_scrambled.map(|l| format!(", erster verschlüsselter Sektor {l}")).unwrap_or_default(),
        r.stopped.as_deref().map(|s| format!(", {s}")).unwrap_or_default()
    );
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::mem::MemSource;
    use crate::udf::writer::{ImageFile, build_image};

    fn dvd_image() -> Vec<u8> {
        let mut vmg = b"DVDVIDEO-VMG".to_vec();
        vmg.resize(0x60, 0);
        vmg[0x23] = 0xFD; // only region 2
        vmg[0x3F] = 1; // one title set
        vmg[0x40..0x48].copy_from_slice(b"SILBERTV");
        build_image(
            "TESTDVD",
            &[
                ImageFile::new("VIDEO_TS/VIDEO_TS.IFO", vmg.clone(), 4096),
                ImageFile::new("VIDEO_TS/VIDEO_TS.BUP", vmg, 4096),
                ImageFile::new("VIDEO_TS/VTS_01_0.IFO", b"DVDVIDEO-VTS".to_vec(), 4096),
                ImageFile::new("VIDEO_TS/VTS_01_1.VOB", vec![0u8; 100 * SECTOR], 0),
                ImageFile::new("VIDEO_TS/VTS_01_0.BUP", b"DVDVIDEO-VTS".to_vec(), 4096),
                ImageFile::new("AUDIO_TS/", Vec::new(), 0),
            ],
            false,
        )
    }

    #[test]
    fn lists_video_ts_with_checks() {
        let mut src = MemSource::new(dvd_image());
        let l = list(&mut src).unwrap();
        assert_eq!(l.logical_volume_id, "TESTDVD");
        assert!(l.has_video_ts && l.has_audio_ts);
        let names: Vec<&str> = l.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["VIDEO_TS.IFO", "VIDEO_TS.BUP", "VTS_01_0.IFO", "VTS_01_1.VOB", "VTS_01_0.BUP"]);
        assert_eq!(l.title_sets, Some(1));
        assert_eq!(l.regions, Some(vec![2]));
        assert_eq!(l.provider.as_deref(), Some("SILBERTV"));
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        assert_eq!(l.files[3].sectors, 100);
    }

    #[test]
    fn read_test_reports_scrambled_area() {
        let img = dvd_image();
        let mut src = MemSource::new(img);
        let l = list(&mut src).unwrap();
        let vob = l.files.iter().find(|f| f.name == "VTS_01_1.VOB").unwrap().lba.unwrap();
        src.scrambled.extend(vob + 40..vob + 100);
        let regions = read_test(&mut src, Some(&l), None);
        assert_eq!(regions.len(), 2);
        let film = &regions[1];
        assert_eq!(film.requested, 100);
        assert_eq!(film.read_ok, 32);
        assert_eq!(film.first_scrambled, Some(vob + 40));
        assert!(film.scrambled_refused > 0);
    }

    #[test]
    fn name_classification() {
        assert_eq!(classify_name("VTS_03_0.VOB"), (Some(3), "VOB (Menü)".into()));
        assert_eq!(classify_name("vts_12_4.vob"), (Some(12), "VOB (Titel 4)".into()));
        assert_eq!(classify_name("VIDEO_TS.BUP"), (Some(0), "BUP".into()));
        assert_eq!(classify_name("README.TXT").0, None);
        assert_eq!(classify_name("VTS_01_1.IFO").0, None);
    }
}

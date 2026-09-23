//! One file-system view over data discs and images for the file explorer: UDF (DVDs, BD-style
//! data discs, our own burns) or ISO 9660/Joliet (nearly every data CD). Listing and export.
//!
//! **Legal line.** The explorer reads what the disc hands out, nothing more: the raw
//! `SectorSource`, never the CSS-descrambling one. A CSS-protected file either comes back
//! refused by the drive (`ReadError::Scrambled`) or – if the drive was authenticated for
//! playback before – as scrambled MPEG sectors. Both stop the export with a clear message;
//! Silberling never writes protected video out as a file.
//!
//! Which file system wins: the volume recognition sequence (sectors 16..) is checked first. With
//! an NSR descriptor UDF is used (a DVD's ISO 9660 bridge is just a compatibility copy); if UDF
//! does not open, or there is none, ISO 9660 with Joliet names if present.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use log::{debug, info, warn};
use serde::Serialize;

use crate::iso9660::IsoVolume;
use crate::source::budget::ErrorBudget;
use crate::source::cache::CachedSource;
use crate::source::{BadSectors, ReadError, SECTOR, SectorSource, is_scrambled_sector};
use crate::udf::descriptors::{AllocType, LongAd};
use crate::udf::{Extent, UdfVolume};

/// Sectors per READ while exporting (the drive layer's own chunk limit).
const EXPORT_CHUNK: u32 = 32;
/// Medium errors in a row, before anything was readable, after which opening gives up.
const UNREADABLE_LIMIT: u32 = 2;
/// Read-ahead cache for directory walks (blocks of 32 sectors).
const LIST_CACHE_BLOCKS: usize = 64;

/// A blank (or an empty, still open disc).
pub const EMPTY_DISC: &str = "Leere Disc – auf dem Rohling ist noch nichts gebrannt.";

pub const CSS_REFUSED: &str = "ist CSS-geschützt – Export gesperrt. Silberling kopiert keine kopiergeschützten Filme; \
abspielen geht über den Player.";

enum Kind {
    Udf(Box<UdfVolume>),
    Iso(IsoVolume),
}

#[derive(Debug, Clone, Serialize)]
pub struct FsInfo {
    /// "UDF 1.x", "UDF 2.x", "ISO 9660 + Joliet", "ISO 9660".
    pub filesystem: String,
    pub volume_id: String,
    /// What else the disc carries (e.g. "ISO-9660-Brücke"), for the header line.
    pub also: Vec<String>,
    pub sectors: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FsEntry {
    pub name: String,
    pub is_dir: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: String,
    /// First sector on the disc (for the log / details), if any.
    pub lba: Option<u32>,
    #[serde(skip)]
    extents: Vec<Extent>,
    /// UDF: file data embedded in the file entry (tiny files).
    #[serde(skip)]
    udf_embedded: Option<LongAd>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ExportProgress {
    pub name: String,
    pub done: u64,
    pub total: u64,
    pub unreadable: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub name: String,
    pub path: String,
    pub bytes: u64,
    pub size: u64,
    /// Sectors that stayed unreadable; written as zeros.
    pub unreadable: BadSectors,
    pub ms: u64,
    pub mean_kbps: u32,
    /// Why the export stopped early (CSS, cancel, disconnect, write error); the file is then
    /// incomplete and the caller deletes it.
    pub stopped: Option<String>,
    /// True if CSS stopped it – the UI says so plainly.
    pub css: bool,
    pub complete: bool,
    pub text: String,
}

/// What sectors 16.. say: ISO 9660 present, UDF NSR present.
fn recognise(src: &mut dyn SectorSource) -> Result<(bool, Option<String>), ReadError> {
    let mut iso = false;
    let mut nsr = None;
    let mut buf = vec![0u8; SECTOR];
    for lba in 16..48u32 {
        match src.read(lba, 1, &mut buf) {
            Ok(()) => {}
            Err(e) if lba == 16 => return Err(e),
            Err(e) => {
                debug!("Dateisystem-Erkennung: Sektor {lba} nicht lesbar ({e}) – Ende");
                break;
            }
        }
        match &buf[1..6] {
            b"CD001" => {
                iso = true;
                if buf[0] == 255 && nsr.is_none() {
                    // After the ISO terminator a UDF sequence may still follow (bridge discs).
                    continue;
                }
            }
            b"NSR02" | b"NSR03" => nsr = Some(String::from_utf8_lossy(&buf[1..6]).to_string()),
            b"BEA01" | b"TEA01" | b"BOOT2" | b"CDW02" => {}
            _ => {
                debug!("Dateisystem-Erkennung: Sektor {lba} ohne Kennung – Ende der Folge");
                break;
            }
        }
    }
    info!("Dateisystem-Erkennung: ISO 9660 {}, UDF {}", if iso { "ja" } else { "nein" }, nsr.as_deref().unwrap_or("nein"));
    Ok((iso, nsr))
}

fn norm(path: &str) -> Vec<&str> {
    path.split('/').filter(|p| !p.is_empty() && *p != ".").collect()
}

pub struct DiscFs {
    kind: Kind,
    pub info: FsInfo,
}

impl DiscFs {
    pub fn open(src: &mut dyn SectorSource) -> Result<DiscFs, String> {
        let started = Instant::now();
        let sectors = src.sector_count();
        info!("=== Datei-Explorer: öffne {} ({sectors} Sektoren) ===", src.describe());
        if sectors <= 16 {
            // A blank reports a capacity of 0–1 sectors; there is no file system to look for.
            info!("Explorer: nur {sectors} Sektor(en) – leere Disc");
            return Err(EMPTY_DISC.into());
        }
        let mut budget = ErrorBudget::new(src, UNREADABLE_LIMIT);
        let mut cache = CachedSource::new(&mut budget, LIST_CACHE_BLOCKS);
        let (iso, nsr) = match recognise(&mut cache) {
            Ok(r) => r,
            Err(ReadError::Disconnected) => return Err(ReadError::Disconnected.hint()),
            Err(e) => {
                warn!("Explorer: Sektor 16 nicht lesbar: {e}");
                return Err(format!(
                    "Keine lesbare Datendisc: {}. Audio-CDs haben kein Dateisystem; ein Rohling nach einer Simulation zeigt eine Scheinspur (Laufwerk kurz vom Strom trennen).",
                    e.hint()
                ));
            }
        };
        let mut udf_error = None;
        if nsr.is_some() {
            match UdfVolume::open(&mut cache) {
                Ok(v) => {
                    let mut also = Vec::new();
                    if iso {
                        also.push("ISO-9660-Brücke".into());
                    }
                    let info = FsInfo {
                        filesystem: match nsr.as_deref() {
                            Some("NSR03") => "UDF 2.x".into(),
                            _ => "UDF 1.x".into(),
                        },
                        volume_id: if v.logical.id.is_empty() { v.primary.as_ref().map(|p| p.volume_id.clone()).unwrap_or_default() } else { v.logical.id.clone() },
                        also,
                        sectors,
                    };
                    info!("Explorer: UDF „{}“ geöffnet in {} ms", info.volume_id, started.elapsed().as_millis());
                    return Ok(DiscFs { kind: Kind::Udf(Box::new(v)), info });
                }
                Err(e) => {
                    warn!("Explorer: UDF erkannt, aber nicht zu öffnen ({e}) – versuche ISO 9660");
                    udf_error = Some(e.to_string());
                }
            }
        }
        if iso {
            match IsoVolume::open(&mut cache) {
                Ok(v) => {
                    let mut also = Vec::new();
                    if let Some(e) = &udf_error {
                        also.push(format!("UDF defekt: {e}"));
                    }
                    let info = FsInfo {
                        filesystem: match v.joliet {
                            Some(_) => "ISO 9660 + Joliet".into(),
                            None => "ISO 9660".into(),
                        },
                        volume_id: v.volume_id.clone(),
                        also,
                        sectors,
                    };
                    info!("Explorer: {} „{}“ geöffnet in {} ms", info.filesystem, info.volume_id, started.elapsed().as_millis());
                    return Ok(DiscFs { kind: Kind::Iso(v), info });
                }
                Err(e) => return Err(format!("ISO 9660 nicht lesbar: {e}")),
            }
        }
        Err(match udf_error {
            Some(e) => format!("UDF nicht lesbar: {e}"),
            None => "Weder UDF noch ISO 9660 gefunden – keine Datendisc.".into(),
        })
    }

    /// Entries of the directory at `path` ("" or "/" = root): folders first, then by name.
    pub fn list(&self, src: &mut dyn SectorSource, path: &str) -> Result<Vec<FsEntry>, String> {
        let started = Instant::now();
        let mut cache = CachedSource::new(src, LIST_CACHE_BLOCKS);
        let mut entries = self.read_dir(&mut cache, path)?;
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let (dirs, files) = entries.iter().fold((0, 0), |(d, f), e| if e.is_dir { (d + 1, f) } else { (d, f + 1) });
        info!(
            "Explorer: „/{}“ – {dirs} Ordner, {files} Dateien, {} B zusammen, {} ms",
            norm(path).join("/"),
            entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum::<u64>(),
            started.elapsed().as_millis()
        );
        Ok(entries)
    }

    fn read_dir(&self, src: &mut dyn SectorSource, path: &str) -> Result<Vec<FsEntry>, String> {
        let parts = norm(path);
        match &self.kind {
            Kind::Udf(v) => {
                let icb = if parts.is_empty() {
                    v.root()
                } else {
                    let e = v.lookup(src, &parts.join("/")).map_err(|e| e.to_string())?;
                    if !e.is_dir {
                        return Err(format!("„{}“ ist kein Ordner", parts.join("/")));
                    }
                    e.icb
                };
                let list = v.read_dir(src, &icb).map_err(|e| e.to_string())?;
                Ok(list
                    .into_iter()
                    .map(|e| FsEntry {
                        lba: e.start_lba(),
                        udf_embedded: (e.alloc == AllocType::Embedded).then_some(e.icb),
                        name: e.name,
                        is_dir: e.is_dir,
                        hidden: e.hidden,
                        size: e.size,
                        modified: e.modified,
                        extents: e.extents,
                    })
                    .collect())
            }
            Kind::Iso(v) => {
                let dir = v.dir_at(src, &parts.join("/")).map_err(|e| e.to_string())?;
                let list = v.read_dir(src, dir).map_err(|e| e.to_string())?;
                Ok(list
                    .into_iter()
                    .map(|e| FsEntry {
                        lba: e.extents.first().map(|x| x.lba),
                        name: e.name,
                        is_dir: e.is_dir,
                        hidden: e.hidden,
                        size: e.size,
                        modified: e.modified,
                        extents: e.extents,
                        udf_embedded: None,
                    })
                    .collect())
            }
        }
    }

    /// The file at `path`.
    pub fn entry(&self, src: &mut dyn SectorSource, path: &str) -> Result<FsEntry, String> {
        let parts = norm(path);
        let Some((name, parent)) = parts.split_last() else {
            return Err("Die Wurzel ist keine Datei".into());
        };
        let mut cache = CachedSource::new(src, LIST_CACHE_BLOCKS);
        self.read_dir(&mut cache, &parent.join("/"))?
            .into_iter()
            .find(|e| e.name == *name)
            .ok_or_else(|| format!("„{}“ gibt es nicht (mehr) auf der Disc", parts.join("/")))
    }

    /// Copies the file at `path` into `out`. Unreadable sectors (scratches) become zeros and are
    /// reported; CSS, a cancel, a lost drive or a write error stop the export (`stopped`).
    pub fn export(
        &self,
        src: &mut dyn SectorSource,
        path: &str,
        out: &mut dyn Write,
        progress: &mut dyn FnMut(&ExportProgress),
        cancel: &AtomicBool,
    ) -> Result<ExportReport, String> {
        let e = self.entry(src, path)?;
        if e.is_dir {
            return Err(format!("„{}“ ist ein Ordner – einzeln exportiert werden nur Dateien", e.name));
        }
        let started = Instant::now();
        info!("Export „{path}“: {} B, {} Extent(s) ab LBA {:?} von {}", e.size, e.extents.len(), e.lba, src.describe());
        let mut p = ExportProgress { name: e.name.clone(), done: 0, total: e.size, unreadable: 0 };
        let mut bad = BadSectors::default();
        let mut stopped: Option<String> = None;
        let mut css = false;

        let mut written = 0u64;
        if let (Some(icb), Kind::Udf(v)) = (&e.udf_embedded, &self.kind) {
            // A tiny file living inside its file entry.
            let fe = v.file_entry(src, icb).map_err(|e| e.to_string())?;
            let data = v.read_data(src, &fe, 64 * 1024).map_err(|e| e.to_string())?;
            match out.write_all(&data) {
                Ok(()) => written = data.len() as u64,
                Err(err) => stopped = Some(format!("Schreiben fehlgeschlagen: {err}")),
            }
        } else {
            let mut buf = vec![0u8; EXPORT_CHUNK as usize * SECTOR];
            'extents: for ext in &e.extents {
                let mut ext_left = (ext.length as u64).min(e.size - written);
                let mut lba = ext.lba;
                while ext_left > 0 {
                    if cancel.load(Ordering::Relaxed) {
                        stopped = Some("abgebrochen".into());
                        break 'extents;
                    }
                    let sectors = (ext_left.div_ceil(SECTOR as u64) as u32).min(EXPORT_CHUNK);
                    let bytes = (sectors as u64 * SECTOR as u64).min(ext_left) as usize;
                    let chunk = &mut buf[..sectors as usize * SECTOR];
                    if !ext.recorded {
                        chunk.fill(0);
                    } else if let Err(err) = read_chunk(src, lba, sectors, chunk, &mut bad) {
                        css = matches!(err, ReadError::Scrambled { .. });
                        stopped = Some(if css { format!("„{}“ {CSS_REFUSED}", e.name) } else { err.hint() });
                        break 'extents;
                    }
                    if ext.recorded && let Some(i) = chunk.as_chunks::<SECTOR>().0.iter().position(|s| is_scrambled_sector(s)) {
                        warn!("Export „{path}“: Sektor {} ist verschlüsseltes MPEG (PES-Scrambling-Bits) – Stopp", lba + i as u32);
                        css = true;
                        stopped = Some(format!("„{}“ {CSS_REFUSED}", e.name));
                        break 'extents;
                    }
                    if let Err(err) = out.write_all(&chunk[..bytes]) {
                        stopped = Some(format!("Schreiben fehlgeschlagen: {err}"));
                        break 'extents;
                    }
                    written += bytes as u64;
                    ext_left -= bytes as u64;
                    lba += sectors;
                    p.done = written;
                    p.unreadable = bad.total;
                    progress(&p);
                }
            }
        }
        if stopped.is_none()
            && let Err(err) = out.flush()
        {
            stopped = Some(format!("Schreiben fehlgeschlagen: {err}"));
        }
        let ms = started.elapsed().as_millis() as u64;
        let mean_kbps = (written * 1000 / 1024).checked_div(ms).unwrap_or(0) as u32;
        let complete = stopped.is_none() && written == e.size;
        let text = match &stopped {
            Some(why) => format!("„{}“ nicht exportiert: {why}", e.name),
            None if !bad.is_empty() => format!(
                "„{}“ gespeichert, aber {} unlesbar – dort stehen Nullen ({}).",
                e.name,
                if bad.total == 1 { "1 Sektor".to_string() } else { format!("{} Sektoren", bad.total) },
                bad.describe()
            ),
            None => format!("„{}“ gespeichert ({} B).", e.name, written),
        };
        let level = if complete && bad.is_empty() { log::Level::Info } else { log::Level::Warn };
        log::log!(
            level,
            "Export-Bilanz „{path}“: {written} von {} B, {ms} ms, {mean_kbps} kB/s, unlesbar {}, {}",
            e.size,
            bad.describe(),
            stopped.as_deref().unwrap_or("vollständig")
        );
        Ok(ExportReport { name: e.name, path: path.to_string(), bytes: written, size: e.size, unreadable: bad, ms, mean_kbps, stopped, css, complete, text })
    }
}

/// One chunk: a plain read; on a recoverable error sector by sector with the recovery ladder,
/// what stays unreadable becomes zeros. Errors that cannot get better come back as `Err`.
fn read_chunk(src: &mut dyn SectorSource, lba: u32, sectors: u32, buf: &mut [u8], bad: &mut BadSectors) -> Result<(), ReadError> {
    match src.read(lba, sectors, buf) {
        Ok(()) => return Ok(()),
        Err(e) if !e.is_recoverable() => return Err(e),
        Err(e) => warn!("Export: Block {lba}+{sectors} nicht lesbar ({e}) – einzeln mit Wiederholung"),
    }
    for (i, sector) in buf.as_chunks_mut::<SECTOR>().0.iter_mut().enumerate() {
        let s = lba + i as u32;
        match src.read_recovering(s, sector) {
            Ok(()) => {}
            Err(e) if !e.is_recoverable() => return Err(e),
            Err(e) => {
                warn!("Export: Sektor {s} bleibt unlesbar ({e}) – Nullen");
                sector.fill(0);
                bad.add(s);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;

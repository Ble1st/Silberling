//! A finished image file – what the user brings in via the Storage Access Framework – as an
//! [`ImageSource`]. Positioned reads on an fd that Kotlin detached and handed over.
//!
//! Before anything is burned, [`FileImage::probe`] looks for a file system: ISO 9660 (primary
//! volume descriptor "CD001" at sector 16) and/or UDF (volume recognition sequence with
//! "BEA01"/"NSR02"/"NSR03" from sector 16 on). A file with neither is almost certainly not a disc
//! image, and the burn plan refuses to put it onto a blank for real.

use std::fs::File;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::time::Instant;

use log::{info, trace, warn};
use serde::Serialize;

use super::{ImageError, ImageSource, SECTOR};

pub struct FileImage {
    file: File,
    label: String,
    len: u64,
}

/// What [`FileImage::probe`] found.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ImageProbe {
    pub label: String,
    pub bytes: u64,
    pub sectors: u32,
    pub iso9660: bool,
    pub udf: bool,
    /// Volume identifier from the ISO 9660 primary volume descriptor.
    pub volume_id: Option<String>,
    /// German, for the UI: "ISO 9660 + UDF", or why the file does not look like a disc image.
    pub filesystem: String,
}

impl ImageProbe {
    pub fn recognised(&self) -> bool {
        self.iso9660 || self.udf
    }
}

impl FileImage {
    pub fn open(path: &Path) -> std::io::Result<FileImage> {
        FileImage::from_file(File::open(path)?, &path.display().to_string())
    }

    /// Takes ownership of `fd` (closed on drop).
    ///
    /// # Safety
    /// `fd` must be an open file descriptor that nobody else closes.
    pub unsafe fn from_owned_fd(fd: i32, label: &str) -> std::io::Result<FileImage> {
        FileImage::from_file(unsafe { File::from_raw_fd(fd) }, label)
    }

    fn from_file(file: File, label: &str) -> std::io::Result<FileImage> {
        let len = file.metadata()?.len();
        info!("Brennquelle „{label}“: {len} Bytes = {} Sektoren", len.div_ceil(SECTOR as u64));
        if !len.is_multiple_of(SECTOR as u64) {
            warn!("Brennquelle „{label}“: {len} Bytes sind kein Vielfaches von {SECTOR} – der letzte Sektor wird mit Nullen aufgefüllt");
        }
        Ok(FileImage { file, label: label.to_string(), len })
    }

    fn read_sector(&self, lba: u32) -> Option<[u8; SECTOR]> {
        let mut s = [0u8; SECTOR];
        self.file.read_exact_at(&mut s, lba as u64 * SECTOR as u64).ok()?;
        Some(s)
    }

    pub fn probe(&self) -> ImageProbe {
        let pvd = self.read_sector(16).filter(|s| s[0] == 1 && &s[1..6] == b"CD001");
        let volume_id = pvd.map(|s| String::from_utf8_lossy(&s[40..72]).trim_matches([' ', '\0']).to_string()).filter(|v| !v.is_empty());
        // The UDF volume recognition sequence sits in the sectors after the ISO descriptors;
        // look through a handful.
        let udf = (16..32).filter_map(|lba| self.read_sector(lba)).any(|s| matches!(&s[1..6], b"NSR02" | b"NSR03"));
        let bea = (16..32).filter_map(|lba| self.read_sector(lba)).any(|s| &s[1..6] == b"BEA01");
        let iso9660 = pvd.is_some();
        let udf = udf && bea;
        let filesystem = match (iso9660, udf) {
            (true, true) => "ISO 9660 + UDF".to_string(),
            (true, false) => "ISO 9660".to_string(),
            (false, true) => "UDF".to_string(),
            (false, false) if self.len < 17 * SECTOR as u64 => "zu klein für ein Disc-Image".to_string(),
            (false, false) => "kein ISO 9660 und kein UDF erkannt – vermutlich kein Disc-Image".to_string(),
        };
        let p = ImageProbe { label: self.label.clone(), bytes: self.len, sectors: self.sector_count(), iso9660, udf, volume_id, filesystem };
        info!("Brennquelle „{}“ geprüft: {}, Volume „{}“, {} Sektoren", p.label, p.filesystem, p.volume_id.as_deref().unwrap_or("–"), p.sectors);
        p
    }
}

impl ImageSource for FileImage {
    fn sector_count(&self) -> u32 {
        self.len.div_ceil(SECTOR as u64).min(u32::MAX as u64) as u32
    }

    fn read_image(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ImageError> {
        let total = self.sector_count();
        if lba.checked_add(count).is_none_or(|end| end > total) || buf.len() != count as usize * SECTOR {
            return Err(ImageError::OutOfRange { lba, count, total });
        }
        let started = Instant::now();
        let offset = lba as u64 * SECTOR as u64;
        // The last sector of a file that is not a whole number of sectors is filled with zeros.
        let available = (self.len - offset).min(buf.len() as u64) as usize;
        self.file.read_exact_at(&mut buf[..available], offset).map_err(|e| {
            warn!("Brennquelle: Lesen {lba}+{count} fehlgeschlagen: {e}");
            ImageError::Io { lba, detail: e.to_string() }
        })?;
        buf[available..].fill(0);
        trace!("Brennquelle: {lba}+{count} gelesen in {:.3} ms", started.elapsed().as_secs_f64() * 1000.0);
        Ok(())
    }

    fn describe(&self) -> String {
        format!("ISO-Datei „{}“, {} Sektoren ({:.1} MiB)", self.label, self.sector_count(), self.len as f64 / 1048576.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::PatternImage;
    use std::io::Write;

    fn temp_file(name: &str, content: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("silberling-{}-{name}", std::process::id()));
        std::fs::File::create(&path).unwrap().write_all(content).unwrap();
        path
    }

    fn image_with(descriptors: &[(u32, &[u8])], sectors: usize) -> Vec<u8> {
        let mut d = vec![0u8; sectors * SECTOR];
        for &(lba, id) in descriptors {
            let at = lba as usize * SECTOR;
            d[at] = if id == b"CD001" { 1 } else { 0 };
            d[at + 1..at + 6].copy_from_slice(id);
        }
        d
    }

    #[test]
    fn recognises_iso9660_and_udf_bridge_images() {
        let mut d = image_with(&[(16, b"CD001"), (17, b"BEA01"), (18, b"NSR02")], 40);
        d[16 * SECTOR + 40..16 * SECTOR + 49].copy_from_slice(b"MEIN_FILM");
        let path = temp_file("bridge.iso", &d);
        let p = FileImage::open(&path).unwrap().probe();
        assert!(p.iso9660 && p.udf && p.recognised());
        assert_eq!(p.filesystem, "ISO 9660 + UDF");
        assert_eq!(p.volume_id.as_deref(), Some("MEIN_FILM"));
        assert_eq!(p.sectors, 40);
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn a_random_file_is_not_a_disc_image() {
        let path = temp_file("urlaub.jpg", &vec![0x42u8; 40 * SECTOR]);
        let p = FileImage::open(&path).unwrap().probe();
        assert!(!p.recognised());
        assert!(p.filesystem.contains("kein ISO 9660"));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn the_independent_mkudffs_image_is_recognised_as_udf() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mkudffs-empty-udf102.udf");
        let p = FileImage::open(&path).unwrap().probe();
        assert!(p.udf, "{p:?}");
        assert!(p.recognised());
    }

    #[test]
    fn reads_whole_sectors_and_pads_a_partial_last_one() {
        let mut content = Vec::new();
        for lba in 0..3 {
            content.extend_from_slice(&PatternImage::sector(lba));
        }
        content.extend_from_slice(&[0xEE; 100]);
        let path = temp_file("odd.iso", &content);
        let mut img = FileImage::open(&path).unwrap();
        assert_eq!(img.sector_count(), 4);
        let mut buf = vec![0xFFu8; 2 * SECTOR];
        img.read_image(2, 2, &mut buf).unwrap();
        assert_eq!(buf[..SECTOR], PatternImage::sector(2));
        assert_eq!(buf[SECTOR..SECTOR + 100], [0xEE; 100]);
        assert!(buf[SECTOR + 100..].iter().all(|&b| b == 0), "rest of the last sector is zero");
        assert!(matches!(img.read_image(3, 2, &mut buf), Err(ImageError::OutOfRange { .. })));
        std::fs::remove_file(path).ok();
    }
}

//! A folder as a burnable image (Phase 8.2): the UDF metadata comes from the layout
//! ([`crate::udf::build`]), the file data is read from the source files while the burner asks
//! for it – nothing is staged. Files are opened one at a time through a [`FileOpener`]
//! (on Android a JNI callback that opens the SAF document and hands over its fd).
//!
//! A file that has become **shorter** since the scan stops the burn with its name (the disc
//! would otherwise carry zeros where the directory promises data). A longer one is cut to the
//! scanned size and logged.

use std::fs::File;
use std::os::unix::fs::FileExt;

use log::{debug, info, warn};

use super::{ImageError, ImageSource, SECTOR};
use crate::udf::build::UdfLayout;

pub trait FileOpener: Send {
    /// Opens the file with the entry index the layout was planned from.
    fn open(&mut self, entry: usize) -> std::io::Result<File>;
}

pub struct FolderImage<O: FileOpener> {
    layout: UdfLayout,
    opener: O,
    /// Relative paths by entry index, for messages.
    names: Vec<String>,
    current: Option<(usize, File)>,
    opened: usize,
}

impl<O: FileOpener> FolderImage<O> {
    pub fn new(layout: UdfLayout, opener: O, names: Vec<String>) -> Self {
        info!("Ordner-Image „{}“: {} Sektoren, {} Dateien, Verwaltung {} Sektoren", layout.volume_id, layout.total_sectors, layout.files.len(), layout.front_sectors());
        FolderImage { layout, opener, names, current: None, opened: 0 }
    }

    pub fn layout(&self) -> &UdfLayout {
        &self.layout
    }

    fn name(&self, entry: usize) -> &str {
        self.names.get(entry).map(String::as_str).unwrap_or("?")
    }

    fn file(&mut self, entry: usize, lba: u32) -> Result<&File, ImageError> {
        if self.current.as_ref().is_none_or(|(e, _)| *e != entry) {
            self.current = None;
            let f = self.opener.open(entry).map_err(|e| ImageError::Io { lba, detail: format!("„{}“ nicht zu öffnen: {e}", self.name(entry)) })?;
            self.opened += 1;
            debug!("Ordner-Image: Datei {} „{}“ geöffnet (ab Sektor {lba})", self.opened, self.name(entry));
            self.current = Some((entry, f));
        }
        Ok(&self.current.as_ref().expect("gerade geöffnet").1)
    }
}

impl<O: FileOpener> ImageSource for FolderImage<O> {
    fn sector_count(&self) -> u32 {
        self.layout.total_sectors
    }

    fn describe(&self) -> String {
        format!("Ordner „{}“ ({} Dateien, {} Sektoren, UDF 1.02)", self.layout.volume_id, self.layout.files.len(), self.layout.total_sectors)
    }

    fn read_image(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ImageError> {
        let total = self.layout.total_sectors;
        if lba.checked_add(count).is_none_or(|end| end > total) || buf.len() != count as usize * SECTOR {
            return Err(ImageError::OutOfRange { lba, count, total });
        }
        let front = self.layout.front_sectors();
        let mut cur = lba;
        let end = lba + count;
        while cur < end {
            let out = &mut buf[(cur - lba) as usize * SECTOR..];
            if cur < front {
                let n = (front - cur).min(end - cur);
                let src = &self.layout.front[cur as usize * SECTOR..(cur + n) as usize * SECTOR];
                out[..src.len()].copy_from_slice(src);
                cur += n;
                continue;
            }
            if cur == total - 1 {
                out[..SECTOR].copy_from_slice(&self.layout.tail_anchor);
                cur += 1;
                continue;
            }
            // The file whose data covers `cur`, or the gap before the next one.
            let idx = self.layout.files.partition_point(|p| p.lba + p.sectors() <= cur);
            let next = self.layout.files.get(idx).map(|p| (p.entry, p.lba, p.size, p.sectors()));
            match next {
                Some((entry, start, size, sectors)) if cur >= start => {
                    let n = (start + sectors - cur).min(end - cur);
                    let dst = &mut out[..n as usize * SECTOR];
                    let offset = (cur - start) as u64 * SECTOR as u64;
                    let want = (size - offset).min(dst.len() as u64) as usize;
                    let name = self.name(entry).to_string();
                    let file = self.file(entry, cur)?;
                    let mut got = 0;
                    while got < want {
                        match file.read_at(&mut dst[got..want], offset + got as u64) {
                            Ok(0) => {
                                return Err(ImageError::Io {
                                    lba: cur,
                                    detail: format!("„{name}“ ist kürzer geworden: {} statt {size} B – Datei seit der Auswahl verändert?", offset + got as u64),
                                });
                            }
                            Ok(k) => got += k,
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                            Err(e) => return Err(ImageError::Io { lba: cur, detail: format!("„{name}“: {e}") }),
                        }
                    }
                    dst[want..].fill(0);
                    if offset + want as u64 == size {
                        // Last chunk of this file: a file that grew would show here.
                        let mut probe = [0u8; 1];
                        if matches!(file.read_at(&mut probe, size), Ok(1)) {
                            warn!("Ordner-Image: „{name}“ ist seit der Auswahl gewachsen – gebrannt werden die ersten {size} B");
                        }
                        debug!("Ordner-Image: „{name}“ vollständig gelesen ({size} B)");
                        self.current = None;
                    }
                    cur += n;
                }
                other => {
                    let stop = other.map(|(_, start, _, _)| start).unwrap_or(total - 1).min(end);
                    out[..(stop - cur) as usize * SECTOR].fill(0);
                    cur = stop;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::udf::build::{TreeEntry, plan, render};
    use std::io::Write;

    struct TempFiles {
        dir: std::path::PathBuf,
    }

    impl FileOpener for TempFiles {
        fn open(&mut self, entry: usize) -> std::io::Result<File> {
            File::open(self.dir.join(entry.to_string()))
        }
    }

    fn setup(name: &str, sizes: &[u64]) -> (std::path::PathBuf, Vec<TreeEntry>, Vec<Vec<u8>>) {
        let dir = std::env::temp_dir().join(format!("silberling-folder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut entries = Vec::new();
        let mut data = Vec::new();
        for (i, &size) in sizes.iter().enumerate() {
            let d: Vec<u8> = (0..size).map(|b| (b * 13 + i as u64) as u8).collect();
            File::create(dir.join(i.to_string())).unwrap().write_all(&d).unwrap();
            entries.push(TreeEntry { path: format!("ordner{}/datei{i}.bin", i % 2), is_dir: false, size, mtime_ms: 0 });
            data.push(d);
        }
        (dir, entries, data)
    }

    #[test]
    fn streams_exactly_what_the_in_memory_render_holds() {
        let (dir, entries, data) = setup("same", &[5000, 0, 2048, 70_001, 1]);
        let layout = plan("T", &entries, 0).unwrap();
        let expected = render(&layout, &|i| data[i].clone());
        let names = entries.iter().map(|e| e.path.clone()).collect();
        let mut img = FolderImage::new(layout, TempFiles { dir: dir.clone() }, names);
        // Odd chunk sizes, so runs cross the metadata/file/gap boundaries.
        let mut got = Vec::new();
        let mut lba = 0;
        for step in [1u32, 7, 32, 3, 300].iter().cycle() {
            let n = (*step).min(img.sector_count() - lba);
            let mut buf = vec![0xEEu8; n as usize * SECTOR];
            img.read_image(lba, n, &mut buf).unwrap();
            got.extend_from_slice(&buf);
            lba += n;
            if lba == img.sector_count() {
                break;
            }
        }
        assert!(got == expected, "gestreamtes Image weicht ab");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_shrank_stops_with_its_name() {
        let (dir, entries, _) = setup("shrink", &[10_000]);
        let layout = plan("T", &entries, 0).unwrap();
        let start = layout.files[0].lba;
        File::create(dir.join("0")).unwrap().write_all(&[1; 100]).unwrap();
        let mut img = FolderImage::new(layout, TempFiles { dir: dir.clone() }, vec!["ordner0/datei0.bin".into()]);
        let mut buf = vec![0u8; 5 * SECTOR];
        let e = img.read_image(start, 5, &mut buf).unwrap_err();
        assert!(e.to_string().contains("ordner0/datei0.bin") && e.to_string().contains("kürzer"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_file_stops_with_its_name() {
        let (dir, entries, _) = setup("missing", &[3000]);
        let layout = plan("T", &entries, 0).unwrap();
        let start = layout.files[0].lba;
        std::fs::remove_file(dir.join("0")).unwrap();
        let mut img = FolderImage::new(layout, TempFiles { dir: dir.clone() }, vec!["ordner0/datei0.bin".into()]);
        let mut buf = vec![0u8; SECTOR];
        assert!(img.read_image(start, 1, &mut buf).unwrap_err().to_string().contains("nicht zu öffnen"));
        let _ = std::fs::remove_dir_all(dir);
    }
}

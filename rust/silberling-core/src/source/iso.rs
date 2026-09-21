//! [SectorSource] over an image file: a path (host tests) or an fd handed over from Kotlin
//! (`ParcelFileDescriptor.detachFd()` of a SAF document). Uses positioned reads, no seeking.

use std::fs::File;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::time::Instant;

use log::{debug, info, trace, warn};

use super::{ReadError, SECTOR, SectorSource};

pub struct IsoFileSource {
    file: File,
    label: String,
    len: u64,
}

impl IsoFileSource {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        Self::from_file(File::open(path)?, &path.display().to_string())
    }

    /// Takes ownership of `fd` (closed on drop).
    ///
    /// # Safety
    /// `fd` must be an open file descriptor that nobody else closes.
    pub unsafe fn from_owned_fd(fd: i32, label: &str) -> std::io::Result<Self> {
        Self::from_file(unsafe { File::from_raw_fd(fd) }, label)
    }

    fn from_file(file: File, label: &str) -> std::io::Result<Self> {
        let meta = file.metadata()?;
        let len = meta.len();
        info!("ISO-Quelle „{label}“: {len} Bytes = {} Sektoren, Typ {:?}", len / SECTOR as u64, meta.file_type());
        if len % SECTOR as u64 != 0 {
            warn!("ISO-Größe {len} ist kein Vielfaches von {SECTOR} – letzter Teilsektor wird ignoriert");
        }
        if len == 0 {
            warn!("ISO-Quelle „{label}“ meldet Größe 0 (Pipe/Stream?) – Lesen am Stück kann trotzdem gehen");
        }
        Ok(IsoFileSource { file, label: label.to_string(), len })
    }
}

impl SectorSource for IsoFileSource {
    fn describe(&self) -> String {
        format!("ISO-Datei „{}“ ({} Sektoren)", self.label, self.len / SECTOR as u64)
    }

    fn sector_count(&mut self) -> u64 {
        self.len / SECTOR as u64
    }

    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
        let total = self.sector_count();
        if total > 0 && lba as u64 + count as u64 > total {
            debug!("ISO: Lesen {lba}+{count} hinter dem Ende ({total})");
            return Err(ReadError::OutOfRange { lba, count, total });
        }
        let started = Instant::now();
        let want = count as usize * SECTOR;
        match self.file.read_exact_at(&mut buf[..want], lba as u64 * SECTOR as u64) {
            Ok(()) => {
                trace!("ISO: {lba}+{count} gelesen in {:.3} ms", started.elapsed().as_secs_f64() * 1000.0);
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Err(ReadError::OutOfRange { lba, count, total }),
            Err(e) => {
                warn!("ISO: Lesen {lba}+{count} fehlgeschlagen: {e}");
                Err(ReadError::Io { detail: e.to_string() })
            }
        }
    }
}

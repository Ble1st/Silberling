//! What gets burned: an image that hands out 2048-byte sectors on demand, so a 4.7 GB ISO is
//! streamed onto the disc instead of being staged anywhere (`KONZEPT-BRENNEN.md` §4.2).
//!
//! **Scope lock:** [`ImageSource`] is deliberately *not* implemented for
//! [`crate::drive::Drive`], nor for anything that reads a disc ([`crate::source::SectorSource`]).
//! Burning takes what the user brings in – a file, later a folder – never the disc in the drive
//! (`KONZEPT-BRENNEN.md` §1). Anyone adding such an impl is adding a copier; don't.

pub mod file;
pub mod folder;

use std::fmt;

/// 2048 bytes: the only sector size we write (Mode 1 / DVD user data).
pub const SECTOR: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageError {
    /// The request reaches past the end of the image – a bug in the caller.
    OutOfRange { lba: u32, count: u32, total: u32 },
    /// Reading the backing file failed.
    Io { lba: u32, detail: String },
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageError::OutOfRange { lba, count, total } => write!(f, "Sektoren {lba}+{count} liegen außerhalb des Images ({total} Sektoren)"),
            ImageError::Io { lba, detail } => write!(f, "Image bei Sektor {lba} nicht lesbar: {detail}"),
        }
    }
}

/// Sectors of the image to be burned, on demand. `Send`, because the burner reads it on its own
/// read-ahead thread while the main thread keeps the drive busy.
pub trait ImageSource: Send {
    fn sector_count(&self) -> u32;
    /// Fills `buf` (exactly `count * 2048` bytes) with sectors `lba..lba + count`.
    fn read_image(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ImageError>;
    /// For the log and the UI.
    fn describe(&self) -> String;
}

/// A deterministic test image: every sector starts with its own LBA (big endian) and the rest is a
/// pattern derived from it, so a sector that lands in the wrong place is recognisable and the
/// result can be checked without keeping a copy. For host tests and the on-device simulation burn.
pub struct PatternImage {
    sectors: u32,
    /// Makes `read_image` fail from this sector on – for testing the error path.
    fail_at: Option<u32>,
}

impl PatternImage {
    pub fn new(sectors: u32) -> PatternImage {
        PatternImage { sectors, fail_at: None }
    }

    pub fn failing_at(sectors: u32, lba: u32) -> PatternImage {
        PatternImage { sectors, fail_at: Some(lba) }
    }

    /// The content of sector `lba`.
    pub fn sector(lba: u32) -> [u8; SECTOR] {
        let mut s = [0u8; SECTOR];
        s[..4].copy_from_slice(&lba.to_be_bytes());
        for (i, b) in s.iter_mut().enumerate().skip(4) {
            *b = (lba.wrapping_mul(31).wrapping_add(i as u32) & 0xFF) as u8;
        }
        s
    }
}

impl ImageSource for PatternImage {
    fn sector_count(&self) -> u32 {
        self.sectors
    }

    fn read_image(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ImageError> {
        if lba.checked_add(count).is_none_or(|end| end > self.sectors) || buf.len() != count as usize * SECTOR {
            return Err(ImageError::OutOfRange { lba, count, total: self.sectors });
        }
        if let Some(fail) = self.fail_at
            && (lba..lba + count).contains(&fail)
        {
            return Err(ImageError::Io { lba: fail, detail: "simulierter Lesefehler".into() });
        }
        for (i, chunk) in buf.as_chunks_mut::<SECTOR>().0.iter_mut().enumerate() {
            *chunk = PatternImage::sector(lba + i as u32);
        }
        Ok(())
    }

    fn describe(&self) -> String {
        format!("Testmuster, {} Sektoren ({:.1} MiB)", self.sectors, self.sectors as f64 * SECTOR as f64 / 1048576.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_sectors_carry_their_lba_and_differ() {
        let mut img = PatternImage::new(10);
        let mut buf = vec![0u8; 3 * SECTOR];
        img.read_image(4, 3, &mut buf).unwrap();
        assert_eq!(buf[..4], 4u32.to_be_bytes());
        assert_eq!(buf[SECTOR..SECTOR + 4], 5u32.to_be_bytes());
        assert_eq!(buf[2 * SECTOR..], PatternImage::sector(6));
        assert_ne!(PatternImage::sector(1)[4..], PatternImage::sector(2)[4..]);
    }

    #[test]
    fn reads_past_the_end_or_into_a_fault_are_errors() {
        let mut img = PatternImage::failing_at(10, 7);
        let mut buf = vec![0u8; 4 * SECTOR];
        assert!(matches!(img.read_image(8, 4, &mut buf), Err(ImageError::OutOfRange { .. })));
        assert_eq!(img.read_image(5, 4, &mut buf), Err(ImageError::Io { lba: 7, detail: "simulierter Lesefehler".into() }));
        assert!(img.read_image(0, 4, &mut buf).is_ok());
    }
}

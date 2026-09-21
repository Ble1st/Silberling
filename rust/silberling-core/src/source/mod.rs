//! Where sectors come from. Everything above this layer (UDF, DVD structure, later playback and
//! CSS) reads 2048-byte logical sectors through [SectorSource] and does not know whether they
//! come from the USB drive or from an ISO file.

pub mod cache;
pub mod css;
pub mod iso;

use serde::Serialize;

pub const SECTOR: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum ReadError {
    /// Beyond the end of the medium/image.
    OutOfRange { lba: u32, count: u32, total: u64 },
    /// The drive refuses a CSS-scrambled sector because no authentication happened yet (6F/03).
    Scrambled { lba: u32 },
    /// Medium error after retries (sense key 3 or similar), `detail` is the decoded sense.
    Medium { lba: u32, detail: String },
    /// No medium / not ready.
    NotReady { detail: String },
    /// USB/BOT failure (after reset recovery).
    Transport { detail: String },
    Disconnected,
    Io { detail: String },
}

impl ReadError {
    /// German one-liner for the UI.
    pub fn hint(&self) -> String {
        match self {
            ReadError::OutOfRange { lba, count, total } => format!("Sektor {lba}+{count} liegt hinter dem Ende ({total} Sektoren)"),
            ReadError::Scrambled { lba } => format!("Sektor {lba} ist CSS-verschlüsselt, Laufwerk verweigert ihn ohne Anmeldung"),
            ReadError::Medium { lba, detail } => format!("Lesefehler bei Sektor {lba}: {detail}"),
            ReadError::NotReady { detail } => format!("Laufwerk nicht bereit: {detail}"),
            ReadError::Transport { detail } => format!("USB-Fehler: {detail}"),
            ReadError::Disconnected => "Laufwerk wurde getrennt".into(),
            ReadError::Io { detail } => format!("E/A-Fehler: {detail}"),
        }
    }
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.hint())
    }
}

pub trait SectorSource {
    /// One-line description for logs.
    fn describe(&self) -> String;
    /// Number of 2048-byte sectors, 0 if unknown.
    fn sector_count(&mut self) -> u64;
    /// Reads `count` sectors starting at `lba` into `buf` (exactly `count * SECTOR` bytes).
    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError>;
}

/// A CSS-scrambled MPEG-PS sector: pack header present and PES scrambling bits set
/// (the same test libdvdcss does: `p_sector[0x14] & 0x30`).
pub fn is_scrambled_sector(sector: &[u8]) -> bool {
    sector.len() >= 0x15 && sector[0..4] == [0, 0, 1, 0xBA] && sector[0x14] & 0x30 != 0
}

#[cfg(test)]
pub(crate) mod mem {
    //! In-memory image for tests; can refuse selected sectors like a drive without CSS auth.

    use super::*;

    pub struct MemSource {
        pub data: Vec<u8>,
        pub scrambled: std::collections::BTreeSet<u32>,
        pub reads: Vec<(u32, u32)>,
    }

    impl MemSource {
        pub fn new(data: Vec<u8>) -> Self {
            MemSource { data, scrambled: Default::default(), reads: Vec::new() }
        }
    }

    impl SectorSource for MemSource {
        fn describe(&self) -> String {
            format!("MemSource ({} Sektoren)", self.data.len() / SECTOR)
        }

        fn sector_count(&mut self) -> u64 {
            (self.data.len() / SECTOR) as u64
        }

        fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
            self.reads.push((lba, count));
            let total = self.sector_count();
            if lba as u64 + count as u64 > total {
                return Err(ReadError::OutOfRange { lba, count, total });
            }
            if let Some(&s) = self.scrambled.range(lba..lba + count).next() {
                return Err(ReadError::Scrambled { lba: s });
            }
            let start = lba as usize * SECTOR;
            buf.copy_from_slice(&self.data[start..start + count as usize * SECTOR]);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrambling_bits() {
        let mut s = vec![0u8; SECTOR];
        s[0..4].copy_from_slice(&[0, 0, 1, 0xBA]);
        assert!(!is_scrambled_sector(&s));
        s[0x14] = 0x10;
        assert!(is_scrambled_sector(&s));
        s[3] = 0xBB;
        assert!(!is_scrambled_sector(&s));
    }
}

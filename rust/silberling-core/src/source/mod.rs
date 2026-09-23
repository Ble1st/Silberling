//! Where sectors come from. Everything above this layer (UDF, DVD structure, later playback and
//! CSS) reads 2048-byte logical sectors through [SectorSource] and does not know whether they
//! come from the USB drive or from an ISO file.

pub mod budget;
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
    /// True if trying the same sector again could plausibly work: a scratch or a hiccup on the
    /// bus. A disconnect, a CSS refusal or a sector past the end never gets better (Phase 6.3).
    pub fn is_recoverable(&self) -> bool {
        matches!(self, ReadError::Medium { .. } | ReadError::Transport { .. } | ReadError::Io { .. })
    }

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

/// How far the head is sent away before a retry: far enough to be a real seek, ≈ 128 MiB.
const REPOSITION_DISTANCE: u32 = 65_536;
/// Attempts after the plain read, each preceded by a reposition.
const REPOSITION_ATTEMPTS: u32 = 2;

pub trait SectorSource {
    /// One-line description for logs.
    fn describe(&self) -> String;
    /// Number of 2048-byte sectors, 0 if unknown.
    fn sector_count(&mut self) -> u64;
    /// Reads `count` sectors starting at `lba` into `buf` (exactly `count * SECTOR` bytes).
    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError>;

    /// One sector with the full recovery ladder for scratched discs (Phase 6.3): the plain read
    /// (which on the drive already retries with backoff), then twice more, each time after
    /// sending the head far away and back — the reposition is what makes a drive re-try the
    /// track properly instead of returning the same cached failure. Errors a retry cannot help
    /// (disconnect, CSS refusal, past the end) come back immediately.
    fn read_recovering(&mut self, lba: u32, buf: &mut [u8]) -> Result<(), ReadError> {
        let first = match self.read(lba, 1, buf) {
            Ok(()) => return Ok(()),
            Err(e) if !e.is_recoverable() => return Err(e),
            Err(e) => e,
        };
        log::warn!("Sektor {lba} nicht lesbar ({first}) – Kopf neu positionieren und erneut versuchen");
        let total = self.sector_count();
        let away = if lba >= REPOSITION_DISTANCE {
            lba - REPOSITION_DISTANCE
        } else {
            let far = lba.saturating_add(REPOSITION_DISTANCE);
            if total > 0 { far.min((total - 1) as u32) } else { far }
        };
        let mut scratch = vec![0u8; SECTOR];
        for attempt in 1..=REPOSITION_ATTEMPTS {
            if away != lba {
                let moved = self.read(away, 1, &mut scratch);
                log::debug!("Sektor {lba}: Kopf auf {away} geschickt, Anlauf {attempt} ({})", match &moved {
                    Ok(()) => "gelesen".to_string(),
                    Err(e) => e.to_string(),
                });
                if moved.as_ref().is_err_and(|e| !e.is_recoverable()) {
                    log::warn!("Sektor {lba}: Neupositionierung abgebrochen ({})", moved.unwrap_err());
                    break;
                }
            }
            match self.read(lba, 1, buf) {
                Ok(()) => {
                    log::info!("Sektor {lba} im Anlauf {attempt} nach Neupositionierung doch noch gelesen");
                    return Ok(());
                }
                Err(e) if !e.is_recoverable() => return Err(e),
                Err(e) => log::warn!("Sektor {lba}: Anlauf {attempt}/{REPOSITION_ATTEMPTS} fehlgeschlagen ({e})"),
            }
        }
        log::warn!("Sektor {lba} endgültig verloren: {first}");
        Err(first)
    }
}

/// Lost sectors, collected as contiguous ranges so a long scratch costs one entry, not thousands.
/// Capped at [BAD_RANGE_CAP] entries (Phase 6.6: nothing here may grow without a bound).
#[derive(Debug, Clone, Default, Serialize)]
pub struct BadSectors {
    /// `(first, count)`, ascending, merged where contiguous.
    pub ranges: Vec<(u32, u32)>,
    pub total: u64,
    /// True once [BAD_RANGE_CAP] was reached and further ranges were only counted.
    pub truncated: bool,
}

pub const BAD_RANGE_CAP: usize = 64;

impl BadSectors {
    pub fn add(&mut self, lba: u32) {
        // A second pass over the same area (VLC seeking back) must not count twice.
        if self.ranges.iter().any(|&(first, n)| lba >= first && lba < first + n) {
            return;
        }
        self.total += 1;
        // Reads run ascending, so the highest range is the one a new sector usually extends.
        if let Some(last) = self.ranges.last_mut()
            && last.0 + last.1 == lba
        {
            last.1 += 1;
            return;
        }
        if self.ranges.len() >= BAD_RANGE_CAP {
            self.truncated = true;
            return;
        }
        self.ranges.push((lba, 1));
        self.ranges.sort_unstable();
    }

    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    /// "1234 Sektoren: 5000–5031, 9100 (…)" for the log and the UI.
    pub fn describe(&self) -> String {
        if self.total == 0 {
            return "keine".into();
        }
        let list: Vec<String> = self
            .ranges
            .iter()
            .take(8)
            .map(|&(first, n)| if n == 1 { first.to_string() } else { format!("{first}–{}", first + n - 1) })
            .collect();
        let more = if self.ranges.len() > 8 || self.truncated { " (…)" } else { "" };
        format!("{} Sektoren: {}{more}", self.total, list.join(", "))
    }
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
        /// Scratches: sector → how many more reads of it fail before it works again.
        /// `u32::MAX` = never readable. Models a disc that gives in after a reposition.
        pub failing: std::collections::BTreeMap<u32, u32>,
    }

    impl MemSource {
        pub fn new(data: Vec<u8>) -> Self {
            MemSource { data, scrambled: Default::default(), reads: Vec::new(), failing: Default::default() }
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
            let scratched: Option<u32> = self.failing.range(lba..lba + count).map(|(&s, _)| s).next();
            if let Some(s) = scratched {
                let left = self.failing.get_mut(&s).expect("gerade gefunden");
                if *left > 0 {
                    *left = left.saturating_sub(1);
                    return Err(ReadError::Medium { lba: s, detail: "Kratzer (Test)".into() });
                }
                self.failing.remove(&s);
            }
            let start = lba as usize * SECTOR;
            buf.copy_from_slice(&self.data[start..start + count as usize * SECTOR]);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mem::MemSource;
    use super::*;

    fn image(sectors: usize) -> Vec<u8> {
        (0..sectors * SECTOR).map(|i| (i / SECTOR) as u8).collect()
    }

    #[test]
    fn ladder_gives_up_on_a_hopeless_sector() {
        let mut m = MemSource::new(image(200));
        m.failing.insert(100, u32::MAX);
        let mut buf = vec![0u8; SECTOR];
        assert!(matches!(m.read_recovering(100, &mut buf), Err(ReadError::Medium { lba: 100, .. })));
        // One plain read plus two repositioned attempts, each preceded by the far-away read.
        let of_100 = m.reads.iter().filter(|&&(lba, _)| lba == 100).count();
        assert_eq!(of_100, 1 + REPOSITION_ATTEMPTS as usize);
        // The image is smaller than REPOSITION_DISTANCE, so the head goes to the last sector.
        assert_eq!(m.reads.iter().filter(|&&(lba, _)| lba == 199).count(), REPOSITION_ATTEMPTS as usize, "{:?}", m.reads);
    }

    #[test]
    fn ladder_recovers_a_sector_that_gives_in() {
        // Fails the first read; the reposition read counts as one more attempt on another sector,
        // so the sector is readable again on the retry after it.
        let mut m = MemSource::new(image(200));
        m.failing.insert(100, 1);
        let mut buf = vec![0u8; SECTOR];
        m.read_recovering(100, &mut buf).expect("nach Neupositionierung lesbar");
        assert_eq!(buf[0], 100);
    }

    #[test]
    fn ladder_does_not_retry_a_disconnect() {
        struct Dead;
        impl SectorSource for Dead {
            fn describe(&self) -> String {
                "tot".into()
            }
            fn sector_count(&mut self) -> u64 {
                100
            }
            fn read(&mut self, _lba: u32, _count: u32, _buf: &mut [u8]) -> Result<(), ReadError> {
                Err(ReadError::Disconnected)
            }
        }
        let mut buf = vec![0u8; SECTOR];
        assert_eq!(Dead.read_recovering(5, &mut buf), Err(ReadError::Disconnected));
    }

    #[test]
    fn bad_sectors_merge_into_ranges() {
        let mut b = BadSectors::default();
        for lba in 500..532 {
            b.add(lba);
        }
        b.add(9000);
        b.add(505); // already inside a range
        assert_eq!(b.total, 33);
        assert_eq!(b.ranges, vec![(500, 32), (9000, 1)]);
        assert_eq!(b.describe(), "33 Sektoren: 500–531, 9000");
    }

    #[test]
    fn bad_sectors_are_capped() {
        let mut b = BadSectors::default();
        for i in 0..(BAD_RANGE_CAP as u32 + 10) {
            b.add(i * 10); // never contiguous → one range each
        }
        assert_eq!(b.ranges.len(), BAD_RANGE_CAP);
        assert!(b.truncated);
        assert_eq!(b.total, BAD_RANGE_CAP as u64 + 10);
    }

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

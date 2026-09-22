//! Decrypting [SectorSource]: reads through `inner` and descrambles every sector whose PES
//! scrambling bits are set, with the title key of the VOB file the sector belongs to. The bits
//! are cleared afterwards, so whatever reads on top (libdvdread, VLC's libdvdcss) sees a plain
//! disc and leaves the data alone (PLAN.md decision 2 (c)).

use std::sync::Arc;
use std::time::Instant;

use log::{debug, info, warn};
use serde::Serialize;

use super::{ReadError, SECTOR, SectorSource};
use crate::css::{CssKeys, cipher};

#[derive(Debug, Clone, Default, Serialize)]
pub struct CssStats {
    pub sectors: u64,
    pub descrambled: u64,
    /// Scrambled, but no title key covers the sector: passed on as is.
    pub no_key: u64,
    pub first_no_key: Option<u32>,
    pub decrypt_ms: f64,
}

pub struct CssSource<'a> {
    inner: &'a mut dyn SectorSource,
    keys: Arc<CssKeys>,
    pub stats: CssStats,
    last_log: Instant,
}

impl<'a> CssSource<'a> {
    pub fn new(inner: &'a mut dyn SectorSource, keys: Arc<CssKeys>) -> Self {
        info!(
            "CSS-Entschlüsselung über {}: Disc-Key {}, {} Title-Keys",
            inner.describe(),
            keys.disc_key.map(|k| crate::css::key_hex(&k)).unwrap_or_else(|| "–".into()),
            keys.titles.iter().filter(|t| t.key.is_some()).count()
        );
        CssSource { inner, keys, stats: CssStats::default(), last_log: Instant::now() }
    }
}

/// Descrambles `buf` (sectors starting at `lba`) in place. Returns (descrambled, without key).
pub fn descramble(keys: &CssKeys, lba: u32, buf: &mut [u8], stats: &mut CssStats) {
    let t = Instant::now();
    for (i, sector) in buf.as_chunks_mut::<SECTOR>().0.iter_mut().enumerate() {
        stats.sectors += 1;
        // Only MPEG-2 pack sectors can be scrambled; UDF/IFO sectors may have any byte at 0x14
        // (first device test warned about "scrambled" sectors 16, 256, … without key).
        if !is_pack(sector) || !cipher::is_scrambled(sector) {
            continue;
        }
        let at = lba + i as u32;
        match keys.title_for(at).and_then(|t| t.key) {
            Some(key) => {
                cipher::unscramble(&key, sector);
                sector[cipher::SCRAMBLE_BYTE] &= !0x30;
                stats.descrambled += 1;
            }
            None => {
                stats.no_key += 1;
                if stats.first_no_key.is_none() {
                    stats.first_no_key = Some(at);
                    warn!("CSS: Sektor {at} ist verschlüsselt, aber kein Title-Key deckt ihn ab ({:?}) – bleibt verschlüsselt", keys.title_for(at).map(|t| &t.file));
                }
            }
        }
    }
    stats.decrypt_ms += t.elapsed().as_secs_f64() * 1000.0;
}

impl SectorSource for CssSource<'_> {
    fn describe(&self) -> String {
        format!("CSS({})", self.inner.describe())
    }

    fn sector_count(&mut self) -> u64 {
        self.inner.sector_count()
    }

    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
        self.inner.read(lba, count, buf)?;
        descramble(&self.keys, lba, buf, &mut self.stats);
        if self.last_log.elapsed().as_secs() >= 5 {
            self.last_log = Instant::now();
            debug!("CSS-Statistik: {:?}", self.stats);
        }
        Ok(())
    }
}

/// MPEG-2 program stream pack header (00 00 01 BA), which every VOB sector starts with.
pub fn is_pack(sector: &[u8]) -> bool {
    sector.starts_with(&[0, 0, 1, 0xBA])
}

/// Plausibility check for decrypted MPEG-2 data: does the payload (after the always-clear
/// header) contain MPEG start codes (00 00 01 xx)? Encrypted payload has them with a chance of
/// ~0.01 % per sector, decrypted video/audio PES practically always.
pub fn payload_has_start_code(sector: &[u8]) -> bool {
    sector.len() == SECTOR && sector[cipher::SCRAMBLED_FROM..].windows(3).any(|w| w == [0, 0, 1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::{CssKeys, TitleKey};
    use crate::source::mem::MemSource;

    fn keys(key: [u8; 5]) -> Arc<CssKeys> {
        Arc::new(CssKeys {
            protection: "CSS/CPPM".into(),
            disc_regions: vec![2],
            drive_regions: None,
            drive_region_state: None,
            disc_key: Some([1, 2, 3, 4, 5]),
            player_key: Some(0),
            disc_key_position: Some(1),
            titles: vec![TitleKey { file: "VTS_01_1.VOB".into(), start: 2, end: 4, key: Some(key), flags: String::new(), error: None, ms: 0 }],
            from_cache: false,
            cache_saved: None,
            ms: 0,
        })
    }

    #[test]
    fn descrambles_only_keyed_scrambled_sectors() {
        let mut data = vec![0u8; 6 * SECTOR];
        for s in 0..6 {
            let sec = &mut data[s * SECTOR..(s + 1) * SECTOR];
            sec[0..4].copy_from_slice(&[0, 0, 1, 0xBA]);
            for (i, b) in sec.iter_mut().enumerate().skip(0x80) {
                *b = (i * 7 + s) as u8;
            }
            if s >= 1 {
                sec[0x14] = 0x30;
            }
        }
        let original = data.clone();
        let mut mem = MemSource::new(data);
        let mut src = CssSource::new(&mut mem, keys([9, 8, 7, 6, 5]));
        let mut buf = vec![0u8; 6 * SECTOR];
        src.read(0, 6, &mut buf).unwrap();
        // Sector 0 clear → untouched; 1 and 4,5 scrambled without key → untouched; 2,3 descrambled.
        assert_eq!(buf[..SECTOR], original[..SECTOR]);
        assert_eq!(buf[SECTOR..2 * SECTOR], original[SECTOR..2 * SECTOR]);
        for s in 2..4 {
            let got = &buf[s * SECTOR..(s + 1) * SECTOR];
            let mut expected = original[s * SECTOR..(s + 1) * SECTOR].to_vec();
            cipher::unscramble(&[9, 8, 7, 6, 5], &mut expected);
            expected[0x14] &= !0x30;
            assert_eq!(got, &expected[..]);
            assert_eq!(got[0x14] & 0x30, 0);
        }
        assert_eq!(src.stats.descrambled, 2);
        assert_eq!(src.stats.no_key, 3);
        assert_eq!(src.stats.first_no_key, Some(1));
    }
}

//! Step 7.6: after a real burn, read the disc back and compare it with the image, sector by
//! sector. The only honest answer to "did it work?" – the drive saying GOOD to every WRITE and to
//! the close chain says nothing about whether the laser actually put readable pits down.
//!
//! Reads the disc through [`SectorSource`] (with the drive's retries) and the image through
//! [`ImageSource`]; nothing read from the disc goes anywhere but into the comparison. Only the
//! image's own sectors are compared: padding is zeros the user never gave us, and on a CD the two
//! run-out blocks after a TAO track are not readable at all.
//!
//! A chunk the drive refuses is re-read sector by sector, so one bad spot costs one sector in the
//! report, not 32. Unreadable and differing sectors are collected as ranges ([`BadSectors`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use log::{info, warn};
use serde::Serialize;

use super::{BurnPhase, BurnProgress};
use crate::image::{ImageSource, SECTOR};
use crate::source::{BadSectors, ReadError, SectorSource};

/// Sectors per comparison step; the drive's maximum transfer.
const CHUNK: u32 = 32;
/// Differing sectors that get their own log line (with the first differing byte).
const LOGGED_MISMATCHES: u32 = 10;

#[derive(Debug, Clone, Default, Serialize)]
pub struct VerifyReport {
    /// Where the image starts on the disc.
    pub start_lba: u32,
    /// Sectors of the image, i.e. what should be compared.
    pub sectors: u32,
    /// Sectors actually compared (read from both sides).
    pub compared: u32,
    pub mismatched: u32,
    pub unreadable: u32,
    /// Image-relative LBAs.
    pub mismatch_ranges: BadSectors,
    pub unreadable_ranges: BadSectors,
    pub ms: u64,
    pub mean_kbps: u32,
    /// Why the comparison stopped early (disconnect, cancel, image error), if it did.
    pub stopped: Option<String>,
    /// [`VerifyReport::ok`] and [`VerifyReport::summary`], for the UI.
    pub passed: bool,
    pub text: String,
}

impl VerifyReport {
    /// Every sector read back and identical.
    pub fn ok(&self) -> bool {
        self.stopped.is_none() && self.compared == self.sectors && self.mismatched == 0 && self.unreadable == 0
    }

    /// German one-liner for the UI and the log.
    pub fn summary(&self) -> String {
        if let Some(why) = &self.stopped {
            return format!("Prüfung abgebrochen nach {} von {} Sektoren: {why}", self.compared, self.sectors);
        }
        if self.ok() {
            return format!("Disc geprüft: alle {} Sektoren gelesen und identisch mit dem Image", self.sectors);
        }
        let mut parts = Vec::new();
        if self.mismatched > 0 {
            parts.push(format!("{} Sektoren weichen ab ({})", self.mismatched, self.mismatch_ranges.describe()));
        }
        if self.unreadable > 0 {
            parts.push(format!("{} Sektoren unlesbar ({})", self.unreadable, self.unreadable_ranges.describe()));
        }
        format!("Disc fehlerhaft: {}", parts.join(", "))
    }
}

/// Compares `image` with the disc from `start_lba` on. Never fails as a whole: everything that
/// goes wrong ends up in the report.
pub fn verify(
    disc: &mut dyn SectorSource,
    image: &mut dyn ImageSource,
    start_lba: u32,
    stats_interval: Duration,
    progress: &mut dyn FnMut(&BurnProgress),
    cancel: &AtomicBool,
) -> VerifyReport {
    let total = image.sector_count();
    let started = Instant::now();
    let mut r = VerifyReport { start_lba, sectors: total, ..Default::default() };
    info!("=== PRÜFEN: {} gegen {} ab LBA {start_lba}, {total} Sektoren ===", image.describe(), disc.describe());
    let mut disc_buf = vec![0u8; CHUNK as usize * SECTOR];
    let mut image_buf = vec![0u8; CHUNK as usize * SECTOR];
    let mut tick = Instant::now();
    let mut tick_sectors = 0u32;
    let mut done = 0u32;
    let report_progress = |done: u32, rate: u32, progress: &mut dyn FnMut(&BurnProgress)| {
        progress(&BurnProgress { phase: BurnPhase::Verify, done_sectors: done, total_sectors: total, rate_kbps: rate, buffer_percent: None, queue_chunks: 0, phase_percent: None })
    };
    report_progress(0, 0, progress);

    while done < total {
        if cancel.load(Ordering::Relaxed) {
            r.stopped = Some("vom Nutzer abgebrochen".into());
            break;
        }
        let n = (total - done).min(CHUNK);
        let bytes = n as usize * SECTOR;
        if let Err(e) = image.read_image(done, n, &mut image_buf[..bytes]) {
            r.stopped = Some(format!("Image nicht lesbar: {e}"));
            break;
        }
        match disc.read(start_lba + done, n, &mut disc_buf[..bytes]) {
            Ok(()) => compare(&mut r, done, &disc_buf[..bytes], &image_buf[..bytes]),
            Err(e) if !e.is_recoverable() => {
                r.stopped = Some(e.hint());
                break;
            }
            Err(e) => {
                warn!("Prüfen: {}+{n} am Stück nicht lesbar ({e}) – einzeln", start_lba + done);
                if let Err(stop) = sector_by_sector(&mut r, disc, start_lba, done, n, &mut disc_buf, &image_buf) {
                    r.stopped = Some(stop.hint());
                    break;
                }
            }
        }
        done += n;
        r.compared = done;

        if tick.elapsed() >= stats_interval || done == total {
            let secs = tick.elapsed().as_secs_f64().max(1e-6);
            let rate = ((done - tick_sectors) as f64 * SECTOR as f64 / 1000.0 / secs) as u32;
            info!(
                "Prüfen: LBA {done}/{total} ({:.1} %), {:.2} MiB/s, {} abweichend, {} unlesbar",
                done as f64 * 100.0 / total as f64,
                rate as f64 * 1000.0 / 1048576.0,
                r.mismatched,
                r.unreadable
            );
            report_progress(done, rate, progress);
            tick = Instant::now();
            tick_sectors = done;
        }
    }

    r.ms = started.elapsed().as_millis() as u64;
    r.mean_kbps = (r.compared as u64 * SECTOR as u64 / r.ms.max(1)) as u32;
    let line = r.summary();
    r.passed = r.ok();
    r.text = line.clone();
    if r.ok() {
        info!("Verifikation: {} Sektoren, 0 Abweichungen, {:.1} s, {:.2} MiB/s – {line}", r.sectors, r.ms as f64 / 1000.0, r.mean_kbps as f64 * 1000.0 / 1048576.0);
    } else {
        warn!("Verifikation: {} von {} Sektoren verglichen, {} Abweichungen, {} unlesbar, {:.1} s – {line}", r.compared, r.sectors, r.mismatched, r.unreadable, r.ms as f64 / 1000.0);
    }
    r
}

fn compare(r: &mut VerifyReport, first: u32, disc: &[u8], image: &[u8]) {
    for (i, (d, m)) in disc.as_chunks::<SECTOR>().0.iter().zip(image.as_chunks::<SECTOR>().0).enumerate() {
        if d != m {
            mismatch(r, first + i as u32, d, m);
        }
    }
}

fn mismatch(r: &mut VerifyReport, lba: u32, disc: &[u8], image: &[u8]) {
    r.mismatched += 1;
    r.mismatch_ranges.add(lba);
    if r.mismatched <= LOGGED_MISMATCHES {
        let at = disc.iter().zip(image).position(|(a, b)| a != b).unwrap_or(0);
        let differing = disc.iter().zip(image).filter(|(a, b)| a != b).count();
        warn!(
            "Prüfen: Sektor {lba} (Disc-LBA {}) weicht ab: {differing} von {SECTOR} Bytes, erstes bei Byte {at} (Disc {:02X}, Image {:02X})",
            r.start_lba + lba,
            disc[at],
            image[at]
        );
    } else if r.mismatched == LOGGED_MISMATCHES + 1 {
        warn!("Prüfen: weitere Abweichungen werden nur noch gezählt");
    }
}

/// The chunk failed as a whole: find out which of its sectors are actually bad.
fn sector_by_sector(
    r: &mut VerifyReport,
    disc: &mut dyn SectorSource,
    start_lba: u32,
    first: u32,
    n: u32,
    disc_buf: &mut [u8],
    image_buf: &[u8],
) -> Result<(), ReadError> {
    for i in 0..n {
        let lba = first + i;
        let at = i as usize * SECTOR;
        let d = &mut disc_buf[at..at + SECTOR];
        match disc.read(start_lba + lba, 1, d) {
            Ok(()) => {
                if d != &image_buf[at..at + SECTOR] {
                    mismatch(r, lba, d, &image_buf[at..at + SECTOR]);
                }
            }
            Err(e) if !e.is_recoverable() => return Err(e),
            Err(e) => {
                warn!("Prüfen: Sektor {lba} (Disc-LBA {}) unlesbar: {e}", start_lba + lba);
                r.unreadable += 1;
                r.unreadable_ranges.add(lba);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::PatternImage;

    /// A disc in memory: sectors from `content`, some unreadable, maybe gone after a while.
    struct MemDisc {
        content: Vec<u8>,
        bad: Vec<u32>,
        gone_at: Option<u32>,
        reads: Vec<(u32, u32)>,
    }

    impl MemDisc {
        fn holding(image: &mut PatternImage, start: u32) -> MemDisc {
            let n = image.sector_count();
            let mut content = vec![0u8; (start + n + 2) as usize * SECTOR];
            image.read_image(0, n, &mut content[start as usize * SECTOR..(start + n) as usize * SECTOR]).unwrap();
            MemDisc { content, bad: Vec::new(), gone_at: None, reads: Vec::new() }
        }
    }

    impl SectorSource for MemDisc {
        fn describe(&self) -> String {
            "Testdisc".into()
        }
        fn sector_count(&mut self) -> u64 {
            (self.content.len() / SECTOR) as u64
        }
        fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
            self.reads.push((lba, count));
            if self.gone_at.is_some_and(|g| lba + count > g) {
                return Err(ReadError::Disconnected);
            }
            if let Some(&b) = self.bad.iter().find(|&&b| (lba..lba + count).contains(&b)) {
                return Err(ReadError::Medium { lba: b, detail: "3/11/05".into() });
            }
            let at = lba as usize * SECTOR;
            buf.copy_from_slice(&self.content[at..at + count as usize * SECTOR]);
            Ok(())
        }
    }

    fn run(disc: &mut MemDisc, image: &mut PatternImage, start: u32) -> (VerifyReport, Vec<BurnProgress>) {
        let mut seen = Vec::new();
        let r = verify(disc, image, start, Duration::ZERO, &mut |p| seen.push(p.clone()), &AtomicBool::new(false));
        (r, seen)
    }

    #[test]
    fn an_identical_disc_verifies() {
        let mut image = PatternImage::new(100);
        let mut disc = MemDisc::holding(&mut image, 0);
        let (r, progress) = run(&mut disc, &mut image, 0);
        assert!(r.ok(), "{}", r.summary());
        assert_eq!(r.compared, 100);
        assert_eq!(disc.reads, [(0, 32), (32, 32), (64, 32), (96, 4)], "only the image, not the run-out");
        assert_eq!(progress.last().unwrap().done_sectors, 100);
        assert!(progress.iter().all(|p| p.phase == BurnPhase::Verify));
    }

    #[test]
    fn the_image_is_found_at_its_start_lba() {
        let mut image = PatternImage::new(40);
        let mut disc = MemDisc::holding(&mut image, 1000);
        assert!(run(&mut disc, &mut image, 1000).0.ok());
        assert!(!run(&mut disc, &mut image, 999).0.ok(), "shifted by one sector, everything differs");
    }

    #[test]
    fn differing_sectors_are_counted_as_ranges() {
        let mut image = PatternImage::new(100);
        let mut disc = MemDisc::holding(&mut image, 0);
        for lba in [10u32, 11, 12, 70] {
            disc.content[lba as usize * SECTOR + 100] ^= 0xFF;
        }
        let (r, _) = run(&mut disc, &mut image, 0);
        assert!(!r.ok());
        assert_eq!(r.mismatched, 4);
        assert_eq!(r.mismatch_ranges.ranges, [(10, 3), (70, 1)]);
        assert!(r.summary().contains("4 Sektoren weichen ab"), "{}", r.summary());
    }

    #[test]
    fn a_bad_spot_costs_one_sector_not_a_chunk() {
        let mut image = PatternImage::new(64);
        let mut disc = MemDisc::holding(&mut image, 0);
        disc.bad = vec![40];
        let (r, _) = run(&mut disc, &mut image, 0);
        assert_eq!(r.unreadable, 1);
        assert_eq!(r.unreadable_ranges.ranges, [(40, 1)]);
        assert_eq!(r.mismatched, 0);
        assert_eq!(r.compared, 64);
        assert!(r.summary().contains("1 Sektoren unlesbar"));
    }

    #[test]
    fn a_disconnect_stops_the_comparison() {
        let mut image = PatternImage::new(100);
        let mut disc = MemDisc::holding(&mut image, 0);
        disc.gone_at = Some(50);
        let (r, _) = run(&mut disc, &mut image, 0);
        assert!(!r.ok());
        assert_eq!(r.compared, 32);
        assert!(r.stopped.as_deref().is_some_and(|s| s.contains("getrennt")), "{:?}", r.stopped);
    }

    #[test]
    fn cancel_stops_before_the_next_chunk() {
        let mut image = PatternImage::new(100);
        let mut disc = MemDisc::holding(&mut image, 0);
        let r = verify(&mut disc, &mut image, 0, Duration::ZERO, &mut |_| {}, &AtomicBool::new(true));
        assert_eq!(r.compared, 0);
        assert!(r.summary().contains("abgebrochen"));
    }
}

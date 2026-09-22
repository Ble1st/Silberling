//! Reading user data from the disc: READ CAPACITY and READ(10) (READ(12) as fallback),
//! chunked to [MAX_TRANSFER_SECTORS] per command, with retries + backoff for transient errors,
//! a clear verdict for CSS-scrambled sectors (6F/03, no retry) and throughput statistics.
//!
//! `Drive` implements [SectorSource], so UDF/DVD code runs unchanged on the drive and on ISOs.

use std::time::{Duration, Instant};

use log::{debug, info, trace, warn};
use serde::Serialize;

use super::{CmdError, Drive, T_NORMAL};
use crate::scsi::cdb;
use crate::scsi::mmc;
use crate::source::{BadSectors, ReadError, SECTOR, SectorSource};
use crate::usb::UsbIo;
use crate::usb::bot::DataPhase;

/// 32 sectors = 64 KiB per READ – safe for every USB bridge and host controller.
pub const MAX_TRANSFER_SECTORS: u32 = 32;
const READ_TIMEOUT: Duration = Duration::from_secs(20);
const RETRY_BACKOFF_MS: [u64; 3] = [100, 400, 1000];
const STATS_LOG_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Serialize)]
pub struct ReadStats {
    pub requests: u64,
    pub commands: u64,
    pub sectors: u64,
    pub retries: u64,
    pub errors: u64,
    pub scrambled_refusals: u64,
    pub busy_ms: f64,
    pub max_command_ms: f64,
    /// Sectors a medium error cost us, as ranges (Phase 6.3).
    pub bad: BadSectors,
    #[serde(skip)]
    last_log: Option<Instant>,
    #[serde(skip)]
    sectors_at_last_log: u64,
    #[serde(skip)]
    busy_at_last_log: f64,
}

impl Default for ReadStats {
    fn default() -> Self {
        ReadStats {
            requests: 0,
            commands: 0,
            sectors: 0,
            retries: 0,
            errors: 0,
            scrambled_refusals: 0,
            busy_ms: 0.0,
            max_command_ms: 0.0,
            bad: BadSectors::default(),
            last_log: None,
            sectors_at_last_log: 0,
            busy_at_last_log: 0.0,
        }
    }
}

impl ReadStats {
    pub fn mb_per_s(&self) -> f64 {
        if self.busy_ms <= 0.0 { 0.0 } else { self.sectors as f64 * SECTOR as f64 / 1_048_576.0 / (self.busy_ms / 1000.0) }
    }

    fn maybe_log(&mut self) {
        let now = Instant::now();
        let due = self.last_log.is_none_or(|t| now.duration_since(t) >= STATS_LOG_INTERVAL);
        if !due {
            return;
        }
        let sectors = self.sectors - self.sectors_at_last_log;
        let busy = self.busy_ms - self.busy_at_last_log;
        if sectors > 0 {
            let window_rate = if busy > 0.0 { sectors as f64 * SECTOR as f64 / 1_048_576.0 / (busy / 1000.0) } else { 0.0 };
            info!(
                "Lesestatistik: +{sectors} Sektoren ({:.1} MiB) mit {window_rate:.2} MiB/s; gesamt {} Sektoren, {:.2} MiB/s, {} Befehle, {} Wiederholungen, {} Fehler, {} verschlüsselt abgelehnt, längster Befehl {:.1} ms",
                sectors as f64 * SECTOR as f64 / 1_048_576.0,
                self.sectors,
                self.mb_per_s(),
                self.commands,
                self.retries,
                self.errors,
                self.scrambled_refusals,
                self.max_command_ms
            );
        }
        self.last_log = Some(now);
        self.sectors_at_last_log = self.sectors;
        self.busy_at_last_log = self.busy_ms;
    }
}

fn classify(e: &CmdError, lba: u32, count: u32, total: u64) -> (ReadError, bool) {
    match e {
        CmdError::Transport(t) if t.is_disconnected() => (ReadError::Disconnected, false),
        CmdError::Transport(t) => (ReadError::Transport { detail: t.to_string() }, true),
        CmdError::Check(None) => (ReadError::Medium { lba, detail: "Sense-Daten nicht abrufbar".into() }, true),
        CmdError::Check(Some(s)) => match (s.key, s.asc, s.ascq) {
            (_, 0x6F, 0x03) => (ReadError::Scrambled { lba }, false),
            (_, 0x6F, _) => (ReadError::Medium { lba, detail: s.describe() }, false),
            (0x5, 0x21, _) => (ReadError::OutOfRange { lba, count, total }, false),
            (0x2, 0x3A, _) => (ReadError::NotReady { detail: s.hint() }, false),
            (0x2, _, _) => (ReadError::NotReady { detail: s.hint() }, s.is_becoming_ready()),
            (0x3 | 0x4 | 0xB, _, _) => (ReadError::Medium { lba: s.information.unwrap_or(lba), detail: s.describe() }, true),
            _ => (ReadError::Medium { lba, detail: s.describe() }, false),
        },
    }
}

impl<I: UsbIo> Drive<I> {
    pub fn read_stats(&self) -> &ReadStats {
        &self.read_stats
    }

    /// READ CAPACITY(10), cached until the medium changes. Returns the number of sectors.
    pub fn capacity(&mut self) -> Result<u64, CmdError> {
        if let Some(c) = self.capacity {
            return Ok(c);
        }
        let d = self.exec_in(&cdb::read_capacity_10(), 8, T_NORMAL, false)?;
        let cap = mmc::parse_capacity(&d).ok_or(CmdError::Check(None))?;
        if cap.block_size != SECTOR as u32 {
            warn!("READ CAPACITY meldet Blockgröße {} statt {SECTOR}", cap.block_size);
        }
        let sectors = cap.last_lba as u64 + 1;
        info!("Kapazität: {sectors} Sektoren ({:.2} GiB), letzte LBA {}", cap.bytes as f64 / 1_073_741_824.0, cap.last_lba);
        self.capacity = Some(sectors);
        Ok(sectors)
    }

    fn read_command(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<usize, CmdError> {
        if self.use_read_12 {
            self.exec(&cdb::read_12(lba, count), DataPhase::In(buf), READ_TIMEOUT, true)
        } else {
            self.exec(&cdb::read_10(lba, count as u16), DataPhase::In(buf), READ_TIMEOUT, true)
        }
    }

    /// One chunk (≤ [MAX_TRANSFER_SECTORS]) with retries.
    fn read_chunk(&mut self, lba: u32, count: u32, buf: &mut [u8], total: u64) -> Result<(), ReadError> {
        let bytes = count as usize * SECTOR;
        for attempt in 0..=RETRY_BACKOFF_MS.len() {
            let started = Instant::now();
            let result = self.read_command(lba, count, &mut buf[..bytes]);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            self.read_stats.commands += 1;
            self.read_stats.busy_ms += ms;
            self.read_stats.max_command_ms = self.read_stats.max_command_ms.max(ms);
            let err = match result {
                Ok(n) if n == bytes => {
                    self.read_stats.sectors += count as u64;
                    trace!("READ {lba}+{count} ok in {ms:.2} ms ({:.2} MiB/s)", bytes as f64 / 1_048_576.0 / (ms / 1000.0).max(1e-6));
                    return Ok(());
                }
                Ok(n) => CmdError::Transport(crate::usb::bot::BotError::InvalidCsw(format!("kurze Antwort: {n} von {bytes} Bytes"))),
                Err(CmdError::Check(Some(s))) if !self.use_read_12 && s.key == 0x5 && s.asc == 0x20 => {
                    warn!("READ(10) wird abgelehnt ({}) – wechsle auf READ(12)", s.describe());
                    self.use_read_12 = true;
                    continue;
                }
                Err(e) => e,
            };
            let (read_err, retryable) = classify(&err, lba, count, total);
            if let ReadError::Scrambled { .. } = read_err {
                self.read_stats.scrambled_refusals += 1;
                debug!("READ {lba}+{count}: verschlüsselt, Laufwerk verweigert ohne CSS-Anmeldung ({err})");
                return Err(read_err);
            }
            let wait = match RETRY_BACKOFF_MS.get(attempt) {
                Some(&wait) if retryable => wait,
                _ => {
                    self.read_stats.errors += 1;
                    // Only a failed single-sector read names a bad sector. A failed 32-sector
                    // chunk says nothing about which of them is bad — the caller re-reads it
                    // sector by sector (DiscStream, read_recovering) and those land here.
                    if let ReadError::Medium { .. } = read_err
                        && count == 1
                    {
                        self.read_stats.bad.add(lba);
                        warn!(
                            "READ {lba}+{count} endgültig fehlgeschlagen nach {} Versuch(en): {err}. Schlechte Sektoren bisher: {}",
                            attempt + 1,
                            self.read_stats.bad.describe()
                        );
                    } else {
                        warn!("READ {lba}+{count} endgültig fehlgeschlagen nach {} Versuch(en): {err}", attempt + 1);
                    }
                    return Err(read_err);
                }
            };
            self.read_stats.retries += 1;
            warn!("READ {lba}+{count} fehlgeschlagen ({err}) – Wiederholung {}/{} in {wait} ms", attempt + 1, RETRY_BACKOFF_MS.len());
            std::thread::sleep(Duration::from_millis(wait));
        }
        unreachable!("Schleife endet immer mit return")
    }
}

impl<I: UsbIo> SectorSource for Drive<I> {
    fn describe(&self) -> String {
        format!("Laufwerk „{}“", self.label)
    }

    fn sector_count(&mut self) -> u64 {
        match self.capacity() {
            Ok(c) => c,
            Err(e) => {
                debug!("Kapazität unbekannt: {e}");
                0
            }
        }
    }

    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
        self.read_stats.requests += 1;
        let total = self.capacity.unwrap_or(0);
        if total > 0 && lba as u64 + count as u64 > total {
            return Err(ReadError::OutOfRange { lba, count, total });
        }
        let mut done = 0;
        while done < count {
            let n = (count - done).min(MAX_TRANSFER_SECTORS);
            let slice = &mut buf[done as usize * SECTOR..(done + n) as usize * SECTOR];
            let result = self.read_chunk(lba + done, n, slice, total);
            if let Err(e) = result {
                self.read_stats.maybe_log();
                return Err(e);
            }
            done += n;
        }
        self.read_stats.maybe_log();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::bot::BotEndpoints;
    use crate::usb::bot::fake::{FakeUsb, Step, csw};

    const EP: BotEndpoints = BotEndpoints { interface: 0, ep_in: 0x81, ep_out: 0x02, max_packet_in: 512, max_packet_out: 512 };

    fn sense(key: u8, asc: u8, ascq: u8) -> Vec<u8> {
        let mut d = vec![0u8; 18];
        d[0] = 0x70;
        d[2] = key;
        d[7] = 10;
        d[12] = asc;
        d[13] = ascq;
        d
    }

    fn drive(mut steps: Vec<Step>) -> Drive<FakeUsb> {
        steps.insert(0, Step::Control(Ok(vec![0])));
        Drive::open(FakeUsb::new(steps), EP, "Test")
    }

    #[test]
    fn splits_into_64k_commands() {
        let mut steps = Vec::new();
        for (tag, n) in [(1u32, 32usize), (2, 8)] {
            steps.extend([Step::Out(Ok(31)), Step::In(Ok(vec![tag as u8; n * SECTOR])), Step::In(Ok(csw(tag, 0, 0)))]);
        }
        let mut d = drive(steps);
        let mut buf = vec![0u8; 40 * SECTOR];
        d.read(100, 40, &mut buf).unwrap();
        assert_eq!(buf[0], 1);
        assert_eq!(buf[39 * SECTOR], 2);
        let cbws = d.bot.io().written.borrow();
        assert_eq!(&cbws[0][15..25], &cdb::read_10(100, 32));
        assert_eq!(&cbws[1][15..25], &cdb::read_10(132, 8));
        assert_eq!(d.read_stats().sectors, 40);
    }

    #[test]
    fn scrambled_is_not_retried() {
        let steps = vec![
            Step::Out(Ok(31)),
            Step::In(Err(crate::usb::UsbError::Stall)),
            Step::ClearHalt(0x81),
            Step::In(Ok(csw(1, 2048, 1))),
            Step::Out(Ok(31)),
            Step::In(Ok(sense(5, 0x6F, 0x03))),
            Step::In(Ok(csw(2, 0, 0))),
        ];
        let mut d = drive(steps);
        let mut buf = vec![0u8; SECTOR];
        assert_eq!(d.read(500, 1, &mut buf), Err(ReadError::Scrambled { lba: 500 }));
        assert_eq!(d.read_stats().scrambled_refusals, 1);
        assert_eq!(d.bot.io().remaining(), 0);
    }

    #[test]
    fn medium_error_is_retried_then_succeeds() {
        let steps = vec![
            Step::Out(Ok(31)),
            Step::In(Err(crate::usb::UsbError::Stall)),
            Step::ClearHalt(0x81),
            Step::In(Ok(csw(1, 2048, 1))),
            Step::Out(Ok(31)),
            Step::In(Ok(sense(3, 0x11, 0x00))),
            Step::In(Ok(csw(2, 0, 0))),
            Step::Out(Ok(31)),
            Step::In(Ok(vec![9u8; SECTOR])),
            Step::In(Ok(csw(3, 0, 0))),
        ];
        let mut d = drive(steps);
        let mut buf = vec![0u8; SECTOR];
        d.read(7, 1, &mut buf).unwrap();
        assert_eq!(buf[0], 9);
        assert_eq!(d.read_stats().retries, 1);
    }
}

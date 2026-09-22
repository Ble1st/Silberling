//! USB Mass Storage Class – Bulk-Only Transport (BOT, "BBB"), rev. 1.0.
//!
//! One SCSI command = CBW (31 bytes, bulk OUT) → optional data phase → CSW (13 bytes, bulk IN).
//! Error handling follows the spec's host-side rules (§5.3, §6.6/6.7 "thirteen cases"):
//! - STALL in the data phase: clear the halt, then still read the CSW.
//! - STALL on the CSW: clear the halt and read the CSW once more.
//! - Invalid CSW (length/signature/tag), phase error (status 2), timeout or any other
//!   transport failure: *Reset Recovery* = Bulk-Only Mass Storage Reset + Clear Halt IN + OUT.
//! - A device that answers the data phase with its CSW (seen on some bridges on errors) is
//!   recognised by signature + matching tag.
//!
//! Everything is logged: a summary line per command (DEBUG, or TRACE for the status poller)
//! and CBW/data/CSW hex dumps at TRACE.

use std::time::{Duration, Instant};

use log::{Level, debug, log, trace, warn};
use serde::Serialize;

use super::{UsbError, UsbIo};
use crate::hex;

pub const CBW_LEN: usize = 31;
pub const CSW_LEN: usize = 13;
const CBW_SIGNATURE: u32 = 0x4342_5355; // "USBC"
const CSW_SIGNATURE: u32 = 0x5342_5355; // "USBS"

/// The CBW itself is tiny; if the device doesn't take it within this time it is wedged.
const CBW_TIMEOUT: Duration = Duration::from_secs(5);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
/// How many bytes of a data phase go into the TRACE hex dump.
const DATA_DUMP_BYTES: usize = 512;

const REQ_TYPE_CLASS_INTERFACE_OUT: u8 = 0x21;
const REQ_TYPE_CLASS_INTERFACE_IN: u8 = 0xA1;
const REQ_BULK_ONLY_RESET: u8 = 0xFF;
const REQ_GET_MAX_LUN: u8 = 0xFE;

pub enum DataPhase<'a> {
    None,
    In(&'a mut [u8]),
    Out(&'a [u8]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CswStatus {
    /// bCSWStatus 0: command passed.
    Passed,
    /// bCSWStatus 1: command failed – the caller must fetch sense data with REQUEST SENSE.
    Failed,
}

#[derive(Debug, Clone)]
pub struct Completed {
    pub tag: u32,
    pub status: CswStatus,
    /// Bytes actually moved in the data phase.
    pub transferred: usize,
    /// dCSWDataResidue as reported by the device.
    pub residue: u32,
    pub duration: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Cbw,
    DataIn,
    DataOut,
    Csw,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotError {
    Usb { phase: Phase, error: UsbError },
    ShortCbw(usize),
    InvalidCsw(String),
    PhaseError,
}

impl BotError {
    pub fn is_disconnected(&self) -> bool {
        matches!(self, BotError::Usb { error: UsbError::Disconnected, .. })
    }
}

impl std::fmt::Display for BotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BotError::Usb { phase, error } => write!(f, "USB-Fehler in Phase {phase:?}: {error}"),
            BotError::ShortCbw(n) => write!(f, "CBW nur teilweise gesendet ({n}/{CBW_LEN} Bytes)"),
            BotError::InvalidCsw(detail) => write!(f, "ungültiger CSW: {detail}"),
            BotError::PhaseError => write!(f, "Phase Error (CSW-Status 2) – Gerät außer Tritt"),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct BotEndpoints {
    pub interface: u8,
    pub ep_in: u8,
    pub ep_out: u8,
    pub max_packet_in: u16,
    pub max_packet_out: u16,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BotStats {
    pub commands: u64,
    pub failed_status: u64,
    pub data_stalls: u64,
    pub csw_stalls: u64,
    pub early_csw: u64,
    pub reset_recoveries: u64,
    pub transport_errors: u64,
    /// Commands not even attempted because the device was already gone (Phase 6.1).
    pub skipped_after_gone: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Csw {
    tag: u32,
    residue: u32,
    status: u8,
}

pub fn build_cbw(tag: u32, data_len: u32, direction_in: bool, lun: u8, cdb: &[u8]) -> [u8; CBW_LEN] {
    assert!((1..=16).contains(&cdb.len()), "CDB-Länge {} außerhalb 1..=16", cdb.len());
    let mut cbw = [0u8; CBW_LEN];
    cbw[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
    cbw[4..8].copy_from_slice(&tag.to_le_bytes());
    cbw[8..12].copy_from_slice(&data_len.to_le_bytes());
    cbw[12] = if direction_in { 0x80 } else { 0x00 };
    cbw[13] = lun & 0x0F;
    cbw[14] = cdb.len() as u8;
    cbw[15..15 + cdb.len()].copy_from_slice(cdb);
    cbw
}

fn parse_csw(bytes: &[u8]) -> Result<Csw, String> {
    if bytes.len() != CSW_LEN {
        return Err(format!("{} statt {CSW_LEN} Bytes", bytes.len()));
    }
    let signature = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    if signature != CSW_SIGNATURE {
        return Err(format!("Signatur 0x{signature:08X} statt 0x{CSW_SIGNATURE:08X}"));
    }
    Ok(Csw {
        tag: u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        residue: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
        status: bytes[12],
    })
}

pub struct Bot<I: UsbIo> {
    io: I,
    ep: BotEndpoints,
    lun: u8,
    next_tag: u32,
    stats: BotStats,
    /// Latch (Phase 6.1): the tag of the command that first saw the device vanish. Once set,
    /// every further command fails instantly instead of running into another timeout — after an
    /// unplug there can be dozens of them queued (read-ahead, status poll, analysis).
    gone_at_tag: Option<u32>,
}

impl<I: UsbIo> Bot<I> {
    pub fn new(io: I, ep: BotEndpoints) -> Self {
        Bot { io, ep, lun: 0, next_tag: 1, stats: BotStats::default(), gone_at_tag: None }
    }

    /// True once the device has vanished from the bus; nothing will work again on this handle.
    pub fn is_gone(&self) -> bool {
        self.gone_at_tag.is_some()
    }

    pub fn io(&self) -> &I {
        &self.io
    }

    pub fn endpoints(&self) -> BotEndpoints {
        self.ep
    }

    pub fn stats(&self) -> &BotStats {
        &self.stats
    }

    pub fn lun(&self) -> u8 {
        self.lun
    }

    pub fn set_lun(&mut self, lun: u8) {
        self.lun = lun;
    }

    /// GET MAX LUN (class request 0xFE). Devices with a single LUN may STALL it, which means 0.
    pub fn get_max_lun(&mut self) -> Result<u8, UsbError> {
        let mut buf = [0u8; 1];
        match self.io.control(REQ_TYPE_CLASS_INTERFACE_IN, REQ_GET_MAX_LUN, 0, self.ep.interface as u16, &mut buf, CONTROL_TIMEOUT) {
            Ok(1) => {
                debug!("GET MAX LUN → {}", buf[0]);
                Ok(buf[0])
            }
            Ok(n) => {
                warn!("GET MAX LUN lieferte {n} Bytes, nehme LUN 0");
                Ok(0)
            }
            Err(UsbError::Stall) => {
                debug!("GET MAX LUN mit STALL beantwortet → nur LUN 0 (laut BOT-Spezifikation zulässig)");
                Ok(0)
            }
            Err(e) => Err(e),
        }
    }

    /// Runs one SCSI command. `Ok` means a valid CSW arrived (status Passed or Failed);
    /// on `Err` a Reset Recovery has already been attempted (unless the device is gone).
    pub fn execute(&mut self, name: &str, cdb: &[u8], data: DataPhase<'_>, timeout: Duration, quiet: bool) -> Result<Completed, BotError> {
        let summary_level = if quiet { Level::Trace } else { Level::Debug };
        let started = Instant::now();
        if let Some(first) = self.gone_at_tag {
            self.stats.skipped_after_gone += 1;
            let text = format!("{name} übersprungen: Gerät seit #{first} weg ({}. übersprungenes Kommando)", self.stats.skipped_after_gone);
            // Say it once at warn level, then stop shouting: after an unplug this can be dozens.
            log!(if self.stats.skipped_after_gone == 1 { Level::Warn } else { Level::Trace }, "{text}");
            return Err(BotError::Usb { phase: Phase::Cbw, error: UsbError::Disconnected });
        }
        let tag = self.next_tag;
        self.next_tag = self.next_tag.wrapping_add(1).max(1);
        self.stats.commands += 1;

        let (dir_text, expected) = match &data {
            DataPhase::None => ("—", 0usize),
            DataPhase::In(buf) => ("IN", buf.len()),
            DataPhase::Out(buf) => ("OUT", buf.len()),
        };
        let cbw = build_cbw(tag, expected as u32, matches!(data, DataPhase::In(_)), self.lun, cdb);
        log!(summary_level, "#{tag} {name} → CDB [{}] Daten {dir_text} {expected} B, Timeout {} ms", hex::bytes(cdb), timeout.as_millis());
        trace!("#{tag} CBW {}", hex::bytes(&cbw));

        match self.io.bulk_out(self.ep.ep_out, &cbw, CBW_TIMEOUT) {
            Ok(n) if n == CBW_LEN => {}
            Ok(n) => {
                warn!("#{tag} {name}: CBW nur {n}/{CBW_LEN} Bytes gesendet");
                return Err(self.transport_failure(name, tag, BotError::ShortCbw(n)));
            }
            Err(error) => {
                warn!("#{tag} {name}: CBW-Versand fehlgeschlagen: {error}");
                return Err(self.transport_failure(name, tag, BotError::Usb { phase: Phase::Cbw, error }));
            }
        }

        let mut early_csw = None;
        let transferred = match data {
            DataPhase::None => 0,
            DataPhase::In(buf) => match self.io.bulk_in(self.ep.ep_in, buf, timeout) {
                Ok(n) => {
                    let as_csw = if n == CSW_LEN && buf.len() != CSW_LEN { parse_csw(&buf[..n]).ok().filter(|c| c.tag == tag) } else { None };
                    if let Some(csw) = as_csw {
                        warn!("#{tag} {name}: Gerät hat statt Daten direkt den CSW geschickt ({}) – werte ihn als CSW", hex::bytes(&buf[..n]));
                        self.stats.early_csw += 1;
                        early_csw = Some(csw);
                        buf[..n].fill(0);
                        0
                    } else {
                        trace!("#{tag} Daten-IN {n}/{} B: {}", buf.len(), hex::bytes_trunc(&buf[..n], DATA_DUMP_BYTES));
                        self.stats.bytes_in += n as u64;
                        n
                    }
                }
                Err(UsbError::Stall) => {
                    debug!("#{tag} {name}: Daten-IN mit STALL beendet → Clear Halt IN, dann CSW");
                    self.stats.data_stalls += 1;
                    self.clear_halt_logged(self.ep.ep_in);
                    0
                }
                Err(error) => {
                    warn!("#{tag} {name}: Daten-IN fehlgeschlagen: {error}");
                    return Err(self.transport_failure(name, tag, BotError::Usb { phase: Phase::DataIn, error }));
                }
            },
            DataPhase::Out(buf) => {
                trace!("#{tag} Daten-OUT {} B: {}", buf.len(), hex::bytes_trunc(buf, DATA_DUMP_BYTES));
                match self.io.bulk_out(self.ep.ep_out, buf, timeout) {
                    Ok(n) => {
                        self.stats.bytes_out += n as u64;
                        n
                    }
                    Err(UsbError::Stall) => {
                        debug!("#{tag} {name}: Daten-OUT mit STALL beendet → Clear Halt OUT, dann CSW");
                        self.stats.data_stalls += 1;
                        self.clear_halt_logged(self.ep.ep_out);
                        0
                    }
                    Err(error) => {
                        warn!("#{tag} {name}: Daten-OUT fehlgeschlagen: {error}");
                        return Err(self.transport_failure(name, tag, BotError::Usb { phase: Phase::DataOut, error }));
                    }
                }
            }
        };

        let csw = match early_csw {
            Some(csw) => csw,
            None => self.read_csw(name, tag, timeout)?,
        };

        if csw.tag != tag {
            let err = BotError::InvalidCsw(format!("Tag {} statt {tag}", csw.tag));
            warn!("#{tag} {name}: {err}");
            return Err(self.transport_failure(name, tag, err));
        }
        if csw.residue as usize > expected {
            warn!("#{tag} {name}: Residue {} größer als angefordert ({expected}) – nicht aussagekräftig", csw.residue);
        } else if expected > 0 && csw.residue as usize != expected - transferred {
            debug!("#{tag} {name}: Residue {} passt nicht zu {} übertragenen Bytes (erwartet {})", csw.residue, transferred, expected - transferred);
        }
        let status = match csw.status {
            0 => CswStatus::Passed,
            1 => {
                self.stats.failed_status += 1;
                CswStatus::Failed
            }
            2 => {
                warn!("#{tag} {name}: CSW-Status 2 (Phase Error)");
                return Err(self.transport_failure(name, tag, BotError::PhaseError));
            }
            other => {
                let err = BotError::InvalidCsw(format!("Status {other}"));
                warn!("#{tag} {name}: {err}");
                return Err(self.transport_failure(name, tag, err));
            }
        };

        let duration = started.elapsed();
        let level = if status == CswStatus::Failed { Level::Debug.min(summary_level) } else { summary_level };
        log!(
            level,
            "#{tag} {name} ← {} Daten {transferred}/{expected} B, Residue {}, {:.2} ms",
            if status == CswStatus::Passed { "GOOD" } else { "CHECK CONDITION" },
            csw.residue,
            duration.as_secs_f64() * 1000.0
        );
        Ok(Completed { tag, status, transferred, residue: csw.residue, duration })
    }

    fn read_csw(&mut self, name: &str, tag: u32, timeout: Duration) -> Result<Csw, BotError> {
        let mut buf = [0u8; CSW_LEN];
        for attempt in 1..=2 {
            match self.io.bulk_in(self.ep.ep_in, &mut buf, timeout) {
                Ok(n) => {
                    trace!("#{tag} CSW {}", hex::bytes(&buf[..n]));
                    return match parse_csw(&buf[..n]) {
                        Ok(csw) => Ok(csw),
                        Err(detail) => {
                            warn!("#{tag} {name}: ungültiger CSW ({detail}): {}", hex::bytes(&buf[..n]));
                            Err(self.transport_failure(name, tag, BotError::InvalidCsw(detail)))
                        }
                    };
                }
                Err(UsbError::Stall) if attempt == 1 => {
                    debug!("#{tag} {name}: CSW mit STALL beantwortet → Clear Halt IN, zweiter Versuch");
                    self.stats.csw_stalls += 1;
                    self.clear_halt_logged(self.ep.ep_in);
                }
                Err(error) => {
                    warn!("#{tag} {name}: CSW-Empfang fehlgeschlagen (Versuch {attempt}): {error}");
                    return Err(self.transport_failure(name, tag, BotError::Usb { phase: Phase::Csw, error }));
                }
            }
        }
        unreachable!("Schleife endet immer mit return")
    }

    fn clear_halt_logged(&mut self, endpoint: u8) {
        if let Err(e) = self.io.clear_halt(endpoint) {
            warn!("Clear Halt auf 0x{endpoint:02X} fehlgeschlagen: {e}");
        }
    }

    fn transport_failure(&mut self, name: &str, tag: u32, err: BotError) -> BotError {
        self.stats.transport_errors += 1;
        if err.is_disconnected() {
            self.mark_gone(tag, name);
        } else if let Err(e) = self.reset_recovery(&format!("#{tag} {name}: {err}")) {
            warn!("#{tag} {name}: Reset Recovery fehlgeschlagen: {e}");
            if e == UsbError::Disconnected {
                self.mark_gone(tag, name);
                return BotError::Usb { phase: Phase::Cbw, error: UsbError::Disconnected };
            }
        }
        err
    }

    /// Closes the latch: the device is off the bus, nothing on this handle can work again.
    fn mark_gone(&mut self, tag: u32, name: &str) {
        if self.gone_at_tag.is_some() {
            return;
        }
        self.gone_at_tag = Some(tag);
        warn!(
            "#{tag} {name}: Gerät ist weg – keine Reset Recovery. Riegel zu: alle weiteren Kommandos schlagen sofort fehl. \
             Bilanz bis hierher: {} Kommandos, {} Transportfehler, {} Reset Recoveries, {:.1} MiB gelesen",
            self.stats.commands,
            self.stats.transport_errors,
            self.stats.reset_recoveries,
            self.stats.bytes_in as f64 / 1_048_576.0
        );
    }

    /// BOT §5.3.4: Bulk-Only Mass Storage Reset, then Clear Halt on both bulk endpoints.
    pub fn reset_recovery(&mut self, reason: &str) -> Result<(), UsbError> {
        self.stats.reset_recoveries += 1;
        warn!("Reset Recovery #{} wegen: {reason}", self.stats.reset_recoveries);
        let reset = self.io.control(REQ_TYPE_CLASS_INTERFACE_OUT, REQ_BULK_ONLY_RESET, 0, self.ep.interface as u16, &mut [], CONTROL_TIMEOUT);
        debug!("Bulk-Only Mass Storage Reset → {reset:?}");
        let halt_in = self.io.clear_halt(self.ep.ep_in);
        let halt_out = self.io.clear_halt(self.ep.ep_out);
        debug!("Clear Halt IN → {halt_in:?}, OUT → {halt_out:?}");
        for result in [reset.map(|_| ()), halt_in, halt_out] {
            if result == Err(UsbError::Disconnected) {
                return Err(UsbError::Disconnected);
            }
        }
        reset.map(|_| ()).and(halt_in).and(halt_out)
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! Scripted USB device for host tests: every call pops the next expected step.

    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::time::Duration;

    use super::super::{UsbError, UsbIo};

    #[derive(Debug)]
    pub enum Step {
        Out(Result<usize, UsbError>),
        In(Result<Vec<u8>, UsbError>),
        ClearHalt(u8),
        Control(Result<Vec<u8>, UsbError>),
    }

    #[derive(Default)]
    pub struct FakeUsb {
        pub steps: RefCell<VecDeque<Step>>,
        pub written: RefCell<Vec<Vec<u8>>>,
        pub ops: RefCell<Vec<String>>,
    }

    impl FakeUsb {
        pub fn new(steps: Vec<Step>) -> Self {
            FakeUsb { steps: RefCell::new(steps.into()), ..Default::default() }
        }

        fn next(&self, what: &str) -> Step {
            self.steps.borrow_mut().pop_front().unwrap_or_else(|| panic!("unerwarteter Aufruf {what}: Skript leer"))
        }

        pub fn remaining(&self) -> usize {
            self.steps.borrow().len()
        }
    }

    pub fn csw(tag: u32, residue: u32, status: u8) -> Vec<u8> {
        let mut v = b"USBS".to_vec();
        v.extend_from_slice(&tag.to_le_bytes());
        v.extend_from_slice(&residue.to_le_bytes());
        v.push(status);
        v
    }

    impl UsbIo for FakeUsb {
        fn bulk_out(&self, endpoint: u8, data: &[u8], _timeout: Duration) -> Result<usize, UsbError> {
            self.ops.borrow_mut().push(format!("out {endpoint:02X} {}", data.len()));
            self.written.borrow_mut().push(data.to_vec());
            match self.next("bulk_out") {
                Step::Out(r) => r,
                other => panic!("bulk_out, Skript erwartet {other:?}"),
            }
        }

        fn bulk_in(&self, endpoint: u8, buf: &mut [u8], _timeout: Duration) -> Result<usize, UsbError> {
            self.ops.borrow_mut().push(format!("in {endpoint:02X} {}", buf.len()));
            match self.next("bulk_in") {
                Step::In(Ok(data)) => {
                    let n = data.len().min(buf.len());
                    buf[..n].copy_from_slice(&data[..n]);
                    Ok(n)
                }
                Step::In(Err(e)) => Err(e),
                other => panic!("bulk_in, Skript erwartet {other:?}"),
            }
        }

        fn clear_halt(&self, endpoint: u8) -> Result<(), UsbError> {
            self.ops.borrow_mut().push(format!("clear_halt {endpoint:02X}"));
            match self.next("clear_halt") {
                Step::ClearHalt(ep) => {
                    assert_eq!(ep, endpoint, "Clear Halt auf falschem Endpoint");
                    Ok(())
                }
                other => panic!("clear_halt, Skript erwartet {other:?}"),
            }
        }

        fn control(&self, request_type: u8, request: u8, _value: u16, _index: u16, data: &mut [u8], _timeout: Duration) -> Result<usize, UsbError> {
            self.ops.borrow_mut().push(format!("control {request_type:02X} {request:02X}"));
            match self.next("control") {
                Step::Control(Ok(bytes)) => {
                    let n = bytes.len().min(data.len());
                    data[..n].copy_from_slice(&bytes[..n]);
                    Ok(n)
                }
                Step::Control(Err(e)) => Err(e),
                other => panic!("control, Skript erwartet {other:?}"),
            }
        }

        fn reset_port(&self) -> Result<(), UsbError> {
            self.ops.borrow_mut().push("reset_port".into());
            Ok(())
        }

        fn reclaim_interface(&self, interface: u8) -> Result<String, UsbError> {
            self.ops.borrow_mut().push(format!("reclaim {interface}"));
            Ok("fake".into())
        }

        fn describe(&self) -> String {
            "FakeUsb".into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakeUsb, Step, csw};
    use super::*;

    const EP: BotEndpoints = BotEndpoints { interface: 0, ep_in: 0x81, ep_out: 0x02, max_packet_in: 512, max_packet_out: 512 };
    const T: Duration = Duration::from_secs(1);
    const INQUIRY: [u8; 6] = [0x12, 0, 0, 0, 36, 0];

    fn recovery_steps() -> Vec<Step> {
        vec![Step::Control(Ok(vec![])), Step::ClearHalt(0x81), Step::ClearHalt(0x02)]
    }

    #[test]
    fn cbw_layout() {
        let cbw = build_cbw(0x11223344, 36, true, 0, &INQUIRY);
        assert_eq!(&cbw[0..4], b"USBC");
        assert_eq!(&cbw[4..8], &[0x44, 0x33, 0x22, 0x11]);
        assert_eq!(&cbw[8..12], &[36, 0, 0, 0]);
        assert_eq!(cbw[12], 0x80);
        assert_eq!(cbw[14], 6);
        assert_eq!(&cbw[15..21], &INQUIRY);
        assert!(cbw[21..].iter().all(|&b| b == 0));
    }

    #[test]
    fn good_command_with_data_in() {
        let fake = FakeUsb::new(vec![Step::Out(Ok(31)), Step::In(Ok(vec![5; 36])), Step::In(Ok(csw(1, 0, 0)))]);
        let mut bot = Bot::new(fake, EP);
        let mut buf = [0u8; 36];
        let done = bot.execute("INQUIRY", &INQUIRY, DataPhase::In(&mut buf), T, false).unwrap();
        assert_eq!(done.status, CswStatus::Passed);
        assert_eq!(done.transferred, 36);
        assert_eq!(buf, [5; 36]);
        assert_eq!(bot.io().remaining(), 0);
    }

    #[test]
    fn data_stall_clears_halt_then_reads_failed_csw() {
        let fake = FakeUsb::new(vec![Step::Out(Ok(31)), Step::In(Err(UsbError::Stall)), Step::ClearHalt(0x81), Step::In(Ok(csw(1, 36, 1)))]);
        let mut bot = Bot::new(fake, EP);
        let mut buf = [0u8; 36];
        let done = bot.execute("INQUIRY", &INQUIRY, DataPhase::In(&mut buf), T, false).unwrap();
        assert_eq!(done.status, CswStatus::Failed);
        assert_eq!(done.transferred, 0);
        assert_eq!(bot.stats().data_stalls, 1);
    }

    #[test]
    fn csw_stall_is_retried_once() {
        let fake = FakeUsb::new(vec![Step::Out(Ok(31)), Step::In(Err(UsbError::Stall)), Step::ClearHalt(0x81), Step::In(Ok(csw(1, 0, 0)))]);
        let mut bot = Bot::new(fake, EP);
        let done = bot.execute("TEST UNIT READY", &[0; 6], DataPhase::None, T, false).unwrap();
        assert_eq!(done.status, CswStatus::Passed);
        assert_eq!(bot.stats().csw_stalls, 1);
    }

    #[test]
    fn phase_error_triggers_reset_recovery() {
        let mut steps = vec![Step::Out(Ok(31)), Step::In(Ok(csw(1, 0, 2)))];
        steps.extend(recovery_steps());
        let mut bot = Bot::new(FakeUsb::new(steps), EP);
        let err = bot.execute("TEST UNIT READY", &[0; 6], DataPhase::None, T, false).unwrap_err();
        assert_eq!(err, BotError::PhaseError);
        assert_eq!(bot.stats().reset_recoveries, 1);
        assert_eq!(bot.io().ops.borrow()[2], "control 21 FF");
        assert_eq!(bot.io().remaining(), 0);
    }

    #[test]
    fn wrong_tag_is_invalid_and_recovers() {
        let mut steps = vec![Step::Out(Ok(31)), Step::In(Ok(csw(99, 0, 0)))];
        steps.extend(recovery_steps());
        let mut bot = Bot::new(FakeUsb::new(steps), EP);
        let err = bot.execute("TEST UNIT READY", &[0; 6], DataPhase::None, T, false).unwrap_err();
        assert!(matches!(err, BotError::InvalidCsw(_)));
        assert_eq!(bot.io().remaining(), 0);
    }

    #[test]
    fn csw_in_data_phase_is_recognised() {
        let fake = FakeUsb::new(vec![Step::Out(Ok(31)), Step::In(Ok(csw(1, 36, 1)))]);
        let mut bot = Bot::new(fake, EP);
        let mut buf = [0u8; 36];
        let done = bot.execute("INQUIRY", &INQUIRY, DataPhase::In(&mut buf), T, false).unwrap();
        assert_eq!(done.status, CswStatus::Failed);
        assert_eq!(bot.stats().early_csw, 1);
        assert_eq!(bot.io().remaining(), 0);
    }

    #[test]
    fn disconnect_skips_recovery() {
        let mut bot = Bot::new(FakeUsb::new(vec![Step::Out(Err(UsbError::Disconnected))]), EP);
        let err = bot.execute("TEST UNIT READY", &[0; 6], DataPhase::None, T, false).unwrap_err();
        assert!(err.is_disconnected());
        assert_eq!(bot.stats().reset_recoveries, 0);
    }

    #[test]
    fn latch_skips_every_command_after_a_disconnect() {
        // Only one scripted step: any further transfer would panic on an empty script, which is
        // exactly the point — the latch must not touch the device again (Phase 6.1).
        let mut bot = Bot::new(FakeUsb::new(vec![Step::Out(Err(UsbError::Disconnected))]), EP);
        assert!(!bot.is_gone());
        assert!(bot.execute("TEST UNIT READY", &[0; 6], DataPhase::None, T, false).unwrap_err().is_disconnected());
        assert!(bot.is_gone());
        for _ in 0..5 {
            let mut buf = [0u8; 36];
            let err = bot.execute("INQUIRY", &INQUIRY, DataPhase::In(&mut buf), T, false).unwrap_err();
            assert!(err.is_disconnected());
        }
        assert_eq!(bot.stats().skipped_after_gone, 5);
        assert_eq!(bot.stats().commands, 1, "nur das erste Kommando ging wirklich raus");
        assert_eq!(bot.io().remaining(), 0);
    }

    #[test]
    fn timeout_in_data_phase_recovers() {
        let mut steps = vec![Step::Out(Ok(31)), Step::In(Err(UsbError::Timeout))];
        steps.extend(recovery_steps());
        let mut bot = Bot::new(FakeUsb::new(steps), EP);
        let mut buf = [0u8; 36];
        let err = bot.execute("INQUIRY", &INQUIRY, DataPhase::In(&mut buf), T, false).unwrap_err();
        assert_eq!(err, BotError::Usb { phase: Phase::DataIn, error: UsbError::Timeout });
        assert_eq!(bot.stats().reset_recoveries, 1);
    }

    #[test]
    fn tags_increase_per_command() {
        let fake = FakeUsb::new(vec![Step::Out(Ok(31)), Step::In(Ok(csw(1, 0, 0))), Step::Out(Ok(31)), Step::In(Ok(csw(2, 0, 0)))]);
        let mut bot = Bot::new(fake, EP);
        assert_eq!(bot.execute("A", &[0; 6], DataPhase::None, T, true).unwrap().tag, 1);
        assert_eq!(bot.execute("B", &[0; 6], DataPhase::None, T, true).unwrap().tag, 2);
    }

    #[test]
    fn max_lun_stall_means_zero() {
        let mut bot = Bot::new(FakeUsb::new(vec![Step::Control(Err(UsbError::Stall))]), EP);
        assert_eq!(bot.get_max_lun(), Ok(0));
    }
}

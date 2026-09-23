//! Runs a burn: the profile's [`recipe`] step by step against a [`BurnDevice`], with the image
//! streamed through a read-ahead thread, IMMED commands polled to completion, a status line per
//! second and a "Brennbilanz" at the end, successful or not.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use log::{debug, info, warn};
use serde::Serialize;

use super::recipe::{self, CHUNK_SECTORS, FormatPlan, Profile, Step, TrackLayout, WriteParams, WriteType};
use super::{BurnDevice, WriteError, timeout};
use crate::drive::CmdError;
use crate::hex;
use crate::image::{ImageError, ImageSource, SECTOR};
use crate::scsi::{cdb, mmc};

/// libburn gives up on a drive that keeps saying "not ready, cause not reportable" after 5 s at
/// two polls per second (`spc.c: spc_wait_unit_attention`, "clueless" timeout) and treats it as
/// done. Counted in polls rather than seconds so it behaves the same at any poll interval.
const CLUELESS_POLLS: u32 = 11;

/// The drive fills its buffer first and only then spins up and calibrates – on the GP57ES40 with
/// a CD-R one WRITE took 7.8 s at LBA 224. Intervals before this much data are ramp-up and do
/// not count towards the minimum rate.
const RAMP_UP_SECTORS: u32 = 1024;

/// A single WRITE taking longer than this gets its own log line.
const SLOW_WRITE_MS: u64 = 1000;

/// Everything the user (or the test) chooses.
#[derive(Debug, Clone)]
pub struct BurnOptions {
    pub write_type: WriteType,
    /// Test Write: the laser stays off. Refused up front on the plus formats.
    pub simulate: bool,
    /// Close the session / finalize the disc at the end.
    pub finalize: bool,
    pub underrun_proof: bool,
    pub multi: bool,
    pub link_size: u8,
    /// TEST UNIT READY interval while an IMMED command runs; libburn polls twice a second.
    pub poll_interval: Duration,
    /// How often the status line (and the buffer fill level) is logged.
    pub stats_interval: Duration,
    /// Read-ahead queue in chunks of 64 KiB; 128 = 8 MiB as in the concept.
    pub queue_chunks: usize,
    /// Write speed in kB/s; `None` leaves the drive at its own choice (normally its maximum).
    pub write_kbps: Option<u32>,
    /// End LBA of the drive's write speed descriptor that `write_kbps` came from (0 = unknown).
    pub speed_end_lba: u32,
    pub sync_limit: Duration,
    pub close_limit: Duration,
    pub format_limit: Duration,
}

impl BurnOptions {
    pub fn for_profile(profile: Profile) -> BurnOptions {
        BurnOptions {
            write_type: profile.default_write_type(),
            simulate: false,
            finalize: true,
            underrun_proof: true,
            multi: false,
            link_size: 16,
            poll_interval: Duration::from_millis(500),
            stats_interval: Duration::from_secs(1),
            queue_chunks: 128,
            write_kbps: None,
            speed_end_lba: 0,
            sync_limit: timeout::AFTER_SYNC,
            close_limit: timeout::AFTER_CLOSE,
            format_limit: timeout::AFTER_FORMAT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BurnPhase {
    Prepare,
    Format,
    WriteParams,
    Reserve,
    Write,
    Sync,
    CloseTrack,
    CloseSession,
    Finalize,
    /// Reading the disc back and comparing (7.6), after the close chain.
    Verify,
    Done,
}

impl BurnPhase {
    pub fn text(self) -> &'static str {
        match self {
            BurnPhase::Prepare => "Vorbereitung",
            BurnPhase::Format => "Formatieren",
            BurnPhase::WriteParams => "Schreibparameter",
            BurnPhase::Reserve => "Track reservieren",
            BurnPhase::Write => "Schreiben",
            BurnPhase::Sync => "Puffer leeren",
            BurnPhase::CloseTrack => "Track schließen",
            BurnPhase::CloseSession => "Session schließen",
            BurnPhase::Finalize => "Disc finalisieren",
            BurnPhase::Verify => "Prüfen (zurücklesen und vergleichen)",
            BurnPhase::Done => "Fertig",
        }
    }
}

/// Handed to the progress callback: during writing once per stats interval, during IMMED waits
/// on every poll that brings news.
#[derive(Debug, Clone, Serialize)]
pub struct BurnProgress {
    pub phase: BurnPhase,
    pub done_sectors: u32,
    pub total_sectors: u32,
    /// Momentary rate over the last interval, kB/s (1000 bytes, like the drive's speeds).
    pub rate_kbps: u32,
    pub buffer_percent: Option<u8>,
    pub queue_chunks: usize,
    /// Progress of a running IMMED command from the drive's sense data.
    pub phase_percent: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepTiming {
    pub what: String,
    pub ms: u64,
}

/// The "Brennbilanz": written at the end of every burn, also a failed one.
#[derive(Debug, Clone, Serialize)]
pub struct BurnReport {
    pub device: String,
    pub profile: &'static str,
    pub write_type: WriteType,
    pub simulate: bool,
    pub image: String,
    pub layout: TrackLayout,
    /// Requested write speed, kB/s.
    pub write_kbps: Option<u32>,
    pub start_lba: u32,
    pub written_sectors: u32,
    pub write_commands: u32,
    pub duration_ms: u64,
    pub write_ms: u64,
    pub mean_kbps: u32,
    /// Mean rate after the ramp-up (the first [RAMP_UP_SECTORS]), which on a small image
    /// otherwise dominates `mean_kbps`: 6.7 MiB at 10x showed "543 kB/s" for a steady 1.5 MiB/s.
    pub steady_kbps: Option<u32>,
    /// How long the first [RAMP_UP_SECTORS] took: spin-up and laser calibration.
    pub ramp_up_ms: Option<u64>,
    /// Slowest full stats interval.
    pub min_kbps: Option<u32>,
    pub max_write_ms: u64,
    pub max_write_lba: u32,
    pub buffer_min_percent: Option<u8>,
    pub queue_min: Option<usize>,
    pub format: Option<&'static str>,
    pub steps: Vec<StepTiming>,
    pub error_code: Option<&'static str>,
    pub error: Option<String>,
    /// Read-back comparison after a real burn (7.6); filled in by the caller, not the burner.
    pub verify: Option<super::verify::VerifyReport>,
}

#[derive(Debug)]
pub struct BurnFailure {
    pub error: WriteError,
    /// Boxed: the report is large and the error path should not make every `Result` large.
    pub report: Box<BurnReport>,
}

pub struct Burner<'a, D: BurnDevice> {
    dev: &'a mut D,
    profile: Profile,
    opts: BurnOptions,
    progress: &'a mut dyn FnMut(&BurnProgress),
    cancel: &'a AtomicBool,
    report: BurnReport,
    last_track: u16,
    bg_format_status: u8,
    close_session_after: bool,
    started: Instant,
}

impl<'a, D: BurnDevice> Burner<'a, D> {
    /// Burns `image` onto the blank in `dev`. `progress` is called from this thread; `cancel` is
    /// honoured until the last WRITE – once the drive is closing the disc, stopping would only
    /// leave it half-closed, so from then on it is logged and ignored.
    pub fn burn<S: ImageSource>(
        dev: &'a mut D,
        profile: Profile,
        image: &mut S,
        opts: BurnOptions,
        progress: &'a mut dyn FnMut(&BurnProgress),
        cancel: &'a AtomicBool,
    ) -> Result<BurnReport, BurnFailure> {
        let layout = recipe::track_layout(profile, opts.write_type, image.sector_count());
        let report = BurnReport {
            device: dev.burn_label(),
            profile: profile.text(),
            write_type: opts.write_type,
            simulate: opts.simulate,
            image: image.describe(),
            layout,
            write_kbps: None,
            start_lba: 0,
            written_sectors: 0,
            write_commands: 0,
            duration_ms: 0,
            write_ms: 0,
            mean_kbps: 0,
            steady_kbps: None,
            ramp_up_ms: None,
            min_kbps: None,
            max_write_ms: 0,
            max_write_lba: 0,
            buffer_min_percent: None,
            queue_min: None,
            format: None,
            steps: Vec::new(),
            error_code: None,
            error: None,
            verify: None,
        };
        let mut b = Burner { dev, profile, opts, progress, cancel, report, last_track: 1, bg_format_status: 3, close_session_after: false, started: Instant::now() };
        let result = b.run(image);
        b.report.duration_ms = b.started.elapsed().as_millis() as u64;
        match result {
            Ok(()) => {
                b.log_report("erfolgreich");
                (b.progress)(&BurnProgress {
                    phase: BurnPhase::Done,
                    done_sectors: b.report.written_sectors,
                    total_sectors: layout.write_sectors,
                    rate_kbps: 0,
                    buffer_percent: None,
                    queue_chunks: 0,
                    phase_percent: None,
                });
                Ok(b.report)
            }
            Err(error) => {
                warn!("Brand fehlgeschlagen: {error}");
                warn!("Klartext: {} [{}]", error.hint(), error.code());
                b.report.error_code = Some(error.code());
                b.report.error = Some(error.hint());
                b.log_report(if matches!(error, WriteError::Aborted { .. }) { "abgebrochen" } else { "FEHLGESCHLAGEN" });
                Err(BurnFailure { error, report: Box::new(b.report) })
            }
        }
    }

    fn run<S: ImageSource>(&mut self, image: &mut S) -> Result<(), WriteError> {
        let l = self.report.layout;
        let mode = if self.opts.simulate { "SIMULATION (Test-Write, der Laser bleibt aus)" } else { "ECHT – der Rohling wird beschrieben" };
        info!("=== BRENNEN: {} auf {}, {mode} ===", self.profile.text(), self.report.device);
        info!("Quelle: {}", self.report.image);
        info!(
            "Optionen: {:?}, abschließen={}, BUFE={}, Multisession={}, Link-Size {}, Vorauslesen {} × 64 KiB",
            self.opts.write_type, self.opts.finalize, self.opts.underrun_proof, self.opts.multi, self.opts.link_size, self.opts.queue_chunks
        );
        info!(
            "Tracklayout: {} Sektoren aus dem Image, {} geschrieben ({} Füllsektoren), Reservierung {}",
            l.image_sectors,
            l.write_sectors,
            l.padding(),
            l.reserve.map(|r| format!("{r} Sektoren")).unwrap_or_else(|| "keine".into())
        );

        if self.opts.simulate && !self.profile.can_simulate() {
            return Err(WriteError::Unsupported(format!("{} kennt keinen Simulationsmodus – Probelauf nur auf DVD-R/-RW oder CD.", self.profile.text())));
        }
        if l.image_sectors == 0 {
            return Err(WriteError::Unsupported("Das Image ist leer.".into()));
        }

        self.prepare()?;
        self.set_speed()?;
        let steps = recipe::recipe(self.profile, self.opts.write_type, self.opts.finalize);
        info!("Ablauf: {steps:?}");
        let mut closed_session = false;
        for step in steps {
            match step {
                Step::FormatUnit { .. } => self.format()?,
                Step::SelectWriteParams => self.select_write_params()?,
                Step::ReadNwa => self.read_nwa()?,
                Step::ReserveTrack => self.reserve()?,
                Step::WriteData => self.write_data(image)?,
                Step::SyncCache => self.timed("SYNCHRONIZE CACHE", BurnPhase::Sync, self.opts.sync_limit, |d| d.sync_cache())?,
                Step::Close { func, track } => {
                    closed_session |= func != 0b001;
                    self.close(func, track)?;
                }
            }
        }
        if self.close_session_after && !closed_session {
            info!("Formatierung lief vor dem Schreiben → Session wird geschlossen, damit sie sauber endet");
            self.close(0b010, 0)?;
        }
        Ok(())
    }

    /// DISC INFORMATION: last track (for the NWA) and background format state, plus a refusal of
    /// a sequential disc that is already closed.
    fn prepare(&mut self) -> Result<(), WriteError> {
        self.phase(BurnPhase::Prepare, None);
        let raw = self.dev.disc_info().map_err(|error| WriteError::Command { what: "READ DISC INFORMATION", lba: None, error })?;
        info!("DISC INFORMATION: {}", hex::bytes(&raw));
        let di = mmc::parse_disc_info(&raw).ok_or_else(|| WriteError::Unparsable { what: "READ DISC INFORMATION", raw: hex::bytes(&raw) })?;
        info!(
            "Disc: {}, letzte Session {}, löschbar={}, letzter Track {}, Hintergrundformat {}",
            di.disc_status, di.last_session_state, di.erasable, di.last_track, di.bg_format_status
        );
        self.last_track = di.last_track;
        self.bg_format_status = di.bg_format_status;
        let random = matches!(self.profile, Profile::DvdPlusRw | Profile::DvdMinusRwRestricted);
        if !random && di.status_code == 2 {
            return Err(WriteError::NotWritable("die Disc ist bereits abgeschlossen".into()));
        }
        if !random && di.status_code == 1 {
            warn!("Disc ist nicht leer (appendable) – es wird hinter dem Vorhandenen weitergeschrieben");
        }
        Ok(())
    }

    /// Write speed before anything else touches the disc, as libburn does. A refusal is not an
    /// error – the drive then writes at its own pace, and the status line shows which.
    fn set_speed(&mut self) -> Result<(), WriteError> {
        let Some(kbps) = self.opts.write_kbps else {
            info!("Schreibtempo: keine Vorgabe, das Laufwerk wählt selbst");
            return Ok(());
        };
        let one_x = mmc::one_x_kbps(self.profile.code());
        let label = format!("{:.1}x ({kbps} kB/s)", kbps as f32 / one_x);
        match self.dev.set_write_speed(Some(kbps), self.opts.speed_end_lba, self.profile.is_cd()) {
            Ok(()) => info!("Schreibtempo gesetzt: {label}"),
            Err(e) if e.is_disconnected() => return Err(WriteError::Command { what: "Schreibtempo setzen", lba: None, error: e }),
            Err(e) => warn!("Schreibtempo {label} abgelehnt ({e}) – das Laufwerk schreibt mit eigener Geschwindigkeit"),
        }
        self.report.write_kbps = Some(kbps);
        Ok(())
    }

    fn format(&mut self) -> Result<(), WriteError> {
        self.phase(BurnPhase::Format, None);
        let plan: FormatPlan = match self.profile {
            Profile::DvdPlusRw => recipe::plus_rw_format(self.bg_format_status),
            Profile::DvdMinusRwRestricted => {
                let (current, grow) = match self.dev.format_capacities() {
                    Ok(raw) => {
                        info!("FORMAT CAPACITIES: {}", hex::bytes(&raw));
                        match mmc::parse_format_capacities(&raw) {
                            Some(c) => (Some(c.descriptor_type), c.formattable.iter().find(|f| f.format_type == 0x13).map(|f| f.blocks)),
                            None => (None, None),
                        }
                    }
                    Err(e) => {
                        warn!("READ FORMAT CAPACITIES fehlgeschlagen ({e}) – Zustand unklar");
                        (None, None)
                    }
                };
                recipe::minus_rw_quick_grow(current, grow)
            }
            other => {
                warn!("FORMAT UNIT im Rezept für {} – unerwartet, übersprungen", other.text());
                return Ok(());
            }
        };
        info!("Formatieren: {}", plan.why);
        self.report.format = Some(plan.why);
        let Some(req) = plan.request else {
            self.close_session_after = plan.close_session_after;
            return Ok(());
        };
        let params = cdb::format_parameter_list(req.format_type, req.blocks, req.type_param, true, false);
        let started = Instant::now();
        match self.dev.format_unit(&params, false) {
            Ok(()) => {}
            Err(e) if req.tolerate_failure && !e.is_disconnected() => {
                warn!("FORMAT UNIT abgelehnt ({e}) – toleriert, es wird ohne Formatierung geschrieben");
                return Ok(());
            }
            Err(error) => return Err(WriteError::Command { what: "FORMAT UNIT", lba: None, error }),
        }
        // libburn waits a second here ("a little race condition"), then polls, then syncs.
        thread::sleep(self.opts.poll_interval * 2);
        self.wait_ready("FORMAT UNIT", BurnPhase::Format, self.opts.format_limit)?;
        self.step_done("FORMAT UNIT", started);
        self.timed("SYNCHRONIZE CACHE nach FORMAT", BurnPhase::Format, self.opts.sync_limit, |d| d.sync_cache())?;
        self.close_session_after = plan.close_session_after;
        Ok(())
    }

    /// MODE SENSE → MODE SELECT → MODE SENSE, both pages as hex in the log. The second read is
    /// not decoration: a drive that took the page but dropped the Test Write bit would burn for
    /// real while we think it simulates. That is checked here, before the first WRITE.
    fn select_write_params(&mut self) -> Result<(), WriteError> {
        self.phase(BurnPhase::WriteParams, None);
        let started = Instant::now();
        let before = self.dev.read_write_params().map_err(|error| WriteError::Command { what: "MODE SENSE(10) Seite 05", lba: None, error })?;
        info!("Seite 05 vorher: {}", hex::bytes(&before));
        let page_len = match mmc::parse_write_parameters_page(&before) {
            Some(p) => p.page_len,
            None => return Err(WriteError::Unparsable { what: "MODE SENSE(10) Seite 05", raw: hex::bytes(&before) }),
        };
        let params = WriteParams { underrun_proof: self.opts.underrun_proof, simulate: self.opts.simulate, multi: self.opts.multi, link_size: self.opts.link_size };
        let Some(page) = recipe::mode_page_5(self.profile, self.opts.write_type, &params, page_len) else {
            return Ok(());
        };
        let mut list = vec![0u8; 8];
        list.extend_from_slice(&page);
        self.dev.select_write_params(&list).map_err(|error| WriteError::Command { what: "MODE SELECT(10)", lba: None, error })?;

        let after = self.dev.read_write_params().map_err(|error| WriteError::Command { what: "MODE SENSE(10) Seite 05", lba: None, error })?;
        info!("Seite 05 nachher: {}", hex::bytes(&after));
        let p = mmc::parse_write_parameters_page(&after).ok_or_else(|| WriteError::Unparsable { what: "MODE SENSE(10) Seite 05", raw: hex::bytes(&after) })?;
        info!("Laufwerk hat übernommen: Write Type {}, Test-Write {}, BUFE {}, Track Mode {}, Data Block Type {}", p.write_type, p.test_write, p.underrun_proof, p.track_mode, p.data_block_type);
        if p.test_write != self.opts.simulate {
            if self.opts.simulate {
                warn!("Test-Write angefordert, aber NICHT übernommen – Abbruch vor dem ersten WRITE");
                return Err(WriteError::SimulationRefused { page: hex::bytes(&after) });
            }
            // Asked for a real burn, but the drive simulates: nothing gets damaged, but nothing
            // gets burned either. Refuse just as clearly.
            return Err(WriteError::Unsupported("Das Laufwerk bleibt im Simulationsmodus, obwohl echt gebrannt werden soll.".into()));
        }
        if self.opts.simulate {
            info!("Test-Write aktiv (es wird nicht wirklich geschrieben)");
        }
        if p.write_type != page[2] & 0x0F {
            warn!("Write Type {} angefordert, Laufwerk meldet {}", page[2] & 0x0F, p.write_type);
        }
        self.step_done("Schreibparameter", started);
        Ok(())
    }

    fn read_nwa(&mut self) -> Result<(), WriteError> {
        let track = recipe::nwa_track(self.profile, self.last_track);
        let raw = self.dev.track_info(track).map_err(|error| WriteError::Command { what: "READ TRACK INFORMATION", lba: None, error })?;
        info!("TRACK INFORMATION (Track {track}): {}", hex::bytes(&raw));
        let ti = mmc::parse_track_info(&raw).ok_or_else(|| WriteError::Unparsable { what: "READ TRACK INFORMATION", raw: hex::bytes(&raw) })?;
        info!("Track {}: NWA {} (gültig={}), frei {}, leer={}, beschädigt={}", ti.track, ti.next_writable, ti.nwa_valid, ti.free_blocks, ti.blank, ti.damage);
        if ti.damage {
            return Err(WriteError::NotWritable("der Track ist als beschädigt markiert (unvollständiger Schreibvorgang)".into()));
        }
        if !ti.nwa_valid {
            return Err(WriteError::NotWritable("das Laufwerk meldet keine gültige Schreibposition".into()));
        }
        let needed = self.report.layout.write_sectors;
        if needed > ti.free_blocks {
            return Err(WriteError::NoSpace { needed, free: ti.free_blocks });
        }
        self.report.start_lba = ti.next_writable;
        info!("Schreibstart bei LBA {}, {} von {} freien Sektoren werden belegt", ti.next_writable, needed, ti.free_blocks);
        Ok(())
    }

    fn reserve(&mut self) -> Result<(), WriteError> {
        let Some(blocks) = self.report.layout.reserve else { return Ok(()) };
        self.phase(BurnPhase::Reserve, None);
        let started = Instant::now();
        self.dev.reserve_track(blocks).map_err(|error| WriteError::Command { what: "RESERVE TRACK", lba: None, error })?;
        self.step_done("RESERVE TRACK", started);
        Ok(())
    }

    fn close(&mut self, func: u8, track: u16) -> Result<(), WriteError> {
        let (what, phase) = match func {
            0b001 => ("CLOSE TRACK", BurnPhase::CloseTrack),
            0b010 => ("CLOSE SESSION", BurnPhase::CloseSession),
            _ => ("FINALISIEREN", BurnPhase::Finalize),
        };
        let label = format!("{what} (Func {func}, Track {track})");
        info!("{label} …");
        let started = Instant::now();
        self.dev.close(func, track).map_err(|error| WriteError::Command { what: "CLOSE TRACK/SESSION", lba: None, error })?;
        self.wait_ready(what, phase, self.opts.close_limit)?;
        info!("{label} ok nach {:.1} s", started.elapsed().as_secs_f32());
        self.step_done(&label, started);
        Ok(())
    }

    /// One IMMED command plus waiting for it.
    fn timed(&mut self, what: &'static str, phase: BurnPhase, limit: Duration, cmd: impl FnOnce(&mut D) -> Result<(), CmdError>) -> Result<(), WriteError> {
        self.phase(phase, None);
        let started = Instant::now();
        cmd(self.dev).map_err(|error| WriteError::Command { what, lba: None, error })?;
        self.wait_ready(what, phase, limit)?;
        self.step_done(what, started);
        Ok(())
    }

    /// TEST UNIT READY until the drive is done, following `spc.c: spc_wait_unit_attention`:
    /// 2/04/xx = still working (keep polling, report the sense progress), except 04/02 and 04/03
    /// (it wants something from us – error) and 04/00 for longer than [`CLUELESS_POLLS`] (a drive
    /// or bridge that cannot tell – take it as done); 2/3A (no medium) counts as done as in
    /// libburn; 6/28 (medium changed notice) = poll again; anything else is an error.
    fn wait_ready(&mut self, what: &'static str, phase: BurnPhase, limit: Duration) -> Result<(), WriteError> {
        let started = Instant::now();
        let mut polls = 0u32;
        let mut clueless = 0u32;
        let mut last_logged = Instant::now();
        let mut last_percent = -100.0f32;
        loop {
            polls += 1;
            match self.dev.test_unit_ready() {
                Ok(()) => {
                    debug!("{what}: bereit nach {:.1} s ({polls} Abfragen)", started.elapsed().as_secs_f32());
                    return Ok(());
                }
                Err(CmdError::Check(Some(s))) if s.key == 0x2 && s.asc == 0x04 => match s.ascq {
                    0x02 | 0x03 => return Err(WriteError::Command { what, lba: None, error: CmdError::Check(Some(s)) }),
                    0x00 => {
                        clueless += 1;
                        if clueless > CLUELESS_POLLS {
                            info!("{what}: Laufwerk meldet nur „nicht bereit, Ursache unbekannt“ – nach {clueless} Abfragen als fertig gewertet (wie libburn)");
                            return Ok(());
                        }
                    }
                    _ => {
                        let percent = s.progress_percent();
                        let p = percent.unwrap_or(-1.0);
                        if p - last_percent >= 10.0 || last_logged.elapsed() >= Duration::from_secs(10) {
                            match percent {
                                Some(p) => info!("{what}: läuft, {p:.1} % nach {:.0} s", started.elapsed().as_secs_f32()),
                                None => info!("{what}: läuft seit {:.0} s ({})", started.elapsed().as_secs_f32(), s.describe()),
                            }
                            last_percent = p;
                            last_logged = Instant::now();
                        }
                        self.phase(phase, percent);
                    }
                },
                Err(CmdError::Check(Some(s))) if s.key == 0x2 && s.asc == 0x3A => {
                    warn!("{what}: Laufwerk meldet kein Medium ({}) – libburn wertet das als fertig", s.describe());
                    return Ok(());
                }
                Err(CmdError::Check(Some(s))) if s.key == 0x6 && s.asc == 0x28 => {
                    info!("{what}: Medienwechsel-Hinweis ({}) – weiter abfragen", s.describe());
                }
                Err(error) => return Err(WriteError::Command { what, lba: None, error }),
            }
            if started.elapsed() > limit {
                return Err(WriteError::Timeout { what, after: limit });
            }
            thread::sleep(self.opts.poll_interval);
        }
    }

    /// The data: a read-ahead thread fills a bounded queue with 64 KiB chunks (last one padded
    /// with zeros per the layout), this thread writes them in order.
    fn write_data<S: ImageSource>(&mut self, image: &mut S) -> Result<(), WriteError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(WriteError::Aborted { lba: self.report.start_lba });
        }
        self.phase(BurnPhase::Write, None);
        let layout = self.report.layout;
        let (tx, rx) = sync_channel::<Result<Vec<u8>, ImageError>>(self.opts.queue_chunks.max(1));
        let queued = AtomicUsize::new(0);
        let stop = AtomicBool::new(false);
        let started = Instant::now();
        let result = thread::scope(|scope| {
            let reader = thread::Builder::new()
                .name("brenn-vorauslesen".into())
                .spawn_scoped(scope, || read_ahead(image, layout, tx, &queued, &stop))
                .expect("Vorauslese-Thread lässt sich nicht starten");
            let result = self.write_loop(&rx, &queued);
            stop.store(true, Ordering::Relaxed);
            drop(rx);
            if reader.join().is_err() {
                warn!("Vorauslese-Thread ist abgestürzt");
            }
            result
        });
        self.report.write_ms = started.elapsed().as_millis() as u64;
        let bytes = u64::from(self.report.written_sectors) * SECTOR as u64;
        self.report.mean_kbps = (bytes / self.report.write_ms.max(1)) as u32;
        self.step_done("Schreiben", started);
        match result {
            Err(WriteError::Aborted { lba }) => {
                // Push out what the drive already holds, but do not close anything: the user
                // stopped, the disc stays as open as it is.
                warn!("Abbruch durch den Nutzer bei LBA {lba} – Puffer wird noch geleert, nichts wird abgeschlossen");
                if let Err(e) = self.timed("SYNCHRONIZE CACHE nach Abbruch", BurnPhase::Sync, self.opts.sync_limit, |d| d.sync_cache()) {
                    warn!("SYNCHRONIZE CACHE nach Abbruch fehlgeschlagen: {e}");
                }
                Err(WriteError::Aborted { lba })
            }
            other => other,
        }
    }

    fn write_loop(&mut self, rx: &Receiver<Result<Vec<u8>, ImageError>>, queued: &AtomicUsize) -> Result<(), WriteError> {
        let total = self.report.layout.write_sectors;
        let start = self.report.start_lba;
        // The rate measured here is user data, so the multiplier needs the user-data 1x (153.6
        // kB/s on CD), not the raw-frame 1x the drive's speed list uses.
        let one_x = mmc::user_data_one_x_kbps(self.profile.code());
        let begun = Instant::now();
        let mut tick = Instant::now();
        let mut tick_sectors = 0u32;
        let mut done = 0u32;
        let mut ramped: Option<(Instant, u32)> = None;
        while done < total {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(WriteError::Aborted { lba: start + done });
            }
            let chunk = match rx.recv() {
                Ok(Ok(chunk)) => chunk,
                Ok(Err(e)) => return Err(WriteError::Source(e)),
                Err(_) => return Err(WriteError::Source(ImageError::Io { lba: done, detail: "Vorauslesen endete vorzeitig".into() })),
            };
            queued.fetch_sub(1, Ordering::Relaxed);
            let lba = start + done;
            let t = Instant::now();
            self.dev.write(lba, &chunk).map_err(|error| WriteError::Command { what: "WRITE(10)", lba: Some(lba), error })?;
            let ms = t.elapsed().as_millis() as u64;
            if ms > SLOW_WRITE_MS {
                let why = if done < RAMP_UP_SECTORS { "Laufwerk läuft an / kalibriert die Laserleistung" } else { "Laufwerk hat angehalten" };
                info!("WRITE bei LBA {lba} dauerte {:.1} s – {why}", ms as f64 / 1000.0);
            }
            if ms > self.report.max_write_ms {
                self.report.max_write_ms = ms;
                self.report.max_write_lba = lba;
            }
            self.report.write_commands += 1;
            done += (chunk.len() / SECTOR) as u32;
            self.report.written_sectors = done;
            if ramped.is_none() && done >= RAMP_UP_SECTORS.min(total) {
                ramped = Some((Instant::now(), done));
                self.report.ramp_up_ms = Some(begun.elapsed().as_millis() as u64);
            }

            if tick.elapsed() >= self.opts.stats_interval || done == total {
                let secs = tick.elapsed().as_secs_f64().max(1e-6);
                let rate = ((done - tick_sectors) as f64 * SECTOR as f64 / 1000.0 / secs) as u32;
                let mean = (done as f64 * SECTOR as f64 / 1000.0 / begun.elapsed().as_secs_f64().max(1e-6)) as u32;
                // Only full intervals after the ramp-up count for the minimum; the tail is always
                // short, and the start is the drive spinning up.
                if done < total && tick_sectors >= RAMP_UP_SECTORS {
                    self.report.min_kbps = Some(self.report.min_kbps.map_or(rate, |m| m.min(rate)));
                }
                let buffer = self.buffer_percent();
                if let Some(b) = buffer {
                    self.report.buffer_min_percent = Some(self.report.buffer_min_percent.map_or(b, |m| m.min(b)));
                }
                // The counter includes the chunk the reader holds while blocked in `send`.
                let q = queued.load(Ordering::Relaxed).min(self.opts.queue_chunks);
                if done < total {
                    self.report.queue_min = Some(self.report.queue_min.map_or(q, |m| m.min(q)));
                }
                info!(
                    "LBA {}/{} ({:.1} %), {:.2} MiB/s momentan ({:.1}x), {:.2} MiB/s mittel, Puffer {}, Warteschlange {q}/{}",
                    done,
                    total,
                    done as f64 * 100.0 / total as f64,
                    rate as f64 * 1000.0 / 1048576.0,
                    rate as f64 / one_x,
                    mean as f64 * 1000.0 / 1048576.0,
                    buffer.map(|b| format!("{b} %")).unwrap_or_else(|| "?".into()),
                    self.opts.queue_chunks
                );
                (self.progress)(&BurnProgress { phase: BurnPhase::Write, done_sectors: done, total_sectors: total, rate_kbps: rate, buffer_percent: buffer, queue_chunks: q, phase_percent: None });
                tick = Instant::now();
                tick_sectors = done;
            }
        }
        if let Some((at, from)) = ramped
            && done > from
        {
            let secs = at.elapsed().as_secs_f64().max(1e-6);
            self.report.steady_kbps = Some(((done - from) as f64 * SECTOR as f64 / 1000.0 / secs) as u32);
        }
        info!(
            "Alle {total} Sektoren geschrieben ({} WRITE-Kommandos), größte Einzeldauer {} ms, Anlauf {}, danach {}",
            self.report.write_commands,
            self.report.max_write_ms,
            self.report.ramp_up_ms.map(|m| format!("{:.1} s", m as f64 / 1000.0)).unwrap_or_else(|| "–".into()),
            self.report.steady_kbps.map(|k| format!("{k} kB/s")).unwrap_or_else(|| "–".into())
        );
        Ok(())
    }

    fn buffer_percent(&mut self) -> Option<u8> {
        match self.dev.buffer_capacity() {
            Ok(raw) => mmc::parse_buffer_capacity(&raw).map(|b| b.fill_percent()),
            Err(e) => {
                debug!("READ BUFFER CAPACITY fehlgeschlagen: {e}");
                None
            }
        }
    }

    fn phase(&mut self, phase: BurnPhase, percent: Option<f32>) {
        if percent.is_none() {
            info!("Phase: {}", phase.text());
        }
        (self.progress)(&BurnProgress {
            phase,
            done_sectors: self.report.written_sectors,
            total_sectors: self.report.layout.write_sectors,
            rate_kbps: 0,
            buffer_percent: None,
            queue_chunks: 0,
            phase_percent: percent,
        });
    }

    fn step_done(&mut self, what: &str, started: Instant) {
        self.report.steps.push(StepTiming { what: what.to_string(), ms: started.elapsed().as_millis() as u64 });
    }

    fn log_report(&self, outcome: &str) {
        let r = &self.report;
        info!("=== BRENNBILANZ: {outcome} ===");
        info!(
            "Gerät {}, Rohling {}, {:?}, {}, Schreibtempo {}",
            r.device,
            r.profile,
            r.write_type,
            if r.simulate { "Simulation" } else { "echt" },
            r.write_kbps.map(|k| format!("{k} kB/s")).unwrap_or_else(|| "Laufwerkswahl".into())
        );
        info!("Quelle: {}", r.image);
        info!(
            "Sektoren: {} geschrieben von {} ({} aus dem Image, {} Füllsektoren), Start-LBA {}, {} WRITE-Kommandos",
            r.written_sectors,
            r.layout.write_sectors,
            r.layout.image_sectors,
            r.layout.padding(),
            r.start_lba,
            r.write_commands
        );
        info!(
            "Dauer gesamt {:.1} s, Schreiben {:.1} s (davon Anlauf {}), Rate mittel {} kB/s, ohne Anlauf {}, minimal {} (ohne Anlauf), größte WRITE-Dauer {} ms bei LBA {}",
            r.duration_ms as f64 / 1000.0,
            r.write_ms as f64 / 1000.0,
            r.ramp_up_ms.map(|m| format!("{:.1} s", m as f64 / 1000.0)).unwrap_or_else(|| "–".into()),
            r.mean_kbps,
            r.steady_kbps.map(|k| format!("{k} kB/s")).unwrap_or_else(|| "–".into()),
            r.min_kbps.map(|m| format!("{m} kB/s")).unwrap_or_else(|| "–".into()),
            r.max_write_ms,
            r.max_write_lba
        );
        info!(
            "Laufwerkspuffer-Tiefstand {}, Warteschlangen-Tiefstand {}",
            r.buffer_min_percent.map(|b| format!("{b} %")).unwrap_or_else(|| "–".into()),
            r.queue_min.map(|q| q.to_string()).unwrap_or_else(|| "–".into())
        );
        if let Some(f) = r.format {
            info!("Formatierung: {f}");
        }
        for s in &r.steps {
            info!("  Schritt {}: {} ms", s.what, s.ms);
        }
        if let Some(e) = &r.error {
            warn!("Fehler [{}]: {e}", r.error_code.unwrap_or("?"));
        }
    }
}

/// The read-ahead thread: image sectors in chunks, zero padding after the image's end.
fn read_ahead<S: ImageSource>(image: &mut S, layout: TrackLayout, tx: SyncSender<Result<Vec<u8>, ImageError>>, queued: &AtomicUsize, stop: &AtomicBool) {
    let started = Instant::now();
    let mut read_time = Duration::ZERO;
    let mut wait_time = Duration::ZERO;
    let mut chunks = 0u32;
    let mut lba = 0u32;
    while lba < layout.write_sectors && !stop.load(Ordering::Relaxed) {
        let n = CHUNK_SECTORS.min(layout.write_sectors - lba);
        let mut buf = vec![0u8; n as usize * SECTOR];
        if lba < layout.image_sectors {
            let from_image = n.min(layout.image_sectors - lba);
            let t = Instant::now();
            let result = image.read_image(lba, from_image, &mut buf[..from_image as usize * SECTOR]);
            read_time += t.elapsed();
            if let Err(e) = result {
                warn!("Vorauslesen: {e}");
                let _ = tx.send(Err(e));
                return;
            }
        }
        queued.fetch_add(1, Ordering::Relaxed);
        let t = Instant::now();
        if tx.send(Ok(buf)).is_err() {
            // The writer stopped (error or cancel); nothing more to do.
            queued.fetch_sub(1, Ordering::Relaxed);
            debug!("Vorauslesen: Schreiber hat aufgehört, Ende bei LBA {lba}");
            return;
        }
        wait_time += t.elapsed();
        chunks += 1;
        lba += n;
    }
    info!(
        "Vorauslesen fertig: {chunks} Chunks in {:.1} s, davon Quelle lesen {:.1} s, Warten auf Platz in der Warteschlange {:.1} s",
        started.elapsed().as_secs_f32(),
        read_time.as_secs_f32(),
        wait_time.as_secs_f32()
    );
}

#[cfg(test)]
mod tests;

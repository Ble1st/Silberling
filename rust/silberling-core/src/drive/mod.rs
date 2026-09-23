//! The optical drive as the app sees it: identification, live tray/medium status, eject/load
//! and a diagnose dump. Sits on [Bot] and adds the SCSI rules on top of BOT: fetch sense data
//! after every CHECK CONDITION, retry commands swallowed by a pending UNIT ATTENTION, and turn
//! sense codes into plain text.

pub mod css_cmd;
pub mod medium;
mod diagnose;
mod read;
mod write;
pub mod speed;

pub use read::ReadStats;

use std::time::{Duration, Instant};

use log::{Level, debug, info, log, warn};
use serde::Serialize;

use crate::scsi::cdb;
use crate::scsi::mmc::{self, CapabilitiesPage, Configuration, Inquiry, RemovableMedium};
use crate::scsi::sense::Sense;
use crate::usb::UsbIo;
use crate::usb::bot::{Bot, BotEndpoints, BotError, CswStatus, DataPhase};

const T_SHORT: Duration = Duration::from_secs(5);
const T_NORMAL: Duration = Duration::from_secs(10);
/// Tray motion with Immed=0: the CSW only arrives once the tray has moved.
const T_MECHANICAL: Duration = Duration::from_secs(30);
/// A command swallowed by UNIT ATTENTION was not executed; retry up to this many times.
const UNIT_ATTENTION_RETRIES: usize = 3;

#[derive(Debug, Clone)]
pub enum CmdError {
    Transport(BotError),
    /// CHECK CONDITION; `None` if REQUEST SENSE itself failed.
    Check(Option<Sense>),
}

impl CmdError {
    pub fn is_disconnected(&self) -> bool {
        matches!(self, CmdError::Transport(e) if e.is_disconnected())
    }

    pub fn sense(&self) -> Option<&Sense> {
        match self {
            CmdError::Check(Some(s)) => Some(s),
            _ => None,
        }
    }

    /// German one-liner for the UI.
    pub fn hint(&self) -> String {
        match self {
            CmdError::Transport(e) if e.is_disconnected() => "Laufwerk wurde getrennt".into(),
            CmdError::Transport(e) => format!("USB-Übertragungsfehler: {e}"),
            CmdError::Check(Some(s)) => format!("{} ({:X}/{:02X}/{:02X})", s.hint(), s.key, s.asc, s.ascq),
            CmdError::Check(None) => "Befehl fehlgeschlagen, Fehlerdetails nicht abrufbar".into(),
        }
    }
}

impl std::fmt::Display for CmdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CmdError::Transport(e) => write!(f, "Transport: {e}"),
            CmdError::Check(Some(s)) => write!(f, "CHECK CONDITION {}", s.describe()),
            CmdError::Check(None) => write!(f, "CHECK CONDITION, REQUEST SENSE fehlgeschlagen"),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DriveInfo {
    pub label: String,
    pub usb: String,
    pub endpoints: BotEndpoints,
    pub max_lun: u8,
    pub inquiry: Inquiry,
    pub configuration: Option<Configuration>,
    pub capabilities: Option<CapabilitiesPage>,
    pub removable: Option<RemovableMedium>,
    /// `Some(true)` if feature 0x0003 has the (MMC-6) Load bit, otherwise unknown.
    pub can_load: Option<bool>,
    pub can_eject: Option<bool>,
    pub mechanism: String,
    /// Label/value rows for the UI.
    pub rows: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tray {
    Open,
    Closed,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Medium {
    Present,
    Absent,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DriveStatus {
    pub tray: Tray,
    pub medium: Medium,
    pub ready: bool,
    /// German readiness text ("bereit", "Kein Medium, Schublade offen", …).
    pub readiness: String,
    pub profile: Option<u16>,
    pub profile_name: Option<String>,
    /// Media event reported by GESN in this poll, if any.
    pub event: Option<String>,
    pub sense: Option<String>,
    pub source: String,
}

impl DriveStatus {
    fn same_state(&self, other: &DriveStatus) -> bool {
        self.tray == other.tray && self.medium == other.medium && self.ready == other.ready && self.readiness == other.readiness && self.profile == other.profile
    }

    fn short(&self) -> String {
        format!(
            "Schublade {:?}, Medium {:?}, {}{}",
            self.tray,
            self.medium,
            self.readiness,
            self.profile_name.as_deref().map(|p| format!(", Profil {p}")).unwrap_or_default()
        )
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ActionReport {
    pub ok: bool,
    pub message: String,
    pub steps: Vec<String>,
    pub duration_ms: u64,
    pub status: Option<DriveStatus>,
    pub disconnected: bool,
}

pub(crate) enum Readiness {
    Ready,
    NoMedium(Sense),
    BecomingReady(Sense),
    NotReady(Sense),
    Failed(CmdError),
}

pub struct Drive<I: UsbIo> {
    bot: Bot<I>,
    label: String,
    max_lun: u8,
    removable: Option<RemovableMedium>,
    capabilities: Option<CapabilitiesPage>,
    gesn_supported: bool,
    last_status: Option<DriveStatus>,
    opened: Instant,
    /// READ CAPACITY result for the current medium; cleared on any medium change.
    capacity: Option<u64>,
    read_stats: ReadStats,
    use_read_12: bool,
    /// CSS keys of the current medium (authenticated drive); cleared on any medium change.
    css_keys: Option<std::sync::Arc<crate::css::CssKeys>>,
}

impl<I: UsbIo> Drive<I> {
    pub fn open(io: I, endpoints: BotEndpoints, label: &str) -> Drive<I> {
        info!("Laufwerk „{label}“ wird geöffnet: {}", io.describe());
        info!(
            "Bulk-Only-Interface {}: IN 0x{:02X} (max {} B), OUT 0x{:02X} (max {} B)",
            endpoints.interface, endpoints.ep_in, endpoints.max_packet_in, endpoints.ep_out, endpoints.max_packet_out
        );
        let mut bot = Bot::new(io, endpoints);
        let max_lun = match bot.get_max_lun() {
            Ok(lun) => lun,
            Err(e) => {
                warn!("GET MAX LUN fehlgeschlagen ({e}), nehme LUN 0");
                0
            }
        };
        if max_lun > 0 {
            warn!("Gerät meldet {} LUNs – benutze LUN 0 (Kartenleser/Kombigerät?)", max_lun as u16 + 1);
        }
        Drive {
            bot,
            label: label.to_string(),
            max_lun,
            removable: None,
            capabilities: None,
            gesn_supported: true,
            last_status: None,
            opened: Instant::now(),
            capacity: None,
            read_stats: ReadStats::default(),
            use_read_12: false,
            css_keys: None,
        }
    }

    pub fn css_keys(&self) -> Option<std::sync::Arc<crate::css::CssKeys>> {
        self.css_keys.clone()
    }

    pub fn set_css_keys(&mut self, keys: std::sync::Arc<crate::css::CssKeys>) {
        self.css_keys = Some(keys);
    }

    /// The disc changed under us without the tray moving – after a burn. The cached capacity (the
    /// blank had none, or the phantom of a simulation) and CSS keys are about the old state.
    pub fn forget_medium(&mut self, why: &str) {
        info!("Medium-Zustand verworfen ({why}): Kapazität {:?}, CSS-Schlüssel {}", self.capacity, if self.css_keys.is_some() { "ja" } else { "nein" });
        self.capacity = None;
        self.css_keys = None;
    }

    /// TEST UNIT READY until the drive reports ready, for at most `limit`. UNIT ATTENTION and
    /// "becoming ready"/"long write in progress" are waited out; no medium or a disconnect end it.
    pub fn wait_ready(&mut self, limit: Duration) -> Result<(), CmdError> {
        let started = Instant::now();
        let mut polls = 0u32;
        loop {
            polls += 1;
            let waiting = match self.test_unit_ready(true) {
                Readiness::Ready => {
                    info!("Laufwerk bereit nach {:.1} s ({polls} Abfragen)", started.elapsed().as_secs_f64());
                    return Ok(());
                }
                Readiness::NoMedium(s) => return Err(CmdError::Check(Some(s))),
                Readiness::Failed(e) if e.is_disconnected() => return Err(e),
                Readiness::BecomingReady(s) | Readiness::NotReady(s) => CmdError::Check(Some(s)),
                Readiness::Failed(e) => e,
            };
            if started.elapsed() >= limit {
                warn!("Laufwerk nach {:.0} s nicht bereit: {waiting}", started.elapsed().as_secs_f64());
                return Err(waiting);
            }
            if polls == 1 || polls.is_multiple_of(10) {
                info!("Warte auf das Laufwerk: {waiting} ({:.1} s)", started.elapsed().as_secs_f64());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// True once the device vanished from the bus (Phase 6.1); nothing will work again.
    pub fn is_gone(&self) -> bool {
        self.bot.is_gone()
    }

    /// Runs one command; on CHECK CONDITION fetches and decodes sense data, and retries
    /// commands that a pending UNIT ATTENTION swallowed.
    fn exec(&mut self, cdb: &[u8], mut data: DataPhase<'_>, timeout: Duration, quiet: bool) -> Result<usize, CmdError> {
        let name = cdb::opcode_name(cdb[0]);
        for attempt in 1..=UNIT_ATTENTION_RETRIES + 1 {
            let phase = match &mut data {
                DataPhase::None => DataPhase::None,
                DataPhase::In(buf) => DataPhase::In(buf),
                DataPhase::Out(buf) => DataPhase::Out(buf),
            };
            let done = self.bot.execute(name, cdb, phase, timeout, quiet).map_err(CmdError::Transport)?;
            if done.status == CswStatus::Passed {
                return Ok(done.transferred);
            }
            let sense = self.request_sense(name, quiet);
            match &sense {
                Some(s) if s.is_unit_attention() && attempt <= UNIT_ATTENTION_RETRIES && cdb[0] != cdb::TEST_UNIT_READY => {
                    info!("{name}: UNIT ATTENTION ({}) – Befehl wurde nicht ausgeführt, Wiederholung {attempt}/{UNIT_ATTENTION_RETRIES}", s.describe());
                }
                _ => return Err(CmdError::Check(sense)),
            }
        }
        unreachable!("Schleife endet immer mit return")
    }

    fn exec_in(&mut self, cdb: &[u8], alloc: usize, timeout: Duration, quiet: bool) -> Result<Vec<u8>, CmdError> {
        let mut buf = vec![0u8; alloc];
        let n = self.exec(cdb, DataPhase::In(&mut buf), timeout, quiet)?;
        buf.truncate(n);
        Ok(buf)
    }

    fn request_sense(&mut self, for_cmd: &str, quiet: bool) -> Option<Sense> {
        let mut buf = [0u8; 18];
        match self.bot.execute("REQUEST SENSE", &cdb::request_sense(18), DataPhase::In(&mut buf), T_SHORT, quiet) {
            Ok(done) if done.status == CswStatus::Passed => match Sense::parse(&buf[..done.transferred]) {
                Some(sense) => {
                    log!(if quiet { Level::Debug } else { Level::Info }, "{for_cmd} → Sense {} [{}]", sense.describe(), sense.raw);
                    Some(sense)
                }
                None => {
                    warn!("{for_cmd}: Sense-Daten nicht lesbar: {}", crate::hex::bytes(&buf[..done.transferred]));
                    None
                }
            },
            Ok(_) => {
                warn!("{for_cmd}: REQUEST SENSE selbst mit CHECK CONDITION beantwortet");
                None
            }
            Err(e) => {
                warn!("{for_cmd}: REQUEST SENSE fehlgeschlagen: {e}");
                None
            }
        }
    }

    fn test_unit_ready(&mut self, quiet: bool) -> Readiness {
        match self.exec(&cdb::test_unit_ready(), DataPhase::None, T_SHORT, quiet) {
            Ok(_) => Readiness::Ready,
            Err(CmdError::Check(Some(s))) if s.is_medium_not_present() => Readiness::NoMedium(s),
            Err(CmdError::Check(Some(s))) if s.is_becoming_ready() => Readiness::BecomingReady(s),
            Err(CmdError::Check(Some(s))) => Readiness::NotReady(s),
            Err(e) => Readiness::Failed(e),
        }
    }

    /// TEST UNIT READY until no UNIT ATTENTION is pending (power-on/reset/medium-changed
    /// conditions queue up after attach and each swallows one command).
    fn clear_unit_attentions(&mut self) -> Result<(), CmdError> {
        for round in 1..=8 {
            match self.test_unit_ready(false) {
                Readiness::NotReady(s) if s.is_unit_attention() => info!("UNIT ATTENTION {round} gelöscht: {}", s.describe()),
                Readiness::Failed(e) => return Err(e),
                _ => return Ok(()),
            }
        }
        warn!("Nach 8 TEST UNIT READY immer noch UNIT ATTENTION – fahre trotzdem fort");
        Ok(())
    }

    pub fn identify(&mut self) -> Result<DriveInfo, CmdError> {
        let started = Instant::now();
        info!("=== Identifikation von „{}“ ===", self.label);
        self.clear_unit_attentions()?;

        let mut raw = self.exec_in(&cdb::inquiry(36), 36, T_NORMAL, false)?;
        let full_len = raw.get(4).map(|&n| n as usize + 5).unwrap_or(36);
        if full_len > 36 {
            let alloc = full_len.min(96);
            match self.exec_in(&cdb::inquiry(alloc as u8), alloc, T_NORMAL, false) {
                Ok(longer) if longer.len() >= 36 => raw = longer,
                Ok(_) => {}
                Err(e) => debug!("Lange INQUIRY ({alloc} B) fehlgeschlagen, nutze 36 B: {e}"),
            }
        }
        let inquiry = mmc::parse_inquiry(&raw).ok_or_else(|| {
            warn!("INQUIRY-Antwort zu kurz: {}", crate::hex::bytes(&raw));
            CmdError::Check(None)
        })?;
        info!(
            "INQUIRY: „{}“ „{}“ Rev „{}“, Typ 0x{:02X} ({}), wechselbar={}, SPC-Version {}",
            inquiry.vendor, inquiry.product, inquiry.revision, inquiry.peripheral_type, inquiry.peripheral_type_name, inquiry.removable, inquiry.version
        );
        if inquiry.peripheral_type != 0x05 {
            warn!("Gerätetyp ist kein MMC-Laufwerk (0x{:02X}) – Eject/Load kann trotzdem funktionieren", inquiry.peripheral_type);
        }

        let configuration = self.read_configuration(0, false);
        if let Some(cfg) = &configuration {
            info!("GET CONFIGURATION: aktuelles Profil 0x{:04X} ({}), {} Features", cfg.current_profile, cfg.current_profile_name, cfg.features.len());
            let profiles: Vec<String> = cfg.profiles.iter().map(|p| format!("{}{}", p.name, if p.current { "*" } else { "" })).collect();
            info!("Profile: {}", profiles.join(", "));
            for f in &cfg.features {
                debug!("Feature 0x{:04X} {} v{} current={} persistent={} {}", f.code, f.name, f.version, f.current, f.persistent, f.detail);
            }
            self.removable = cfg.removable.clone();
        }

        self.capabilities = match self.exec_in(&cdb::mode_sense_10(0x2A, 256), 256, T_NORMAL, false) {
            Ok(d) => {
                let caps = mmc::parse_capabilities_page(&d);
                match &caps {
                    Some(c) => info!("MODE SENSE 2A: Mechanik {}, Eject={}, Lock={}, gesperrt={}, DVD-ROM lesen={}", c.mechanism_name, c.eject_supported, c.lock_supported, c.locked, c.dvd_rom_read),
                    None => warn!("MODE SENSE 2A nicht auswertbar: {}", crate::hex::bytes_trunc(&d, 64)),
                }
                caps
            }
            Err(e) => {
                info!("MODE SENSE 2A nicht verfügbar: {e}");
                None
            }
        };

        let can_eject = self.removable.as_ref().map(|r| r.can_eject).or(self.capabilities.as_ref().map(|c| c.eject_supported));
        // The Load bit only exists since MMC-6; a cleared bit on an older drive proves nothing,
        // so it only ever upgrades "unknown" to "yes". Slimline trays find out on first try.
        let can_load = self.removable.as_ref().and_then(|r| r.can_load.then_some(true));
        let mechanism = self
            .removable
            .as_ref()
            .map(|r| r.mechanism_name)
            .or(self.capabilities.as_ref().map(|c| c.mechanism_name))
            .unwrap_or("unbekannt")
            .to_string();

        let mut rows = vec![
            ("Hersteller".to_string(), inquiry.vendor.clone()),
            ("Modell".to_string(), inquiry.product.clone()),
            ("Firmware".to_string(), inquiry.revision.clone()),
            ("Gerätetyp".to_string(), inquiry.peripheral_type_name.to_string()),
            ("Mechanik".to_string(), mechanism.clone()),
            ("Auswerfen".to_string(), yes_no_unknown(can_eject)),
            ("Einziehen".to_string(), yes_no_unknown(can_load)),
        ];
        if let Some(cfg) = &configuration {
            if let Some(iface) = &cfg.physical_interface {
                rows.push(("Laufwerks-Schnittstelle".into(), iface.clone()));
            }
            if let Some(v) = cfg.css_version {
                rows.push(("CSS".into(), format!("unterstützt (Version {v})")));
            }
            if let Some(s) = &cfg.serial_number {
                rows.push(("Seriennummer".into(), s.clone()));
            }
            if let Some(d) = &cfg.firmware_date {
                rows.push(("Firmware-Datum".into(), d.clone()));
            }
            let writable: Vec<&str> = cfg.profiles.iter().filter(|p| matches!(p.code, 0x09 | 0x0A | 0x11 | 0x13 | 0x14 | 0x15 | 0x16 | 0x1A | 0x1B | 0x2B)).map(|p| p.name).collect();
            rows.push(("Kann brennen".into(), if writable.is_empty() { "nein".into() } else { writable.join(", ") }));
        }
        let usb = self.bot.io().describe();
        rows.push(("USB".into(), usb.clone()));

        info!("=== Identifikation fertig in {} ms ===", started.elapsed().as_millis());
        Ok(DriveInfo {
            label: self.label.clone(),
            usb,
            endpoints: self.bot.endpoints(),
            max_lun: self.max_lun,
            inquiry,
            configuration,
            capabilities: self.capabilities.clone(),
            removable: self.removable.clone(),
            can_load,
            can_eject,
            mechanism,
            rows,
        })
    }

    /// GET CONFIGURATION in two steps: header first for the length, then everything.
    fn read_configuration(&mut self, rt: u8, quiet: bool) -> Option<Configuration> {
        let header = match self.exec_in(&cdb::get_configuration(rt, 0, 8), 8, T_NORMAL, quiet) {
            Ok(h) => h,
            Err(e) => {
                info!("GET CONFIGURATION nicht verfügbar: {e}");
                return None;
            }
        };
        let total = u32::from_be_bytes(header.get(0..4)?.try_into().ok()?) as usize + 4;
        let alloc = total.clamp(8, 0xFFF8);
        let data = if alloc > header.len() {
            match self.exec_in(&cdb::get_configuration(rt, 0, alloc as u16), alloc, T_NORMAL, quiet) {
                Ok(d) => d,
                Err(e) => {
                    warn!("GET CONFIGURATION mit {alloc} B fehlgeschlagen, werte nur den Kopf aus: {e}");
                    header
                }
            }
        } else {
            header
        };
        let parsed = mmc::parse_configuration(&data);
        if parsed.is_none() {
            warn!("GET CONFIGURATION nicht auswertbar: {}", crate::hex::bytes_trunc(&data, 64));
        }
        parsed
    }

    fn current_profile(&mut self) -> Option<u16> {
        let d = self.exec_in(&cdb::get_configuration(1, 0, 8), 8, T_NORMAL, true).ok()?;
        mmc::parse_configuration(&d).map(|c| c.current_profile)
    }

    /// One status poll: GESN (media) + TEST UNIT READY, MECHANISM STATUS as fallback for
    /// drives without GESN. Changes are logged at INFO, the poll itself at TRACE.
    pub fn status(&mut self, quiet: bool) -> Result<DriveStatus, CmdError> {
        let mut event = None;
        let mut gesn_tray = None;
        let mut gesn_media = None;
        if self.gesn_supported {
            match self.exec_in(&cdb::get_event_status_notification(0x10, 8), 8, T_SHORT, quiet) {
                Ok(d) => match mmc::parse_media_event(&d) {
                    Some(ev) if ev.no_event_available || ev.notification_class != 4 => {
                        info!("GESN: Media-Klasse nicht unterstützt (NEA={}, Klasse {}, unterstützt 0x{:02X}) → Fallback MECHANISM STATUS", ev.no_event_available, ev.notification_class, ev.supported_classes);
                        self.gesn_supported = false;
                    }
                    Some(ev) => {
                        if ev.event_code != 0 {
                            info!("Medien-Ereignis: {} (Code {}), Schublade offen={}, Medium={}", ev.event_name, ev.event_code, ev.tray_open, ev.media_present);
                            event = Some(ev.event_name.to_string());
                        }
                        gesn_tray = Some(ev.tray_open);
                        gesn_media = Some(ev.media_present);
                    }
                    None => debug!("GESN-Antwort zu kurz: {}", crate::hex::bytes(&d)),
                },
                Err(e) if e.is_disconnected() => return Err(e),
                Err(CmdError::Transport(e)) => return Err(CmdError::Transport(e)),
                Err(e) => {
                    info!("GESN abgelehnt ({e}) → Fallback MECHANISM STATUS");
                    self.gesn_supported = false;
                }
            }
        }

        let readiness = self.test_unit_ready(quiet);
        if let Readiness::Failed(e) = readiness {
            return Err(e);
        }

        let mut door_open = None;
        if gesn_tray.is_none() {
            match self.exec_in(&cdb::mechanism_status(8), 8, T_SHORT, quiet) {
                Ok(d) => door_open = mmc::parse_mechanism_status(&d).map(|m| m.door_open),
                Err(e) if e.is_disconnected() => return Err(e),
                Err(e) => debug!("MECHANISM STATUS fehlgeschlagen: {e}"),
            }
        }

        let (ready, readiness_text, sense) = match &readiness {
            Readiness::Ready => (true, "bereit".to_string(), None),
            Readiness::NoMedium(s) | Readiness::BecomingReady(s) | Readiness::NotReady(s) => (false, s.hint(), Some(s.describe())),
            Readiness::Failed(_) => unreachable!(),
        };
        let sense_tray = match &readiness {
            Readiness::NoMedium(s) if s.ascq == 0x02 => Some(true),
            Readiness::NoMedium(s) if s.ascq == 0x01 => Some(false),
            _ => None,
        };
        let tray = match gesn_tray.or(sense_tray).or(door_open) {
            Some(true) => Tray::Open,
            Some(false) => Tray::Closed,
            None if ready => Tray::Closed,
            None => Tray::Unknown,
        };
        let medium = match (gesn_media, &readiness) {
            (Some(true), _) => Medium::Present,
            (Some(false), _) => Medium::Absent,
            (None, Readiness::Ready | Readiness::BecomingReady(_)) => Medium::Present,
            (None, Readiness::NoMedium(_)) => Medium::Absent,
            _ => Medium::Unknown,
        };

        if (medium != Medium::Present || event.is_some() || !ready)
            && let Some(c) = self.capacity.take()
        {
            debug!("Kapazität ({c} Sektoren) verworfen: Medium gewechselt/nicht bereit");
        }
        if (medium != Medium::Present || event.is_some() || !ready) && self.css_keys.take().is_some() {
            info!("CSS-Schlüssel verworfen: Medium gewechselt/nicht bereit");
        }
        let previous = self.last_status.clone();
        let profile = if ready && medium != Medium::Absent {
            match previous.as_ref().filter(|p| p.ready && p.profile.is_some() && event.is_none()) {
                Some(p) => p.profile,
                None => self.current_profile(),
            }
        } else {
            None
        };

        let status = DriveStatus {
            tray,
            medium,
            ready,
            readiness: readiness_text,
            profile,
            profile_name: profile.map(|p| mmc::profile_name(p).to_string()),
            event,
            sense,
            source: if gesn_tray.is_some() { "GESN+TUR".into() } else { "TUR+MECHANISM STATUS".into() },
        };
        match &previous {
            Some(prev) if prev.same_state(&status) => log!(if quiet { Level::Trace } else { Level::Debug }, "Status unverändert: {}", status.short()),
            Some(prev) => info!("Status geändert: {} → {}", prev.short(), status.short()),
            None => info!("Status (erste Abfrage, {}): {}", status.source, status.short()),
        }
        self.last_status = Some(status.clone());
        Ok(status)
    }

    pub fn eject(&mut self) -> ActionReport {
        let started = Instant::now();
        info!("=== AUSWERFEN angefordert (Status vorher: {}) ===", self.last_status.as_ref().map(|s| s.short()).unwrap_or_else(|| "unbekannt".into()));
        let mut steps = Vec::new();

        if let Err(e) = self.allow_removal(&mut steps) {
            return self.finish("Auswerfen", started, Err(e), steps);
        }
        let mut result = self.exec(&cdb::start_stop_unit(true, false, false), DataPhase::None, T_MECHANICAL, false);
        if let Err(CmdError::Check(Some(s))) = &result
            && s.asc == 0x53
            && s.ascq == 0x02
        {
            steps.push("Laufwerk meldet Entnahmesperre – Freigabe und zweiter Versuch".into());
            warn!("Eject: Entnahme gesperrt trotz Freigabe, zweiter Versuch");
            if let Err(e) = self.allow_removal(&mut steps) {
                return self.finish("Auswerfen", started, Err(e), steps);
            }
            result = self.exec(&cdb::start_stop_unit(true, false, false), DataPhase::None, T_MECHANICAL, false);
        }
        steps.push(match &result {
            Ok(_) => "START STOP UNIT (LoEj=1, Start=0) ok".into(),
            Err(e) => format!("START STOP UNIT (LoEj=1, Start=0): {e}"),
        });
        self.finish("Auswerfen", started, result.map(|_| ()), steps)
    }

    pub fn load(&mut self) -> ActionReport {
        let started = Instant::now();
        info!(
            "=== EINZIEHEN angefordert (Status vorher: {}, Load-Fähigkeit laut Laufwerk: {:?}) ===",
            self.last_status.as_ref().map(|s| s.short()).unwrap_or_else(|| "unbekannt".into()),
            self.removable.as_ref().map(|r| r.can_load)
        );
        let mut steps = Vec::new();
        let result = self.exec(&cdb::start_stop_unit(true, true, false), DataPhase::None, T_MECHANICAL, false);
        steps.push(match &result {
            Ok(_) => "START STOP UNIT (LoEj=1, Start=1) ok".into(),
            Err(e) => format!("START STOP UNIT (LoEj=1, Start=1): {e}"),
        });
        let mut report = self.finish("Einziehen", started, result.map(|_| ()), steps);
        if !report.ok && !report.disconnected {
            report.message = "Das Laufwerk kann die Schublade nicht selbst einziehen (typisch für Slimline-Laufwerke) – bitte von Hand schließen. ".to_string() + &report.message;
        }
        report
    }

    fn allow_removal(&mut self, steps: &mut Vec<String>) -> Result<(), CmdError> {
        match self.exec(&cdb::prevent_allow_medium_removal(false), DataPhase::None, T_NORMAL, false) {
            Ok(_) => {
                steps.push("PREVENT ALLOW MEDIUM REMOVAL (allow) ok".into());
                Ok(())
            }
            Err(e) if e.is_disconnected() => Err(e),
            Err(e) => {
                info!("PREVENT ALLOW MEDIUM REMOVAL abgelehnt (unkritisch): {e}");
                steps.push(format!("PREVENT ALLOW MEDIUM REMOVAL abgelehnt (ignoriert): {e}"));
                Ok(())
            }
        }
    }

    fn finish(&mut self, what: &str, started: Instant, result: Result<(), CmdError>, mut steps: Vec<String>) -> ActionReport {
        let disconnected = matches!(&result, Err(e) if e.is_disconnected());
        let status = if disconnected {
            None
        } else {
            match self.status(false) {
                Ok(s) => Some(s),
                Err(e) => {
                    steps.push(format!("Status danach nicht abrufbar: {e}"));
                    None
                }
            }
        };
        let duration_ms = started.elapsed().as_millis() as u64;
        let (ok, message) = match &result {
            Ok(()) => (true, format!("{what} ok ({:.1} s)", duration_ms as f64 / 1000.0)),
            Err(e) => (false, format!("{what} fehlgeschlagen: {}", e.hint())),
        };
        if ok {
            info!("=== {message}; Status danach: {} ===", status.as_ref().map(|s| s.short()).unwrap_or_default());
        } else {
            warn!("=== {message}; Schritte: {} ===", steps.join(" | "));
        }
        ActionReport { ok, message, steps, duration_ms, status, disconnected }
    }

    /// USB port reset as a last resort when the drive stops answering.
    pub fn usb_reset(&mut self) -> ActionReport {
        let started = Instant::now();
        warn!("=== USB-Port-Reset angefordert ===");
        let mut steps = Vec::new();
        let result = match self.bot.io().reset_port() {
            Ok(()) => {
                steps.push("USBDEVFS_RESET ok".into());
                std::thread::sleep(Duration::from_millis(500));
                let interface = self.bot.endpoints().interface;
                match self.bot.io().reclaim_interface(interface) {
                    Ok(done) => {
                        steps.push(done);
                        self.clear_unit_attentions()
                    }
                    Err(e) => {
                        steps.push(format!("Interface {interface} nicht wieder übernehmbar: {e}"));
                        Err(CmdError::Transport(BotError::Usb { phase: crate::usb::bot::Phase::Cbw, error: e }))
                    }
                }
            }
            Err(e) => Err(CmdError::Transport(BotError::Usb { phase: crate::usb::bot::Phase::Cbw, error: e })),
        };
        self.last_status = None;
        self.finish("USB-Reset", started, result, steps)
    }

    pub fn uptime(&self) -> Duration {
        self.opened.elapsed()
    }
}

fn yes_no_unknown(v: Option<bool>) -> String {
    match v {
        Some(true) => "ja".into(),
        Some(false) => "nein".into(),
        None => "unbekannt".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    /// Command without data that fails, followed by REQUEST SENSE.
    fn failed_with_sense(tag: u32, s: Vec<u8>) -> Vec<Step> {
        vec![Step::Out(Ok(31)), Step::In(Ok(csw(tag, 0, 1))), Step::Out(Ok(31)), Step::In(Ok(s)), Step::In(Ok(csw(tag + 1, 0, 0)))]
    }

    fn drive(mut steps: Vec<Step>) -> Drive<FakeUsb> {
        steps.insert(0, Step::Control(Ok(vec![0])));
        Drive::open(FakeUsb::new(steps), EP, "Test")
    }

    #[test]
    fn eject_retries_after_unit_attention() {
        let mut steps = vec![Step::Out(Ok(31)), Step::In(Ok(csw(1, 0, 0)))]; // PREVENT ALLOW ok
        steps.extend(failed_with_sense(2, sense(6, 0x28, 0))); // START STOP → UA
        steps.extend([Step::Out(Ok(31)), Step::In(Ok(csw(4, 0, 0)))]); // retry ok
        // Status afterwards: GESN tray open, no media; TUR → 3A/02.
        steps.extend([Step::Out(Ok(31)), Step::In(Ok(vec![0, 6, 0x04, 0x10, 0x03, 0x01, 0, 0])), Step::In(Ok(csw(5, 0, 0)))]);
        steps.extend(failed_with_sense(6, sense(2, 0x3A, 0x02)));
        let mut d = drive(steps);
        let report = d.eject();
        assert!(report.ok, "{report:?}");
        let status = report.status.unwrap();
        assert_eq!(status.tray, Tray::Open);
        assert_eq!(status.medium, Medium::Absent);
        assert_eq!(status.readiness, "Kein Medium, Schublade offen");
        assert_eq!(d.bot.io().remaining(), 0);
    }

    #[test]
    fn load_failure_explains_slimline() {
        let mut steps = failed_with_sense(1, sense(5, 0x24, 0));
        // Status: GESN not supported (ILLEGAL REQUEST), TUR 3A/02, MECHANISM STATUS door open.
        steps.extend([Step::Out(Ok(31)), Step::In(Err(crate::usb::UsbError::Stall)), Step::ClearHalt(0x81), Step::In(Ok(csw(3, 8, 1)))]);
        steps.extend([Step::Out(Ok(31)), Step::In(Ok(sense(5, 0x24, 0))), Step::In(Ok(csw(4, 0, 0)))]);
        steps.extend(failed_with_sense(5, sense(2, 0x3A, 0x02)));
        steps.extend([Step::Out(Ok(31)), Step::In(Ok(vec![0, 0x10, 0, 0, 0, 0, 0, 0])), Step::In(Ok(csw(7, 0, 0)))]);
        let mut d = drive(steps);
        let report = d.load();
        assert!(!report.ok);
        assert!(report.message.contains("Slimline"), "{}", report.message);
        assert_eq!(report.status.unwrap().tray, Tray::Open);
        assert!(!d.gesn_supported);
        assert_eq!(d.bot.io().remaining(), 0);
    }

    #[test]
    fn disconnect_during_eject_is_reported() {
        let mut d = drive(vec![Step::Out(Err(crate::usb::UsbError::Disconnected))]);
        let report = d.eject();
        assert!(!report.ok && report.disconnected);
        assert_eq!(report.message, "Auswerfen fehlgeschlagen: Laufwerk wurde getrennt");
    }
}

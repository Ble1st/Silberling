//! Step 7.2: judge the medium in the tray, **without writing a single byte**.
//!
//! This is the first part of the burn path that talks to the drive, and it is deliberately
//! read-only: GET CONFIGURATION, READ DISC INFORMATION, READ TRACK INFORMATION, READ FORMAT
//! CAPACITIES, GET PERFORMANCE and MODE SENSE. Nothing here changes drive or disc state, so it is
//! safe to run on every medium – including a pressed DVD, where it simply says "not writable".
//!
//! Everything is best-effort: a drive that refuses one of these commands still gets a verdict,
//! with the gap named in [`BlankInfo::hints`] rather than an aborted inspection.

use std::time::{Duration, Instant};

use log::{debug, info, warn};
use serde::Serialize;

use super::{CmdError, Drive, Readiness, T_NORMAL};
use crate::burn::recipe::{Profile, WriteType, nwa_track};
use crate::hex;
use crate::scsi::cdb;
use crate::scsi::mmc;
use crate::usb::UsbIo;

/// How long "Rohling prüfen" waits for a drive that is still reading the disc in.
const SETTLE_LIMIT: Duration = Duration::from_secs(30);
const SETTLE_POLL: Duration = Duration::from_millis(500);

/// What we found out about the medium. Serialised to the Kotlin side as-is, and logged in full.
#[derive(Debug, Clone, Serialize)]
pub struct BlankInfo {
    pub profile: Option<u16>,
    pub profile_name: String,
    /// The writable profile we recognised, if any.
    pub writable: Option<Profile>,
    pub write_type: Option<WriteType>,
    pub disc_status: Option<String>,
    pub erasable: bool,
    pub sessions: u16,
    /// Capacity in 2048-byte blocks, and where the number came from.
    pub capacity_blocks: Option<u32>,
    pub capacity_source: String,
    pub next_writable: Option<u32>,
    pub free_blocks: Option<u32>,
    pub damaged: bool,
    /// Write speeds the drive offers for this medium, slowest first.
    pub speeds: Vec<mmc::WriteSpeed>,
    /// 1x in kB/s for this medium class (176.4 on a CD, 1385 on a DVD), so the UI can label the
    /// speeds without knowing the profile table.
    pub one_x_kbps: f32,
    /// Length the drive expects for mode page 05 – needed before we may send it.
    pub write_page_len: Option<u8>,
    pub underrun_proof: bool,
    /// Simulation needs both a medium that allows it and a drive that offers it.
    pub can_simulate: bool,
    /// `true` = we would start a burn on this.
    pub burnable: bool,
    /// One sentence for the user, in German.
    pub verdict: String,
    pub hints: Vec<String>,
    pub ms: u64,
}

impl BlankInfo {
    /// Capacity as the user thinks of it.
    pub fn capacity_mib(&self) -> Option<u32> {
        self.capacity_blocks.map(|b| (b as u64 * 2048 / (1024 * 1024)) as u32)
    }

    /// One line for the log and the drive screen.
    pub fn short(&self) -> String {
        match self.capacity_mib() {
            Some(mib) => format!("{}, {}, {} MiB", self.profile_name, self.disc_status.as_deref().unwrap_or("Zustand unbekannt"), mib),
            None => format!("{}, {}", self.profile_name, self.disc_status.as_deref().unwrap_or("Zustand unbekannt")),
        }
    }
}

impl<I: UsbIo> Drive<I> {
    /// Reads everything that decides whether and how we could burn this medium.
    pub fn inspect_medium(&mut self) -> Result<BlankInfo, CmdError> {
        let started = Instant::now();
        info!("=== ROHLING PRÜFEN (nur lesende Kommandos) ===");
        let mut hints: Vec<String> = Vec::new();

        // --- profile and write features -----------------------------------------------------
        // Right after the disc went in, the drive answers "no profile" while it is still reading
        // it (seen on the device: "kein Medium" 5 s after a reconnect, "CD-R" 10 s later). Wait
        // for it instead of judging a disc the drive has not looked at yet.
        let waited = Instant::now();
        let cfg = loop {
            let cfg = match self.exec_in(&cdb::get_configuration(0, 0, 512), 512, T_NORMAL, true) {
                Ok(d) => mmc::parse_configuration(&d),
                Err(e) if e.is_disconnected() => return Err(e),
                Err(e) => {
                    warn!("GET CONFIGURATION fehlgeschlagen: {e}");
                    hints.push("Das Laufwerk beantwortet GET CONFIGURATION nicht – Profil unbekannt.".into());
                    None
                }
            };
            // Only "answered, but no profile" means "still reading"; a failed GET CONFIGURATION is final.
            if !cfg.as_ref().is_some_and(|c| c.current_profile == 0) || waited.elapsed() >= SETTLE_LIMIT {
                break cfg;
            }
            match self.test_unit_ready(true) {
                Readiness::BecomingReady(s) => {
                    info!("Kein Profil, Laufwerk liest die Disc noch ein ({}) – warte ({:.1} s)", s.describe(), waited.elapsed().as_secs_f64());
                    std::thread::sleep(SETTLE_POLL);
                }
                Readiness::Failed(e) if e.is_disconnected() => return Err(e),
                _ => break cfg,
            }
        };
        if waited.elapsed() >= SETTLE_POLL {
            info!("Disc eingelesen nach {:.1} s", waited.elapsed().as_secs_f64());
        }
        let profile = cfg.as_ref().map(|c| c.current_profile);
        let profile_name = profile.map(|p| mmc::profile_name(p).to_string()).unwrap_or_else(|| "unbekannt".into());
        let support = cfg.as_ref().and_then(|c| c.write_support);
        let writable = profile.and_then(Profile::from_mmc);
        info!("Profil: {profile_name} ({})", profile.map(|p| format!("0x{p:04X}")).unwrap_or_else(|| "?".into()));
        match &support {
            Some(w) => info!(
                "Schreib-Features des Laufwerks: BUF={}, TestWrite={}, DVD-RW={}, DVD+R={}, DVD+RW={}, Link-Size={:?}",
                w.underrun_proof, w.test_write, w.dvd_rw, w.dvd_plus_r, w.dvd_plus_rw, w.link_size
            ),
            None => info!("Das Laufwerk meldet keine Schreib-Features (0x0021/0x002A/0x002B/0x002F)"),
        }

        // --- disc status --------------------------------------------------------------------
        let disc = match self.exec_in(&cdb::read_disc_information(32), 32, T_NORMAL, true) {
            Ok(d) => {
                debug!("READ DISC INFORMATION: {}", hex::bytes(&d));
                mmc::parse_disc_info(&d)
            }
            Err(e) if e.is_disconnected() => return Err(e),
            Err(e) => {
                debug!("READ DISC INFORMATION fehlgeschlagen: {e}");
                None
            }
        };
        if let Some(di) = &disc {
            info!(
                "Disc: {}, letzte Session {}, löschbar={}, Sessions {}, Tracks {}–{}",
                di.disc_status, di.last_session_state, di.erasable, di.sessions, di.first_track, di.last_track
            );
        }

        // --- where we would write ------------------------------------------------------------
        let mut next_writable = None;
        let mut free_blocks = None;
        let mut damaged = false;
        if let Some(p) = writable {
            let track = nwa_track(p, disc.as_ref().map(|d| d.last_track).unwrap_or(1));
            match self.exec_in(&cdb::read_track_information(track, 36), 36, T_NORMAL, true) {
                Ok(d) => {
                    debug!("READ TRACK INFORMATION (Track {track}): {}", hex::bytes(&d));
                    match mmc::parse_track_info(&d) {
                        Some(ti) => {
                            info!(
                                "Track {} (Session {}): Start {}, NWA {} (gültig={}), frei {} Blöcke, Größe {}, leer={}, beschädigt={}",
                                ti.track, ti.session, ti.start_lba, ti.next_writable, ti.nwa_valid, ti.free_blocks, ti.track_size, ti.blank, ti.damage
                            );
                            damaged = ti.damage;
                            free_blocks = Some(ti.free_blocks);
                            // On overwritable media the NWA is meaningless and the drive may put
                            // anything there; we always start at 0.
                            next_writable = if p.rewritable() && !matches!(p, Profile::DvdMinusRwSeq) {
                                Some(0)
                            } else if ti.nwa_valid {
                                Some(ti.next_writable)
                            } else {
                                hints.push("Das Laufwerk nennt keine gültige Schreibposition (NWA) – der Rohling ist vermutlich nicht in Ordnung.".into());
                                None
                            };
                            if ti.damage {
                                hints.push("Der Track ist als beschädigt markiert (abgebrochener Brand?) – auf diesen Rohling lässt sich nicht mehr schreiben.".into());
                            }
                        }
                        None => hints.push("READ TRACK INFORMATION war zu kurz, um ausgewertet zu werden.".into()),
                    }
                }
                Err(e) if e.is_disconnected() => return Err(e),
                Err(e) => {
                    warn!("READ TRACK INFORMATION (Track {track}) fehlgeschlagen: {e}");
                    hints.push("Das Laufwerk beantwortet READ TRACK INFORMATION nicht – die Schreibposition ist unbekannt.".into());
                }
            }
        }

        // --- capacity ------------------------------------------------------------------------
        let mut capacity_blocks = None;
        let mut capacity_source = "unbekannt".to_string();
        match self.exec_in(&cdb::read_format_capacities(252), 252, T_NORMAL, true) {
            Ok(d) => {
                debug!("READ FORMAT CAPACITIES: {}", hex::bytes(&d));
                if let Some(fc) = mmc::parse_format_capacities(&d) {
                    info!(
                        "Kapazität laut Laufwerk: {} Blöcke à {} B ({}), {} formatierbare Varianten",
                        fc.blocks,
                        fc.block_length,
                        fc.descriptor_type_name,
                        fc.formattable.len()
                    );
                    for f in &fc.formattable {
                        debug!("  formatierbar: {} Blöcke, Format-Typ 0x{:02X}, Parameter {}", f.blocks, f.format_type, f.type_param);
                    }
                    match fc.media_capacity() {
                        Some(b) => {
                            capacity_blocks = Some(b);
                            capacity_source = "READ FORMAT CAPACITIES".into();
                        }
                        // Type 3 means the number describes the drive, not the disc – ignore it.
                        None => info!("Diese Angabe beschreibt nicht das eingelegte Medium ({}) – sie wird nicht verwendet", fc.descriptor_type_name),
                    }
                }
            }
            Err(e) if e.is_disconnected() => return Err(e),
            Err(e) => debug!("READ FORMAT CAPACITIES fehlgeschlagen: {e}"),
        }
        // What the track says it has free is the more trustworthy number of the two on a blank,
        // and the only one left when the drive answered about itself rather than the disc.
        if capacity_blocks.is_none()
            && let Some(free) = free_blocks
        {
            capacity_blocks = Some(free);
            capacity_source = "freie Blöcke des Tracks (READ TRACK INFORMATION)".into();
        }

        // --- speeds ---------------------------------------------------------------------------
        let speeds = self.write_speeds(&mut hints)?;
        let one_x = mmc::one_x_kbps(profile.unwrap_or(0));
        if speeds.is_empty() {
            debug!("Keine Schreibgeschwindigkeiten gemeldet");
        } else {
            info!(
                "Schreibgeschwindigkeiten (1x = {one_x} kB/s): {}",
                speeds
                    .iter()
                    .map(|s| format!("{:.1}x ({} kB/s)", s.factor_for(profile.unwrap_or(0)), s.write_kbps))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }

        // --- mode page 05 ----------------------------------------------------------------------
        // Every format except the plus ones uses mode page 05 – CDs very much included.
        let mut write_page_len = None;
        if writable.is_some_and(|p| !matches!(p, Profile::DvdPlusR | Profile::DvdPlusRw)) {
            match self.exec_in(&cdb::mode_sense_10(cdb::MODE_PAGE_WRITE_PARAMETERS, 64), 64, T_NORMAL, true) {
                Ok(d) => {
                    debug!("MODE SENSE(10) Seite 05: {}", hex::bytes(&d));
                    match mmc::parse_write_parameters_page(&d) {
                        Some(page) => {
                            info!(
                                "Write-Parameters-Seite: Länge 0x{:02X}, Write Type {}, TestWrite={}, BUFE={}, Track Mode {}, Data Block Type {}",
                                page.page_len, page.write_type, page.test_write, page.underrun_proof, page.track_mode, page.data_block_type
                            );
                            write_page_len = Some(page.page_len);
                        }
                        None => hints.push("Die Write-Parameters-Seite (05) kam nicht in erwarteter Form zurück.".into()),
                    }
                }
                Err(e) if e.is_disconnected() => return Err(e),
                Err(e) => {
                    warn!("MODE SENSE(10) Seite 05 fehlgeschlagen: {e}");
                    hints.push("Das Laufwerk liefert die Write-Parameters-Seite nicht – ohne sie lässt sich der Schreibmodus nicht setzen.".into());
                }
            }
        }

        // --- verdict ----------------------------------------------------------------------------
        let underrun_proof = support.is_some_and(|w| w.underrun_proof);
        let can_simulate = writable.is_some_and(|p| p.can_simulate()) && support.is_some_and(|w| w.test_write);
        let write_type = writable.map(|p| match p {
            // The overwritable formats have no disc-at-once; they simply take writes.
            Profile::DvdMinusRwRestricted | Profile::DvdPlusRw => WriteType::Packet,
            Profile::CdR | Profile::CdRw => WriteType::Tao,
            _ => WriteType::Dao,
        });
        let (burnable, verdict) = verdict_for(writable, &disc, damaged, next_writable, write_page_len, &profile_name);

        if !underrun_proof && burnable {
            hints.push("Das Laufwerk meldet keinen Underrun-Schutz – langsam brennen und das Handy in Ruhe lassen.".into());
        }
        if burnable && !can_simulate {
            hints.push("Dieser Rohling kann nicht simuliert werden (nur DVD-R/-RW können das) – der nächste Brand ist echt.".into());
        }

        let info = BlankInfo {
            profile,
            profile_name,
            writable,
            write_type,
            disc_status: disc.as_ref().map(|d| d.disc_status.to_string()),
            erasable: disc.as_ref().is_some_and(|d| d.erasable),
            sessions: disc.as_ref().map(|d| d.sessions).unwrap_or(0),
            capacity_blocks,
            capacity_source,
            next_writable,
            free_blocks,
            damaged,
            speeds,
            one_x_kbps: one_x,
            write_page_len,
            underrun_proof,
            can_simulate,
            burnable,
            verdict,
            hints,
            ms: started.elapsed().as_millis() as u64,
        };
        info!("Rohling-Urteil: {} – {}", info.short(), info.verdict);
        for h in &info.hints {
            info!("  Hinweis: {h}");
        }
        info!("=== ROHLING GEPRÜFT ({} ms) ===", info.ms);
        Ok(info)
    }

    /// GET PERFORMANCE type 3, asked twice: once to learn how many descriptors exist, once to get
    /// them. Drives that announce only one descriptor when asked for zero are the reason libburn
    /// asks twice as well.
    fn write_speeds(&mut self, hints: &mut Vec<String>) -> Result<Vec<mmc::WriteSpeed>, CmdError> {
        let head = match self.exec_in(&cdb::get_performance_write_speeds(0), cdb::performance_alloc(0) as usize, T_NORMAL, true) {
            Ok(d) => d,
            Err(e) if e.is_disconnected() => return Err(e),
            Err(e) => {
                debug!("GET PERFORMANCE (Kopf) fehlgeschlagen: {e}");
                hints.push("Das Laufwerk nennt keine Schreibgeschwindigkeiten – es bleibt bei seiner eigenen Wahl.".into());
                return Ok(Vec::new());
            }
        };
        // The header's data length counts everything after its own four bytes.
        let count = u32::from_be_bytes([head[0], head[1], head[2], head[3]]).saturating_sub(4) / 16;
        let count = (count as u16).clamp(1, 16);
        let alloc = cdb::performance_alloc(count) as usize;
        match self.exec_in(&cdb::get_performance_write_speeds(count), alloc, T_NORMAL, true) {
            Ok(d) => {
                debug!("GET PERFORMANCE ({count} Deskriptoren): {}", hex::bytes(&d));
                let mut speeds = mmc::parse_write_speeds(&d).unwrap_or_default();
                speeds.sort_by_key(|s| s.write_kbps);
                speeds.dedup_by_key(|s| s.write_kbps);
                Ok(speeds)
            }
            Err(e) if e.is_disconnected() => Err(e),
            Err(e) => {
                debug!("GET PERFORMANCE (Deskriptoren) fehlgeschlagen: {e}");
                Ok(Vec::new())
            }
        }
    }
}

/// The verdict in one sentence, plus whether we would start a burn. Split out so the decision
/// table can be tested on its own, without a drive.
fn verdict_for(
    writable: Option<Profile>,
    disc: &Option<mmc::DiscInfo>,
    damaged: bool,
    next_writable: Option<u32>,
    write_page_len: Option<u8>,
    profile_name: &str,
) -> (bool, String) {
    let Some(p) = writable else {
        return (false, format!("{profile_name} lässt sich nicht beschreiben – für einen Brand einen Rohling einlegen."));
    };
    if damaged {
        return (false, "Der Rohling hat einen abgebrochenen Brand und lässt sich nicht weiter beschreiben.".into());
    }
    // Disc status 0 = blank, 1 = appendable, 2 = complete. Rewritable media that are full can be
    // blanked; write-once media that are full are done.
    match disc.as_ref().map(|d| d.status_code) {
        Some(2) if p.rewritable() => {
            return (false, format!("Der {} ist voll – vor dem Brennen löschen.", p.text()));
        }
        Some(2) => {
            return (false, format!("Der {} ist abgeschlossen und kann nicht mehr beschrieben werden.", p.text()));
        }
        Some(1) if !p.rewritable() => {
            return (false, format!("Auf dem {} liegt schon eine Session. Anhängen kann Silberling nicht – bitte einen leeren Rohling.", p.text()));
        }
        _ => {}
    }
    if next_writable.is_none() {
        return (false, format!("Der {} meldet keine gültige Schreibposition.", p.text()));
    }
    if write_page_len.is_none() && !matches!(p, Profile::DvdPlusR | Profile::DvdPlusRw) {
        return (false, format!("Für den {} fehlt die Write-Parameters-Seite – ohne sie lässt sich der Schreibmodus nicht setzen.", p.text()));
    }
    (true, format!("{} ist bereit zum Brennen.", p.text()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::bot::BotEndpoints;
    use crate::usb::bot::fake::{FakeUsb, Step, csw};

    const EP: BotEndpoints = BotEndpoints { interface: 0, ep_in: 0x81, ep_out: 0x02, max_packet_in: 512, max_packet_out: 512 };

    /// One successful command: CBW out, data in, CSW in.
    fn ok(tag: u32, data: Vec<u8>) -> Vec<Step> {
        vec![Step::Out(Ok(31)), Step::In(Ok(data)), Step::In(Ok(csw(tag, 0, 0)))]
    }

    fn config_dvd_minus_r() -> Vec<u8> {
        let mut d = vec![0u8; 8];
        d[0..4].copy_from_slice(&0u32.to_be_bytes()); // data length, patched below
        d[6..8].copy_from_slice(&0x0011u16.to_be_bytes()); // current profile: DVD-R
        // Feature 0x002F: BUF | TestWrite | DVD-RW, current.
        d.extend_from_slice(&[0x00, 0x2F, 0x01, 4, 0x40 | 0x04 | 0x02, 0, 0, 0]);
        // Feature 0x0021 with link sizes 8 and 16.
        d.extend_from_slice(&[0x00, 0x21, 0x01, 8, 0, 0, 0, 2, 8, 16, 0, 0]);
        let len = (d.len() - 4) as u32;
        d[0..4].copy_from_slice(&len.to_be_bytes());
        d
    }

    fn disc_info(status: u8, erasable: bool) -> Vec<u8> {
        let mut d = vec![0u8; 32];
        d[1] = 30;
        d[2] = status | ((status & 0x03) << 2) | ((erasable as u8) << 4);
        d[3] = 1; // first track
        d[4] = 1; // sessions LSB
        d[6] = 1; // last track LSB
        d
    }

    fn track_info(nwa: u32, free: u32, blank: bool, damage: bool) -> Vec<u8> {
        let mut d = vec![0u8; 36];
        d[1] = 34;
        d[2] = 1;
        d[3] = 1;
        d[5] = if damage { 0x20 } else { 0 };
        d[6] = if blank { 0x40 } else { 0 };
        d[7] = 0x01; // NWA valid
        d[12..16].copy_from_slice(&nwa.to_be_bytes());
        d[16..20].copy_from_slice(&free.to_be_bytes());
        d[24..28].copy_from_slice(&free.to_be_bytes());
        d
    }

    /// `kind`: 2 = formatted (describes the disc), 3 = no media present (describes the drive).
    fn format_capacities(blocks: u32, kind: u8) -> Vec<u8> {
        let mut d = vec![0u8, 0, 0, 8];
        d.extend_from_slice(&blocks.to_be_bytes());
        d.extend_from_slice(&[kind, 0x00, 0x08, 0x00]);
        d
    }

    fn performance(speeds: &[u32]) -> Vec<u8> {
        let mut d = ((speeds.len() * 16 + 4) as u32).to_be_bytes().to_vec();
        d.extend_from_slice(&[0, 0, 0, 0]);
        for &kbps in speeds {
            let mut desc = vec![0u8; 16];
            desc[4..8].copy_from_slice(&2_298_495u32.to_be_bytes());
            desc[8..12].copy_from_slice(&kbps.to_be_bytes());
            desc[12..16].copy_from_slice(&kbps.to_be_bytes());
            d.extend_from_slice(&desc);
        }
        d
    }

    fn mode_page_5(page_len: u8) -> Vec<u8> {
        let mut d = vec![0u8; 8];
        d.extend_from_slice(&[0x05, page_len, 0x00, 0x05, 0x08, 0x00]);
        d
    }

    /// A blank DVD-R in a drive that can do everything.
    fn blank_dvd_r_drive() -> Drive<FakeUsb> {
        let mut steps = vec![Step::Control(Ok(vec![0]))];
        let speeds = performance(&[1385, 5540]);
        for (tag, data) in [
            (1, config_dvd_minus_r()),
            (2, disc_info(0, false)),
            (3, track_info(0, 2_298_496, true, false)),
            (4, format_capacities(2_298_496, 2)),
            (5, speeds[..8].to_vec()),
            (6, speeds),
            (7, mode_page_5(0x32)),
        ] {
            steps.extend(ok(tag, data));
        }
        Drive::open(FakeUsb::new(steps), EP, "Test")
    }

    #[test]
    fn blank_dvd_r_is_ready_to_burn() {
        let info = blank_dvd_r_drive().inspect_medium().unwrap();
        assert!(info.burnable, "{}", info.verdict);
        assert_eq!(info.writable, Some(Profile::DvdMinusR));
        assert_eq!(info.write_type, Some(WriteType::Dao));
        assert_eq!(info.next_writable, Some(0));
        assert_eq!(info.capacity_blocks, Some(2_298_496));
        assert_eq!(info.capacity_mib(), Some(4489));
        assert_eq!(info.write_page_len, Some(0x32));
        assert!(info.underrun_proof, "feature 0x002F says BUF");
        assert!(info.can_simulate, "DVD-R plus a drive offering Test Write");
        assert_eq!(info.speeds.len(), 2);
        assert!((info.speeds[0].factor_for(0x11) - 1.0).abs() < 0.01, "slowest first");
    }

    #[test]
    fn the_inspection_writes_nothing() {
        let mut d = blank_dvd_r_drive();
        d.inspect_medium().unwrap();
        let opcodes: Vec<u8> = d.bot.io().written.borrow().iter().map(|cbw| cbw[15]).collect();
        for op in &opcodes {
            assert!(
                !matches!(*op, cdb::WRITE_10 | cdb::WRITE_12 | cdb::MODE_SELECT_10 | cdb::FORMAT_UNIT | cdb::BLANK | cdb::RESERVE_TRACK | cdb::CLOSE_TRACK_SESSION),
                "inspection sent {} – it must stay read-only",
                cdb::opcode_name(*op)
            );
        }
        assert_eq!(opcodes.len(), 7, "exactly the seven read-only commands");
    }

    #[test]
    fn the_track_number_follows_the_profile() {
        // Sequential media: the last track of the last session. Overwritable: always track 1.
        assert_eq!(nwa_track(Profile::DvdMinusR, 3), 3);
        assert_eq!(nwa_track(Profile::DvdMinusR, 0), 1, "never ask about track 0");
        assert_eq!(nwa_track(Profile::DvdPlusRw, 7), 1);
        assert_eq!(nwa_track(Profile::DvdMinusRwRestricted, 7), 1);
        assert_eq!(nwa_track(Profile::DvdPlusR, 7), 0xFF, "the invisible track");
    }

    #[test]
    fn a_pressed_dvd_is_refused_politely() {
        let mut d = vec![0u8; 8];
        d[0..4].copy_from_slice(&4u32.to_be_bytes());
        d[6..8].copy_from_slice(&0x0010u16.to_be_bytes()); // DVD-ROM
        let mut steps = vec![Step::Control(Ok(vec![0]))];
        steps.extend(ok(1, d));
        steps.extend(ok(2, disc_info(2, false)));
        steps.extend(ok(3, format_capacities(2_295_104, 2)));
        steps.extend(ok(4, performance(&[])[..8].to_vec()));
        steps.extend(ok(5, performance(&[])));
        let info = Drive::open(FakeUsb::new(steps), EP, "Test").inspect_medium().unwrap();
        assert!(!info.burnable);
        assert!(info.verdict.contains("nicht beschreiben"), "{}", info.verdict);
        assert_eq!(info.writable, None);
    }

    #[test]
    fn verdicts_cover_the_states_we_can_reach() {
        let blank = Some(mmc::parse_disc_info(&disc_info(0, false)).unwrap());
        let full = Some(mmc::parse_disc_info(&disc_info(2, false)).unwrap());
        let appendable = Some(mmc::parse_disc_info(&disc_info(1, false)).unwrap());

        let (ok_, text) = verdict_for(Some(Profile::DvdMinusR), &blank, false, Some(0), Some(0x32), "DVD-R");
        assert!(ok_, "{text}");

        // A damaged track beats everything else.
        let (bad, text) = verdict_for(Some(Profile::DvdMinusR), &blank, true, Some(0), Some(0x32), "DVD-R");
        assert!(!bad && text.contains("abgebrochenen Brand"), "{text}");

        // Write-once and full: done. Rewritable and full: blank it.
        let (_, once) = verdict_for(Some(Profile::DvdMinusR), &full, false, Some(0), Some(0x32), "DVD-R");
        assert!(once.contains("abgeschlossen"), "{once}");
        let (_, rw) = verdict_for(Some(Profile::DvdPlusRw), &full, false, Some(0), None, "DVD+RW");
        assert!(rw.contains("löschen"), "{rw}");

        // A half-written write-once disc: we do not append.
        let (bad, text) = verdict_for(Some(Profile::DvdPlusR), &appendable, false, Some(100), None, "DVD+R");
        assert!(!bad && text.contains("Anhängen"), "{text}");

        // The plus formats need no mode page 05, the minus formats do.
        let (plus, _) = verdict_for(Some(Profile::DvdPlusR), &blank, false, Some(0), None, "DVD+R");
        assert!(plus, "DVD+R does not use mode page 05");
        let (minus, text) = verdict_for(Some(Profile::DvdMinusR), &blank, false, Some(0), None, "DVD-R");
        assert!(!minus && text.contains("Write-Parameters-Seite"), "{text}");
    }

    #[test]
    fn waits_while_the_drive_is_still_reading_the_disc_in() {
        let mut none = vec![0u8; 8];
        none[0..4].copy_from_slice(&4u32.to_be_bytes()); // current profile 0: nothing (yet)
        let mut sense = vec![0u8; 18];
        sense[0] = 0x70;
        sense[2] = 0x02;
        sense[7] = 10;
        sense[12] = 0x04;
        sense[13] = 0x01; // becoming ready
        let mut steps = vec![Step::Control(Ok(vec![0]))];
        steps.extend(ok(1, none));
        steps.extend([Step::Out(Ok(31)), Step::In(Ok(csw(2, 0, 1)))]);
        steps.extend(ok(3, sense));
        let speeds = performance(&[1385, 5540]);
        for (tag, data) in [
            (4, config_dvd_minus_r()),
            (5, disc_info(0, false)),
            (6, track_info(0, 2_298_496, true, false)),
            (7, format_capacities(2_298_496, 2)),
            (8, speeds[..8].to_vec()),
            (9, speeds),
            (10, mode_page_5(0x32)),
        ] {
            steps.extend(ok(tag, data));
        }
        let info = Drive::open(FakeUsb::new(steps), EP, "Test").inspect_medium().unwrap();
        assert_eq!(info.writable, Some(Profile::DvdMinusR), "{}", info.verdict);
        assert!(info.burnable);
    }
}

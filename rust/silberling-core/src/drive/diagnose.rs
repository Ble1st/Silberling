//! "Diagnose-Dump": runs every read-only status command we know, decodes what we can and dumps
//! the raw bytes of everything, so a single exported log answers "what does this drive do?".
//! Nothing here changes drive state (no eject, no lock, no key exchange beyond RPC state).

use std::fmt::Write;
use std::time::Instant;

use log::info;

use super::{CmdError, Drive, T_NORMAL, T_SHORT};
use crate::hex;
use crate::scsi::cdb;
use crate::scsi::mmc;
use crate::usb::UsbIo;

impl<I: UsbIo> Drive<I> {
    pub fn diagnose(&mut self) -> String {
        let started = Instant::now();
        info!("=== DIAGNOSE-DUMP gestartet ===");
        let mut out = String::new();
        let _ = writeln!(out, "Silberling Diagnose-Dump für „{}“ (Sitzung offen seit {} s)", self.label, self.uptime().as_secs());
        let _ = writeln!(out, "USB: {}", self.bot.io().describe());
        let ep = self.bot.endpoints();
        let _ = writeln!(
            out,
            "Interface {}: IN 0x{:02X}/{} B, OUT 0x{:02X}/{} B, Max-LUN {}, benutzte LUN {}",
            ep.interface,
            ep.ep_in,
            ep.max_packet_in,
            ep.ep_out,
            ep.max_packet_out,
            self.max_lun,
            self.bot.lun()
        );
        let _ = writeln!(out, "BOT-Statistik: {:?}", self.bot.stats());

        self.diag(&mut out, "INQUIRY (96 B)", &cdb::inquiry(96), 96, |d| format!("{:?}", mmc::parse_inquiry(d)));
        self.diag(&mut out, "TEST UNIT READY", &cdb::test_unit_ready(), 0, |_| "bereit".into());
        self.diag(&mut out, "REQUEST SENSE", &cdb::request_sense(18), 18, |d| {
            crate::scsi::sense::Sense::parse(d).map(|s| s.describe()).unwrap_or_else(|| "nicht auswertbar".into())
        });
        self.diag(&mut out, "GET CONFIGURATION (Kopf)", &cdb::get_configuration(0, 0, 8), 8, |d| {
            mmc::parse_configuration(d).map(|c| format!("Datenlänge {}, Profil 0x{:04X} {}", c.data_length, c.current_profile, c.current_profile_name)).unwrap_or_default()
        });
        self.diag(&mut out, "GET CONFIGURATION (alle Features)", &cdb::get_configuration(0, 0, 4096), 4096, |d| match mmc::parse_configuration(d) {
            Some(c) => {
                let mut s = format!("aktuelles Profil 0x{:04X} {}\n", c.current_profile, c.current_profile_name);
                for p in &c.profiles {
                    let _ = writeln!(s, "  Profil 0x{:04X} {}{}", p.code, p.name, if p.current { " (aktuell)" } else { "" });
                }
                for f in &c.features {
                    let _ = writeln!(s, "  Feature 0x{:04X} {:<32} v{} cur={} pers={} {}", f.code, f.name, f.version, f.current as u8, f.persistent as u8, f.detail);
                }
                s
            }
            None => "nicht auswertbar".into(),
        });
        self.diag(&mut out, "MODE SENSE(10) Seite 2A", &cdb::mode_sense_10(0x2A, 256), 256, |d| format!("{:?}", mmc::parse_capabilities_page(d)));
        self.diag(&mut out, "GET EVENT STATUS (Media)", &cdb::get_event_status_notification(0x10, 8), 8, |d| format!("{:?}", mmc::parse_media_event(d)));
        self.diag(&mut out, "GET EVENT STATUS (Operational+Power)", &cdb::get_event_status_notification(0x06, 8), 8, |d| {
            if d.len() >= 4 { format!("NEA={} Klasse {} unterstützte Klassen 0x{:02X}", d[2] >> 7, d[2] & 7, d[3]) } else { String::new() }
        });
        self.diag(&mut out, "MECHANISM STATUS", &cdb::mechanism_status(8), 8, |d| format!("{:?}", mmc::parse_mechanism_status(d)));
        self.diag(&mut out, "REPORT KEY (RPC-Status/Region des Laufwerks)", &cdb::report_key_rpc_state(), 8, |d| format!("{:?}", mmc::parse_rpc_state(d)));

        let ready = self.exec(&cdb::test_unit_ready(), crate::usb::bot::DataPhase::None, T_SHORT, false).is_ok();
        if ready {
            self.diag(&mut out, "READ CAPACITY(10)", &cdb::read_capacity_10(), 8, |d| format!("{:?}", mmc::parse_capacity(d)));
            self.diag(&mut out, "READ DISC INFORMATION", &cdb::read_disc_information(34), 34, |d| format!("{:?}", mmc::parse_disc_info(d)));
            self.diag(&mut out, "READ TOC", &cdb::read_toc(804), 804, |d| format!("{:?}", mmc::parse_toc(d)));
            self.diag(&mut out, "READ DVD STRUCTURE (physisch)", &cdb::read_dvd_structure(0x00, 0, 2052), 2052, |d| format!("{:?}", mmc::parse_dvd_physical(d)));
            self.diag(&mut out, "READ DVD STRUCTURE (Copyright/Region)", &cdb::read_dvd_structure(0x01, 0, 8), 8, |d| format!("{:?}", mmc::parse_dvd_copyright(d)));
        } else {
            let _ = writeln!(out, "\n--- Medienbefehle übersprungen: Laufwerk nicht bereit (kein Medium?) ---");
        }

        let _ = writeln!(out, "\nBOT-Statistik danach: {:?}", self.bot.stats());
        let _ = writeln!(out, "Dauer: {} ms", started.elapsed().as_millis());
        info!("Diagnose-Dump:\n{out}");
        info!("=== DIAGNOSE-DUMP fertig ({} ms) ===", started.elapsed().as_millis());
        out
    }

    fn diag(&mut self, out: &mut String, title: &str, cdb_bytes: &[u8], alloc: usize, decode: impl Fn(&[u8]) -> String) {
        let _ = writeln!(out, "\n--- {title} ---\nCDB {}", hex::bytes(cdb_bytes));
        let started = Instant::now();
        let result = if alloc == 0 {
            self.exec(cdb_bytes, crate::usb::bot::DataPhase::None, T_NORMAL, false).map(|_| Vec::new())
        } else {
            self.exec_in(cdb_bytes, alloc, T_NORMAL, false)
        };
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        match result {
            Ok(data) => {
                let _ = writeln!(out, "OK, {} Bytes, {ms:.1} ms", data.len());
                let decoded = decode(&data);
                if !decoded.is_empty() {
                    let _ = writeln!(out, "{}", decoded.trim_end());
                }
                if !data.is_empty() {
                    let _ = writeln!(out, "{}", hex::dump(&data[..data.len().min(1024)]));
                    if data.len() > 1024 {
                        let _ = writeln!(out, "… ({} weitere Bytes)", data.len() - 1024);
                    }
                }
            }
            Err(e @ CmdError::Check(_)) => {
                let _ = writeln!(out, "FEHLER nach {ms:.1} ms: {e}");
            }
            Err(e) => {
                let _ = writeln!(out, "TRANSPORTFEHLER nach {ms:.1} ms: {e}");
            }
        }
    }
}

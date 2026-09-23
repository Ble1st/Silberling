//! What can go wrong while burning, in plain German (`KONZEPT-BRENNEN.md` §7).
//!
//! Unlike [`crate::source::ReadError`] there is no "retry" category: a failed WRITE on a
//! sequential medium has used up its position, so every error here ends the burn.

use std::fmt;
use std::time::Duration;

use crate::drive::CmdError;
use crate::image::ImageError;

#[derive(Debug, Clone)]
pub enum WriteError {
    /// A SCSI command failed. `lba` is set for WRITE.
    Command { what: &'static str, lba: Option<u32>, error: CmdError },
    /// An IMMED command did not finish within its limit.
    Timeout { what: &'static str, after: Duration },
    /// The drive answered, but not with anything we can read.
    Unparsable { what: &'static str, raw: String },
    /// The medium is not in a state we can write to (no valid NWA, damaged track, …).
    NotWritable(String),
    /// The image does not fit.
    NoSpace { needed: u32, free: u32 },
    /// Simulation was requested but the drive did not take the Test Write bit. Nothing has been
    /// written – we stop *before* the first WRITE, because going on would burn for real.
    SimulationRefused { page: String },
    /// Something this profile/drive combination cannot do (e.g. simulating on DVD+R).
    Unsupported(String),
    /// The image could not be read.
    Source(ImageError),
    /// The user cancelled.
    Aborted { lba: u32 },
}

impl WriteError {
    pub fn is_disconnected(&self) -> bool {
        matches!(self, WriteError::Command { error, .. } if error.is_disconnected())
    }

    /// Short machine-readable kind for the UI/JSON.
    pub fn code(&self) -> &'static str {
        match self {
            e if e.is_disconnected() => "getrennt",
            WriteError::Command { error: CmdError::Check(Some(s)), .. } => match (s.key, s.asc, s.ascq) {
                (_, 0x27, _) => "schreibgeschuetzt",
                (_, 0x30, _) => "medium_inkompatibel",
                (_, 0x0C, 0x09) => "datenstrom_abgerissen",
                (_, 0x73, _) => "kalibrierung",
                (_, 0x21, 0x02) => "adressfehler",
                (_, 0x72, _) => "abschliessen",
                (_, 0x09, _) => "spurfolge",
                (0x3, _, _) => "medienfehler",
                (0x4, _, _) => "hardware",
                _ => "befehl",
            },
            WriteError::Command { .. } => "befehl",
            WriteError::Timeout { .. } => "zeitueberschreitung",
            WriteError::Unparsable { .. } => "antwort_unlesbar",
            WriteError::NotWritable(_) => "nicht_beschreibbar",
            WriteError::NoSpace { .. } => "zu_gross",
            WriteError::SimulationRefused { .. } => "simulation_abgelehnt",
            WriteError::Unsupported(_) => "nicht_unterstuetzt",
            WriteError::Source(_) => "quelle",
            WriteError::Aborted { .. } => "abgebrochen",
        }
    }

    /// One German sentence for the user.
    pub fn hint(&self) -> String {
        let at = |lba: &Option<u32>| lba.map(|l| format!(" (bei Sektor {l})")).unwrap_or_default();
        match self {
            e if e.is_disconnected() => "Das Laufwerk wurde während des Brennens getrennt. Ein einmal beschreibbarer Rohling ist damit meist unbrauchbar.".into(),
            WriteError::Command { what, lba, error: CmdError::Check(Some(s)) } => {
                let text = match (s.key, s.asc, s.ascq) {
                    (_, 0x27, _) => "Der Rohling ist schreibgeschützt oder bereits abgeschlossen.",
                    (_, 0x30, 0x05) => "Dieser Rohling passt nicht zum gewählten Verfahren.",
                    (_, 0x30, _) => "Das Laufwerk kann diesen Rohlingstyp nicht beschreiben.",
                    (_, 0x0C, 0x09) => "Die Daten kamen nicht schnell genug – niedrigere Geschwindigkeit wählen.",
                    (_, 0x73, _) => "Rohling oder Laufwerk verweigern die Leistungskalibrierung – anderer Rohling.",
                    (_, 0x21, 0x02) => "Interner Fehler: die Schreibposition passt nicht zum sequenziellen Modus. Bitte Log schicken.",
                    (_, 0x72, _) => "Das Abschließen der Disc ist fehlgeschlagen.",
                    (_, 0x09, _) => "Das Laufwerk konnte der Spur nicht folgen – Erschütterung oder schlechter Rohling.",
                    (0x3, 0x0C, _) => "Schreibfehler auf dem Rohling.",
                    _ => return format!("{what} fehlgeschlagen{}: {}", at(lba), error_hint(self)),
                };
                format!("{text}{}", at(lba))
            }
            WriteError::Command { what, lba, error } => format!("{what} fehlgeschlagen{}: {}", at(lba), error.hint()),
            WriteError::Timeout { what, after } => format!("{what} ist nach {} s nicht fertig geworden.", after.as_secs()),
            WriteError::Unparsable { what, .. } => format!("Die Antwort des Laufwerks auf {what} war nicht lesbar."),
            WriteError::NotWritable(why) => format!("Der Rohling ist nicht beschreibbar: {why}"),
            WriteError::NoSpace { needed, free } => format!(
                "Das Image ist zu groß: {:.0} MiB nötig, {:.0} MiB frei.",
                *needed as f64 / 512.0,
                *free as f64 / 512.0
            ),
            WriteError::SimulationRefused { .. } => "Das Laufwerk hat den Simulationsmodus nicht übernommen. Abgebrochen, bevor etwas geschrieben wurde.".into(),
            WriteError::Unsupported(why) => why.clone(),
            WriteError::Source(e) => format!("Die Quelle ließ sich nicht lesen: {e}"),
            WriteError::Aborted { lba } => format!("Abgebrochen bei Sektor {lba}."),
        }
    }
}

fn error_hint(e: &WriteError) -> String {
    match e {
        WriteError::Command { error, .. } => error.hint(),
        _ => String::new(),
    }
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WriteError::Command { what, lba, error } => {
                write!(f, "{what}")?;
                if let Some(l) = lba {
                    write!(f, " bei LBA {l}")?;
                }
                write!(f, ": {error}")
            }
            WriteError::Unparsable { what, raw } => write!(f, "{what}: Antwort unlesbar [{raw}]"),
            WriteError::SimulationRefused { page } => write!(f, "Test-Write nicht übernommen, Seite 05 danach: {page}"),
            other => write!(f, "{}", other.hint()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scsi::sense::Sense;

    fn check(key: u8, asc: u8, ascq: u8) -> CmdError {
        let mut d = [0u8; 18];
        d[0] = 0x70;
        d[2] = key;
        d[12] = asc;
        d[13] = ascq;
        CmdError::Check(Sense::parse(&d))
    }

    #[test]
    fn sense_codes_map_to_the_texts_of_the_concept() {
        let e = WriteError::Command { what: "WRITE(10)", lba: Some(4711), error: check(3, 0x0C, 0x09) };
        assert_eq!(e.code(), "datenstrom_abgerissen");
        assert_eq!(e.hint(), "Die Daten kamen nicht schnell genug – niedrigere Geschwindigkeit wählen. (bei Sektor 4711)");
        let e = WriteError::Command { what: "WRITE(10)", lba: Some(0), error: check(5, 0x21, 0x02) };
        assert_eq!(e.code(), "adressfehler");
        assert!(e.hint().starts_with("Interner Fehler"));
        let e = WriteError::Command { what: "CLOSE TRACK/SESSION", lba: None, error: check(5, 0x72, 0x03) };
        assert_eq!(e.hint(), "Das Abschließen der Disc ist fehlgeschlagen.");
        assert_eq!(WriteError::Command { what: "x", lba: None, error: check(5, 0x27, 0) }.code(), "schreibgeschuetzt");
        assert_eq!(WriteError::Command { what: "x", lba: None, error: check(3, 0x73, 3) }.code(), "kalibrierung");
        // Unknown sense falls back to the generic drive text.
        let e = WriteError::Command { what: "RESERVE TRACK", lba: None, error: check(5, 0x24, 0) };
        assert_eq!(e.code(), "befehl");
        assert!(e.hint().starts_with("RESERVE TRACK fehlgeschlagen: "), "{}", e.hint());
    }

    #[test]
    fn disconnect_is_recognised_first() {
        use crate::usb::UsbError;
        use crate::usb::bot::{BotError, Phase};
        let e = WriteError::Command {
            what: "WRITE(10)",
            lba: Some(64),
            error: CmdError::Transport(BotError::Usb { phase: Phase::DataOut, error: UsbError::Disconnected }),
        };
        assert!(e.is_disconnected());
        assert_eq!(e.code(), "getrennt");
    }

    #[test]
    fn space_is_reported_in_mib() {
        assert_eq!(WriteError::NoSpace { needed: 512 * 700, free: 512 * 650 }.hint(), "Das Image ist zu groß: 700 MiB nötig, 650 MiB frei.");
    }
}

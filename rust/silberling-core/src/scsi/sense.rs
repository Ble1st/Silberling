//! Sense data (SPC-4 §4.5): fixed (0x70/0x71) and descriptor (0x72/0x73) format, decoded into
//! the standard T10 wording (for the log, greppable) plus a short German hint for the UI.

use serde::Serialize;

use crate::hex;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sense {
    pub response_code: u8,
    pub key: u8,
    pub asc: u8,
    pub ascq: u8,
    /// Fixed format INFORMATION field when VALID is set (e.g. the failing LBA).
    pub information: Option<u32>,
    /// Progress indication of a long-running command, 0..=65535 for 0..100 % (SPC-4 4.5.2.4.4).
    /// Only there with sense key NO SENSE or NOT READY and SKSV set – which is what a drive
    /// finalizing or formatting in the background answers to TEST UNIT READY.
    pub progress: Option<u16>,
    pub raw: String,
}

impl Sense {
    pub fn parse(data: &[u8]) -> Option<Sense> {
        let response_code = *data.first()? & 0x7F;
        let raw = hex::bytes(data);
        match response_code {
            0x70 | 0x71 => {
                if data.len() < 14 {
                    return None;
                }
                let valid = data[0] & 0x80 != 0;
                let key = data[2] & 0x0F;
                // Sense-key specific bytes 15–17; bit 7 of byte 15 is SKSV ("these are valid").
                let progress = match data.get(15..18) {
                    Some(&[sks, hi, lo]) if sks & 0x80 != 0 && matches!(key, 0x0 | 0x2) => Some(u16::from_be_bytes([hi, lo])),
                    _ => None,
                };
                Some(Sense {
                    response_code,
                    key,
                    asc: data[12],
                    ascq: data[13],
                    information: valid.then(|| u32::from_be_bytes([data[3], data[4], data[5], data[6]])),
                    progress,
                    raw,
                })
            }
            0x72 | 0x73 => {
                if data.len() < 4 {
                    return None;
                }
                let key = data[1] & 0x0F;
                // Descriptors start at byte 8; type 0x02 is the sense-key specific one, laid out
                // like the fixed-format bytes 15–17 at its offsets 4–6.
                let mut progress = None;
                let mut rest = data.get(8..).unwrap_or_default();
                while let [kind, len, ..] = *rest {
                    let end = (2 + len as usize).min(rest.len());
                    if kind == 0x02 && end >= 7 && rest[4] & 0x80 != 0 && matches!(key, 0x0 | 0x2) {
                        progress = Some(u16::from_be_bytes([rest[5], rest[6]]));
                    }
                    rest = &rest[end..];
                }
                Some(Sense { response_code, key, asc: data[2], ascq: data[3], information: None, progress, raw })
            }
            _ => None,
        }
    }

    pub fn key_name(&self) -> &'static str {
        sense_key_name(self.key)
    }

    pub fn asc_text(&self) -> String {
        asc_text(self.asc, self.ascq)
    }

    /// Log form: `2/3A/02 NOT READY: MEDIUM NOT PRESENT - TRAY OPEN`.
    pub fn describe(&self) -> String {
        let info = self.information.map(|i| format!(" (INFORMATION={i})")).unwrap_or_default();
        let progress = self.progress_percent().map(|p| format!(" [Fortschritt {p:.1} %]")).unwrap_or_default();
        format!("{:X}/{:02X}/{:02X} {}: {}{info}{progress}", self.key, self.asc, self.ascq, self.key_name(), self.asc_text())
    }

    /// [`Sense::progress`] as a percentage.
    pub fn progress_percent(&self) -> Option<f32> {
        self.progress.map(|p| f32::from(p) * 100.0 / 65536.0)
    }

    /// Short German text for the UI.
    pub fn hint(&self) -> String {
        german_hint(self.key, self.asc, self.ascq)
    }

    pub fn is_unit_attention(&self) -> bool {
        self.key == 0x6
    }

    pub fn is_medium_not_present(&self) -> bool {
        self.asc == 0x3A
    }

    pub fn is_becoming_ready(&self) -> bool {
        self.key == 0x2 && self.asc == 0x04 && matches!(self.ascq, 0x01 | 0x07 | 0x08)
    }
}

pub fn sense_key_name(key: u8) -> &'static str {
    match key {
        0x0 => "NO SENSE",
        0x1 => "RECOVERED ERROR",
        0x2 => "NOT READY",
        0x3 => "MEDIUM ERROR",
        0x4 => "HARDWARE ERROR",
        0x5 => "ILLEGAL REQUEST",
        0x6 => "UNIT ATTENTION",
        0x7 => "DATA PROTECT",
        0x8 => "BLANK CHECK",
        0x9 => "VENDOR SPECIFIC",
        0xA => "COPY ABORTED",
        0xB => "ABORTED COMMAND",
        0xD => "VOLUME OVERFLOW",
        0xE => "MISCOMPARE",
        _ => "RESERVED",
    }
}

/// ASC/ASCQ texts relevant to MMC drives (T10 SPC/MMC tables).
pub fn asc_text(asc: u8, ascq: u8) -> String {
    let text = match (asc, ascq) {
        (0x00, 0x00) => "NO ADDITIONAL SENSE INFORMATION",
        (0x00, 0x11) => "AUDIO PLAY OPERATION IN PROGRESS",
        (0x00, 0x12) => "AUDIO PLAY OPERATION PAUSED",
        (0x00, 0x13) => "AUDIO PLAY OPERATION SUCCESSFULLY COMPLETED",
        (0x00, 0x14) => "AUDIO PLAY OPERATION STOPPED DUE TO ERROR",
        (0x00, 0x15) => "NO CURRENT AUDIO STATUS TO RETURN",
        (0x00, 0x16) => "OPERATION IN PROGRESS",
        (0x02, 0x00) => "NO SEEK COMPLETE",
        (0x04, 0x00) => "LOGICAL UNIT NOT READY, CAUSE NOT REPORTABLE",
        (0x04, 0x01) => "LOGICAL UNIT IS IN PROCESS OF BECOMING READY",
        (0x04, 0x02) => "LOGICAL UNIT NOT READY, INITIALIZING COMMAND REQUIRED",
        (0x04, 0x03) => "LOGICAL UNIT NOT READY, MANUAL INTERVENTION REQUIRED",
        (0x04, 0x04) => "LOGICAL UNIT NOT READY, FORMAT IN PROGRESS",
        (0x04, 0x07) => "LOGICAL UNIT NOT READY, OPERATION IN PROGRESS",
        (0x04, 0x08) => "LOGICAL UNIT NOT READY, LONG WRITE IN PROGRESS",
        (0x05, 0x00) => "LOGICAL UNIT DOES NOT RESPOND TO SELECTION",
        (0x06, 0x00) => "NO REFERENCE POSITION FOUND",
        (0x08, 0x00) => "LOGICAL UNIT COMMUNICATION FAILURE",
        (0x08, 0x01) => "LOGICAL UNIT COMMUNICATION TIME-OUT",
        (0x08, 0x02) => "LOGICAL UNIT COMMUNICATION PARITY ERROR",
        (0x09, 0x00) => "TRACK FOLLOWING ERROR",
        (0x09, 0x01) => "TRACKING SERVO FAILURE",
        (0x09, 0x02) => "FOCUS SERVO FAILURE",
        (0x09, 0x03) => "SPINDLE SERVO FAILURE",
        (0x0C, 0x00) => "WRITE ERROR",
        (0x0C, 0x07) => "WRITE ERROR - RECOVERY NEEDED",
        (0x0C, 0x09) => "WRITE ERROR - LOSS OF STREAMING",
        (0x0C, 0x0A) => "WRITE ERROR - PADDING BLOCKS ADDED",
        (0x11, 0x00) => "UNRECOVERED READ ERROR",
        (0x11, 0x05) => "L-EC UNCORRECTABLE ERROR",
        (0x11, 0x06) => "CIRC UNRECOVERED ERROR",
        (0x15, 0x00) => "RANDOM POSITIONING ERROR",
        (0x15, 0x01) => "MECHANICAL POSITIONING ERROR",
        (0x15, 0x02) => "POSITIONING ERROR DETECTED BY READ OF MEDIUM",
        (0x17, 0x00) => "RECOVERED DATA WITH NO ERROR CORRECTION APPLIED",
        (0x18, 0x00) => "RECOVERED DATA WITH ERROR CORRECTION APPLIED",
        (0x1A, 0x00) => "PARAMETER LIST LENGTH ERROR",
        (0x20, 0x00) => "INVALID COMMAND OPERATION CODE",
        (0x21, 0x00) => "LOGICAL BLOCK ADDRESS OUT OF RANGE",
        (0x21, 0x02) => "INVALID ADDRESS FOR WRITE",
        (0x24, 0x00) => "INVALID FIELD IN CDB",
        (0x25, 0x00) => "LOGICAL UNIT NOT SUPPORTED",
        (0x26, 0x00) => "INVALID FIELD IN PARAMETER LIST",
        (0x26, 0x01) => "PARAMETER NOT SUPPORTED",
        (0x26, 0x02) => "PARAMETER VALUE INVALID",
        (0x27, 0x00) => "WRITE PROTECTED",
        (0x28, 0x00) => "NOT READY TO READY CHANGE, MEDIUM MAY HAVE CHANGED",
        (0x28, 0x01) => "IMPORT OR EXPORT ELEMENT ACCESSED",
        (0x29, 0x00) => "POWER ON, RESET, OR BUS DEVICE RESET OCCURRED",
        (0x29, 0x01) => "POWER ON OCCURRED",
        (0x29, 0x02) => "SCSI BUS RESET OCCURRED",
        (0x29, 0x03) => "BUS DEVICE RESET FUNCTION OCCURRED",
        (0x29, 0x04) => "DEVICE INTERNAL RESET",
        (0x2A, 0x00) => "PARAMETERS CHANGED",
        (0x2A, 0x01) => "MODE PARAMETERS CHANGED",
        (0x2C, 0x00) => "COMMAND SEQUENCE ERROR",
        (0x2E, 0x00) => "INSUFFICIENT TIME FOR OPERATION",
        (0x30, 0x00) => "INCOMPATIBLE MEDIUM INSTALLED",
        (0x30, 0x01) => "CANNOT READ MEDIUM - UNKNOWN FORMAT",
        (0x30, 0x02) => "CANNOT READ MEDIUM - INCOMPATIBLE FORMAT",
        (0x30, 0x03) => "CLEANING CARTRIDGE INSTALLED",
        (0x30, 0x04) => "CANNOT WRITE MEDIUM - UNKNOWN FORMAT",
        (0x30, 0x05) => "CANNOT WRITE MEDIUM - INCOMPATIBLE FORMAT",
        (0x30, 0x06) => "CANNOT FORMAT MEDIUM - INCOMPATIBLE MEDIUM",
        (0x30, 0x11) => "CANNOT WRITE MEDIUM - UNSUPPORTED MEDIUM VERSION",
        (0x31, 0x00) => "MEDIUM FORMAT CORRUPTED",
        (0x34, 0x00) => "ENCLOSURE FAILURE",
        (0x39, 0x00) => "SAVING PARAMETERS NOT SUPPORTED",
        (0x3A, 0x00) => "MEDIUM NOT PRESENT",
        (0x3A, 0x01) => "MEDIUM NOT PRESENT - TRAY CLOSED",
        (0x3A, 0x02) => "MEDIUM NOT PRESENT - TRAY OPEN",
        (0x3E, 0x00) => "LOGICAL UNIT HAS NOT SELF-CONFIGURED YET",
        (0x3E, 0x01) => "LOGICAL UNIT FAILURE",
        (0x3E, 0x02) => "TIMEOUT ON LOGICAL UNIT",
        (0x3F, 0x00) => "TARGET OPERATING CONDITIONS HAVE CHANGED",
        (0x3F, 0x01) => "MICROCODE HAS BEEN CHANGED",
        (0x3F, 0x03) => "INQUIRY DATA HAS CHANGED",
        (0x44, 0x00) => "INTERNAL TARGET FAILURE",
        (0x4E, 0x00) => "OVERLAPPED COMMANDS ATTEMPTED",
        (0x51, 0x00) => "ERASE FAILURE",
        (0x53, 0x00) => "MEDIA LOAD OR EJECT FAILED",
        (0x53, 0x02) => "MEDIUM REMOVAL PREVENTED",
        (0x55, 0x00) => "SYSTEM RESOURCE FAILURE",
        (0x57, 0x00) => "UNABLE TO RECOVER TABLE-OF-CONTENTS",
        (0x5A, 0x00) => "OPERATOR REQUEST OR STATE CHANGE INPUT",
        (0x5A, 0x01) => "OPERATOR MEDIUM REMOVAL REQUEST",
        (0x5D, 0x00) => "FAILURE PREDICTION THRESHOLD EXCEEDED",
        (0x5E, 0x00) => "LOW POWER CONDITION ON",
        (0x63, 0x00) => "END OF USER AREA ENCOUNTERED ON THIS TRACK",
        (0x63, 0x01) => "PACKET DOES NOT FIT IN AVAILABLE SPACE",
        (0x64, 0x00) => "ILLEGAL MODE FOR THIS TRACK",
        (0x64, 0x01) => "INVALID PACKET SIZE",
        (0x65, 0x00) => "VOLTAGE FAULT",
        (0x6F, 0x00) => "COPY PROTECTION KEY EXCHANGE FAILURE - AUTHENTICATION FAILURE",
        (0x6F, 0x01) => "COPY PROTECTION KEY EXCHANGE FAILURE - KEY NOT PRESENT",
        (0x6F, 0x02) => "COPY PROTECTION KEY EXCHANGE FAILURE - KEY NOT ESTABLISHED",
        (0x6F, 0x03) => "READ OF SCRAMBLED SECTOR WITHOUT AUTHENTICATION",
        (0x6F, 0x04) => "MEDIA REGION CODE IS MISMATCHED TO LOGICAL UNIT REGION",
        (0x6F, 0x05) => "DRIVE REGION MUST BE PERMANENT/REGION RESET COUNT ERROR",
        (0x72, 0x00) => "SESSION FIXATION ERROR",
        (0x72, 0x01) => "SESSION FIXATION ERROR WRITING LEAD-IN",
        (0x72, 0x02) => "SESSION FIXATION ERROR WRITING LEAD-OUT",
        (0x72, 0x03) => "SESSION FIXATION ERROR - INCOMPLETE TRACK IN SESSION",
        (0x72, 0x04) => "EMPTY OR PARTIALLY WRITTEN RESERVED TRACK",
        (0x72, 0x05) => "NO MORE TRACK RESERVATIONS ALLOWED",
        (0x73, 0x00) => "CD CONTROL ERROR",
        (0x73, 0x01) => "POWER CALIBRATION AREA ALMOST FULL",
        (0x73, 0x02) => "POWER CALIBRATION AREA IS FULL",
        (0x73, 0x03) => "POWER CALIBRATION AREA ERROR",
        (0x73, 0x04) => "PROGRAM MEMORY AREA UPDATE FAILURE",
        (0x73, 0x05) => "PROGRAM MEMORY AREA IS FULL",
        (0x40, q) => return format!("DIAGNOSTIC FAILURE ON COMPONENT 0x{q:02X}"),
        (a, q) if a >= 0x80 || q >= 0x80 => return format!("VENDOR SPECIFIC (ASC 0x{a:02X}, ASCQ 0x{q:02X})"),
        (a, q) => return format!("UNKNOWN (ASC 0x{a:02X}, ASCQ 0x{q:02X})"),
    };
    text.to_string()
}

fn german_hint(key: u8, asc: u8, ascq: u8) -> String {
    let text = match (asc, ascq) {
        (0x3A, 0x01) => "Kein Medium, Schublade geschlossen",
        (0x3A, 0x02) => "Kein Medium, Schublade offen",
        (0x3A, _) => "Kein Medium eingelegt",
        (0x04, 0x01) => "Laufwerk wird bereit (Disc wird eingelesen)",
        (0x04, 0x03) => "Laufwerk braucht manuelles Eingreifen",
        (0x04, _) => "Laufwerk nicht bereit",
        (0x28, 0x00) => "Medium wurde gewechselt",
        (0x29, _) => "Laufwerk wurde eingeschaltet oder zurückgesetzt",
        (0x53, 0x00) => "Laden/Auswerfen fehlgeschlagen",
        (0x53, 0x02) => "Entnahme ist gesperrt",
        (0x5A, 0x01) => "Auswurftaste am Laufwerk gedrückt",
        (0x20, 0x00) => "Befehl wird vom Laufwerk nicht unterstützt",
        (0x24, 0x00) => "Laufwerk lehnt Befehlsparameter ab (nicht unterstützt)",
        (0x30, _) => "Medium nicht lesbar oder inkompatibel",
        (0x11, _) | (0x15, _) | (0x09, _) => "Lesefehler auf der Disc",
        (0x6F, 0x03) => "Verschlüsselter Sektor ohne CSS-Anmeldung gelesen",
        (0x6F, 0x04) => "Regionalcode der Disc passt nicht zum Laufwerk",
        (0x6F, _) => "Kopierschutz-Schlüsselaustausch fehlgeschlagen",
        (0x21, 0x00) => "Sektoradresse außerhalb der Disc",
        (0x65, 0x00) | (0x5E, 0x00) => "Stromversorgung/Energiesparmodus-Problem",
        _ => match key {
            0x0 => "Kein Fehler",
            0x1 => "Fehler behoben",
            0x2 => "Laufwerk nicht bereit",
            0x3 => "Medienfehler",
            0x4 => "Hardwarefehler im Laufwerk",
            0x5 => "Ungültige Anfrage",
            0x6 => "Zustand des Laufwerks hat sich geändert",
            0x7 => "Datenschutz/Schreibschutz",
            0xB => "Befehl abgebrochen",
            _ => "Laufwerksfehler",
        },
    };
    text.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_format_tray_open() {
        let mut data = [0u8; 18];
        data[0] = 0x70;
        data[2] = 0x02;
        data[7] = 10;
        data[12] = 0x3A;
        data[13] = 0x02;
        let sense = Sense::parse(&data).unwrap();
        assert!(sense.is_medium_not_present());
        assert_eq!(sense.describe(), "2/3A/02 NOT READY: MEDIUM NOT PRESENT - TRAY OPEN");
        assert_eq!(sense.hint(), "Kein Medium, Schublade offen");
        assert_eq!(sense.information, None);
    }

    #[test]
    fn fixed_format_with_information_and_descriptor_format() {
        let mut data = [0u8; 18];
        data[0] = 0xF0;
        data[2] = 0x03;
        data[3..7].copy_from_slice(&1234u32.to_be_bytes());
        data[12] = 0x11;
        assert_eq!(Sense::parse(&data).unwrap().information, Some(1234));

        let desc = Sense::parse(&[0x72, 0x06, 0x28, 0x00, 0, 0, 0, 0]).unwrap();
        assert!(desc.is_unit_attention());
        assert_eq!(desc.asc_text(), "NOT READY TO READY CHANGE, MEDIUM MAY HAVE CHANGED");
    }

    #[test]
    fn progress_from_fixed_and_descriptor_format() {
        // What a drive finalizing a disc answers to TEST UNIT READY: 2/04/07 with SKSV and 50 %.
        let mut data = [0u8; 18];
        data[0] = 0x70;
        data[2] = 0x02;
        data[12] = 0x04;
        data[13] = 0x07;
        data[15] = 0x80;
        data[16..18].copy_from_slice(&0x8000u16.to_be_bytes());
        let s = Sense::parse(&data).unwrap();
        assert_eq!(s.progress, Some(0x8000));
        assert_eq!(s.progress_percent(), Some(50.0));
        assert!(s.describe().ends_with("[Fortschritt 50.0 %]"), "{}", s.describe());

        // Without SKSV the bytes mean nothing.
        data[15] = 0;
        assert_eq!(Sense::parse(&data).unwrap().progress, None);
        // And with a medium error the same bytes are something else entirely (retry count).
        data[15] = 0x80;
        data[2] = 0x03;
        assert_eq!(Sense::parse(&data).unwrap().progress, None);
        // A short sense (14 bytes) has no SKS at all.
        assert_eq!(Sense::parse(&data[..14]).unwrap().progress, None);

        // Descriptor format: an information descriptor first, then the sense-key specific one.
        let desc = [0x72, 0x02, 0x04, 0x04, 0, 0, 0, 20, 0x00, 0x0A, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x02, 0x06, 0, 0, 0x80, 0x40, 0x00, 0];
        let s = Sense::parse(&desc).unwrap();
        assert_eq!(s.progress, Some(0x4000));
        assert_eq!(s.progress_percent(), Some(25.0));
    }

    #[test]
    fn rejects_garbage() {
        assert!(Sense::parse(&[]).is_none());
        assert!(Sense::parse(&[0x70, 0, 2]).is_none());
        assert!(Sense::parse(&[0x00; 18]).is_none());
    }
}

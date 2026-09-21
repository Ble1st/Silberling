//! Parsers for SPC/MMC response data. All of them are lenient: they accept short buffers where
//! the spec allows it and return `None` (the caller logs the raw hex) instead of panicking.

use serde::Serialize;

fn be16(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*d.get(o)?, *d.get(o + 1)?]))
}

fn be32(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*d.get(o)?, *d.get(o + 1)?, *d.get(o + 2)?, *d.get(o + 3)?]))
}

fn ascii(d: &[u8]) -> String {
    d.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '?' }).collect::<String>().trim().to_string()
}

// ---------------------------------------------------------------------------------------------
// INQUIRY

#[derive(Debug, Clone, Serialize)]
pub struct Inquiry {
    pub peripheral_type: u8,
    pub peripheral_type_name: &'static str,
    pub removable: bool,
    pub version: u8,
    pub response_format: u8,
    pub additional_length: u8,
    pub vendor: String,
    pub product: String,
    pub revision: String,
    pub vendor_specific: String,
}

pub fn parse_inquiry(d: &[u8]) -> Option<Inquiry> {
    if d.len() < 36 {
        return None;
    }
    let peripheral_type = d[0] & 0x1F;
    Some(Inquiry {
        peripheral_type,
        peripheral_type_name: match peripheral_type {
            0x00 => "Direktzugriff (Festplatte/Stick)",
            0x05 => "CD/DVD-Laufwerk (MMC)",
            0x07 => "Optischer Speicher",
            0x0E => "vereinfachter Direktzugriff",
            0x1F => "unbekannt",
            _ => "anderer Gerätetyp",
        },
        removable: d[1] & 0x80 != 0,
        version: d[2],
        response_format: d[3] & 0x0F,
        additional_length: d[4],
        vendor: ascii(&d[8..16]),
        product: ascii(&d[16..32]),
        revision: ascii(&d[32..36]),
        vendor_specific: if d.len() > 36 { ascii(&d[36..d.len().min(56)]) } else { String::new() },
    })
}

// ---------------------------------------------------------------------------------------------
// GET CONFIGURATION

pub fn profile_name(profile: u16) -> &'static str {
    match profile {
        0x0000 => "kein Medium / unbekannt",
        0x0001 => "Festplatte (nicht wechselbar)",
        0x0002 => "Wechseldatenträger",
        0x0003 => "MO löschbar",
        0x0004 => "MO einmal beschreibbar",
        0x0005 => "AS-MO",
        0x0008 => "CD-ROM",
        0x0009 => "CD-R",
        0x000A => "CD-RW",
        0x0010 => "DVD-ROM",
        0x0011 => "DVD-R (sequentiell)",
        0x0012 => "DVD-RAM",
        0x0013 => "DVD-RW (Restricted Overwrite)",
        0x0014 => "DVD-RW (sequentiell)",
        0x0015 => "DVD-R DL (sequentiell)",
        0x0016 => "DVD-R DL (Layer Jump)",
        0x0017 => "DVD-RW DL",
        0x0018 => "DVD-Download",
        0x001A => "DVD+RW",
        0x001B => "DVD+R",
        0x002A => "DVD+RW DL",
        0x002B => "DVD+R DL",
        0x0040 => "BD-ROM",
        0x0041 => "BD-R SRM",
        0x0042 => "BD-R RRM",
        0x0043 => "BD-RE",
        0x0050 => "HD DVD-ROM",
        0x0051 => "HD DVD-R",
        0x0052 => "HD DVD-RAM",
        0x0053 => "HD DVD-RW",
        0x0058 => "HD DVD-R DL",
        0x005A => "HD DVD-RW DL",
        0xFFFF => "nicht MMC-konform",
        _ => "unbekanntes Profil",
    }
}

pub fn feature_name(code: u16) -> &'static str {
    match code {
        0x0000 => "Profile List",
        0x0001 => "Core",
        0x0002 => "Morphing",
        0x0003 => "Removable Medium",
        0x0004 => "Write Protect",
        0x0010 => "Random Readable",
        0x001D => "Multi-Read",
        0x001E => "CD Read",
        0x001F => "DVD Read",
        0x0020 => "Random Writable",
        0x0021 => "Incremental Streaming Writable",
        0x0022 => "Sector Erasable",
        0x0023 => "Formattable",
        0x0024 => "Hardware Defect Management",
        0x0025 => "Write Once",
        0x0026 => "Restricted Overwrite",
        0x0027 => "CD-RW CAV Write",
        0x0028 => "MRW",
        0x0029 => "Enhanced Defect Reporting",
        0x002A => "DVD+RW",
        0x002B => "DVD+R",
        0x002C => "Rigid Restricted Overwrite",
        0x002D => "CD Track at Once",
        0x002E => "CD Mastering (SAO/Raw)",
        0x002F => "DVD-R/-RW Write",
        0x0033 => "Layer Jump Recording",
        0x0037 => "CD-RW Media Write Support",
        0x003A => "DVD+RW Dual Layer",
        0x003B => "DVD+R Dual Layer",
        0x0040 => "BD Read",
        0x0041 => "BD Write",
        0x0100 => "Power Management",
        0x0101 => "S.M.A.R.T.",
        0x0102 => "Embedded Changer",
        0x0103 => "CD Audio External Play",
        0x0104 => "Microcode Upgrade",
        0x0105 => "Timeout",
        0x0106 => "DVD CSS",
        0x0107 => "Real Time Streaming",
        0x0108 => "Drive Serial Number",
        0x0109 => "Media Serial Number",
        0x010A => "Disc Control Blocks",
        0x010B => "DVD CPRM",
        0x010C => "Firmware Information",
        0x010D => "AACS",
        0x0110 => "VCPS",
        _ => "?",
    }
}

pub fn loading_mechanism_name(code: u8) -> &'static str {
    match code {
        0 => "Caddy/Slot-In",
        1 => "Schublade (Tray)",
        2 => "Pop-up",
        4 => "Wechsler (einzelne Discs)",
        5 => "Wechsler (Magazin)",
        _ => "unbekannt",
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Profile {
    pub code: u16,
    pub name: &'static str,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Feature {
    pub code: u16,
    pub name: &'static str,
    pub version: u8,
    pub persistent: bool,
    pub current: bool,
    /// Human-readable decode of the feature-specific bytes, where we know them.
    pub detail: String,
}

/// Removable Medium feature (0x0003) – tells us whether START STOP UNIT can eject/load.
#[derive(Debug, Clone, Serialize)]
pub struct RemovableMedium {
    pub mechanism: u8,
    pub mechanism_name: &'static str,
    /// MMC-6 "Load" bit: tray can be closed with START STOP UNIT (LoEj=1, Start=1).
    pub can_load: bool,
    pub can_eject: bool,
    pub prevent_jumper: bool,
    pub lockable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Configuration {
    pub data_length: u32,
    pub current_profile: u16,
    pub current_profile_name: &'static str,
    pub profiles: Vec<Profile>,
    pub features: Vec<Feature>,
    pub removable: Option<RemovableMedium>,
    pub physical_interface: Option<String>,
    pub serial_number: Option<String>,
    pub firmware_date: Option<String>,
    pub css_version: Option<u8>,
}

fn physical_interface_name(code: u32) -> &'static str {
    match code {
        0 => "nicht angegeben",
        1 => "SCSI",
        2 => "ATAPI",
        3 | 4 | 6 => "IEEE 1394",
        5 => "Fibre Channel",
        7 => "Serial ATAPI",
        8 => "USB",
        0xFFFF => "vendor-spezifisch",
        _ => "?",
    }
}

pub fn parse_configuration(d: &[u8]) -> Option<Configuration> {
    let data_length = be32(d, 0)?;
    let current_profile = be16(d, 6)?;
    let end = d.len().min(data_length as usize + 4);
    let mut cfg = Configuration {
        data_length,
        current_profile,
        current_profile_name: profile_name(current_profile),
        profiles: Vec::new(),
        features: Vec::new(),
        removable: None,
        physical_interface: None,
        serial_number: None,
        firmware_date: None,
        css_version: None,
    };
    let mut pos = 8;
    while pos + 4 <= end {
        let code = be16(d, pos)?;
        let flags = d[pos + 2];
        let add_len = d[pos + 3] as usize;
        let body = &d[pos + 4..(pos + 4 + add_len).min(end)];
        let mut detail = String::new();
        match code {
            0x0000 => {
                for p in body.as_chunks::<4>().0 {
                    let pc = u16::from_be_bytes([p[0], p[1]]);
                    cfg.profiles.push(Profile { code: pc, name: profile_name(pc), current: p[2] & 0x01 != 0 });
                }
                detail = format!("{} Profile", cfg.profiles.len());
            }
            0x0001 => {
                if let Some(iface) = be32(body, 0) {
                    let name = physical_interface_name(iface);
                    detail = format!("Schnittstelle {name} ({iface})");
                    cfg.physical_interface = Some(name.to_string());
                }
            }
            0x0003 => {
                if let Some(&b) = body.first() {
                    let rm = RemovableMedium {
                        mechanism: b >> 5,
                        mechanism_name: loading_mechanism_name(b >> 5),
                        can_load: b & 0x10 != 0,
                        can_eject: b & 0x08 != 0,
                        prevent_jumper: b & 0x04 != 0,
                        lockable: b & 0x01 != 0,
                    };
                    detail = format!(
                        "{}, Eject={}, Load={}, Lock={}, PreventJumper={}",
                        rm.mechanism_name, rm.can_eject, rm.can_load, rm.lockable, rm.prevent_jumper
                    );
                    cfg.removable = Some(rm);
                }
            }
            0x0106 => {
                if let Some(&v) = body.get(3) {
                    detail = format!("CSS-Version {v}");
                    cfg.css_version = Some(v);
                }
            }
            0x0108 => {
                let serial = ascii(body);
                detail = format!("Seriennummer „{serial}“");
                cfg.serial_number = Some(serial);
            }
            0x010C if body.len() >= 14 => {
                let s = ascii(&body[0..14]);
                let date = if s.len() == 14 { format!("{}-{}-{} {}:{}:{}", &s[0..4], &s[4..6], &s[6..8], &s[8..10], &s[10..12], &s[12..14]) } else { s };
                detail = format!("Firmware vom {date}");
                cfg.firmware_date = Some(date);
            }
            _ => {}
        }
        cfg.features.push(Feature {
            code,
            name: feature_name(code),
            version: (flags >> 2) & 0x0F,
            persistent: flags & 0x02 != 0,
            current: flags & 0x01 != 0,
            detail,
        });
        pos += 4 + add_len;
    }
    Some(cfg)
}

// ---------------------------------------------------------------------------------------------
// GET EVENT STATUS NOTIFICATION (media class)

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MediaEvent {
    /// NEA: no event of the requested class is available (class unsupported).
    pub no_event_available: bool,
    pub notification_class: u8,
    pub supported_classes: u8,
    pub event_code: u8,
    pub event_name: &'static str,
    pub tray_open: bool,
    pub media_present: bool,
}

pub fn media_event_name(code: u8) -> &'static str {
    match code {
        0 => "keine Änderung",
        1 => "Auswurf angefordert (Taste)",
        2 => "neues Medium",
        3 => "Medium entfernt",
        4 => "Medium gewechselt",
        5 => "Hintergrund-Formatierung fertig",
        6 => "Hintergrund-Formatierung neu gestartet",
        _ => "?",
    }
}

pub fn parse_media_event(d: &[u8]) -> Option<MediaEvent> {
    if d.len() < 4 {
        return None;
    }
    let nea = d[2] & 0x80 != 0;
    let class = d[2] & 0x07;
    let supported = d[3];
    let descriptor_len = be16(d, 0)? as usize;
    if nea || class != 4 || descriptor_len < 4 || d.len() < 8 {
        return Some(MediaEvent {
            no_event_available: nea,
            notification_class: class,
            supported_classes: supported,
            event_code: 0,
            event_name: media_event_name(0),
            tray_open: false,
            media_present: false,
        });
    }
    let code = d[4] & 0x0F;
    Some(MediaEvent {
        no_event_available: false,
        notification_class: class,
        supported_classes: supported,
        event_code: code,
        event_name: media_event_name(code),
        tray_open: d[5] & 0x01 != 0,
        media_present: d[5] & 0x02 != 0,
    })
}

// ---------------------------------------------------------------------------------------------
// MECHANISM STATUS

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MechanismStatus {
    pub fault: bool,
    pub door_open: bool,
    pub mechanism_state: u8,
    pub mechanism_state_name: &'static str,
    pub current_lba: u32,
}

pub fn parse_mechanism_status(d: &[u8]) -> Option<MechanismStatus> {
    if d.len() < 8 {
        return None;
    }
    let state = d[1] >> 5;
    Some(MechanismStatus {
        fault: d[0] & 0x80 != 0,
        door_open: d[1] & 0x10 != 0,
        mechanism_state: state,
        mechanism_state_name: match state {
            0 => "Leerlauf",
            1 => "spielt (Audio)",
            2 => "sucht (Audio-Scan)",
            3 => "Host-Zugriff aktiv",
            7 => "keine Angabe",
            _ => "?",
        },
        current_lba: u32::from_be_bytes([0, d[2], d[3], d[4]]),
    })
}

// ---------------------------------------------------------------------------------------------
// MODE SENSE(10) page 0x2A – MM Capabilities and Mechanical Status

#[derive(Debug, Clone, Serialize)]
pub struct CapabilitiesPage {
    pub dvd_rom_read: bool,
    pub dvd_r_read: bool,
    pub dvd_ram_read: bool,
    pub dvd_r_write: bool,
    pub dvd_ram_write: bool,
    pub lock_supported: bool,
    pub locked: bool,
    pub prevent_jumper: bool,
    pub eject_supported: bool,
    pub mechanism: u8,
    pub mechanism_name: &'static str,
}

pub fn parse_capabilities_page(d: &[u8]) -> Option<CapabilitiesPage> {
    // 8-byte mode parameter header, then block descriptors, then the page.
    let bd_len = be16(d, 6)? as usize;
    let p = d.get(8 + bd_len..)?;
    if p.len() < 7 || p[0] & 0x3F != 0x2A {
        return None;
    }
    Some(CapabilitiesPage {
        dvd_rom_read: p[2] & 0x08 != 0,
        dvd_r_read: p[2] & 0x10 != 0,
        dvd_ram_read: p[2] & 0x20 != 0,
        dvd_r_write: p[3] & 0x10 != 0,
        dvd_ram_write: p[3] & 0x20 != 0,
        lock_supported: p[6] & 0x01 != 0,
        locked: p[6] & 0x02 != 0,
        prevent_jumper: p[6] & 0x04 != 0,
        eject_supported: p[6] & 0x08 != 0,
        mechanism: p[6] >> 5,
        mechanism_name: loading_mechanism_name(p[6] >> 5),
    })
}

// ---------------------------------------------------------------------------------------------
// READ CAPACITY, READ DISC INFORMATION, READ TOC

#[derive(Debug, Clone, Serialize)]
pub struct Capacity {
    pub last_lba: u32,
    pub block_size: u32,
    pub bytes: u64,
}

pub fn parse_capacity(d: &[u8]) -> Option<Capacity> {
    let last_lba = be32(d, 0)?;
    let block_size = be32(d, 4)?;
    Some(Capacity { last_lba, block_size, bytes: (last_lba as u64 + 1) * block_size as u64 })
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscInfo {
    pub disc_status: &'static str,
    pub last_session_state: &'static str,
    pub erasable: bool,
    pub sessions: u16,
    pub first_track: u8,
}

pub fn parse_disc_info(d: &[u8]) -> Option<DiscInfo> {
    if d.len() < 12 {
        return None;
    }
    Some(DiscInfo {
        disc_status: match d[2] & 0x03 {
            0 => "leer",
            1 => "unvollständig (appendable)",
            2 => "abgeschlossen",
            _ => "andere (nicht beschreibbar)",
        },
        last_session_state: match (d[2] >> 2) & 0x03 {
            0 => "leer",
            1 => "unvollständig",
            2 => "reserviert/beschädigt",
            _ => "abgeschlossen",
        },
        erasable: d[2] & 0x10 != 0,
        sessions: u16::from_be_bytes([d[9], d[4]]),
        first_track: d[3],
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct TocEntry {
    pub track: u8,
    pub control: u8,
    pub start_lba: u32,
}

pub fn parse_toc(d: &[u8]) -> Option<(u8, u8, Vec<TocEntry>)> {
    let len = be16(d, 0)? as usize;
    let first = *d.get(2)?;
    let last = *d.get(3)?;
    let end = d.len().min(len + 2);
    let entries = d.get(4..end)?.as_chunks::<8>().0.iter().map(|e| TocEntry { track: e[2], control: e[1] & 0x0F, start_lba: u32::from_be_bytes([e[4], e[5], e[6], e[7]]) }).collect();
    Some((first, last, entries))
}

// ---------------------------------------------------------------------------------------------
// READ DVD STRUCTURE / REPORT KEY (read-only, no authentication needed)

#[derive(Debug, Clone, Serialize)]
pub struct DvdPhysical {
    pub book_type: &'static str,
    pub part_version: u8,
    pub disc_size: &'static str,
    pub layers: u8,
    pub track_path: &'static str,
    pub start_psn: u32,
    pub end_psn: u32,
    pub end_psn_layer0: u32,
}

pub fn parse_dvd_physical(d: &[u8]) -> Option<DvdPhysical> {
    if d.len() < 20 {
        return None;
    }
    let p = &d[4..];
    Some(DvdPhysical {
        book_type: match p[0] >> 4 {
            0 => "DVD-ROM",
            1 => "DVD-RAM",
            2 => "DVD-R",
            3 => "DVD-RW",
            9 => "DVD+RW",
            10 => "DVD+R",
            13 => "DVD+RW DL",
            14 => "DVD+R DL",
            _ => "?",
        },
        part_version: p[0] & 0x0F,
        disc_size: if p[1] >> 4 == 0 { "120 mm" } else { "80 mm" },
        layers: ((p[2] >> 5) & 0x03) + 1,
        track_path: if p[2] & 0x10 != 0 { "OTP (gegenläufig)" } else { "PTP (parallel)" },
        start_psn: u32::from_be_bytes([0, p[5], p[6], p[7]]),
        end_psn: u32::from_be_bytes([0, p[9], p[10], p[11]]),
        end_psn_layer0: u32::from_be_bytes([0, p[13], p[14], p[15]]),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct DvdCopyright {
    pub protection: &'static str,
    pub protection_code: u8,
    /// Regions 1–8 the disc may be played in.
    pub regions: Vec<u8>,
}

fn regions_from_mask(mask: u8) -> Vec<u8> {
    // A set bit means "region NOT allowed".
    (0..8).filter(|bit| mask & (1 << bit) == 0).map(|bit| bit + 1).collect()
}

pub fn parse_dvd_copyright(d: &[u8]) -> Option<DvdCopyright> {
    if d.len() < 6 {
        return None;
    }
    Some(DvdCopyright {
        protection: match d[4] {
            0 => "keiner",
            1 => "CSS/CPPM",
            2 => "CPRM",
            _ => "?",
        },
        protection_code: d[4],
        regions: regions_from_mask(d[5]),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct RpcState {
    pub type_code: &'static str,
    pub vendor_resets_left: u8,
    pub user_changes_left: u8,
    pub regions: Vec<u8>,
    pub rpc_scheme: &'static str,
}

pub fn parse_rpc_state(d: &[u8]) -> Option<RpcState> {
    if d.len() < 7 {
        return None;
    }
    Some(RpcState {
        type_code: match d[4] >> 6 {
            0 => "keine Region gesetzt",
            1 => "Region gesetzt",
            2 => "letzte Änderung möglich",
            _ => "Region dauerhaft festgelegt",
        },
        vendor_resets_left: (d[4] >> 3) & 0x07,
        user_changes_left: d[4] & 0x07,
        regions: regions_from_mask(d[5]),
        rpc_scheme: match d[6] {
            0 => "unbekannt / RPC-I",
            1 => "RPC Phase II",
            _ => "?",
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inquiry_strings() {
        let mut d = vec![0u8; 36];
        d[0] = 0x05;
        d[1] = 0x80;
        d[8..16].copy_from_slice(b"HL-DT-ST");
        d[16..32].copy_from_slice(b"DVDRAM GP65NB60 ");
        d[32..36].copy_from_slice(b"PF00");
        let inq = parse_inquiry(&d).unwrap();
        assert_eq!(inq.vendor, "HL-DT-ST");
        assert_eq!(inq.product, "DVDRAM GP65NB60");
        assert_eq!(inq.revision, "PF00");
        assert!(inq.removable);
        assert_eq!(inq.peripheral_type, 5);
    }

    #[test]
    fn configuration_with_profiles_and_removable_medium() {
        let mut d = vec![0, 0, 0, 0, 0, 0, 0x00, 0x10];
        // Profile list: DVD-ROM (current), CD-ROM.
        d.extend_from_slice(&[0x00, 0x00, 0x03, 0x08, 0x00, 0x10, 0x01, 0x00, 0x00, 0x08, 0x00, 0x00]);
        // Core: USB.
        d.extend_from_slice(&[0x00, 0x01, 0x0B, 0x08, 0, 0, 0, 8, 0, 0, 0, 0]);
        // Removable Medium: tray, Load, Eject, Lock.
        d.extend_from_slice(&[0x00, 0x03, 0x03, 0x04, 0b0011_1001, 0, 0, 0]);
        let len = (d.len() - 4) as u32;
        d[0..4].copy_from_slice(&len.to_be_bytes());
        let cfg = parse_configuration(&d).unwrap();
        assert_eq!(cfg.current_profile, 0x10);
        assert_eq!(cfg.profiles.len(), 2);
        assert!(cfg.profiles[0].current);
        assert_eq!(cfg.physical_interface.as_deref(), Some("USB"));
        let rm = cfg.removable.unwrap();
        assert_eq!(rm.mechanism, 1);
        assert!(rm.can_load && rm.can_eject && rm.lockable);
        assert_eq!(cfg.features.len(), 3);
    }

    #[test]
    fn media_event_tray_open_and_nea() {
        let ev = parse_media_event(&[0, 6, 0x04, 0x5E, 0x03, 0x01, 0, 0]).unwrap();
        assert!(ev.tray_open && !ev.media_present);
        assert_eq!(ev.event_code, 3);
        let nea = parse_media_event(&[0, 2, 0x80, 0x00]).unwrap();
        assert!(nea.no_event_available);
    }

    #[test]
    fn mechanism_and_capabilities() {
        let ms = parse_mechanism_status(&[0, 0x10, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!(ms.door_open);
        let mut page = vec![0, 0x1E, 0, 0, 0, 0, 0, 0];
        page.extend_from_slice(&[0x2A, 0x14, 0x3B, 0x37, 0, 0, 0x29, 0]);
        let caps = parse_capabilities_page(&page).unwrap();
        assert!(caps.eject_supported && caps.lock_supported && caps.dvd_rom_read);
        assert_eq!(caps.mechanism, 1);
    }

    #[test]
    fn copyright_regions() {
        let cr = parse_dvd_copyright(&[0, 6, 0, 0, 1, 0xFD, 0, 0]).unwrap();
        assert_eq!(cr.protection, "CSS/CPPM");
        assert_eq!(cr.regions, vec![2]);
    }
}

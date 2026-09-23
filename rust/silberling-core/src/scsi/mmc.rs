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
    /// What the drive says about its own write support (features 0x0021, 0x002B, 0x002F).
    /// `None` = the feature was not reported, which for a blank in the tray means "cannot write".
    pub write_support: Option<WriteSupport>,
}

/// Decoded write features. The two bits that matter to us come from feature 0x002F
/// (DVD-R/-RW Write): the drive tells us itself whether it can protect against underruns and
/// whether it can simulate a burn – far better than guessing from the medium profile.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct WriteSupport {
    /// BUF – buffer under-run free recording ("burn proof").
    pub underrun_proof: bool,
    /// The drive can write with the laser off (mode page 05 Test Write).
    pub test_write: bool,
    /// The drive can write DVD-RW, not just DVD-R.
    pub dvd_rw: bool,
    /// Feature 0x0021 is current: incremental streaming writable.
    pub incremental_streaming: bool,
    /// Link size the drive wants in mode page 05; 16 unless it says otherwise.
    pub link_size: Option<u8>,
    /// Feature 0x002B: DVD+R writing.
    pub dvd_plus_r: bool,
    /// Feature 0x002A: DVD+RW writing.
    pub dvd_plus_rw: bool,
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
        write_support: None,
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
            // Write features. Bit layouts per MMC-6 5.3; the 0x002F decode matches libburn's
            // own ("BUF=%d , RDL=%d , TestWrite=%d , DVDRW=%d").
            0x0021 => {
                let ws = cfg.write_support.get_or_insert_with(Default::default);
                ws.incremental_streaming = flags & 0x01 != 0;
                // Byte 3 counts the link sizes that follow; 16 is the one we want if offered.
                if let Some(&count) = body.get(3) {
                    let sizes = body.get(4..4 + count as usize).unwrap_or(&[]);
                    ws.link_size = sizes.iter().copied().find(|&s| s == 16).or_else(|| sizes.first().copied());
                }
                detail = format!("Streaming, Link-Size {:?}", ws.link_size);
            }
            0x002A => {
                cfg.write_support.get_or_insert_with(Default::default).dvd_plus_rw = flags & 0x01 != 0;
                detail = "DVD+RW".into();
            }
            0x002B => {
                cfg.write_support.get_or_insert_with(Default::default).dvd_plus_r = flags & 0x01 != 0;
                detail = "DVD+R".into();
            }
            0x002F => {
                if let Some(&b) = body.first() {
                    let ws = cfg.write_support.get_or_insert_with(Default::default);
                    ws.underrun_proof = b & 0x40 != 0;
                    ws.test_write = b & 0x04 != 0;
                    ws.dvd_rw = b & 0x02 != 0;
                    detail = format!("BUF={}, TestWrite={}, DVD-RW={}", ws.underrun_proof, ws.test_write, ws.dvd_rw);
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
    /// Number of the last track of the last session. Sequential media want their track
    /// information for exactly this track, not for the "invisible" 0xFF.
    pub last_track: u16,
    /// Raw disc status (0 = blank, 1 = appendable, 2 = complete), for decisions rather than text.
    pub status_code: u8,
    /// Background format status, byte 7 bits 1:0 – only meaningful on DVD+RW: 0 = never
    /// formatted, 1 = formatting started but interrupted, 2 = in progress, 3 = complete. libburn
    /// (`write.c: burn_disc_setup_dvd_plus_rw`) formats before writing exactly when this is 0 or 1.
    pub bg_format_status: u8,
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
        // Like the session count, the last-track number is split: LSB early, MSB appended later.
        last_track: u16::from_be_bytes([*d.get(11).unwrap_or(&0), d[6]]),
        status_code: d[2] & 0x03,
        bg_format_status: d[7] & 0x03,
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

// ---------------------------------------------------------------------------------------------
// Writing (Phase 7): READ TRACK INFORMATION, READ FORMAT CAPACITIES, READ BUFFER CAPACITY,
// GET PERFORMANCE (write speeds), mode page 05. Layouts per MMC-6, cross-checked against
// libburn 1.5.9 (`bfe1401`).

/// READ TRACK INFORMATION (MMC-6 6.27). The one command that says where we may write.
#[derive(Debug, Clone, Serialize)]
pub struct TrackInfo {
    pub track: u16,
    pub session: u16,
    /// Start of the track.
    pub start_lba: u32,
    /// Next writable address – where our first WRITE has to go. Only meaningful with [`nwa_valid`].
    ///
    /// [`nwa_valid`]: TrackInfo::nwa_valid
    pub next_writable: u32,
    /// Blocks still free in this track.
    pub free_blocks: u32,
    pub track_size: u32,
    pub blank: bool,
    pub reserved: bool,
    /// The drive says the NWA is meaningful. If this is false on a blank disc, something is wrong
    /// with the medium and we must not start writing.
    pub nwa_valid: bool,
    /// "Not closed due to an incomplete write" – MMC-6 6.27.3.7. A damaged track is not writable.
    pub damage: bool,
}

pub fn parse_track_info(d: &[u8]) -> Option<TrackInfo> {
    if d.len() < 28 {
        return None;
    }
    // Track and session numbers are split across the structure: the low byte sits at its original
    // offset, the high byte was appended at the end when MMC widened them to 16 bits. Drives that
    // return the short form simply have no high byte.
    let wide = |lsb: u8, msb_at: usize| match d.get(msb_at) {
        Some(&msb) => u16::from_be_bytes([msb, lsb]),
        None => lsb as u16,
    };
    let track = wide(d[2], 32);
    let session = wide(d[3], 33);
    Some(TrackInfo {
        track,
        session,
        start_lba: be32(d, 8)?,
        next_writable: be32(d, 12)?,
        free_blocks: be32(d, 16)?,
        track_size: be32(d, 24)?,
        blank: d[6] & 0x40 != 0,
        reserved: d[6] & 0x20 != 0,
        nwa_valid: d[7] & 0x01 != 0,
        damage: d[5] & 0x20 != 0,
    })
}

/// READ FORMAT CAPACITIES (MMC-6 6.24). The first descriptor is the current capacity; the rest are
/// formats the drive could produce. This – not the nominal "4.7 GB" – is the truth about how much
/// fits, and it differs between DVD-R (2 298 496 blocks) and DVD+R (2 295 104).
/// A format the drive could produce on this medium.
#[derive(Debug, Clone, Serialize)]
pub struct FormattableCapacity {
    pub blocks: u32,
    /// 0x00 full, 0x13 DVD-RW quick grow, 0x26 DVD+RW background format …
    pub format_type: u8,
    /// The three type-dependent parameter bytes.
    pub type_param: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct FormatCapacities {
    /// Blocks in the *current/maximum* capacity descriptor. Only a real medium capacity when
    /// [`descriptor_type`] says so – see [`media_capacity`].
    ///
    /// [`descriptor_type`]: FormatCapacities::descriptor_type
    /// [`media_capacity`]: FormatCapacities::media_capacity
    pub blocks: u32,
    /// 1 = unformatted, 2 = formatted, 3 = no medium present.
    pub descriptor_type: u8,
    pub descriptor_type_name: &'static str,
    /// Block length in bytes – 2048 for everything we care about.
    pub block_length: u32,
    pub formattable: Vec<FormattableCapacity>,
}

impl FormatCapacities {
    /// The capacity of the medium in the tray, or `None` when this descriptor does not describe
    /// one.
    ///
    /// Type 3 ("no media present") is **not** a contradiction to a disc being inserted: a
    /// GP57ES40 with a blank CD-R answers type 3 and reports 445 350 blocks, which is the
    /// drive's maximum rather than the disc's 359 844. Taking that number would have us plan a
    /// burn 170 MiB larger than the disc. Ask READ TRACK INFORMATION instead.
    pub fn media_capacity(&self) -> Option<u32> {
        matches!(self.descriptor_type, 1 | 2).then_some(self.blocks)
    }
}

fn capacity_type_name(t: u8) -> &'static str {
    match t {
        1 => "unformatiert",
        2 => "formatiert",
        3 => "kein Medium",
        _ => "reserviert",
    }
}

pub fn parse_format_capacities(d: &[u8]) -> Option<FormatCapacities> {
    // 4-byte header (only byte 3 is used: the length of everything after it), then 8-byte
    // descriptors. The first one is the current/maximum capacity.
    let list_len = *d.get(3)? as usize;
    let body = d.get(4..4 + list_len.min(d.len().saturating_sub(4)))?;
    let first = body.get(0..8)?;
    // In the current/maximum descriptor bytes 5..8 are the block length; only in the formattable
    // descriptors do they carry a type-dependent parameter.
    let formattable = body[8..]
        .as_chunks::<8>()
        .0
        .iter()
        .filter_map(|c| {
            Some(FormattableCapacity {
                blocks: be32(c, 0)?,
                format_type: c[4] >> 2,
                type_param: u32::from_be_bytes([0, c[5], c[6], c[7]]),
            })
        })
        .collect();
    Some(FormatCapacities {
        blocks: be32(first, 0)?,
        descriptor_type: first[4] & 0x03,
        descriptor_type_name: capacity_type_name(first[4] & 0x03),
        block_length: u32::from_be_bytes([0, first[5], first[6], first[7]]),
        formattable,
    })
}

/// READ BUFFER CAPACITY (MMC-6 6.6). Polled once a second while burning: a buffer that keeps
/// running dry is the early warning for a loss-of-streaming error.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct BufferCapacity {
    pub length: u32,
    pub available: u32,
}

impl BufferCapacity {
    /// How full the drive's buffer is, in percent. This is the number the burn screen shows.
    pub fn fill_percent(&self) -> u8 {
        if self.length == 0 {
            return 0;
        }
        let used = self.length.saturating_sub(self.available);
        ((used as u64 * 100) / self.length as u64).min(100) as u8
    }
}

pub fn parse_buffer_capacity(d: &[u8]) -> Option<BufferCapacity> {
    let length = be32(d, 4)?;
    let available = be32(d, 8)?;
    // Some drives report nonsense here; libburn defaults those to "half full" rather than trust
    // an available count larger than the buffer itself.
    let available = if available > length { length / 2 } else { available };
    Some(BufferCapacity { length, available })
}

/// One write speed the drive offers for this medium (GET PERFORMANCE type 3, MMC-6 6.8).
#[derive(Debug, Clone, Copy, Serialize)]
pub struct WriteSpeed {
    /// Write Rotation Control: 0 = CLV/PCAV, 1 = CAV.
    pub wrc: u8,
    pub end_lba: u32,
    pub read_kbps: u32,
    pub write_kbps: u32,
}

impl WriteSpeed {
    /// The speed as the multiplier a burner UI shows, against the 1x rate of `profile`.
    ///
    /// The base is not a constant: 1x is 1385 kB/s on a DVD but 176.4 kB/s on a CD. Dividing a CD
    /// speed by the DVD base turns a 24x CD-R into "3.1x", which is what this code did until a
    /// real drive with a real CD-R said otherwise.
    pub fn factor_for(&self, profile: u16) -> f32 {
        self.write_kbps as f32 / one_x_kbps(profile)
    }
}

/// 1x in kB/s for the medium class of `profile`, as drives count their speeds.
///
/// **CD: 176.4, not 150.** The drive counts raw frames – 75 per second at 2352 bytes – and libburn
/// agrees (`libburn.h`: "1xCD = 176.4 k/s"). 150 is the *user data* rate of a data CD (75 × 2048
/// bytes = 150 KiB/s); with it, a GP57ES40's 10x/16x/24x showed up as 11.8x/18.8x/28.2x until the
/// first simulated burn measured exactly 10x. See [`user_data_one_x_kbps`] for the other number.
/// (Blu-ray would be 4496, but we neither read nor write it.)
pub fn one_x_kbps(profile: u16) -> f32 {
    match profile {
        0x0008..=0x000A => 176.4,
        _ => crate::scsi::cdb::DVD_1X_KBPS as f32,
    }
}

/// 1x as **user data** in kB/s (1000 bytes), i.e. what a burn of 2048-byte sectors measures: on a
/// CD 75 sectors × 2048 bytes = 153.6 kB/s; on a DVD the 1385 kB/s already are user data.
pub fn user_data_one_x_kbps(profile: u16) -> f64 {
    match profile {
        0x0008..=0x000A => 75.0 * 2048.0 / 1000.0,
        _ => f64::from(crate::scsi::cdb::DVD_1X_KBPS),
    }
}

pub fn parse_write_speeds(d: &[u8]) -> Option<Vec<WriteSpeed>> {
    // 8-byte header, then 16 bytes per descriptor. The header's data length counts everything
    // after itself minus the 4 length bytes, but the buffer we actually received is the safer
    // bound – short reads are normal here.
    let body = d.get(8..)?;
    Some(
        body.as_chunks::<16>()
            .0
            .iter()
            .filter_map(|c| {
                Some(WriteSpeed {
                    wrc: (c[0] >> 3) & 0x03,
                    end_lba: be32(c, 4)?,
                    read_kbps: be32(c, 8)?,
                    write_kbps: be32(c, 12)?,
                })
            })
            .filter(|s| s.write_kbps > 0)
            .collect(),
    )
}

/// The write parameters page as the drive currently has it (MODE SENSE(10), page 05).
///
/// We only need one thing from it – [`page_len`], the length the drive expects back in MODE
/// SELECT. Drives disagree (0x32 and 0x36 are both common) and a wrong length gets the whole page
/// rejected, which on a DVD-R means a refused burn rather than a broken one. The remaining fields
/// are logged so a rejected page can be compared against what we sent.
///
/// [`page_len`]: WriteParametersPage::page_len
#[derive(Debug, Clone, Copy, Serialize)]
pub struct WriteParametersPage {
    pub page_len: u8,
    pub write_type: u8,
    pub test_write: bool,
    pub underrun_proof: bool,
    pub track_mode: u8,
    pub data_block_type: u8,
}

pub fn parse_write_parameters_page(d: &[u8]) -> Option<WriteParametersPage> {
    // 8-byte mode parameter header, then the block descriptors, then the page itself.
    let bd_len = be16(d, 6)? as usize;
    let p = d.get(8 + bd_len..)?;
    if p.len() < 6 || p[0] & 0x3F != crate::scsi::cdb::MODE_PAGE_WRITE_PARAMETERS {
        return None;
    }
    Some(WriteParametersPage {
        page_len: p[1],
        write_type: p[2] & 0x0F,
        test_write: p[2] & 0x10 != 0,
        underrun_proof: p[2] & 0x40 != 0,
        track_mode: p[3] & 0x0F,
        data_block_type: p[4] & 0x0F,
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

    /// A blank DVD-R as the drive describes it: track 1, session 1, NWA at 0, nothing recorded.
    fn blank_track_info() -> Vec<u8> {
        let mut d = vec![0u8; 36];
        d[1] = 34; // data length
        d[2] = 1; // track number LSB
        d[3] = 1; // session number LSB
        d[5] = 0x04; // track mode: data
        d[6] = 0x40; // Blank
        d[7] = 0x01; // NWA_V
        d[8..12].copy_from_slice(&0u32.to_be_bytes()); // track start
        d[12..16].copy_from_slice(&0u32.to_be_bytes()); // next writable address
        d[16..20].copy_from_slice(&2_298_496u32.to_be_bytes()); // free blocks
        d[24..28].copy_from_slice(&2_298_496u32.to_be_bytes()); // track size
        d
    }

    #[test]
    fn track_info_of_a_blank_disc() {
        let t = parse_track_info(&blank_track_info()).unwrap();
        assert_eq!((t.track, t.session), (1, 1));
        assert!(t.blank && t.nwa_valid && !t.damage);
        assert_eq!(t.next_writable, 0);
        assert_eq!(t.free_blocks, 2_298_496);
    }

    #[test]
    fn track_info_flags_damage_and_missing_nwa() {
        let mut d = blank_track_info();
        d[5] |= 0x20; // Damage
        d[7] &= !0x01; // NWA_V cleared
        let t = parse_track_info(&d).unwrap();
        assert!(t.damage, "a damaged track must never be written to");
        assert!(!t.nwa_valid);
    }

    #[test]
    fn track_info_reads_16_bit_track_numbers_and_survives_short_replies() {
        let mut d = blank_track_info();
        d[2] = 0x34;
        d[32] = 0x12; // track number MSB, appended when MMC widened the field
        d[3] = 0x78;
        d[33] = 0x56;
        assert_eq!(parse_track_info(&d).unwrap().track, 0x1234);
        assert_eq!(parse_track_info(&d).unwrap().session, 0x5678);
        // Drives that answer with the short form have no high byte at all.
        let short = &d[..32];
        assert_eq!(parse_track_info(short).unwrap().track, 0x34);
        assert!(parse_track_info(&d[..20]).is_none(), "too short to be trusted");
    }

    #[test]
    fn format_capacities_separate_current_from_formattable() {
        let mut d = vec![0u8, 0, 0, 16];
        d.extend_from_slice(&2_295_104u32.to_be_bytes());
        d.extend_from_slice(&[0x02, 0, 0, 0]); // formatted
        d.extend_from_slice(&2_295_104u32.to_be_bytes());
        d.extend_from_slice(&[0x26 << 2, 0, 0, 0]); // DVD+RW background format
        let c = parse_format_capacities(&d).unwrap();
        assert_eq!(c.blocks, 2_295_104);
        assert_eq!(c.descriptor_type_name, "formatiert");
        assert_eq!(c.media_capacity(), Some(2_295_104));
        assert_eq!(c.formattable.len(), 1);
        assert_eq!(c.formattable[0].format_type, 0x26);
    }

    /// What a GP57ES40 really answers with a blank CD-R in the tray: descriptor type 3 and the
    /// drive's own maximum, not the disc's capacity. Believing it would plan a burn 170 MiB too
    /// large.
    #[test]
    fn format_capacities_of_type_3_describe_the_drive_not_the_disc() {
        let d = [0x00, 0x00, 0x00, 0x08, 0x00, 0x06, 0xCB, 0xA6, 0x03, 0x00, 0x08, 0x00];
        let c = parse_format_capacities(&d).unwrap();
        assert_eq!(c.blocks, 445_350);
        assert_eq!(c.descriptor_type, 3);
        assert_eq!(c.block_length, 2048, "bytes 5..8 are the block length here, not a parameter");
        assert_eq!(c.media_capacity(), None, "must not be used as the disc capacity");
    }

    #[test]
    fn buffer_capacity_percentage() {
        let mut d = vec![0u8; 12];
        d[4..8].copy_from_slice(&1_048_576u32.to_be_bytes());
        d[8..12].copy_from_slice(&262_144u32.to_be_bytes());
        let b = parse_buffer_capacity(&d).unwrap();
        assert_eq!(b.fill_percent(), 75, "three quarters used");
        // A drive claiming more free than it has gets defaulted to half full, not believed.
        d[8..12].copy_from_slice(&9_999_999u32.to_be_bytes());
        assert_eq!(parse_buffer_capacity(&d).unwrap().fill_percent(), 50);
    }

    #[test]
    fn write_speeds_are_listed_as_factors() {
        let mut d = vec![0u8; 8];
        for (wrc, kbps) in [(0u8, 1385u32), (1, 5540)] {
            let mut desc = vec![0u8; 16];
            desc[0] = wrc << 3;
            desc[4..8].copy_from_slice(&2_295_103u32.to_be_bytes());
            desc[8..12].copy_from_slice(&kbps.to_be_bytes());
            desc[12..16].copy_from_slice(&kbps.to_be_bytes());
            d.extend_from_slice(&desc);
        }
        // A descriptor that offers no write speed at all is not a choice we can present.
        d.extend_from_slice(&[0u8; 16]);
        let speeds = parse_write_speeds(&d).unwrap();
        assert_eq!(speeds.len(), 2);
        assert!((speeds[0].factor_for(0x11) - 1.0).abs() < 0.01, "DVD: 1x = 1385 kB/s");
        assert!((speeds[1].factor_for(0x11) - 4.0).abs() < 0.01);
        // The same numbers on a CD-R are 7.9x and 31x – 1x is 176.4 kB/s there.
        assert!((speeds[0].factor_for(0x09) - 7.85).abs() < 0.01, "CD: 1x = 176.4 kB/s");
        assert_eq!(one_x_kbps(0x09), 176.4);
        assert_eq!(one_x_kbps(0x11), 1385.0);
        assert!((user_data_one_x_kbps(0x09) - 153.6).abs() < 1e-9);
        assert_eq!(speeds[1].wrc, 1);
    }

    #[test]
    fn write_parameters_page_yields_the_length_to_send_back() {
        let mut d = vec![0u8; 8]; // mode parameter header, no block descriptors
        d.extend_from_slice(&[0x05, 0x32, 0x42, 0x05, 0x08, 0x00]);
        let p = parse_write_parameters_page(&d).unwrap();
        assert_eq!(p.page_len, 0x32, "this is what MODE SELECT has to echo");
        assert_eq!(p.write_type, 2);
        assert!(p.underrun_proof && !p.test_write);
        assert_eq!(p.data_block_type, 8);
        // A reply carrying a different page is not ours to interpret.
        let mut wrong = vec![0u8; 8];
        wrong.extend_from_slice(&[0x2A, 0x32, 0, 0, 0, 0]);
        assert!(parse_write_parameters_page(&wrong).is_none());
    }

    /// Answers a real HL-DT-ST GP57ES40 (fw RF01) gave with a blank CD-R in the tray, captured
    /// over SG_IO on 2026-09-22. Fixtures we invent can agree with a parser that is wrong; these
    /// cannot.
    mod real_gp57es40_with_blank_cdr {
        use super::*;

        #[test]
        fn inquiry() {
            let d = [
                0x05, 0x80, 0x00, 0x32, 0x5B, 0x00, 0x00, 0x00, 0x48, 0x4C, 0x2D, 0x44, 0x54, 0x2D, 0x53, 0x54, 0x44, 0x56, 0x44, 0x52, 0x41, 0x4D,
                0x20, 0x47, 0x50, 0x35, 0x37, 0x45, 0x53, 0x34, 0x30, 0x20, 0x52, 0x46, 0x30, 0x31,
            ];
            let i = parse_inquiry(&d).unwrap();
            assert_eq!(i.vendor, "HL-DT-ST");
            assert_eq!(i.product, "DVDRAM GP57ES40");
            assert_eq!(i.revision, "RF01");
            assert!(i.removable);
        }

        #[test]
        fn disc_information_of_a_blank() {
            let d = [
                0x00, 0x20, 0x00, 0x01, 0x01, 0x01, 0x01, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x61, 0x1A, 0x42, 0x00, 0x4F,
                0x3B, 0x47, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ];
            let i = parse_disc_info(&d).unwrap();
            assert_eq!(i.status_code, 0, "blank");
            assert_eq!(i.disc_status, "leer");
            assert!(!i.erasable, "a CD-R is not erasable");
            assert_eq!(i.sessions, 1);
            assert_eq!((i.first_track, i.last_track), (1, 1));
        }

        #[test]
        fn track_information_of_a_blank() {
            let d = [
                0x00, 0x22, 0x01, 0x01, 0x00, 0x04, 0x4F, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x7D, 0xA4, 0x00, 0x00,
                0x00, 0x00, 0x00, 0x05, 0x7D, 0xA4, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ];
            let t = parse_track_info(&d).unwrap();
            assert_eq!((t.track, t.session), (1, 1));
            assert!(t.blank && t.nwa_valid && !t.damage);
            assert_eq!(t.next_writable, 0);
            // 359 844 blocks – a plain 80-minute CD-R, and the number the burn has to fit into.
            assert_eq!(t.free_blocks, 359_844);
            assert_eq!(t.track_size, 359_844);
        }

        /// The page the drive had loaded by itself: write type 1 (TAO), track mode 4 (data),
        /// block type 8 (Mode 1, 2048 B), BUFE on. `burn::recipe::mode_page_5` builds the same
        /// bytes for a CD – that agreement is the point of this test.
        #[test]
        fn write_parameters_page_the_drive_had_loaded() {
            let d = [
                0x00, 0x3A, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x32, 0x41, 0xC4, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x96,
            ];
            let p = parse_write_parameters_page(&d).unwrap();
            assert_eq!(p.page_len, 0x32);
            assert_eq!(p.write_type, 1, "TAO");
            assert_eq!(p.track_mode, 4, "data track");
            assert_eq!(p.data_block_type, 8, "Mode 1, 2048 bytes");
            assert!(p.underrun_proof && !p.test_write);
        }

        #[test]
        fn buffer_capacity_at_rest() {
            let d = [0x00, 0x0A, 0x00, 0x00, 0x00, 0x09, 0x6F, 0xE0, 0x00, 0x00, 0x00, 0x00];
            let b = parse_buffer_capacity(&d).unwrap();
            assert_eq!(b.length, 618_464);
            // At rest the drive reports nothing available, which reads as "100 % full". The
            // number only means something while a burn is running – the burn screen has to say
            // so rather than show a scary full bar.
            assert_eq!(b.available, 0);
            assert_eq!(b.fill_percent(), 100);
        }

        #[test]
        fn write_speeds_are_cd_speeds() {
            let mut d = vec![0x00, 0x00, 0x00, 0x34, 0x00, 0x00, 0x00, 0x00];
            for (wrc, kbps) in [(1u8, 4233u32), (1, 2822), (0, 1764)] {
                let mut desc = vec![0u8; 16];
                desc[0] = wrc << 3;
                desc[4..8].copy_from_slice(&359_846u32.to_be_bytes());
                desc[8..12].copy_from_slice(&kbps.to_be_bytes());
                desc[12..16].copy_from_slice(&kbps.to_be_bytes());
                d.extend_from_slice(&desc);
            }
            let speeds = parse_write_speeds(&d).unwrap();
            assert_eq!(speeds.len(), 3);
            // 4233/2822/1764 kB/s are the standard 24x/16x/10x on a CD – confirmed by the first
            // simulated burn, which measured 10x of user data at 1764 – and would be a
            // nonsensical 3.1x against the DVD base.
            assert!((speeds[0].factor_for(0x09) - 24.0).abs() < 0.01);
            assert!((speeds[1].factor_for(0x09) - 16.0).abs() < 0.01);
            assert!((speeds[2].factor_for(0x09) - 10.0).abs() < 0.01);
            assert!((speeds[0].factor_for(0x11) - 3.1).abs() < 0.1, "the wrong base, kept as a warning");
        }
    }

    #[test]
    fn copyright_regions() {
        let cr = parse_dvd_copyright(&[0, 6, 0, 0, 1, 0xFD, 0, 0]).unwrap();
        assert_eq!(cr.protection, "CSS/CPPM");
        assert_eq!(cr.regions, vec![2]);
    }
}

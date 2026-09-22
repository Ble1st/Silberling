//! Host-side probe: runs the app's own CDB builders and MMC parsers against a real drive that is
//! plugged into the development machine, over Linux' SG_IO ioctl.
//!
//! Why this exists: on the phone the drive occupies the only USB port, so the app's log is the
//! only channel. When the drive is attached to the PC instead, this tool exercises exactly the
//! same `scsi::cdb` and `scsi::mmc` code against real answers – which is the difference between
//! "my parser agrees with my own test fixture" and "my parser agrees with the drive".
//!
//! **Read-only.** It sends the seven commands of `drive::medium` and nothing else; there is no
//! code path here that writes, formats, blanks or closes anything.
//!
//! Usage: `cargo run --example probe_drive [/dev/sg0]`

use std::fs::OpenOptions;
use std::os::fd::AsRawFd;

use silberling_core::scsi::{cdb, mmc};

const SG_IO: u64 = 0x2285;
const SG_DXFER_NONE: i32 = -1;
const SG_DXFER_FROM_DEV: i32 = -3;

#[repr(C)]
#[derive(Default)]
struct SgIoHdr {
    interface_id: i32,
    dxfer_direction: i32,
    cmd_len: u8,
    mx_sb_len: u8,
    iovec_count: u16,
    dxfer_len: u32,
    dxferp: *mut libc::c_void,
    cmdp: *mut u8,
    sbp: *mut u8,
    timeout: u32,
    flags: u32,
    pack_id: i32,
    _pad: u32,
    usr_ptr: *mut libc::c_void,
    status: u8,
    masked_status: u8,
    msg_status: u8,
    sb_len_wr: u8,
    host_status: u16,
    driver_status: u16,
    resid: i32,
    duration: u32,
    info: u32,
}

struct SgDrive {
    file: std::fs::File,
}

impl SgDrive {
    fn open(path: &str) -> std::io::Result<SgDrive> {
        Ok(SgDrive { file: OpenOptions::new().read(true).write(true).open(path)? })
    }

    /// One command with an optional data-in phase. Returns the received bytes, or the sense data
    /// as an error string.
    fn exec(&mut self, cdb: &[u8], alloc: usize) -> Result<Vec<u8>, String> {
        let mut data = vec![0u8; alloc];
        let mut sense = [0u8; 32];
        let mut cmd = cdb.to_vec();
        let mut h = SgIoHdr {
            interface_id: i32::from(b'S'),
            dxfer_direction: if alloc == 0 { SG_DXFER_NONE } else { SG_DXFER_FROM_DEV },
            cmd_len: cmd.len() as u8,
            mx_sb_len: sense.len() as u8,
            dxfer_len: alloc as u32,
            dxferp: if alloc == 0 { std::ptr::null_mut() } else { data.as_mut_ptr().cast() },
            cmdp: cmd.as_mut_ptr(),
            sbp: sense.as_mut_ptr(),
            timeout: 20_000,
            ..Default::default()
        };
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), SG_IO, &mut h as *mut SgIoHdr) };
        if rc < 0 {
            return Err(format!("ioctl: {}", std::io::Error::last_os_error()));
        }
        if h.status != 0 || h.host_status != 0 || h.driver_status != 0 {
            let s = &sense[..h.sb_len_wr as usize];
            let decoded = crate::decode_sense(s);
            return Err(format!("Status 0x{:02X}, Host {}, Treiber {} – {decoded}", h.status, h.host_status, h.driver_status));
        }
        let got = alloc.saturating_sub(h.resid.max(0) as usize);
        data.truncate(got);
        Ok(data)
    }
}

fn decode_sense(s: &[u8]) -> String {
    match silberling_core::scsi::sense::Sense::parse(s) {
        Some(sense) => sense.describe(),
        None => format!("Sense nicht lesbar: {}", silberling_core::hex::bytes(s)),
    }
}

/// Runs one command, prints the raw bytes, and hands them to `parse` for the decoded line.
fn step<T>(d: &mut SgDrive, title: &str, cdb: &[u8], alloc: usize, parse: impl FnOnce(&[u8]) -> Option<T>, show: impl FnOnce(&T) -> String) {
    println!("\n── {title} ──");
    println!("   CDB: {}", silberling_core::hex::bytes(cdb));
    match d.exec(cdb, alloc) {
        Ok(data) => {
            println!("   {} Bytes: {}", data.len(), silberling_core::hex::bytes(&data[..data.len().min(64)]));
            match parse(&data) {
                Some(v) => println!("   → {}", show(&v)),
                None => println!("   → Parser hat abgelehnt (zu kurz oder unerwartetes Format)"),
            }
        }
        Err(e) => println!("   ✗ {e}"),
    }
}

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "/dev/sg0".to_string());
    println!("Silberling – Laufwerkstest über SG_IO auf {path}");
    println!("Nur lesende Kommandos. Es wird nichts geschrieben, formatiert oder gelöscht.");

    let mut d = match SgDrive::open(&path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{path} lässt sich nicht öffnen: {e}");
            eprintln!("Tipp: gehört dein Benutzer zur Gruppe 'cdrom'? (getfacl {path})");
            std::process::exit(1);
        }
    };

    step(
        &mut d,
        "INQUIRY",
        &cdb::inquiry(36),
        36,
        mmc::parse_inquiry,
        |i| format!("{} {} (Rev {}), Typ {}", i.vendor, i.product, i.revision, i.peripheral_type_name),
    );

    // Remembered so the write speeds can be shown against the right 1x (CD 150, DVD 1385 kB/s).
    let mut current_profile = 0u16;
    if let Ok(data) = d.exec(&cdb::get_configuration(1, 0, 8), 8)
        && let Some(c) = mmc::parse_configuration(&data)
    {
        current_profile = c.current_profile;
    }

    step(&mut d, "GET CONFIGURATION (Profil + Features)", &cdb::get_configuration(0, 0, 512), 512, mmc::parse_configuration, |c| {
        let mut s = format!("Profil {} (0x{:04X})", c.current_profile_name, c.current_profile);
        match c.write_support {
            Some(w) => s += &format!(
                "\n     Schreib-Features: BUF={}, TestWrite={}, DVD-RW={}, DVD+R={}, DVD+RW={}, Link-Size={:?}",
                w.underrun_proof, w.test_write, w.dvd_rw, w.dvd_plus_r, w.dvd_plus_rw, w.link_size
            ),
            None => s += "\n     Schreib-Features: keine gemeldet",
        }
        let current: Vec<String> = c.profiles.iter().filter(|p| p.current).map(|p| format!("{} (0x{:04X})", p.name, p.code)).collect();
        s += &format!("\n     Aktuelle Profile: {}", if current.is_empty() { "–".into() } else { current.join(", ") });
        s += &format!("\n     {} Features gemeldet", c.features.len());
        s
    });

    step(&mut d, "READ DISC INFORMATION", &cdb::read_disc_information(32), 32, mmc::parse_disc_info, |i| {
        format!(
            "{}, letzte Session {}, löschbar={}, Sessions {}, Tracks {}–{}",
            i.disc_status, i.last_session_state, i.erasable, i.sessions, i.first_track, i.last_track
        )
    });

    for track in [1u32, 0xFF] {
        step(&mut d, &format!("READ TRACK INFORMATION (Track {track})"), &cdb::read_track_information(track, 36), 36, mmc::parse_track_info, |t| {
            format!(
                "Track {} / Session {}: Start {}, NWA {} (gültig={}), frei {}, Größe {}, leer={}, beschädigt={}",
                t.track, t.session, t.start_lba, t.next_writable, t.nwa_valid, t.free_blocks, t.track_size, t.blank, t.damage
            )
        });
    }

    step(&mut d, "READ FORMAT CAPACITIES", &cdb::read_format_capacities(252), 252, mmc::parse_format_capacities, |c| {
        let mut s = format!("{} Blöcke à {} B ({})", c.blocks, c.block_length, c.descriptor_type_name);
        s += &match c.media_capacity() {
            Some(b) => format!("\n     → Kapazität des Mediums: {b} Blöcke"),
            None => "\n     → beschreibt NICHT das eingelegte Medium, wird nicht als Kapazität verwendet".into(),
        };
        for f in &c.formattable {
            s += &format!("\n     formatierbar: {} Blöcke, Typ 0x{:02X}", f.blocks, f.format_type);
        }
        s
    });

    // GET PERFORMANCE: header first to learn the count, then the descriptors.
    println!("\n── GET PERFORMANCE (Schreibgeschwindigkeiten, 1x = {} kB/s) ──", mmc::one_x_kbps(current_profile));
    match d.exec(&cdb::get_performance_write_speeds(0), cdb::performance_alloc(0) as usize) {
        Ok(head) if head.len() >= 4 => {
            let count = (u32::from_be_bytes([head[0], head[1], head[2], head[3]]).saturating_sub(4) / 16) as u16;
            println!("   Kopf meldet {count} Deskriptoren");
            let n = count.clamp(1, 16);
            match d.exec(&cdb::get_performance_write_speeds(n), cdb::performance_alloc(n) as usize) {
                Ok(data) => match mmc::parse_write_speeds(&data) {
                    Some(speeds) if !speeds.is_empty() => {
                        for s in speeds {
                            println!("   → {:.1}x ({} kB/s), WRC {}, bis LBA {}", s.factor_for(current_profile), s.write_kbps, s.wrc, s.end_lba);
                        }
                    }
                    _ => println!("   → keine verwertbaren Deskriptoren: {}", silberling_core::hex::bytes(&data)),
                },
                Err(e) => println!("   ✗ {e}"),
            }
        }
        Ok(short) => println!("   ✗ Kopf zu kurz: {}", silberling_core::hex::bytes(&short)),
        Err(e) => println!("   ✗ {e}"),
    }

    step(
        &mut d,
        "MODE SENSE(10) Seite 05 (Write Parameters)",
        &cdb::mode_sense_10(cdb::MODE_PAGE_WRITE_PARAMETERS, 64),
        64,
        mmc::parse_write_parameters_page,
        |p| {
            format!(
                "Seitenlänge 0x{:02X}, Write Type {}, TestWrite={}, BUFE={}, Track Mode {}, Data Block Type {}",
                p.page_len, p.write_type, p.test_write, p.underrun_proof, p.track_mode, p.data_block_type
            )
        },
    );

    step(&mut d, "READ BUFFER CAPACITY", &cdb::read_buffer_capacity(16), 16, mmc::parse_buffer_capacity, |b| {
        format!("{} Bytes Puffer, {} frei ({} % gefüllt)", b.length, b.available, b.fill_percent())
    });

    println!("\nFertig. Es wurde ausschließlich gelesen.");
}

//! What may be burned onto the blank in the drive, decided against a **fresh** media report
//! (`Drive::inspect_medium`) right before the burn – never against what the UI remembered.
//!
//! Two kinds of request:
//! - [`test_pattern`] (step 7.4, "Probebrand"): a [`crate::image::PatternImage`], **simulated
//!   only**. Laser off, the blank stays blank, but the write parameters, the speed, tens of
//!   thousands of WRITEs over USB, the buffer, the close chain and the power draw are real.
//!   A test pattern on a real disc would only waste a blank, so `simulate = false` is refused.
//! - [`image`] (step 7.5): an ISO file the user picked ([`crate::image::file::FileImage`]),
//!   simulated or for real. For real only when the file carries a recognisable file system –
//!   a holiday photo renamed to `.iso` would otherwise cost a blank.
//!
//! Every refusal is a German sentence for the UI.

use log::info;
use serde::Deserialize;

use super::BurnOptions;
use super::recipe::{Profile, track_layout};
use crate::drive::medium::BlankInfo;
use crate::image::file::ImageProbe;

/// Test pattern request from the UI.
#[derive(Debug, Clone, Deserialize)]
pub struct TestBurnRequest {
    /// Size of the test pattern in 2048-byte sectors.
    pub sectors: u32,
    /// One of the drive's write speeds (kB/s), or `None` for the drive's own choice.
    pub write_kbps: Option<u32>,
    pub simulate: bool,
}

/// Image burn request from the UI; the size comes from the file itself.
#[derive(Debug, Clone, Deserialize)]
pub struct ImageBurnRequest {
    pub write_kbps: Option<u32>,
    pub simulate: bool,
    /// Read the disc back and compare after a real burn (7.6). On by default.
    #[serde(default = "yes")]
    pub verify: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct BurnPlan {
    pub profile: Profile,
    pub sectors: u32,
    pub options: BurnOptions,
    /// Compare the disc with the image afterwards; never for a simulation (nothing to read).
    pub verify: bool,
}

/// The checks every burn shares: a writable, burnable medium, simulation only where the medium
/// has it, and a speed the drive actually offered.
fn common(info: &BlankInfo, simulate: bool, write_kbps: Option<u32>) -> Result<(Profile, BurnOptions), String> {
    let Some(profile) = info.writable else {
        return Err(format!("Kein beschreibbares Medium: {}", info.verdict));
    };
    if !info.burnable {
        return Err(info.verdict.clone());
    }
    if simulate && (!info.can_simulate || !profile.can_simulate()) {
        return Err(format!("{} kann nicht simuliert werden – Simulation nur auf DVD-R/-RW oder CD.", profile.text()));
    }
    let mut options = BurnOptions::for_profile(profile);
    options.simulate = simulate;
    // BUFE only when the drive says it can; setting it on a drive without it gets the page refused.
    options.underrun_proof = info.underrun_proof;
    if let Some(kbps) = write_kbps {
        // The speed has to be one the drive offered; its descriptor also gives the end LBA.
        let Some(speed) = info.speeds.iter().find(|s| s.write_kbps == kbps) else {
            let offered: Vec<String> = info.speeds.iter().map(|s| s.write_kbps.to_string()).collect();
            return Err(format!("{kbps} kB/s bietet das Laufwerk nicht an (angeboten: {})", offered.join(", ")));
        };
        options.write_kbps = Some(kbps);
        options.speed_end_lba = speed.end_lba;
    }
    Ok((profile, options))
}

fn free_blocks(info: &BlankInfo) -> u32 {
    info.free_blocks.or(info.capacity_blocks).unwrap_or(u32::MAX)
}

/// Simulated burn of the test pattern; the size is clamped to the free space.
pub fn test_pattern(info: &BlankInfo, req: &TestBurnRequest) -> Result<BurnPlan, String> {
    if !req.simulate {
        return Err("Das Testmuster wird nur simuliert. Echt gebrannt werden nur ISO-Dateien.".into());
    }
    let (profile, options) = common(info, true, req.write_kbps)?;
    if req.sectors == 0 {
        return Err("Das Testmuster braucht mindestens einen Sektor.".into());
    }
    let sectors = req.sectors.min(free_blocks(info));
    Ok(BurnPlan { profile, sectors, options, verify: false })
}

/// Burn of an ISO file. Unlike the pattern, an image that does not fit is refused, not cut.
pub fn image(info: &BlankInfo, probe: &ImageProbe, req: &ImageBurnRequest) -> Result<BurnPlan, String> {
    if probe.sectors == 0 {
        return Err(format!("„{}“ ist leer.", probe.label));
    }
    if !req.simulate && !probe.recognised() {
        return Err(format!(
            "„{}“: {}. Echt gebrannt wird nur ein Disc-Image mit ISO 9660 oder UDF – eine Simulation geht trotzdem.",
            probe.label, probe.filesystem
        ));
    }
    let (profile, options) = common(info, req.simulate, req.write_kbps)?;
    let layout = track_layout(profile, options.write_type, probe.sectors);
    let free = free_blocks(info);
    if layout.write_sectors > free {
        return Err(format!(
            "„{}“ passt nicht: {} Sektoren ({:.0} MiB) nötig, auf der {} sind {} frei ({:.0} MiB).",
            probe.label,
            layout.write_sectors,
            layout.write_sectors as f64 / 512.0,
            profile.text(),
            free,
            free as f64 / 512.0
        ));
    }
    info!(
        "Brennplan: „{}“ ({}, {} Sektoren, geschrieben {}) auf {}, {}, Tempo {:?} kB/s, {} von {} freien Sektoren",
        probe.label,
        probe.filesystem,
        probe.sectors,
        layout.write_sectors,
        profile.text(),
        if req.simulate { "SIMULATION" } else { "ECHT" },
        options.write_kbps,
        layout.write_sectors,
        free
    );
    Ok(BurnPlan { profile, sectors: probe.sectors, options, verify: req.verify && !req.simulate })
}

/// A folder turned into a UDF layout (Phase 8) goes through [`image`] like any file: this is
/// its probe. Always "recognised" – we wrote the file system ourselves.
pub fn folder_probe(layout: &crate::udf::build::UdfLayout) -> ImageProbe {
    ImageProbe {
        label: format!("Ordner „{}“", layout.volume_id),
        bytes: layout.total_sectors as u64 * 2048,
        sectors: layout.total_sectors,
        iso9660: true,
        udf: true,
        volume_id: Some(layout.volume_id.clone()),
        filesystem: if layout.video_ts.is_some() { "UDF 1.02 + ISO 9660 (DVD-Video)".into() } else { "UDF 1.02 + ISO 9660/Joliet".into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scsi::mmc::WriteSpeed;

    /// What the GP57ES40 reported for the blank CD-R (7.2 on the device).
    fn cd_r() -> BlankInfo {
        BlankInfo {
            profile: Some(0x09),
            profile_name: "CD-R".into(),
            writable: Some(Profile::CdR),
            write_type: None,
            disc_status: Some("leer".into()),
            erasable: false,
            sessions: 1,
            capacity_blocks: Some(359_844),
            capacity_source: String::new(),
            next_writable: Some(0),
            free_blocks: Some(359_844),
            damaged: false,
            speeds: [4233, 2822, 1764].map(|k| WriteSpeed { wrc: 0, end_lba: 359_843, read_kbps: 0, write_kbps: k }).to_vec(),
            one_x_kbps: 176.4,
            write_page_len: Some(0x32),
            underrun_proof: true,
            can_simulate: true,
            burnable: true,
            verdict: "bereit".into(),
            hints: Vec::new(),
            ms: 0,
        }
    }

    fn req(sectors: u32, kbps: Option<u32>) -> TestBurnRequest {
        TestBurnRequest { sectors, write_kbps: kbps, simulate: true }
    }

    fn iso(sectors: u32, recognised: bool) -> ImageProbe {
        ImageProbe {
            label: "film.iso".into(),
            bytes: sectors as u64 * 2048,
            sectors,
            iso9660: recognised,
            udf: recognised,
            volume_id: None,
            filesystem: if recognised { "ISO 9660 + UDF".into() } else { "kein ISO 9660 und kein UDF erkannt".into() },
        }
    }

    #[test]
    fn a_blank_cd_r_gets_a_simulated_plan_with_the_chosen_speed() {
        let p = test_pattern(&cd_r(), &req(51_200, Some(1764))).unwrap();
        assert_eq!(p.profile, Profile::CdR);
        assert_eq!(p.sectors, 51_200);
        assert!(p.options.simulate);
        assert_eq!(p.options.write_kbps, Some(1764));
        assert_eq!(p.options.speed_end_lba, 359_843);
        assert_eq!(p.options.write_type, crate::burn::recipe::WriteType::Tao);
    }

    #[test]
    fn a_real_burn_of_the_pattern_is_refused() {
        let r = TestBurnRequest { simulate: false, ..req(100, None) };
        assert!(test_pattern(&cd_r(), &r).unwrap_err().contains("nur simuliert"));
    }

    #[test]
    fn unknown_speeds_and_plus_media_are_refused_for_simulation() {
        assert!(test_pattern(&cd_r(), &req(100, Some(999))).unwrap_err().contains("4233, 2822, 1764"));
        let plus = BlankInfo { writable: Some(Profile::DvdPlusR), can_simulate: false, ..cd_r() };
        assert!(test_pattern(&plus, &req(100, None)).unwrap_err().contains("nicht simuliert"));
        let pressed = BlankInfo { writable: None, burnable: false, verdict: "DVD-ROM, nicht beschreibbar".into(), ..cd_r() };
        assert!(test_pattern(&pressed, &req(100, None)).unwrap_err().contains("DVD-ROM"));
    }

    #[test]
    fn the_pattern_is_clamped_to_the_free_space() {
        assert_eq!(test_pattern(&cd_r(), &req(400_000, None)).unwrap().sectors, 359_844);
    }

    #[test]
    fn a_recognised_iso_is_burned_for_real() {
        let p = image(&cd_r(), &iso(200_000, true), &ImageBurnRequest { write_kbps: Some(2822), simulate: false, verify: true }).unwrap();
        assert!(!p.options.simulate);
        assert!(p.options.finalize);
        assert_eq!(p.sectors, 200_000);
        assert_eq!(p.options.write_kbps, Some(2822));
        assert!(p.verify, "a real burn is read back");
    }

    #[test]
    fn a_simulation_is_never_verified_and_verify_defaults_to_on() {
        let req: ImageBurnRequest = serde_json::from_str(r#"{"write_kbps":null,"simulate":true}"#).unwrap();
        assert!(req.verify);
        assert!(!image(&cd_r(), &iso(1000, true), &req).unwrap().verify);
        let off: ImageBurnRequest = serde_json::from_str(r#"{"write_kbps":null,"simulate":false,"verify":false}"#).unwrap();
        assert!(!image(&cd_r(), &iso(1000, true), &off).unwrap().verify);
    }

    #[test]
    fn an_unrecognised_file_may_only_be_simulated() {
        let real = ImageBurnRequest { write_kbps: None, simulate: false, verify: true };
        assert!(image(&cd_r(), &iso(1000, false), &real).unwrap_err().contains("Simulation geht trotzdem"));
        let sim = ImageBurnRequest { simulate: true, ..real };
        assert!(image(&cd_r(), &iso(1000, false), &sim).unwrap().options.simulate);
    }

    #[test]
    fn an_iso_that_does_not_fit_is_refused_not_cut() {
        let r = ImageBurnRequest { write_kbps: None, simulate: false, verify: true };
        let e = image(&cd_r(), &iso(359_845, true), &r).unwrap_err();
        assert!(e.contains("passt nicht") && e.contains("359845"), "{e}");
        assert!(image(&cd_r(), &iso(359_844, true), &r).is_ok());
    }

    #[test]
    fn padding_counts_against_the_free_space() {
        // DVD+R pads the last chunk to 16 sectors: 1001 sectors need 1008.
        let plus = BlankInfo { writable: Some(Profile::DvdPlusR), can_simulate: false, free_blocks: Some(1005), ..cd_r() };
        let r = ImageBurnRequest { write_kbps: None, simulate: false, verify: true };
        assert!(image(&plus, &iso(1001, true), &r).unwrap_err().contains("passt nicht"));
        assert!(image(&plus, &iso(992, true), &r).is_ok());
    }

    #[test]
    fn a_folder_that_does_not_fit_is_refused_before_anything_is_written() {
        let entries = vec![crate::udf::build::TreeEntry { path: "gross.bin".into(), is_dir: false, size: 800 * 1024 * 1024, mtime_ms: 0 }];
        let layout = crate::udf::build::plan("X", &entries, 0).unwrap();
        let probe = folder_probe(&layout);
        assert!(probe.recognised());
        let r = ImageBurnRequest { write_kbps: None, simulate: false, verify: true };
        assert!(image(&cd_r(), &probe, &r).unwrap_err().contains("passt nicht"));
    }

    #[test]
    fn simulating_an_iso_on_dvd_plus_r_is_refused() {
        let plus = BlankInfo { writable: Some(Profile::DvdPlusR), can_simulate: false, ..cd_r() };
        let e = image(&plus, &iso(1000, true), &ImageBurnRequest { write_kbps: None, simulate: true, verify: true }).unwrap_err();
        assert!(e.contains("nicht simuliert"));
    }
}

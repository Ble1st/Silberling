//! The "Probebrand" (step 7.4): a **simulated** burn of a [`crate::image::PatternImage`] onto
//! the blank in the drive. Laser off, the blank stays blank – but everything else is real:
//! the write parameters, the write speed, tens of thousands of WRITE commands over USB, the
//! buffer, the close chain, and the power draw of a drive that is spinning and working.
//!
//! Real burns come with real images (7.5, `image::FileImage`). A test pattern on a real disc
//! would only waste a blank, so [`plan`] refuses `simulate = false` outright.

use serde::Deserialize;

use super::BurnOptions;
use super::recipe::Profile;
use crate::drive::medium::BlankInfo;

/// What the UI asks for.
#[derive(Debug, Clone, Deserialize)]
pub struct TestBurnRequest {
    /// Size of the test pattern in 2048-byte sectors.
    pub sectors: u32,
    /// One of the drive's write speeds (kB/s), or `None` for the drive's own choice.
    pub write_kbps: Option<u32>,
    pub simulate: bool,
}

#[derive(Debug, Clone)]
pub struct TestBurnPlan {
    pub profile: Profile,
    pub sectors: u32,
    pub options: BurnOptions,
}

/// Checks the request against what `inspect_medium` found and fills in the burn options.
/// Every refusal is a German sentence for the UI.
pub fn plan(info: &BlankInfo, req: &TestBurnRequest) -> Result<TestBurnPlan, String> {
    if !req.simulate {
        return Err("Das Testmuster wird nur simuliert. Echtes Brennen gibt es mit einer ISO-Datei (Schritt 7.5).".into());
    }
    let Some(profile) = info.writable else {
        return Err(format!("Kein beschreibbares Medium: {}", info.verdict));
    };
    if !info.burnable {
        return Err(info.verdict.clone());
    }
    if !info.can_simulate || !profile.can_simulate() {
        return Err(format!("{} kann nicht simuliert werden – Probebrand nur auf DVD-R/-RW oder CD.", profile.text()));
    }
    if req.sectors == 0 {
        return Err("Das Testmuster braucht mindestens einen Sektor.".into());
    }
    let free = info.free_blocks.or(info.capacity_blocks).unwrap_or(u32::MAX);
    let sectors = req.sectors.min(free);
    let mut options = BurnOptions::for_profile(profile);
    options.simulate = true;
    // BUFE only when the drive says it can; setting it on a drive without it gets the page refused.
    options.underrun_proof = info.underrun_proof;
    if let Some(kbps) = req.write_kbps {
        // The speed has to be one the drive offered; its descriptor also gives the end LBA.
        let Some(speed) = info.speeds.iter().find(|s| s.write_kbps == kbps) else {
            let offered: Vec<String> = info.speeds.iter().map(|s| s.write_kbps.to_string()).collect();
            return Err(format!("{kbps} kB/s bietet das Laufwerk nicht an (angeboten: {})", offered.join(", ")));
        };
        options.write_kbps = Some(kbps);
        options.speed_end_lba = speed.end_lba;
    }
    Ok(TestBurnPlan { profile, sectors, options })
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

    #[test]
    fn a_blank_cd_r_gets_a_simulated_plan_with_the_chosen_speed() {
        let p = plan(&cd_r(), &req(51_200, Some(1764))).unwrap();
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
        assert!(plan(&cd_r(), &r).unwrap_err().contains("nur simuliert"));
    }

    #[test]
    fn unknown_speeds_and_plus_media_are_refused() {
        assert!(plan(&cd_r(), &req(100, Some(999))).unwrap_err().contains("4233, 2822, 1764"));
        let plus = BlankInfo { writable: Some(Profile::DvdPlusR), can_simulate: false, ..cd_r() };
        assert!(plan(&plus, &req(100, None)).unwrap_err().contains("nicht simuliert"));
        let pressed = BlankInfo { writable: None, burnable: false, verdict: "DVD-ROM, nicht beschreibbar".into(), ..cd_r() };
        assert!(plan(&pressed, &req(100, None)).unwrap_err().contains("DVD-ROM"));
    }

    #[test]
    fn the_pattern_is_clamped_to_the_free_space() {
        assert_eq!(plan(&cd_r(), &req(400_000, None)).unwrap().sectors, 359_844);
    }
}

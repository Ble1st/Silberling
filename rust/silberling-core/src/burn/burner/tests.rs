//! The burner against [`SimWriter`]: whole burns per profile, the simulation guard, and every way
//! a burn can end early.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::*;
use crate::burn::sim::{SimConfig, SimWriter};
use crate::image::PatternImage;

fn fast(profile: Profile) -> BurnOptions {
    BurnOptions { poll_interval: Duration::ZERO, stats_interval: Duration::ZERO, queue_chunks: 4, ..BurnOptions::for_profile(profile) }
}

struct Run {
    result: Result<BurnReport, BurnFailure>,
    progress: Vec<BurnProgress>,
}

fn burn_with(sim: &mut SimWriter, profile: Profile, image: &mut PatternImage, opts: BurnOptions, cancel: &AtomicBool) -> Run {
    let mut progress = Vec::new();
    let mut cb = |p: &BurnProgress| progress.push(p.clone());
    let result = Burner::burn(sim, profile, image, opts, &mut cb, cancel);
    Run { result, progress }
}

fn burn(sim: &mut SimWriter, profile: Profile, sectors: u32, opts: BurnOptions) -> Run {
    burn_with(sim, profile, &mut PatternImage::new(sectors), opts, &AtomicBool::new(false))
}

/// The disc holds the pattern for the image's sectors and zeros for the padding.
fn assert_disc_holds_pattern(sim: &SimWriter, start: u32, image: u32, written: u32) {
    let disc = sim.disc();
    for lba in 0..written {
        let at = (start + lba) as usize * SECTOR;
        let sector = &disc[at..at + SECTOR];
        if lba < image {
            assert_eq!(sector, PatternImage::sector(lba), "Sektor {lba} falsch");
        } else {
            assert!(sector.iter().all(|&b| b == 0), "Füllsektor {lba} nicht leer");
        }
    }
}

fn writes(sim: &SimWriter) -> Vec<String> {
    sim.commands().into_iter().filter(|c| c.starts_with("WRITE")).collect()
}

fn others(sim: &SimWriter) -> Vec<String> {
    sim.commands().into_iter().filter(|c| !c.starts_with("WRITE")).collect()
}

#[test]
fn cd_r_track_at_once_end_to_end() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let run = burn(&mut sim, Profile::CdR, 1000, fast(Profile::CdR));
    let report = run.result.unwrap();
    assert_eq!(
        others(&sim),
        [
            "DISC INFO",
            "MODE SENSE 05",
            "MODE SELECT 05",
            "MODE SENSE 05",
            "TRACK INFO 255",
            "SYNC",
            "CLOSE 001/255",
            "CLOSE 010/0"
        ]
    );
    // 1000 sectors in 64 KiB chunks: 31 full ones and a short tail of 8, no padding on CD.
    let w = writes(&sim);
    assert_eq!(w.len(), 32);
    assert_eq!(w[0], "WRITE 0+32");
    assert_eq!(w[31], "WRITE 992+8");
    assert_disc_holds_pattern(&sim, 0, 1000, 1000);
    assert_eq!(sim.disc_status(), 2, "closed without multi-session → complete");
    assert_eq!(report.written_sectors, 1000);
    assert_eq!(report.write_commands, 32);
    assert!(report.error.is_none());
    assert_eq!(run.progress.last().unwrap().phase, BurnPhase::Done);
}

#[test]
fn a_short_cd_track_is_padded_to_300_sectors() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let report = burn(&mut sim, Profile::CdR, 10, fast(Profile::CdR)).result.unwrap();
    assert_eq!(report.layout.write_sectors, 300);
    assert_eq!(sim.written_sectors(), 300);
    assert_disc_holds_pattern(&sim, 0, 10, 300);
}

#[test]
fn cd_r_simulation_leaves_the_blank_blank() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let opts = BurnOptions { simulate: true, ..fast(Profile::CdR) };
    let report = burn(&mut sim, Profile::CdR, 1000, opts).result.unwrap();
    assert!(report.simulate);
    assert!(sim.test_write(), "Test Write set in the page the drive holds");
    assert_eq!(sim.written_sectors(), 1000, "the whole run went through");
    assert!(sim.disc().is_empty(), "nothing stored");
    assert_eq!(sim.disc_status(), 0, "still blank");
}

/// The one test that protects a blank: a drive that takes MODE SELECT but drops Test Write must
/// not see a single WRITE.
#[test]
fn a_drive_that_ignores_test_write_gets_no_write_at_all() {
    let cfg = SimConfig { ignores_test_write: true, ..SimConfig::blank(Profile::CdR, 359_844) };
    let mut sim = SimWriter::new(cfg);
    let opts = BurnOptions { simulate: true, ..fast(Profile::CdR) };
    let failure = burn(&mut sim, Profile::CdR, 1000, opts).result.unwrap_err();
    assert!(matches!(failure.error, WriteError::SimulationRefused { .. }), "{:?}", failure.error);
    assert_eq!(failure.report.error_code, Some("simulation_abgelehnt"));
    assert!(writes(&sim).is_empty());
    assert!(!sim.commands().iter().any(|c| c.starts_with("CLOSE") || c.starts_with("RESERVE")));
}

#[test]
fn plus_formats_refuse_simulation_before_touching_the_drive() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdPlusR, 2_295_104));
    let opts = BurnOptions { simulate: true, ..fast(Profile::DvdPlusR) };
    let failure = burn(&mut sim, Profile::DvdPlusR, 100, opts).result.unwrap_err();
    assert!(matches!(failure.error, WriteError::Unsupported(_)));
    assert!(sim.log.is_empty(), "not a single command");
}

#[test]
fn dvd_minus_r_dao_reserves_exactly_and_ends_with_a_short_write() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdMinusR, 2_298_496));
    let report = burn(&mut sim, Profile::DvdMinusR, 1000, fast(Profile::DvdMinusR)).result.unwrap();
    assert_eq!(
        others(&sim),
        ["DISC INFO", "MODE SENSE 05", "MODE SELECT 05", "MODE SENSE 05", "TRACK INFO 1", "RESERVE 1000", "SYNC", "CLOSE 010/0"],
        "DAO: no CLOSE TRACK"
    );
    // The simulator only lets a non-ECC-multiple through as the very last WRITE of a
    // reservation – so this also proves the reservation was exact.
    assert_eq!(writes(&sim).last().unwrap(), "WRITE 992+8");
    assert_eq!(report.layout.padding(), 0);
    assert_disc_holds_pattern(&sim, 0, 1000, 1000);
}

#[test]
fn dvd_minus_r_simulation_runs_the_full_dao_sequence() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdMinusR, 2_298_496));
    let opts = BurnOptions { simulate: true, ..fast(Profile::DvdMinusR) };
    burn(&mut sim, Profile::DvdMinusR, 5000, opts).result.unwrap();
    assert!(sim.commands().contains(&"RESERVE 5000".to_string()));
    assert_eq!(sim.disc_status(), 0);
}

#[test]
fn dvd_plus_r_pads_the_last_chunk_and_finalizes() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdPlusR, 2_295_104));
    let report = burn(&mut sim, Profile::DvdPlusR, 1000, fast(Profile::DvdPlusR)).result.unwrap();
    assert_eq!(others(&sim), ["DISC INFO", "TRACK INFO 255", "RESERVE 1024", "SYNC", "CLOSE 001/1", "CLOSE 101/1"], "no page 05 on DVD+R");
    assert_eq!(writes(&sim).last().unwrap(), "WRITE 992+32");
    assert_eq!(report.layout.padding(), 24);
    assert_disc_holds_pattern(&sim, 0, 1000, 1024);
    assert_eq!(sim.disc_status(), 2);
}

#[test]
fn incremental_dvd_minus_rw_closes_track_then_session() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdMinusRwSeq, 2_298_496));
    let opts = BurnOptions { write_type: WriteType::Packet, ..fast(Profile::DvdMinusRwSeq) };
    let report = burn(&mut sim, Profile::DvdMinusRwSeq, 33, opts).result.unwrap();
    assert_eq!(others(&sim), ["DISC INFO", "MODE SENSE 05", "MODE SELECT 05", "MODE SENSE 05", "TRACK INFO 1", "SYNC", "CLOSE 001/1", "CLOSE 010/0"]);
    assert_eq!(report.layout.write_sectors, 64);
    assert_eq!(writes(&sim), ["WRITE 0+32", "WRITE 32+32"]);
}

#[test]
fn fresh_dvd_plus_rw_is_formatted_and_its_session_closed() {
    let cfg = SimConfig { bg_format_status: 0, ..SimConfig::blank(Profile::DvdPlusRw, 2_295_104) };
    let mut sim = SimWriter::new(cfg);
    let report = burn(&mut sim, Profile::DvdPlusRw, 100, fast(Profile::DvdPlusRw)).result.unwrap();
    assert_eq!(others(&sim), ["DISC INFO", "FORMAT 26", "SYNC", "SYNC", "CLOSE 010/0"]);
    assert_eq!(report.format, Some("DVD+RW: noch nie formatiert, Hintergrundformatierung wird gestartet"));
    assert_eq!(writes(&sim).last().unwrap(), "WRITE 96+4", "DVD+RW is not padded");
    assert_disc_holds_pattern(&sim, 0, 100, 100);
}

#[test]
fn formatted_dvd_plus_rw_is_just_written() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdPlusRw, 2_295_104));
    burn(&mut sim, Profile::DvdPlusRw, 100, fast(Profile::DvdPlusRw)).result.unwrap();
    assert_eq!(others(&sim), ["DISC INFO", "SYNC"]);
}

#[test]
fn restricted_overwrite_with_an_offered_quick_grow() {
    let cfg = SimConfig { quick_grow_blocks: Some(2_295_104), ..SimConfig::blank(Profile::DvdMinusRwRestricted, 2_295_104) };
    let mut sim = SimWriter::new(cfg);
    let report = burn(&mut sim, Profile::DvdMinusRwRestricted, 33, fast(Profile::DvdMinusRwRestricted)).result.unwrap();
    assert_eq!(others(&sim), ["DISC INFO", "FORMAT CAPACITIES", "FORMAT 13", "SYNC", "SYNC", "CLOSE 010/0"]);
    assert_eq!(report.layout.write_sectors, 64, "restricted overwrite is padded");
}

#[test]
fn a_write_error_stops_at_once_and_closes_nothing() {
    let cfg = SimConfig { fail_write_at: Some((500, (3, 0x0C, 0x09))), ..SimConfig::blank(Profile::CdR, 359_844) };
    let mut sim = SimWriter::new(cfg);
    let failure = burn(&mut sim, Profile::CdR, 1000, fast(Profile::CdR)).result.unwrap_err();
    assert_eq!(failure.error.code(), "datenstrom_abgerissen");
    assert_eq!(failure.report.error.as_deref(), Some("Die Daten kamen nicht schnell genug – niedrigere Geschwindigkeit wählen. (bei Sektor 480)"));
    // The chunk 480..512 failed; 15 chunks before it made it.
    assert_eq!(failure.report.written_sectors, 480);
    assert_eq!(writes(&sim).last().unwrap(), "WRITE 480+32");
    assert!(!sim.commands().iter().any(|c| c == "SYNC" || c.starts_with("CLOSE")));
}

#[test]
fn a_disconnect_ends_the_burn_without_further_commands() {
    let cfg = SimConfig { disconnect_at: Some(100), ..SimConfig::blank(Profile::CdR, 359_844) };
    let mut sim = SimWriter::new(cfg);
    let failure = burn(&mut sim, Profile::CdR, 1000, fast(Profile::CdR)).result.unwrap_err();
    assert!(failure.error.is_disconnected());
    assert_eq!(failure.report.error_code, Some("getrennt"));
    assert_eq!(sim.log.last().unwrap(), "WRITE 96+32", "nothing after the fatal WRITE");
}

#[test]
fn cancelling_syncs_but_does_not_close() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let cancel = AtomicBool::new(false);
    let mut image = PatternImage::new(1000);
    let mut seen = 0;
    let mut cb = |p: &BurnProgress| {
        if p.phase == BurnPhase::Write && p.done_sectors > 0 {
            seen += 1;
            if seen == 3 {
                cancel.store(true, Ordering::Relaxed);
            }
        }
    };
    let failure = Burner::burn(&mut sim, Profile::CdR, &mut image, fast(Profile::CdR), &mut cb, &cancel).unwrap_err();
    assert!(matches!(failure.error, WriteError::Aborted { lba: 96 }), "{:?}", failure.error);
    assert_eq!(failure.report.error_code, Some("abgebrochen"));
    assert_eq!(writes(&sim).len(), 3);
    assert_eq!(others(&sim).last().unwrap(), "SYNC");
    assert!(!sim.commands().iter().any(|c| c.starts_with("CLOSE")));
}

#[test]
fn an_unreadable_image_stops_the_burn() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let mut image = PatternImage::failing_at(1000, 700);
    let failure = burn_with(&mut sim, Profile::CdR, &mut image, fast(Profile::CdR), &AtomicBool::new(false)).result.unwrap_err();
    assert!(matches!(failure.error, WriteError::Source(ImageError::Io { lba: 700, .. })), "{:?}", failure.error);
    assert_eq!(failure.report.written_sectors, 672, "everything before the bad chunk");
}

#[test]
fn too_large_an_image_is_refused_before_anything_is_written() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdMinusR, 1000));
    let failure = burn(&mut sim, Profile::DvdMinusR, 1001, fast(Profile::DvdMinusR)).result.unwrap_err();
    assert!(matches!(failure.error, WriteError::NoSpace { needed: 1001, free: 1000 }));
    assert!(!sim.commands().iter().any(|c| c.starts_with("RESERVE") || c.starts_with("WRITE")));
}

#[test]
fn damaged_or_invalid_tracks_are_not_written() {
    for cfg in [SimConfig { damaged: true, ..SimConfig::blank(Profile::CdR, 359_844) }, SimConfig { nwa_invalid: true, ..SimConfig::blank(Profile::CdR, 359_844) }] {
        let mut sim = SimWriter::new(cfg);
        let failure = burn(&mut sim, Profile::CdR, 100, fast(Profile::CdR)).result.unwrap_err();
        assert!(matches!(failure.error, WriteError::NotWritable(_)));
        assert!(writes(&sim).is_empty());
    }
}

#[test]
fn a_closed_disc_is_refused() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    burn(&mut sim, Profile::CdR, 400, fast(Profile::CdR)).result.unwrap();
    let failure = burn(&mut sim, Profile::CdR, 400, fast(Profile::CdR)).result.unwrap_err();
    assert!(matches!(failure.error, WriteError::NotWritable(_)), "{:?}", failure.error);
}

#[test]
fn closing_reports_the_drives_progress() {
    let cfg = SimConfig { busy_polls: 5, ..SimConfig::blank(Profile::CdR, 359_844) };
    let mut sim = SimWriter::new(cfg);
    let run = burn(&mut sim, Profile::CdR, 400, fast(Profile::CdR));
    run.result.unwrap();
    let session: Vec<f32> = run.progress.iter().filter(|p| p.phase == BurnPhase::CloseSession).filter_map(|p| p.phase_percent).collect();
    assert_eq!(session.len(), 5);
    assert!(session.windows(2).all(|w| w[0] < w[1]), "rising: {session:?}");
}

#[test]
fn a_clueless_not_ready_is_taken_as_done() {
    let cfg = SimConfig { busy_polls: 50, busy_ascq: 0x00, ..SimConfig::blank(Profile::CdR, 359_844) };
    let mut sim = SimWriter::new(cfg);
    burn(&mut sim, Profile::CdR, 400, fast(Profile::CdR)).result.unwrap_err();
    // The sync gives up waiting after CLUELESS_POLLS + 1 polls; the drive is still "busy" for the
    // CLOSE after it, which the simulator refuses – exactly what a real drive would do if we
    // stopped waiting too early. What matters here: the wait itself ended.
    let turs_after_sync = sim.log.iter().skip_while(|c| *c != "SYNC").skip(1).take_while(|c| *c == "TUR").count();
    assert_eq!(turs_after_sync as u32, CLUELESS_POLLS + 1);
}

#[test]
fn a_drive_that_never_finishes_times_out() {
    let cfg = SimConfig { busy_forever: true, ..SimConfig::blank(Profile::CdR, 359_844) };
    let mut sim = SimWriter::new(cfg);
    let opts = BurnOptions { sync_limit: Duration::from_millis(20), poll_interval: Duration::from_millis(1), ..fast(Profile::CdR) };
    let failure = burn(&mut sim, Profile::CdR, 400, opts).result.unwrap_err();
    assert!(matches!(failure.error, WriteError::Timeout { what: "SYNCHRONIZE CACHE", .. }), "{:?}", failure.error);
}

#[test]
fn the_write_speed_is_set_first_and_a_refusal_is_not_fatal() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let opts = BurnOptions { write_kbps: Some(1764), ..fast(Profile::CdR) };
    let report = burn(&mut sim, Profile::CdR, 400, opts.clone()).result.unwrap();
    assert_eq!(others(&sim)[..3], ["DISC INFO", "SPEED 1764", "MODE SENSE 05"]);
    assert_eq!(report.write_kbps, Some(1764));

    let mut refusing = SimWriter::new(SimConfig { refuses_speed: true, ..SimConfig::blank(Profile::CdR, 359_844) });
    burn(&mut refusing, Profile::CdR, 400, opts).result.unwrap();
    assert_eq!(refusing.written_sectors(), 400);
}

#[test]
fn the_read_ahead_queue_is_bounded_and_the_stats_are_filled() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let run = burn(&mut sim, Profile::CdR, 2000, fast(Profile::CdR));
    let report = run.result.unwrap();
    assert!(run.progress.iter().all(|p| p.queue_chunks <= 4));
    assert!(report.min_kbps.is_some());
    assert_eq!(report.buffer_min_percent, Some(75), "2 MiB buffer, 512 KiB free");
    assert!(report.steps.iter().any(|s| s.what.starts_with("CLOSE SESSION")));
}

#[test]
fn an_iso_file_lands_on_the_disc_byte_for_byte() {
    use crate::image::file::FileImage;
    use std::io::Write;
    // 1000 sectors and a half: the last sector is zero-filled, DVD+R pads to the next chunk.
    let mut content: Vec<u8> = (0..1000 * SECTOR + 1024).map(|i| (i.wrapping_mul(7) ^ (i >> 11)) as u8).collect();
    content[16 * SECTOR] = 1;
    content[16 * SECTOR + 1..16 * SECTOR + 6].copy_from_slice(b"CD001");
    let path = std::env::temp_dir().join(format!("silberling-{}-burn.iso", std::process::id()));
    std::fs::File::create(&path).unwrap().write_all(&content).unwrap();
    let mut image = FileImage::open(&path).unwrap();
    assert!(image.probe().iso9660);

    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdPlusR, 100_000));
    let mut cb = |_: &BurnProgress| {};
    let report = Burner::burn(&mut sim, Profile::DvdPlusR, &mut image, fast(Profile::DvdPlusR), &mut cb, &AtomicBool::new(false)).unwrap();
    std::fs::remove_file(&path).ok();

    assert_eq!(report.layout.image_sectors, 1001);
    let written = report.layout.write_sectors as usize;
    assert!(written >= 1001 && written.is_multiple_of(16), "{written}");
    let disc = &sim.disc()[..written * SECTOR];
    assert_eq!(disc[..content.len()], content[..], "file content on disc");
    assert!(disc[content.len()..].iter().all(|&b| b == 0), "tail of the last sector and padding are zero");
}

#[test]
fn the_ramp_up_is_reported_apart_from_the_steady_rate() {
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let long = burn(&mut sim, Profile::CdR, 3000, fast(Profile::CdR)).result.unwrap();
    assert!(long.ramp_up_ms.is_some());
    assert!(long.steady_kbps.is_some_and(|k| k > 0));
    // Shorter than the ramp-up: there is no "after".
    let mut sim = SimWriter::new(SimConfig::blank(Profile::CdR, 359_844));
    let short = burn(&mut sim, Profile::CdR, 500, fast(Profile::CdR)).result.unwrap();
    assert!(short.ramp_up_ms.is_some());
    assert_eq!(short.steady_kbps, None);
}

/// What a drive would read back from the simulated disc: sectors of a copy of its bytes.
struct ReadBack(Vec<u8>);

impl crate::source::SectorSource for ReadBack {
    fn describe(&self) -> String {
        "Simulator-Disc".into()
    }
    fn sector_count(&mut self) -> u64 {
        (self.0.len() / SECTOR) as u64
    }
    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), crate::source::ReadError> {
        let at = lba as usize * SECTOR;
        let end = at + count as usize * SECTOR;
        if end > self.0.len() {
            return Err(crate::source::ReadError::OutOfRange { lba, count, total: (self.0.len() / SECTOR) as u64 });
        }
        buf.copy_from_slice(&self.0[at..end]);
        Ok(())
    }
}

#[test]
fn a_burned_disc_verifies_against_its_image_and_a_flipped_bit_is_found() {
    use crate::burn::verify::verify;
    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdMinusR, 100_000));
    let mut image = PatternImage::new(2000);
    let mut cb = |_: &BurnProgress| {};
    let report = Burner::burn(&mut sim, Profile::DvdMinusR, &mut image, fast(Profile::DvdMinusR), &mut cb, &AtomicBool::new(false)).unwrap();

    let mut disc = ReadBack(sim.disc().to_vec());
    let v = verify(&mut disc, &mut image, report.start_lba, Duration::ZERO, &mut |_| {}, &AtomicBool::new(false));
    assert!(v.ok(), "{}", v.summary());
    assert_eq!(v.compared, 2000);

    disc.0[(report.start_lba as usize + 1234) * SECTOR + 7] ^= 0x01;
    let v = verify(&mut disc, &mut image, report.start_lba, Duration::ZERO, &mut |_| {}, &AtomicBool::new(false));
    assert_eq!(v.mismatched, 1);
    assert_eq!(v.mismatch_ranges.ranges, [(1234, 1)]);
}

#[test]
fn a_burned_folder_reads_back_as_udf_with_its_files() {
    use crate::image::folder::{FileOpener, FolderImage};
    use crate::udf::build::{TreeEntry, plan};
    use std::io::Write;
    struct Dir(std::path::PathBuf);
    impl FileOpener for Dir {
        fn open(&mut self, entry: usize) -> std::io::Result<std::fs::File> {
            std::fs::File::open(self.0.join(entry.to_string()))
        }
    }
    let dir = std::env::temp_dir().join(format!("silberling-{}-burnfolder", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let files = [("Fotos/Strand.jpg", 300_000usize), ("LIESMICH.txt", 6)];
    let mut entries = Vec::new();
    for (i, (path, size)) in files.iter().enumerate() {
        let d: Vec<u8> = (0..*size).map(|b| (b * 3 + i) as u8).collect();
        std::fs::File::create(dir.join(i.to_string())).unwrap().write_all(&d).unwrap();
        entries.push(TreeEntry { path: path.to_string(), is_dir: false, size: *size as u64, mtime_ms: 0 });
    }
    let layout = plan("ORDNER", &entries, 0).unwrap();
    let mut image = FolderImage::new(layout, Dir(dir.clone()), files.iter().map(|f| f.0.to_string()).collect());

    let mut sim = SimWriter::new(SimConfig::blank(Profile::DvdMinusR, 100_000));
    let mut cb = |_: &BurnProgress| {};
    let report = Burner::burn(&mut sim, Profile::DvdMinusR, &mut image, fast(Profile::DvdMinusR), &mut cb, &AtomicBool::new(false)).unwrap();
    std::fs::remove_dir_all(&dir).ok();

    let written = report.layout.image_sectors as usize;
    let mut disc = crate::source::mem::MemSource::new(sim.disc()[..written * SECTOR].to_vec());
    let vol = crate::udf::UdfVolume::open(&mut disc).unwrap();
    let e = vol.lookup(&mut disc, "Fotos/Strand.jpg").unwrap();
    let fe = vol.file_entry(&mut disc, &e.icb).unwrap();
    assert_eq!(vol.read_data(&mut disc, &fe, 1 << 20).unwrap(), (0..300_000usize).map(|b| (b * 3) as u8).collect::<Vec<_>>());
}

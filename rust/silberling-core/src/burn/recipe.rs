//! What each writable medium needs, in which order. The MMC standard leaves a lot of this open;
//! what is written down here is the *practice* that libburn has accumulated over two decades.
//!
//! Reference: libburn 1.5.9, commit `bfe1401242a50c1a391c0ea99395bde05c13ebbd` (2026-08-29),
//! cloned into `referenz/libburn/` as a submodule. Read as a specification, never copied –
//! the facts below (opcodes, bit layouts, orderings) come from `libburn/write.c`,
//! `libburn/mmc.c`, `libburn/spc.c` and are cross-checked against MMC-6 (INCITS 468).
//!
//! Nothing here talks to a drive. This module is pure data + byte layout so it stays host-testable;
//! `burn/mod.rs` executes the steps.

use serde::Serialize;

/// The media profiles we are willing to write. Everything else (CD, BD, DVD-RAM, DL) is read-only
/// for us – see [`Profile::from_mmc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Profile {
    /// 0x11 – DVD-R, sequential recording, write once.
    DvdMinusR,
    /// 0x14 – DVD-RW sequential recording (needs BLANK before re-use).
    DvdMinusRwSeq,
    /// 0x13 – DVD-RW restricted overwrite (random writes, no close).
    DvdMinusRwRestricted,
    /// 0x1B – DVD+R, write once.
    DvdPlusR,
    /// 0x1A – DVD+RW (needs FORMAT UNIT once, then random writes).
    DvdPlusRw,
}

impl Profile {
    pub fn from_mmc(profile: u16) -> Option<Profile> {
        Some(match profile {
            0x11 => Profile::DvdMinusR,
            0x14 => Profile::DvdMinusRwSeq,
            0x13 => Profile::DvdMinusRwRestricted,
            0x1B => Profile::DvdPlusR,
            0x1A => Profile::DvdPlusRw,
            _ => return None,
        })
    }

    /// German plain text for the UI and the log.
    pub fn text(self) -> &'static str {
        match self {
            Profile::DvdMinusR => "DVD-R",
            Profile::DvdMinusRwSeq => "DVD-RW (sequentiell)",
            Profile::DvdMinusRwRestricted => "DVD-RW (Restricted Overwrite)",
            Profile::DvdPlusR => "DVD+R",
            Profile::DvdPlusRw => "DVD+RW",
        }
    }

    pub fn rewritable(self) -> bool {
        !matches!(self, Profile::DvdMinusR | Profile::DvdPlusR)
    }

    /// Only DVD-R/-RW honour the Test Write bit of mode page 05 – the plus formats have no
    /// simulation mode at all (`mmc_compose_mode_page_5` bails out for them, and there is no other
    /// place where a simulate flag could go). This is why the test plan starts on a minus medium.
    pub fn can_simulate(self) -> bool {
        matches!(self, Profile::DvdMinusR | Profile::DvdMinusRwSeq | Profile::DvdMinusRwRestricted)
    }
}

/// How the track is laid down. We only ever write one track in one session, so of MMC's zoo of
/// write types exactly two survive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum WriteType {
    /// Write Type 2, "Session at once" in SCSI wording, disc-at-once in everyday wording: the
    /// whole track goes down in one uninterrupted run, its size known up front. What we want –
    /// no link blocks, best standalone-player compatibility.
    Dao,
    /// Write Type 0 with fixed packets of 16 sectors. Needed for restricted overwrite, and the
    /// fallback if a drive refuses DAO.
    Packet,
}

/// One step of a burn, in the order it has to happen. `burn/mod.rs` matches on this; keeping it a
/// data type (instead of straight-line code per profile) is what makes the orderings testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Step {
    /// FORMAT UNIT (0x04). `background` = start it and let the drive finish in the background
    /// (`IMMED`), which is what a virgin DVD+RW needs before its first write.
    FormatUnit { background: bool },
    /// MODE SELECT(10) (0x55) with mode page 05. Preceded by MODE SENSE(10) to learn the page
    /// length the drive expects. Not sent for the plus formats.
    SelectWriteParams,
    /// READ TRACK INFORMATION (0x52) for the next writable address. Also the damage check.
    ReadNwa,
    /// RESERVE TRACK (0x53) with the track size rounded up to the chunk size.
    ReserveTrack,
    /// The data itself: WRITE(10) (0x2A) in chunks, starting at the NWA.
    WriteData,
    /// SYNCHRONIZE CACHE (0x35). Always before any close.
    SyncCache,
    /// CLOSE TRACK/SESSION (0x5B). `func` is the Close Function field of byte 2 (bits 2:0),
    /// `track` the track number in bytes 4–5. See [`close_track_session`].
    Close { func: u8, track: u16 },
}

/// The recipe for one medium: what to do, in order.
///
/// Sources, per profile:
/// - DVD-R / DVD-RW sequential: `write.c: burn_disc_setup_dvd_minus_r` (nothing to do up front),
///   `burn_disc_open_track_dvd_minus_r` (write params → NWA → reserve track),
///   `burn_disc_close_track_dvd_minus_r` (**incremental only** – a DAO track gets no CLOSE TRACK),
///   `burn_disc_close_session_dvd_minus_r`.
/// - DVD+R: `burn_disc_open_track_dvd_plus_r` (**no** write params – NWA → reserve track),
///   `burn_disc_close_track_dvd_plus_r` + `burn_disc_finalize_dvd_plus_r`. Each session becomes one
///   logical track, so the track close and the session close belong together.
/// - DVD+RW: `burn_disc_setup_dvd_plus_rw` – FORMAT UNIT if the background format status says so,
///   then plain writes; `burn_disc_close_session_dvd_plus_rw` does not close anything on the disc.
/// - DVD-RW restricted overwrite: `burn_disc_setup_dvd_minus_rw` – "quick grow" format, then plain
///   writes. libburn *composes* a page 5 for this profile but leaves the sending commented out,
///   with a long note about MMC-5 7.5.2 ("this mode page shall not be used") versus growisofs,
///   which sends one anyway. We do the same: [`mode_page_5`] can build it, the recipe does not
///   send it. If a drive turns out to need it, this is the one line to flip.
pub fn recipe(profile: Profile, write_type: WriteType, finalize: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    match profile {
        Profile::DvdMinusR | Profile::DvdMinusRwSeq => {
            steps.push(Step::SelectWriteParams);
            steps.push(Step::ReadNwa);
            if write_type == WriteType::Dao {
                steps.push(Step::ReserveTrack);
            }
            steps.push(Step::WriteData);
            steps.push(Step::SyncCache);
            // Incremental writing closes the track first; DAO goes straight to the session.
            if write_type == WriteType::Packet {
                steps.push(close_track_session(0, 1));
            }
            if finalize {
                steps.push(close_track_session(1, 0));
            }
        }
        Profile::DvdMinusRwRestricted => {
            // Grow the formatted area to where we are going to write, then write freely.
            steps.push(Step::FormatUnit { background: true });
            steps.push(Step::WriteData);
            steps.push(Step::SyncCache);
        }
        Profile::DvdPlusR => {
            // No mode page 5 for the plus formats.
            steps.push(Step::ReadNwa);
            if write_type == WriteType::Dao {
                steps.push(Step::ReserveTrack);
            }
            steps.push(Step::WriteData);
            steps.push(Step::SyncCache);
            steps.push(close_track_session(0, 1));
            if finalize {
                // "Finalize with minimal radius" – shorter than a full finalize and what libburn
                // uses for everything that is not BD-R.
                steps.push(close_track_session(2, 1));
            } else {
                steps.push(close_track_session(1, 0));
            }
        }
        Profile::DvdPlusRw => {
            steps.push(Step::FormatUnit { background: true });
            steps.push(Step::WriteData);
            steps.push(Step::SyncCache);
        }
    }
    steps
}

/// CLOSE TRACK/SESSION byte 2 is `((session & 3) << 1) | (track != 0)`, and bytes 4–5 carry the
/// track number (`mmc.c: mmc_close`). The combinations we use:
///
/// | session | track | byte 2 | meaning |
/// |---|---|---|---|
/// | 0 | 1 | 0b001 | close the track |
/// | 1 | 0 | 0b010 | close the session |
/// | 2 | 1 | 0b101 | finalize the disc with minimal radius (DVD+R) |
/// | 3 | 0 | 0b110 | finalize the disc (BD-R; we never send it) |
pub fn close_track_session(session: u8, track: u16) -> Step {
    Step::Close { func: ((session & 3) << 1) | u8::from(track != 0), track }
}

/// Knobs of mode page 05 that we actually vary.
#[derive(Debug, Clone, Copy)]
pub struct WriteParams {
    /// BUFE – buffer underrun protection. On whenever the drive can do it: without it a stalled
    /// pipeline destroys a write-once medium, with it the drive just relinks.
    pub underrun_proof: bool,
    /// Test Write – the laser stays off. Only meaningful on the minus formats.
    pub simulate: bool,
    /// Leave the disc open for later sessions. We burn one session, so normally false.
    pub multi: bool,
    /// Link size from feature 0x0021, 16 unless the drive says otherwise.
    pub link_size: u8,
}

impl Default for WriteParams {
    fn default() -> Self {
        WriteParams { underrun_proof: true, simulate: false, multi: false, link_size: 16 }
    }
}

/// Builds mode page 05 (Write Parameters) exactly as `mmc.c: mmc_compose_mode_page_5` does.
///
/// `page_len` is the drive's own page length, taken from a preceding MODE SENSE(10) – drives
/// disagree about it (0x32 and 0x36 are both common) and a wrong length gets the page rejected.
/// Returns `None` for the plus formats, which do not use this page at all.
///
/// The returned bytes are the page only; the caller prepends the 8-byte mode parameter header.
pub fn mode_page_5(profile: Profile, write_type: WriteType, p: &WriteParams, page_len: u8) -> Option<Vec<u8>> {
    let mut pd = vec![0u8; 2 + page_len as usize];
    pd[0] = 0x05;
    pd[1] = page_len;
    // Data Block Type 8 = Mode 1, 2048 bytes – the only one that makes sense for DVD.
    pd[4] = 8;
    match profile {
        Profile::DvdMinusRwRestricted => {
            // BUFE on, no LS_V, no simulate, write type 0 (packet).
            pd[2] = 1 << 6;
            // No multi, fixed packet, track mode 5.
            pd[3] = (1 << 5) | 5;
            pd[5] = 0;
        }
        Profile::DvdMinusR | Profile::DvdMinusRwSeq if write_type == WriteType::Dao => {
            // BUFE | Test Write | write type 2 (SAO/DAO).
            pd[2] = (u8::from(p.underrun_proof) << 6) | (u8::from(p.simulate) << 4) | 2;
            // No multi-session, FP = 0, Copy = 0, track mode 5.
            pd[3] = 5;
        }
        Profile::DvdMinusR | Profile::DvdMinusRwSeq => {
            // Incremental: BUFE | LS_V | Test Write | write type 0.
            pd[2] = (u8::from(p.underrun_proof) << 6) | (1 << 5) | (u8::from(p.simulate) << 4);
            // Multi-session, FP = 1 (fixed packet), track mode 5.
            pd[3] = ((3 * u8::from(p.multi)) << 6) | (1 << 5) | 5;
            pd[5] = p.link_size;
            // Packet size: 16 sectors = one ECC block.
            if pd.len() > 13 {
                pd[13] = 16;
            }
        }
        Profile::DvdPlusR | Profile::DvdPlusRw => return None,
    }
    Some(pd)
}

/// One ECC block on a DVD: 16 sectors = 32 KiB. Every write has to be a multiple of this, and a
/// reserved track size gets rounded up to it.
pub const ECC_SECTORS: u32 = 16;
pub const ECC_BYTES: u32 = ECC_SECTORS * 2048;

/// Bytes per WRITE(10). libburn defaults to 32 KiB for DVD (`Libburn_dvd_obS`) but notes in
/// `write.c` that over USB this costs 30 % against growisofs/cdrecord, while 64 KiB is 20 % faster
/// than either – the cause being the interference of source reading with SCSI writing, which is
/// exactly our situation (usbdevfs, read-ahead thread). So: 64 KiB, the same 32 sectors the read
/// path already uses (`drive::read::MAX_TRANSFER_SECTORS`). 128 KiB broke for libburn; don't.
pub const CHUNK_SECTORS: u32 = 32;

/// Rounds a track size up to a whole number of chunks, as `burn_disc_open_track_dvd_minus_r` does
/// before RESERVE TRACK.
pub fn round_up_to_chunk(sectors: u32) -> u32 {
    sectors.div_ceil(CHUNK_SECTORS) * CHUNK_SECTORS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dao_recipe_for_dvd_minus_r_reserves_but_does_not_close_the_track() {
        let steps = recipe(Profile::DvdMinusR, WriteType::Dao, true);
        assert_eq!(
            steps,
            vec![
                Step::SelectWriteParams,
                Step::ReadNwa,
                Step::ReserveTrack,
                Step::WriteData,
                Step::SyncCache,
                Step::Close { func: 0b010, track: 0 },
            ]
        );
    }

    #[test]
    fn incremental_recipe_closes_the_track_first() {
        let steps = recipe(Profile::DvdMinusR, WriteType::Packet, true);
        assert_eq!(steps[2], Step::WriteData, "incremental does not reserve a track");
        assert_eq!(steps[4], Step::Close { func: 0b001, track: 1 });
        assert_eq!(steps[5], Step::Close { func: 0b010, track: 0 });
    }

    #[test]
    fn plus_r_sends_no_write_params_and_finalizes_with_minimal_radius() {
        let steps = recipe(Profile::DvdPlusR, WriteType::Dao, true);
        assert!(!steps.contains(&Step::SelectWriteParams));
        assert_eq!(steps.last(), Some(&Step::Close { func: 0b101, track: 1 }));
    }

    #[test]
    fn plus_rw_formats_once_and_never_closes() {
        let steps = recipe(Profile::DvdPlusRw, WriteType::Packet, true);
        assert_eq!(steps, vec![Step::FormatUnit { background: true }, Step::WriteData, Step::SyncCache]);
    }

    // The byte values below are what libburn's mmc_compose_mode_page_5 produces for the same
    // inputs. If a future libburn changes them, this test is where we find out.
    #[test]
    fn mode_page_5_dao_matches_libburn() {
        let p = WriteParams { underrun_proof: true, simulate: false, ..Default::default() };
        let pd = mode_page_5(Profile::DvdMinusR, WriteType::Dao, &p, 0x32).unwrap();
        assert_eq!(pd[0], 0x05);
        assert_eq!(pd[1], 0x32);
        assert_eq!(pd[2], 0x42, "BUFE | write type 2");
        assert_eq!(pd[3], 0x05, "no multi, FP=0, track mode 5");
        assert_eq!(pd[4], 8, "Mode 1, 2048 bytes");
        assert_eq!(pd.len(), 2 + 0x32);
    }

    #[test]
    fn mode_page_5_simulation_sets_the_test_write_bit() {
        let p = WriteParams { simulate: true, ..Default::default() };
        let pd = mode_page_5(Profile::DvdMinusR, WriteType::Dao, &p, 0x32).unwrap();
        assert_eq!(pd[2], 0x52, "BUFE | Test Write | write type 2");
    }

    #[test]
    fn mode_page_5_incremental_carries_link_and_packet_size() {
        let p = WriteParams { link_size: 16, ..Default::default() };
        let pd = mode_page_5(Profile::DvdMinusRwSeq, WriteType::Packet, &p, 0x32).unwrap();
        assert_eq!(pd[2], 0x60, "BUFE | LS_V, write type 0");
        assert_eq!(pd[3], 0x25, "FP=1, track mode 5");
        assert_eq!(pd[5], 16);
        assert_eq!(pd[13], 16);
    }

    #[test]
    fn mode_page_5_restricted_overwrite_is_fixed() {
        let p = WriteParams::default();
        let pd = mode_page_5(Profile::DvdMinusRwRestricted, WriteType::Packet, &p, 0x32).unwrap();
        assert_eq!(pd[2], 0x40);
        assert_eq!(pd[3], 0x25);
        assert_eq!(pd[5], 0);
    }

    #[test]
    fn plus_formats_have_no_mode_page_5() {
        let p = WriteParams::default();
        assert!(mode_page_5(Profile::DvdPlusR, WriteType::Dao, &p, 0x32).is_none());
        assert!(mode_page_5(Profile::DvdPlusRw, WriteType::Packet, &p, 0x32).is_none());
    }

    #[test]
    fn only_minus_media_can_simulate() {
        assert!(Profile::DvdMinusR.can_simulate());
        assert!(!Profile::DvdPlusR.can_simulate());
        assert!(!Profile::DvdPlusRw.can_simulate());
    }

    #[test]
    fn track_size_rounds_up_to_whole_chunks() {
        assert_eq!(round_up_to_chunk(1), 32);
        assert_eq!(round_up_to_chunk(32), 32);
        assert_eq!(round_up_to_chunk(33), 64);
        // A chunk is a whole number of ECC blocks, which is what the drive really cares about.
        assert_eq!(CHUNK_SECTORS % ECC_SECTORS, 0);
    }

    #[test]
    fn writable_profiles_are_recognised_and_others_refused() {
        assert_eq!(Profile::from_mmc(0x11), Some(Profile::DvdMinusR));
        assert_eq!(Profile::from_mmc(0x1A), Some(Profile::DvdPlusRw));
        assert_eq!(Profile::from_mmc(0x10), None, "DVD-ROM is not writable");
        assert_eq!(Profile::from_mmc(0x41), None, "BD-R is out of scope");
    }
}

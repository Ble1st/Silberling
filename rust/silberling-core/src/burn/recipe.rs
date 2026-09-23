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

/// The media profiles we are willing to write. Everything else (BD, DVD-RAM, dual layer) is
/// read-only for us – see [`Profile::from_mmc`].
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
    /// 0x09 – CD-R, write once. Useless for DVD-Video, but it is a data disc like any other.
    CdR,
    /// 0x0A – CD-RW (needs BLANK before re-use).
    CdRw,
}

impl Profile {
    pub fn from_mmc(profile: u16) -> Option<Profile> {
        Some(match profile {
            0x11 => Profile::DvdMinusR,
            0x14 => Profile::DvdMinusRwSeq,
            0x13 => Profile::DvdMinusRwRestricted,
            0x1B => Profile::DvdPlusR,
            0x1A => Profile::DvdPlusRw,
            0x09 => Profile::CdR,
            0x0A => Profile::CdRw,
            _ => return None,
        })
    }

    /// The MMC profile number, the inverse of [`Profile::from_mmc`].
    pub fn code(self) -> u16 {
        match self {
            Profile::DvdMinusR => 0x11,
            Profile::DvdMinusRwSeq => 0x14,
            Profile::DvdMinusRwRestricted => 0x13,
            Profile::DvdPlusR => 0x1B,
            Profile::DvdPlusRw => 0x1A,
            Profile::CdR => 0x09,
            Profile::CdRw => 0x0A,
        }
    }

    /// The write type a burn uses unless told otherwise: DAO where it exists, TAO on CD, packets
    /// on the randomly writable media.
    pub fn default_write_type(self) -> WriteType {
        match self {
            Profile::DvdMinusR | Profile::DvdMinusRwSeq | Profile::DvdPlusR => WriteType::Dao,
            Profile::DvdMinusRwRestricted | Profile::DvdPlusRw => WriteType::Packet,
            Profile::CdR | Profile::CdRw => WriteType::Tao,
        }
    }

    /// German plain text for the UI and the log.
    pub fn text(self) -> &'static str {
        match self {
            Profile::DvdMinusR => "DVD-R",
            Profile::DvdMinusRwSeq => "DVD-RW (sequentiell)",
            Profile::DvdMinusRwRestricted => "DVD-RW (Restricted Overwrite)",
            Profile::DvdPlusR => "DVD+R",
            Profile::DvdPlusRw => "DVD+RW",
            Profile::CdR => "CD-R",
            Profile::CdRw => "CD-RW",
        }
    }

    /// A CD counts its speeds in 176.4 kB/s (raw frames) and knows nothing of ECC blocks or DAO reservations.
    pub fn is_cd(self) -> bool {
        matches!(self, Profile::CdR | Profile::CdRw)
    }

    pub fn rewritable(self) -> bool {
        !matches!(self, Profile::DvdMinusR | Profile::DvdPlusR | Profile::CdR)
    }

    /// Only DVD-R/-RW honour the Test Write bit of mode page 05 – the plus formats have no
    /// simulation mode at all (`mmc_compose_mode_page_5` bails out for them, and there is no other
    /// place where a simulate flag could go). This is why the test plan starts on a minus medium.
    pub fn can_simulate(self) -> bool {
        !matches!(self, Profile::DvdPlusR | Profile::DvdPlusRw)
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
    /// Write Type 1, "Track at once" – the CD way. One data track, then close.
    Tao,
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
    /// RESERVE TRACK (0x53) with the track size from [`track_layout`] – exact on DVD-R/-RW DAO,
    /// rounded up to whole chunks on DVD+R.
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
/// - DVD+RW: `burn_disc_setup_dvd_plus_rw` – FORMAT UNIT if the background format status says so
///   ([`plus_rw_format`]), then plain writes. If a format was started, the session gets closed
///   afterwards to end the background format "in a DVD-ROM compatible way"
///   (`burn_disc_close_session_dvd_plus_rw`); otherwise nothing is closed. That close depends on
///   what happened at run time, so it is not in the list – the burner appends it.
/// - DVD-RW restricted overwrite: `burn_disc_setup_dvd_minus_rw` – "quick grow" format, then plain
///   writes. libburn *composes* a page 5 for this profile but leaves the sending commented out,
///   with a long note about MMC-5 7.5.2 ("this mode page shall not be used") versus growisofs,
///   which sends one anyway. We do the same: [`mode_page_5`] can build it, the recipe does not
///   send it. If a drive turns out to need it, this is the one line to flip. Whether the quick grow
///   is needed at all is decided at run time from READ FORMAT CAPACITIES ([`minus_rw_quick_grow`]).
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
        Profile::CdR | Profile::CdRw => {
            // Track at once: one data track, closed, then the session. No reservation – the CD
            // world never needed the track length up front.
            steps.push(Step::SelectWriteParams);
            steps.push(Step::ReadNwa);
            steps.push(Step::WriteData);
            steps.push(Step::SyncCache);
            // libburn closes the *incomplete* track by number 0xFF here (`write.c:
            // burn_write_close_track`), with a comment that this is what finally produced
            // readable tracks where MMC-3's reading of it did not.
            steps.push(close_track_session(0, 0xFF));
            if finalize {
                steps.push(close_track_session(1, 0));
            }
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
        Profile::CdR | Profile::CdRw => {
            // BUFE | Test Write | write type 1 (TAO). Confirmed against a GP57ES40, which had
            // exactly this page loaded for a blank CD-R: 0x41 0xC4 0x08.
            pd[2] = (u8::from(p.underrun_proof) << 6) | (u8::from(p.simulate) << 4) | 1;
            // Multi-session, track mode 4 = data track. The drive's own default had the
            // multi-session bits set, so a later session stays possible.
            pd[3] = ((3 * u8::from(p.multi)) << 6) | 0x04;
            // Audio pause length, 150 blocks – the drive keeps this even on a data disc.
            if pd.len() > 15 {
                pd[15] = 150;
            }
        }
    }
    Some(pd)
}

/// One ECC block on a DVD: 16 sectors = 32 KiB. Every write has to be a multiple of this, and a
/// reserved track size gets rounded up to it. A CD has no such block – there the chunk size is
/// only about throughput.
pub const ECC_SECTORS: u32 = 16;
pub const ECC_BYTES: u32 = ECC_SECTORS * 2048;

/// Bytes per WRITE(10). libburn defaults to 32 KiB for DVD (`Libburn_dvd_obS`) but notes in
/// `write.c` that over USB this costs 30 % against growisofs/cdrecord, while 64 KiB is 20 % faster
/// than either – the cause being the interference of source reading with SCSI writing, which is
/// exactly our situation (usbdevfs, read-ahead thread). So: 64 KiB, the same 32 sectors the read
/// path already uses (`drive::read::MAX_TRANSFER_SECTORS`). 128 KiB broke for libburn; don't.
pub const CHUNK_SECTORS: u32 = 32;

/// Rounds a track size up to a whole number of chunks – for the media that get their last chunk
/// padded, see [`pads_last_chunk`].
pub fn round_up_to_chunk(sectors: u32) -> u32 {
    sectors.div_ceil(CHUNK_SECTORS) * CHUNK_SECTORS
}

/// A CD track has to be at least 4 seconds long, 300 sectors; libburn pads shorter ones with
/// zeros (`write.c: burn_write_track_minsize`).
pub const MIN_CD_TRACK_SECTORS: u32 = 300;

/// Whether the last chunk of the track gets filled up with zeros to a whole chunk – libburn's
/// `obs_pad`, set per profile in `write.c: burn_dvd_write_sync`:
///
/// - DVD-R/-RW sequential **DAO: no**. The reservation is the exact track size, and the last WRITE
///   is simply shorter. (An earlier draft of this concept rounded here; libburn does not.)
/// - DVD-R/-RW sequential incremental: yes.
/// - DVD-RW restricted overwrite: yes – "Rigid Restricted Overwrite demands this".
/// - DVD+R: yes, the drive would pad silently anyway.
/// - DVD+RW: no, it is randomly writable and does its own read-modify-write.
/// - CD: no, a CD has no ECC block (it has the minimum track length instead).
pub fn pads_last_chunk(profile: Profile, write_type: WriteType) -> bool {
    match profile {
        Profile::DvdMinusR | Profile::DvdMinusRwSeq => write_type != WriteType::Dao,
        Profile::DvdMinusRwRestricted | Profile::DvdPlusR => true,
        Profile::DvdPlusRw | Profile::CdR | Profile::CdRw => false,
    }
}

/// How many sectors actually go onto the disc for an image, and what gets reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TrackLayout {
    /// Sectors coming from the image.
    pub image_sectors: u32,
    /// Sectors written, zero padding included.
    pub write_sectors: u32,
    /// RESERVE TRACK size, if this recipe reserves at all.
    pub reserve: Option<u32>,
}

impl TrackLayout {
    pub fn padding(&self) -> u32 {
        self.write_sectors - self.image_sectors
    }
}

pub fn track_layout(profile: Profile, write_type: WriteType, image_sectors: u32) -> TrackLayout {
    let mut write_sectors = image_sectors;
    if profile.is_cd() {
        write_sectors = write_sectors.max(MIN_CD_TRACK_SECTORS);
    }
    if pads_last_chunk(profile, write_type) {
        write_sectors = round_up_to_chunk(write_sectors);
    }
    let reserves = recipe(profile, write_type, false).contains(&Step::ReserveTrack);
    TrackLayout { image_sectors, write_sectors, reserve: reserves.then_some(write_sectors) }
}

/// Which track to ask READ TRACK INFORMATION about. Overwritable media have exactly one track;
/// sequential media want the last one of the last session; DVD+R accepts the "invisible track"
/// 0xFF. Wrong number here means the drive answers about the wrong part of the disc.
pub fn nwa_track(profile: Profile, last_track: u16) -> u32 {
    match profile {
        Profile::DvdMinusRwRestricted | Profile::DvdPlusRw => 1,
        Profile::DvdMinusR | Profile::DvdMinusRwSeq => last_track.max(1) as u32,
        // CD and DVD+R both answer about the "invisible" next track under 0xFF.
        Profile::DvdPlusR | Profile::CdR | Profile::CdRw => 0xFF,
    }
}

/// One FORMAT UNIT parameter list, fully decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FormatRequest {
    pub format_type: u8,
    pub blocks: u32,
    pub type_param: [u8; 3],
    /// A refusal is logged and ignored (libburn's `tolerate_failure`).
    pub tolerate_failure: bool,
}

/// What to do about formatting before the first write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FormatPlan {
    pub request: Option<FormatRequest>,
    /// Close the session after writing – set when the format ran (or the medium is in an
    /// intermediate state). libburn's `needs_close_session`.
    pub close_session_after: bool,
    /// German, for the log.
    pub why: &'static str,
}

/// DVD+RW before writing, after `burn_disc_setup_dvd_plus_rw` + `mmc_format_unit`: format when
/// the background format status (DISC INFORMATION byte 7) is 0 (never formatted) or 1 (started,
/// interrupted – then with the Restart bit). 2 (running) and 3 (complete) need nothing.
/// Format type 0x26, "maximum capacity" = all ones.
pub fn plus_rw_format(bg_format_status: u8) -> FormatPlan {
    let restart = match bg_format_status {
        0 => false,
        1 => true,
        2 => return FormatPlan { request: None, close_session_after: false, why: "DVD+RW: Hintergrundformatierung läuft bereits" },
        _ => return FormatPlan { request: None, close_session_after: false, why: "DVD+RW: bereits formatiert" },
    };
    FormatPlan {
        request: Some(FormatRequest { format_type: 0x26, blocks: u32::MAX, type_param: [0, 0, u8::from(restart)], tolerate_failure: false }),
        close_session_after: true,
        why: if restart { "DVD+RW: unterbrochene Hintergrundformatierung wird fortgesetzt" } else { "DVD+RW: noch nie formatiert, Hintergrundformatierung wird gestartet" },
    }
}

/// DVD-RW restricted overwrite before writing from LBA 0, after `mmc_format_unit` with profile
/// 0x13 and size 0: a quick grow (format type 0x13, 16 in the last type byte) unless READ FORMAT
/// CAPACITIES says there is nothing to grow.
///
/// `current_descriptor_type` is the type of the current/maximum capacity descriptor (2 =
/// formatted, 3 = intermediate), `quick_grow_blocks` the size of an offered format 0x13, if any.
pub fn minus_rw_quick_grow(current_descriptor_type: Option<u8>, quick_grow_blocks: Option<u32>) -> FormatPlan {
    let grow = |tolerate_failure| Some(FormatRequest { format_type: 0x13, blocks: 0, type_param: [0, 0, 16], tolerate_failure });
    match (quick_grow_blocks, current_descriptor_type) {
        (Some(0), _) => FormatPlan { request: None, close_session_after: false, why: "DVD-RW Restricted Overwrite: nichts mehr zu vergrößern" },
        (Some(_), _) => FormatPlan { request: grow(false), close_session_after: true, why: "DVD-RW Restricted Overwrite: Quick Grow angeboten, wird ausgeführt" },
        (None, Some(2)) => FormatPlan { request: None, close_session_after: false, why: "DVD-RW Restricted Overwrite: bereits formatiert" },
        (None, Some(3)) => FormatPlan { request: None, close_session_after: true, why: "DVD-RW Restricted Overwrite: Zwischenzustand, Session wird am Ende geschlossen" },
        _ => FormatPlan { request: grow(true), close_session_after: true, why: "DVD-RW Restricted Overwrite: Zustand unklar, Quick Grow wird versucht (Ablehnung wird toleriert)" },
    }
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
    fn plus_rw_recipe_formats_and_leaves_the_conditional_close_to_the_burner() {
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
    fn cd_recipe_is_track_at_once() {
        let steps = recipe(Profile::CdR, WriteType::Tao, true);
        assert_eq!(
            steps,
            vec![
                Step::SelectWriteParams,
                Step::ReadNwa,
                Step::WriteData,
                Step::SyncCache,
                // The incomplete track is closed by number 0xFF, as libburn does.
                Step::Close { func: 0b001, track: 0xFF },
                Step::Close { func: 0b010, track: 0 },
            ]
        );
        assert!(!steps.contains(&Step::ReserveTrack), "a CD track needs no reservation");
    }

    /// The page a real GP57ES40 had loaded for a blank CD-R was `05 32 41 C4 08` with 150 in the
    /// audio-pause byte. Our builder has to produce exactly that.
    #[test]
    fn mode_page_5_for_cd_matches_the_drives_own() {
        let p = WriteParams { underrun_proof: true, simulate: false, multi: true, ..Default::default() };
        let pd = mode_page_5(Profile::CdR, WriteType::Tao, &p, 0x32).unwrap();
        assert_eq!(pd[0], 0x05);
        assert_eq!(pd[1], 0x32);
        assert_eq!(pd[2], 0x41, "BUFE | write type 1 (TAO)");
        assert_eq!(pd[3], 0xC4, "multi-session | track mode 4 (data)");
        assert_eq!(pd[4], 0x08, "Mode 1, 2048 bytes");
        assert_eq!(pd[15], 150, "audio pause length, kept even on a data disc");
        // Simulating a CD sets the same Test Write bit as on a DVD.
        let sim = WriteParams { simulate: true, multi: true, ..Default::default() };
        assert_eq!(mode_page_5(Profile::CdR, WriteType::Tao, &sim, 0x32).unwrap()[2], 0x51);
    }

    #[test]
    fn profile_codes_round_trip() {
        for code in [0x11, 0x14, 0x13, 0x1B, 0x1A, 0x09, 0x0A] {
            assert_eq!(Profile::from_mmc(code).unwrap().code(), code);
        }
    }

    #[test]
    fn cd_profiles_are_recognised() {
        assert_eq!(Profile::from_mmc(0x09), Some(Profile::CdR));
        assert_eq!(Profile::from_mmc(0x0A), Some(Profile::CdRw));
        assert_eq!(Profile::from_mmc(0x08), None, "a pressed CD is not writable");
        assert!(Profile::CdR.is_cd() && !Profile::CdR.rewritable());
        assert!(Profile::CdRw.rewritable());
        assert!(!Profile::DvdMinusR.is_cd());
    }

    #[test]
    fn only_minus_media_can_simulate() {
        assert!(Profile::DvdMinusR.can_simulate());
        assert!(Profile::CdR.can_simulate(), "the drive reported TestWrite for the CD-R");
        assert!(!Profile::DvdPlusR.can_simulate(), "the plus formats have no simulation mode");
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
    fn dvd_minus_r_dao_reserves_exactly_and_pads_nothing() {
        // libburn: obs_pad = 0 for sequential DAO. An odd size stays odd.
        let l = track_layout(Profile::DvdMinusR, WriteType::Dao, 1000);
        assert_eq!(l, TrackLayout { image_sectors: 1000, write_sectors: 1000, reserve: Some(1000) });
        assert_eq!(l.padding(), 0);
    }

    #[test]
    fn dvd_plus_r_reserves_and_pads_to_whole_chunks() {
        let l = track_layout(Profile::DvdPlusR, WriteType::Dao, 1000);
        assert_eq!(l.write_sectors, 1024);
        assert_eq!(l.reserve, Some(1024));
        assert_eq!(l.padding(), 24);
    }

    #[test]
    fn incremental_and_restricted_overwrite_pad_without_reserving() {
        let inc = track_layout(Profile::DvdMinusRwSeq, WriteType::Packet, 33);
        assert_eq!((inc.write_sectors, inc.reserve), (64, None));
        let ro = track_layout(Profile::DvdMinusRwRestricted, WriteType::Packet, 33);
        assert_eq!((ro.write_sectors, ro.reserve), (64, None));
        let prw = track_layout(Profile::DvdPlusRw, WriteType::Packet, 33);
        assert_eq!((prw.write_sectors, prw.reserve), (33, None), "DVD+RW is not padded");
    }

    #[test]
    fn a_cd_track_is_at_least_300_sectors_but_otherwise_unpadded() {
        assert_eq!(track_layout(Profile::CdR, WriteType::Tao, 10).write_sectors, 300);
        assert_eq!(track_layout(Profile::CdR, WriteType::Tao, 1001).write_sectors, 1001);
        assert_eq!(track_layout(Profile::CdRw, WriteType::Tao, 1001).reserve, None);
    }

    #[test]
    fn plus_rw_formats_only_when_never_or_partly_formatted() {
        let fresh = plus_rw_format(0);
        let req = fresh.request.unwrap();
        assert_eq!((req.format_type, req.blocks, req.type_param), (0x26, u32::MAX, [0, 0, 0]));
        assert!(fresh.close_session_after);
        assert_eq!(plus_rw_format(1).request.unwrap().type_param, [0, 0, 1], "restart bit");
        assert_eq!(plus_rw_format(2).request, None);
        assert_eq!(plus_rw_format(3), FormatPlan { request: None, close_session_after: false, why: "DVD+RW: bereits formatiert" });
    }

    #[test]
    fn restricted_overwrite_quick_grow_follows_the_format_capacities() {
        assert_eq!(minus_rw_quick_grow(Some(2), None).request, None);
        let intermediate = minus_rw_quick_grow(Some(3), None);
        assert!(intermediate.request.is_none() && intermediate.close_session_after);
        let offered = minus_rw_quick_grow(Some(2), Some(5000)).request.unwrap();
        assert_eq!((offered.format_type, offered.type_param, offered.tolerate_failure), (0x13, [0, 0, 16], false));
        assert!(minus_rw_quick_grow(Some(1), None).request.unwrap().tolerate_failure);
        assert_eq!(minus_rw_quick_grow(None, Some(0)).request, None);
    }

    #[test]
    fn nwa_track_per_profile() {
        assert_eq!(nwa_track(Profile::CdR, 1), 0xFF);
        assert_eq!(nwa_track(Profile::DvdMinusR, 0), 1);
        assert_eq!(nwa_track(Profile::DvdMinusR, 3), 3);
        assert_eq!(nwa_track(Profile::DvdPlusRw, 9), 1);
    }

    #[test]
    fn writable_profiles_are_recognised_and_others_refused() {
        assert_eq!(Profile::from_mmc(0x11), Some(Profile::DvdMinusR));
        assert_eq!(Profile::from_mmc(0x1A), Some(Profile::DvdPlusRw));
        assert_eq!(Profile::from_mmc(0x10), None, "DVD-ROM is not writable");
        assert_eq!(Profile::from_mmc(0x41), None, "BD-R is out of scope");
    }
}

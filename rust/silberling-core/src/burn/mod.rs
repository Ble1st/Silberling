//! Burning. Phase 7 of `PLAN.md`, concept in `KONZEPT-BRENNEN.md`.
//!
//! Scope, deliberately: we burn what the user brings in (an ISO file, a folder). There is no path
//! from a disc in the drive to a blank – see `KONZEPT-BRENNEN.md` §1. That is why the image side
//! will get its own trait instead of reusing [`crate::source::SectorSource`].
//!
//! Long-running commands are sent with their IMMED bit so the drive answers at once and does the
//! work in the background. We then poll TEST UNIT READY until it stops reporting "not ready,
//! operation in progress" – which also gives us a progress percentage from the sense data.
//!
//! Without IMMED the command simply blocks, and a USB bulk transfer that blocks for forty minutes
//! is indistinguishable from a dead drive – exactly the failure mode Phase 6 was built to avoid.
//!
//! **There is no single IMMED constant**, which is the trap: the bit sits at a different place in
//! every command (bit 1 in SYNCHRONIZE CACHE, bit 0 in CLOSE TRACK/SESSION, bit 4 in BLANK, and in
//! the *parameter list* rather than the CDB for FORMAT UNIT). Each builder in
//! [`crate::scsi::cdb`] therefore takes `immed` as an argument and places it itself.
//!
//! Status: steps 7.0 (profile recipes in [`recipe`]) and 7.1 (CDBs and parsers in
//! [`crate::scsi`]) are done. Nothing executes yet – no code here talks to a drive.

pub mod recipe;

use std::time::Duration;

/// Timeouts, taken from libburn's `spc.h` (same commit as [`recipe`]). They look absurd next to the
/// read path's 20 s, and they are not: a drive that is finalizing a DVD+R answers nothing for
/// minutes, and a full format of a DVD+RW is measured in hours.
pub mod timeout {
    use super::Duration;

    /// Anything that answers immediately (MODE SELECT, READ TRACK INFORMATION, …).
    pub const DEFAULT: Duration = Duration::from_secs(30);
    /// WRITE(10)/(12). A single 64 KiB chunk, but the drive may be busy relinking.
    pub const WRITE: Duration = Duration::from_secs(200);
    /// RESERVE TRACK.
    pub const RESERVE: Duration = Duration::from_secs(200);
    /// SYNCHRONIZE CACHE, CLOSE TRACK/SESSION, BLANK, FORMAT UNIT – **with** the IMMED bit, which
    /// is how we always send them (see [`super::IMMED`]).
    pub const IMMEDIATE_COMMAND: Duration = Duration::from_secs(200);
    /// SEND OPC INFORMATION.
    pub const OPC: Duration = Duration::from_secs(200);
    /// How long we keep polling after an IMMED command before giving up: libburn waits an hour for
    /// a close and five for a format. We cap the close at one hour too, and a foreground format is
    /// never started without the user having asked for it.
    pub const AFTER_CLOSE: Duration = Duration::from_secs(3600);
    pub const AFTER_FORMAT: Duration = Duration::from_secs(5 * 3600);
}

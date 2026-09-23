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
//! Layers, top to bottom:
//! - [`Burner`] runs a [`recipe`] against a [`BurnDevice`], streaming an
//!   [`crate::image::ImageSource`] through a read-ahead thread, and writes the "Brennbilanz".
//! - [`BurnDevice`] is the handful of MMC commands a burn needs. [`crate::drive::Drive`]
//!   implements it for real (`drive/write.rs`), [`sim::SimWriter`] plays a drive with a blank for
//!   host tests – same pattern as `css::CssDevice` / `css::sim::SimDrive`.
//!
//! Status: 7.0 (recipes), 7.1 (CDBs and parsers), 7.2 (`drive::medium`) and 7.3 (this engine,
//! host-tested against the simulator) are done; 7.4 wires a simulated test burn into the app,
//! 7.5 burns ISO files ([`crate::image::file::FileImage`]). [`plan`] checks either request
//! against a fresh media report.

mod burner;
pub mod error;
pub mod plan;
pub mod recipe;
pub mod sim;
pub mod verify;

pub use burner::{BurnFailure, BurnOptions, BurnPhase, BurnProgress, BurnReport, Burner};
pub use error::WriteError;

use std::time::Duration;

use crate::drive::CmdError;

/// The MMC commands a burn is made of. Everything that returns drive data returns it **raw**, so
/// the burner parses (and logs as hex) the same bytes regardless of who produced them.
///
/// Long-running commands – [`sync_cache`](BurnDevice::sync_cache),
/// [`close`](BurnDevice::close), [`format_unit`](BurnDevice::format_unit) – are sent with their
/// IMMED bit and return at once; the burner then polls [`test_unit_ready`](BurnDevice::test_unit_ready).
pub trait BurnDevice {
    /// Name for the log.
    fn burn_label(&self) -> String;
    /// READ DISC INFORMATION (32 bytes).
    fn disc_info(&mut self) -> Result<Vec<u8>, CmdError>;
    /// READ FORMAT CAPACITIES.
    fn format_capacities(&mut self) -> Result<Vec<u8>, CmdError>;
    /// MODE SENSE(10) for page 05, mode parameter header included.
    fn read_write_params(&mut self) -> Result<Vec<u8>, CmdError>;
    /// MODE SELECT(10) with a complete parameter list (8-byte header + page).
    fn select_write_params(&mut self, list: &[u8]) -> Result<(), CmdError>;
    /// READ TRACK INFORMATION by track number.
    fn track_info(&mut self, track: u32) -> Result<Vec<u8>, CmdError>;
    fn reserve_track(&mut self, blocks: u32) -> Result<(), CmdError>;
    /// One WRITE(10): `data.len() / 2048` sectors to `lba`.
    fn write(&mut self, lba: u32, data: &[u8]) -> Result<(), CmdError>;
    /// SYNCHRONIZE CACHE with IMMED.
    fn sync_cache(&mut self) -> Result<(), CmdError>;
    /// CLOSE TRACK/SESSION with IMMED.
    fn close(&mut self, func: u8, track: u16) -> Result<(), CmdError>;
    /// FORMAT UNIT with the given 12-byte parameter list (IMMED is in there).
    fn format_unit(&mut self, params: &[u8; 12], disable_certification: bool) -> Result<(), CmdError>;
    /// One TEST UNIT READY, quiet – the burner logs the polling itself.
    fn test_unit_ready(&mut self) -> Result<(), CmdError>;
    /// READ BUFFER CAPACITY.
    fn buffer_capacity(&mut self) -> Result<Vec<u8>, CmdError>;
    /// Write speed in kB/s (`None` = maximum), after libburn's `mmc_set_speed`: SET STREAMING on
    /// DVD, SET CD SPEED on CD (and as the DVD fallback). `end_lba` is the end of the range the
    /// speed applies to, from the drive's own write speed descriptor.
    fn set_write_speed(&mut self, kbps: Option<u32>, end_lba: u32, cd: bool) -> Result<(), CmdError>;
    /// The device has left the bus; nothing will work again.
    fn gone(&self) -> bool;
}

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
    /// is how we always send them.
    pub const IMMEDIATE_COMMAND: Duration = Duration::from_secs(200);
    /// SEND OPC INFORMATION.
    pub const OPC: Duration = Duration::from_secs(200);
    /// How long we keep polling after an IMMED command before giving up: libburn waits an hour for
    /// a close and five for a format. We cap the close at one hour too, and a foreground format is
    /// never started without the user having asked for it.
    pub const AFTER_CLOSE: Duration = Duration::from_secs(3600);
    pub const AFTER_FORMAT: Duration = Duration::from_secs(5 * 3600);
    /// Polling after SYNCHRONIZE CACHE: libburn waits an hour here as well (`mmc.c:
    /// mmc_sync_cache`) – on a DAO track the drive may do all of its lead-out work at this point.
    pub const AFTER_SYNC: Duration = Duration::from_secs(3600);
}

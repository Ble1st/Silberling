//! SCSI/MMC command set: CDB builders ([cdb]), sense decoding ([sense]) and response parsers
//! ([mmc]). Pure data code, no I/O – everything here is host-testable.

pub mod cdb;
pub mod mmc;
pub mod sense;

//! CDB builders (SPC/MMC). Ported from Connectias `usb/ScsiCommands.kt` and extended with the
//! MMC status commands. Every builder returns the exact bytes that go into the CBW; allocation
//! lengths must equal the data-phase length the caller passes to the BOT layer.

pub const TEST_UNIT_READY: u8 = 0x00;
pub const REQUEST_SENSE: u8 = 0x03;
pub const INQUIRY: u8 = 0x12;
pub const START_STOP_UNIT: u8 = 0x1B;
pub const PREVENT_ALLOW_MEDIUM_REMOVAL: u8 = 0x1E;
pub const READ_CAPACITY_10: u8 = 0x25;
pub const READ_TOC: u8 = 0x43;
pub const GET_CONFIGURATION: u8 = 0x46;
pub const GET_EVENT_STATUS_NOTIFICATION: u8 = 0x4A;
pub const READ_DISC_INFORMATION: u8 = 0x51;
pub const MODE_SENSE_10: u8 = 0x5A;
pub const SEND_KEY: u8 = 0xA3;
pub const REPORT_KEY: u8 = 0xA4;
pub const READ_DVD_STRUCTURE: u8 = 0xAD;
pub const MECHANISM_STATUS: u8 = 0xBD;
pub const SET_STREAMING: u8 = 0xB6;
pub const SET_CD_SPEED: u8 = 0xBB;

/// DVD 1x in kB/s (1000 bytes) as MMC counts drive speeds.
pub const DVD_1X_KBPS: u32 = 1385;

pub fn test_unit_ready() -> [u8; 6] {
    [TEST_UNIT_READY, 0, 0, 0, 0, 0]
}

pub fn request_sense(alloc: u8) -> [u8; 6] {
    [REQUEST_SENSE, 0, 0, 0, alloc, 0]
}

pub fn inquiry(alloc: u8) -> [u8; 6] {
    [INQUIRY, 0, 0, 0, alloc, 0]
}

/// START STOP UNIT: `load_eject` + `!start` = open tray/eject, `load_eject` + `start` = load.
/// `immediate` lets the drive report status before the mechanism has finished.
pub fn start_stop_unit(load_eject: bool, start: bool, immediate: bool) -> [u8; 6] {
    [START_STOP_UNIT, immediate as u8, 0, 0, ((load_eject as u8) << 1) | start as u8, 0]
}

pub fn prevent_allow_medium_removal(prevent: bool) -> [u8; 6] {
    [PREVENT_ALLOW_MEDIUM_REMOVAL, 0, 0, 0, prevent as u8, 0]
}

/// READ(10): `count` 2048-byte blocks from `lba`.
pub fn read_10(lba: u32, count: u16) -> [u8; 10] {
    let [l0, l1, l2, l3] = lba.to_be_bytes();
    let [c0, c1] = count.to_be_bytes();
    [0x28, 0, l0, l1, l2, l3, 0, c0, c1, 0]
}

/// READ(12): like READ(10) with a 32-bit count (fallback for bridges that reject READ(10)).
pub fn read_12(lba: u32, count: u32) -> [u8; 12] {
    let [l0, l1, l2, l3] = lba.to_be_bytes();
    let [c0, c1, c2, c3] = count.to_be_bytes();
    [0xA8, 0, l0, l1, l2, l3, c0, c1, c2, c3, 0, 0]
}

pub fn read_capacity_10() -> [u8; 10] {
    [READ_CAPACITY_10, 0, 0, 0, 0, 0, 0, 0, 0, 0]
}

/// GET CONFIGURATION. `rt`: 0 = all features, 1 = current features, 2 = exactly `start_feature`.
pub fn get_configuration(rt: u8, start_feature: u16, alloc: u16) -> [u8; 10] {
    let [sf_hi, sf_lo] = start_feature.to_be_bytes();
    let [al_hi, al_lo] = alloc.to_be_bytes();
    [GET_CONFIGURATION, rt & 0x03, sf_hi, sf_lo, 0, 0, 0, al_hi, al_lo, 0]
}

/// GET EVENT STATUS NOTIFICATION, polled mode (USB bridges don't do asynchronous events).
/// `class_mask` bit 4 = media, bit 2 = power management, bit 1 = operational change.
pub fn get_event_status_notification(class_mask: u8, alloc: u16) -> [u8; 10] {
    let [al_hi, al_lo] = alloc.to_be_bytes();
    [GET_EVENT_STATUS_NOTIFICATION, 0x01, 0, 0, class_mask, 0, 0, al_hi, al_lo, 0]
}

pub fn mechanism_status(alloc: u16) -> [u8; 12] {
    let [al_hi, al_lo] = alloc.to_be_bytes();
    [MECHANISM_STATUS, 0, 0, 0, 0, 0, 0, 0, al_hi, al_lo, 0, 0]
}

/// MODE SENSE(10), current values, block descriptors disabled (DBD).
pub fn mode_sense_10(page: u8, alloc: u16) -> [u8; 10] {
    let [al_hi, al_lo] = alloc.to_be_bytes();
    [MODE_SENSE_10, 0x08, page & 0x3F, 0, 0, 0, 0, al_hi, al_lo, 0]
}

/// READ TOC/PMA/ATIP, format 0 (TOC), LBA addressing, from track 1.
pub fn read_toc(alloc: u16) -> [u8; 10] {
    let [al_hi, al_lo] = alloc.to_be_bytes();
    [READ_TOC, 0, 0, 0, 0, 0, 1, al_hi, al_lo, 0]
}

pub fn read_disc_information(alloc: u16) -> [u8; 10] {
    let [al_hi, al_lo] = alloc.to_be_bytes();
    [READ_DISC_INFORMATION, 0, 0, 0, 0, 0, 0, al_hi, al_lo, 0]
}

/// READ DVD STRUCTURE for layer 0, address 0. Format 0x00 = physical, 0x01 = copyright.
pub fn read_dvd_structure(format: u8, agid: u8, alloc: u16) -> [u8; 12] {
    let [al_hi, al_lo] = alloc.to_be_bytes();
    [READ_DVD_STRUCTURE, 0, 0, 0, 0, 0, 0, format, al_hi, al_lo, (agid & 0x03) << 6, 0]
}

/// REPORT KEY, key format 0x08 = RPC state (drive region setting). Needs no authentication.
pub fn report_key_rpc_state() -> [u8; 12] {
    [REPORT_KEY, 0, 0, 0, 0, 0, 0, 0, 0, 8, 0x08, 0]
}

/// CSS key formats of REPORT KEY / SEND KEY (MMC-6 6.29, 6.34; key class 0 = CSS/CPPM).
pub mod key_format {
    pub const AGID: u8 = 0x00;
    pub const CHALLENGE: u8 = 0x01;
    pub const KEY1: u8 = 0x02;
    /// SEND KEY only.
    pub const KEY2: u8 = 0x03;
    pub const TITLE_KEY: u8 = 0x04;
    pub const ASF: u8 = 0x05;
    pub const RPC_STATE: u8 = 0x08;
    pub const INVALIDATE_AGID: u8 = 0x3F;
}

/// REPORT KEY (key class 0). `lba` is only used by the title-key format.
pub fn report_key(format: u8, agid: u8, lba: u32, alloc: u16) -> [u8; 12] {
    let [l0, l1, l2, l3] = lba.to_be_bytes();
    let [al_hi, al_lo] = alloc.to_be_bytes();
    [REPORT_KEY, 0, l0, l1, l2, l3, 0, 0, al_hi, al_lo, ((agid & 0x03) << 6) | (format & 0x3F), 0]
}

/// SEND KEY (key class 0) with a parameter list of `len` bytes.
pub fn send_key(format: u8, agid: u8, len: u16) -> [u8; 12] {
    let [l_hi, l_lo] = len.to_be_bytes();
    [SEND_KEY, 0, 0, 0, 0, 0, 0, 0, l_hi, l_lo, ((agid & 0x03) << 6) | (format & 0x3F), 0]
}

/// SET STREAMING (MMC-6 6.47) with one performance descriptor (type 0, 28 bytes).
pub fn set_streaming(len: u16) -> [u8; 12] {
    let [l_hi, l_lo] = len.to_be_bytes();
    [SET_STREAMING, 0, 0, 0, 0, 0, 0, 0, 0, l_hi, l_lo, 0]
}

/// Performance descriptor for SET STREAMING: read `kbps` kB per second over `start..=end`.
/// `restore_defaults` sets RDD, which makes the drive drop all streaming settings.
pub fn performance_descriptor(start: u32, end: u32, kbps: u32, restore_defaults: bool) -> [u8; 28] {
    let mut d = [0u8; 28];
    d[0] = if restore_defaults { 0x04 } else { 0 };
    d[4..8].copy_from_slice(&start.to_be_bytes());
    d[8..12].copy_from_slice(&end.to_be_bytes());
    d[12..16].copy_from_slice(&kbps.to_be_bytes()); // read size (kB) …
    d[16..20].copy_from_slice(&1000u32.to_be_bytes()); // … per 1000 ms
    d[20..24].copy_from_slice(&kbps.to_be_bytes());
    d[24..28].copy_from_slice(&1000u32.to_be_bytes());
    d
}

/// SET CD SPEED (MMC-6 6.43); 0xFFFF = as fast as possible. Many DVD drives apply it to DVDs too.
pub fn set_cd_speed(read_kbps: u16, write_kbps: u16) -> [u8; 12] {
    let [r_hi, r_lo] = read_kbps.to_be_bytes();
    let [w_hi, w_lo] = write_kbps.to_be_bytes();
    [SET_CD_SPEED, 0, r_hi, r_lo, w_hi, w_lo, 0, 0, 0, 0, 0, 0]
}

pub fn opcode_name(opcode: u8) -> &'static str {
    match opcode {
        TEST_UNIT_READY => "TEST UNIT READY",
        REQUEST_SENSE => "REQUEST SENSE",
        INQUIRY => "INQUIRY",
        START_STOP_UNIT => "START STOP UNIT",
        PREVENT_ALLOW_MEDIUM_REMOVAL => "PREVENT ALLOW MEDIUM REMOVAL",
        READ_CAPACITY_10 => "READ CAPACITY(10)",
        0x28 => "READ(10)",
        0xA8 => "READ(12)",
        READ_TOC => "READ TOC/PMA/ATIP",
        GET_CONFIGURATION => "GET CONFIGURATION",
        GET_EVENT_STATUS_NOTIFICATION => "GET EVENT STATUS NOTIFICATION",
        READ_DISC_INFORMATION => "READ DISC INFORMATION",
        MODE_SENSE_10 => "MODE SENSE(10)",
        SEND_KEY => "SEND KEY",
        REPORT_KEY => "REPORT KEY",
        READ_DVD_STRUCTURE => "READ DVD STRUCTURE",
        MECHANISM_STATUS => "MECHANISM STATUS",
        SET_STREAMING => "SET STREAMING",
        SET_CD_SPEED => "SET CD SPEED",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eject_and_load_bits() {
        assert_eq!(start_stop_unit(true, false, false), [0x1B, 0, 0, 0, 0x02, 0]);
        assert_eq!(start_stop_unit(true, true, false), [0x1B, 0, 0, 0, 0x03, 0]);
        assert_eq!(start_stop_unit(true, false, true)[1], 1);
        assert_eq!(prevent_allow_medium_removal(false), [0x1E, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn big_endian_allocation_lengths() {
        assert_eq!(get_configuration(0, 0, 0x1234), [0x46, 0, 0, 0, 0, 0, 0, 0x12, 0x34, 0]);
        assert_eq!(get_event_status_notification(0x10, 8), [0x4A, 1, 0, 0, 0x10, 0, 0, 0, 8, 0]);
        assert_eq!(mechanism_status(8)[8..10], [0, 8]);
        assert_eq!(read_dvd_structure(1, 0, 8)[7], 1);
        assert_eq!(read_10(0x0102_0304, 32), [0x28, 0, 1, 2, 3, 4, 0, 0, 32, 0]);
        assert_eq!(read_12(5, 0x10000)[6..10], [0, 1, 0, 0]);
    }

    #[test]
    fn speed_commands() {
        assert_eq!(set_streaming(28), [0xB6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 28, 0]);
        assert_eq!(set_cd_speed(5540, 0xFFFF), [0xBB, 0, 0x15, 0xA4, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0]);
        let d = performance_descriptor(0, 0x0022_0000, 5540, false);
        assert_eq!(d[0], 0);
        assert_eq!(d[8..12], [0, 0x22, 0, 0]);
        assert_eq!(d[12..16], 5540u32.to_be_bytes());
        assert_eq!(d[16..20], 1000u32.to_be_bytes());
        assert_eq!(performance_descriptor(0, 0, 0, true)[0], 0x04);
    }
}

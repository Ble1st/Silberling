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

// Writing (Phase 7).
pub const FORMAT_UNIT: u8 = 0x04;
pub const READ_FORMAT_CAPACITIES: u8 = 0x23;
pub const WRITE_10: u8 = 0x2A;
pub const SYNCHRONIZE_CACHE: u8 = 0x35;
pub const READ_TRACK_INFORMATION: u8 = 0x52;
pub const RESERVE_TRACK: u8 = 0x53;
pub const SEND_OPC_INFORMATION: u8 = 0x54;
pub const MODE_SELECT_10: u8 = 0x55;
pub const READ_BUFFER_CAPACITY: u8 = 0x5C;
pub const BLANK: u8 = 0xA1;
pub const WRITE_12: u8 = 0xAA;
pub const GET_PERFORMANCE: u8 = 0xAC;
pub const CLOSE_TRACK_SESSION: u8 = 0x5B;

/// GET PERFORMANCE descriptor type 3: write speed descriptors.
pub const PERF_WRITE_SPEED: u8 = 0x03;

/// Mode page 05 – Write Parameters.
pub const MODE_PAGE_WRITE_PARAMETERS: u8 = 0x05;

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
    performance_descriptor_rw(start, end, kbps, kbps, restore_defaults)
}

/// Performance descriptor with separate read and write rates, as libburn's `mmc_set_streaming`
/// builds it for burning: read size/time and write size/time, each over a base of 1000 ms.
pub fn performance_descriptor_rw(start: u32, end: u32, read_kbps: u32, write_kbps: u32, restore_defaults: bool) -> [u8; 28] {
    let mut d = [0u8; 28];
    d[0] = if restore_defaults { 0x04 } else { 0 };
    d[4..8].copy_from_slice(&start.to_be_bytes());
    d[8..12].copy_from_slice(&end.to_be_bytes());
    d[12..16].copy_from_slice(&read_kbps.to_be_bytes()); // read size (kB) …
    d[16..20].copy_from_slice(&1000u32.to_be_bytes()); // … per 1000 ms
    d[20..24].copy_from_slice(&write_kbps.to_be_bytes()); // write size (kB) …
    d[24..28].copy_from_slice(&1000u32.to_be_bytes()); // … per 1000 ms
    d
}

/// SET CD SPEED (MMC-6 6.43); 0xFFFF = as fast as possible. Many DVD drives apply it to DVDs too.
pub fn set_cd_speed(read_kbps: u16, write_kbps: u16) -> [u8; 12] {
    let [r_hi, r_lo] = read_kbps.to_be_bytes();
    let [w_hi, w_lo] = write_kbps.to_be_bytes();
    [SET_CD_SPEED, 0, r_hi, r_lo, w_hi, w_lo, 0, 0, 0, 0, 0, 0]
}

// ---------------------------------------------------------------------------------------------
// Writing (Phase 7). Bit layouts cross-checked against libburn 1.5.9 (`bfe1401`), see
// `burn::recipe`. Two traps that cost real discs if got wrong:
//   * IMMED does **not** sit in the same place in every command – bit 1 in SYNCHRONIZE CACHE,
//     bit 0 in CLOSE TRACK/SESSION, bit 4 in BLANK, and in the parameter list (not the CDB) for
//     FORMAT UNIT. Every builder below takes it explicitly rather than guessing.
//   * Counts are blocks, never bytes.

/// WRITE(10): `count` 2048-byte blocks to `lba`. The workhorse – everything else here runs once
/// per burn, this one runs tens of thousands of times.
pub fn write_10(lba: u32, count: u16) -> [u8; 10] {
    let [l0, l1, l2, l3] = lba.to_be_bytes();
    let [c0, c1] = count.to_be_bytes();
    [WRITE_10, 0, l0, l1, l2, l3, 0, c0, c1, 0]
}

/// WRITE(12) with the Streaming bit, which tells the drive to keep going rather than retry a bad
/// spot (MMC calls it "stream recording"). Only useful on media that support it; we default to
/// WRITE(10) and keep this for the fallback path.
pub fn write_12(lba: u32, count: u32, streaming: bool) -> [u8; 12] {
    let [l0, l1, l2, l3] = lba.to_be_bytes();
    let [c0, c1, c2, c3] = count.to_be_bytes();
    [WRITE_12, 0, l0, l1, l2, l3, c0, c1, c2, c3, (streaming as u8) << 7, 0]
}

/// SYNCHRONIZE CACHE: push the drive's buffer onto the disc. **IMMED is bit 1 here.**
pub fn synchronize_cache(immed: bool) -> [u8; 10] {
    [SYNCHRONIZE_CACHE, (immed as u8) << 1, 0, 0, 0, 0, 0, 0, 0, 0]
}

/// CLOSE TRACK/SESSION. `func` is the Close Function field (see `burn::recipe::close_track_session`
/// for the encoding), `track` the track number. **IMMED is bit 0 here.**
pub fn close_track_session(func: u8, track: u16, immed: bool) -> [u8; 10] {
    let [t_hi, t_lo] = track.to_be_bytes();
    [CLOSE_TRACK_SESSION, immed as u8, func & 0x07, 0, t_hi, t_lo, 0, 0, 0, 0]
}

/// RESERVE TRACK: claim `blocks` 2048-byte blocks for the upcoming track. Needed before a
/// disc-at-once write so the drive knows the track length up front.
pub fn reserve_track(blocks: u32) -> [u8; 10] {
    let [b0, b1, b2, b3] = blocks.to_be_bytes();
    [RESERVE_TRACK, 0, 0, 0, 0, b0, b1, b2, b3, 0]
}

/// READ TRACK INFORMATION by track number (address/number type 1). Track 0xFF means "the invisible
/// track", i.e. the one that would be written next – which is what sequential media want.
pub fn read_track_information(track: u32, alloc: u16) -> [u8; 10] {
    let [t0, t1, t2, t3] = track.to_be_bytes();
    let [a_hi, a_lo] = alloc.to_be_bytes();
    [READ_TRACK_INFORMATION, 1, t0, t1, t2, t3, 0, a_hi, a_lo, 0]
}

/// MODE SELECT(10) with PF (page format) set, as every MMC drive expects. `len` counts the whole
/// parameter list: 8-byte header + the page.
pub fn mode_select_10(len: u16) -> [u8; 10] {
    let [l_hi, l_lo] = len.to_be_bytes();
    [MODE_SELECT_10, 0x10, 0, 0, 0, 0, 0, l_hi, l_lo, 0]
}

/// FORMAT UNIT. The parameter list comes from [`format_parameter_list`]; byte 1 is FmtData + format
/// code 1, and bit 3 goes with the "disable certification" flag in the parameter list.
pub fn format_unit(disable_certification: bool) -> [u8; 6] {
    [FORMAT_UNIT, 0x11 | ((disable_certification as u8) << 3), 0, 0, 0, 0]
}

/// The 12-byte FORMAT UNIT parameter list: 4-byte header + one 8-byte format descriptor.
///
/// `format_type` is the MMC format type (0x26 = DVD+RW background format, 0x13 = DVD-RW quick grow,
/// 0x00/0x10 = full format), `blocks` the resulting size in 2048-byte blocks, and `type_param` the
/// three type-dependent bytes – 16 for a DVD-RW quick grow ("block size × 2k"), 1 in the last byte
/// to restart a DVD+RW background format.
pub fn format_parameter_list(format_type: u8, blocks: u32, type_param: [u8; 3], immed: bool, disable_certification: bool) -> [u8; 12] {
    let mut d = [0u8; 12];
    // IMMED lives here, not in the CDB. FOV ("the flag vector is valid") only goes with DCRT: for
    // the DVD+RW background format and the DVD-RW quick grow libburn sends a bare 0x02, and a
    // drive that sees FOV takes the other flag bits (all zero) as meant rather than defaulted.
    d[1] = ((immed as u8) << 1) | ((disable_certification as u8) * 0xA0);
    d[3] = 8; // format descriptor length
    d[4..8].copy_from_slice(&blocks.to_be_bytes());
    d[8] = format_type << 2;
    d[9..12].copy_from_slice(&type_param);
    d
}

/// BLANK (erase a rewritable disc). `minimal` blanks only what makes the disc writable again,
/// which takes a minute instead of the better part of an hour. **IMMED is bit 4 here.**
pub fn blank(minimal: bool, immed: bool) -> [u8; 12] {
    [BLANK, ((immed as u8) << 4) | minimal as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
}

/// READ FORMAT CAPACITIES: what the drive thinks fits on this blank. The only trustworthy source
/// for the capacity – the nominal "4.7 GB" differs between DVD-R and DVD+R.
pub fn read_format_capacities(alloc: u16) -> [u8; 10] {
    let [a_hi, a_lo] = alloc.to_be_bytes();
    [READ_FORMAT_CAPACITIES, 0, 0, 0, 0, 0, 0, a_hi, a_lo, 0]
}

/// READ BUFFER CAPACITY: how full the drive's own buffer is. Polled during the burn – a buffer
/// that keeps running dry is the early warning for an underrun.
pub fn read_buffer_capacity(alloc: u16) -> [u8; 10] {
    let [a_hi, a_lo] = alloc.to_be_bytes();
    [READ_BUFFER_CAPACITY, 0, 0, 0, 0, 0, 0, a_hi, a_lo, 0]
}

/// GET PERFORMANCE, descriptor type 3 = write speed descriptors. `max_descr` is how many
/// descriptors we are willing to receive; unlike every other command here there is no allocation
/// length field – the data phase is [`performance_alloc`] bytes.
pub fn get_performance_write_speeds(max_descr: u16) -> [u8; 12] {
    let [m_hi, m_lo] = max_descr.to_be_bytes();
    [GET_PERFORMANCE, 0, 0, 0, 0, 0, 0, 0, m_hi, m_lo, PERF_WRITE_SPEED, 0]
}

/// Data-phase length for [`get_performance_write_speeds`]: an 8-byte header plus 16 bytes per
/// descriptor. Ask with 0 first to learn how many there are, then ask again.
pub fn performance_alloc(max_descr: u16) -> u16 {
    8 + 16 * max_descr
}

/// SEND OPC INFORMATION: let the drive calibrate its laser power. Some drives insist on it, some
/// refuse it; we try once and carry on either way.
pub fn send_opc_information(immed: bool) -> [u8; 10] {
    [SEND_OPC_INFORMATION, ((immed as u8) << 1) | 1, 0, 0, 0, 0, 0, 0, 0, 0]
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
        FORMAT_UNIT => "FORMAT UNIT",
        READ_FORMAT_CAPACITIES => "READ FORMAT CAPACITIES",
        WRITE_10 => "WRITE(10)",
        SYNCHRONIZE_CACHE => "SYNCHRONIZE CACHE",
        READ_TRACK_INFORMATION => "READ TRACK INFORMATION",
        RESERVE_TRACK => "RESERVE TRACK",
        SEND_OPC_INFORMATION => "SEND OPC INFORMATION",
        MODE_SELECT_10 => "MODE SELECT(10)",
        CLOSE_TRACK_SESSION => "CLOSE TRACK/SESSION",
        READ_BUFFER_CAPACITY => "READ BUFFER CAPACITY",
        BLANK => "BLANK",
        WRITE_12 => "WRITE(12)",
        GET_PERFORMANCE => "GET PERFORMANCE",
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

    #[test]
    fn write_commands() {
        assert_eq!(write_10(0x0102_0304, 32), [0x2A, 0, 1, 2, 3, 4, 0, 0, 32, 0]);
        // Same shape as READ(10) apart from the opcode – that symmetry is the whole point.
        assert_eq!(write_10(5, 16)[2..6], read_10(5, 16)[2..6]);
        assert_eq!(write_12(5, 0x10000, false)[6..10], [0, 1, 0, 0]);
        assert_eq!(write_12(0, 1, true)[10], 0x80, "streaming bit");
        assert_eq!(write_12(0, 1, false)[10], 0x00);
    }

    /// IMMED sits in a different place in every one of these. Getting it wrong means a bulk
    /// transfer that blocks for minutes, which is indistinguishable from a dead drive.
    #[test]
    fn immed_bit_positions() {
        assert_eq!(synchronize_cache(true)[1], 0x02, "SYNCHRONIZE CACHE: bit 1");
        assert_eq!(synchronize_cache(false)[1], 0x00);
        assert_eq!(close_track_session(0b010, 0, true)[1], 0x01, "CLOSE: bit 0");
        assert_eq!(close_track_session(0b010, 0, false)[1], 0x00);
        assert_eq!(blank(true, true)[1], 0x11, "BLANK: bit 4, plus the minimal bit");
        assert_eq!(blank(false, true)[1], 0x10);
        assert_eq!(blank(true, false)[1], 0x01);
        // FORMAT UNIT carries IMMED in the parameter list, not the CDB.
        assert_eq!(format_unit(false)[1] & 0x02, 0);
        assert_eq!(format_parameter_list(0x26, 0, [0, 0, 0], true, false)[1] & 0x02, 0x02);
    }

    #[test]
    fn close_track_session_fields() {
        // Close the session (function 0b010), no track number.
        assert_eq!(close_track_session(0b010, 0, true), [0x5B, 1, 0b010, 0, 0, 0, 0, 0, 0, 0]);
        // Close track 3 (function 0b001).
        assert_eq!(close_track_session(0b001, 3, true)[4..6], [0, 3]);
        // Only three bits of the function field exist.
        assert_eq!(close_track_session(0xFF, 0, false)[2], 0x07);
    }

    #[test]
    fn reserve_track_counts_blocks_not_bytes() {
        assert_eq!(reserve_track(2_295_104), [0x53, 0, 0, 0, 0, 0x00, 0x23, 0x05, 0x40, 0]);
        assert_eq!(u32::from_be_bytes(reserve_track(32)[5..9].try_into().unwrap()), 32);
    }

    #[test]
    fn track_info_asks_by_track_number() {
        // Address/number type 1 = track number; 0xFF = the invisible (next) track.
        assert_eq!(read_track_information(0xFF, 36), [0x52, 1, 0, 0, 0, 0xFF, 0, 0, 36, 0]);
    }

    #[test]
    fn mode_select_sets_page_format() {
        assert_eq!(mode_select_10(8 + 2 + 0x32), [0x55, 0x10, 0, 0, 0, 0, 0, 0, 60, 0]);
    }

    #[test]
    fn format_parameter_list_layout() {
        // DVD-RW quick grow: format type 0x13, "block size × 2k" = 16 in the last byte.
        let p = format_parameter_list(0x13, 0x1000, [0, 0, 16], true, false);
        assert_eq!(p[1], 0x02, "bare IMMED, as libburn sends it for the quick grow");
        assert_eq!(p[3], 8, "descriptor length");
        assert_eq!(p[4..8], 0x1000u32.to_be_bytes());
        assert_eq!(p[8], 0x13 << 2, "format type sits in bits 7:2");
        assert_eq!(p[9..12], [0, 0, 16]);
        // DVD+RW background format with certification disabled.
        let q = format_parameter_list(0x26, 0, [0, 0, 0], true, true);
        assert_eq!(q[1], 0xA2, "FOV | DCRT | IMMED");
        assert_eq!(format_unit(true)[1], 0x19);
        assert_eq!(format_unit(false)[1], 0x11);
    }

    #[test]
    fn get_performance_asks_for_write_descriptors() {
        assert_eq!(get_performance_write_speeds(0)[10], 0x03);
        assert_eq!(get_performance_write_speeds(4)[8..10], [0, 4]);
        assert_eq!(performance_alloc(0), 8, "header only");
        assert_eq!(performance_alloc(4), 8 + 64);
    }

    #[test]
    fn every_write_opcode_has_a_name() {
        for op in [
            FORMAT_UNIT,
            READ_FORMAT_CAPACITIES,
            WRITE_10,
            SYNCHRONIZE_CACHE,
            READ_TRACK_INFORMATION,
            RESERVE_TRACK,
            SEND_OPC_INFORMATION,
            MODE_SELECT_10,
            CLOSE_TRACK_SESSION,
            READ_BUFFER_CAPACITY,
            BLANK,
            WRITE_12,
            GET_PERFORMANCE,
        ] {
            assert_ne!(opcode_name(op), "?", "opcode {op:#04X} has no name – it would log as '?'");
        }
    }
}

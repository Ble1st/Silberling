//! The write direction: [`BurnDevice`] for the real drive. Each method is exactly one SCSI command
//! – the order, the waiting and the decisions live in [`crate::burn::Burner`], so they are the
//! same for the drive and the simulator.
//!
//! Mirror image of `drive/read.rs` with one deliberate difference: **no retries**. A failed WRITE
//! on a sequential medium has consumed its position; trying again at the same LBA gets
//! "invalid address for write" at best. Only the UNIT ATTENTION retry of [`Drive::exec`] applies,
//! because a command swallowed by UNIT ATTENTION was never executed.

use std::time::Instant;

use log::{debug, info, trace, warn};

use super::{CmdError, Drive, T_NORMAL};
use crate::burn::{BurnDevice, timeout};
use crate::hex;
use crate::scsi::cdb;
use crate::usb::UsbIo;
use crate::usb::bot::DataPhase;

impl<I: UsbIo> Drive<I> {
    /// Logs the outcome of a one-off write-side command with its duration.
    fn logged(&mut self, what: &str, cdb: &[u8], data: DataPhase<'_>, t: std::time::Duration) -> Result<(), CmdError> {
        info!("{what}: CDB {}", hex::bytes(cdb));
        let started = Instant::now();
        let result = self.exec(cdb, data, t, false).map(|_| ());
        match &result {
            Ok(()) => info!("{what}: ok nach {} ms", started.elapsed().as_millis()),
            Err(e) => warn!("{what}: fehlgeschlagen nach {} ms – {e}", started.elapsed().as_millis()),
        }
        result
    }
}

impl<I: UsbIo> BurnDevice for Drive<I> {
    fn burn_label(&self) -> String {
        self.label.clone()
    }

    fn disc_info(&mut self) -> Result<Vec<u8>, CmdError> {
        self.exec_in(&cdb::read_disc_information(32), 32, T_NORMAL, false)
    }

    fn format_capacities(&mut self) -> Result<Vec<u8>, CmdError> {
        self.exec_in(&cdb::read_format_capacities(252), 252, T_NORMAL, false)
    }

    fn read_write_params(&mut self) -> Result<Vec<u8>, CmdError> {
        self.exec_in(&cdb::mode_sense_10(cdb::MODE_PAGE_WRITE_PARAMETERS, 64), 64, T_NORMAL, false)
    }

    fn select_write_params(&mut self, list: &[u8]) -> Result<(), CmdError> {
        let c = cdb::mode_select_10(list.len() as u16);
        info!("MODE SELECT(10) Seite 05, {} Bytes: {}", list.len(), hex::bytes(list));
        self.logged("MODE SELECT(10)", &c, DataPhase::Out(list), timeout::DEFAULT)
    }

    fn track_info(&mut self, track: u32) -> Result<Vec<u8>, CmdError> {
        self.exec_in(&cdb::read_track_information(track, 36), 36, T_NORMAL, false)
    }

    fn reserve_track(&mut self, blocks: u32) -> Result<(), CmdError> {
        info!("RESERVE TRACK: {blocks} Sektoren ({:.1} MiB)", blocks as f64 / 512.0);
        self.logged("RESERVE TRACK", &cdb::reserve_track(blocks), DataPhase::None, timeout::RESERVE)
    }

    fn write(&mut self, lba: u32, data: &[u8]) -> Result<(), CmdError> {
        debug_assert!(data.len().is_multiple_of(2048) && !data.is_empty());
        let count = (data.len() / 2048) as u16;
        let c = cdb::write_10(lba, count);
        trace!("WRITE(10) LBA {lba}+{count}, erste 64 Byte: {}", hex::bytes(&data[..data.len().min(64)]));
        let started = Instant::now();
        // quiet: the BOT layer logs at TRACE only; this line is the one per chunk at DEBUG.
        let result = self.exec(&c, DataPhase::Out(data), timeout::WRITE, true);
        let us = started.elapsed().as_micros();
        match &result {
            Ok(_) => debug!("WRITE(10) LBA {lba}+{count} ok, {us} µs"),
            Err(e) => warn!("WRITE(10) LBA {lba}+{count} fehlgeschlagen nach {us} µs: {e}"),
        }
        result.map(|_| ())
    }

    fn sync_cache(&mut self) -> Result<(), CmdError> {
        self.logged("SYNCHRONIZE CACHE (IMMED)", &cdb::synchronize_cache(true), DataPhase::None, timeout::IMMEDIATE_COMMAND)
    }

    fn close(&mut self, func: u8, track: u16) -> Result<(), CmdError> {
        let what = format!("CLOSE TRACK/SESSION Func {func:#05b} Track {track} (IMMED)");
        self.logged(&what, &cdb::close_track_session(func, track, true), DataPhase::None, timeout::IMMEDIATE_COMMAND)
    }

    fn format_unit(&mut self, params: &[u8; 12], disable_certification: bool) -> Result<(), CmdError> {
        info!("FORMAT UNIT Parameterliste: {}", hex::bytes(params));
        self.logged("FORMAT UNIT", &cdb::format_unit(disable_certification), DataPhase::Out(params), timeout::IMMEDIATE_COMMAND)
    }

    fn test_unit_ready(&mut self) -> Result<(), CmdError> {
        self.exec(&cdb::test_unit_ready(), DataPhase::None, T_NORMAL, true).map(|_| ())
    }

    fn buffer_capacity(&mut self) -> Result<Vec<u8>, CmdError> {
        self.exec_in(&cdb::read_buffer_capacity(12), 12, T_NORMAL, true)
    }

    fn set_write_speed(&mut self, kbps: Option<u32>, end_lba: u32, cd: bool) -> Result<(), CmdError> {
        // libburn: 0 = "as fast as possible" becomes 0x10000000 (~2 TB/s) in SET STREAMING and
        // 0xFFFF in SET CD SPEED. Reading does not matter while burning, so it gets the maximum.
        const MAX_STREAMING: u32 = 0x1000_0000;
        if !cd {
            // Without a descriptor, libburn assumes a single-layer DVD.
            let end = if end_lba == 0 { 2_294_921 - 1 } else { end_lba };
            let desc = cdb::performance_descriptor_rw(0, end, MAX_STREAMING, kbps.unwrap_or(MAX_STREAMING), false);
            info!("SET STREAMING (Schreiben): LBA 0–{end}, {} – Deskriptor {}", kbps.map(|k| format!("{k} kB/s")).unwrap_or_else(|| "Maximum".into()), hex::bytes(&desc));
            match self.logged("SET STREAMING", &cdb::set_streaming(desc.len() as u16), DataPhase::Out(&desc), T_NORMAL) {
                Ok(()) => return Ok(()),
                Err(e) if e.is_disconnected() => return Err(e),
                Err(_) => info!("SET STREAMING abgelehnt – versuche SET CD SPEED"),
            }
        }
        let w = kbps.map(|k| k.min(0xFFFE) as u16).unwrap_or(0xFFFF);
        self.logged(&format!("SET CD SPEED (Schreiben {w} kB/s)"), &cdb::set_cd_speed(0xFFFF, w), DataPhase::None, T_NORMAL)
    }

    fn gone(&self) -> bool {
        self.bot.is_gone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::bot::BotEndpoints;
    use crate::usb::bot::fake::{FakeUsb, Step, csw};

    const EP: BotEndpoints = BotEndpoints { interface: 0, ep_in: 0x81, ep_out: 0x02, max_packet_in: 512, max_packet_out: 512 };

    fn drive(steps: Vec<Step>) -> Drive<FakeUsb> {
        // GET MAX LUN first, as Drive::open does.
        let mut all = vec![Step::Control(Ok(vec![0]))];
        all.extend(steps);
        Drive::open(FakeUsb::new(all), EP, "Test")
    }

    /// The CDB inside a CBW starts at byte 15.
    fn cdb_of(cbw: &[u8]) -> &[u8] {
        &cbw[15..15 + cbw[14] as usize]
    }

    #[test]
    fn write_sends_write_10_with_a_data_out_phase() {
        let data = vec![0xA5u8; 32 * 2048];
        let mut d = drive(vec![Step::Out(Ok(31)), Step::Out(Ok(data.len())), Step::In(Ok(csw(1, 0, 0)))]);
        d.write(4711, &data).unwrap();
        let fake = d.bot.io();
        let written = fake.written.borrow();
        assert_eq!(cdb_of(&written[0]), cdb::write_10(4711, 32));
        // CBW: data transfer length 64 KiB, direction OUT (flags bit 7 clear).
        assert_eq!(written[0][8..12], (65536u32).to_le_bytes());
        assert_eq!(written[0][12] & 0x80, 0);
        assert_eq!(written[1], data, "the chunk itself goes out on the bulk OUT endpoint");
        assert_eq!(fake.remaining(), 0);
    }

    #[test]
    fn long_running_commands_carry_immed() {
        let ok = |tag| vec![Step::Out(Ok(31)), Step::In(Ok(csw(tag, 0, 0)))];
        let mut steps = ok(1);
        steps.extend(ok(2));
        let mut d = drive(steps);
        d.sync_cache().unwrap();
        d.close(0b010, 0).unwrap();
        let written = d.bot.io().written.borrow();
        assert_eq!(cdb_of(&written[0])[..2], [0x35, 0x02], "SYNCHRONIZE CACHE, IMMED = bit 1");
        assert_eq!(cdb_of(&written[1])[..3], [0x5B, 0x01, 0b010], "CLOSE SESSION, IMMED = bit 0");
    }

    #[test]
    fn mode_select_and_format_send_their_parameter_lists() {
        let list = vec![0u8; 8 + 2 + 0x32];
        let params = cdb::format_parameter_list(0x26, u32::MAX, [0, 0, 0], true, false);
        let mut d = drive(vec![
            Step::Out(Ok(31)),
            Step::Out(Ok(list.len())),
            Step::In(Ok(csw(1, 0, 0))),
            Step::Out(Ok(31)),
            Step::Out(Ok(12)),
            Step::In(Ok(csw(2, 0, 0))),
        ]);
        d.select_write_params(&list).unwrap();
        d.format_unit(&params, false).unwrap();
        let written = d.bot.io().written.borrow();
        assert_eq!(cdb_of(&written[0]), cdb::mode_select_10(60));
        assert_eq!(written[1], list);
        assert_eq!(cdb_of(&written[2]), [0x04, 0x11, 0, 0, 0, 0]);
        assert_eq!(written[3], params);
        assert_eq!(written[3][1], 0x02, "bare IMMED in the parameter list");
    }

    #[test]
    fn write_speed_uses_set_cd_speed_on_cd_and_set_streaming_on_dvd() {
        let mut d = drive(vec![
            Step::Out(Ok(31)),
            Step::In(Ok(csw(1, 0, 0))),
            Step::Out(Ok(31)),
            Step::Out(Ok(28)),
            Step::In(Ok(csw(2, 0, 0))),
        ]);
        d.set_write_speed(Some(1764), 359_844, true).unwrap();
        d.set_write_speed(Some(2770), 2_295_103, false).unwrap();
        let written = d.bot.io().written.borrow();
        assert_eq!(cdb_of(&written[0])[..6], [0xBB, 0, 0xFF, 0xFF, 0x06, 0xE4], "SET CD SPEED: read max, write 1764");
        assert_eq!(cdb_of(&written[1])[0], 0xB6);
        let desc = &written[2];
        assert_eq!(desc[8..12], 2_295_103u32.to_be_bytes(), "end LBA");
        assert_eq!(desc[12..16], 0x1000_0000u32.to_be_bytes(), "read: maximum");
        assert_eq!(desc[20..24], 2770u32.to_be_bytes(), "write: 2770 kB/s");
        assert_eq!(desc[24..28], 1000u32.to_be_bytes());
    }

    #[test]
    fn a_failed_write_is_not_retried() {
        let data = vec![0u8; 2048];
        let mut sense = vec![0u8; 18];
        sense[0] = 0x70;
        sense[2] = 0x03;
        sense[7] = 10;
        sense[12] = 0x0C;
        sense[13] = 0x09;
        let mut d = drive(vec![
            Step::Out(Ok(31)),
            Step::Out(Ok(2048)),
            Step::In(Ok(csw(1, 0, 1))),
            // REQUEST SENSE
            Step::Out(Ok(31)),
            Step::In(Ok(sense)),
            Step::In(Ok(csw(2, 0, 0))),
        ]);
        let err = d.write(100, &data).unwrap_err();
        assert_eq!(err.sense().map(|s| (s.key, s.asc, s.ascq)), Some((3, 0x0C, 0x09)));
        assert_eq!(d.bot.io().remaining(), 0, "exactly one WRITE, no second attempt");
    }
}

//! A drive with a blank in it, for host tests: [`SimWriter`] implements [`BurnDevice`] and holds
//! the rules a real drive enforces, answering with the same sense codes a drive would:
//!
//! - sequential media (DVD-R/-RW seq, DVD+R, CD): every WRITE has to land exactly on the next
//!   writable address → otherwise 5/21/02 INVALID ADDRESS FOR WRITE;
//! - DVD-R/-RW and CD want mode page 05 before the first WRITE → otherwise 5/2C/00 COMMAND
//!   SEQUENCE ERROR; a page of the wrong length → 5/26/00;
//! - a reserved track cannot be overrun, and on write-once DVD only the very last WRITE of a
//!   reservation may be shorter than an ECC block → 5/64/01 INVALID PACKET SIZE;
//! - with Test Write set nothing is stored, and the disc is still blank afterwards;
//! - IMMED commands leave the drive "busy" (2/04/07 with a progress indication) for a number of
//!   TEST UNIT READY polls.
//!
//! Faults can be injected: a WRITE that fails with a given sense, the device dropping off the bus,
//! a drive that silently ignores the Test Write bit. Every command is recorded in [`SimWriter::log`]
//! so tests can check the order.

use crate::burn::BurnDevice;
use crate::burn::recipe::Profile;
use crate::drive::CmdError;
use crate::scsi::sense::Sense;
use crate::usb::UsbError;
use crate::usb::bot::{BotError, Phase};

/// How the simulated drive and blank behave.
#[derive(Debug, Clone)]
pub struct SimConfig {
    pub profile: Profile,
    /// Free sectors on the blank.
    pub capacity: u32,
    /// Length byte of mode page 05 as this drive reports it.
    pub page_len: u8,
    /// A drive that accepts MODE SELECT but drops the Test Write bit – the nightmare case.
    pub ignores_test_write: bool,
    /// TEST UNIT READY answers "busy" this many times after each IMMED command.
    pub busy_polls: u32,
    /// The ASCQ of that busy answer: 0x07 "operation in progress" normally, 0x00 for a drive that
    /// only says "not ready, cause not reportable".
    pub busy_ascq: u8,
    /// Never becomes ready again after an IMMED command (for timeout tests).
    pub busy_forever: bool,
    /// DVD+RW background format status (DISC INFORMATION byte 7).
    pub bg_format_status: u8,
    /// READ FORMAT CAPACITIES: type of the current descriptor, and an offered quick grow (0x13).
    pub format_descriptor_type: u8,
    pub quick_grow_blocks: Option<u32>,
    /// The WRITE covering this LBA fails with (key, asc, ascq).
    pub fail_write_at: Option<(u32, (u8, u8, u8))>,
    /// The device vanishes during the WRITE covering this LBA.
    pub disconnect_at: Option<u32>,
    /// NWA not valid / track damaged, as READ TRACK INFORMATION reports.
    pub nwa_invalid: bool,
    pub damaged: bool,
    /// SET STREAMING / SET CD SPEED rejected, as many drives do.
    pub refuses_speed: bool,
}

impl SimConfig {
    pub fn blank(profile: Profile, capacity: u32) -> SimConfig {
        SimConfig {
            profile,
            capacity,
            page_len: 0x32,
            ignores_test_write: false,
            busy_polls: 3,
            busy_ascq: 0x07,
            busy_forever: false,
            bg_format_status: 3,
            format_descriptor_type: 2,
            quick_grow_blocks: None,
            fail_write_at: None,
            disconnect_at: None,
            nwa_invalid: false,
            damaged: false,
            refuses_speed: false,
        }
    }
}

pub struct SimWriter {
    cfg: SimConfig,
    page: Vec<u8>,
    page_selected: bool,
    nwa: u32,
    reserved_end: Option<u32>,
    /// What landed on the "disc". Only with Test Write off.
    disc: Vec<u8>,
    written_sectors: u32,
    /// 0 blank, 1 appendable, 2 complete.
    disc_status: u8,
    track_closed: bool,
    busy_left: u32,
    busy_total: u32,
    gone: bool,
    /// Every command, in order, in a short form: `WRITE 0+32`, `CLOSE 010/0`, …
    pub log: Vec<String>,
}

fn sense(key: u8, asc: u8, ascq: u8, progress: Option<u16>) -> CmdError {
    let mut d = [0u8; 18];
    d[0] = 0x70;
    d[2] = key;
    d[7] = 10;
    d[12] = asc;
    d[13] = ascq;
    if let Some(p) = progress {
        d[15] = 0x80;
        d[16..18].copy_from_slice(&p.to_be_bytes());
    }
    CmdError::Check(Sense::parse(&d))
}

fn disconnected() -> CmdError {
    CmdError::Transport(BotError::Usb { phase: Phase::DataOut, error: UsbError::Disconnected })
}

impl SimWriter {
    pub fn new(cfg: SimConfig) -> SimWriter {
        // The drive's own default page: TAO data for CD (as the GP57ES40 had it), DAO for DVD.
        let mut page = vec![0u8; 2 + cfg.page_len as usize];
        page[0] = 0x05;
        page[1] = cfg.page_len;
        (page[2], page[3], page[4]) = if cfg.profile.is_cd() { (0x41, 0xC4, 0x08) } else { (0x42, 0x05, 0x08) };
        SimWriter {
            cfg,
            page,
            page_selected: false,
            nwa: 0,
            reserved_end: None,
            disc: Vec::new(),
            written_sectors: 0,
            disc_status: 0,
            track_closed: false,
            busy_left: 0,
            busy_total: 0,
            gone: false,
            log: Vec::new(),
        }
    }

    /// The bytes that ended up on the disc, from LBA 0.
    pub fn disc(&self) -> &[u8] {
        &self.disc
    }

    /// Sectors accepted by WRITE, simulated or not.
    pub fn written_sectors(&self) -> u32 {
        self.written_sectors
    }

    pub fn disc_status(&self) -> u8 {
        self.disc_status
    }

    pub fn test_write(&self) -> bool {
        self.page[2] & 0x10 != 0
    }

    /// The log without the polling noise (TEST UNIT READY, READ BUFFER CAPACITY).
    pub fn commands(&self) -> Vec<String> {
        self.log.iter().filter(|c| *c != "TUR" && *c != "BUFFER").cloned().collect()
    }

    fn sequential(&self) -> bool {
        !matches!(self.cfg.profile, Profile::DvdPlusRw | Profile::DvdMinusRwRestricted)
    }

    fn needs_page(&self) -> bool {
        matches!(self.cfg.profile, Profile::DvdMinusR | Profile::DvdMinusRwSeq | Profile::CdR | Profile::CdRw)
    }

    fn check_alive(&self) -> Result<(), CmdError> {
        if self.gone { Err(disconnected()) } else { Ok(()) }
    }

    fn check_idle(&self) -> Result<(), CmdError> {
        if self.busy_left > 0 || (self.cfg.busy_forever && self.busy_total > 0) { Err(sense(2, 0x04, 0x07, None)) } else { Ok(()) }
    }

    fn start_busy(&mut self) {
        self.busy_total = self.cfg.busy_polls.max(u32::from(self.cfg.busy_forever));
        self.busy_left = self.cfg.busy_polls;
    }
}

impl BurnDevice for SimWriter {
    fn burn_label(&self) -> String {
        format!("Simulator ({})", self.cfg.profile.text())
    }

    fn disc_info(&mut self) -> Result<Vec<u8>, CmdError> {
        self.check_alive()?;
        self.log.push("DISC INFO".into());
        let mut d = vec![0u8; 32];
        d[1] = 30;
        let erasable = u8::from(self.cfg.profile.rewritable());
        let last_session = if self.disc_status == 2 { 3 } else { self.disc_status };
        d[2] = self.disc_status | (last_session << 2) | (erasable << 4);
        d[3] = 1;
        d[4] = 1;
        d[5] = 1;
        d[6] = 1;
        d[7] = self.cfg.bg_format_status & 0x03;
        Ok(d)
    }

    fn format_capacities(&mut self) -> Result<Vec<u8>, CmdError> {
        self.check_alive()?;
        self.log.push("FORMAT CAPACITIES".into());
        let mut d = vec![0, 0, 0, 8];
        d.extend_from_slice(&self.cfg.capacity.to_be_bytes());
        d.extend_from_slice(&[self.cfg.format_descriptor_type & 0x03, 0x00, 0x08, 0x00]);
        if let Some(blocks) = self.cfg.quick_grow_blocks {
            d[3] += 8;
            d.extend_from_slice(&blocks.to_be_bytes());
            d.extend_from_slice(&[0x13 << 2, 0, 0, 16]);
        }
        Ok(d)
    }

    fn read_write_params(&mut self) -> Result<Vec<u8>, CmdError> {
        self.check_alive()?;
        self.log.push("MODE SENSE 05".into());
        let mut d = vec![0u8; 8];
        d[0..2].copy_from_slice(&((6 + self.page.len()) as u16).to_be_bytes());
        d.extend_from_slice(&self.page);
        Ok(d)
    }

    fn select_write_params(&mut self, list: &[u8]) -> Result<(), CmdError> {
        self.check_alive()?;
        self.log.push("MODE SELECT 05".into());
        if list.len() != 8 + 2 + self.cfg.page_len as usize {
            return Err(sense(5, 0x1A, 0x00, None));
        }
        let page = &list[8..];
        if page[0] & 0x3F != 0x05 || page[1] != self.cfg.page_len {
            return Err(sense(5, 0x26, 0x00, None));
        }
        self.page = page.to_vec();
        if self.cfg.ignores_test_write {
            self.page[2] &= !0x10;
        }
        self.page_selected = true;
        Ok(())
    }

    fn track_info(&mut self, track: u32) -> Result<Vec<u8>, CmdError> {
        self.check_alive()?;
        self.log.push(format!("TRACK INFO {track}"));
        let mut d = vec![0u8; 36];
        d[1] = 34;
        d[2] = 1;
        d[3] = 1;
        d[5] = if self.cfg.damaged { 0x20 } else { 0 };
        let complete = self.disc_status == 2;
        d[6] = if self.nwa == 0 && !complete { 0x40 } else { 0 };
        d[7] = u8::from(!self.cfg.nwa_invalid && !complete);
        let end = self.reserved_end.unwrap_or(self.cfg.capacity);
        d[12..16].copy_from_slice(&self.nwa.to_be_bytes());
        let free = if complete { 0 } else { end.saturating_sub(self.nwa) };
        d[16..20].copy_from_slice(&free.to_be_bytes());
        d[24..28].copy_from_slice(&end.to_be_bytes());
        Ok(d)
    }

    fn reserve_track(&mut self, blocks: u32) -> Result<(), CmdError> {
        self.check_alive()?;
        self.log.push(format!("RESERVE {blocks}"));
        if !self.sequential() || self.cfg.profile.is_cd() || self.written_sectors > 0 || self.reserved_end.is_some() {
            return Err(sense(5, 0x2C, 0x00, None));
        }
        if self.nwa + blocks > self.cfg.capacity {
            return Err(sense(5, 0x21, 0x00, None));
        }
        self.reserved_end = Some(self.nwa + blocks);
        Ok(())
    }

    fn write(&mut self, lba: u32, data: &[u8]) -> Result<(), CmdError> {
        self.check_alive()?;
        let count = (data.len() / 2048) as u32;
        self.log.push(format!("WRITE {lba}+{count}"));
        self.check_idle()?;
        if let Some(at) = self.cfg.disconnect_at
            && (lba..lba + count).contains(&at)
        {
            self.gone = true;
            return Err(disconnected());
        }
        if let Some((at, (k, a, q))) = self.cfg.fail_write_at
            && (lba..lba + count).contains(&at)
        {
            return Err(sense(k, a, q, None));
        }
        if self.needs_page() && !self.page_selected {
            return Err(sense(5, 0x2C, 0x00, None));
        }
        if self.cfg.profile == Profile::DvdPlusRw && self.cfg.bg_format_status == 0 {
            return Err(sense(5, 0x2C, 0x00, None));
        }
        if self.disc_status == 2 && self.sequential() {
            return Err(sense(5, 0x27, 0x00, None));
        }
        if self.sequential() && lba != self.nwa {
            return Err(sense(5, 0x21, 0x02, None));
        }
        let end = lba + count;
        if end > self.reserved_end.unwrap_or(self.cfg.capacity) {
            // Past the reservation: invalid address for write; past the disc: out of range.
            let ascq = if self.reserved_end.is_some() { 0x02 } else { 0x00 };
            return Err(sense(5, 0x21, ascq, None));
        }
        let write_once_dvd = matches!(self.cfg.profile, Profile::DvdMinusR | Profile::DvdMinusRwSeq | Profile::DvdPlusR);
        let ecc_bound = matches!(self.cfg.profile, Profile::DvdMinusRwRestricted) || write_once_dvd;
        if ecc_bound && !count.is_multiple_of(16) && !(write_once_dvd && Some(end) == self.reserved_end) {
            return Err(sense(5, 0x64, 0x01, None));
        }
        if !self.test_write() {
            let (from, to) = (lba as usize * 2048, end as usize * 2048);
            if self.disc.len() < to {
                self.disc.resize(to, 0);
            }
            self.disc[from..to].copy_from_slice(data);
        }
        if self.sequential() {
            self.nwa = end;
        }
        self.written_sectors += count;
        if self.disc_status == 0 && !self.test_write() {
            self.disc_status = 1;
        }
        Ok(())
    }

    fn sync_cache(&mut self) -> Result<(), CmdError> {
        self.check_alive()?;
        self.log.push("SYNC".into());
        self.check_idle()?;
        self.start_busy();
        Ok(())
    }

    fn close(&mut self, func: u8, track: u16) -> Result<(), CmdError> {
        self.check_alive()?;
        self.log.push(format!("CLOSE {func:03b}/{track}"));
        self.check_idle()?;
        match func {
            0b001 => {
                if self.written_sectors == 0 && self.sequential() {
                    return Err(sense(5, 0x72, 0x04, None));
                }
                self.track_closed = true;
            }
            0b010 | 0b101 | 0b110 => {
                // A simulated burn leaves the blank blank; a real one completes the disc (or
                // leaves it appendable with multi-session set in page 05).
                if !self.test_write() && self.written_sectors > 0 {
                    let multi = self.page[3] >> 6 == 3 && func == 0b010;
                    self.disc_status = if multi { 1 } else { 2 };
                }
            }
            _ => return Err(sense(5, 0x24, 0x00, None)),
        }
        self.start_busy();
        Ok(())
    }

    fn format_unit(&mut self, params: &[u8; 12], _disable_certification: bool) -> Result<(), CmdError> {
        self.check_alive()?;
        self.log.push(format!("FORMAT {:02X}", params[8] >> 2));
        self.check_idle()?;
        match (self.cfg.profile, params[8] >> 2) {
            (Profile::DvdPlusRw, 0x26) => self.cfg.bg_format_status = 2,
            (Profile::DvdMinusRwRestricted, 0x13) => {}
            _ => return Err(sense(5, 0x26, 0x00, None)),
        }
        self.start_busy();
        Ok(())
    }

    fn test_unit_ready(&mut self) -> Result<(), CmdError> {
        self.check_alive()?;
        self.log.push("TUR".into());
        if self.cfg.busy_forever && self.busy_total > 0 {
            return Err(sense(2, 0x04, 0x07, Some(0x1000)));
        }
        if self.busy_left == 0 {
            if self.cfg.bg_format_status == 2 {
                // A background format lets the drive become ready long before it is complete.
                self.cfg.bg_format_status = 3;
            }
            return Ok(());
        }
        self.busy_left -= 1;
        let done = self.busy_total - self.busy_left;
        let progress = (self.cfg.busy_ascq == 0x07).then(|| (u64::from(done) * 65535 / u64::from(self.busy_total + 1)) as u16);
        Err(sense(2, 0x04, self.cfg.busy_ascq, progress))
    }

    fn buffer_capacity(&mut self) -> Result<Vec<u8>, CmdError> {
        self.check_alive()?;
        self.log.push("BUFFER".into());
        let mut d = vec![0u8; 12];
        d[1] = 10;
        d[4..8].copy_from_slice(&(2u32 << 20).to_be_bytes());
        d[8..12].copy_from_slice(&(512u32 << 10).to_be_bytes());
        Ok(d)
    }

    fn set_write_speed(&mut self, kbps: Option<u32>, _end_lba: u32, _cd: bool) -> Result<(), CmdError> {
        self.check_alive()?;
        self.log.push(format!("SPEED {}", kbps.map(|k| k.to_string()).unwrap_or_else(|| "max".into())));
        if self.cfg.refuses_speed {
            return Err(sense(5, 0x24, 0x00, None));
        }
        Ok(())
    }

    fn gone(&self) -> bool {
        self.gone
    }
}

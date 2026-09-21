//! Raw CSS key-management commands (REPORT KEY / SEND KEY / READ DVD STRUCTURE disc key), byte
//! layouts as in libdvdcss `src/ioctl.c` (the SCSI branches: `ioctl_ReportAgid`,
//! `ioctl_SendChallenge`, `ioctl_ReportKey1`, …). The protocol on top lives in `crate::css`.

use std::time::Duration;

use log::debug;

use super::{CmdError, Drive};
use crate::hex;
use crate::scsi::cdb::{self, key_format};
use crate::scsi::mmc::{self, DvdCopyright, RpcState};
use crate::usb::UsbIo;
use crate::usb::bot::DataPhase;

/// Key commands are answered from drive firmware; the title key may need a seek.
const T_KEY: Duration = Duration::from_secs(10);
const T_TITLE_KEY: Duration = Duration::from_secs(20);

pub const DISC_KEY_SIZE: usize = 2048;

/// REPORT KEY title key answer: the key plus the CPM/CP_SEC/CGMS byte (MMC-6 table 553).
#[derive(Debug, Clone, Copy)]
pub struct RawTitleKey {
    pub flags: u8,
    pub key: [u8; 5],
}

impl RawTitleKey {
    /// CPM = copyrighted material, CP_SEC = sector has a copy-protection system (CSS),
    /// CGMS = copy generation management (0 = copy freely, 2 = once, 3 = never).
    pub fn describe_flags(&self) -> String {
        format!(
            "CPM={} CP_SEC={} CGMS={}",
            (self.flags >> 7) & 1,
            (self.flags >> 6) & 1,
            match (self.flags >> 4) & 3 {
                0 => "frei kopierbar",
                1 => "reserviert",
                2 => "eine Kopie",
                _ => "keine Kopie",
            }
        )
    }
}

impl<I: UsbIo> Drive<I> {
    fn key_in(&mut self, cdb: &[u8; 12], alloc: usize, timeout: Duration) -> Result<Vec<u8>, CmdError> {
        let data = self.exec_in(cdb, alloc, timeout, false)?;
        debug!("{} Format 0x{:02X} AGID {} ← {}", cdb::opcode_name(cdb[0]), cdb[10] & 0x3F, cdb[10] >> 6, hex::bytes(&data));
        Ok(data)
    }

    fn key_out(&mut self, cdb: &[u8; 12], data: &[u8]) -> Result<(), CmdError> {
        debug!("{} Format 0x{:02X} AGID {} → {}", cdb::opcode_name(cdb[0]), cdb[10] & 0x3F, cdb[10] >> 6, hex::bytes(data));
        self.exec(cdb, DataPhase::Out(data), T_KEY, false).map(|_| ())
    }

    /// Returns the granted AGID (0..3).
    pub fn css_report_agid(&mut self) -> Result<u8, CmdError> {
        let d = self.key_in(&cdb::report_key(key_format::AGID, 0, 0, 8), 8, T_KEY)?;
        Ok(d.get(7).copied().unwrap_or(0) >> 6)
    }

    pub fn css_invalidate_agid(&mut self, agid: u8) -> Result<(), CmdError> {
        self.exec(&cdb::report_key(key_format::INVALIDATE_AGID, agid, 0, 0), DataPhase::None, T_KEY, false).map(|_| ())
    }

    /// `challenge` in wire order (libdvdcss reverses it before sending).
    pub fn css_send_challenge(&mut self, agid: u8, challenge: &[u8; 10]) -> Result<(), CmdError> {
        let mut p = [0u8; 16];
        p[1] = 0x0E;
        p[4..14].copy_from_slice(challenge);
        self.key_out(&cdb::send_key(key_format::CHALLENGE, agid, 16), &p)
    }

    /// KEY1 in wire order (bytes 4..9 of the answer).
    pub fn css_report_key1(&mut self, agid: u8) -> Result<[u8; 5], CmdError> {
        let d = self.key_in(&cdb::report_key(key_format::KEY1, agid, 0, 12), 12, T_KEY)?;
        field(&d, 4)
    }

    /// Drive challenge in wire order (bytes 4..14).
    pub fn css_report_challenge(&mut self, agid: u8) -> Result<[u8; 10], CmdError> {
        let d = self.key_in(&cdb::report_key(key_format::CHALLENGE, agid, 0, 16), 16, T_KEY)?;
        field(&d, 4)
    }

    /// `key2` in wire order.
    pub fn css_send_key2(&mut self, agid: u8, key2: &[u8; 5]) -> Result<(), CmdError> {
        let mut p = [0u8; 12];
        p[1] = 0x0A;
        p[4..9].copy_from_slice(key2);
        self.key_out(&cdb::send_key(key_format::KEY2, agid, 12), &p)
    }

    /// The 2048-byte disc key block, still XORed with the bus key.
    pub fn css_read_disc_key(&mut self, agid: u8) -> Result<Vec<u8>, CmdError> {
        let d = self.exec_in(&cdb::read_dvd_structure(0x02, agid, (DISC_KEY_SIZE + 4) as u16), DISC_KEY_SIZE + 4, T_KEY, false)?;
        debug!("READ DVD STRUCTURE Disc-Key AGID {agid}: {} B, Kopf {}", d.len(), hex::bytes_trunc(&d, 16));
        if d.len() < DISC_KEY_SIZE + 4 {
            return Err(CmdError::Check(None));
        }
        Ok(d[4..4 + DISC_KEY_SIZE].to_vec())
    }

    /// Title key of the title containing `lba`, still XORed with the bus key.
    pub fn css_report_title_key(&mut self, agid: u8, lba: u32) -> Result<RawTitleKey, CmdError> {
        let d = self.key_in(&cdb::report_key(key_format::TITLE_KEY, agid, lba, 12), 12, T_TITLE_KEY)?;
        Ok(RawTitleKey { flags: d.get(4).copied().unwrap_or(0), key: field(&d, 5)? })
    }

    /// READ DVD STRUCTURE format 0x01: protection system and disc regions (layer 0).
    pub fn css_copyright(&mut self) -> Result<Option<DvdCopyright>, CmdError> {
        let d = self.exec_in(&cdb::read_dvd_structure(0x01, 0, 8), 8, T_KEY, false)?;
        debug!("READ DVD STRUCTURE Copyright ← {}", hex::bytes(&d));
        Ok(mmc::parse_dvd_copyright(&d))
    }

    pub fn css_rpc_state(&mut self) -> Result<Option<RpcState>, CmdError> {
        let d = self.key_in(&cdb::report_key(key_format::RPC_STATE, 0, 0, 8), 8, T_KEY)?;
        Ok(mmc::parse_rpc_state(&d))
    }

    /// Authentication success flag: 1 = the drive will release scrambled sectors.
    pub fn css_report_asf(&mut self) -> Result<bool, CmdError> {
        let d = self.key_in(&cdb::report_key(key_format::ASF, 0, 0, 8), 8, T_KEY)?;
        Ok(d.get(7).is_some_and(|b| b & 1 == 1))
    }
}

fn field<const N: usize>(d: &[u8], at: usize) -> Result<[u8; N], CmdError> {
    d.get(at..at + N).and_then(|s| s.try_into().ok()).ok_or(CmdError::Check(None))
}

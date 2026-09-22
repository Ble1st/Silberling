//! Read speed: slower spinning is quieter and cooler on a phone battery and still far above what
//! DVD playback needs (≈1.3x at most). SET STREAMING is the MMC way for DVDs; SET CD SPEED is the
//! older command many DVD drives also honour – try both, log everything, never fail playback.

use std::time::Instant;

use log::{debug, info, warn};
use serde::Serialize;

use super::{CmdError, Drive, T_NORMAL};
use crate::hex;
use crate::scsi::cdb;
use crate::source::SectorSource;
use crate::usb::UsbIo;
use crate::usb::bot::DataPhase;

#[derive(Debug, Clone, Serialize)]
pub struct SpeedReport {
    /// Requested kB/s, `None` = maximum / drive default.
    pub requested_kbps: Option<u32>,
    pub set_streaming: Result<(), String>,
    pub set_cd_speed: Option<Result<(), String>>,
    pub ms: u64,
}

impl SpeedReport {
    pub fn applied(&self) -> bool {
        self.set_streaming.is_ok() || matches!(self.set_cd_speed, Some(Ok(())))
    }
}

fn describe(kbps: Option<u32>) -> String {
    match kbps {
        Some(k) => format!("{k} kB/s (≈{:.1}x DVD)", k as f64 / cdb::DVD_1X_KBPS as f64),
        None => "Maximum".into(),
    }
}

impl<I: UsbIo> Drive<I> {
    fn speed_cmd(&mut self, cdb: &[u8], out: Option<&[u8]>) -> Result<(), CmdError> {
        let data = match out {
            Some(d) => {
                debug!("{} → {}", cdb::opcode_name(cdb[0]), hex::bytes(d));
                DataPhase::Out(d)
            }
            None => DataPhase::None,
        };
        self.exec(cdb, data, T_NORMAL, false).map(|_| ())
    }

    /// Sets the read speed (`None` = back to maximum / drive defaults).
    pub fn set_read_speed(&mut self, kbps: Option<u32>) -> SpeedReport {
        let started = Instant::now();
        info!("=== Lesegeschwindigkeit → {} ===", describe(kbps));
        let end = self.sector_count().saturating_sub(1).min(u32::MAX as u64) as u32;
        let desc = cdb::performance_descriptor(0, end, kbps.unwrap_or(0xFFFF_FFFF), kbps.is_none());
        let streaming = self.speed_cmd(&cdb::set_streaming(desc.len() as u16), Some(&desc)).map_err(|e| e.hint());
        match &streaming {
            Ok(()) => info!("SET STREAMING ok (LBA 0–{end}, {})", describe(kbps)),
            Err(e) => warn!("SET STREAMING abgelehnt: {e}"),
        }
        // SET CD SPEED additionally (or as fallback): some drives only honour this one for DVDs.
        let cd_kbps = kbps.map(|k| k.min(0xFFFE) as u16).unwrap_or(0xFFFF);
        let cd = self.speed_cmd(&cdb::set_cd_speed(cd_kbps, 0xFFFF), None).map_err(|e| e.hint());
        match &cd {
            Ok(()) => info!("SET CD SPEED ok (Lesen {})", if cd_kbps == 0xFFFF { "Maximum".into() } else { format!("{cd_kbps} kB/s") }),
            Err(e) if streaming.is_ok() => debug!("SET CD SPEED abgelehnt (unkritisch, SET STREAMING hat gegriffen): {e}"),
            Err(e) => warn!("SET CD SPEED abgelehnt: {e}"),
        }
        let report = SpeedReport { requested_kbps: kbps, set_streaming: streaming, set_cd_speed: Some(cd), ms: started.elapsed().as_millis() as u64 };
        if report.applied() {
            info!("Lesegeschwindigkeit gesetzt: {} ({} ms)", describe(kbps), report.ms);
        } else {
            warn!("Laufwerk nimmt keine Geschwindigkeitsvorgabe an – läuft mit eigener Drehzahl weiter ({} ms)", report.ms);
        }
        report
    }
}

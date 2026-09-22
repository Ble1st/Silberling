//! CSS for our own discs: bus authentication with the drive, disc key, one title key per VOB
//! file, sector descrambling. Protocol and ciphers follow libdvdcss (`css.c`: `GetBusKey`,
//! `dvdcss_disckey`, `dvdcss_titlekey`; see PLAN.md, decision 3), cross-checked against the
//! Connectias port. Every step is logged, including all keys — they are per-disc values, not
//! secrets of ours, and without them a failed decryption cannot be diagnosed.

pub mod cipher;
pub mod keycache;
mod tables;

use std::time::Instant;

use log::{debug, info, warn};
use serde::Serialize;

use crate::drive::{CmdError, Drive};
use crate::drive::css_cmd::RawTitleKey;
use crate::scsi::mmc::{DvdCopyright, RpcState};
use crate::usb::UsbIo;
use cipher::Key;

/// What the protocol needs from a drive; implemented by [Drive] and by the simulator in tests.
pub trait CssDevice {
    fn css_label(&self) -> String;
    fn css_report_agid(&mut self) -> Result<u8, CmdError>;
    fn css_invalidate_agid(&mut self, agid: u8) -> Result<(), CmdError>;
    fn css_send_challenge(&mut self, agid: u8, challenge: &[u8; 10]) -> Result<(), CmdError>;
    fn css_report_key1(&mut self, agid: u8) -> Result<[u8; 5], CmdError>;
    fn css_report_challenge(&mut self, agid: u8) -> Result<[u8; 10], CmdError>;
    fn css_send_key2(&mut self, agid: u8, key2: &[u8; 5]) -> Result<(), CmdError>;
    fn css_read_disc_key(&mut self, agid: u8) -> Result<Vec<u8>, CmdError>;
    fn css_report_title_key(&mut self, agid: u8, lba: u32) -> Result<RawTitleKey, CmdError>;
    fn css_report_asf(&mut self) -> Result<bool, CmdError>;
    fn css_copyright(&mut self) -> Result<Option<DvdCopyright>, CmdError>;
    fn css_rpc_state(&mut self) -> Result<Option<RpcState>, CmdError>;
}

impl<I: UsbIo> CssDevice for Drive<I> {
    fn css_label(&self) -> String {
        format!("Laufwerk „{}“", self.label())
    }
    fn css_report_agid(&mut self) -> Result<u8, CmdError> {
        Drive::css_report_agid(self)
    }
    fn css_invalidate_agid(&mut self, agid: u8) -> Result<(), CmdError> {
        Drive::css_invalidate_agid(self, agid)
    }
    fn css_send_challenge(&mut self, agid: u8, challenge: &[u8; 10]) -> Result<(), CmdError> {
        Drive::css_send_challenge(self, agid, challenge)
    }
    fn css_report_key1(&mut self, agid: u8) -> Result<[u8; 5], CmdError> {
        Drive::css_report_key1(self, agid)
    }
    fn css_report_challenge(&mut self, agid: u8) -> Result<[u8; 10], CmdError> {
        Drive::css_report_challenge(self, agid)
    }
    fn css_send_key2(&mut self, agid: u8, key2: &[u8; 5]) -> Result<(), CmdError> {
        Drive::css_send_key2(self, agid, key2)
    }
    fn css_read_disc_key(&mut self, agid: u8) -> Result<Vec<u8>, CmdError> {
        Drive::css_read_disc_key(self, agid)
    }
    fn css_report_title_key(&mut self, agid: u8, lba: u32) -> Result<RawTitleKey, CmdError> {
        Drive::css_report_title_key(self, agid, lba)
    }
    fn css_report_asf(&mut self) -> Result<bool, CmdError> {
        Drive::css_report_asf(self)
    }
    fn css_copyright(&mut self) -> Result<Option<DvdCopyright>, CmdError> {
        Drive::css_copyright(self)
    }
    fn css_rpc_state(&mut self) -> Result<Option<RpcState>, CmdError> {
        Drive::css_rpc_state(self)
    }
}

#[derive(Debug, Clone)]
pub enum CssError {
    /// A command of step `step` failed.
    Command { step: &'static str, error: CmdError },
    NoAgid,
    /// None of the 32 variants reproduces the drive's KEY1.
    DriveNotAuthentic,
    /// ASF stayed 0 after reading the disc key: usually a region mismatch.
    AsfNotSet,
    DiscKeyNotDecryptable,
    /// The disc's regions and the drive's region don't overlap and the drive refused.
    RegionMismatch { disc: Vec<u8>, drive: Vec<u8>, state: String, changes_left: u8 },
    /// An RPC-II drive that never had a region set refuses keys.
    DriveRegionUnset { changes_left: u8 },
    /// Every title key request failed.
    TitleKeysRefused { failed: usize, last: String },
}

impl CssError {
    pub fn is_disconnected(&self) -> bool {
        matches!(self, CssError::Command { error, .. } if error.is_disconnected())
    }

    /// German one-liner for the UI.
    pub fn hint(&self) -> String {
        match self {
            CssError::Command { step, error } => format!("CSS-Schritt „{step}“ fehlgeschlagen: {}", error.hint()),
            CssError::NoAgid => "Laufwerk vergibt keine AGID (CSS-Sitzung) – auch nach Freigabe aller vier nicht".into(),
            CssError::DriveNotAuthentic => "Laufwerk hat sich nicht authentisiert (KEY1 passt zu keiner der 32 Varianten)".into(),
            CssError::AsfNotSet => "Laufwerk gibt die Disc nicht frei (ASF=0) – meist falsche Region".into(),
            CssError::DiscKeyNotDecryptable => "Disc-Key mit keinem der 31 Player-Keys entschlüsselbar".into(),
            CssError::RegionMismatch { disc, drive, state, changes_left } => format!(
                "Falsche Region: Die Disc ist für Region {}, das Laufwerk ist auf Region {} eingestellt ({state}, noch {changes_left} Änderungen). Das Laufwerk gibt die Schlüssel nicht heraus.",
                regions(disc),
                regions(drive)
            ),
            CssError::DriveRegionUnset { changes_left } => format!(
                "Im Laufwerk ist noch keine Region eingestellt – RPC-II-Laufwerke geben dann keine CSS-Schlüssel heraus. Region einmalig am PC setzen (noch {changes_left} Änderungen möglich)."
            ),
            CssError::TitleKeysRefused { failed, last } => format!("Laufwerk verweigert alle {failed} Title-Keys (zuletzt: {last})"),
        }
    }
}

impl std::fmt::Display for CssError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.hint())
    }
}

fn regions(r: &[u8]) -> String {
    if r.is_empty() { "?".into() } else { r.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("/") }
}

fn is_region_sense(e: &CmdError) -> bool {
    e.sense().is_some_and(|s| s.asc == 0x6F && (s.ascq == 0x04 || s.ascq == 0x05))
}

fn step(name: &'static str) -> impl Fn(CmdError) -> CssError {
    move |error| CssError::Command { step: name, error }
}

pub fn key_hex(k: &[u8]) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(":")
}

/// An established bus-key session (`GetBusKey`).
#[derive(Debug, Clone, Copy)]
pub struct BusSession {
    pub agid: u8,
    pub variant: usize,
    pub bus_key: Key,
}

/// `GetBusKey`: AGID → host challenge → KEY1 → variant → drive challenge → KEY2 → bus key.
pub fn authenticate(dev: &mut dyn CssDevice) -> Result<BusSession, CssError> {
    let started = Instant::now();
    debug!("CSS: fordere AGID an");
    let mut agid = dev.css_report_agid();
    // Hung sessions in the drive: invalidate AGIDs 0..3 in turn and ask again (like libdvdcss).
    let mut i = 0;
    while agid.is_err() && i < 4 {
        warn!("CSS: REPORT KEY (AGID) fehlgeschlagen ({}), gebe AGID {i} frei und versuche erneut", agid.as_ref().err().map(|e| e.hint()).unwrap_or_default());
        if let Err(e) = dev.css_invalidate_agid(i) {
            debug!("CSS: INVALIDATE AGID {i}: {}", e.hint());
            if e.is_disconnected() {
                return Err(CssError::Command { step: "AGID freigeben", error: e });
            }
        }
        agid = dev.css_report_agid();
        i += 1;
    }
    let agid = agid.map_err(|e| if e.is_disconnected() { CssError::Command { step: "AGID", error: e } } else { CssError::NoAgid })?;
    debug!("CSS: AGID {agid}");

    let result = (|| -> Result<BusSession, CssError> {
        // "Any values should work" (libdvdcss); sent reversed.
        let challenge: [u8; 10] = core::array::from_fn(|i| i as u8);
        let mut wire = challenge;
        wire.reverse();
        dev.css_send_challenge(agid, &wire).map_err(step("Challenge senden"))?;

        let key1_wire = dev.css_report_key1(agid).map_err(step("KEY1 holen"))?;
        let mut key1 = key1_wire;
        key1.reverse();
        let variant = (0..32).find(|&v| cipher::crypt_key(0, v, &challenge) == key1).ok_or(CssError::DriveNotAuthentic)?;
        debug!("CSS: KEY1 {} → Laufwerk authentisch, Variante {variant}", key_hex(&key1));

        let drive_challenge_wire = dev.css_report_challenge(agid).map_err(step("Laufwerks-Challenge holen"))?;
        let mut drive_challenge = drive_challenge_wire;
        drive_challenge.reverse();
        let key2 = cipher::crypt_key(1, variant, &drive_challenge);
        let mut key2_wire = key2;
        key2_wire.reverse();
        dev.css_send_key2(agid, &key2_wire).map_err(step("KEY2 senden"))?;

        let mut bus_input = [0u8; 10];
        bus_input[..5].copy_from_slice(&key1);
        bus_input[5..].copy_from_slice(&key2);
        let bus_key = cipher::crypt_key(2, variant, &bus_input);
        debug!("CSS: KEY2 {} akzeptiert, Bus-Key {}", key_hex(&key2), key_hex(&bus_key));
        Ok(BusSession { agid, variant, bus_key })
    })();
    match &result {
        Ok(s) => info!("CSS: Bus-Authentisierung ok (AGID {}, Variante {}) in {} ms", s.agid, s.variant, started.elapsed().as_millis()),
        Err(e) => {
            warn!("CSS: Bus-Authentisierung fehlgeschlagen: {e}");
            if !e.is_disconnected() {
                let _ = dev.css_invalidate_agid(agid);
            }
        }
    }
    result
}

fn unshuffle(data: &mut [u8], bus_key: &Key) {
    for (i, b) in data.iter_mut().enumerate() {
        *b ^= bus_key[4 - (i % 5)];
    }
}

/// One VOB file and its title key.
#[derive(Debug, Clone, Serialize)]
pub struct TitleKey {
    pub file: String,
    pub start: u32,
    /// Exclusive.
    pub end: u32,
    /// `None`: the drive reports no key (unencrypted title) or the request failed (`error`).
    #[serde(serialize_with = "ser_key")]
    pub key: Option<Key>,
    pub flags: String,
    pub error: Option<String>,
    pub ms: u64,
}

fn ser_key<S: serde::Serializer>(k: &Option<Key>, s: S) -> Result<S::Ok, S::Error> {
    match k {
        Some(k) => s.serialize_str(&key_hex(k)),
        None => s.serialize_none(),
    }
}

/// Everything learned about the disc's CSS; kept by the drive until the medium changes.
#[derive(Debug, Clone, Serialize)]
pub struct CssKeys {
    pub protection: String,
    pub disc_regions: Vec<u8>,
    pub drive_regions: Option<Vec<u8>>,
    pub drive_region_state: Option<String>,
    #[serde(serialize_with = "ser_key")]
    pub disc_key: Option<Key>,
    pub player_key: Option<usize>,
    pub disc_key_position: Option<usize>,
    pub titles: Vec<TitleKey>,
    /// Title keys came from the per-disc cache (saved at `cache_saved`), not from the drive.
    pub from_cache: bool,
    pub cache_saved: Option<String>,
    pub ms: u64,
}

impl CssKeys {
    /// True if the disc uses CSS at all.
    pub fn scrambled(&self) -> bool {
        self.disc_key.is_some()
    }

    /// The key for the VOB file containing `lba` (sorted by start).
    pub fn title_for(&self, lba: u32) -> Option<&TitleKey> {
        let i = self.titles.partition_point(|t| t.start <= lba);
        self.titles[..i].last().filter(|t| lba < t.end)
    }
}

/// A VOB file as input for [obtain_keys].
#[derive(Debug, Clone)]
pub struct VobFile {
    pub name: String,
    pub lba: u32,
    pub sectors: u32,
}

/// `dvdcss_test` + `dvdcss_disckey` + `dvdcss_titlekey` for every VOB file. With a `cache`,
/// title keys saved for this disc (same disc key, same VOB layout) are used instead of asking
/// the drive for each, and freshly fetched complete sets are saved.
pub fn obtain_keys(dev: &mut dyn CssDevice, vobs: &[VobFile], cache: Option<&keycache::KeyCache>, volume: &str) -> Result<CssKeys, CssError> {
    let started = Instant::now();
    info!("=== CSS: Schlüssel für {} ({} VOB-Dateien) ===", dev.css_label(), vobs.len());

    let copyright = dev.css_copyright().map_err(step("Kopierschutz abfragen"))?;
    let rpc = match dev.css_rpc_state() {
        Ok(r) => r,
        Err(e) if e.is_disconnected() => return Err(CssError::Command { step: "RPC-Status", error: e }),
        Err(e) => {
            warn!("CSS: RPC-Status nicht lesbar ({}) – nehme RPC-I an", e.hint());
            None
        }
    };
    if let Some(r) = &rpc {
        info!("CSS: Laufwerk {}, Regionen {:?}, {}, noch {} Änderungen", r.rpc_scheme, r.regions, r.type_code, r.user_changes_left);
    }
    let (protection, disc_regions) = match &copyright {
        Some(c) => (c.protection.to_string(), c.regions.clone()),
        None => ("unbekannt".to_string(), Vec::new()),
    };
    info!("CSS: Disc-Kopierschutz {protection}, Disc-Regionen {disc_regions:?}");
    let mut keys = CssKeys {
        protection,
        disc_regions: disc_regions.clone(),
        drive_regions: rpc.as_ref().map(|r| r.regions.clone()),
        drive_region_state: rpc.as_ref().map(|r| r.type_code.to_string()),
        disc_key: None,
        player_key: None,
        disc_key_position: None,
        titles: Vec::new(),
        from_cache: false,
        cache_saved: None,
        ms: 0,
    };
    if copyright.as_ref().is_some_and(|c| c.protection_code == 0) {
        info!("CSS: Disc ist nicht verschlüsselt – nichts zu tun");
        keys.ms = started.elapsed().as_millis() as u64;
        return Ok(keys);
    }
    // What to blame if the drive refuses: a region mismatch, or an RPC-II drive without region.
    let region_error = rpc.as_ref().and_then(|r| {
        if r.rpc_scheme == "RPC Phase II" && r.type_code == "keine Region gesetzt" {
            warn!("CSS: Laufwerk (RPC-II) hat noch keine Region – es wird die Schlüssel vermutlich verweigern");
            return Some(CssError::DriveRegionUnset { changes_left: r.user_changes_left });
        }
        (!disc_regions.is_empty() && !r.regions.is_empty() && !r.regions.iter().any(|x| disc_regions.contains(x))).then(|| {
            warn!("CSS: Region passt nicht: Laufwerk {:?}, Disc {:?} – das Laufwerk wird die Schlüssel vermutlich verweigern", r.regions, disc_regions);
            CssError::RegionMismatch { disc: disc_regions.clone(), drive: r.regions.clone(), state: r.type_code.to_string(), changes_left: r.user_changes_left }
        })
    });

    // Disc key.
    let session = authenticate(dev)?;
    let mut block = match dev.css_read_disc_key(session.agid) {
        Ok(b) => b,
        Err(e) if is_region_sense(&e) => {
            warn!("CSS: Disc-Key verweigert mit Regions-Fehler ({})", e.hint());
            return Err(region_error.unwrap_or(CssError::Command { step: "Disc-Key lesen", error: e }));
        }
        Err(e) => return Err(CssError::Command { step: "Disc-Key lesen", error: e }),
    };
    if !dev.css_report_asf().map_err(step("ASF abfragen"))? {
        let _ = dev.css_invalidate_agid(session.agid);
        warn!("CSS: ASF=0 nach dem Disc-Key – Laufwerk gibt die Disc nicht frei");
        return Err(region_error.unwrap_or(CssError::AsfNotSet));
    }
    info!("CSS: Disc-Key-Block gelesen, ASF=1 (Laufwerk gibt verschlüsselte Sektoren frei)");
    unshuffle(&mut block, &session.bus_key);
    let t = Instant::now();
    let hit = cipher::decrypt_disc_key(&block).ok_or(CssError::DiscKeyNotDecryptable)?;
    info!(
        "CSS: Disc-Key {} (Player-Key #{} an Position {}, gesucht in {} ms)",
        key_hex(&hit.key),
        hit.player_key,
        hit.position,
        t.elapsed().as_millis()
    );
    keys.disc_key = Some(hit.key);
    keys.player_key = Some(hit.player_key);
    keys.disc_key_position = Some(hit.position);

    if let Some(c) = cache
        && let Some((titles, saved)) = c.load(&hit.key, vobs)
    {
        info!("CSS: {} Title-Keys aus dem Schlüssel-Cache (gespeichert {saved}) – keine Einzelanmeldungen nötig", titles.len());
        for t in &titles {
            match &t.key {
                Some(k) => debug!("CSS: {:14} LBA {:>8}–{:<8} Title-Key {} [{}] (Cache)", t.file, t.start, t.end, key_hex(k), t.flags),
                None => debug!("CSS: {:14} LBA {:>8}–{:<8} ohne Title-Key (Cache)", t.file, t.start, t.end),
            }
        }
        keys.titles = titles;
        keys.from_cache = true;
        keys.cache_saved = Some(saved);
        keys.ms = started.elapsed().as_millis() as u64;
        info!("=== CSS fertig (Cache): {} Title-Keys, {} ms ===", keys.titles.iter().filter(|t| t.key.is_some()).count(), keys.ms);
        return Ok(keys);
    }

    // Title keys: fresh authentication each time, the bus key must belong to the same session.
    let mut sorted: Vec<&VobFile> = vobs.iter().collect();
    sorted.sort_by_key(|v| v.lba);
    for vob in sorted {
        let t = Instant::now();
        let mut entry = TitleKey { file: vob.name.clone(), start: vob.lba, end: vob.lba + vob.sectors, key: None, flags: String::new(), error: None, ms: 0 };
        let mut last_err = None;
        for attempt in 1..=2 {
            match title_key(dev, vob.lba, &hit.key) {
                Ok((key, raw)) => {
                    entry.flags = raw.describe_flags();
                    entry.key = key;
                    last_err = None;
                    break;
                }
                Err(e) if e.is_disconnected() => return Err(e),
                Err(e) => {
                    warn!("CSS: Title-Key {} (LBA {}) Versuch {attempt}: {e}", vob.name, vob.lba);
                    last_err = Some(e.hint());
                }
            }
        }
        entry.error = last_err;
        entry.ms = t.elapsed().as_millis() as u64;
        match (&entry.key, &entry.error) {
            (Some(k), _) => info!("CSS: {:14} LBA {:>8}–{:<8} Title-Key {} [{}] {} ms", entry.file, entry.start, entry.end, key_hex(k), entry.flags, entry.ms),
            (None, None) => info!("CSS: {:14} LBA {:>8}–{:<8} ohne Title-Key (unverschlüsselt) [{}]", entry.file, entry.start, entry.end, entry.flags),
            (None, Some(e)) => warn!("CSS: {:14} LBA {:>8} kein Title-Key: {e}", entry.file, entry.start),
        }
        keys.titles.push(entry);
    }
    let distinct: std::collections::BTreeSet<_> = keys.titles.iter().filter_map(|t| t.key).collect();
    keys.ms = started.elapsed().as_millis() as u64;
    info!(
        "=== CSS fertig: {} Title-Keys ({} verschiedene), {} ohne Schlüssel, {} Fehler, {} ms ===",
        keys.titles.iter().filter(|t| t.key.is_some()).count(),
        distinct.len(),
        keys.titles.iter().filter(|t| t.key.is_none() && t.error.is_none()).count(),
        keys.titles.iter().filter(|t| t.error.is_some()).count(),
        keys.ms
    );
    let failed = keys.titles.iter().filter(|t| t.error.is_some()).count();
    if failed > 0 && failed == keys.titles.len() {
        let last = keys.titles.iter().rev().find_map(|t| t.error.clone()).unwrap_or_default();
        warn!("CSS: alle {failed} Title-Key-Anfragen verweigert");
        return Err(region_error.unwrap_or(CssError::TitleKeysRefused { failed, last }));
    }
    match cache {
        Some(c) if failed == 0 => c.save(&hit.key, vobs, volume, &keys.titles),
        Some(_) => info!("CSS-Schlüssel-Cache: nicht gespeichert, {failed} Title-Keys fehlen"),
        None => {}
    }
    Ok(keys)
}

/// Keys for the inserted disc: cached in the drive until the medium changes, otherwise
/// fetched now. `Ok(None)` = the disc is not CSS-protected.
pub fn ensure_keys<I: UsbIo>(drive: &mut Drive<I>, vobs: &[VobFile], volume: &str) -> Result<Option<std::sync::Arc<CssKeys>>, CssError> {
    if let Some(k) = drive.css_keys() {
        debug!("CSS: Schlüssel aus dieser Disc-Sitzung wiederverwendet ({} Title-Keys)", k.titles.len());
        return Ok(k.scrambled().then_some(k));
    }
    let cache = keycache::global();
    let keys = std::sync::Arc::new(obtain_keys(drive, vobs, cache.as_ref(), volume)?);
    drive.set_css_keys(keys.clone());
    Ok(keys.scrambled().then_some(keys))
}

fn title_key(dev: &mut dyn CssDevice, lba: u32, disc_key: &Key) -> Result<(Option<Key>, RawTitleKey), CssError> {
    let session = authenticate(dev)?;
    let raw = dev.css_report_title_key(session.agid, lba);
    // ASF drops to 0 on a region error (libdvdcss checks it after every title key request).
    let asf = dev.css_report_asf();
    let raw = match raw {
        Ok(r) => r,
        Err(e) => {
            if asf.as_ref().is_ok_and(|a| *a) {
                let _ = dev.css_invalidate_agid(session.agid);
            }
            return Err(CssError::Command { step: "Title-Key lesen", error: e });
        }
    };
    match asf {
        Ok(true) => {}
        Ok(false) => debug!("CSS: ASF=0 nach Title-Key bei LBA {lba} (Titel ohne Schlüssel oder Regionsfehler)"),
        Err(e) => warn!("CSS: ASF nach Title-Key nicht lesbar: {}", e.hint()),
    }
    let mut key = raw.key;
    unshuffle(&mut key, &session.bus_key);
    debug!("CSS: Title-Key LBA {lba}: roh {} → ohne Bus-Key {} [{}]", key_hex(&raw.key), key_hex(&key), raw.describe_flags());
    if key == [0; 5] {
        return Ok((None, raw));
    }
    Ok((Some(cipher::decrypt_title_key(disc_key, &key)), raw))
}

#[cfg(test)]
pub(crate) mod sim {
    //! A drive simulator that plays the drive side of CSS, built from the same ciphers in the
    //! opposite direction — it checks the whole handshake including byte order.

    use super::*;
    use crate::scsi::sense::Sense;

    pub struct SimDrive {
        pub variant: usize,
        pub disc_key: Key,
        /// (start, end, title key) – plain title keys.
        pub titles: Vec<(u32, u32, Key)>,
        agid: Option<u8>,
        host_challenge: Option<[u8; 10]>,
        drive_challenge: [u8; 10],
        key1: Key,
        bus_key: Option<Key>,
        pub asf: bool,
        pub auth_count: usize,
        pub fail_agid_times: usize,
        /// REPORT KEY RPC state bytes (default: RPC-II, region 2, 5 changes left).
        pub rpc: [u8; 8],
        /// Disc key: `Some(ascq)` answers with sense 6F/ascq (region mismatch / reset count).
        pub disc_key_sense: Option<u8>,
        /// Hand out the disc key but leave ASF at 0 (what many drives do on a region mismatch).
        pub keep_asf_off: bool,
        /// Every title key request fails with sense 6F/04.
        pub refuse_titles: bool,
    }

    impl SimDrive {
        pub fn new(disc_key: Key, titles: Vec<(u32, u32, Key)>) -> Self {
            SimDrive {
                variant: 13,
                disc_key,
                titles,
                agid: None,
                host_challenge: None,
                drive_challenge: [0x21, 0x43, 0x65, 0x87, 0xA9, 0xCB, 0xED, 0x0F, 0x31, 0x53],
                key1: [0; 5],
                bus_key: None,
                asf: false,
                auth_count: 0,
                fail_agid_times: 0,
                rpc: [0, 6, 0, 0, 0x45, 0xFD, 1, 0],
                disc_key_sense: None,
                keep_asf_off: false,
                refuse_titles: false,
            }
        }

        fn illegal() -> CmdError {
            Self::copy_protection(0x01)
        }

        fn copy_protection(ascq: u8) -> CmdError {
            CmdError::Check(Sense::parse(&[0x70, 0, 5, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0x6F, ascq, 0, 0, 0, 0]))
        }

        fn check_agid(&self, agid: u8) -> Result<(), CmdError> {
            if self.agid == Some(agid) { Ok(()) } else { Err(Self::illegal()) }
        }

        fn shuffle(&self, data: &mut [u8]) {
            unshuffle(data, &self.bus_key.expect("bus key"));
        }
    }

    impl CssDevice for SimDrive {
        fn css_label(&self) -> String {
            "SimDrive".into()
        }
        fn css_report_agid(&mut self) -> Result<u8, CmdError> {
            if self.fail_agid_times > 0 {
                self.fail_agid_times -= 1;
                return Err(Self::illegal());
            }
            self.agid = Some(2);
            self.bus_key = None;
            Ok(2)
        }
        fn css_invalidate_agid(&mut self, _agid: u8) -> Result<(), CmdError> {
            self.agid = None;
            Ok(())
        }
        fn css_send_challenge(&mut self, agid: u8, challenge: &[u8; 10]) -> Result<(), CmdError> {
            self.check_agid(agid)?;
            let mut c = *challenge;
            c.reverse();
            self.host_challenge = Some(c);
            self.key1 = cipher::crypt_key(0, self.variant, &c);
            Ok(())
        }
        fn css_report_key1(&mut self, agid: u8) -> Result<[u8; 5], CmdError> {
            self.check_agid(agid)?;
            let mut k = self.key1;
            k.reverse();
            Ok(k)
        }
        fn css_report_challenge(&mut self, agid: u8) -> Result<[u8; 10], CmdError> {
            self.check_agid(agid)?;
            let mut c = self.drive_challenge;
            c.reverse();
            Ok(c)
        }
        fn css_send_key2(&mut self, agid: u8, key2: &[u8; 5]) -> Result<(), CmdError> {
            self.check_agid(agid)?;
            let mut k2 = *key2;
            k2.reverse();
            if k2 != cipher::crypt_key(1, self.variant, &self.drive_challenge) {
                return Err(Self::illegal());
            }
            let mut input = [0u8; 10];
            input[..5].copy_from_slice(&self.key1);
            input[5..].copy_from_slice(&k2);
            self.bus_key = Some(cipher::crypt_key(2, self.variant, &input));
            self.auth_count += 1;
            Ok(())
        }
        fn css_read_disc_key(&mut self, agid: u8) -> Result<Vec<u8>, CmdError> {
            self.check_agid(agid)?;
            if self.bus_key.is_none() {
                return Err(Self::illegal());
            }
            if let Some(ascq) = self.disc_key_sense {
                self.agid = None;
                return Err(Self::copy_protection(ascq));
            }
            let mut block = vec![0u8; 2048];
            block[..5].copy_from_slice(&test_util::encrypt_key(0, &self.disc_key, &self.disc_key));
            block[5 * 11..5 * 12].copy_from_slice(&test_util::encrypt_key(0, &cipher::PLAYER_KEYS[5], &self.disc_key));
            self.shuffle(&mut block);
            self.asf = !self.keep_asf_off;
            self.agid = None;
            Ok(block)
        }
        fn css_report_title_key(&mut self, agid: u8, lba: u32) -> Result<RawTitleKey, CmdError> {
            self.check_agid(agid)?;
            if self.bus_key.is_none() {
                return Err(Self::illegal());
            }
            if self.refuse_titles {
                self.agid = None;
                return Err(Self::copy_protection(0x04));
            }
            let plain = self.titles.iter().find(|(s, e, _)| (*s..*e).contains(&lba)).map(|t| t.2);
            let mut key = match plain {
                Some(k) => test_util::encrypt_key(0xff, &self.disc_key, &k),
                None => [0; 5],
            };
            // Also "no key" (zeros) travels bus-key-encrypted; libdvdcss tests for zero after
            // removing the bus key.
            self.shuffle(&mut key);
            self.agid = None;
            Ok(RawTitleKey { flags: if plain.is_some() { 0xC0 } else { 0 }, key })
        }
        fn css_report_asf(&mut self) -> Result<bool, CmdError> {
            Ok(self.asf)
        }
        fn css_copyright(&mut self) -> Result<Option<DvdCopyright>, CmdError> {
            Ok(crate::scsi::mmc::parse_dvd_copyright(&[0, 6, 0, 0, 1, 0xF5, 0, 0]))
        }
        fn css_rpc_state(&mut self) -> Result<Option<RpcState>, CmdError> {
            Ok(crate::scsi::mmc::parse_rpc_state(&self.rpc))
        }
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use super::cipher::Key;
    use super::tables::CSS_TAB1;

    /// Inverse of `cipher::decrypt_key` (CSS_TAB1 is a permutation); lets tests build what a
    /// disc/drive would hold.
    pub fn encrypt_key(invert: u8, key: &Key, plain: &Key) -> Key {
        let k = super::cipher::key_stream_for_tests(invert, key);
        // decrypt_key: first stage a_i from c, second stage r_i from a (see cipher.rs); both
        // chains reference the previous stage's values, so undo them in order.
        let mut inv = [0u8; 256];
        for (i, &v) in CSS_TAB1.iter().enumerate() {
            inv[v as usize] = i as u8;
        }
        let ti = |x: u8| inv[x as usize];
        let mut m = [0u8; 5];
        m[0] = ti(plain[0] ^ k[0]);
        m[1] = ti(plain[1] ^ k[1] ^ m[0]);
        m[2] = ti(plain[2] ^ k[2] ^ m[1]);
        m[3] = ti(plain[3] ^ k[3] ^ m[2]);
        m[4] = ti(plain[4] ^ k[4] ^ m[3]);
        let mut c = [0u8; 5];
        c[0] = ti(m[0] ^ k[0] ^ m[4]);
        c[1] = ti(m[1] ^ k[1] ^ c[0]);
        c[2] = ti(m[2] ^ k[2] ^ c[1]);
        c[3] = ti(m[3] ^ k[3] ^ c[2]);
        c[4] = ti(m[4] ^ k[4] ^ c[3]);
        c
    }
}

#[cfg(test)]
mod tests {
    use super::sim::SimDrive;
    use super::*;

    fn vobs() -> Vec<VobFile> {
        vec![
            VobFile { name: "VIDEO_TS.VOB".into(), lba: 1056, sectors: 100 },
            VobFile { name: "VTS_01_1.VOB".into(), lba: 2000, sectors: 500 },
            VobFile { name: "VTS_01_0.VOB".into(), lba: 1500, sectors: 17 },
        ]
    }

    #[test]
    fn full_handshake_and_keys() {
        let t1 = [0x11, 0x22, 0x33, 0x44, 0x55];
        let t2 = [0xA0, 0xB1, 0xC2, 0xD3, 0xE4];
        let mut sim = SimDrive::new([0x4f, 0x13, 0xa2, 0x77, 0x0c], vec![(1056, 1156, t1), (2000, 2500, t2)]);
        let keys = obtain_keys(&mut sim, &vobs(), None, "TEST").expect("keys");
        assert_eq!(keys.disc_key, Some([0x4f, 0x13, 0xa2, 0x77, 0x0c]));
        assert_eq!(keys.player_key, Some(5));
        assert_eq!(keys.disc_key_position, Some(11));
        assert_eq!(keys.disc_regions, vec![2, 4]);
        // Sorted by LBA; the menu VOB has no key in the simulator.
        let names: Vec<_> = keys.titles.iter().map(|t| t.file.as_str()).collect();
        assert_eq!(names, ["VIDEO_TS.VOB", "VTS_01_0.VOB", "VTS_01_1.VOB"]);
        assert_eq!(keys.titles[0].key, Some(t1));
        assert_eq!(keys.titles[1].key, None);
        assert!(keys.titles[1].error.is_none());
        assert_eq!(keys.titles[2].key, Some(t2));
        // One authentication for the disc key plus one per title.
        assert_eq!(sim.auth_count, 4);
        assert_eq!(keys.title_for(2100).map(|t| t.file.as_str()), Some("VTS_01_1.VOB"));
        assert!(keys.title_for(1300).is_none());
        assert!(keys.title_for(10).is_none());
    }

    fn keyed_sim() -> SimDrive {
        SimDrive::new([0x4f, 0x13, 0xa2, 0x77, 0x0c], vec![(1056, 1156, [0x11, 0x22, 0x33, 0x44, 0x55]), (2000, 2500, [0xA0, 0xB1, 0xC2, 0xD3, 0xE4])])
    }

    fn temp_cache(name: &str) -> keycache::KeyCache {
        let dir = std::env::temp_dir().join(format!("silberling-keycache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        keycache::KeyCache::new(dir)
    }

    #[test]
    fn key_cache_skips_title_authentications() {
        let cache = temp_cache("hit");
        let mut sim = keyed_sim();
        let first = obtain_keys(&mut sim, &vobs(), Some(&cache), "TEST").expect("first");
        assert!(!first.from_cache);
        assert_eq!(sim.auth_count, 4);

        let mut sim = keyed_sim();
        let second = obtain_keys(&mut sim, &vobs(), Some(&cache), "TEST").expect("second");
        assert!(second.from_cache);
        assert!(second.cache_saved.is_some());
        // Only the disc-key authentication – that is what releases the scrambled sectors.
        assert_eq!(sim.auth_count, 1);
        assert!(sim.asf);
        let a: Vec<_> = first.titles.iter().map(|t| (t.file.clone(), t.start, t.end, t.key)).collect();
        let b: Vec<_> = second.titles.iter().map(|t| (t.file.clone(), t.start, t.end, t.key)).collect();
        assert_eq!(a, b);

        // A different layout (re-authored disc with the same disc key) is a miss.
        let mut other = vobs();
        other[1].sectors = 501;
        let mut sim = keyed_sim();
        let third = obtain_keys(&mut sim, &other, Some(&cache), "TEST").expect("third");
        assert!(!third.from_cache);
    }

    #[test]
    fn incomplete_keys_are_not_cached() {
        let cache = temp_cache("partial");
        let mut sim = keyed_sim();
        sim.refuse_titles = true;
        // All refused → error, and nothing saved.
        assert!(obtain_keys(&mut sim, &vobs(), Some(&cache), "TEST").is_err());
        let mut sim = keyed_sim();
        let keys = obtain_keys(&mut sim, &vobs(), Some(&cache), "TEST").expect("keys");
        assert!(!keys.from_cache);
    }

    /// Drive set to region 1 (mask 0xFE), disc for 2 and 4.
    fn region1(sim: &mut SimDrive) {
        sim.rpc = [0, 6, 0, 0, 0x44, 0xFE, 1, 0];
    }

    #[test]
    fn region_mismatch_via_asf() {
        let mut sim = keyed_sim();
        region1(&mut sim);
        sim.keep_asf_off = true;
        match obtain_keys(&mut sim, &vobs(), None, "TEST") {
            Err(CssError::RegionMismatch { disc, drive, changes_left, .. }) => {
                assert_eq!(disc, vec![2, 4]);
                assert_eq!(drive, vec![1]);
                assert_eq!(changes_left, 4);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn region_mismatch_via_sense() {
        let mut sim = keyed_sim();
        region1(&mut sim);
        sim.disc_key_sense = Some(0x04);
        let e = obtain_keys(&mut sim, &vobs(), None, "TEST").unwrap_err();
        assert!(matches!(e, CssError::RegionMismatch { .. }), "{e:?}");
        assert!(e.hint().contains("Falsche Region"), "{}", e.hint());
    }

    #[test]
    fn title_keys_refused_with_matching_region() {
        let mut sim = keyed_sim();
        sim.refuse_titles = true;
        let e = obtain_keys(&mut sim, &vobs(), None, "TEST").unwrap_err();
        assert!(matches!(e, CssError::TitleKeysRefused { failed: 3, .. }), "{e:?}");
    }

    #[test]
    fn unset_rpc2_drive_is_named() {
        let mut sim = keyed_sim();
        sim.rpc = [0, 6, 0, 0, 0x05, 0xFF, 1, 0];
        sim.keep_asf_off = true;
        let e = obtain_keys(&mut sim, &vobs(), None, "TEST").unwrap_err();
        assert!(matches!(e, CssError::DriveRegionUnset { changes_left: 5 }), "{e:?}");
    }

    #[test]
    fn hung_agid_is_released() {
        let mut sim = SimDrive::new([1, 2, 3, 4, 5], vec![]);
        sim.fail_agid_times = 2;
        let s = authenticate(&mut sim).expect("auth");
        assert_eq!(s.agid, 2);
    }

    #[test]
    fn no_agid_at_all() {
        let mut sim = SimDrive::new([1, 2, 3, 4, 5], vec![]);
        sim.fail_agid_times = 10;
        assert!(matches!(authenticate(&mut sim), Err(CssError::NoAgid)));
    }
}

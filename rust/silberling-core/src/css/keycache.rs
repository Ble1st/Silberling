//! Title keys per disc, kept in the app's private storage so the next insertion of the same disc
//! only needs the bus authentication plus the disc key (≈40 ms) instead of one authentication
//! per VOB file (≈2.8 s for 22 VOBs on the test disc).
//!
//! A disc is identified by its disc key plus a fingerprint of the VOB layout (names, LBAs,
//! sizes): the disc key is shared by a pressing, the layout catches re-authored discs. The
//! drive still authenticates every time — that is what makes it release scrambled sectors.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use log::{debug, info, warn};
use serde_json::{Value, json};

use super::cipher::Key;
use super::{TitleKey, VobFile, key_hex};

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Called once from Kotlin (`files/css-keys`).
pub fn set_dir(dir: &Path) {
    if let Err(e) = std::fs::create_dir_all(dir) {
        warn!("CSS-Schlüssel-Cache: Verzeichnis {} nicht anlegbar: {e}", dir.display());
        return;
    }
    if DIR.set(dir.to_path_buf()).is_ok() {
        info!("CSS-Schlüssel-Cache: {}", dir.display());
    }
}

pub fn global() -> Option<KeyCache> {
    DIR.get().map(|d| KeyCache { dir: d.clone() })
}

#[derive(Debug, Clone)]
pub struct KeyCache {
    dir: PathBuf,
}

/// FNV-1a over the VOB layout, sorted by LBA.
pub fn layout_fingerprint(vobs: &[VobFile]) -> u64 {
    let mut sorted: Vec<&VobFile> = vobs.iter().collect();
    sorted.sort_by_key(|v| v.lba);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in sorted {
        for b in v.name.bytes().chain(v.lba.to_be_bytes()).chain(v.sectors.to_be_bytes()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

fn parse_key(s: &str) -> Option<Key> {
    let bytes: Vec<u8> = s.split(':').filter_map(|p| u8::from_str_radix(p, 16).ok()).collect();
    bytes.try_into().ok()
}

impl KeyCache {
    pub fn new(dir: PathBuf) -> Self {
        KeyCache { dir }
    }

    fn path(&self, disc_key: &Key, fingerprint: u64) -> PathBuf {
        let k: String = disc_key.iter().map(|b| format!("{b:02x}")).collect();
        self.dir.join(format!("{k}-{fingerprint:016x}.json"))
    }

    /// Title keys saved for this disc, or None (miss, unreadable, or not matching the layout).
    pub fn load(&self, disc_key: &Key, vobs: &[VobFile]) -> Option<(Vec<TitleKey>, String)> {
        let fp = layout_fingerprint(vobs);
        let path = self.path(disc_key, fp);
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                debug!("CSS-Schlüssel-Cache: kein Eintrag {} ({e})", path.display());
                return None;
            }
        };
        let v: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                warn!("CSS-Schlüssel-Cache: {} unlesbar ({e}) – wird ignoriert", path.display());
                return None;
            }
        };
        let titles: Option<Vec<TitleKey>> = v["titles"].as_array().map(|a| {
            a.iter()
                .map(|t| TitleKey {
                    file: t["file"].as_str().unwrap_or_default().to_string(),
                    start: t["start"].as_u64().unwrap_or(0) as u32,
                    end: t["end"].as_u64().unwrap_or(0) as u32,
                    key: t["key"].as_str().and_then(parse_key),
                    flags: t["flags"].as_str().unwrap_or_default().to_string(),
                    error: None,
                    ms: 0,
                })
                .collect()
        });
        let titles = titles?;
        // The layout must match exactly, entry by entry.
        let mut sorted: Vec<&VobFile> = vobs.iter().collect();
        sorted.sort_by_key(|v| v.lba);
        let same = titles.len() == sorted.len() && titles.iter().zip(&sorted).all(|(t, v)| t.file == v.name && t.start == v.lba && t.end == v.lba + v.sectors);
        if !same {
            warn!("CSS-Schlüssel-Cache: {} passt nicht zur VOB-Liste – wird ignoriert", path.display());
            return None;
        }
        let saved = v["saved"].as_str().unwrap_or("?").to_string();
        Some((titles, saved))
    }

    pub fn save(&self, disc_key: &Key, vobs: &[VobFile], volume: &str, titles: &[TitleKey]) {
        let fp = layout_fingerprint(vobs);
        let path = self.path(disc_key, fp);
        let doc = json!({
            "version": 1,
            "volume": volume,
            "saved": crate::logging::now_string(),
            "disc_key": key_hex(disc_key),
            "titles": titles.iter().map(|t| json!({
                "file": t.file, "start": t.start, "end": t.end,
                "key": t.key.map(|k| key_hex(&k)), "flags": t.flags,
            })).collect::<Vec<_>>(),
        });
        let tmp = path.with_extension("tmp");
        let result = std::fs::write(&tmp, doc.to_string()).and_then(|()| std::fs::rename(&tmp, &path));
        match result {
            Ok(()) => info!("CSS-Schlüssel-Cache: {} Title-Keys für „{volume}“ gespeichert ({})", titles.len(), path.display()),
            Err(e) => warn!("CSS-Schlüssel-Cache: Speichern nach {} fehlgeschlagen: {e}", path.display()),
        }
    }
}

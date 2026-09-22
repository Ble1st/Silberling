//! The disc as a seekable byte stream for the player (PLAN.md decision 2): Kotlin exposes it to
//! libVLC as a proxy file descriptor, VLC's own dvdnav reads it like an ISO file.
//!
//! - Reads in blocks of [BLOCK_SECTORS] sectors, kept in an LRU cache.
//! - A read-ahead thread keeps up to [AHEAD_BLOCKS] blocks in front of the last read position,
//!   so VLC's demuxer rarely waits for the drive (drive ≈ 2 MiB/s, DVD video ≤ 1.3 MiB/s).
//! - CSS-scrambled sectors are decrypted with the disc's title keys and their scrambling bits
//!   cleared, so VLC's libdvdcss sees an unscrambled disc and leaves the data alone.
//! - Unreadable sectors (scratches) are delivered as zeros after one retry instead of aborting
//!   playback; only a disconnect ends the stream.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use log::{debug, info, trace, warn};
use serde::Serialize;

use crate::css::CssKeys;
use crate::source::css::{CssStats, descramble};
use crate::source::{BadSectors, ReadError, SECTOR, SectorSource};

pub type SharedSource = Arc<Mutex<dyn SectorSource + Send>>;

pub const BLOCK_SECTORS: u32 = 32;
const BLOCK_BYTES: usize = BLOCK_SECTORS as usize * SECTOR;
/// 16 MiB of cache.
const CACHE_BLOCKS: usize = 256;
/// 3 MiB ahead ≈ 20 s of typical DVD video at the drive's pace.
const AHEAD_BLOCKS: u32 = 48;
const STATS_EVERY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default, Serialize)]
pub struct StreamStats {
    pub reads: u64,
    pub bytes: u64,
    pub cache_hits: u64,
    /// Blocks VLC had to wait for (not prefetched in time).
    pub stalls: u64,
    pub stall_ms: f64,
    pub max_stall_ms: f64,
    pub prefetched: u64,
    pub prefetch_ms: f64,
    pub read_errors: u64,
    pub zero_filled_sectors: u64,
    /// Which sectors were lost, as ranges (Phase 6.3).
    pub bad: BadSectors,
    pub seeks: u64,
    pub css: CssStats,
    pub ahead_blocks: u32,
    /// Blocks currently held in the cache, and the cap they are held to (Phase 6.6).
    pub cached_blocks: usize,
    pub cache_limit: usize,
    pub trims: u64,
}

enum Slot {
    Ready(Arc<Vec<u8>>),
    /// Someone is reading it; wait on the condvar.
    Loading,
}

struct State {
    blocks: HashMap<u32, Slot>,
    lru: VecDeque<u32>,
    /// Block of the last read; the read-ahead works from here.
    position: Option<u32>,
    closed: bool,
    /// Set by a disconnect: every further read fails.
    dead: Option<ReadError>,
    /// Current cap on cached blocks; [trim] lowers it when Android asks for memory back.
    cache_limit: usize,
    stats: StreamStats,
    window_bytes: u64,
    window_started: Instant,
    last_stats: Instant,
}

struct Shared {
    label: String,
    source: SharedSource,
    keys: Option<Arc<CssKeys>>,
    total_sectors: u64,
    state: Mutex<State>,
    changed: Condvar,
}

pub struct DiscStream {
    shared: Arc<Shared>,
    prefetcher: Option<JoinHandle<()>>,
}

impl DiscStream {
    pub fn open(label: &str, source: SharedSource, keys: Option<Arc<CssKeys>>, total_sectors: u64) -> DiscStream {
        info!(
            "Wiedergabe-Stream „{label}“: {total_sectors} Sektoren ({:.2} GiB), CSS {}, Block {} KiB, Cache {} MiB, Vorlesen {} MiB",
            total_sectors as f64 * SECTOR as f64 / 1_073_741_824.0,
            if keys.as_ref().is_some_and(|k| k.scrambled()) { "an" } else { "aus" },
            BLOCK_BYTES / 1024,
            CACHE_BLOCKS * BLOCK_BYTES / 1_048_576,
            AHEAD_BLOCKS as usize * BLOCK_BYTES / 1_048_576
        );
        let shared = Arc::new(Shared {
            label: label.to_string(),
            source,
            keys,
            total_sectors,
            state: Mutex::new(State {
                blocks: HashMap::new(),
                lru: VecDeque::new(),
                position: None,
                closed: false,
                dead: None,
                cache_limit: CACHE_BLOCKS,
                stats: StreamStats::default(),
                window_bytes: 0,
                window_started: Instant::now(),
                last_stats: Instant::now(),
            }),
            changed: Condvar::new(),
        });
        let worker = shared.clone();
        let prefetcher = std::thread::Builder::new()
            .name("disc-vorlesen".into())
            .spawn(move || prefetch_loop(worker))
            .map_err(|e| warn!("Vorlese-Thread nicht startbar: {e} – Wiedergabe ohne Vorlesen"))
            .ok();
        DiscStream { shared, prefetcher }
    }

    pub fn size_bytes(&self) -> u64 {
        self.shared.total_sectors * SECTOR as u64
    }

    pub fn stats(&self) -> StreamStats {
        let st = self.shared.lock();
        let mut s = st.stats.clone();
        s.ahead_blocks = ahead(&st);
        s.cached_blocks = st.blocks.len();
        s.cache_limit = st.cache_limit;
        s
    }

    /// Android wants memory back (Phase 6.6). `keep_mib` is the budget the cache may still use;
    /// everything above it is dropped, except the read-ahead window, without which playback
    /// would stutter — so the floor is [AHEAD_BLOCKS] + 1 blocks (≈ 3 MiB).
    pub fn trim(&self, keep_mib: usize, why: &str) {
        // The block being read plus its whole read-ahead window: below that, playback stutters.
        let floor = AHEAD_BLOCKS as usize + 2;
        let want = (keep_mib * 1_048_576 / BLOCK_BYTES).max(floor);
        let mut st = self.shared.lock();
        let before = st.blocks.len();
        let before_limit = st.cache_limit;
        st.cache_limit = want.min(CACHE_BLOCKS);
        evict(&mut st);
        st.stats.trims += 1;
        info!(
            "Blockcache verkleinert ({why}): Grenze {before_limit} → {} Blöcke, {before} → {} Blöcke gehalten ({:.1} → {:.1} MiB)",
            st.cache_limit,
            st.blocks.len(),
            before as f64 * BLOCK_BYTES as f64 / 1_048_576.0,
            st.blocks.len() as f64 * BLOCK_BYTES as f64 / 1_048_576.0
        );
    }

    /// Fills `out` from byte `offset`; returns the number of bytes (short only at the end).
    pub fn read_at(&self, offset: u64, out: &mut [u8]) -> Result<usize, ReadError> {
        let size = self.size_bytes();
        if offset >= size {
            return Ok(0);
        }
        let len = out.len().min((size - offset) as usize);
        let started = Instant::now();
        let mut done = 0;
        while done < len {
            let pos = offset + done as u64;
            let block = (pos / BLOCK_BYTES as u64) as u32;
            let within = (pos % BLOCK_BYTES as u64) as usize;
            let data = self.shared.block(block, true)?;
            let n = (len - done).min(data.len().saturating_sub(within));
            if n == 0 {
                break;
            }
            out[done..done + n].copy_from_slice(&data[within..within + n]);
            done += n;
        }
        let mut st = self.shared.lock();
        st.stats.reads += 1;
        st.stats.bytes += done as u64;
        st.window_bytes += done as u64;
        trace!("Stream-Lesen {offset}+{} → {done} B in {:.2} ms", out.len(), started.elapsed().as_secs_f64() * 1000.0);
        if st.last_stats.elapsed() >= STATS_EVERY {
            let secs = st.window_started.elapsed().as_secs_f64();
            let ahead = ahead(&st);
            info!(
                "Wiedergabe „{}“: {:.2} MiB/s an VLC, Vorrat {} Blöcke ({:.1} MiB), Treffer {}/{} Blöcke, Aussetzer {} ({:.0} ms, max {:.0} ms), vorgelesen {}, Lesefehler {}, CSS entschlüsselt {}, Cache {}/{} Blöcke, verlorene Sektoren {}",
                self.shared.label,
                st.window_bytes as f64 / 1_048_576.0 / secs.max(0.001),
                ahead,
                ahead as f64 * BLOCK_BYTES as f64 / 1_048_576.0,
                st.stats.cache_hits,
                st.stats.cache_hits + st.stats.stalls,
                st.stats.stalls,
                st.stats.stall_ms,
                st.stats.max_stall_ms,
                st.stats.prefetched,
                st.stats.read_errors,
                st.stats.css.descrambled,
                st.blocks.len(),
                st.cache_limit,
                st.stats.bad.describe()
            );
            st.window_bytes = 0;
            st.window_started = Instant::now();
            st.last_stats = Instant::now();
        }
        Ok(done)
    }

    pub fn close(&mut self) {
        {
            let mut st = self.shared.lock();
            st.closed = true;
            info!("Wiedergabe-Stream „{}“ geschlossen: {:?}", self.shared.label, st.stats);
        }
        self.shared.changed.notify_all();
        if let Some(t) = self.prefetcher.take() {
            let _ = t.join();
        }
    }
}

impl Drop for DiscStream {
    fn drop(&mut self) {
        if self.prefetcher.is_some() {
            self.close();
        }
    }
}

/// Blocks cached in a row after the current position.
fn ahead(st: &State) -> u32 {
    let Some(p) = st.position else { return 0 };
    (1..=AHEAD_BLOCKS).take_while(|i| matches!(st.blocks.get(&(p + i)), Some(Slot::Ready(_)))).count() as u32
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn block_count(&self) -> u32 {
        self.total_sectors.div_ceil(BLOCK_SECTORS as u64) as u32
    }

    /// Returns block `b`, from the cache or read now. `foreground` = VLC is waiting for it.
    fn block(&self, b: u32, foreground: bool) -> Result<Arc<Vec<u8>>, ReadError> {
        let wait_started = Instant::now();
        let mut st = self.lock();
        if foreground {
            if let Some(p) = st.position
                && b != p
                && b != p + 1
            {
                st.stats.seeks += 1;
                debug!("Stream: Sprung von Block {p} nach {b} (Sektor {})", b * BLOCK_SECTORS);
            }
            st.position = Some(b);
            self.changed.notify_all();
        }
        let mut counted = false;
        loop {
            if let Some(e) = &st.dead {
                return Err(e.clone());
            }
            match st.blocks.get(&b) {
                Some(Slot::Ready(data)) => {
                    let data = data.clone();
                    touch(&mut st, b);
                    if foreground && !counted {
                        st.stats.cache_hits += 1;
                    }
                    return Ok(data);
                }
                Some(Slot::Loading) => {
                    if foreground && !counted {
                        counted = true;
                        st.stats.stalls += 1;
                    }
                    st = self.changed.wait(st).unwrap_or_else(|p| p.into_inner());
                    if foreground && matches!(st.blocks.get(&b), Some(Slot::Ready(_))) {
                        let ms = wait_started.elapsed().as_secs_f64() * 1000.0;
                        st.stats.stall_ms += ms;
                        st.stats.max_stall_ms = st.stats.max_stall_ms.max(ms);
                        if ms > 200.0 {
                            info!("Stream: VLC wartete {ms:.0} ms auf Block {b} (Vorlesen lief schon)");
                        }
                    }
                }
                None => {
                    st.blocks.insert(b, Slot::Loading);
                    drop(st);
                    let t = Instant::now();
                    let result = self.load(b);
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    st = self.lock();
                    match result {
                        Ok(data) => {
                            let data = Arc::new(data);
                            st.blocks.insert(b, Slot::Ready(data.clone()));
                            touch(&mut st, b);
                            evict(&mut st);
                            if foreground {
                                st.stats.stalls += 1;
                                st.stats.stall_ms += ms;
                                st.stats.max_stall_ms = st.stats.max_stall_ms.max(ms);
                                if ms > 200.0 {
                                    info!("Stream: Block {b} (Sektor {}) direkt gelesen, VLC wartete {ms:.0} ms", b * BLOCK_SECTORS);
                                }
                            } else {
                                st.stats.prefetched += 1;
                                st.stats.prefetch_ms += ms;
                            }
                            self.changed.notify_all();
                            return Ok(data);
                        }
                        Err(e) => {
                            st.blocks.remove(&b);
                            if e == ReadError::Disconnected {
                                warn!("Stream „{}“: Laufwerk getrennt – Wiedergabe endet", self.label);
                                st.dead = Some(e.clone());
                            }
                            self.changed.notify_all();
                            return Err(e);
                        }
                    }
                }
            }
        }
    }

    /// Reads and decrypts one block; bad sectors become zeros (after one retry per sector).
    fn load(&self, b: u32) -> Result<Vec<u8>, ReadError> {
        let lba = b * BLOCK_SECTORS;
        let count = (self.total_sectors - lba as u64).min(BLOCK_SECTORS as u64) as u32;
        let mut data = vec![0u8; count as usize * SECTOR];
        let result = {
            let mut src = self.source.lock().unwrap_or_else(|p| p.into_inner());
            match src.read(lba, count, &mut data) {
                Ok(()) => Ok(()),
                Err(e @ (ReadError::Disconnected | ReadError::NotReady { .. })) => Err(e),
                Err(e) => {
                    warn!("Stream: Block {b} (Sektor {lba}+{count}) nicht lesbar: {e} – lese einzeln mit Rettungsleiter");
                    let started = Instant::now();
                    let mut zeroed = 0;
                    let mut lost = Vec::new();
                    for i in 0..count {
                        let s = &mut data[i as usize * SECTOR..(i as usize + 1) * SECTOR];
                        match src.read_recovering(lba + i, s) {
                            Ok(()) => {}
                            Err(ReadError::Disconnected) => return Err(ReadError::Disconnected),
                            Err(e) => {
                                s.fill(0);
                                zeroed += 1;
                                lost.push(lba + i);
                                debug!("Stream: Sektor {} → Nullen ({e})", lba + i);
                            }
                        }
                    }
                    let mut st = self.lock();
                    st.stats.read_errors += 1;
                    st.stats.zero_filled_sectors += zeroed;
                    for &s in &lost {
                        st.stats.bad.add(s);
                    }
                    if zeroed > 0 {
                        warn!(
                            "Stream: {zeroed} von {count} Sektoren ab {lba} unlesbar, als Nullen geliefert ({:.0} ms für den Block). \
                             Verloren insgesamt: {}",
                            started.elapsed().as_secs_f64() * 1000.0,
                            st.stats.bad.describe()
                        );
                    } else {
                        info!(
                            "Stream: Block {b} einzeln vollständig gerettet ({count} Sektoren, {:.0} ms)",
                            started.elapsed().as_secs_f64() * 1000.0
                        );
                    }
                    Ok(())
                }
            }
        };
        result?;
        if let Some(keys) = &self.keys
            && keys.scrambled()
        {
            let mut css = CssStats::default();
            descramble(keys, lba, &mut data, &mut css);
            let mut st = self.lock();
            let s = &mut st.stats.css;
            s.sectors += css.sectors;
            s.descrambled += css.descrambled;
            s.no_key += css.no_key;
            s.decrypt_ms += css.decrypt_ms;
            if s.first_no_key.is_none() {
                s.first_no_key = css.first_no_key;
            }
        }
        Ok(data)
    }
}

fn touch(st: &mut State, b: u32) {
    if let Some(i) = st.lru.iter().position(|&x| x == b) {
        st.lru.remove(i);
    }
    st.lru.push_back(b);
}

fn evict(st: &mut State) {
    while st.lru.len() > st.cache_limit {
        // Never evict what lies directly ahead of the reader.
        let keep = |b: u32| st.position.is_some_and(|p| b > p && b <= p + AHEAD_BLOCKS);
        let Some(i) = st.lru.iter().position(|&b| !keep(b)) else { break };
        if let Some(b) = st.lru.remove(i) {
            st.blocks.remove(&b);
        }
    }
}

fn prefetch_loop(shared: Arc<Shared>) {
    debug!("Vorlese-Thread für „{}“ läuft", shared.label);
    let blocks = shared.block_count();
    let mut backoff = Duration::ZERO;
    loop {
        let next = {
            let mut st = shared.lock();
            loop {
                if st.closed || st.dead.is_some() {
                    debug!("Vorlese-Thread für „{}“ endet", shared.label);
                    return;
                }
                let want = st.position.and_then(|p| (p + 1..=(p + AHEAD_BLOCKS).min(blocks.saturating_sub(1))).find(|b| !st.blocks.contains_key(b)));
                match want {
                    Some(b) if backoff.is_zero() => break b,
                    _ => {
                        let timeout = if backoff.is_zero() { Duration::from_secs(1) } else { backoff };
                        st = shared.changed.wait_timeout(st, timeout).unwrap_or_else(|p| p.into_inner()).0;
                        backoff = Duration::ZERO;
                    }
                }
            }
        };
        if let Err(e) = shared.block(next, false) {
            warn!("Vorlesen von Block {next} fehlgeschlagen: {e} – Pause 1 s");
            backoff = Duration::from_secs(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::mem::MemSource;

    fn stream(sectors: usize) -> DiscStream {
        let data: Vec<u8> = (0..sectors * SECTOR).map(|i| (i / SECTOR) as u8 ^ (i % 251) as u8).collect();
        let src: SharedSource = Arc::new(Mutex::new(MemSource::new(data)));
        DiscStream::open("test", src, None, sectors as u64)
    }

    fn expected(sectors: usize, offset: usize, len: usize) -> Vec<u8> {
        let data: Vec<u8> = (0..sectors * SECTOR).map(|i| (i / SECTOR) as u8 ^ (i % 251) as u8).collect();
        data[offset..(offset + len).min(data.len())].to_vec()
    }

    #[test]
    fn reads_across_blocks_and_end() {
        let mut s = stream(100);
        let mut buf = vec![0u8; 150_000];
        let n = s.read_at(40_000, &mut buf).unwrap();
        assert_eq!(n, 150_000);
        assert_eq!(buf, expected(100, 40_000, 150_000));
        // Last bytes: short read at the end of the image.
        let size = 100 * SECTOR as u64;
        let n = s.read_at(size - 1000, &mut buf).unwrap();
        assert_eq!(n, 1000);
        assert_eq!(buf[..1000], expected(100, size as usize - 1000, 1000)[..]);
        assert_eq!(s.read_at(size, &mut buf).unwrap(), 0);
        s.close();
    }

    #[test]
    fn prefetch_runs_ahead() {
        let mut s = stream(3000);
        let mut buf = vec![0u8; 4096];
        s.read_at(0, &mut buf).unwrap();
        let t = Instant::now();
        while s.stats().ahead_blocks < AHEAD_BLOCKS && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(s.stats().ahead_blocks, AHEAD_BLOCKS);
        // Sequential reads now hit the cache.
        for i in 1..20u64 {
            s.read_at(i * BLOCK_BYTES as u64, &mut buf).unwrap();
        }
        let st = s.stats();
        assert!(st.cache_hits >= 19, "{st:?}");
        s.close();
    }

    #[test]
    fn scrambled_refusal_becomes_zeros() {
        let data = vec![0xAAu8; 64 * SECTOR];
        let mut mem = MemSource::new(data);
        mem.scrambled.insert(40);
        let src: SharedSource = Arc::new(Mutex::new(mem));
        let mut s = DiscStream::open("test", src, None, 64);
        let mut buf = vec![0u8; SECTOR * 3];
        s.read_at(39 * SECTOR as u64, &mut buf).unwrap();
        assert!(buf[..SECTOR].iter().all(|&b| b == 0xAA));
        assert!(buf[SECTOR..2 * SECTOR].iter().all(|&b| b == 0));
        assert!(buf[2 * SECTOR..].iter().all(|&b| b == 0xAA));
        assert_eq!(s.stats().zero_filled_sectors, 1);
        s.close();
    }

    #[test]
    fn scratched_sector_is_zero_filled_and_named() {
        let mut mem = MemSource::new(vec![0xAAu8; 64 * SECTOR]);
        mem.failing.insert(40, u32::MAX);
        let src: SharedSource = Arc::new(Mutex::new(mem));
        let mut s = DiscStream::open("test", src, None, 64);
        let mut buf = vec![0u8; SECTOR * 3];
        s.read_at(39 * SECTOR as u64, &mut buf).unwrap();
        assert!(buf[..SECTOR].iter().all(|&b| b == 0xAA), "Nachbar vor dem Kratzer bleibt lesbar");
        assert!(buf[SECTOR..2 * SECTOR].iter().all(|&b| b == 0), "der Kratzer kommt als Nullen");
        assert!(buf[2 * SECTOR..].iter().all(|&b| b == 0xAA), "Nachbar dahinter bleibt lesbar");
        let st = s.stats();
        assert_eq!(st.zero_filled_sectors, 1);
        assert_eq!(st.bad.ranges, vec![(40, 1)]);
        assert_eq!(st.bad.describe(), "1 Sektoren: 40");
        s.close();
    }

    #[test]
    fn trim_shrinks_the_cache_but_keeps_the_read_ahead() {
        let mut s = stream(4000);
        let mut buf = vec![0u8; 4096];
        // Fill the cache well past the trim target.
        for i in 0..100u64 {
            s.read_at(i * BLOCK_BYTES as u64, &mut buf).unwrap();
        }
        assert!(s.stats().cached_blocks > AHEAD_BLOCKS as usize, "{:?}", s.stats());
        let before = s.stats().cached_blocks;
        s.trim(1, "Test");
        let st = s.stats();
        assert_eq!(st.cache_limit, AHEAD_BLOCKS as usize + 2, "unter den Vorrat wird nie getrimmt");
        assert!(st.cached_blocks < before, "{before} → {st:?}");
        // The read-ahead window is never evicted, so the floor may stand one block above the cap.
        assert!(st.cached_blocks <= st.cache_limit + 1, "{st:?}");
        assert_eq!(st.trims, 1);
        // Playback still works afterwards.
        s.read_at(0, &mut buf).unwrap();
        assert_eq!(buf[..10], expected(4000, 0, 10)[..]);
        s.close();
    }
}

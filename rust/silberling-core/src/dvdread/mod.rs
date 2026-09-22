//! libdvdread (pinned C, see `third_party/libdvdread/PINNED.md`) on top of our [SectorSource]:
//! the stream callbacks are Rust and read through the block cache, libdvdread's logger goes into
//! our log, and [analyze] turns the IFO tables into a [DiscInfo] (titles, chapters, lengths,
//! languages, menus) plus a full IFO dump (`ifo_print`, captured from stdout) in the session log.
//!
//! libdvdread keeps process-global state (the dlopen'ed libdvdcss function pointers), so all
//! use goes through one lock. No libdvdcss is involved: the dlopen of "libdvdcss.so.2" fails in
//! the APK and libdvdread reads plain sectors through our callbacks — IFOs and NAV packs are
//! never scrambled.

pub mod ffi;
mod model;
#[cfg(test)]
pub(crate) mod ifo_writer;

use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::time::Instant;

use log::{debug, info, warn};

pub use model::*;

use crate::source::cache::CachedSource;
use crate::source::{ReadError, SECTOR, SectorSource};

/// libdvdread's logger callback, declared by hand: the `va_list` arrives as a plain pointer on
/// both of our ABIs (x86_64: the array decays; AAPCS64: the 32-byte struct is passed by
/// reference) and goes straight on to `vsnprintf`.
#[repr(C)]
pub struct dvd_logger_cb {
    pub pf_log: Option<unsafe extern "C" fn(*mut c_void, ffi::dvd_logger_level_t, *const c_char, *mut c_void)>,
}

unsafe extern "C" {
    #[link_name = "vsnprintf"]
    fn vsnprintf_ptr(buf: *mut c_char, size: usize, fmt: *const c_char, ap: *mut c_void) -> c_int;
}

static LOCK: Mutex<()> = Mutex::new(());

/// Offset of the PCI payload inside a NAV pack: pack header (14) + system header (24) +
/// PES header (6) + substream id (1).
const PCI_OFFSET: usize = 0x2D;

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct IoStats {
    pub seeks: u64,
    pub reads: u64,
    pub bytes: u64,
    pub errors: u64,
    pub read_ms: f64,
}

struct StreamCtx<'s, 'a> {
    src: &'s mut CachedSource<'a>,
    pos: u64,
    size: u64,
    io: IoStats,
    last_error: Option<ReadError>,
    scratch: Vec<u8>,
    /// Read past the block cache (single NAV packs in scrambled menu VOBs).
    direct: bool,
}

unsafe extern "C" fn cb_seek(p: *mut c_void, pos: u64) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `p` is the StreamCtx handed to DVDOpenStream2, alive until DVDClose.
        let ctx = unsafe { &mut *(p as *mut StreamCtx) };
        ctx.io.seeks += 1;
        if ctx.size > 0 && pos > ctx.size {
            warn!("dvdread: Suchen hinter das Ende ({pos} > {} B)", ctx.size);
            return -1;
        }
        ctx.pos = pos;
        0
    }))
    .unwrap_or(-1)
}

unsafe extern "C" fn cb_read(p: *mut c_void, buf: *mut c_void, len: c_int) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: as in cb_seek; `buf` has room for `len` bytes (libdvdread's contract).
        let ctx = unsafe { &mut *(p as *mut StreamCtx) };
        if len <= 0 {
            return 0;
        }
        let started = Instant::now();
        let want = (len as u64).min(64 * SECTOR as u64).min(ctx.size.saturating_sub(ctx.pos)) as usize;
        if want == 0 {
            return 0;
        }
        let first = ctx.pos / SECTOR as u64;
        let skip = (ctx.pos % SECTOR as u64) as usize;
        let sectors = (skip + want).div_ceil(SECTOR) as u32;
        ctx.scratch.resize(sectors as usize * SECTOR, 0);
        let result = if ctx.direct {
            ctx.src.read_uncached(first as u32, sectors, &mut ctx.scratch)
        } else {
            ctx.src.read(first as u32, sectors, &mut ctx.scratch)
        };
        ctx.io.read_ms += started.elapsed().as_secs_f64() * 1000.0;
        match result {
            Ok(()) => {
                // SAFETY: want <= len.
                let out = unsafe { std::slice::from_raw_parts_mut(buf as *mut u8, want) };
                out.copy_from_slice(&ctx.scratch[skip..skip + want]);
                ctx.pos += want as u64;
                ctx.io.reads += 1;
                ctx.io.bytes += want as u64;
                want as c_int
            }
            Err(e) => {
                ctx.io.errors += 1;
                warn!("dvdread: Lesen bei Sektor {first}+{sectors} fehlgeschlagen: {e}");
                ctx.last_error = Some(e);
                -1
            }
        }
    }))
    .unwrap_or(-1)
}

unsafe extern "C" fn cb_log(_p: *mut c_void, level: ffi::dvd_logger_level_t, fmt: *const c_char, ap: *mut c_void) {
    let mut buf = [0 as c_char; 1024];
    // SAFETY: fmt/ap come straight from libdvdread's own vsnprintf-style call.
    let n = unsafe { vsnprintf_ptr(buf.as_mut_ptr(), buf.len(), fmt, ap) };
    if n < 0 {
        return;
    }
    // SAFETY: vsnprintf NUL-terminates within buf.
    let msg = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_string_lossy();
    let msg = msg.trim_end();
    match level {
        ffi::DVD_LOGGER_LEVEL_ERROR | ffi::DVD_LOGGER_LEVEL_WARN => warn!(target: "dvdread::lib", "{msg}"),
        ffi::DVD_LOGGER_LEVEL_INFO => info!(target: "dvdread::lib", "{msg}"),
        _ => debug!(target: "dvdread::lib", "{msg}"),
    }
}

/// An open libdvdread reader over a cached sector source. Not `Send`: used and closed on the
/// calling thread while [LOCK] is held.
pub struct Reader<'s, 'a> {
    dvd: *mut ffi::dvd_reader_t,
    // Boxed so the addresses handed to C stay put; dropped after DVDClose.
    ctx: Box<StreamCtx<'s, 'a>>,
    _cb: Box<ffi::dvd_reader_stream_cb>,
    _logger: Box<dvd_logger_cb>,
}

impl<'s, 'a> Reader<'s, 'a> {
    fn open(src: &'s mut CachedSource<'a>) -> Result<Self, (String, bool)> {
        let size = src.sector_count() * SECTOR as u64;
        let mut ctx = Box::new(StreamCtx { src, pos: 0, size, io: IoStats::default(), last_error: None, scratch: Vec::new(), direct: false });
        let mut cb = Box::new(ffi::dvd_reader_stream_cb { pf_seek: Some(cb_seek), pf_read: Some(cb_read), pf_readv: None });
        let logger = Box::new(dvd_logger_cb { pf_log: Some(cb_log) });
        let ctx_ptr = &mut *ctx as *mut StreamCtx as *mut c_void;
        // SAFETY: all three pointers outlive the reader (owned by it, closed in Drop first).
        let dvd = unsafe { ffi::DVDOpenStream2(ctx_ptr, &*logger, &mut *cb) };
        if dvd.is_null() {
            let why = ctx.last_error.as_ref().map(|e| e.hint()).unwrap_or_else(|| "libdvdread erkennt kein DVD-Dateisystem".into());
            return Err((why, ctx.last_error == Some(ReadError::Disconnected)));
        }
        Ok(Reader { dvd, ctx, _cb: cb, _logger: logger })
    }

    fn disc_id(&mut self) -> Option<String> {
        let mut id = [0u8; 16];
        // SAFETY: dvd is open, id has the 16 bytes DVDDiscID writes.
        let r = unsafe { ffi::DVDDiscID(self.dvd, id.as_mut_ptr()) };
        (r == 0).then(|| id.iter().map(|b| format!("{b:02x}")).collect())
    }

    fn volume_info(&mut self) -> Option<(String, String)> {
        let mut name = [0 as c_char; 33];
        let mut set = [0u8; 128];
        // SAFETY: buffer sizes passed along.
        let r = unsafe { ffi::DVDUDFVolumeInfo(self.dvd, name.as_mut_ptr(), name.len() as u32, set.as_mut_ptr(), set.len() as u32) };
        if r != 0 {
            return None;
        }
        // SAFETY: NUL-terminated by libdvdread (buffer zero-initialised, len - 1 max).
        let name = unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy().trim().to_string();
        // A dstring: compression id first, then the characters.
        let set: String = set.iter().skip(1).take(31).take_while(|&&b| b != 0).map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' }).collect();
        Some((name, set.trim().to_string()))
    }

    fn ifo(&mut self, title_set: i32) -> Option<Ifo> {
        // SAFETY: dvd is open.
        let h = unsafe { ffi::ifoOpen(self.dvd, title_set) };
        (!h.is_null()).then_some(Ifo { h })
    }

    /// Reads the NAV pack at `sector` (relative to the menu VOB of `title_set`, 0 = VMGM) and
    /// returns its PCI, or why not.
    fn menu_pci(&mut self, title_set: i32, sector: u32) -> Result<Box<ffi::pci_t>, String> {
        // SAFETY: dvd open; file closed below.
        let file = unsafe { ffi::DVDOpenFile(self.dvd, title_set, ffi::DVD_READ_MENU_VOBS) };
        if file.is_null() {
            return Err("Menü-VOB nicht zu öffnen".into());
        }
        let mut buf = vec![0u8; SECTOR];
        // The NAV pack itself is clear, but its neighbours usually aren't: a cached 32-sector
        // block read would be refused (6F/03) before the single-sector fallback.
        self.ctx.direct = true;
        // SAFETY: buf holds one block.
        let n = unsafe { ffi::DVDReadBlocks(file, sector as c_int, 1, buf.as_mut_ptr()) };
        self.ctx.direct = false;
        // SAFETY: opened above.
        unsafe { ffi::DVDCloseFile(file) };
        if n != 1 {
            return Err(format!("Sektor {sector} nicht lesbar"));
        }
        if buf[0..4] != [0, 0, 1, 0xBA] || buf[0x26..0x2A] != [0, 0, 1, 0xBF] || buf[0x2C] != 0 {
            return Err(format!("Sektor {sector} ist kein NAV-Pack ({:02X?})", &buf[0..4]));
        }
        // SAFETY: pci_t is plain data; navRead_PCI fills it from the 0x3D4 PCI bytes.
        let mut pci: Box<ffi::pci_t> = Box::new(unsafe { std::mem::zeroed() });
        unsafe { ffi::navRead_PCI(&mut *pci, buf[PCI_OFFSET..].as_mut_ptr()) };
        Ok(pci)
    }

    /// `ifo_print` into the log. It writes to stdout, which libVLC takes over for its own
    /// logcat forwarding once a player exists – so the output goes through a private pipe.
    fn print(&mut self, title_set: i32) {
        let dvd = self.dvd;
        // SAFETY: dvd open; ifo_print only reads the IFOs and printf's.
        let result = crate::logging::capture_stdout(|| unsafe { ffi::ifo_print(dvd, title_set) });
        match result {
            Ok(lines) => {
                for l in &lines {
                    info!(target: "dvdread::dump", "{l}");
                }
                debug!("IFO-Dump Titelsatz {title_set}: {} Zeilen", lines.len());
            }
            Err(e) => warn!("IFO-Dump Titelsatz {title_set}: stdout nicht umleitbar ({e})"),
        }
    }
}

impl Drop for Reader<'_, '_> {
    fn drop(&mut self) {
        // SAFETY: opened in Reader::open, closed exactly once.
        unsafe { ffi::DVDClose(self.dvd) };
    }
}

/// An open IFO (VMG or VTS); closed on drop.
pub(crate) struct Ifo {
    h: *mut ffi::ifo_handle_t,
}

impl Ifo {
    pub(crate) fn tables(&self) -> &ffi::ifo_handle_t__bindgen_ty_1__bindgen_ty_1 {
        // SAFETY: h is a valid DVD-Video ifo_handle_t while self lives; the video variant of the
        // union is the one ifoOpen fills for DVD_V.
        unsafe { &(*self.h).__bindgen_anon_1.__bindgen_anon_1 }
    }
}

impl Drop for Ifo {
    fn drop(&mut self) {
        // SAFETY: from ifoOpen, closed once.
        unsafe { ffi::ifoClose(self.h) };
    }
}

#[derive(Debug, Clone)]
pub struct AnalyzeError {
    pub message: String,
    pub disconnected: bool,
}

/// Reads all IFOs of the disc in `src` and returns the analysis. With `dump`, libdvdread's own
/// `ifo_print` writes every table (PGCs, commands, cells) into the log via stdout.
pub fn analyze(src: &mut dyn SectorSource, dump: bool) -> Result<DiscInfo, AnalyzeError> {
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let started = Instant::now();
    let label = src.describe();
    info!("=== Disc-Analyse (libdvdread 7.1.1) von {label} ===");
    let mut cache = CachedSource::new(src, 64);
    let mut reader = match Reader::open(&mut cache) {
        Ok(r) => r,
        Err((message, disconnected)) => {
            warn!("Disc-Analyse: libdvdread öffnet die Disc nicht: {message}");
            return Err(AnalyzeError { message, disconnected });
        }
    };
    let built = model::build(&mut reader);
    if reader.ctx.last_error == Some(ReadError::Disconnected) {
        warn!("Disc-Analyse abgebrochen: Laufwerk getrennt");
        return Err(AnalyzeError { message: "Laufwerk wurde getrennt".into(), disconnected: true });
    }
    let mut info = built.map_err(|message| AnalyzeError { message, disconnected: false })?;
    if dump {
        let t = Instant::now();
        info!("--- IFO-Dump (libdvdread ifo_print) VMG ---");
        reader.print(0);
        for ts in 1..=info.title_sets as i32 {
            info!("--- IFO-Dump VTS {ts} ---");
            reader.print(ts);
        }
        info!("--- IFO-Dump Ende ({} ms) ---", t.elapsed().as_millis());
    }
    info.io = reader.ctx.io.clone();
    drop(reader);
    info.cache = cache.stats().clone();
    info.ms = started.elapsed().as_millis() as u64;
    info!(
        "=== Disc-Analyse fertig: {} Titel, {} Titelsätze, {} Menüs, Haupttitel {:?}, {} Warnungen, {} ms (libdvdread-Lesen {} × / {} KiB / {:.0} ms, Cache {} Treffer / {} geladen) ===",
        info.titles.len(),
        info.title_sets,
        info.menus.len(),
        info.main_title,
        info.warnings.len(),
        info.ms,
        info.io.reads,
        info.io.bytes / 1024,
        info.io.read_ms,
        info.cache.hits,
        info.cache.misses
    );
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::mem::MemSource;

    struct StderrLog;
    impl log::Log for StderrLog {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, r: &log::Record) {
            eprintln!("{} {}: {}", r.level(), r.target(), r.args());
        }
        fn flush(&self) {}
    }
    static STDERR_LOG: StderrLog = StderrLog;

    fn init_log() {
        if log::set_logger(&STDERR_LOG).is_ok() {
            log::set_max_level(log::LevelFilter::Debug);
        }
    }

    #[test]
    fn analyzes_generated_disc() {
        init_log();
        let image = ifo_writer::test_disc();
        let mut src = MemSource::new(image);
        let info = analyze(&mut src, false).expect("Analyse");
        assert_eq!(info.volume_id, "SILBERLING_TEST");
        assert_eq!(info.title_sets, 1);
        assert_eq!(info.regions, vec![2]);
        assert_eq!(info.titles.len(), 2);
        let t1 = &info.titles[0];
        assert_eq!(t1.number, 1);
        assert_eq!(t1.chapters, 3);
        assert_eq!(t1.chapter_ms, vec![60_000, 90_000, 30_000]);
        assert_eq!(t1.duration_ms, 180_000);
        assert_eq!(t1.video.standard, "PAL");
        assert_eq!(t1.video.aspect, "16:9");
        let langs: Vec<&str> = t1.audio.iter().map(|a| a.lang.as_str()).collect();
        assert_eq!(langs, ["de", "en"]);
        assert_eq!(t1.audio[0].format, "AC-3");
        assert_eq!(t1.audio[0].channels, 6);
        assert_eq!(t1.subtitles.iter().map(|s| s.lang.as_str()).collect::<Vec<_>>(), ["de"]);
        let t2 = &info.titles[1];
        assert_eq!(t2.chapters, 1);
        assert_eq!(t2.duration_ms, 30_000);
        assert_eq!(info.main_title, Some(1));
        assert!(info.disc_id.len() == 32, "{}", info.disc_id);
        assert!(info.io.reads > 0);
        let root = info.menus.iter().find(|m| m.domain == "VTSM 1").expect("VTS-Menü");
        assert_eq!(root.lang, "de");
        assert!(root.kinds.iter().any(|k| k == "Hauptmenü"), "{:?}", root.kinds);
        assert_eq!(root.pgcs[0].buttons, Some(3));
    }

    #[test]
    fn garbage_is_an_error_not_a_crash() {
        init_log();
        let mut src = MemSource::new(vec![0u8; 400 * SECTOR]);
        assert!(analyze(&mut src, false).is_err());
    }
}

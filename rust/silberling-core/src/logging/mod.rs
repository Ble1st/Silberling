//! The app's single log sink. Every log line (Rust, Kotlin via JNI, captured stdout/stderr,
//! panics, fatal signals) goes through [`write`] into one session file, so a log exported from the
//! device is the complete story of what happened. Lines are written through immediately (no user-space
//! buffering) so nothing is lost when a native library crashes the process.

mod crash;
mod file_sink;
mod format;

/// Local wall-clock time as `YYYY-MM-DD hh:mm:ss`.
pub fn now_string() -> String {
    format::WallClock::now().date_time()
}
mod platform;
pub mod stdio;

use std::borrow::Cow;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub use file_sink::{FileSink, PART_MAX_BYTES};
pub use stdio::capture_stdout;

const PRUNE_KEEP_FILES: usize = 60;
const PRUNE_MAX_TOTAL_BYTES: u64 = 300 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub enum Level {
    Trace = 0,
    Debug = 1,
    Info = 2,
    Warn = 3,
    Error = 4,
}

impl Level {
    pub fn from_i32(value: i32) -> Level {
        match value {
            i32::MIN..=0 => Level::Trace,
            1 => Level::Debug,
            2 => Level::Info,
            3 => Level::Warn,
            _ => Level::Error,
        }
    }

    pub fn letter(self) -> char {
        ['T', 'D', 'I', 'W', 'E'][self as usize]
    }

    fn from_log(level: log::Level) -> Level {
        match level {
            log::Level::Trace => Level::Trace,
            log::Level::Debug => Level::Debug,
            log::Level::Info => Level::Info,
            log::Level::Warn => Level::Warn,
            log::Level::Error => Level::Error,
        }
    }
}

struct Logger {
    sink: Mutex<FileSink>,
    min_level: AtomicU8,
    start: Instant,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

/// Opens the session file in `dir` and installs every capture hook. Idempotent: a second call
/// (e.g. the Kotlin side re-initialising after an Activity restart) returns the existing file.
pub fn init(dir: &Path, session_id: &str, min_level: Level) -> io::Result<PathBuf> {
    if let Some(logger) = LOGGER.get() {
        let path = lock_sink(logger).path().to_path_buf();
        write(Level::Info, "logging", None, None, &format!("init erneut aufgerufen – Sitzung läuft weiter: {}", path.display()));
        return Ok(path);
    }

    let sink = FileSink::open(dir, session_id, PART_MAX_BYTES)?;
    let path = sink.path().to_path_buf();
    let fd = sink.raw_fd();
    let logger = Logger { sink: Mutex::new(sink), min_level: AtomicU8::new(min_level as u8), start: Instant::now() };
    if LOGGER.set(logger).is_err() {
        // Lost a race against a concurrent init; the winner's file is the session file.
        return Ok(lock_sink(LOGGER.get().expect("set by winner")).path().to_path_buf());
    }

    crash::set_signal_fd(fd);
    let _ = log::set_logger(&FACADE);
    log::set_max_level(log::LevelFilter::Trace);

    write(Level::Info, "logging", None, None, &format!(
        "===== silberling-core {} – Logging gestartet =====\n\
         Sitzung: {session_id}\n\
         Datei: {}\n\
         Ziel: {}-{}, Build: {}\n\
         PID: {}\n\
         Aufzeichnungs-Level: {:?}, Teilgröße max. {} MiB",
        env!("CARGO_PKG_VERSION"),
        path.display(),
        std::env::consts::ARCH,
        std::env::consts::OS,
        if cfg!(debug_assertions) { "debug" } else { "release" },
        std::process::id(),
        min_level,
        PART_MAX_BYTES / (1024 * 1024),
    ));

    crash::install_panic_hook();
    match crash::install_signal_handlers() {
        Ok(signals) => write(Level::Info, "logging", None, None, &format!("Signal-Handler aktiv für: {signals}")),
        Err(e) => write(Level::Error, "logging", None, None, &format!("Signal-Handler konnten nicht installiert werden: {e}")),
    }

    if cfg!(target_os = "android") {
        match stdio::capture() {
            Ok(()) => write(Level::Info, "logging", None, None, "stdout/stderr werden ins Log umgeleitet"),
            Err(e) => write(Level::Error, "logging", None, None, &format!("stdout/stderr-Umleitung fehlgeschlagen: {e}")),
        }
    }

    let pruned = file_sink::prune(dir, PRUNE_KEEP_FILES, PRUNE_MAX_TOTAL_BYTES, &path);
    if pruned.is_empty() {
        write(Level::Debug, "logging", None, None, "Aufräumen: keine alten Log-Dateien zu löschen");
    }
    for (file, result) in pruned {
        match result {
            Ok(()) => write(Level::Info, "logging", None, None, &format!("Aufräumen: alte Log-Datei gelöscht: {}", file.display())),
            Err(e) => write(Level::Warn, "logging", None, None, &format!("Aufräumen: {} konnte nicht gelöscht werden: {e}", file.display())),
        }
    }

    Ok(path)
}

pub fn enabled(level: Level) -> bool {
    LOGGER.get().is_none_or(|l| level as u8 >= l.min_level.load(Ordering::Relaxed))
}

pub fn set_level(level: Level) {
    if let Some(logger) = LOGGER.get() {
        let old = Level::from_i32(logger.min_level.swap(level as u8, Ordering::Relaxed) as i32);
        write(Level::Warn, "logging", None, None, &format!("Aufzeichnungs-Level geändert: {old:?} → {level:?}"));
    }
}

pub fn level() -> Level {
    LOGGER.get().map_or(Level::Trace, |l| Level::from_i32(l.min_level.load(Ordering::Relaxed) as i32))
}

pub fn current_file() -> Option<PathBuf> {
    LOGGER.get().map(|l| lock_sink(l).path().to_path_buf())
}

/// Forces the session file to storage (fsync). Called on WARN/ERROR automatically and by the
/// Kotlin side whenever the app goes to the background.
pub fn flush() {
    if let Some(Err(e)) = LOGGER.get().map(|logger| lock_sink(logger).sync()) {
        platform::logcat(Level::Error, "logging", &format!("fsync fehlgeschlagen: {e}"));
    }
}

/// Writes one record. `thread`/`tid` are passed explicitly for records coming from Kotlin (the
/// Java thread name is more useful than the kernel's 15-char `comm`); `None` means "the calling
/// native thread". Multi-line messages get the full prefix on every line so each line stays
/// greppable on its own.
pub fn write(level: Level, module: &str, thread: Option<&str>, tid: Option<i32>, message: &str) {
    let Some(logger) = LOGGER.get() else {
        platform::logcat(level, module, message);
        return;
    };
    if (level as u8) < logger.min_level.load(Ordering::Relaxed) {
        return;
    }

    let tid = tid.unwrap_or_else(platform::current_tid);
    let thread: Cow<str> = match thread {
        Some(name) => Cow::Borrowed(name),
        None => Cow::Owned(platform::current_thread_name()),
    };
    let prefix = format::prefix(&format::WallClock::now(), logger.start.elapsed(), level, tid, &thread, module);
    let block = format::block(&prefix, message);

    {
        let mut sink = lock_sink(logger);
        match sink.write(block.as_bytes()) {
            Ok(true) => crash::set_signal_fd(sink.raw_fd()),
            Ok(false) => {}
            Err(e) => platform::logcat(Level::Error, "logging", &format!("Log-Datei nicht beschreibbar: {e}")),
        }
        if level >= Level::Warn {
            let _ = sink.sync();
        }
    }

    platform::logcat(level, module, message);
}

fn lock_sink(logger: &Logger) -> std::sync::MutexGuard<'_, FileSink> {
    logger.sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Dependencies log through the same `log` facade; the `jni` crate alone emits ~13 TRACE lines per
/// JNI call. Their chatter is capped here so TRACE stays useful for our own code.
const FOREIGN_CRATE_MIN_LEVEL: Level = Level::Info;

struct Facade;

static FACADE: Facade = Facade;

impl Facade {
    fn accepts(level: Level, target: &str) -> bool {
        (target.starts_with("silberling_core") || level >= FOREIGN_CRATE_MIN_LEVEL) && enabled(level)
    }
}

impl log::Log for Facade {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        Facade::accepts(Level::from_log(metadata.level()), metadata.target())
    }

    fn log(&self, record: &log::Record) {
        let level = Level::from_log(record.level());
        let target = record.target();
        if !Facade::accepts(level, target) {
            return;
        }
        let module = target.strip_prefix("silberling_core::").unwrap_or(target);
        write(level, module, None, None, &record.args().to_string());
    }

    fn flush(&self) {
        flush();
    }
}

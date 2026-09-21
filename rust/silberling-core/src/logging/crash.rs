//! Last words before the process dies. The panic hook logs payload, location and a symbolized
//! backtrace. The signal handler writes one marker line straight to the log fd (only
//! async-signal-safe calls), then chains to the previously installed handler — on Android that is
//! debuggerd's, which produces the tombstone that `ExitReasonReporter` picks up on the next start.

use std::backtrace::Backtrace;
use std::ffi::{c_int, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};

use super::{Level, flush, write};

static SIGNAL_FD: AtomicI32 = AtomicI32::new(-1);
static OLD_ACTIONS: OnceLock<Vec<(c_int, libc::sigaction)>> = OnceLock::new();

const FATAL_SIGNALS: [(c_int, &str); 5] = [
    (libc::SIGSEGV, "SIGSEGV"),
    (libc::SIGBUS, "SIGBUS"),
    (libc::SIGFPE, "SIGFPE"),
    (libc::SIGILL, "SIGILL"),
    (libc::SIGABRT, "SIGABRT"),
];

pub fn set_signal_fd(fd: c_int) {
    SIGNAL_FD.store(fd, Ordering::SeqCst);
}

pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<Payload ist kein String>".to_string());
        let location = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())).unwrap_or_else(|| "?".into());
        let thread = std::thread::current().name().unwrap_or("<unbenannt>").to_string();
        let backtrace = Backtrace::force_capture();
        write(Level::Error, "panic", None, None, &format!("RUST PANIC in Thread '{thread}' bei {location}: {payload}\nBacktrace:\n{backtrace}"));
        flush();
    }));
}

pub fn install_signal_handlers() -> std::io::Result<String> {
    let mut old = Vec::with_capacity(FATAL_SIGNALS.len());
    for (sig, _) in FATAL_SIGNALS {
        let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(sig, std::ptr::null(), &mut previous) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        old.push((sig, previous));
    }
    // Must be readable before the first handler can possibly run.
    let _ = OLD_ACTIONS.set(old);

    let mut installed = Vec::new();
    for (sig, name) in FATAL_SIGNALS {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = handle_fatal_signal as *const () as usize;
        action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
        unsafe { libc::sigemptyset(&mut action.sa_mask) };
        if unsafe { libc::sigaction(sig, &action, std::ptr::null_mut()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        installed.push(name);
    }
    Ok(installed.join(", "))
}

extern "C" fn handle_fatal_signal(sig: c_int, info: *mut libc::siginfo_t, context: *mut c_void) {
    let fd = SIGNAL_FD.load(Ordering::SeqCst);
    if fd >= 0 {
        write_marker(fd, sig);
    }

    if let Some((_, old)) = OLD_ACTIONS.get().and_then(|olds| olds.iter().find(|(s, _)| *s == sig)) {
        let handler = old.sa_sigaction;
        if handler == libc::SIG_IGN {
            return;
        }
        if handler != libc::SIG_DFL {
            unsafe {
                if old.sa_flags & libc::SA_SIGINFO != 0 {
                    let f: extern "C" fn(c_int, *mut libc::siginfo_t, *mut c_void) = std::mem::transmute(handler);
                    f(sig, info, context);
                } else {
                    let f: extern "C" fn(c_int) = std::mem::transmute(handler);
                    f(sig);
                }
            }
            return;
        }
    }
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

fn write_marker(fd: c_int, sig: c_int) {
    let name = FATAL_SIGNALS.iter().find(|(s, _)| *s == sig).map_or("?", |(_, n)| *n);
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) };
    let tid = unsafe { libc::gettid() };

    let mut buf = [0u8; 20];
    raw_write(fd, b"!!! FATAL SIGNAL ");
    raw_write(fd, fmt_u64(&mut buf, sig as u64));
    raw_write(fd, b" (");
    raw_write(fd, name.as_bytes());
    raw_write(fd, b") in tid ");
    raw_write(fd, fmt_u64(&mut buf, tid as u64));
    raw_write(fd, b" at epoch ");
    raw_write(fd, fmt_u64(&mut buf, ts.tv_sec as u64));
    raw_write(fd, b" s - Prozess stirbt, Tombstone/Grund steht im Log der naechsten Sitzung\n");
    unsafe { libc::fsync(fd) };
}

fn raw_write(fd: c_int, bytes: &[u8]) {
    unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
}

fn fmt_u64(buf: &mut [u8; 20], mut value: u64) -> &[u8] {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    &buf[i..]
}

#[cfg(test)]
mod tests {
    use super::fmt_u64;

    #[test]
    fn formats_numbers_without_allocation() {
        let mut buf = [0u8; 20];
        assert_eq!(fmt_u64(&mut buf, 0), b"0");
        assert_eq!(fmt_u64(&mut buf, 11), b"11");
        assert_eq!(fmt_u64(&mut buf, u64::MAX), b"18446744073709551615");
    }
}

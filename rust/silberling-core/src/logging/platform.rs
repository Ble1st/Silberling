use std::cell::RefCell;

use super::Level;

pub fn current_tid() -> i32 {
    unsafe { libc::gettid() }
}

/// Rust thread name if set, otherwise the kernel `comm` (Java threads calling in via JNI, native
/// threads started by C libraries). Cached per thread.
pub fn current_thread_name() -> String {
    if let Some(name) = std::thread::current().name() {
        return name.to_string();
    }
    thread_local! {
        static COMM: RefCell<Option<String>> = const { RefCell::new(None) };
    }
    COMM.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(|| {
                std::fs::read_to_string("/proc/thread-self/comm")
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|_| format!("tid{}", current_tid()))
            })
            .clone()
    })
}

#[cfg(target_os = "android")]
mod android {
    use std::ffi::{CString, c_char, c_int};

    use super::Level;

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_write(prio: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    // logcat drops everything past ~4 KiB per entry.
    const CHUNK: usize = 3000;

    pub fn logcat(level: Level, module: &str, message: &str) {
        let prio = match level {
            Level::Trace => 2,
            Level::Debug => 3,
            Level::Info => 4,
            Level::Warn => 5,
            Level::Error => 6,
        };
        let mut tag = format!("Slb.{module}");
        truncate_on_char_boundary(&mut tag, 23);
        let Ok(tag) = CString::new(tag.replace('\0', "?")) else { return };

        let mut rest = message;
        loop {
            let mut end = rest.len().min(CHUNK);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            let (chunk, tail) = rest.split_at(end);
            if let Ok(text) = CString::new(chunk.replace('\0', "?")) {
                unsafe { __android_log_write(prio, tag.as_ptr(), text.as_ptr()) };
            }
            if tail.is_empty() {
                break;
            }
            rest = tail;
        }
    }

    fn truncate_on_char_boundary(s: &mut String, max: usize) {
        if s.len() > max {
            let mut end = max;
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            s.truncate(end);
        }
    }
}

#[cfg(target_os = "android")]
pub fn logcat(level: Level, module: &str, message: &str) {
    android::logcat(level, module, message);
}

#[cfg(not(target_os = "android"))]
pub fn logcat(_level: Level, _module: &str, _message: &str) {}

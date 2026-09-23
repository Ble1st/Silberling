//! On Android, stdout/stderr of an app process go nowhere. C libraries (and Rust's own abort
//! messages) print diagnostics there, so both are redirected into a pipe and logged line by line.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::os::fd::FromRawFd;

use super::{Level, write};

pub fn capture() -> io::Result<()> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let [read_end, write_end] = fds;
    unsafe {
        if libc::dup2(write_end, libc::STDOUT_FILENO) < 0 || libc::dup2(write_end, libc::STDERR_FILENO) < 0 {
            let err = io::Error::last_os_error();
            libc::close(read_end);
            libc::close(write_end);
            return Err(err);
        }
        libc::close(write_end);
    }
    let reader = unsafe { File::from_raw_fd(read_end) };

    std::thread::Builder::new().name("stdio-capture".into()).spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let text = String::from_utf8_lossy(&line);
                    write(Level::Info, "stdio", None, None, text.trim_end_matches(['\n', '\r']));
                }
                Err(e) => {
                    write(Level::Error, "stdio", None, None, &format!("stdout/stderr-Pipe abgebrochen: {e}"));
                    break;
                }
            }
        }
    })?;
    Ok(())
}

/// Runs `f` with fd 1 pointed at a private pipe and returns what it printed, line by line –
/// independent of who owns stdout otherwise (our capture, or libVLC's logcat redirect). Other
/// threads printing meanwhile land in the result too. Callers serialise (the dvdread lock).
pub fn capture_stdout(f: impl FnOnce()) -> io::Result<Vec<String>> {
    let mut fds = [0; 2];
    // SAFETY: plain fd juggling; every fd opened here is closed on all paths.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let [read_end, write_end] = fds;
        let reader = File::from_raw_fd(read_end);
        // Drain concurrently: a dump is far larger than the pipe buffer.
        let drain = std::thread::Builder::new().name("stdout-dump".into()).spawn(move || {
            let mut out = Vec::new();
            let _ = BufReader::new(reader).read_to_end(&mut out);
            out
        });
        let drain = match drain {
            Ok(d) => d,
            Err(e) => {
                libc::close(write_end);
                return Err(e);
            }
        };
        libc::fflush(std::ptr::null_mut());
        let saved = libc::dup(libc::STDOUT_FILENO);
        if saved < 0 || libc::dup2(write_end, libc::STDOUT_FILENO) < 0 {
            let err = io::Error::last_os_error();
            if saved >= 0 {
                libc::close(saved);
            }
            libc::close(write_end);
            let _ = drain.join();
            return Err(err);
        }
        f();
        libc::fflush(std::ptr::null_mut());
        libc::dup2(saved, libc::STDOUT_FILENO);
        libc::close(saved);
        libc::close(write_end);
        let bytes = drain.join().unwrap_or_default();
        Ok(String::from_utf8_lossy(&bytes).lines().map(|l| l.trim_end().to_string()).collect())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn captures_printf_and_restores_stdout() {
        let before = unsafe { libc::fcntl(libc::STDOUT_FILENO, libc::F_GETFD) };
        let lines = super::capture_stdout(|| unsafe {
            for i in 0..5000 {
                libc::printf(c"Zeile %d\n".as_ptr(), i as libc::c_int);
            }
        })
        .unwrap();
        // Other tests in this process print into the window too and can interleave inside a
        // line, and after it (libtest's "test … ok" before stdout is restored), so the check is:
        // the pipe never blocks, far more than fits into it arrives, and the last line got through.
        let mine: Vec<&String> = lines.iter().filter(|l| l.starts_with("Zeile ")).collect();
        assert!(mine.len() > 4900, "nur {} eigene Zeilen", mine.len());
        assert!(lines.iter().any(|l| l.contains("Zeile 4999")), "letzte Zeile fehlt: {:?}", lines.last());
        assert!(unsafe { libc::fcntl(libc::STDOUT_FILENO, libc::F_GETFD) } >= 0 && before >= 0);
    }
}

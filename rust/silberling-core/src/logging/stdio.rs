//! On Android, stdout/stderr of an app process go nowhere. C libraries (and Rust's own abort
//! messages) print diagnostics there, so both are redirected into a pipe and logged line by line.

use std::fs::File;
use std::io::{self, BufRead, BufReader};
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

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};

pub const PART_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Session log file with size-based rotation into `-partN` files. Unbuffered on purpose: every
/// `write` is one syscall, so a crash never loses already-logged lines.
pub struct FileSink {
    dir: PathBuf,
    session: String,
    part: u32,
    path: PathBuf,
    file: File,
    written: u64,
    max_bytes: u64,
}

impl FileSink {
    pub fn open(dir: &Path, session: &str, max_bytes: u64) -> io::Result<FileSink> {
        fs::create_dir_all(dir)?;
        let path = dir.join(file_name(session, 1));
        let file = File::options().create(true).append(true).open(&path)?;
        let written = file.metadata()?.len();
        Ok(FileSink { dir: dir.to_path_buf(), session: session.to_string(), part: 1, path, file, written, max_bytes })
    }

    /// Returns `true` if the write rotated into a new part file (the caller must refresh anything
    /// holding the old raw fd).
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<bool> {
        let mut rotated = false;
        if self.written > 0 && self.written + bytes.len() as u64 > self.max_bytes {
            self.rotate()?;
            rotated = true;
        }
        self.file.write_all(bytes)?;
        self.written += bytes.len() as u64;
        Ok(rotated)
    }

    fn rotate(&mut self) -> io::Result<()> {
        let previous = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let _ = self.file.sync_all();
        self.part += 1;
        self.path = self.dir.join(file_name(&self.session, self.part));
        self.file = File::options().create(true).append(true).open(&self.path)?;
        let header = format!("# Fortsetzung von {previous} (Teil {})\n", self.part);
        self.file.write_all(header.as_bytes())?;
        self.written = header.len() as u64;
        Ok(())
    }

    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_data()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }
}

fn file_name(session: &str, part: u32) -> String {
    if part == 1 { format!("session-{session}.log") } else { format!("session-{session}-part{part}.log") }
}

/// Keeps the newest files in `dir` (by mtime) within both limits and deletes the rest; `protect`
/// (the file just opened) is never deleted. Returns every deletion attempt for logging.
pub fn prune(dir: &Path, keep_files: usize, max_total_bytes: u64, protect: &Path) -> Vec<(PathBuf, io::Result<()>)> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| (e.path(), meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH)))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.2));

    let mut kept = 0usize;
    let mut total = 0u64;
    let mut results = Vec::new();
    for (path, size, _) in files {
        if path == protect || (kept < keep_files && total + size <= max_total_bytes) {
            kept += 1;
            total += size;
        } else {
            let result = fs::remove_file(&path);
            results.push((path, result));
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("silberling-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rotates_into_part_files() {
        let dir = temp_dir("rotate");
        let mut sink = FileSink::open(&dir, "S", 32).unwrap();
        assert!(!sink.write(b"0123456789012345678901234\n").unwrap());
        assert!(sink.write(b"abcdefghij\n").unwrap());
        assert_eq!(sink.path(), dir.join("session-S-part2.log"));
        let part2 = fs::read_to_string(dir.join("session-S-part2.log")).unwrap();
        assert!(part2.starts_with("# Fortsetzung von session-S.log (Teil 2)\n"));
        assert!(part2.ends_with("abcdefghij\n"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prune_keeps_newest_and_protected() {
        let dir = temp_dir("prune");
        for i in 0..5 {
            let p = dir.join(format!("f{i}.log"));
            fs::write(&p, vec![b'x'; 10]).unwrap();
            let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000 + i);
            File::options().write(true).open(&p).unwrap().set_modified(t).unwrap();
        }
        let protect = dir.join("f0.log");
        let deleted: Vec<_> = prune(&dir, 2, u64::MAX, &protect).into_iter().map(|(p, r)| (p, r.is_ok())).collect();
        let mut names: Vec<_> = deleted.iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["f1.log", "f2.log"]);
        assert!(deleted.iter().all(|(_, ok)| *ok));
        assert!(protect.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}

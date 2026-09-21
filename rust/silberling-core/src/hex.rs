//! Hex rendering for log lines. Every CDB, CBW, CSW, sense block and (truncated) data phase is
//! logged through these, so the format stays the same everywhere and is easy to grep.

use std::fmt::Write;

/// `12 00 00 00 24 00` — space-separated, uppercase, no truncation.
pub fn bytes(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 3);
    for (i, b) in data.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{b:02X}");
    }
    out
}

/// Like [bytes], but cut after `max` bytes with a `… (+n Bytes)` suffix.
pub fn bytes_trunc(data: &[u8], max: usize) -> String {
    if data.len() <= max {
        return bytes(data);
    }
    format!("{} … (+{} Bytes)", bytes(&data[..max]), data.len() - max)
}

/// Classic 16-bytes-per-row dump with offset and ASCII column, for multi-line diagnose blocks.
pub fn dump(data: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in data.chunks(16).enumerate() {
        let _ = write!(out, "{:04X}  {:<47}  ", row * 16, bytes(chunk));
        for &b in chunk {
            out.push(if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' });
        }
        out.push('\n');
    }
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_and_truncates() {
        assert_eq!(bytes(&[0x12, 0x00, 0xAB]), "12 00 AB");
        assert_eq!(bytes_trunc(&[1, 2, 3, 4], 2), "01 02 … (+2 Bytes)");
        assert_eq!(dump(b"USBC\x01"), "0000  55 53 42 43 01                                   USBC.");
    }
}

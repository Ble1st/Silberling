//! A tiny but valid DVD-Video structure for host tests of the libdvdread analysis: one title
//! set, two titles (3 chapters / 1 chapter), a German root menu whose first NAV pack has three
//! buttons. Offsets follow `ifo_types.h` (packed, big-endian on disc) and what `ifo_read.c`
//! requires; everything libdvdread only CHECK_VALUEs is filled plausibly too.

use crate::source::SECTOR;
use crate::udf::writer::{ImageFile, build_image};

struct Buf(Vec<u8>);

impl Buf {
    fn new(sectors: usize) -> Self {
        Buf(vec![0; sectors * SECTOR])
    }
    fn u8(&mut self, at: usize, v: u8) {
        self.0[at] = v;
    }
    fn u16(&mut self, at: usize, v: u16) {
        self.0[at..at + 2].copy_from_slice(&v.to_be_bytes());
    }
    fn u32(&mut self, at: usize, v: u32) {
        self.0[at..at + 4].copy_from_slice(&v.to_be_bytes());
    }
    fn bytes(&mut self, at: usize, v: &[u8]) {
        self.0[at..at + v.len()].copy_from_slice(v);
    }
}

/// BCD dvd_time_t at 25 fps.
fn time(b: &mut Buf, at: usize, h: u8, m: u8, s: u8) {
    let bcd = |v: u8| (v / 10) << 4 | (v % 10);
    b.bytes(at, &[bcd(h), bcd(m), bcd(s), 0x40]);
}

/// A PGC at `at` with the given cells (seconds, first sector, last sector); one program per
/// cell. Returns its length in bytes.
fn pgc(b: &mut Buf, at: usize, cells: &[(u8, u32, u32)], audio: &[u16], subp: &[u32], still: u8) -> usize {
    let n = cells.len();
    let total: u32 = cells.iter().map(|c| c.0 as u32).sum();
    b.u8(at + 2, n as u8); // programs
    b.u8(at + 3, n as u8); // cells
    time(b, at + 4, (total / 3600) as u8, (total / 60 % 60) as u8, (total % 60) as u8);
    for (i, &a) in audio.iter().enumerate() {
        b.u16(at + 12 + 2 * i, a);
    }
    for (i, &s) in subp.iter().enumerate() {
        b.u32(at + 28 + 4 * i, s);
    }
    b.u8(at + 163, still);
    let map = 236;
    let playback = map + n.div_ceil(2) * 2;
    let position = playback + 24 * n;
    b.u16(at + 230, map as u16);
    b.u16(at + 232, playback as u16);
    b.u16(at + 234, position as u16);
    for (i, &(secs, first, last)) in cells.iter().enumerate() {
        b.u8(at + map + i, i as u8 + 1);
        let c = at + playback + 24 * i;
        time(b, c + 4, 0, secs / 60, secs % 60);
        b.u32(c + 8, first);
        b.u32(c + 16, last); // last VOBU start
        b.u32(c + 20, last);
        let p = at + position + 4 * i;
        b.u16(p, 1); // VOB id
        b.u8(p + 3, i as u8 + 1); // cell id
    }
    position + 4 * n
}

fn vmg() -> Vec<u8> {
    let mut b = Buf::new(4);
    b.bytes(0, b"DVDVIDEO-VMG");
    b.u32(12, 9); // vmg_last_sector (IFO + BUP)
    b.u32(28, 3); // vmgi_last_sector
    b.u8(33, 0x11); // spec 1.1
    b.u32(34, 0x00FD_0000); // region mask: only region 2 allowed
    b.u16(38, 1);
    b.u16(40, 1);
    b.u8(42, 1);
    b.u16(62, 1); // title sets
    b.bytes(64, b"SILBERTEST");
    b.u32(128, 0x400 + 236 - 1); // vmgi_last_byte
    b.u32(132, 0x400); // first play PGC (empty)
    b.u32(196, 1); // TT_SRPT sector
    b.u32(208, 2); // VTS_ATRT sector
    b.bytes(256, &[0x5C, 0x00]); // menu video: MPEG-2 PAL 16:9

    // TT_SRPT: two titles in VTS 1.
    let t = SECTOR;
    b.u16(t, 2);
    b.u32(t + 4, 8 + 2 * 12 - 1);
    for (i, ptts) in [3u16, 1].iter().enumerate() {
        let e = t + 8 + 12 * i;
        b.u8(e + 1, 1); // angles
        b.u16(e + 2, *ptts);
        b.u8(e + 6, 1); // title set
        b.u8(e + 7, i as u8 + 1); // VTS_TTN
    }

    // VTS_ATRT: one entry.
    let a = 2 * SECTOR;
    b.u16(a, 1);
    b.u32(a + 4, 8 + 4 + 542 - 1);
    b.u32(a + 8, 12);
    b.u32(a + 12, 541); // attributes last_byte
    b.0.truncate(4 * SECTOR);
    b.0
}

fn vts() -> Vec<u8> {
    let mut b = Buf::new(6);
    b.bytes(0, b"DVDVIDEO-VTS");
    b.u32(12, 5 + 1 + 20 + 6); // vts_last_sector (IFO, menu VOB, title VOB, BUP)
    b.u32(28, 5);
    b.u8(33, 0x11);
    b.u32(128, 0x3FF);
    b.u32(192, 6); // menu VOB start
    b.u32(196, 7); // title VOB start
    b.u32(200, 1); // VTS_PTT_SRPT
    b.u32(204, 2); // VTS_PGCIT
    b.u32(208, 3); // VTSM_PGCI_UT
    b.u32(224, 4); // VTS_C_ADT
    b.u32(228, 5); // VTS_VOBU_ADMAP
    b.bytes(256, &[0x5C, 0x00]); // menu video
    b.bytes(512, &[0x5C, 0x00]); // title video: MPEG-2 PAL 16:9
    b.u8(515, 2);
    b.bytes(516, &[0x04, 0x05, b'd', b'e', 0, 1, 0, 0]); // AC-3 6ch German
    b.bytes(524, &[0x04, 0x01, b'e', b'n', 0, 1, 0, 0]); // AC-3 2ch English
    b.u8(597, 1);
    b.bytes(598, &[0x01, 0, b'd', b'e', 0, 1]); // German subtitles

    // VTS_PTT_SRPT: TTN 1 → PGC 1 programs 1..3, TTN 2 → PGC 2 program 1.
    let p = SECTOR;
    b.u16(p, 2);
    b.u32(p + 4, 31);
    b.u32(p + 8, 16);
    b.u32(p + 12, 28);
    for (i, (pgcn, pgn)) in [(1u16, 1u16), (1, 2), (1, 3), (2, 1)].iter().enumerate() {
        b.u16(p + 16 + 4 * i, *pgcn);
        b.u16(p + 18 + 4 * i, *pgn);
    }

    // VTS_PGCIT: two PGCs.
    let g = 2 * SECTOR;
    b.u16(g, 2);
    b.u8(g + 8, 0x81); // entry PGC of title 1
    b.u32(g + 12, 24);
    b.u8(g + 16, 0x82);
    let len1 = pgc(&mut b, g + 24, &[(60, 0, 99), (90, 100, 249), (30, 250, 299)], &[0x8000, 0x8100], &[0x8000_0000], 0);
    b.u32(g + 20, 24 + len1 as u32);
    let len2 = pgc(&mut b, g + 24 + len1, &[(30, 300, 349)], &[0x8000, 0x8100], &[0x8000_0000], 0);
    b.u32(g + 4, (24 + len1 + len2 - 1) as u32);

    // VTSM_PGCI_UT: German, root menu PGC with one still cell at menu-VOB sector 0.
    let u = 3 * SECTOR;
    b.u16(u, 1);
    b.bytes(u + 8, b"de");
    b.u8(u + 11, 0x80); // root menu exists
    b.u32(u + 12, 16);
    let m = u + 16;
    b.u16(m, 1);
    b.u8(m + 8, 0x83); // entry, root menu
    b.u32(m + 12, 16);
    let len = pgc(&mut b, m + 16, &[(0, 0, 0)], &[], &[], 255);
    b.u32(m + 4, (16 + len - 1) as u32);
    b.u32(u + 4, (16 + 16 + len - 1) as u32);

    // VTS_C_ADT and VTS_VOBU_ADMAP.
    let c = 4 * SECTOR;
    b.u16(c, 1);
    b.u32(c + 4, 8 + 4 * 12 - 1);
    for (i, (first, last)) in [(0u32, 99u32), (100, 249), (250, 299), (300, 349)].iter().enumerate() {
        let e = c + 8 + 12 * i;
        b.u16(e, 1);
        b.u8(e + 2, i as u8 + 1);
        b.u32(e + 4, *first);
        b.u32(e + 8, *last);
    }
    let v = 5 * SECTOR;
    b.u32(v, 7);
    b.0
}

/// One NAV pack whose PCI announces `buttons` buttons.
fn nav_pack(buttons: u8) -> Vec<u8> {
    let mut s = vec![0u8; SECTOR];
    s[0..4].copy_from_slice(&[0, 0, 1, 0xBA]);
    s[14..18].copy_from_slice(&[0, 0, 1, 0xBB]);
    s[0x26..0x2A].copy_from_slice(&[0, 0, 1, 0xBF]);
    s[0x2A..0x2C].copy_from_slice(&0x03D4u16.to_be_bytes());
    s[0x2C] = 0; // PCI substream
    let pci = 0x2D;
    s[pci + 96..pci + 98].copy_from_slice(&1u16.to_be_bytes()); // hli_ss: new highlight
    s[pci + 110] = 0x10; // one button group
    s[pci + 113] = buttons;
    s
}

pub fn test_disc() -> Vec<u8> {
    let vmg = vmg();
    let vts = vts();
    let mut menu = nav_pack(3);
    menu.resize(SECTOR, 0);
    build_image(
        "SILBERLING_TEST",
        &[
            ImageFile::new("VIDEO_TS/VIDEO_TS.IFO", vmg.clone(), 0),
            ImageFile::new("VIDEO_TS/VIDEO_TS.BUP", vmg, 0),
            ImageFile::new("VIDEO_TS/VTS_01_0.IFO", vts.clone(), 0),
            ImageFile::new("VIDEO_TS/VTS_01_0.VOB", menu, 0),
            ImageFile::new("VIDEO_TS/VTS_01_1.VOB", vec![0u8; 350 * SECTOR], 0),
            ImageFile::new("VIDEO_TS/VTS_01_0.BUP", vts, 0),
            ImageFile::new("AUDIO_TS/", Vec::new(), 0),
        ],
        false,
    )
}

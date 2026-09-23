use std::sync::atomic::AtomicBool;

use super::*;
use crate::iso9660::writer::{IsoFile, build_iso};
use crate::source::mem::MemSource;
use crate::udf::writer::{ImageFile, build_image};

fn data_cd() -> MemSource {
    let files = vec![
        IsoFile::file("LIESMICH.txt", b"Hallo\n".to_vec()),
        IsoFile::file("Fotos/Strand.jpg", (0..100_000u32).map(|i| (i % 251) as u8).collect()),
        IsoFile::dir("Leer"),
    ];
    MemSource::new(build_iso("DATEN", &files, true))
}

fn video_dvd() -> MemSource {
    let mut vob = vec![0u8; 8 * SECTOR];
    for s in vob.as_chunks_mut::<SECTOR>().0 {
        s[..4].copy_from_slice(&[0, 0, 1, 0xBA]);
    }
    let files = vec![
        ImageFile::new("VIDEO_TS/VIDEO_TS.IFO", b"DVDVIDEO-VMG".to_vec(), 3000),
        ImageFile::new("VIDEO_TS/VTS_01_1.VOB", vob, 0),
        ImageFile::new("AUDIO_TS/", Vec::new(), 0),
    ];
    MemSource::new(build_image("FILM", &files, false))
}

fn export_to_vec(fs: &DiscFs, src: &mut dyn SectorSource, path: &str, cancel: &AtomicBool) -> (ExportReport, Vec<u8>, u32) {
    let mut out = Vec::new();
    let mut calls = 0;
    let r = fs.export(src, path, &mut out, &mut |_| calls += 1, cancel).unwrap();
    (r, out, calls)
}

#[test]
fn a_joliet_cd_lists_folders_first_and_exports_byte_for_byte() {
    let mut src = data_cd();
    let fs = DiscFs::open(&mut src).unwrap();
    assert_eq!(fs.info.filesystem, "ISO 9660 + Joliet");
    assert_eq!(fs.info.volume_id, "DATEN");
    let root = fs.list(&mut src, "/").unwrap();
    let names: Vec<&str> = root.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["Fotos", "Leer", "LIESMICH.txt"]);
    let fotos = fs.list(&mut src, "Fotos").unwrap();
    assert_eq!(fotos[0].size, 100_000);
    let (r, out, calls) = export_to_vec(&fs, &mut src, "/Fotos/Strand.jpg", &AtomicBool::new(false));
    assert!(r.complete && r.stopped.is_none(), "{r:?}");
    assert_eq!(out, (0..100_000u32).map(|i| (i % 251) as u8).collect::<Vec<_>>());
    assert!(calls >= 2, "progress per chunk");
}

#[test]
fn a_dvd_is_opened_as_udf_and_its_ifo_exports() {
    let mut src = video_dvd();
    let fs = DiscFs::open(&mut src).unwrap();
    assert_eq!(fs.info.filesystem, "UDF 1.x");
    assert_eq!(fs.info.volume_id, "FILM");
    let root = fs.list(&mut src, "").unwrap();
    assert_eq!(root.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["AUDIO_TS", "VIDEO_TS"]);
    let (r, out, _) = export_to_vec(&fs, &mut src, "VIDEO_TS/VIDEO_TS.IFO", &AtomicBool::new(false));
    assert!(r.complete);
    assert_eq!(out.len(), 3000);
    assert_eq!(&out[..12], b"DVDVIDEO-VMG");
}

#[test]
fn css_sectors_refused_by_the_drive_stop_the_export() {
    let mut src = video_dvd();
    let fs = DiscFs::open(&mut src).unwrap();
    let vob = fs.list(&mut src, "VIDEO_TS").unwrap().into_iter().find(|e| e.name == "VTS_01_1.VOB").unwrap();
    src.scrambled.insert(vob.lba.unwrap() + 2);
    let (r, _, _) = export_to_vec(&fs, &mut src, "VIDEO_TS/VTS_01_1.VOB", &AtomicBool::new(false));
    assert!(r.css && !r.complete, "{r:?}");
    assert!(r.text.contains("CSS-geschützt"), "{}", r.text);
}

#[test]
fn scrambled_mpeg_from_an_authenticated_drive_stops_the_export_too() {
    let mut src = video_dvd();
    let fs = DiscFs::open(&mut src).unwrap();
    let lba = fs.list(&mut src, "VIDEO_TS").unwrap().into_iter().find(|e| e.name == "VTS_01_1.VOB").unwrap().lba.unwrap();
    // PES scrambling bits set in the fourth sector.
    src.data[(lba as usize + 3) * SECTOR + 0x14] = 0x30;
    let (r, out, _) = export_to_vec(&fs, &mut src, "VIDEO_TS/VTS_01_1.VOB", &AtomicBool::new(false));
    assert!(r.css && !r.complete);
    assert!(out.is_empty(), "nothing of a scrambled chunk is written");
}

#[test]
fn a_clear_vob_exports() {
    let mut src = video_dvd();
    let fs = DiscFs::open(&mut src).unwrap();
    let (r, out, _) = export_to_vec(&fs, &mut src, "VIDEO_TS/VTS_01_1.VOB", &AtomicBool::new(false));
    assert!(r.complete && !r.css, "{r:?}");
    assert_eq!(out.len(), 8 * SECTOR);
}

#[test]
fn a_scratch_becomes_zeros_and_is_reported() {
    let mut src = data_cd();
    let fs = DiscFs::open(&mut src).unwrap();
    let lba = fs.list(&mut src, "Fotos").unwrap()[0].lba.unwrap();
    src.failing.insert(lba + 5, u32::MAX);
    let (r, out, _) = export_to_vec(&fs, &mut src, "Fotos/Strand.jpg", &AtomicBool::new(false));
    assert!(r.complete, "{r:?}");
    assert_eq!(r.unreadable.total, 1);
    assert!(out[5 * SECTOR..6 * SECTOR].iter().all(|&b| b == 0));
    assert_eq!(out[6 * SECTOR], ((6 * SECTOR) % 251) as u8);
    assert!(r.text.contains("unlesbar"), "{}", r.text);
}

#[test]
fn cancel_stops_the_export() {
    let mut src = data_cd();
    let fs = DiscFs::open(&mut src).unwrap();
    let (r, _, _) = export_to_vec(&fs, &mut src, "Fotos/Strand.jpg", &AtomicBool::new(true));
    assert_eq!(r.stopped.as_deref(), Some("abgebrochen"));
    assert!(!r.complete);
}

#[test]
fn folders_and_missing_files_are_refused() {
    let mut src = data_cd();
    let fs = DiscFs::open(&mut src).unwrap();
    let mut out = Vec::new();
    let no = AtomicBool::new(false);
    assert!(fs.export(&mut src, "Fotos", &mut out, &mut |_| {}, &no).unwrap_err().contains("Ordner"));
    assert!(fs.export(&mut src, "weg.txt", &mut out, &mut |_| {}, &no).unwrap_err().contains("gibt es nicht"));
}

#[test]
fn a_disc_without_file_system_says_so() {
    let mut src = MemSource::new(vec![0u8; 300 * SECTOR]);
    assert!(DiscFs::open(&mut src).err().unwrap().contains("Weder UDF noch ISO 9660"));
    let mut dead = MemSource::new(vec![0u8; 300 * SECTOR]);
    for s in 0..300 {
        dead.failing.insert(s, u32::MAX);
    }
    let e = DiscFs::open(&mut dead).err().unwrap();
    assert!(e.contains("Keine lesbare Datendisc"), "{e}");
}

#[test]
fn a_blank_says_it_is_empty() {
    let mut blank = MemSource::new(vec![0u8; SECTOR]);
    assert_eq!(DiscFs::open(&mut blank).err().unwrap(), EMPTY_DISC);
}

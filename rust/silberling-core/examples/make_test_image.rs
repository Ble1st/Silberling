//! Writes a small DVD-Video-shaped UDF 1.02 test image (plausible IFO headers: region 2,
//! one title set, version 1.1; no real navigation tables; patterned VOB data)
//! for testing the ISO source on the phone and for cross-checking the writer with `7z l`/`udfinfo`.
//! Usage: `cargo run --example make_test_image -- out.iso`
//! `-- out.iso --iso9660` writes a small ISO 9660 + Joliet data disc instead (explorer tests).

use silberling_core::iso9660::writer::{IsoFile, build_iso};
use silberling_core::udf::writer::{ImageFile, build_image};

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "silberling-test.iso".into());
    if std::env::args().any(|a| a == "--iso9660") {
        let files = vec![
            IsoFile::file("LIESMICH.txt", "Silberling Datendisc – Testbild\n".as_bytes().to_vec()),
            IsoFile::file("Urlaubsfotos 2024/Strand am Meer.jpg", vec![0xAB; 300_000]),
            IsoFile::file("Urlaubsfotos 2024/Berge/Gipfel über Wolken.jpg", vec![0xCD; 5_000]),
            IsoFile::file("Dokumente/Rechnung.pdf", (0..70_000u32).map(|i| i as u8).collect()),
            IsoFile::dir("Leer"),
        ];
        let image = build_iso("SILBERLING_DATEN", &files, true);
        std::fs::write(&out, &image).expect("schreiben");
        println!("{out}: {} Sektoren (ISO 9660 + Joliet)", image.len() / 2048);
        return;
    }
    let ifo_header = |magic: &[u8], last_rel_sector: u32| {
        let mut h = magic.to_vec();
        h.resize(0x60, 0);
        h[0x0C..0x10].copy_from_slice(&last_rel_sector.to_be_bytes());
        h[0x21] = 0x11; // version 1.1
        h
    };
    let mut vmg = ifo_header(b"DVDVIDEO-VMG", 11);
    vmg[0x23] = 0xFD; // region mask: playable in region 2 only
    vmg[0x3F] = 1; // one title set
    vmg[0x40..0x50].copy_from_slice(b"SILBERLING-TEST\0");
    let vts = ifo_header(b"DVDVIDEO-VTS", 3091);
    let vob: Vec<u8> = (0..6 * 1024 * 1024u32).map(|i| (i / 2048) as u8).collect();
    let files = vec![
        ImageFile::new("VIDEO_TS/VIDEO_TS.IFO", vmg.clone(), 12 * 2048),
        ImageFile::new("VIDEO_TS/VIDEO_TS.BUP", vmg, 12 * 2048),
        ImageFile::new("VIDEO_TS/VTS_01_0.IFO", vts.clone(), 20 * 2048),
        ImageFile::new("VIDEO_TS/VTS_01_1.VOB", vob, 0),
        ImageFile::new("VIDEO_TS/VTS_01_0.BUP", vts, 20 * 2048),
        ImageFile::new("AUDIO_TS/", Vec::new(), 0),
    ];
    let image = build_image("SILBERLING_TEST", &files, true);
    std::fs::write(&out, &image).expect("schreiben");
    println!("{out}: {} Sektoren", image.len() / 2048);
}

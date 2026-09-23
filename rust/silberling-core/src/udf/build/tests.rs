use super::*;
use crate::source::{ReadError, SectorSource};
use crate::udf::UdfVolume;

/// Serves a layout like the burner would see it; file data from `data` (or zeros).
struct LayoutSource<'a> {
    layout: &'a UdfLayout,
    data: &'a dyn Fn(usize) -> Option<Vec<u8>>,
}

impl SectorSource for LayoutSource<'_> {
    fn describe(&self) -> String {
        "Layout".into()
    }

    fn sector_count(&mut self) -> u64 {
        self.layout.total_sectors as u64
    }

    fn read(&mut self, lba: u32, count: u32, buf: &mut [u8]) -> Result<(), ReadError> {
        for (i, s) in buf.as_chunks_mut::<SECTOR>().0.iter_mut().enumerate().take(count as usize) {
            let l = lba + i as u32;
            s.fill(0);
            if l < self.layout.front_sectors() {
                s.copy_from_slice(&self.layout.front[l as usize * SECTOR..(l as usize + 1) * SECTOR]);
            } else if l == self.layout.total_sectors - 1 {
                s.copy_from_slice(&self.layout.tail_anchor);
            } else if let Some(p) = self.layout.files.iter().find(|p| l >= p.lba && l < p.lba + p.sectors())
                && let Some(d) = (self.data)(p.entry)
            {
                let off = (l - p.lba) as usize * SECTOR;
                let end = (off + SECTOR).min(d.len());
                s[..end - off].copy_from_slice(&d[off..end]);
            }
        }
        Ok(())
    }
}

fn file(path: &str, size: u64) -> TreeEntry {
    TreeEntry { path: path.into(), is_dir: false, size, mtime_ms: 1_790_000_000_000 }
}

fn dir(path: &str) -> TreeEntry {
    TreeEntry { path: path.into(), is_dir: true, size: 0, mtime_ms: 0 }
}

fn content(i: usize, size: u64) -> Vec<u8> {
    (0..size).map(|b| (b as usize * 7 + i) as u8).collect()
}

#[test]
fn civil_dates_are_right() {
    assert_eq!(civil(0), (1970, 1, 1));
    // 2026-09-23 = day 20719.
    assert_eq!(civil(20_719), (2026, 9, 23));
    assert_eq!(civil(-1), (1969, 12, 31));
    let mut t = [0u8; 12];
    timestamp(&mut t, 1_790_163_296_789); // 2026-09-23 11:34:56.789 UTC
    assert_eq!(crate::udf::descriptors::timestamp(&t), "2026-09-23 11:34:56");
    assert_eq!(t[9], 78);
}

#[test]
fn a_data_folder_reads_back_with_our_reader() {
    let entries = vec![
        file("LIESMICH.txt", 6),
        dir("Fotos"),
        file("Fotos/Größe über alles.jpg", 5000),
        file("Fotos/日本/寿司.png", 3 * SECTOR as u64),
        dir("Leer"),
        file("Null.bin", 0),
    ];
    let layout = plan("MEINE DATEN", &entries, 1_790_000_000_000).unwrap();
    assert_eq!(layout.file_count, 4);
    assert_eq!(layout.dir_count, 4, "root, Fotos, 日本, Leer");
    assert_eq!(layout.total_sectors % 16, 0);
    let data = |i: usize| Some(content(i, entries[i].size));
    let mut src = LayoutSource { layout: &layout, data: &data };
    let vol = UdfVolume::open(&mut src).unwrap();
    assert_eq!(vol.logical.id, "MEINE DATEN");
    let root = vol.read_dir(&mut src, &vol.root()).unwrap();
    let names: Vec<&str> = root.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["LIESMICH.txt", "Fotos", "Leer", "Null.bin"]);
    let jpg = vol.lookup(&mut src, "Fotos/Größe über alles.jpg").unwrap();
    assert_eq!(jpg.size, 5000);
    assert_eq!(jpg.modified, "2026-09-21 14:13:20");
    let fe = vol.file_entry(&mut src, &jpg.icb).unwrap();
    assert_eq!(vol.read_data(&mut src, &fe, 1 << 20).unwrap(), content(2, 5000));
    let sushi = vol.lookup(&mut src, "Fotos/日本/寿司.png").unwrap();
    let fe = vol.file_entry(&mut src, &sushi.icb).unwrap();
    assert_eq!(vol.read_data(&mut src, &fe, 1 << 20).unwrap(), content(3, 3 * SECTOR as u64));
    let empty = vol.lookup(&mut src, "Null.bin").unwrap();
    assert_eq!(empty.size, 0);
    assert!(empty.extents.is_empty());
    let leer = vol.lookup(&mut src, "Leer").unwrap().icb;
    assert!(vol.read_dir(&mut src, &leer).unwrap().is_empty());
}

#[test]
fn a_file_over_one_gib_gets_several_extents_back_to_back() {
    let size = 2 * MAX_EXTENT + 12_345;
    let entries = vec![file("gross.mkv", size), file("klein.txt", 10)];
    let layout = plan("X", &entries, 0).unwrap();
    let data = |_: usize| None;
    let mut src = LayoutSource { layout: &layout, data: &data };
    let vol = UdfVolume::open(&mut src).unwrap();
    let e = vol.lookup(&mut src, "gross.mkv").unwrap();
    assert_eq!(e.size, size);
    assert_eq!(e.extents.len(), 3);
    assert!(e.is_contiguous());
    assert_eq!(e.extents.iter().map(|x| x.length as u64).sum::<u64>(), size);
    let small = vol.lookup(&mut src, "klein.txt").unwrap();
    assert_eq!(small.start_lba(), Some(e.extents[2].lba + e.extents[2].sectors()));
}

#[test]
fn video_ts_goes_first_in_player_order_upper_case_and_gets_audio_ts() {
    let s = SECTOR as u64;
    let entries = vec![
        file("Extras/info.txt", 100),
        file("video_ts/VTS_01_0.BUP", 10 * s),
        file("video_ts/VTS_01_1.VOB", 500 * s),
        file("video_ts/vts_01_0.ifo", 10 * s),
        file("video_ts/VIDEO_TS.BUP", 4 * s),
        file("video_ts/VIDEO_TS.IFO", 4 * s),
        file("video_ts/VTS_01_2.VOB", 300 * s),
        file("video_ts/VTS_01_0.VOB", 50 * s),
        file("video_ts/VIDEO_TS.VOB", 20 * s),
    ];
    let layout = plan("FILM", &entries, 0).unwrap();
    let v = layout.video_ts.as_ref().unwrap();
    assert_eq!((v.files, v.title_sets, v.has_audio_ts), (8, 1, false));
    let order: Vec<&str> = layout.files.iter().map(|p| entries[p.entry].path.rsplit('/').next().unwrap()).collect();
    assert_eq!(
        order,
        ["VIDEO_TS.IFO", "VIDEO_TS.VOB", "VIDEO_TS.BUP", "vts_01_0.ifo", "VTS_01_0.VOB", "VTS_01_1.VOB", "VTS_01_2.VOB", "VTS_01_0.BUP", "info.txt"]
    );
    for w in layout.files.windows(2).take(7) {
        assert_eq!(w[0].lba + w[0].sectors(), w[1].lba, "VIDEO_TS contiguous");
    }
    let data = |_: usize| None;
    let mut src = LayoutSource { layout: &layout, data: &data };
    let listing = crate::dvd::list(&mut src).unwrap();
    assert!(listing.has_video_ts && listing.files.len() == 8, "{listing:?}");
    let vol = UdfVolume::open(&mut src).unwrap();
    let root: Vec<String> = vol.read_dir(&mut src, &vol.root()).unwrap().into_iter().map(|e| e.name).collect();
    assert!(root.contains(&"VIDEO_TS".to_string()) && root.contains(&"AUDIO_TS".to_string()), "{root:?}");
    assert!(vol.lookup(&mut src, "VIDEO_TS/VTS_01_0.IFO").is_ok(), "upper-cased on the disc");
}

#[test]
fn duplicates_and_overlong_names_are_refused() {
    assert!(plan("X", &[file("a.txt", 1), file("a.txt", 2)], 0).unwrap_err().contains("doppelt"));
    let long = "x".repeat(300);
    assert!(plan("X", &[file(&long, 1)], 0).unwrap_err().contains("zu lang"));
}

#[test]
fn a_video_ts_without_ifo_is_warned_about() {
    let l = plan("X", &[file("VIDEO_TS/VTS_01_1.VOB", 2048), file("VIDEO_TS/notiz.txt", 3)], 0).unwrap();
    assert!(l.warnings.iter().any(|w| w.contains("ohne VIDEO_TS.IFO")), "{:?}", l.warnings);
    assert!(l.warnings.iter().any(|w| w.contains("NOTIZ.TXT")), "{:?}", l.warnings);
}

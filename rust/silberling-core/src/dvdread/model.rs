//! What the analysis reports, and how it is read out of libdvdread's IFO structures.
//! Title lengths and chapter times follow lsdvd/HandBrake: a title's PTTs point at
//! (PGC, program); a chapter is the program's cells, angle cells counted once.

use std::collections::BTreeSet;

use log::{debug, info, warn};
use serde::Serialize;

use super::{IoStats, Reader, ffi};
use crate::source::cache::CacheStats;

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiscInfo {
    pub volume_id: String,
    pub volume_set: String,
    /// libdvdread's DVDDiscID: MD5 over the IFO files, hex. Identifies a pressing.
    pub disc_id: String,
    pub provider: String,
    pub specification: String,
    pub title_sets: u16,
    /// Regions the disc allows (1–8).
    pub regions: Vec<u8>,
    pub first_play: String,
    pub titles: Vec<TitleInfo>,
    pub title_set_info: Vec<TitleSetInfo>,
    pub menus: Vec<MenuInfo>,
    /// Longest title (1-based), what "the film" usually is.
    pub main_title: Option<u16>,
    pub warnings: Vec<String>,
    pub ms: u64,
    pub io: IoStats,
    pub cache: CacheStats,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TitleInfo {
    /// 1-based, as VLC/dvdnav number titles (0 is the menu there).
    pub number: u16,
    pub title_set: u8,
    pub vts_ttn: u8,
    pub chapters: u16,
    pub angles: u8,
    pub duration_ms: u64,
    pub chapter_ms: Vec<u64>,
    pub pgcs: Vec<u16>,
    pub cells: u32,
    pub sectors: u64,
    pub video: VideoInfo,
    pub audio: Vec<AudioStream>,
    pub subtitles: Vec<SubStream>,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct VideoInfo {
    pub standard: String,
    pub aspect: String,
    pub resolution: String,
    pub mpeg: u8,
    pub letterboxed: bool,
    pub film: bool,
    pub display: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct AudioStream {
    /// Stream number 0–7 (what the DVD calls audio stream n).
    pub stream: u8,
    pub lang: String,
    pub format: String,
    pub channels: u8,
    pub sample_rate: u32,
    pub extension: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SubStream {
    /// Stream number 0–31.
    pub stream: u8,
    pub lang: String,
    pub extension: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TitleSetInfo {
    pub number: u8,
    pub titles: Vec<u16>,
    pub pgcs: u16,
    pub video: VideoInfo,
    pub audio: Vec<AudioStream>,
    pub subtitles: Vec<SubStream>,
    pub menu_video: VideoInfo,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MenuInfo {
    /// "VMGM" or "VTSM n".
    pub domain: String,
    pub lang: String,
    pub kinds: Vec<String>,
    pub pgcs: Vec<MenuPgc>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MenuPgc {
    pub number: u16,
    pub kind: String,
    pub duration_ms: u64,
    pub cells: u8,
    pub still: String,
    /// Buttons in the first NAV pack of the first cell (None = not read or no highlight info).
    pub buttons: Option<u8>,
    pub note: Option<String>,
}

pub(crate) fn lang(code: u16) -> String {
    let a = (code >> 8) as u8;
    let b = code as u8;
    if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() { format!("{}{}", a as char, b as char).to_ascii_lowercase() } else { String::new() }
}

fn bcd(v: u8) -> u64 {
    ((v >> 4) as u64) * 10 + (v & 0x0F) as u64
}

/// dvd_time_t → ms. The two top bits of `frame_u` are the frame rate (1 = 25, 3 = 29.97).
pub(crate) fn time_ms(t: &ffi::dvd_time_t) -> u64 {
    let fps = match t.frame_u >> 6 {
        1 => 25.0,
        3 => 29.97,
        _ => 0.0,
    };
    let frames = bcd(t.frame_u & 0x3F) as f64;
    let whole = ((bcd(t.hour) * 60 + bcd(t.minute)) * 60 + bcd(t.second)) * 1000;
    whole + if fps > 0.0 { (frames * 1000.0 / fps).round() as u64 } else { 0 }
}

pub(crate) fn fmt_ms(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn video(v: &ffi::video_attr_t) -> VideoInfo {
    let pal = v.video_format() == 1;
    let height = if pal { 576 } else { 480 };
    let resolution = match v.picture_size() {
        0 => format!("720×{height}"),
        1 => format!("704×{height}"),
        2 => format!("352×{height}"),
        _ => format!("352×{}", height / 2),
    };
    let aspect = match v.display_aspect_ratio() {
        0 => "4:3",
        3 => "16:9",
        _ => "?",
    };
    let display = match (v.display_aspect_ratio(), v.permitted_df()) {
        (3, 0) => "Pan&Scan + Letterbox",
        (3, 1) => "nur Pan&Scan",
        (3, 2) => "nur Letterbox",
        (3, _) => "nur 16:9",
        _ => "",
    };
    VideoInfo {
        standard: if pal { "PAL" } else { "NTSC" }.into(),
        aspect: aspect.into(),
        resolution,
        mpeg: v.mpeg_version() + 1,
        letterboxed: v.letterboxed() == 1,
        film: v.film_mode() == 1,
        display: display.into(),
    }
}

fn audio(stream: u8, a: &ffi::audio_attr_t) -> AudioStream {
    let format = match a.audio_format() {
        0 => "AC-3",
        2 => "MPEG-1",
        3 => "MPEG-2",
        4 => "LPCM",
        6 => "DTS",
        _ => "?",
    };
    let extension = match a.code_extension {
        1 => "normal",
        2 => "für Sehbehinderte",
        3 => "Kommentar",
        4 => "Kommentar 2",
        _ => "",
    };
    AudioStream {
        stream,
        lang: if a.lang_type() == 1 { lang(a.lang_code) } else { String::new() },
        format: format.into(),
        channels: a.channels() + 1,
        sample_rate: if a.sample_frequency() == 1 { 96_000 } else { 48_000 },
        extension: extension.into(),
    }
}

fn subp(stream: u8, s: &ffi::subp_attr_t) -> SubStream {
    let extension = match s.code_extension {
        1 => "normal",
        2 => "groß",
        3 => "Kinder",
        5 => "Untertitel normal",
        6 => "Untertitel groß",
        7 => "Untertitel Kinder",
        9 => "erzwungen",
        13 => "Kommentar",
        14 => "Kommentar groß",
        15 => "Kommentar Kinder",
        _ => "",
    };
    SubStream { stream, lang: if s.type_() == 1 { lang(s.lang_code) } else { String::new() }, extension: extension.into() }
}

/// Cells of one PGC, as a slice (empty if the table is missing).
fn cells(pgc: &ffi::pgc_t) -> &[ffi::cell_playback_t] {
    if pgc.cell_playback.is_null() || pgc.nr_of_cells == 0 {
        return &[];
    }
    // SAFETY: libdvdread allocated nr_of_cells entries.
    unsafe { std::slice::from_raw_parts(pgc.cell_playback, pgc.nr_of_cells as usize) }
}

fn program_map(pgc: &ffi::pgc_t) -> &[u8] {
    if pgc.program_map.is_null() || pgc.nr_of_programs == 0 {
        return &[];
    }
    // SAFETY: nr_of_programs entries (pgc_program_map_t is uint8_t).
    unsafe { std::slice::from_raw_parts(pgc.program_map, pgc.nr_of_programs as usize) }
}

/// Only the first cell of an angle block counts toward play time.
fn counts(c: &ffi::cell_playback_t) -> bool {
    c.block_type() != 1 || c.block_mode() == 1
}

/// Time of program `pgn` (1-based) in `pgc`.
fn program_ms(pgc: &ffi::pgc_t, pgn: u16) -> u64 {
    let map = program_map(pgc);
    let cells = cells(pgc);
    let Some(&start) = map.get(pgn as usize - 1) else { return 0 };
    let end = map.get(pgn as usize).map(|&c| c as usize).unwrap_or(cells.len() + 1);
    cells.iter().enumerate().filter(|(i, c)| *i + 1 >= start as usize && *i + 1 < end && counts(c)).map(|(_, c)| time_ms(&c.playback_time)).sum()
}

fn pgcit_entries(pgcit: *const ffi::pgcit_t) -> &'static [ffi::pgci_srp_t] {
    if pgcit.is_null() {
        return &[];
    }
    // SAFETY: valid while the owning Ifo lives; callers don't keep the slice beyond that.
    let t = unsafe { &*pgcit };
    if t.pgci_srp.is_null() {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(t.pgci_srp, t.nr_of_pgci_srp as usize) }
}

fn menu_kind(entry_id: u8) -> &'static str {
    match entry_id & 0x0F {
        2 => "Titelmenü",
        3 => "Hauptmenü",
        4 => "Untertitelmenü",
        5 => "Tonmenü",
        6 => "Winkelmenü",
        7 => "Kapitelmenü",
        _ => "",
    }
}

fn still(t: u8) -> String {
    match t {
        0 => String::new(),
        255 => "Standbild ∞".into(),
        s => format!("Standbild {s} s"),
    }
}

pub(super) fn build(r: &mut Reader) -> Result<DiscInfo, String> {
    let mut info = DiscInfo { disc_id: r.disc_id().unwrap_or_default(), ..Default::default() };
    if let Some((name, set)) = r.volume_info() {
        info.volume_id = name;
        info.volume_set = set;
    }
    info!("Disc: Volume „{}“, Set „{}“, Disc-ID {}", info.volume_id, info.volume_set, info.disc_id);

    let vmg = r.ifo(0).ok_or_else(|| {
        warn!("Disc-Analyse: VIDEO_TS.IFO (und .BUP) nicht lesbar");
        "VIDEO_TS.IFO nicht lesbar".to_string()
    })?;
    let vt = vmg.tables();
    // SAFETY: ifoOpen(0) succeeded → vmgi_mat and tt_srpt are set (mandatory tables).
    let mat = unsafe { &*vt.vmgi_mat };
    info.title_sets = mat.vmg_nr_of_title_sets;
    info.provider = mat.provider_identifier.iter().take_while(|&&c| c != 0).map(|&c| c as u8 as char).collect::<String>().trim().to_string();
    info.specification = format!("{}.{}", mat.specification_version >> 4, mat.specification_version & 0x0F);
    let region_mask = (mat.vmg_category >> 16) as u8;
    info.regions = (0..8).filter(|i| region_mask & (1 << i) == 0).map(|i| i + 1).collect();
    info!(
        "VMG: Spezifikation {}, Anbieter „{}“, {} Titelsätze, Regionen {:?} (Maske 0x{region_mask:02X}), Volume {}/{}, Seite {}",
        info.specification, info.provider, info.title_sets, info.regions, { mat.vmg_this_volume_nr }, { mat.vmg_nr_of_volumes }, mat.disc_side
    );
    info.first_play = if vt.first_play_pgc.is_null() {
        "keine".into()
    } else {
        // SAFETY: non-null PGC from libdvdread.
        let fp = unsafe { &*vt.first_play_pgc };
        let cmds = if fp.command_tbl.is_null() { 0 } else { unsafe { (*fp.command_tbl).nr_of_pre } };
        format!("{} Vor-Befehle, {} Zellen", cmds, fp.nr_of_cells)
    };
    info!("First-Play-PGC: {}", info.first_play);

    // SAFETY: mandatory table.
    let tt = unsafe { &*vt.tt_srpt };
    let entries: &[ffi::title_info_t] = if tt.title.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(tt.title, tt.nr_of_srpts as usize) } };
    info!("Titeltabelle (TT_SRPT): {} Titel", entries.len());
    info.menus.extend(menus(r, "VMGM".into(), 0, vt.pgci_ut));

    let mut vts_cache: Vec<Option<super::Ifo>> = (0..=info.title_sets).map(|_| None).collect();
    let mut vts_failed = BTreeSet::new();
    for (i, e) in entries.iter().enumerate() {
        let number = i as u16 + 1;
        let ts = e.title_set_nr;
        let mut t = TitleInfo { number, title_set: ts, vts_ttn: e.vts_ttn, chapters: e.nr_of_ptts, angles: e.nr_of_angles, ..Default::default() };
        let pb = &e.pb_ty;
        if pb.multi_or_random_pgc_title() == 1 {
            t.flags.push("mehrere/zufällige PGCs".into());
        }
        if pb.title_or_time_play() == 1 {
            t.flags.push("Zeitsuche verboten".into());
        }
        if pb.chapter_search_or_play() == 1 {
            t.flags.push("Kapitelsuche verboten".into());
        }
        if ts == 0 || ts as u16 > info.title_sets {
            info.warnings.push(format!("Titel {number}: ungültiger Titelsatz {ts}"));
            info.titles.push(t);
            continue;
        }
        if vts_cache[ts as usize].is_none() && !vts_failed.contains(&ts) {
            match r.ifo(ts as i32) {
                Some(ifo) => {
                    let ts_info = title_set(r, ts, &ifo, &mut info);
                    info.title_set_info.push(ts_info);
                    vts_cache[ts as usize] = Some(ifo);
                }
                None => {
                    warn!("VTS_{ts:02}_0.IFO nicht lesbar");
                    info.warnings.push(format!("VTS_{ts:02}_0.IFO nicht lesbar"));
                    vts_failed.insert(ts);
                }
            }
        }
        if let Some(ifo) = vts_cache[ts as usize].as_ref() {
            fill_title(&mut t, ifo, &mut info.warnings);
        }
        info!(
            "Titel {:>2}: VTS {} / TTN {}, {} Kapitel, {} Winkel, {} ({} ms), PGCs {:?}, {} Zellen, {} Sektoren, Bild {} {} {}, Ton [{}], Untertitel [{}]{}",
            t.number,
            t.title_set,
            t.vts_ttn,
            t.chapters,
            t.angles,
            fmt_ms(t.duration_ms),
            t.duration_ms,
            t.pgcs,
            t.cells,
            t.sectors,
            t.video.standard,
            t.video.resolution,
            t.video.aspect,
            t.audio.iter().map(|a| format!("#{} {} {} {}ch{}", a.stream, if a.lang.is_empty() { "?" } else { &a.lang }, a.format, a.channels, if a.extension.is_empty() || a.extension == "normal" { String::new() } else { format!(" ({})", a.extension) })).collect::<Vec<_>>().join(", "),
            t.subtitles.iter().map(|s| format!("#{} {}{}", s.stream, if s.lang.is_empty() { "?" } else { &s.lang }, if s.extension.is_empty() || s.extension == "normal" { String::new() } else { format!(" ({})", s.extension) })).collect::<Vec<_>>().join(", "),
            if t.flags.is_empty() { String::new() } else { format!(", {}", t.flags.join(", ")) }
        );
        debug!("Titel {} Kapitelzeiten: {}", t.number, t.chapter_ms.iter().map(|&m| fmt_ms(m)).collect::<Vec<_>>().join(" "));
        info.titles.push(t);
    }
    info.main_title = info.titles.iter().filter(|t| t.duration_ms > 0).max_by_key(|t| t.duration_ms).map(|t| t.number);
    for w in &info.warnings {
        warn!("Disc-Analyse: {w}");
    }
    Ok(info)
}

fn title_set(r: &mut Reader, ts: u8, ifo: &super::Ifo, info: &mut DiscInfo) -> TitleSetInfo {
    let t = ifo.tables();
    let mut out = TitleSetInfo { number: ts, ..Default::default() };
    if !t.vtsi_mat.is_null() {
        // SAFETY: non-null from libdvdread.
        let m = unsafe { &*t.vtsi_mat };
        out.video = video(&m.vts_video_attr);
        out.menu_video = video(&m.vtsm_video_attr);
        out.audio = m.vts_audio_attr.iter().take(m.nr_of_vts_audio_streams.min(8) as usize).enumerate().map(|(i, a)| audio(i as u8, a)).collect();
        out.subtitles = m.vts_subp_attr.iter().take(m.nr_of_vts_subp_streams.min(32) as usize).enumerate().map(|(i, s)| subp(i as u8, s)).collect();
    }
    out.pgcs = pgcit_entries(t.vts_pgcit).len() as u16;
    info!(
        "VTS {ts}: {} PGCs, Bild {} {} {} MPEG-{}{}, {} Tonspuren [{}], {} Untertitel [{}]",
        out.pgcs,
        out.video.standard,
        out.video.resolution,
        out.video.aspect,
        out.video.mpeg,
        if out.video.display.is_empty() { String::new() } else { format!(" ({})", out.video.display) },
        out.audio.len(),
        out.audio.iter().map(|a| format!("{} {} {}ch", if a.lang.is_empty() { "?" } else { &a.lang }, a.format, a.channels)).collect::<Vec<_>>().join(", "),
        out.subtitles.len(),
        out.subtitles.iter().map(|s| if s.lang.is_empty() { "?".to_string() } else { s.lang.clone() }).collect::<Vec<_>>().join(", ")
    );
    info.menus.extend(menus(r, format!("VTSM {ts}"), ts as i32, t.pgci_ut));
    out
}

fn fill_title(t: &mut TitleInfo, ifo: &super::Ifo, warnings: &mut Vec<String>) {
    let tables = ifo.tables();
    if tables.vts_ptt_srpt.is_null() || tables.vts_pgcit.is_null() {
        warnings.push(format!("Titel {}: PTT- oder PGC-Tabelle fehlt", t.number));
        return;
    }
    // SAFETY: non-null tables from libdvdread.
    let ptt_srpt = unsafe { &*tables.vts_ptt_srpt };
    let ttn = t.vts_ttn as usize;
    if ttn == 0 || ttn > ptt_srpt.nr_of_srpts as usize || ptt_srpt.title.is_null() {
        warnings.push(format!("Titel {}: TTN {ttn} fehlt in VTS_PTT_SRPT ({} Einträge)", t.number, { ptt_srpt.nr_of_srpts }));
        return;
    }
    let ttu = unsafe { &*ptt_srpt.title.add(ttn - 1) };
    let ptts: &[ffi::ptt_info_t] = if ttu.ptt.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(ttu.ptt, ttu.nr_of_ptts as usize) } };
    if ptts.len() != t.chapters as usize {
        warnings.push(format!("Titel {}: TT_SRPT nennt {} Kapitel, VTS_PTT_SRPT {}", t.number, t.chapters, ptts.len()));
        t.chapters = ptts.len() as u16;
    }
    let srps = pgcit_entries(tables.vts_pgcit);
    let pgc_of = |n: u16| srps.get(n as usize - 1).filter(|s| !s.pgc.is_null()).map(|s| unsafe { &*s.pgc });
    let mut seen = BTreeSet::new();
    for p in ptts {
        match (p.pgcn, pgc_of(p.pgcn)) {
            (n, Some(pgc)) if n > 0 => {
                t.chapter_ms.push(program_ms(pgc, p.pgn));
                if seen.insert(n) {
                    t.pgcs.push(n);
                }
            }
            (n, _) => {
                warnings.push(format!("Titel {}: Kapitel verweist auf PGC {n}, die es nicht gibt", t.number));
                t.chapter_ms.push(0);
            }
        }
    }
    let mut audio_on = [false; 8];
    let mut subp_on = [false; 32];
    for &n in &t.pgcs {
        let Some(pgc) = pgc_of(n) else { continue };
        t.duration_ms += time_ms(&pgc.playback_time);
        let cells = cells(pgc);
        t.cells += cells.len() as u32;
        t.sectors += cells.iter().filter(|c| counts(c)).map(|c| (c.last_sector.saturating_sub(c.first_sector) + 1) as u64).sum::<u64>();
        let (audio_control, subp_control) = (pgc.audio_control, pgc.subp_control);
        for (i, a) in audio_control.into_iter().enumerate() {
            audio_on[i] |= a & 0x8000 != 0;
        }
        for (i, s) in subp_control.into_iter().enumerate() {
            subp_on[i] |= s & 0x8000_0000 != 0;
        }
    }
    if !tables.vtsi_mat.is_null() {
        let m = unsafe { &*tables.vtsi_mat };
        t.video = video(&m.vts_video_attr);
        t.audio = m.vts_audio_attr.iter().enumerate().take(m.nr_of_vts_audio_streams.min(8) as usize).filter(|(i, _)| audio_on[*i]).map(|(i, a)| audio(i as u8, a)).collect();
        t.subtitles = m.vts_subp_attr.iter().enumerate().take(m.nr_of_vts_subp_streams.min(32) as usize).filter(|(i, _)| subp_on[*i]).map(|(i, s)| subp(i as u8, s)).collect();
    }
    let sum: u64 = t.chapter_ms.iter().sum();
    if t.duration_ms > 0 && sum.abs_diff(t.duration_ms) > 2000 {
        debug!("Titel {}: Summe der Kapitel {} ≠ PGC-Zeit {} (Zellen außerhalb von Kapiteln oder Winkel)", t.number, fmt_ms(sum), fmt_ms(t.duration_ms));
    }
}

/// Menu language units of one domain, with the button count of each menu's first NAV pack.
fn menus(r: &mut Reader, domain: String, title_set: i32, ut: *mut ffi::pgci_ut_t) -> Vec<MenuInfo> {
    if ut.is_null() {
        debug!("{domain}: keine Menüs");
        return Vec::new();
    }
    // SAFETY: non-null table from libdvdread.
    let ut = unsafe { &*ut };
    let lus: &[ffi::pgci_lu_t] = if ut.lu.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(ut.lu, ut.nr_of_lus as usize) } };
    let mut out = Vec::new();
    for (li, lu) in lus.iter().enumerate() {
        let exists = lu.exists;
        let mut kinds = Vec::new();
        if title_set == 0 {
            if exists & 0x80 != 0 {
                kinds.push("Titelmenü".to_string());
            }
        } else {
            for (bit, name) in [(0x80, "Hauptmenü"), (0x40, "Untertitelmenü"), (0x20, "Tonmenü"), (0x10, "Winkelmenü"), (0x08, "Kapitelmenü")] {
                if exists & bit != 0 {
                    kinds.push(name.to_string());
                }
            }
        }
        let mut m = MenuInfo { domain: domain.clone(), lang: lang(lu.lang_code), kinds, pgcs: Vec::new() };
        // Buttons only for the first language unit: each read can be a drive seek.
        for (pi, srp) in pgcit_entries(lu.pgcit).iter().enumerate() {
            if srp.pgc.is_null() {
                continue;
            }
            let pgc = unsafe { &*srp.pgc };
            let mut p = MenuPgc {
                number: pi as u16 + 1,
                kind: menu_kind(srp.entry_id).into(),
                duration_ms: time_ms(&pgc.playback_time),
                cells: pgc.nr_of_cells,
                still: still(pgc.still_time),
                ..Default::default()
            };
            if li == 0
                && let Some(first) = cells(pgc).first()
            {
                match r.menu_pci(title_set, first.first_sector) {
                    Ok(pci) => {
                        let gi = &pci.hli.hl_gi;
                        if gi.hli_ss & 0x03 != 0 {
                            p.buttons = Some(gi.btn_ns);
                        } else {
                            p.note = Some("keine Hervorhebungs-Info im ersten NAV-Pack".into());
                        }
                    }
                    Err(e) => p.note = Some(e),
                }
            }
            debug!(
                "{domain} [{}] PGC {}: {}{}, {} Zellen, {}{}{}{}",
                m.lang,
                p.number,
                if p.kind.is_empty() { "–" } else { &p.kind },
                if srp.entry_id & 0x80 != 0 { " (Einstieg)" } else { "" },
                p.cells,
                fmt_ms(p.duration_ms),
                if p.still.is_empty() { String::new() } else { format!(", {}", p.still) },
                p.buttons.map(|b| format!(", {b} Knöpfe")).unwrap_or_default(),
                p.note.as_ref().map(|n| format!(" ({n})")).unwrap_or_default()
            );
            m.pgcs.push(p);
        }
        info!(
            "{domain} Sprache „{}“: {} Menü-PGCs, Arten [{}], Knöpfe {:?}",
            m.lang,
            m.pgcs.len(),
            m.kinds.join(", "),
            m.pgcs.iter().filter_map(|p| p.buttons).collect::<Vec<_>>()
        );
        out.push(m);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_languages() {
        let t = ffi::dvd_time_t { hour: 0x02, minute: 0x01, second: 0x22, frame_u: 0x40 | 0x12 };
        assert_eq!(time_ms(&t), ((2 * 60 + 1) * 60 + 22) * 1000 + 480);
        let ntsc = ffi::dvd_time_t { hour: 0, minute: 0, second: 0x01, frame_u: 0xC0 | 0x15 };
        assert_eq!(time_ms(&ntsc), 1000 + 501);
        assert_eq!(lang(u16::from_be_bytes(*b"de")), "de");
        assert_eq!(lang(0), "");
        assert_eq!(fmt_ms(7_282_000), "2:01:22");
    }
}

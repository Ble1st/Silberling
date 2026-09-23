//! ISO 9660 + Joliet next to UDF on a folder burn (Phase 8.5, "UDF bridge"): the same file data,
//! a second directory tree for everything that does not read UDF – old standalone players, car
//! stereos, older OSes. DVD-Video specifies exactly this (UDF 1.02 + ISO 9660).
//!
//! Only the **metadata** is built here, as one region the caller places (see `udf::build`):
//! path tables (L and M, per tree), then the directories of the primary tree, then those of the
//! Joliet tree. The descriptors (PVD at 16, Joliet SVD at 17, terminator at 18) are returned
//! separately. The region's size does not depend on where it or the files end up, so the caller
//! can measure first and place afterwards.
//!
//! Names:
//! - primary tree: ISO level 2 – upper case d-characters, up to 30 characters, `;1`. Clashes
//!   after mangling get `~1`, `~2` … (`Foto 1.jpg` and `foto_1.jpg` would both be `FOTO_1.JPG`).
//! - Joliet: the real name in UCS-2, cut to 64 characters, `* / : ; ? \` replaced by `_`.
//! - Files of 4 GiB and more get several directory records (multi-extent, flag 0x80).

use std::collections::BTreeSet;

use log::{debug, info, warn};

use crate::source::SECTOR;

/// Largest extent one directory record describes, a whole number of sectors.
pub const MAX_ISO_EXTENT: u64 = 0xFFFF_F800;
const MAX_PRIMARY: usize = 30;
const MAX_JOLIET: usize = 64;
/// ECMA-119 allows 8 directory levels; deeper trees still work on most readers.
const MAX_DEPTH: usize = 8;

/// The tree as `udf::build` sees it; `lba` is the absolute start of a file's data.
pub struct BridgeNode {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub mtime_ms: i64,
    pub parent: usize,
    pub children: Vec<usize>,
    pub lba: u32,
}

pub struct Bridge {
    /// `(lba, sector)` for 16, 17 and 18.
    pub descriptors: Vec<(u32, Vec<u8>)>,
    /// Path tables and directories, to be placed at the `start` given to [`build`].
    pub region: Vec<u8>,
    pub renamed: usize,
    pub warnings: Vec<String>,
}

/// Sectors taken by descriptors in front of the UDF recognition sequence (PVD, SVD, terminator).
pub const DESCRIPTOR_SECTORS: u32 = 3;

fn both32(v: u32) -> [u8; 8] {
    let mut b = [0u8; 8];
    b[..4].copy_from_slice(&v.to_le_bytes());
    b[4..].copy_from_slice(&v.to_be_bytes());
    b
}

fn both16(v: u16) -> [u8; 4] {
    let mut b = [0u8; 4];
    b[..2].copy_from_slice(&v.to_le_bytes());
    b[2..].copy_from_slice(&v.to_be_bytes());
    b
}

/// 7-byte recording date, UTC.
fn short_date(ms: i64) -> [u8; 7] {
    let (y, mo, d, h, mi, s) = crate::udf::build::utc(ms);
    [(y - 1900).clamp(0, 255) as u8, mo as u8, d as u8, h as u8, mi as u8, s as u8, 0]
}

/// 17-byte descriptor date.
fn long_date(ms: i64) -> [u8; 17] {
    let (y, mo, d, h, mi, s) = crate::udf::build::utc(ms);
    let mut out = [0u8; 17];
    out[..16].copy_from_slice(format!("{y:04}{mo:02}{d:02}{h:02}{mi:02}{s:02}00").as_bytes());
    out
}

fn d_chars(s: &str, allow_dot: bool) -> String {
    s.chars()
        .map(|c| {
            let c = c.to_ascii_uppercase();
            if c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || (allow_dot && c == '.') { c } else { '_' }
        })
        .collect()
}

/// Level-2 name without version; `(base, ext)` for files.
fn primary_parts(name: &str, is_dir: bool) -> (String, String) {
    if is_dir {
        let mut b = d_chars(name, false);
        b.truncate(MAX_PRIMARY);
        return (b, String::new());
    }
    let (base, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    };
    let mut ext = d_chars(ext, false);
    ext.truncate(8);
    let mut base = d_chars(base, false);
    base.truncate(MAX_PRIMARY - 1 - ext.len());
    if base.is_empty() {
        base.push('_');
    }
    (base, ext)
}

fn joliet_clean(name: &str) -> String {
    name.chars().map(|c| if matches!(c, '*' | '/' | ':' | ';' | '?' | '\\') || (c as u32) < 0x20 { '_' } else { c }).collect()
}

/// Unique names per directory and tree: `names[tree][node]` as they go on the disc (without `;1`).
fn assign_names(nodes: &[BridgeNode], renamed: &mut usize) -> [Vec<String>; 2] {
    let mut primary = vec![String::new(); nodes.len()];
    let mut joliet = vec![String::new(); nodes.len()];
    for dir in (0..nodes.len()).filter(|&d| nodes[d].is_dir) {
        let mut used_p = BTreeSet::new();
        let mut used_j = BTreeSet::new();
        for &c in &nodes[dir].children {
            let n = &nodes[c];
            let (base, ext) = primary_parts(&n.name, n.is_dir);
            let join = |b: &str| if n.is_dir { b.to_string() } else { format!("{b}.{ext}") };
            let mut cand = join(&base);
            let mut k = 1;
            while !used_p.insert(cand.clone()) {
                let suffix = format!("~{k}");
                let keep = base.chars().count().min(MAX_PRIMARY - suffix.len() - if n.is_dir { 0 } else { ext.len() + 1 });
                cand = join(&format!("{}{suffix}", base.chars().take(keep).collect::<String>()));
                k += 1;
            }
            if cand != n.name {
                *renamed += 1;
            }
            primary[c] = cand;

            let clean = joliet_clean(&n.name);
            let mut cand: String = clean.chars().take(MAX_JOLIET).collect();
            let mut k = 1;
            while !used_j.insert(cand.to_lowercase()) {
                let suffix = format!("~{k}");
                let (stem, ext) = match clean.rfind('.') {
                    Some(i) if i > 0 && !n.is_dir => (&clean[..i], &clean[i..]),
                    _ => (clean.as_str(), ""),
                };
                let room = MAX_JOLIET.saturating_sub(suffix.chars().count() + ext.chars().count());
                cand = format!("{}{suffix}{ext}", stem.chars().take(room).collect::<String>());
                k += 1;
            }
            joliet[c] = cand;
        }
    }
    [primary, joliet]
}

fn id_bytes(name: &str, is_dir: bool, tree: usize) -> Vec<u8> {
    let n = if is_dir { name.to_string() } else { format!("{name};1") };
    if tree == 0 { n.into_bytes() } else { n.encode_utf16().flat_map(|u| u.to_be_bytes()).collect() }
}

fn record(id: &[u8], lba: u32, size: u32, is_dir: bool, more: bool, date: [u8; 7]) -> Vec<u8> {
    let len = 33 + id.len() + (id.len() + 1) % 2;
    let mut r = vec![0u8; len];
    r[0] = len as u8;
    r[2..10].copy_from_slice(&both32(lba));
    r[10..18].copy_from_slice(&both32(size));
    r[18..25].copy_from_slice(&date);
    r[25] = if is_dir { 0x02 } else { 0 } | if more { 0x80 } else { 0 };
    r[28..32].copy_from_slice(&both16(1));
    r[32] = id.len() as u8;
    r[33..33 + id.len()].copy_from_slice(id);
    r
}

/// Records packed into sectors; a record never crosses a sector boundary.
fn pack(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for r in records {
        let used = out.len() % SECTOR;
        if used + r.len() > SECTOR {
            out.resize(out.len() + SECTOR - used, 0);
        }
        out.extend_from_slice(r);
    }
    let padded = out.len().div_ceil(SECTOR).max(1) * SECTOR;
    out.resize(padded, 0);
    out
}

struct Tree<'a> {
    nodes: &'a [BridgeNode],
    names: &'a [String],
    tree: usize,
    /// Directory lba and size per node (dirs only).
    dir_at: Vec<(u32, u32)>,
}

impl Tree<'_> {
    fn sorted_children(&self, dir: usize) -> Vec<usize> {
        let mut c = self.nodes[dir].children.clone();
        c.sort_by_key(|&i| id_bytes(&self.names[i], self.nodes[i].is_dir, self.tree));
        c
    }

    fn records(&self, dir: usize) -> Vec<Vec<u8>> {
        let me = &self.nodes[dir];
        let (lba, size) = self.dir_at[dir];
        let (plba, psize) = self.dir_at[me.parent];
        let mut out = vec![record(&[0], lba, size, true, false, short_date(me.mtime_ms)), record(&[1], plba, psize, true, false, short_date(self.nodes[me.parent].mtime_ms))];
        for c in self.sorted_children(dir) {
            let n = &self.nodes[c];
            let id = id_bytes(&self.names[c], n.is_dir, self.tree);
            let date = short_date(n.mtime_ms);
            if n.is_dir {
                let (l, s) = self.dir_at[c];
                out.push(record(&id, l, s, true, false, date));
                continue;
            }
            // Multi-extent for 4 GiB and more; an empty file gets one record without data.
            let mut left = n.size;
            let mut lba = n.lba;
            loop {
                let part = left.min(MAX_ISO_EXTENT);
                left -= part;
                out.push(record(&id, if part == 0 && n.size == 0 { 0 } else { lba }, part as u32, false, left > 0, date));
                lba += part.div_ceil(SECTOR as u64) as u32;
                if left == 0 {
                    break;
                }
            }
        }
        out
    }

    /// Breadth first, children sorted: the order path tables need.
    fn bfs(&self) -> Vec<usize> {
        let mut order = vec![0];
        let mut i = 0;
        while i < order.len() {
            let d = order[i];
            order.extend(self.sorted_children(d).into_iter().filter(|&c| self.nodes[c].is_dir));
            i += 1;
        }
        order
    }

    fn path_table(&self, order: &[usize], big_endian: bool) -> Vec<u8> {
        let mut t = Vec::new();
        for &d in order {
            let id = if d == 0 { vec![0] } else { id_bytes(&self.names[d], true, self.tree) };
            let parent_no = order.iter().position(|&p| p == self.nodes[d].parent).unwrap_or(0) as u16 + 1;
            let lba = self.dir_at[d].0;
            t.push(id.len() as u8);
            t.push(0);
            t.extend_from_slice(&if big_endian { lba.to_be_bytes() } else { lba.to_le_bytes() });
            t.extend_from_slice(&if big_endian { parent_no.to_be_bytes() } else { parent_no.to_le_bytes() });
            t.extend_from_slice(&id);
            if id.len() % 2 == 1 {
                t.push(0);
            }
        }
        t
    }
}

fn put_text(d: &mut [u8], s: &str, joliet: bool) {
    if joliet {
        for pair in d.as_chunks_mut::<2>().0 {
            *pair = [0, b' '];
        }
        for (i, u) in s.encode_utf16().take(d.len() / 2).enumerate() {
            d[i * 2..i * 2 + 2].copy_from_slice(&u.to_be_bytes());
        }
    } else {
        d.fill(b' ');
        for (i, b) in s.bytes().take(d.len()).enumerate() {
            d[i] = b;
        }
    }
}

/// Builds the bridge for the tree, with the region starting at absolute sector `start` and a
/// disc of `total` sectors.
pub fn build(nodes: &[BridgeNode], volume_id: &str, start: u32, total: u32, now_ms: i64) -> Bridge {
    let mut renamed = 0;
    let names = assign_names(nodes, &mut renamed);
    let mut warnings = Vec::new();
    let depth = |mut n: usize| {
        let mut d = 0;
        while n != 0 {
            n = nodes[n].parent;
            d += 1;
        }
        d
    };
    if let Some(deep) = (0..nodes.len()).filter(|&n| nodes[n].is_dir).map(depth).max()
        && deep >= MAX_DEPTH
    {
        warnings.push(format!("Ordner {deep} Ebenen tief – ISO 9660 erlaubt 8; UDF und die meisten Leser stört das nicht"));
    }

    // Directory sizes first (independent of positions), then positions.
    let mut trees: Vec<Tree> = (0..2).map(|t| Tree { nodes, names: &names[t], tree: t, dir_at: vec![(0, 0); nodes.len()] }).collect();
    for t in trees.iter_mut() {
        for d in (0..nodes.len()).filter(|&d| nodes[d].is_dir) {
            let size = pack(&t.records(d)).len() as u32;
            t.dir_at[d].1 = size;
        }
    }
    let orders: Vec<Vec<usize>> = trees.iter().map(Tree::bfs).collect();
    let mut next = start;
    let mut tables = [[0u32; 2]; 2];
    let mut table_len = [0u32; 2];
    for (t, tree) in trees.iter().enumerate() {
        table_len[t] = tree.path_table(&orders[t], false).len() as u32;
        for slot in &mut tables[t] {
            *slot = next;
            next += table_len[t].div_ceil(SECTOR as u32).max(1);
        }
    }
    for (t, tree) in trees.iter_mut().enumerate() {
        for &d in &orders[t] {
            tree.dir_at[d].0 = next;
            next += tree.dir_at[d].1 / SECTOR as u32;
        }
    }

    let mut region = vec![0u8; (next - start) as usize * SECTOR];
    let at = |lba: u32| (lba - start) as usize * SECTOR;
    for (t, tree) in trees.iter().enumerate() {
        for (e, big) in [false, true].into_iter().enumerate() {
            let table = tree.path_table(&orders[t], big);
            let s = at(tables[t][e]);
            region[s..s + table.len()].copy_from_slice(&table);
        }
        for &d in &orders[t] {
            let bytes = pack(&tree.records(d));
            let s = at(tree.dir_at[d].0);
            region[s..s + bytes.len()].copy_from_slice(&bytes);
        }
    }

    let mut descriptors = Vec::new();
    let primary_volume: String = d_chars(volume_id, false).chars().take(32).collect();
    for (t, tree) in trees.iter().enumerate() {
        let j = t == 1;
        let mut d = vec![0u8; SECTOR];
        d[0] = if j { 2 } else { 1 };
        d[1..6].copy_from_slice(b"CD001");
        d[6] = 1;
        put_text(&mut d[8..40], "", j);
        put_text(&mut d[40..72], if j { volume_id } else { &primary_volume }, j);
        d[80..88].copy_from_slice(&both32(total));
        if j {
            d[88..91].copy_from_slice(b"%/E"); // UCS-2 level 3
        }
        d[120..124].copy_from_slice(&both16(1));
        d[124..128].copy_from_slice(&both16(1));
        d[128..132].copy_from_slice(&both16(SECTOR as u16));
        d[132..140].copy_from_slice(&both32(table_len[t]));
        d[140..144].copy_from_slice(&tables[t][0].to_le_bytes());
        d[148..152].copy_from_slice(&tables[t][1].to_be_bytes());
        let (root_lba, root_size) = tree.dir_at[0];
        d[156..190].copy_from_slice(&record(&[0], root_lba, root_size, true, false, short_date(now_ms)));
        for (range, s) in [(190..318, ""), (318..446, ""), (446..574, ""), (574..702, "SILBERLING"), (702..739, ""), (739..776, ""), (776..813, "")] {
            put_text(&mut d[range], s, j);
        }
        d[813..830].copy_from_slice(&long_date(now_ms));
        d[830..847].copy_from_slice(&long_date(now_ms));
        d[847..864].copy_from_slice(b"0000000000000000\0");
        d[864..881].copy_from_slice(b"0000000000000000\0");
        d[881] = 1;
        descriptors.push((16 + t as u32, d));
    }
    let mut term = vec![0u8; SECTOR];
    term[0] = 255;
    term[1..6].copy_from_slice(b"CD001");
    term[6] = 1;
    descriptors.push((18, term));

    debug!(
        "ISO-Brücke: Pfadtabellen {} + {} B, Verzeichnisse ab {}, Bereich {start}..{next} ({} Sektoren)",
        table_len[0],
        table_len[1],
        tables[1][1] + table_len[1].div_ceil(SECTOR as u32).max(1),
        next - start
    );
    if renamed > 0 {
        info!("ISO-Brücke: {renamed} Namen für ISO 9660 angepasst (Großbuchstaben/8.3-Zeichen); Joliet und UDF behalten die Originale");
    }
    for w in &warnings {
        warn!("ISO-Brücke: {w}");
    }
    Bridge { descriptors, region, renamed, warnings }
}

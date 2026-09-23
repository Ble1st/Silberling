//! Minimal ISO 9660 (+ Joliet) image writer – test infrastructure, like `udf::writer`.
//! Everything in memory: descriptors at 16.., path tables, directories of the primary tree,
//! directories of the Joliet tree, then the file data both trees point at. Output is
//! cross-checked with `7z l` (`examples/make_test_image.rs -- --iso9660`).

use crate::source::SECTOR;

pub struct IsoFile {
    /// `DIR/NAME`; a directory without files is given with [`IsoFile::dir`].
    pub path: String,
    pub is_dir: bool,
    pub data: Vec<u8>,
}

impl IsoFile {
    pub fn file(path: &str, data: Vec<u8>) -> Self {
        IsoFile { path: path.to_string(), is_dir: false, data }
    }
    pub fn dir(path: &str) -> Self {
        IsoFile { path: path.to_string(), is_dir: true, data: Vec::new() }
    }
}

struct Node {
    name: String,
    is_dir: bool,
    data: Vec<u8>,
    children: Vec<usize>,
    parent: usize,
    data_lba: u32,
    /// Per tree (0 = primary, 1 = Joliet): directory extent and size.
    dir_lba: [u32; 2],
    dir_size: [u32; 2],
}

const DATE: &[u8; 7] = &[126, 9, 23, 12, 0, 0, 0]; // 2026-09-23 12:00:00 UTC

/// 8.3-ish level-2 name: upper case d-characters, one dot for files, `;1` version.
fn primary_name(name: &str, is_dir: bool) -> Vec<u8> {
    let mut s: String = name
        .chars()
        .map(|c| {
            let c = c.to_ascii_uppercase();
            if c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || (c == '.' && !is_dir) { c } else { '_' }
        })
        .collect();
    if !is_dir && let Some(dot) = s.rfind('.') {
        let (base, ext) = s.split_at(dot);
        s = format!("{}{}", base.replace('.', "_"), ext);
    }
    s.truncate(30);
    if !is_dir {
        if !s.contains('.') {
            s.push('.');
        }
        s.push_str(";1");
    }
    s.into_bytes()
}

fn joliet_name(name: &str, is_dir: bool) -> Vec<u8> {
    let mut n: String = name.chars().take(64).collect();
    if !is_dir {
        n.push_str(";1");
    }
    n.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
}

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

fn record(id: &[u8], lba: u32, size: u32, is_dir: bool) -> Vec<u8> {
    let len = 33 + id.len() + (id.len() + 1) % 2;
    let mut r = vec![0u8; len];
    r[0] = len as u8;
    r[2..10].copy_from_slice(&both32(lba));
    r[10..18].copy_from_slice(&both32(size));
    r[18..25].copy_from_slice(DATE);
    r[25] = if is_dir { 0x02 } else { 0 };
    r[28..32].copy_from_slice(&both16(1));
    r[32] = id.len() as u8;
    r[33..33 + id.len()].copy_from_slice(id);
    r
}

fn name_of(n: &Node, tree: usize) -> Vec<u8> {
    if tree == 0 { primary_name(&n.name, n.is_dir) } else { joliet_name(&n.name, n.is_dir) }
}

/// Children sorted the way the tree wants them.
fn sorted(nodes: &[Node], dir: usize, tree: usize) -> Vec<usize> {
    let mut c = nodes[dir].children.clone();
    c.sort_by_key(|&i| name_of(&nodes[i], tree));
    c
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
    out
}

fn dir_records(nodes: &[Node], dir: usize, tree: usize) -> Vec<Vec<u8>> {
    let me = &nodes[dir];
    let parent = &nodes[me.parent];
    let mut recs = vec![
        record(&[0], me.dir_lba[tree], me.dir_size[tree], true),
        record(&[1], parent.dir_lba[tree], parent.dir_size[tree], true),
    ];
    for c in sorted(nodes, dir, tree) {
        let n = &nodes[c];
        let (lba, size) = if n.is_dir { (n.dir_lba[tree], n.dir_size[tree]) } else { (n.data_lba, n.data.len() as u32) };
        recs.push(record(&name_of(n, tree), lba, size, n.is_dir));
    }
    recs
}

/// Directories breadth first, each level's children in sorted order (path table order).
fn bfs(nodes: &[Node], tree: usize) -> Vec<usize> {
    let mut order = vec![0];
    let mut i = 0;
    while i < order.len() {
        let d = order[i];
        order.extend(sorted(nodes, d, tree).into_iter().filter(|&c| nodes[c].is_dir));
        i += 1;
    }
    order
}

fn path_table(nodes: &[Node], order: &[usize], tree: usize, big_endian: bool) -> Vec<u8> {
    let mut t = Vec::new();
    for &d in order {
        let id = if d == 0 { vec![0] } else { name_of(&nodes[d], tree) };
        let parent_no = order.iter().position(|&p| p == nodes[d].parent).unwrap() as u16 + 1;
        t.push(id.len() as u8);
        t.push(0);
        let lba = nodes[d].dir_lba[tree];
        t.extend_from_slice(&if big_endian { lba.to_be_bytes() } else { lba.to_le_bytes() });
        t.extend_from_slice(&if big_endian { parent_no.to_be_bytes() } else { parent_no.to_le_bytes() });
        t.extend_from_slice(&id);
        if id.len() % 2 == 1 {
            t.push(0);
        }
    }
    t
}

fn put_text(d: &mut [u8], s: &str, joliet: bool) {
    if joliet {
        for pair in d.as_chunks_mut::<2>().0 {
            pair.copy_from_slice(&[0, b' ']);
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

fn long_date(d: &mut [u8], set: bool) {
    d[..16].copy_from_slice(if set { b"2026092312000000" } else { b"0000000000000000" });
    d[16] = 0;
}

pub fn build_iso(volume_id: &str, files: &[IsoFile], joliet: bool) -> Vec<u8> {
    let mut nodes = vec![Node { name: String::new(), is_dir: true, data: Vec::new(), children: Vec::new(), parent: 0, data_lba: 0, dir_lba: [0; 2], dir_size: [0; 2] }];
    for f in files {
        let parts: Vec<&str> = f.path.split('/').filter(|p| !p.is_empty()).collect();
        let mut cur = 0;
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            let is_dir = !last || f.is_dir;
            let found = nodes[cur].children.iter().copied().find(|&c| nodes[c].name == *part);
            cur = match found {
                Some(c) => c,
                None => {
                    let data = if last && !f.is_dir { f.data.clone() } else { Vec::new() };
                    nodes.push(Node { name: part.to_string(), is_dir, data, children: Vec::new(), parent: cur, data_lba: 0, dir_lba: [0; 2], dir_size: [0; 2] });
                    let id = nodes.len() - 1;
                    nodes[cur].children.push(id);
                    id
                }
            };
        }
    }
    let trees: &[usize] = if joliet { &[0, 1] } else { &[0] };

    // Directory sizes do not depend on extents; compute them first.
    for &tree in trees {
        for d in 0..nodes.len() {
            if nodes[d].is_dir {
                let size = pack(&dir_records(&nodes, d, tree)).len().div_ceil(SECTOR) * SECTOR;
                nodes[d].dir_size[tree] = size as u32;
            }
        }
    }
    let orders: Vec<Vec<usize>> = trees.iter().map(|&t| bfs(&nodes, t)).collect();

    // Layout: 16 PVD, [17 SVD], terminator, path tables (L, M per tree), dirs, file data.
    let mut next = 16 + trees.len() as u32 + 1;
    let mut table_lba = [[0u32; 2]; 2];
    let mut table_size = [0u32; 2];
    for &tree in trees {
        table_size[tree] = path_table(&nodes, &orders[tree], tree, false).len() as u32;
        for slot in &mut table_lba[tree] {
            *slot = next;
            next += table_size[tree].div_ceil(SECTOR as u32);
        }
    }
    for &tree in trees {
        for &d in &orders[tree] {
            nodes[d].dir_lba[tree] = next;
            next += nodes[d].dir_size[tree] / SECTOR as u32;
        }
    }
    for n in nodes.iter_mut().filter(|n| !n.is_dir) {
        n.data_lba = next;
        next += (n.data.len().div_ceil(SECTOR) as u32).max(1);
    }
    let total = next;
    let mut img = vec![0u8; total as usize * SECTOR];
    let at = |lba: u32| lba as usize * SECTOR;

    for &tree in trees {
        let d = &mut img[at(16 + tree as u32)..at(17 + tree as u32)];
        let j = tree == 1;
        d[0] = if j { 2 } else { 1 };
        d[1..6].copy_from_slice(b"CD001");
        d[6] = 1;
        put_text(&mut d[8..40], "LINUX", j);
        put_text(&mut d[40..72], &if j { volume_id.to_string() } else { volume_id.to_ascii_uppercase() }, j);
        d[80..88].copy_from_slice(&both32(total));
        if j {
            d[88..91].copy_from_slice(b"%/E");
        }
        d[120..124].copy_from_slice(&both16(1));
        d[124..128].copy_from_slice(&both16(1));
        d[128..132].copy_from_slice(&both16(SECTOR as u16));
        d[132..140].copy_from_slice(&both32(table_size[tree]));
        d[140..144].copy_from_slice(&table_lba[tree][0].to_le_bytes());
        d[148..152].copy_from_slice(&table_lba[tree][1].to_be_bytes());
        d[156..190].copy_from_slice(&record(&[0], nodes[0].dir_lba[tree], nodes[0].dir_size[tree], true));
        for (range, s) in [(190..318, ""), (318..446, ""), (446..574, ""), (574..702, "SILBERLING TESTWRITER"), (702..739, ""), (739..776, ""), (776..813, "")] {
            put_text(&mut d[range], s, j);
        }
        long_date(&mut d[813..830], true);
        long_date(&mut d[830..847], true);
        long_date(&mut d[847..864], false);
        long_date(&mut d[864..881], false);
        d[881] = 1;
    }
    let term = at(16 + trees.len() as u32);
    img[term] = 255;
    img[term + 1..term + 6].copy_from_slice(b"CD001");
    img[term + 6] = 1;

    for &tree in trees {
        for (e, big) in [false, true].into_iter().enumerate() {
            let t = path_table(&nodes, &orders[tree], tree, big);
            let s = at(table_lba[tree][e]);
            img[s..s + t.len()].copy_from_slice(&t);
        }
        for &d in &orders[tree] {
            let bytes = pack(&dir_records(&nodes, d, tree));
            let s = at(nodes[d].dir_lba[tree]);
            img[s..s + bytes.len()].copy_from_slice(&bytes);
        }
    }
    for n in nodes.iter().filter(|n| !n.is_dir) {
        let s = at(n.data_lba);
        img[s..s + n.data.len()].copy_from_slice(&n.data);
    }
    img
}

//! Builds the UDF 1.02 image Silberling would burn from a folder (Phase 8), for checking the
//! production writer with `udfinfo`, `7z l` and a loop mount on the PC.
//! Usage: `cargo run --example make_folder_image -- ORDNER out.udf [VOLUME]`

use std::path::Path;
use std::time::UNIX_EPOCH;

use silberling_core::udf::build::{TreeEntry, plan, render};

fn walk(root: &Path, rel: &str, out: &mut Vec<(TreeEntry, std::path::PathBuf)>) {
    let mut items: Vec<_> = std::fs::read_dir(root.join(rel)).expect("Ordner lesen").map(|e| e.unwrap()).collect();
    items.sort_by_key(|e| e.file_name());
    for item in items {
        let name = item.file_name().to_string_lossy().to_string();
        let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        let meta = item.metadata().unwrap();
        let mtime_ms = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
        out.push((TreeEntry { path: path.clone(), is_dir: meta.is_dir(), size: if meta.is_dir() { 0 } else { meta.len() }, mtime_ms }, item.path()));
        if meta.is_dir() {
            walk(root, &path, out);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut found = Vec::new();
    walk(Path::new(&args[0]), "", &mut found);
    let entries: Vec<TreeEntry> = found.iter().map(|(e, _)| e.clone()).collect();
    let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    let layout = plan(args.get(2).map(String::as_str).unwrap_or("SILBERLING"), &entries, now).expect("Layout");
    let img = render(&layout, &|i| std::fs::read(&found[i].1).expect("Datei lesen"));
    std::fs::write(&args[1], &img).expect("schreiben");
    println!("{}: {} Sektoren, {} Dateien, {} Ordner, Warnungen: {:?}", args[1], layout.total_sectors, layout.file_count, layout.dir_count, layout.warnings);
}

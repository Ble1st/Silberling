//! Lists an image file the way the in-app explorer sees it, recursively, and optionally exports
//! one file. For checking real ISOs on the PC (`dd if=/dev/sr0 of=disc.iso` first for a disc).
//! Usage: `cargo run --example explore -- disc.iso [PFAD/IN/DER/DISC out.bin]`

use std::path::Path;
use std::sync::atomic::AtomicBool;

use silberling_core::discfs::DiscFs;
use silberling_core::source::SectorSource;
use silberling_core::source::iso::IsoFileSource;

fn walk(fs: &DiscFs, src: &mut dyn SectorSource, path: &str, depth: usize) {
    for e in fs.list(src, path).expect("auflisten") {
        println!("{}{}{}  {} B  {}", "  ".repeat(depth), e.name, if e.is_dir { "/" } else { "" }, e.size, e.modified);
        if e.is_dir {
            walk(fs, src, &format!("{path}/{}", e.name), depth + 1);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut src = IsoFileSource::open(Path::new(&args[0])).expect("öffnen");
    let fs = DiscFs::open(&mut src).expect("Dateisystem");
    println!("{} „{}“ {:?}", fs.info.filesystem, fs.info.volume_id, fs.info.also);
    walk(&fs, &mut src, "", 0);
    if let [_, inner, out] = args.as_slice() {
        let mut file = std::fs::File::create(out).expect("Ziel");
        let r = fs.export(&mut src, inner, &mut file, &mut |_| {}, &AtomicBool::new(false)).expect("Export");
        println!("{}", r.text);
    }
}

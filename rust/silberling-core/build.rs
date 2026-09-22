//! Builds the pinned libdvdread (rust/third_party/libdvdread, see PINNED.md there) as a static
//! library with the `cc` crate — for Android via cargo-ndk's CC_<target>, for host tests with
//! the system compiler. Symbols stay hidden: libVLC carries its own libdvdread in the same
//! process, and ours must neither export nor bind to it.

use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../third_party/libdvdread");
    let src = root.join("src");
    let files = [
        "bitreader.c",
        "dvd_input.c",
        "dvd_reader.c",
        "dvd_udf.c",
        "ifo_print.c",
        "ifo_read.c",
        "logger.c",
        "md5.c",
        "nav_print.c",
        "nav_read.c",
        "file/file_posix.c",
    ];
    let mut build = cc::Build::new();
    build
        .include(&root) // config.h
        .include(&src)
        .include(src.join("dvdread"))
        .define("_DEFAULT_SOURCE", None)
        .define("_LARGEFILE64_SOURCE", None)
        .define("_FILE_OFFSET_BITS", "64")
        .flag_if_supported("-std=c11")
        .flag("-fvisibility=hidden")
        // Upstream code, upstream warnings: not ours to fix, and cargo would print every one.
        .warnings(false)
        .flag_if_supported("-Wno-unused-parameter")
        .flag_if_supported("-Wno-sign-compare");
    for f in files {
        build.file(src.join(f));
    }
    build.compile("dvdread");
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-changed=build.rs");
}

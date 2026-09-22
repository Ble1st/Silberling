# libdvdread (gepinnt)

- Quelle: https://code.videolan.org/videolan/libdvdread.git
- Commit: 0f30df5 (2026-08-14, „nav_read: reuse the bitreader to read the hli_t structure“), Version 7.1.1
- Kopiert aus `referenz/libdvdread`: `src/` (ohne `meson.build`, ohne `file/file_win32.c`), `COPYING`, `AUTHORS`, `README.md`.
- Hinzugefügt: `config.h` (von Hand statt meson), `src/dvdread/version.h` (aus `version.h.in`, 7.1.1).
- Unverändert sonst. Build: `rust/silberling-core/build.rs` (Crate `cc`), Symbole versteckt
  (`-fvisibility=hidden`, kein `DVDREAD_API_EXPORT`), damit sie nicht mit dem libdvdread in libVLC kollidieren.
- Rust-Bindings: `rust/silberling-core/src/dvdread/ffi.rs`, erzeugt mit `tools/gen_dvdread_ffi.sh` (bindgen).
- Lizenz: GPL-2.0-or-later (siehe COPYING).

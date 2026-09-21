# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

Silberling is a personal Android app to **play and burn DVDs** via an external DVD drive connected over USB-OTG. It is one app in a personal suite of Android apps that each live in their own sibling folder (e.g. `../Dateimanager`, `../Galerie`) — this folder is a standalone Gradle project, not a module of anything else.

Roadmap and architecture decisions (playback via libVLC's own dvdnav fed by a Rust-backed seekable proxy FD, CSS in Rust, libdvdread as the only directly built C lib): see `PLAN.md`.

## Working rules

- **Rust, not C**, for all native logic we write. C only for integrated upstream projects (libdvdread; libdvdnav/libdvdcss run inside libVLC). C sources we build get pinned-copied into `rust/third_party/` — never build from `referenz/`.
- **Logging is a feature, not an afterthought.** Every new code path logs verbosely (every SCSI CDB/CSW/sense, every state change, timings) through the single Rust log sink. When in doubt, log more.
- **The user tests on-device; you can't.** The DVD drive occupies the phone's only USB port, so there is no cable adb while the drive is attached (wireless debugging may or may not be available). Every feature must be diagnosable purely from the in-app exported logs, which the user drops into `logs/` for you to read. End each step with a concrete test checklist (action → expected result → log lines to look for). Code above the USB layer should be testable via the ISO-file `SectorSource` with adb attached.

## Build & run

- `./gradlew :app:assembleDebug` — build the debug APK. This also builds `rust/` via the `cargoNdk<Variant>` task (cargo-ndk, arm64-v8a + x86_64, output under `app/build/generated/jniLibs/`) — no separate Rust step needed.
- `cd rust && cargo test` / `cargo clippy --all-targets` — host-side Rust tests and lints (run these for any Rust change; keep clippy at zero warnings). Single test: `cargo test <name>`.
- `./gradlew :app:installDebug` — build and install on a connected device/emulator.
- `./gradlew lint` — standard Android Lint (no ktlint/detekt configured).
- JVM unit tests live in `app/src/test`, run with `./gradlew :app:testDebugUnitTest` (single class: add `--tests "de.ble1st.silberling.SomeTest"`); instrumented tests go in `app/src/androidTest`, run with `./gradlew :app:connectedDebugAndroidTest` against a connected device/emulator.
- Needs a local Android SDK; path comes from `local.properties` (`sdk.dir`, machine-specific).
- Gradle provisions its own JDK toolchain (version 25, via `gradle/gradle-daemon-jvm.properties` + the foojay resolver plugin) — no manual JDK setup needed.

### Release signing

Release-signing secrets are never committed. They come from either environment variables (`SILBERLING_KEYSTORE_PATH`, `SILBERLING_KEYSTORE_PASSWORD`, `SILBERLING_KEY_ALIAS`, `SILBERLING_KEY_PASSWORD`) or an untracked `app/keystore.properties`. If none are present, `assembleRelease` silently falls back to debug signing (see `app/build.gradle.kts`) so release builds stay runnable without secrets.

## Architecture

Single-module Compose app (`:app`), package/applicationId `de.ble1st.silberling`, minSdk 26, target/compileSdk 37, Kotlin 2.4.20 / AGP 9.4.0, Material 3 (full version catalog in `gradle/libs.versions.toml`), plus the Rust crate `rust/silberling-core` (cdylib `libsilberling_core.so`, JNI entry points in `jni_api.rs`, Kotlin side `NativeBridge.kt`). Phases 0 (logging, UI shell), 1 (drive detection/eject) and 2 (sector reading, UDF, VIDEO_TS listing) are implemented and device-tested. Phase 3 (playback) is implemented on top of CSS, which was pulled forward from Phase 4 because the test disc is encrypted. See `PLAN.md` for status.

**Drive stack:** Kotlin `usb/DriveManager` owns discovery (attach/detach broadcasts, `device_filter.xml`), permission, Bulk-Only interface selection (`UsbDescriptors.select`) and `claimInterface`, then hands the usbfs fd to Rust (`nativeDriveOpen` → handle). Rust `usb/usbdevfs.rs` issues `USBDEVFS_*` ioctls on a dup of that fd, `usb/bot.rs` implements BOT (CBW/CSW, stall handling, reset recovery), `scsi/` holds CDB builders, sense decoding and MMC parsers, `drive/` adds sense-after-CHECK-CONDITION, UNIT ATTENTION retry, status/eject/load/diagnose. JNI (`jni_drive.rs`) keeps drives in a handle registry and returns JSON envelopes (`DriveModels.kt` parses them). All native drive calls run on one serial Kotlin dispatcher. `usb::bot::fake::FakeUsb` scripts a device for host tests.

**Reading discs:** everything above the USB layer reads through `source::SectorSource` (2048-byte sectors, typed `ReadError`); implemented by `Drive` (`drive/read.rs`: READ(10)/(12) in ≤32-sector chunks, retries with backoff, CSS-refused sectors 6F/03 → `ReadError::Scrambled`, never retried) and `source::iso::IsoFileSource` (SAF fd detached from Kotlin, `IsoManager`). `source::cache::CachedSource` adds block read-ahead. `udf/` parses ECMA-167/UDF (FE and EFE, short/long/embedded ADs), `dvd/` builds the VIDEO_TS listing and the read test. `udf::writer` + `examples/make_test_image.rs` generate UDF test images (no mkisofs/dvdauthor needed); `tests/fixtures/` holds an independent mkudffs image.

**CSS:** `css/` ports libdvdcss's protocol. It covers bus authentication (`authenticate`), the disc key (31 player keys) and title keys per VOB extent (`obtain_keys`, cached on the `Drive` until the medium changes). Raw REPORT/SEND KEY commands live in `drive/css_cmd.rs`. `css/cipher.rs` is checked against vectors generated from the original `css.c` (`tools/gen_css_vectors.py` → `css/test_vectors.rs`), and `css::sim::SimDrive` plays the drive side for host tests. Descrambling (`source/css.rs`) clears the PES scrambling bits afterwards, so VLC's bundled libdvdcss sees a clear disc and leaves the data alone.

**Playback:** `playback::DiscStream` turns a `SectorSource` (drive or ISO) into a byte stream with a read-ahead thread and a block cache, decrypting as it reads. `jni_stream.rs` exposes it with handles from 2_000_001; `nativeStreamRead` returns bytes or -errno, with no JSON. Kotlin `player/DiscProxyFd` serves it as a seekable fd (`StorageManager.openProxyFileDescriptor`). `player/PlaybackManager` feeds that fd to libVLC 4.0 EAP (3.x's dvdnav hangs on seamless menu cell changes, see PLAN.md) as `Media(fd)` with `:demux=dvd`, so VLC's own dvdnav runs the real menus: touch → `sendMouseEvent`, D-pad → `navigate`, menu → `setTitle(0)`. While playing, `DriveManager` is `busy = "Wiedergabe"`, so status polling doesn't compete with the stream.

**Logging (the backbone):** the Rust sink in `rust/silberling-core/src/logging/` owns the one session file (`files/logs/session-<ts>.log`, rotation into `-partN`, write-through). Kotlin logs via `SLog` → JNI into the same sink; Rust code uses the `log` crate macros (dependency crates are capped at INFO so `jni`'s internal TRACE chatter stays out). Also captured: Rust panics (with backtrace), fatal signals (marker line written async-signal-safely, then chained to debuggerd), stdout/stderr (C libraries), the process's own logcat (`logcat-<ts>.log`, e.g. for libVLC), and previous-process exit reasons + native tombstones (`ExitReasonReporter`). The line format is defined in `format.rs` and parsed again by `LogLineParser.kt` — change both together. The in-app Logs tab has a live viewer, "Marker setzen", "Logs teilen" (ZIP via FileProvider), a runtime level switch and (debug builds) crash tests.

**The constraint that drives the whole design:** Android exposes no `/dev` block-device access to a USB-OTG-attached optical drive and does not auto-mount it. All disc I/O has to go through the Android USB Host API (`UsbManager` / `UsbDeviceConnection.bulkTransfer`), with USB Mass Storage Bulk-Only Transport and the SCSI/MMC command set (`INQUIRY`, `READ(10)`/`READ(12)`, `READ_DVD_STRUCTURE`, `SEND_KEY`/`REPORT_KEY` for CSS authentication, and for burning `WRITE(10)`/`WRITE(12)`, `SYNCHRONIZE_CACHE`, `CLOSE_TRACK_SESSION`) hand-implemented in the app itself. There is no OS-level shortcut around this.

## `referenz/` — prior art, not app code

Each subfolder is either a cloned third-party OSS project (its own `.git`, its own license/build, never a build dependency of `:app`) or extracted in-house code, kept purely as reference while implementing playback/burning:

- **`Connectias-dvd/`** — this app's direct predecessor implementation, extracted from an older sibling project (no build artifacts, just tracked source): CSS auth/decrypt (`css/`), UDF filesystem parsing (`udf/`), hand-rolled USB-MSC/SCSI (`usb/`), a libdvdnav-via-JNI playback bridge (`core/DvdNativeBridge.kt` + `cpp/dvd_bridge.c`), VLC player glue (`player/VlcController.kt`). Known issue: it has no real DVD-menu/highlight-button navigation (no `dvdnav_menu_call`/button-select/highlight-overlay handling — it substitutes its own title/chapter picker instead), and `dvdnav_describe_title_chapters()` SIGSEGVs on-device. Cross-checking against VLC/Kodi (see below, both of which call that same function unconditionally in stream mode) suggests this is a JNI thread-attachment bug in Connectias' own stream read-callback, not an upstream libdvdnav limitation.
- **`dvdnav-client-references/vlc/dvdnav.c`**, **`.../kodi/DVDInputStreamNavigator.cpp`** — VLC's and Kodi's dvdnav client implementations, kept for comparison against `Connectias-dvd`. Both implement the full menu/highlight/button navigation Connectias lacks. `dvdnav_mouse_select`/`dvdnav_mouse_activate` (select-by-tapping-a-coordinate) is the piece most directly relevant to a touchscreen UI, as opposed to the four-direction remote-control API.
- **`libdvdread/`, `libdvdnav/`, `libdvdcss/`** — VideoLAN's canonical C implementations: IFO/VOB/UDF reading, the menu/navigation state machine, and CSS authentication+decryption, respectively.
- **`libaums/`** — closest available Android/Kotlin reference for USB-MSC bulk-transfer + SCSI command implementation (FAT-oriented, not optical-drive-specific, but the cleanest comparison for `Connectias-dvd/usb/`).
- **`dvdauthor/`** — authors a VIDEO_TS/menu filesystem structure from source video; reference for the burning feature's authoring step.
- **`libisoburn/`** — SCSI/MMC *write*-side commands (burning), the counterpart to the read-side logic used for playback.

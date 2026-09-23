//! JNI surface for the file explorer (`NativeBridge.nativeFs*`): browse a data disc in the drive
//! or an opened ISO file, and export single files to a SAF document.
//!
//! The source is named by handle: drive handles (< 1 000 001) and ISO handles (1 000 001..) come
//! from their own registries. The opened file system is cached for one source; it is reopened
//! when another source is asked for, on `nativeFsOpen`, or when the medium's size changed
//! (another disc).
//!
//! The drive is always read **raw** – never through the CSS descrambler (see `discfs`).

use std::fs::File;
use std::io::BufWriter;
use std::os::fd::FromRawFd;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong, jstring};
use log::{debug, info, warn};
use serde_json::json;

use crate::discfs::{DiscFs, ExportProgress};
use crate::jni_api::{guard, new_string_or_null, read_string};
use crate::jni_drive::{err, ok};
use crate::source::SectorSource;

const ISO_HANDLES: i64 = 1_000_001;

static FS: Mutex<Option<(i64, DiscFs)>> = Mutex::new(None);
static PROGRESS: Mutex<Option<ExportProgress>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);

fn set_progress(p: Option<ExportProgress>) {
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = p;
}

/// Runs `f` on the source behind `handle` (drive or ISO), locked for the whole call.
fn with_source(name: &str, handle: i64, f: impl FnOnce(&mut dyn SectorSource) -> String) -> String {
    let started = Instant::now();
    debug!("JNI {name}(handle={handle}) →");
    let json = guard(name, err(&format!("interner Fehler (Panic) in {name}"), false), || {
        if handle >= ISO_HANDLES {
            let Some(iso) = crate::jni_iso::shared_iso(handle) else {
                return err(&format!("ISO-Handle {handle} ist nicht (mehr) offen"), false);
            };
            let mut iso = iso.lock().unwrap_or_else(|p| p.into_inner());
            f(&mut *iso)
        } else {
            let Some(drive) = crate::jni_drive::shared_drive(handle) else {
                return err(&format!("Laufwerks-Handle {handle} ist nicht (mehr) offen"), false);
            };
            let mut drive = drive.lock().unwrap_or_else(|p| p.into_inner());
            let r = f(&mut *drive);
            info!("Lesestatistik nach {name}: {:?}", drive.read_stats());
            r
        }
    });
    debug!("JNI {name}(handle={handle}) ← {} ms, {} B JSON", started.elapsed().as_millis(), json.len());
    json
}

fn failure(e: &str) -> String {
    err(e, e.contains("getrennt"))
}

/// The cached file system for `handle`, opened (again) if needed.
fn fs_for<'a>(slot: &'a mut Option<(i64, DiscFs)>, handle: i64, src: &mut dyn SectorSource, force: bool) -> Result<&'a DiscFs, String> {
    let sectors = src.sector_count();
    let stale = match slot.as_ref() {
        None => true,
        Some((h, _)) if *h != handle => true,
        Some((_, fs)) if fs.info.sectors != sectors => {
            info!("Explorer: Medium hat jetzt {sectors} statt {} Sektoren – neu öffnen", fs.info.sectors);
            true
        }
        Some(_) => force,
    };
    if stale {
        *slot = None;
        let fs = DiscFs::open(src)?;
        *slot = Some((handle, fs));
    }
    Ok(&slot.as_ref().expect("gerade gesetzt").1)
}

/// Opens (always afresh) the file system of the source: `{info}`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeFsOpen<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    let json = with_source("nativeFsOpen", handle, |src| {
        let mut slot = FS.lock().unwrap_or_else(|e| e.into_inner());
        match fs_for(&mut slot, handle, src, true) {
            Ok(fs) => ok(&fs.info),
            Err(e) => failure(&e),
        }
    });
    new_string_or_null(&mut env, &json)
}

/// Lists `path`: `{info, path, entries}`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeFsList<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong, path: JString<'l>) -> jstring {
    let path = read_string(&mut env, &path);
    let json = with_source("nativeFsList", handle, |src| {
        let mut slot = FS.lock().unwrap_or_else(|e| e.into_inner());
        let fs = match fs_for(&mut slot, handle, src, false) {
            Ok(fs) => fs,
            Err(e) => return failure(&e),
        };
        match fs.list(src, &path) {
            Ok(entries) => ok(&json!({ "info": fs.info, "path": path, "entries": entries })),
            Err(e) => failure(&e),
        }
    });
    new_string_or_null(&mut env, &json)
}

/// Exports the file at `path` into `fd` (owned from here on, closed on every path): the
/// [`crate::discfs::ExportReport`]. An incomplete export is a result (`complete: false`), the
/// Kotlin side deletes the document then.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeFsExport<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong, path: JString<'l>, fd: jint) -> jstring {
    let path = read_string(&mut env, &path);
    info!("Export angefordert: „{path}“ → fd {fd}");
    // SAFETY: Kotlin hands over a detached fd and never touches it again.
    let file = unsafe { File::from_raw_fd(fd) };
    CANCEL.store(false, Ordering::Relaxed);
    set_progress(None);
    let json = with_source("nativeFsExport", handle, move |src| {
        let mut out = BufWriter::with_capacity(256 * 1024, file);
        let mut slot = FS.lock().unwrap_or_else(|e| e.into_inner());
        let fs = match fs_for(&mut slot, handle, src, false) {
            Ok(fs) => fs,
            Err(e) => return failure(&e),
        };
        let mut on_progress = |p: &ExportProgress| set_progress(Some(p.clone()));
        let result = fs.export(src, &path, &mut out, &mut on_progress, &CANCEL);
        set_progress(None);
        match result {
            Ok(r) if r.stopped.as_deref().is_some_and(|s| s.contains("getrennt")) => err(&r.text, true),
            Ok(r) => ok(&r),
            Err(e) => failure(&e),
        }
    });
    new_string_or_null(&mut env, &json)
}

/// Progress of the running export, or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeFsProgress<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>) -> jstring {
    let json = guard("nativeFsProgress", None, || PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(ok));
    match json {
        Some(j) => new_string_or_null(&mut env, &j),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeFsCancel<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) {
    warn!("Export: Abbruch angefordert");
    CANCEL.store(true, Ordering::Relaxed);
}

/// Forgets the cached file system (medium changed, source closed).
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeFsClose<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) {
    guard("nativeFsClose", (), || {
        if let Some((h, fs)) = FS.lock().unwrap_or_else(|e| e.into_inner()).take() {
            info!("Explorer: Dateisystem „{}“ von Handle {h} vergessen", fs.info.volume_id);
        }
    });
}

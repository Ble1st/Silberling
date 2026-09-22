//! JNI surface for ISO image sources (`NativeBridge.nativeIso*`). Kotlin opens a SAF document,
//! detaches its fd and hands it over; Rust owns and closes it. Same JSON envelopes as the drive.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong, jstring};
use log::{debug, info, warn};
use serde_json::json;

use crate::jni_api::{guard, new_string_or_null, read_string};
use crate::source::SectorSource;
use crate::source::iso::IsoFileSource;

static ISOS: Mutex<BTreeMap<i64, Arc<Mutex<IsoFileSource>>>> = Mutex::new(BTreeMap::new());
/// Separate number range from drive handles so mix-ups show in the log.
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1_000_001);

fn registry() -> MutexGuard<'static, BTreeMap<i64, Arc<Mutex<IsoFileSource>>>> {
    ISOS.lock().unwrap_or_else(|p| p.into_inner())
}

pub(crate) fn shared_iso(handle: i64) -> Option<Arc<Mutex<IsoFileSource>>> {
    registry().get(&handle).cloned()
}

fn err(message: &str) -> String {
    json!({ "ok": false, "error": message, "disconnected": false }).to_string()
}

fn iso_call(env: &mut JNIEnv, name: &str, handle: jlong, f: impl FnOnce(&mut IsoFileSource) -> String) -> jstring {
    let started = Instant::now();
    debug!("JNI {name}(handle={handle}) →");
    let json = guard(name, err(&format!("interner Fehler (Panic) in {name}")), || {
        let Some(iso) = registry().get(&handle).cloned() else {
            warn!("{name}: ISO-Handle {handle} unbekannt");
            return err(&format!("ISO-Handle {handle} ist nicht (mehr) offen"));
        };
        let mut iso = iso.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut iso)
    });
    debug!("JNI {name}(handle={handle}) ← {} ms", started.elapsed().as_millis());
    new_string_or_null(env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeIsoOpen<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, fd: jint, label: JString<'l>) -> jstring {
    let label = read_string(&mut env, &label);
    info!("JNI nativeIsoOpen(fd={fd}, „{label}“)");
    let json = guard("nativeIsoOpen", err("interner Fehler (Panic) beim Öffnen"), || {
        // SAFETY: Kotlin hands over a detached fd and never touches it again.
        match unsafe { IsoFileSource::from_owned_fd(fd, &label) } {
            Ok(mut iso) => {
                let sectors = iso.sector_count();
                let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
                registry().insert(handle, Arc::new(Mutex::new(iso)));
                info!("ISO „{label}“ als Handle {handle} registriert ({sectors} Sektoren)");
                json!({ "ok": true, "value": { "handle": handle, "sectors": sectors } }).to_string()
            }
            Err(e) => err(&format!("ISO-Datei nicht lesbar: {e}")),
        }
    });
    new_string_or_null(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeIsoClose<'l>(_env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) {
    guard("nativeIsoClose", (), || match registry().remove(&handle) {
        Some(iso) => info!("ISO-Handle {handle} geschlossen: {}", iso.lock().unwrap_or_else(|p| p.into_inner()).describe()),
        None => warn!("nativeIsoClose: Handle {handle} war nicht offen"),
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeIsoListing<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    iso_call(&mut env, "nativeIsoListing", handle, |iso| match crate::dvd::list(iso) {
        Ok(listing) => json!({ "ok": true, "value": listing }).to_string(),
        Err(e) => err(&e),
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeIsoAnalyze<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    iso_call(&mut env, "nativeIsoAnalyze", handle, |iso| match crate::dvdread::analyze(iso, true) {
        Ok(info) => json!({ "ok": true, "value": info }).to_string(),
        Err(e) => err(&e.message),
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeIsoReadTest<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    iso_call(&mut env, "nativeIsoReadTest", handle, |iso| {
        let listing = crate::dvd::list(iso).ok();
        let regions = crate::dvd::read_test(iso, listing.as_ref(), None);
        json!({ "ok": true, "value": { "regions": regions } }).to_string()
    })
}

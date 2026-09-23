//! JNI surface for the drive (`NativeBridge.nativeDrive*`). Kotlin owns USB discovery,
//! permission and `claimInterface`; it hands us the usbfs fd plus the Bulk-Only endpoint
//! addresses and gets back an opaque handle. All results are JSON envelopes:
//! `{"ok":true,"value":…}` or `{"ok":false,"error":"…","disconnected":bool}`.
//!
//! Drives live in a registry keyed by handle (never raw pointers across JNI), each behind its
//! own mutex so a status poll and a user action can never interleave on the wire.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong, jstring};
use log::{debug, info, warn};
use serde::Serialize;
use serde_json::json;

use crate::drive::{CmdError, Drive};
use crate::jni_api::{guard, new_string_or_null, read_string};
use crate::usb::bot::BotEndpoints;
use crate::usb::usbdevfs::UsbDevFs;

pub(crate) type UsbDrive = Drive<UsbDevFs>;

static DRIVES: Mutex<BTreeMap<i64, Arc<Mutex<UsbDrive>>>> = Mutex::new(BTreeMap::new());
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

fn registry() -> MutexGuard<'static, BTreeMap<i64, Arc<Mutex<UsbDrive>>>> {
    DRIVES.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// For the playback stream, which reads from another thread.
pub(crate) fn shared_drive(handle: i64) -> Option<Arc<Mutex<UsbDrive>>> {
    registry().get(&handle).cloned()
}

pub(crate) fn ok<T: Serialize>(value: &T) -> String {
    json!({ "ok": true, "value": value }).to_string()
}

pub(crate) fn err(message: &str, disconnected: bool) -> String {
    json!({ "ok": false, "error": message, "disconnected": disconnected }).to_string()
}

fn cmd_err(e: &CmdError) -> String {
    err(&e.hint(), e.is_disconnected())
}

/// Looks up `handle`, locks the drive and runs `f`, logging entry, exit and duration.
pub(crate) fn drive_call(env: &mut JNIEnv, name: &str, handle: jlong, f: impl FnOnce(&mut UsbDrive) -> String) -> jstring {
    let started = Instant::now();
    debug!("JNI {name}(handle={handle}) →");
    let json = guard(name, err(&format!("interner Fehler (Panic) in {name}"), false), || {
        let Some(drive) = registry().get(&handle).cloned() else {
            warn!("{name}: Handle {handle} unbekannt (schon geschlossen?)");
            return err(&format!("Laufwerks-Handle {handle} ist nicht (mehr) offen"), false);
        };
        let mut drive = drive.lock().unwrap_or_else(|poisoned| {
            warn!("{name}: Laufwerks-Mutex war vergiftet (früherer Panic), mache trotzdem weiter");
            poisoned.into_inner()
        });
        f(&mut drive)
    });
    debug!("JNI {name}(handle={handle}) ← {} ms, {} B JSON", started.elapsed().as_millis(), json.len());
    new_string_or_null(env, &json)
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveOpen<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    fd: jint,
    interface: jint,
    ep_in: jint,
    ep_out: jint,
    max_packet_in: jint,
    max_packet_out: jint,
    label: JString<'l>,
) -> jstring {
    let label = read_string(&mut env, &label);
    info!("JNI nativeDriveOpen(fd={fd}, interface={interface}, IN=0x{ep_in:02X}, OUT=0x{ep_out:02X}, „{label}“)");
    let json = guard("nativeDriveOpen", err("interner Fehler (Panic) beim Öffnen", false), || {
        let io = match UsbDevFs::from_borrowed_fd(fd) {
            Ok(io) => io,
            Err(e) => return err(&format!("USB-Dateideskriptor {fd} nicht nutzbar: {e}"), false),
        };
        let endpoints = BotEndpoints {
            interface: interface as u8,
            ep_in: ep_in as u8,
            ep_out: ep_out as u8,
            max_packet_in: max_packet_in as u16,
            max_packet_out: max_packet_out as u16,
        };
        let drive = Drive::open(io, endpoints, &label);
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
        let open_count = {
            let mut map = registry();
            map.insert(handle, Arc::new(Mutex::new(drive)));
            map.len()
        };
        info!("Laufwerk „{label}“ als Handle {handle} registriert ({open_count} offen)");
        ok(&json!({ "handle": handle }))
    });
    new_string_or_null(&mut env, &json)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveClose<'l>(_env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) {
    guard("nativeDriveClose", (), || {
        let removed = registry().remove(&handle);
        match removed {
            // Waits for a running command to finish before the fd is closed.
            Some(drive) => {
                let drive = drive.lock().unwrap_or_else(|p| p.into_inner());
                info!("Laufwerk „{}“ (Handle {handle}) geschlossen nach {} s", drive.label(), drive.uptime().as_secs());
            }
            None => warn!("nativeDriveClose: Handle {handle} war nicht offen"),
        }
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveIdentify<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveIdentify", handle, |d| match d.identify() {
        Ok(info) => ok(&info),
        Err(e) => cmd_err(&e),
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveStatus<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveStatus", handle, |d| match d.status(true) {
        Ok(status) => ok(&status),
        Err(e) => cmd_err(&e),
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveEject<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveEject", handle, |d| ok(&d.eject()))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveLoad<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveLoad", handle, |d| ok(&d.load()))
}

/// Step 7.2: judge the blank in the tray. Read-only – see `drive::medium`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveInspectMedium<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveInspectMedium", handle, |d| match d.inspect_medium() {
        Ok(info) => ok(&info),
        Err(e) => cmd_err(&e),
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveDiagnose<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveDiagnose", handle, |d| ok(&d.diagnose()))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveUsbReset<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveUsbReset", handle, |d| ok(&d.usb_reset()))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveListing<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveListing", handle, |d| {
        let result = crate::dvd::list(d);
        info!("Lesestatistik nach Auflistung: {:?}", d.read_stats());
        match result {
            Ok(listing) => ok(&listing),
            Err(e) => err(&e, e.contains("getrennt")),
        }
    })
}

/// Phase 5: IFO analysis with libdvdread (titles, chapters, languages, menus) plus a full IFO
/// dump into the log.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveAnalyze<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveAnalyze", handle, |d| {
        let result = crate::dvdread::analyze(d, true);
        info!("Lesestatistik nach Analyse: {:?}", d.read_stats());
        match result {
            Ok(info) => ok(&info),
            Err(e) => err(&e.message, e.disconnected),
        }
    })
}

/// `kbps <= 0` = back to maximum / drive defaults.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveSetSpeed<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong, kbps: jint) -> jstring {
    drive_call(&mut env, "nativeDriveSetSpeed", handle, |d| ok(&d.set_read_speed((kbps > 0).then_some(kbps as u32))))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeDriveReadTest<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) -> jstring {
    drive_call(&mut env, "nativeDriveReadTest", handle, |d| {
        let listing = crate::dvd::list(d).map_err(|e| warn!("Lesetest ohne Dateiliste: {e}")).ok();
        let (keys, css_error) = match &listing {
            Some(l) => match crate::css::ensure_keys(d, &crate::dvd::vob_files(l), &l.logical_volume_id) {
                Ok(k) => (k, None),
                Err(e) if e.is_disconnected() => return err(&e.hint(), true),
                Err(e) => {
                    warn!("Lesetest ohne CSS: {e}");
                    (None, Some(e.hint()))
                }
            },
            None => (None, None),
        };
        let regions = crate::dvd::read_test(d, listing.as_ref(), keys.as_deref());
        info!("Lesestatistik nach Lesetest: {:?}", d.read_stats());
        ok(&json!({
            "regions": regions,
            "stats": d.read_stats(),
            "mib_per_s_total": d.read_stats().mb_per_s(),
            "css": d.css_keys().as_deref(),
            "css_error": css_error,
        }))
    })
}

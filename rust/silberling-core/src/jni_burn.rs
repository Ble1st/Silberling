//! JNI surface for burning (`NativeBridge.nativeBurn*`, `nativeImageProbe`): the simulated test
//! burn of step 7.4 and the ISO burn of step 7.5.
//!
//! A burn blocks for its whole length on the drive's serial dispatcher, holding the drive lock
//! like any other drive call. Progress and cancel therefore live **outside** the drive: a small
//! mutex with the latest [`BurnProgress`] and an atomic flag, which Kotlin polls and sets from
//! another thread while the burn runs.
//!
//! Image files arrive as fds that Kotlin detached from a SAF `ParcelFileDescriptor`; Rust owns
//! (and closes) them from the moment of the call, also on every error path.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong, jstring};
use log::{info, warn};
use serde_json::json;

use crate::burn::plan::{self, BurnPlan, ImageBurnRequest, TestBurnRequest};
use crate::burn::{BurnProgress, Burner};
use crate::drive::medium::BlankInfo;
use crate::image::file::FileImage;
use crate::image::{ImageSource, PatternImage};
use crate::jni_api::{guard, new_string_or_null, read_string};
use crate::jni_drive::{drive_call, err, ok};
use crate::jni_drive::UsbDrive;

static PROGRESS: Mutex<Option<BurnProgress>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);

fn set_progress(p: Option<BurnProgress>) {
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = p;
}

/// The full media report first, into the log – the burn decides on fresh data, not on what the
/// UI remembered from the last "Rohling prüfen".
fn fresh_medium(d: &mut UsbDrive) -> Result<BlankInfo, String> {
    d.inspect_medium().map_err(|e| err(&format!("Rohling prüfen vor dem Brand: {}", e.hint()), e.is_disconnected()))
}

/// Runs a planned burn and packs the outcome: `{"report":…,"failed":bool}` – a failed burn is a
/// result, not a JNI error – except when the drive vanished, which is a disconnect envelope.
fn run<S: ImageSource>(d: &mut UsbDrive, plan: BurnPlan, image: &mut S) -> String {
    info!(
        "Brand startet: {} auf {}, {}, Tempo {:?} kB/s",
        image.describe(),
        plan.profile.text(),
        if plan.options.simulate { "Simulation (Laser aus)" } else { "ECHT (Laser an)" },
        plan.options.write_kbps
    );
    CANCEL.store(false, Ordering::Relaxed);
    set_progress(None);
    let mut on_progress = |p: &BurnProgress| set_progress(Some(p.clone()));
    let result = Burner::burn(d, plan.profile, image, plan.options, &mut on_progress, &CANCEL);
    match result {
        Ok(report) => ok(&json!({ "report": report, "failed": false })),
        Err(f) if f.error.is_disconnected() => err(&f.error.hint(), true),
        Err(f) => ok(&json!({ "report": *f.report, "failed": true })),
    }
}

/// Simulated burn of a test pattern. `request` is a [`TestBurnRequest`] as JSON.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeBurnTest<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong, request: JString<'l>) -> jstring {
    let request = read_string(&mut env, &request);
    info!("Probebrand angefordert: {request}");
    drive_call(&mut env, "nativeBurnTest", handle, |d| {
        let req: TestBurnRequest = match serde_json::from_str(&request) {
            Ok(r) => r,
            Err(e) => return err(&format!("Anfrage nicht lesbar: {e}"), false),
        };
        let info = match fresh_medium(d) {
            Ok(i) => i,
            Err(envelope) => return envelope,
        };
        let plan = match plan::test_pattern(&info, &req) {
            Ok(p) => p,
            Err(why) => {
                warn!("Probebrand abgelehnt: {why}");
                return err(&why, false);
            }
        };
        let mut image = PatternImage::new(plan.sectors);
        run(d, plan, &mut image)
    })
}

/// Looks at an image file without a drive: size and file system. Takes ownership of `fd` and
/// closes it. Answers `{"ok":true,"value":ImageProbe}`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeImageProbe<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, fd: jint, label: JString<'l>) -> jstring {
    let label = read_string(&mut env, &label);
    info!("JNI nativeImageProbe(fd={fd}, „{label}“)");
    let json = guard("nativeImageProbe", err("interner Fehler (Panic) beim Prüfen der Datei", false), || {
        // SAFETY: Kotlin hands over a detached fd and never touches it again.
        match unsafe { FileImage::from_owned_fd(fd, &label) } {
            Ok(image) => ok(&image.probe()),
            Err(e) => {
                warn!("Brennquelle „{label}“ nicht lesbar: {e}");
                err(&format!("Datei nicht lesbar: {e}"), false)
            }
        }
    });
    new_string_or_null(&mut env, &json)
}

/// Burns an image file (simulated or for real). `fd` is owned from here on; `request` is an
/// [`ImageBurnRequest`] as JSON. Answers like [`Java_de_ble1st_silberling_NativeBridge_nativeBurnTest`].
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeBurnImage<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    handle: jlong,
    fd: jint,
    label: JString<'l>,
    request: JString<'l>,
) -> jstring {
    let label = read_string(&mut env, &label);
    let request = read_string(&mut env, &request);
    info!("Brand angefordert: „{label}“ (fd={fd}), {request}");
    // Take the fd over before anything can fail, so every path closes it.
    // SAFETY: Kotlin hands over a detached fd and never touches it again.
    let image = unsafe { FileImage::from_owned_fd(fd, &label) };
    drive_call(&mut env, "nativeBurnImage", handle, move |d| {
        let mut image = match image {
            Ok(i) => i,
            Err(e) => return err(&format!("„{label}“ nicht lesbar: {e}"), false),
        };
        let req: ImageBurnRequest = match serde_json::from_str(&request) {
            Ok(r) => r,
            Err(e) => return err(&format!("Anfrage nicht lesbar: {e}"), false),
        };
        // Probe again: the file may have changed since the UI looked at it.
        let probe = image.probe();
        let info = match fresh_medium(d) {
            Ok(i) => i,
            Err(envelope) => return envelope,
        };
        let plan = match plan::image(&info, &probe, &req) {
            Ok(p) => p,
            Err(why) => {
                warn!("Brand abgelehnt: {why}");
                return err(&why, false);
            }
        };
        run(d, plan, &mut image)
    })
}

/// Latest progress of the running burn as JSON (with the phase as German text), or null.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeBurnProgress<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>) -> jstring {
    let json = guard("nativeBurnProgress", None, || {
        PROGRESS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|p| {
            let mut v = serde_json::to_value(p).unwrap_or_default();
            v["phase_text"] = json!(p.phase.text());
            v.to_string()
        })
    });
    match json {
        Some(j) => new_string_or_null(&mut env, &j),
        None => std::ptr::null_mut(),
    }
}

/// Asks the running burn to stop. Honoured until the last WRITE; see `Burner::burn`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeBurnCancel<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) {
    warn!("Brand: Abbruch angefordert");
    CANCEL.store(true, Ordering::Relaxed);
}

//! JNI surface for burning (`NativeBridge.nativeBurn*`), step 7.4: the simulated test burn.
//!
//! `nativeBurnTest` blocks for the whole burn on the drive's serial dispatcher, holding the drive
//! lock like any other drive call. Progress and cancel therefore live **outside** the drive: a
//! small mutex with the latest [`BurnProgress`] and an atomic flag, which Kotlin polls and sets
//! from another thread while the burn runs.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jlong, jstring};
use log::{info, warn};
use serde_json::json;

use crate::burn::test_burn::{self, TestBurnRequest};
use crate::burn::{BurnProgress, Burner};
use crate::image::{ImageSource, PatternImage};
use crate::jni_api::{guard, new_string_or_null, read_string};
use crate::jni_drive::{drive_call, err, ok};

static PROGRESS: Mutex<Option<BurnProgress>> = Mutex::new(None);
static CANCEL: AtomicBool = AtomicBool::new(false);

fn set_progress(p: Option<BurnProgress>) {
    *PROGRESS.lock().unwrap_or_else(|e| e.into_inner()) = p;
}

/// Simulated burn of a test pattern. `request` is a [`TestBurnRequest`] as JSON. Answers with
/// `{"ok":true,"value":{"report":…,"failed":bool}}` – a failed burn is a result, not a JNI error –
/// except when the drive vanished, which comes back as a normal disconnect envelope.
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeBurnTest<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong, request: JString<'l>) -> jstring {
    let request = read_string(&mut env, &request);
    info!("Probebrand angefordert: {request}");
    drive_call(&mut env, "nativeBurnTest", handle, |d| {
        let req: TestBurnRequest = match serde_json::from_str(&request) {
            Ok(r) => r,
            Err(e) => return err(&format!("Anfrage nicht lesbar: {e}"), false),
        };
        // The full media report first, into the log – the burn decides on fresh data, not on
        // what the UI remembered from the last "Rohling prüfen".
        let info = match d.inspect_medium() {
            Ok(i) => i,
            Err(e) => return err(&format!("Rohling prüfen vor dem Brand: {}", e.hint()), e.is_disconnected()),
        };
        let plan = match test_burn::plan(&info, &req) {
            Ok(p) => p,
            Err(why) => {
                warn!("Probebrand abgelehnt: {why}");
                return err(&why, false);
            }
        };
        let mut image = PatternImage::new(plan.sectors);
        info!("Probebrand: {} auf {}, Tempo {:?} kB/s", image.describe(), plan.profile.text(), plan.options.write_kbps);
        CANCEL.store(false, Ordering::Relaxed);
        set_progress(None);
        let mut on_progress = |p: &BurnProgress| set_progress(Some(p.clone()));
        let result = Burner::burn(d, plan.profile, &mut image, plan.options, &mut on_progress, &CANCEL);
        match result {
            Ok(report) => ok(&json!({ "report": report, "failed": false })),
            Err(f) if f.error.is_disconnected() => err(&f.error.hint(), true),
            Err(f) => ok(&json!({ "report": *f.report, "failed": true })),
        }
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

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

use jni::objects::{GlobalRef, JClass, JString, JValue};
use jni::{JNIEnv, JavaVM};
use jni::sys::{jint, jlong, jstring};
use log::{info, warn};
use serde_json::json;

use crate::burn::plan::{self, BurnPlan, ImageBurnRequest, TestBurnRequest};
use crate::burn::verify::{self, VerifyReport};
use crate::burn::{BurnProgress, Burner};
use crate::drive::CmdError;
use crate::drive::medium::BlankInfo;
use crate::image::file::FileImage;
use crate::image::folder::{FileOpener, FolderImage};
use crate::udf::build::{self, TreeEntry, UdfLayout};
use crate::image::{ImageSource, PatternImage};
use crate::jni_api::{guard, new_string_or_null, read_string};
use crate::jni_drive::{drive_call, err, ok};
use crate::jni_drive::UsbDrive;

/// How long the drive may take to present the freshly closed disc.
const VERIFY_READY_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);
/// ≈4x DVD / ≈31x CD – the read cap the app uses everywhere (the drive dropped off the bus at
/// full speed, logs/device-20260922b).
const VERIFY_READ_KBPS: u32 = 4 * 1385;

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
    let stats_interval = plan.options.stats_interval;
    let result = Burner::burn(d, plan.profile, image, plan.options, &mut on_progress, &CANCEL);
    match result {
        Ok(mut report) => {
            if plan.verify {
                match read_back(d, image, report.start_lba, stats_interval) {
                    Ok(v) => report.verify = Some(v),
                    Err(e) if e.is_disconnected() => return err(&format!("Gebrannt, aber beim Prüfen getrennt: {}", e.hint()), true),
                    Err(e) => {
                        warn!("Prüfen nicht möglich: {e}");
                        let mut v = VerifyReport { sectors: image.sector_count(), stopped: Some(format!("Laufwerk nicht bereit: {}", e.hint())), ..Default::default() };
                        v.text = v.summary();
                        report.verify = Some(v);
                    }
                }
            }
            ok(&json!({ "report": report, "failed": false }))
        }
        Err(f) if f.error.is_disconnected() => err(&f.error.hint(), true),
        Err(f) => ok(&json!({ "report": *f.report, "failed": true })),
    }
}

/// Step 7.6: after the close chain, let the drive settle on the new disc and compare it with the
/// image. The drive still believes in the blank (no capacity), so its medium state is dropped
/// first; reading at a capped speed, like every other read in the app (power, see DriveManager).
fn read_back<S: ImageSource>(d: &mut UsbDrive, image: &mut S, start_lba: u32, stats_interval: std::time::Duration) -> Result<VerifyReport, CmdError> {
    info!("Brand fertig – Disc wird zurückgelesen und verglichen");
    d.forget_medium("nach dem Brand");
    d.wait_ready(VERIFY_READY_LIMIT)?;
    d.set_read_speed(Some(VERIFY_READ_KBPS));
    let mut on_progress = |p: &BurnProgress| set_progress(Some(p.clone()));
    Ok(verify::verify(d, image, start_lba, stats_interval, &mut on_progress, &CANCEL))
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

/// Kotlin's `burn.FolderSource`, which opens the scanned SAF documents by index.
const FOLDER_SOURCE_CLASS: &str = "de/ble1st/silberling/burn/FolderSource";

/// Opens the files of a folder burn through a callback into Kotlin (`FolderSource.openFd(I)I`,
/// a detached fd or -1). Called from the burner's read-ahead thread, which is attached to the
/// VM for that; the class is resolved up front on the JNI thread, where the app's class loader
/// is in reach (a native thread would only see the system classes).
struct JniOpener {
    vm: JavaVM,
    class: GlobalRef,
}

impl FileOpener for JniOpener {
    fn open(&mut self, entry: usize) -> std::io::Result<std::fs::File> {
        let io = |what: String| std::io::Error::other(what);
        let mut env = self.vm.attach_current_thread_as_daemon().map_err(|e| io(format!("JNI-Anbindung des Lesethreads: {e}")))?;
        let class: &JClass = self.class.as_obj().into();
        let fd = match env.call_static_method(class, "openFd", "(I)I", &[JValue::Int(entry as i32)]).and_then(|v| v.i()) {
            Ok(fd) => fd,
            Err(e) => {
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_describe();
                    let _ = env.exception_clear();
                }
                return Err(io(format!("Kotlin-Rückruf openFd({entry}) fehlgeschlagen: {e}")));
            }
        };
        if fd < 0 {
            return Err(io("Android konnte die Datei nicht öffnen (gelöscht, verschoben oder keine Berechtigung mehr?)".into()));
        }
        // SAFETY: Kotlin detached this fd for us and never touches it again.
        Ok(unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) })
    }
}

fn folder_layout(entries_json: &str, volume_id: &str) -> Result<(UdfLayout, Vec<String>), String> {
    let entries: Vec<TreeEntry> = serde_json::from_str(entries_json).map_err(|e| format!("Ordnerliste nicht lesbar: {e}"))?;
    info!("Ordner: {} Einträge – {}", entries.len(), build::describe_tree(&entries));
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let layout = build::plan(volume_id, &entries, now_ms)?;
    Ok((layout, entries.into_iter().map(|e| e.path).collect()))
}

/// Phase 8.3: the layout a folder would get, without a drive – for the preview and the size
/// check. `entries` is a JSON list of [`TreeEntry`]. Answers the [`build::LayoutSummary`].
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeFolderPlan<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, entries: JString<'l>, volume_id: JString<'l>) -> jstring {
    let entries = read_string(&mut env, &entries);
    let volume_id = read_string(&mut env, &volume_id);
    info!("JNI nativeFolderPlan(„{volume_id}“, {} B Liste)", entries.len());
    let json = guard("nativeFolderPlan", err("interner Fehler (Panic) beim Planen", false), || match folder_layout(&entries, &volume_id) {
        Ok((layout, _)) => ok(&layout.summary()),
        Err(e) => {
            warn!("Ordner-Layout abgelehnt: {e}");
            err(&e, false)
        }
    });
    new_string_or_null(&mut env, &json)
}

/// Burns a folder (Phase 8): plans the UDF layout again from `entries`, checks it against a fresh
/// media report like an ISO, and streams the files through `FolderSource.openFd`. `request` is an
/// [`ImageBurnRequest`]; the answer is like [`Java_de_ble1st_silberling_NativeBridge_nativeBurnImage`].
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeBurnFolder<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    handle: jlong,
    entries: JString<'l>,
    volume_id: JString<'l>,
    request: JString<'l>,
) -> jstring {
    let entries = read_string(&mut env, &entries);
    let volume_id = read_string(&mut env, &volume_id);
    let request = read_string(&mut env, &request);
    info!("Ordner-Brand angefordert: „{volume_id}“, {request}");
    let opener = env.get_java_vm().map_err(|e| e.to_string()).and_then(|vm| {
        let class = env.find_class(FOLDER_SOURCE_CLASS).map_err(|e| e.to_string())?;
        let class = env.new_global_ref(class).map_err(|e| e.to_string())?;
        Ok(JniOpener { vm, class })
    });
    drive_call(&mut env, "nativeBurnFolder", handle, move |d| {
        let opener = match opener {
            Ok(o) => o,
            Err(e) => return err(&format!("Rückruf zu FolderSource nicht einzurichten: {e}"), false),
        };
        let req: ImageBurnRequest = match serde_json::from_str(&request) {
            Ok(r) => r,
            Err(e) => return err(&format!("Anfrage nicht lesbar: {e}"), false),
        };
        let (layout, names) = match folder_layout(&entries, &volume_id) {
            Ok(l) => l,
            Err(e) => return err(&e, false),
        };
        let probe = plan::folder_probe(&layout);
        let info = match fresh_medium(d) {
            Ok(i) => i,
            Err(envelope) => return envelope,
        };
        let plan = match plan::image(&info, &probe, &req) {
            Ok(p) => p,
            Err(why) => {
                warn!("Ordner-Brand abgelehnt: {why}");
                return err(&why, false);
            }
        };
        let mut image = FolderImage::new(layout, opener, names);
        run(d, plan, &mut image)
    })
}

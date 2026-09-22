//! JNI entry points for `de.ble1st.silberling.NativeBridge`. Every entry point except the
//! deliberate crash tests runs inside `catch_unwind`: a panic crossing `extern "system"` would
//! abort the process, and the panic hook has already logged it by the time we get here.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jstring};

use crate::logging::{self, Level};

pub(crate) fn read_string(env: &mut JNIEnv, value: &JString) -> String {
    match env.get_string(value) {
        Ok(s) => s.into(),
        Err(e) => format!("<JNI-String nicht lesbar: {e}>"),
    }
}

pub(crate) fn new_string_or_null(env: &mut JNIEnv, value: &str) -> jstring {
    match env.new_string(value) {
        Ok(s) => s.into_raw(),
        Err(e) => {
            logging::write(Level::Error, "jni", None, None, &format!("new_string fehlgeschlagen: {e}"));
            std::ptr::null_mut()
        }
    }
}

pub(crate) fn guard<T>(name: &str, fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        logging::write(Level::Error, "jni", None, None, &format!("Panic in JNI-Aufruf {name} abgefangen (Details siehe RUST PANIC oben)"));
        fallback
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeInit<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    log_dir: JString<'l>,
    session_id: JString<'l>,
    min_level: jint,
) -> jstring {
    let dir = read_string(&mut env, &log_dir);
    let session = read_string(&mut env, &session_id);
    let result = guard("nativeInit", None, || Some(logging::init(Path::new(&dir), &session, Level::from_i32(min_level))));
    match result {
        Some(Ok(path)) => new_string_or_null(&mut env, &path.to_string_lossy()),
        Some(Err(e)) => {
            let _ = env.throw_new("java/io/IOException", format!("Log-Datei in {dir} nicht anlegbar: {e}"));
            std::ptr::null_mut()
        }
        None => {
            let _ = env.throw_new("java/lang/IllegalStateException", "Panic in nativeInit");
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeLog<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    level: jint,
    module: JString<'l>,
    thread: JString<'l>,
    tid: jint,
    message: JString<'l>,
) {
    let level = Level::from_i32(level);
    if !logging::enabled(level) {
        return;
    }
    let module = read_string(&mut env, &module);
    let thread = read_string(&mut env, &thread);
    let message = read_string(&mut env, &message);
    guard("nativeLog", (), || logging::write(level, &module, Some(&thread), Some(tid), &message));
}

/// Directory for the per-disc CSS title-key cache (`files/css-keys`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeSetKeyCacheDir<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, dir: JString<'l>) {
    let dir = read_string(&mut env, &dir);
    guard("nativeSetKeyCacheDir", (), || crate::css::keycache::set_dir(Path::new(&dir)));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeSetLevel<'l>(_env: JNIEnv<'l>, _class: JClass<'l>, level: jint) {
    guard("nativeSetLevel", (), || logging::set_level(Level::from_i32(level)));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeGetLevel<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) -> jint {
    guard("nativeGetLevel", 0, || logging::level() as jint)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeFlush<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) {
    guard("nativeFlush", (), logging::flush);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeCurrentLogFile<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>) -> jstring {
    match guard("nativeCurrentLogFile", None, logging::current_file) {
        Some(path) => new_string_or_null(&mut env, &path.to_string_lossy()),
        None => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeVersion<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>) -> jstring {
    let version = format!(
        "silberling-core {} ({}-{}, {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH,
        std::env::consts::OS,
        if cfg!(debug_assertions) { "debug" } else { "release" }
    );
    new_string_or_null(&mut env, &version)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeTestPanic<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) {
    logging::write(Level::Warn, "crashtest", None, None, "Test: Rust-Panic wird jetzt ausgelöst (ohne catch_unwind → Prozess-Abbruch)");
    panic!("absichtlicher Test-Panic aus nativeTestPanic");
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_de_ble1st_silberling_NativeBridge_nativeTestSegfault<'l>(_env: JNIEnv<'l>, _class: JClass<'l>) {
    logging::write(Level::Warn, "crashtest", None, None, "Test: Speicherzugriffsfehler (SIGSEGV) wird jetzt ausgelöst");
    logging::flush();
    unsafe { std::ptr::write_volatile(16 as *mut u8, 1) };
}

package de.ble1st.silberling.log

import android.os.Process
import de.ble1st.silberling.NativeBridge

/**
 * App-wide logger. Everything goes into the Rust log sink (one session file for Kotlin and native
 * code alike); until [LogSystem.init] has run, or if the native library failed to load, lines go
 * to logcat or to [FallbackLog] instead.
 */
object SLog {
    internal sealed interface Backend {
        data object Logcat : Backend
        data object Native : Backend
        class Fallback(val log: FallbackLog) : Backend
    }

    @Volatile
    internal var minLevel: LogLevel = LogLevel.TRACE

    @Volatile
    internal var backend: Backend = Backend.Logcat

    fun t(tag: String, message: String) = log(LogLevel.TRACE, tag, message)
    fun d(tag: String, message: String) = log(LogLevel.DEBUG, tag, message)
    fun i(tag: String, message: String) = log(LogLevel.INFO, tag, message)
    fun w(tag: String, message: String, error: Throwable? = null) = log(LogLevel.WARN, tag, message, error)
    fun e(tag: String, message: String, error: Throwable? = null) = log(LogLevel.ERROR, tag, message, error)

    fun isEnabled(level: LogLevel): Boolean = level.code >= minLevel.code

    fun log(level: LogLevel, tag: String, message: String, error: Throwable? = null) {
        if (!isEnabled(level)) return
        val text = if (error == null) message else "$message\n${error.stackTraceToString().trimEnd()}"
        val module = "kt/$tag"
        val thread = Thread.currentThread().name
        when (val b = backend) {
            Backend.Native -> NativeBridge.nativeLog(level.code, module, thread, Process.myTid(), text)
            is Backend.Fallback -> b.log.write(level, module, thread, Process.myTid(), text)
            Backend.Logcat -> android.util.Log.println(level.logcatPriority, "Slb.$module", text)
        }
    }
}

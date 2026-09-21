package de.ble1st.silberling.log

import android.app.Application
import android.content.Context
import android.content.SharedPreferences
import androidx.core.content.edit
import de.ble1st.silberling.NativeBridge
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** Wires up logging for the process: session file, crash capture, session header, logcat capture. */
object LogSystem {
    private const val TAG = "LogSystem"
    private const val PREFS = "logging"
    private const val KEY_LEVEL = "level"

    lateinit var logDir: File
        private set
    lateinit var sessionId: String
        private set
    private lateinit var prefs: SharedPreferences

    val isNative: Boolean get() = SLog.backend == SLog.Backend.Native

    fun init(app: Application) {
        logDir = File(app.filesDir, "logs").apply { mkdirs() }
        sessionId = SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(Date())
        prefs = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val level = LogLevel.fromCode(prefs.getInt(KEY_LEVEL, LogLevel.TRACE.code))
        SLog.minLevel = level

        val loadError = NativeBridge.loadError
        if (loadError == null) {
            try {
                val path = NativeBridge.nativeInit(logDir.absolutePath, sessionId, level.code)
                SLog.backend = SLog.Backend.Native
                SLog.i(TAG, "Native Log-Senke aktiv: $path")
            } catch (t: Throwable) {
                useFallback()
                SLog.e(TAG, "nativeInit fehlgeschlagen – Kotlin-Ersatzlog aktiv", t)
            }
        } else {
            useFallback()
            SLog.e(TAG, "libsilberling_core.so nicht ladbar – Kotlin-Ersatzlog aktiv", loadError)
        }

        installUncaughtExceptionHandler()
        SessionHeader.log(app)
        ExitReasonReporter.report(app, logDir, prefs)
        LogcatCapture.start(logDir, sessionId)
    }

    private fun useFallback() {
        SLog.backend = SLog.Backend.Fallback(FallbackLog(File(logDir, "session-$sessionId-fallback.log")))
    }

    private fun installUncaughtExceptionHandler() {
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, error ->
            try {
                SLog.e(TAG, "UNCAUGHT EXCEPTION in Thread '${thread.name}' – App stürzt ab", error)
                flush()
            } catch (_: Throwable) {
            }
            previous?.uncaughtException(thread, error)
        }
        SLog.d(TAG, "Uncaught-Exception-Handler installiert (vorheriger: ${previous?.javaClass?.name})")
    }

    fun currentLogFile(): File? = when (val b = SLog.backend) {
        SLog.Backend.Native -> NativeBridge.nativeCurrentLogFile()?.let(::File)
        is SLog.Backend.Fallback -> b.log.file
        SLog.Backend.Logcat -> null
    }

    fun level(): LogLevel = SLog.minLevel

    fun setLevel(level: LogLevel) {
        prefs.edit { putInt(KEY_LEVEL, level.code) }
        SLog.minLevel = level
        if (isNative) NativeBridge.nativeSetLevel(level.code)
        SLog.w(TAG, "Aufzeichnungs-Level auf $level gesetzt")
    }

    fun flush() {
        when (val b = SLog.backend) {
            SLog.Backend.Native -> NativeBridge.nativeFlush()
            is SLog.Backend.Fallback -> b.log.flush()
            SLog.Backend.Logcat -> Unit
        }
    }

    fun mark(text: String) {
        SLog.w("user", "===== USER MARK: ${text.ifBlank { "(ohne Text)" }} =====")
        flush()
    }
}

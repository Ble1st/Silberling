package de.ble1st.silberling.log

import android.os.SystemClock
import java.io.File
import java.io.FileOutputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * Used only when `libsilberling_core.so` cannot be loaded or initialised. Writes the same line
 * format as the Rust sink (see `format.rs`) so the viewer and exported logs work unchanged.
 */
class FallbackLog(val file: File) {
    private val out = FileOutputStream(file, true)
    private val startMillis = SystemClock.elapsedRealtime()
    private val clock = SimpleDateFormat("yyyy-MM-dd HH:mm:ss.SSS", Locale.US)

    @Synchronized
    fun write(level: LogLevel, module: String, thread: String, tid: Int, message: String) {
        val mono = (SystemClock.elapsedRealtime() - startMillis) / 1000.0
        val prefix = String.format(
            Locale.US, "%s +%013.6f %c %6d %-16s %-20s",
            clock.format(Date()), mono, level.letter, tid, sanitize(thread), sanitize(module),
        )
        val block = message.split('\n').joinToString("") { "$prefix | ${it.trimEnd('\r')}\n" }
        out.write(block.toByteArray())
        if (level >= LogLevel.WARN) out.fd.sync()
        android.util.Log.println(level.logcatPriority, "Slb.$module", message)
    }

    @Synchronized
    fun flush() = out.fd.sync()

    private fun sanitize(value: String): String =
        if (value.isEmpty()) "-" else value.map { if (it.isWhitespace() || it == '|') '_' else it }.joinToString("")
}

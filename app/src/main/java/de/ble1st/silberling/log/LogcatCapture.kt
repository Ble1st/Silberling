package de.ble1st.silberling.log

import android.os.Process
import java.io.File
import java.io.FileOutputStream
import kotlin.concurrent.thread

/**
 * Records this process's own logcat into `logcat-<session>.log`, catching what doesn't go through
 * [SLog]: libVLC (which logs only to logcat), ART/system messages about the app, and anything
 * written before the native sink existed. Our own `Slb.*` lines are skipped – they are already in
 * the session file.
 */
object LogcatCapture {
    private const val TAG = "logcat"
    private const val PART_MAX_BYTES = 16L * 1024 * 1024
    private const val MAX_PARTS = 4

    fun start(logDir: File, sessionId: String) {
        thread(name = "logcat-capture", isDaemon = true) {
            val pid = Process.myPid()
            try {
                val process = ProcessBuilder("logcat", "-v", "threadtime", "-v", "year", "--pid=$pid")
                    .redirectErrorStream(true)
                    .start()
                var part = 1
                var file = partFile(logDir, sessionId, part)
                var out = FileOutputStream(file, true)
                var written = 0L
                var skipped = 0L
                SLog.i(TAG, "logcat-Mitschnitt gestartet (pid $pid) → ${file.name}")

                process.inputStream.bufferedReader().useLines { lines ->
                    for (line in lines) {
                        if (isOwnLine(line)) {
                            skipped++
                            continue
                        }
                        val bytes = (line + "\n").toByteArray()
                        if (written + bytes.size > PART_MAX_BYTES) {
                            out.close()
                            if (part == MAX_PARTS) {
                                SLog.w(TAG, "logcat-Mitschnitt beendet: Limit von $MAX_PARTS × ${PART_MAX_BYTES / 1_048_576} MiB erreicht ($skipped eigene Zeilen übersprungen)")
                                process.destroy()
                                return@thread
                            }
                            part++
                            file = partFile(logDir, sessionId, part)
                            out = FileOutputStream(file, true)
                            written = 0
                            SLog.i(TAG, "logcat-Mitschnitt fortgesetzt in ${file.name}")
                        }
                        out.write(bytes)
                        written += bytes.size
                    }
                }
                SLog.w(TAG, "logcat-Prozess hat sich beendet (exit=${process.waitFor()})")
            } catch (t: Throwable) {
                SLog.e(TAG, "logcat-Mitschnitt fehlgeschlagen", t)
            }
        }
    }

    private fun partFile(dir: File, session: String, part: Int) =
        File(dir, if (part == 1) "logcat-$session.log" else "logcat-$session-part$part.log")

    /** threadtime line: `date time pid tid level tag: message` – the tag is the sixth field. */
    private fun isOwnLine(line: String): Boolean =
        line.split(' ').filter { it.isNotEmpty() }.getOrNull(5)?.startsWith("Slb.") == true
}

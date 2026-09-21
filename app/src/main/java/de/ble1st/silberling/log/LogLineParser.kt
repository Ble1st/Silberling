package de.ble1st.silberling.log

/** [display] is the compact on-screen form (time, level, module, message); [raw] is the file line. */
data class LogLine(val raw: String, val level: LogLevel?, val module: String?, val display: String = raw)

/**
 * Parses both line formats found in the log directory: our own session format (see
 * `rust/silberling-core/src/logging/format.rs`) and logcat's `threadtime` format from
 * [LogcatCapture]. Anything else (e.g. rotation headers) keeps `level == null`.
 */
object LogLineParser {
    private val whitespace = Regex("\\s+")

    fun parse(raw: String): LogLine {
        val separator = raw.indexOf(" | ")
        if (separator > 0) {
            val fields = raw.substring(0, separator).trim().split(whitespace)
            if (fields.size == 7 && fields[3].length == 1) {
                LogLevel.fromLetter(fields[3][0])?.let { level ->
                    val message = raw.substring(separator + 3)
                    return LogLine(raw, level, fields[6], "${fields[1]} ${fields[3]} ${fields[6]} | $message")
                }
            }
        }
        val fields = raw.trim().split(whitespace, limit = 7)
        if (fields.size >= 6 && fields[4].length == 1) {
            val level = when (fields[4][0]) {
                'V' -> LogLevel.TRACE
                'D' -> LogLevel.DEBUG
                'I' -> LogLevel.INFO
                'W' -> LogLevel.WARN
                'E', 'F', 'A' -> LogLevel.ERROR
                else -> null
            }
            if (level != null) {
                val tag = fields[5].removeSuffix(":")
                val message = fields.getOrNull(6)?.removePrefix(":")?.trim().orEmpty()
                return LogLine(raw, level, tag, "${fields[1]} ${level.letter} $tag | $message")
            }
        }
        return LogLine(raw, null, null)
    }
}

package de.ble1st.silberling.log

/** Codes and letters match `Level` in `rust/silberling-core/src/logging/mod.rs`. */
enum class LogLevel(val code: Int, val letter: Char, val logcatPriority: Int) {
    TRACE(0, 'T', android.util.Log.VERBOSE),
    DEBUG(1, 'D', android.util.Log.DEBUG),
    INFO(2, 'I', android.util.Log.INFO),
    WARN(3, 'W', android.util.Log.WARN),
    ERROR(4, 'E', android.util.Log.ERROR);

    companion object {
        fun fromCode(code: Int): LogLevel = entries.firstOrNull { it.code == code } ?: TRACE

        fun fromLetter(letter: Char): LogLevel? = entries.firstOrNull { it.letter == letter }
    }
}

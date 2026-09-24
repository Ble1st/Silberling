package de.ble1st.silberling.ui.logs

import de.ble1st.silberling.R
import androidx.annotation.StringRes
import de.ble1st.silberling.BuildConfig
import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import de.ble1st.silberling.NativeBridge
import de.ble1st.silberling.log.LogExporter
import de.ble1st.silberling.log.LogLevel
import de.ble1st.silberling.log.LogLine
import de.ble1st.silberling.log.LogLineParser
import de.ble1st.silberling.log.LogSystem
import de.ble1st.silberling.log.SLog
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.RandomAccessFile

data class LogFilter(val minLevel: LogLevel = LogLevel.TRACE, val module: String = "", val query: String = "") {
    fun matches(line: LogLine): Boolean =
        (line.level == null || line.level >= minLevel) &&
            (module.isBlank() || line.module?.contains(module, ignoreCase = true) == true) &&
            (query.isBlank() || line.raw.contains(query, ignoreCase = true))
}

data class LogFileInfo(val file: File, val sizeBytes: Long, val isCurrent: Boolean)

enum class CrashTest(@param:StringRes val label: Int, @param:StringRes val explanation: Int) {
    KOTLIN(R.string.crash_kotlin_label, R.string.crash_kotlin_explanation),
    RUST_PANIC(R.string.crash_rust_label, R.string.crash_rust_explanation),
    NATIVE_SEGFAULT(R.string.crash_segv_label, R.string.crash_segv_explanation),
}

class LogsViewModel : ViewModel() {
    private val _files = MutableStateFlow<List<LogFileInfo>>(emptyList())
    val files: StateFlow<List<LogFileInfo>> = _files.asStateFlow()

    private val _selected = MutableStateFlow<File?>(null)
    val selected: StateFlow<File?> = _selected.asStateFlow()

    private val _filter = MutableStateFlow(LogFilter())
    val filter: StateFlow<LogFilter> = _filter.asStateFlow()

    private val _follow = MutableStateFlow(true)
    val follow: StateFlow<Boolean> = _follow.asStateFlow()

    private val _recordingLevel = MutableStateFlow(LogSystem.level())
    val recordingLevel: StateFlow<LogLevel> = _recordingLevel.asStateFlow()

    private val lines = MutableStateFlow<List<LogLine>>(emptyList())

    val visibleLines: StateFlow<List<LogLine>> = combine(lines, _filter) { all, f -> all.filter(f::matches) }
        .flowOn(Dispatchers.Default)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), emptyList())

    private var tailJob: Job? = null

    init {
        refreshFiles()
        select(LogSystem.currentLogFile())
    }

    fun refreshFiles() {
        viewModelScope.launch(Dispatchers.IO) {
            val current = LogSystem.currentLogFile()
            _files.value = LogSystem.logDir.listFiles()
                ?.filter { it.isFile && (it.name.endsWith(".log") || it.name.endsWith(".txt")) }
                ?.sortedByDescending { it.lastModified() }
                ?.map { LogFileInfo(it, it.length(), it == current) }
                .orEmpty()
        }
    }

    fun select(file: File?) {
        tailJob?.cancel()
        _selected.value = file
        lines.value = emptyList()
        if (file == null) return
        SLog.d(TAG, "Viewer zeigt ${file.name}")
        tailJob = viewModelScope.launch(Dispatchers.IO) { tail(file) }
    }

    fun setFilter(filter: LogFilter) {
        _filter.value = filter
    }

    fun setFollow(on: Boolean) {
        _follow.value = on
        SLog.d(TAG, "Live-Modus ${if (on) "an" else "aus"}")
    }

    fun setRecordingLevel(level: LogLevel) {
        LogSystem.setLevel(level)
        _recordingLevel.value = level
    }

    fun mark(text: String) = LogSystem.mark(text)

    suspend fun exportZip(context: Context): File = withContext(Dispatchers.IO) { LogExporter.createZip(context) }

    fun crash(test: CrashTest) {
        if (!BuildConfig.DEBUG) {
            SLog.w(TAG, "Absturz-Test $test in Release-Build ignoriert")
            return
        }
        SLog.w(TAG, "Absturz-Test bestätigt: $test")
        LogSystem.flush()
        when (test) {
            CrashTest.KOTLIN -> Handler(Looper.getMainLooper()).post {
                throw IllegalStateException("Absichtlicher Test-Absturz (Kotlin)")
            }
            CrashTest.RUST_PANIC -> NativeBridge.nativeTestPanic()
            CrashTest.NATIVE_SEGFAULT -> NativeBridge.nativeTestSegfault()
        }
    }

    /**
     * Shows the last [INITIAL_BYTES] of [start] and keeps polling while the file is still being
     * written (the live session file or this session's logcat capture). Follows rotation of the
     * session file into its next `-partN`.
     */
    private suspend fun tail(start: File) {
        var file = start
        var offset = (file.length() - INITIAL_BYTES).coerceAtLeast(0)
        var dropFirstLine = offset > 0
        var pending = ByteArray(0)

        while (currentCoroutineContext().isActive) {
            val length = file.length()
            if (length < offset) {
                offset = 0
                pending = ByteArray(0)
                lines.value = emptyList()
            }
            if (length > offset) {
                val chunk = RandomAccessFile(file, "r").use { raf ->
                    raf.seek(offset)
                    ByteArray((length - offset).toInt()).also { raf.readFully(it) }
                }
                offset = length
                val data = pending + chunk
                val lastNewline = data.lastIndexOf('\n'.code.toByte())
                if (lastNewline >= 0) {
                    var complete = String(data, 0, lastNewline, Charsets.UTF_8).split('\n')
                    pending = data.copyOfRange(lastNewline + 1, data.size)
                    if (dropFirstLine) {
                        complete = complete.drop(1)
                        dropFirstLine = false
                    }
                    if (complete.isNotEmpty()) {
                        val parsed = complete.map(LogLineParser::parse)
                        lines.update { (it + parsed).takeLast(MAX_LINES) }
                    }
                } else {
                    pending = data
                }
            }

            val current = LogSystem.currentLogFile()
            val ownSession = file.name.startsWith("session-${LogSystem.sessionId}")
            if (ownSession && current != null && file != current && _follow.value) {
                SLog.d(TAG, "Viewer folgt Rotation: ${file.name} → ${current.name}")
                file = current
                offset = 0
                pending = ByteArray(0)
                _selected.value = current
                refreshFiles()
                continue
            }
            val growing = file == current || file.name.startsWith("logcat-${LogSystem.sessionId}")
            if (!growing) break
            delay(POLL_MS)
        }
    }

    private companion object {
        const val TAG = "LogsVM"
        const val INITIAL_BYTES = 4L * 1024 * 1024
        const val MAX_LINES = 20_000
        const val POLL_MS = 700L
    }
}

package de.ble1st.silberling.usb

import android.app.Application
import android.net.Uri
import android.os.SystemClock
import android.provider.OpenableColumns
import de.ble1st.silberling.NativeBridge
import de.ble1st.silberling.log.SLog
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

data class IsoState(
    val label: String,
    val handle: Long? = null,
    val sectors: Long? = null,
    val listing: DiscListing? = null,
    val readTest: ReadTestResult? = null,
    val analysis: DiscAnalysis? = null,
    val analysisError: String? = null,
    val error: String? = null,
    val busy: String? = null,
)

/**
 * An ISO image picked via the Storage Access Framework, read through the same Rust
 * UDF/VIDEO_TS code as the drive. The fd is detached from its ParcelFileDescriptor and
 * owned by Rust from then on. Lets everything above the USB layer be tested with adb attached.
 */
object IsoManager {
    private const val TAG = "iso"

    private lateinit var app: Application
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    @OptIn(ExperimentalCoroutinesApi::class)
    private val nativeDispatcher = Dispatchers.IO.limitedParallelism(1)

    private val _state = MutableStateFlow<IsoState?>(null)
    val state: StateFlow<IsoState?> = _state.asStateFlow()

    fun init(application: Application) {
        app = application
    }

    fun open(uri: Uri) {
        close("neue Datei gewählt")
        val label = displayName(uri)
        SLog.i(TAG, "UI: ISO öffnen $uri („$label“)")
        _state.value = IsoState(label, busy = "Öffnen")
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val opened = withContext(nativeDispatcher) { openNative(uri, label) }
            when (opened) {
                is NativeResult.Ok -> {
                    val (handle, sectors) = opened.value
                    SLog.i(TAG, "ISO „$label“ offen: Handle $handle, $sectors Sektoren (${sectors * 2048 / 1_048_576} MiB), ${SystemClock.elapsedRealtime() - started} ms")
                    _state.value = IsoState(label, handle = handle, sectors = sectors)
                    listing()
                }
                is NativeResult.Err -> {
                    SLog.w(TAG, "ISO „$label“ nicht zu öffnen: ${opened.message}")
                    _state.value = IsoState(label, error = opened.message)
                }
            }
        }
    }

    /** Runs on [nativeDispatcher]. */
    private fun openNative(uri: Uri, label: String): NativeResult<Pair<Long, Long>> {
        if (!NativeBridge.isLoaded) return NativeResult.Err("Native Bibliothek nicht geladen: ${NativeBridge.loadError}", false)
        val pfd = try {
            app.contentResolver.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            SLog.e(TAG, "openFileDescriptor($uri) fehlgeschlagen", e)
            return NativeResult.Err("Datei nicht lesbar: ${e.message}", false)
        } ?: return NativeResult.Err("ContentResolver lieferte keinen Dateideskriptor", false)
        SLog.d(TAG, "ParcelFileDescriptor: statSize=${pfd.statSize} B")
        val fd = pfd.detachFd()
        SLog.i(TAG, "fd $fd geht an Rust (Besitz übertragen)")
        return parseEnvelope(NativeBridge.nativeIsoOpen(fd, label)) {
            val o = it as JSONObject
            o.getLong("handle") to o.getLong("sectors")
        }
    }

    fun listing() {
        val current = _state.value ?: return
        val handle = current.handle ?: return
        if (current.busy != null && current.busy != "Öffnen") return
        _state.update { it?.copy(busy = "Dateiliste", error = null) }
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val result = withContext(nativeDispatcher) { parseEnvelope(NativeBridge.nativeIsoListing(handle)) { DiscListing.from(it as JSONObject) } }
            val ms = SystemClock.elapsedRealtime() - started
            if (_state.value?.handle != handle) return@launch
            when (result) {
                is NativeResult.Ok -> {
                    SLog.i(TAG, "ISO-Dateiliste: „${result.value.title}“, ${result.value.files.size} Dateien, ${result.value.warnings.size} Warnungen, $ms ms")
                    _state.update { it?.copy(busy = null, listing = result.value) }
                    if (result.value.hasVideoTs) analyze()
                }
                is NativeResult.Err -> {
                    SLog.w(TAG, "ISO-Dateiliste fehlgeschlagen nach $ms ms: ${result.message}")
                    _state.update { it?.copy(busy = null, error = result.message) }
                }
            }
        }
    }

    fun analyze() {
        val current = _state.value ?: return
        val handle = current.handle ?: return
        if (current.busy != null) return
        SLog.i(TAG, "ISO wird analysiert (IFO via libdvdread)")
        _state.update { it?.copy(busy = "Disc analysieren", analysisError = null) }
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val result = withContext(nativeDispatcher) { parseEnvelope(NativeBridge.nativeIsoAnalyze(handle)) { DiscAnalysis.from(it as JSONObject) } }
            val ms = SystemClock.elapsedRealtime() - started
            if (_state.value?.handle != handle) return@launch
            when (result) {
                is NativeResult.Ok -> {
                    val a = result.value
                    SLog.i(TAG, "ISO-Analyse: ${a.titles.size} Titel, Haupttitel ${a.mainTitle}, Regionen ${a.regions}, $ms ms")
                    _state.update { it?.copy(busy = null, analysis = a) }
                }
                is NativeResult.Err -> {
                    SLog.w(TAG, "ISO-Analyse fehlgeschlagen nach $ms ms: ${result.message}")
                    _state.update { it?.copy(busy = null, analysisError = result.message) }
                }
            }
        }
    }

    fun readTest() {
        val current = _state.value ?: return
        val handle = current.handle ?: return
        if (current.busy != null) return
        SLog.i(TAG, "UI: ISO-Lesetest")
        _state.update { it?.copy(busy = "Lesetest", readTest = null) }
        scope.launch {
            val result = withContext(nativeDispatcher) { parseEnvelope(NativeBridge.nativeIsoReadTest(handle)) { ReadTestResult.from(it as JSONObject) } }
            if (_state.value?.handle != handle) return@launch
            when (result) {
                is NativeResult.Ok -> _state.update { it?.copy(busy = null, readTest = result.value) }
                is NativeResult.Err -> {
                    SLog.w(TAG, "ISO-Lesetest fehlgeschlagen: ${result.message}")
                    _state.update { it?.copy(busy = null, error = "Lesetest: ${result.message}") }
                }
            }
        }
    }

    /** Opens the ISO as a playback stream (no CSS keys: VLC's libdvdcss handles an encrypted image). */
    suspend fun openPlaybackStream(): NativeResult<StreamInfo> {
        val handle = _state.value?.handle ?: return NativeResult.Err("Keine ISO-Datei offen", false)
        SLog.i(TAG, "Wiedergabe-Stream für ISO-Handle $handle wird vorbereitet")
        return withContext(nativeDispatcher) { parseEnvelope(NativeBridge.nativeStreamOpenIso(handle)) { StreamInfo.from(it as JSONObject) } }
    }

    /** File explorer access to the open ISO; [block] gets the handle, on [nativeDispatcher]. */
    suspend fun <T> explorerCall(block: (Long) -> NativeResult<T>): NativeResult<T> {
        val handle = _state.value?.handle ?: return NativeResult.Err("Keine ISO-Datei offen", false)
        return withContext(nativeDispatcher) { block(handle) }
    }

    fun close(reason: String = "UI: schließen") {
        val current = _state.value ?: return
        _state.value = null
        val handle = current.handle ?: return
        SLog.i(TAG, "Schließe ISO „${current.label}“ (Handle $handle): $reason")
        scope.launch(nativeDispatcher) { NativeBridge.nativeIsoClose(handle) }
    }

    private fun displayName(uri: Uri): String = runCatching {
        app.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    }.getOrNull() ?: uri.lastPathSegment ?: "ISO"
}

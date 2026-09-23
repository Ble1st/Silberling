package de.ble1st.silberling.burn

import android.app.Application
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.provider.OpenableColumns
import de.ble1st.silberling.NativeBridge
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.usb.ImageProbe
import de.ble1st.silberling.usb.NativeResult
import de.ble1st.silberling.usb.parseEnvelope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** The image file picked for burning, and what Rust found in it. */
data class PickedImage(
    val uri: Uri,
    val label: String,
    val probe: ImageProbe? = null,
    val error: String? = null,
    val probing: Boolean = false,
)

/**
 * Step 7.5: the image file to burn, picked via the Storage Access Framework. Only the URI is
 * kept; every use opens a fresh fd and hands it to Rust, which owns and closes it – the probe
 * here, and the burn itself ([openForRust]). The file is never copied.
 */
object BurnImage {
    private const val TAG = "burn/image"

    private lateinit var app: Application
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private val _state = MutableStateFlow<PickedImage?>(null)
    val state: StateFlow<PickedImage?> = _state.asStateFlow()

    fun init(application: Application) {
        app = application
    }

    fun pick(uri: Uri) {
        val label = displayName(uri)
        SLog.i(TAG, "UI: Brennquelle gewählt: $uri („$label“)")
        _state.value = PickedImage(uri, label, probing = true)
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val result = withContext(Dispatchers.IO) {
                when (val fd = openForRust(uri)) {
                    is NativeResult.Err -> fd
                    is NativeResult.Ok -> parseEnvelope(NativeBridge.nativeImageProbe(fd.value, label)) { ImageProbe.from(it as JSONObject) }
                }
            }
            if (_state.value?.uri != uri) return@launch
            val ms = SystemClock.elapsedRealtime() - started
            _state.value = when (result) {
                is NativeResult.Ok -> {
                    val p = result.value
                    SLog.i(TAG, "Brennquelle „$label“: ${p.filesystem}, Volume „${p.volumeId ?: "–"}“, ${p.sectors} Sektoren (%.1f MiB), $ms ms".format(p.mib))
                    PickedImage(uri, label, probe = p)
                }
                is NativeResult.Err -> {
                    SLog.w(TAG, "Brennquelle „$label“ nicht prüfbar: ${result.message}")
                    PickedImage(uri, label, error = result.message)
                }
            }
        }
    }

    fun clear() {
        SLog.i(TAG, "UI: Brennquelle verworfen")
        _state.value = null
    }

    /**
     * Opens [uri] read-only and detaches the fd for Rust, which owns it from then on. Blocking
     * (SAF providers may hit the network); call off the main thread.
     */
    fun openForRust(uri: Uri): NativeResult<Int> {
        if (!NativeBridge.isLoaded) return NativeResult.Err("Native Bibliothek nicht geladen: ${NativeBridge.loadError}", false)
        val pfd: ParcelFileDescriptor = try {
            app.contentResolver.openFileDescriptor(uri, "r")
        } catch (e: Exception) {
            SLog.e(TAG, "openFileDescriptor($uri) fehlgeschlagen", e)
            return NativeResult.Err("Datei nicht lesbar: ${e.message}", false)
        } ?: return NativeResult.Err("ContentResolver lieferte keinen Dateideskriptor", false)
        SLog.d(TAG, "ParcelFileDescriptor: statSize=${pfd.statSize} B")
        val fd = pfd.detachFd()
        SLog.i(TAG, "fd $fd geht an Rust (Besitz übertragen)")
        return NativeResult.Ok(fd)
    }

    private fun displayName(uri: Uri): String = runCatching {
        app.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    }.getOrNull() ?: uri.lastPathSegment ?: "Image"
}

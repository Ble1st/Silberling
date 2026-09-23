package de.ble1st.silberling.burn

import android.app.Application
import android.net.Uri
import android.os.SystemClock
import android.provider.DocumentsContract
import de.ble1st.silberling.NativeBridge
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.usb.ImageProbe
import de.ble1st.silberling.usb.NativeResult
import de.ble1st.silberling.usb.parseEnvelope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/** One file or folder found under the picked tree. [uri] is null for folders. */
class ScannedEntry(val path: String, val isDir: Boolean, val size: Long, val mtimeMs: Long, val uri: Uri?)

/** The UDF layout Rust planned for the folder (`udf::build::LayoutSummary`). */
data class FolderPlan(
    val volumeId: String,
    val sectors: Long,
    val files: Int,
    val dirs: Int,
    val dataBytes: Long,
    val metadataSectors: Long,
    val videoTsFiles: Int?,
    val titleSets: Int?,
    /** Names the ISO 9660 tree had to shorten/upper-case (Joliet and UDF keep them). */
    val isoRenamed: Int,
    val warnings: List<String>,
) {
    val mib: Double get() = sectors * 2048 / 1048576.0

    /** So the burn options can treat a folder like an image file. */
    fun asProbe() = ImageProbe(
        label = "Ordner „$volumeId“",
        bytes = sectors * 2048,
        sectors = sectors,
        iso9660 = true,
        udf = true,
        volumeId = volumeId,
        filesystem = if (videoTsFiles != null) "UDF 1.02 + ISO 9660 (DVD-Video)" else "UDF 1.02 + ISO 9660/Joliet",
    )

    companion object {
        fun from(o: JSONObject): FolderPlan {
            val v = o.optJSONObject("video_ts")
            val w = o.optJSONArray("warnings") ?: JSONArray()
            return FolderPlan(
                volumeId = o.optString("volume_id"),
                sectors = o.optLong("sectors"),
                files = o.optInt("files"),
                dirs = o.optInt("dirs"),
                dataBytes = o.optLong("data_bytes"),
                metadataSectors = o.optLong("metadata_sectors"),
                videoTsFiles = v?.optInt("files"),
                titleSets = v?.optInt("title_sets"),
                isoRenamed = o.optInt("iso_renamed"),
                warnings = List(w.length()) { w.getString(it) },
            )
        }
    }
}

data class PickedFolder(
    val treeUri: Uri,
    val name: String,
    val volumeId: String,
    val scanning: Boolean = true,
    /** Entries found so far (scan progress). */
    val found: Int = 0,
    val plan: FolderPlan? = null,
    val error: String? = null,
)

/**
 * Phase 8.3: a folder picked for burning (SAF document tree). The scan walks the tree once and
 * keeps the document URIs; Rust plans the UDF layout from paths and sizes and, while burning,
 * asks for each file through [openFd] – a JNI callback from its read-ahead thread. Nothing is
 * copied.
 *
 * Picking a `VIDEO_TS` folder itself (instead of the folder around it) burns it as `VIDEO_TS/`.
 */
object FolderSource {
    private const val TAG = "burn/folder"
    private const val MAX_VOLUME = 30

    private lateinit var app: Application
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var scanJob: Job? = null

    private val _state = MutableStateFlow<PickedFolder?>(null)
    val state: StateFlow<PickedFolder?> = _state.asStateFlow()

    /** The last scan, indexed like the JSON handed to Rust. */
    @Volatile private var entries: List<ScannedEntry> = emptyList()

    fun init(application: Application) {
        app = application
    }

    fun pick(treeUri: Uri) {
        scanJob?.cancel()
        val rootId = DocumentsContract.getTreeDocumentId(treeUri)
        val name = displayName(treeUri, rootId)
        val volume = name.uppercase().replace(Regex("[^A-Z0-9_ ]"), "_").take(MAX_VOLUME).ifBlank { "SILBERLING" }
        SLog.i(TAG, "UI: Ordner gewählt: $treeUri („$name“), Volume-Vorschlag „$volume“")
        _state.value = PickedFolder(treeUri, name, volume)
        entries = emptyList()
        scanJob = scope.launch {
            val started = SystemClock.elapsedRealtime()
            val scanned = withContext(Dispatchers.IO) {
                runCatching {
                    val out = ArrayList<ScannedEntry>()
                    val prefix = if (name.equals("VIDEO_TS", ignoreCase = true)) "VIDEO_TS/" else ""
                    if (prefix.isNotEmpty()) SLog.i(TAG, "Gewählt ist VIDEO_TS selbst – wird als VIDEO_TS/ auf die Disc gelegt")
                    walk(treeUri, rootId, prefix.trimEnd('/'), out)
                    out
                }
            }
            val ms = SystemClock.elapsedRealtime() - started
            scanned.onSuccess { list ->
                entries = list
                val bytes = list.sumOf { it.size }
                SLog.i(TAG, "Scan „$name“: ${list.count { !it.isDir }} Dateien, ${list.count { it.isDir }} Ordner, %.1f MiB, $ms ms".format(bytes / 1048576.0))
                replan()
            }.onFailure {
                SLog.e(TAG, "Scan von „$name“ fehlgeschlagen nach $ms ms", it)
                _state.update { s -> s?.copy(scanning = false, error = "Ordner nicht lesbar: ${it.message}") }
            }
        }
    }

    /** Recursive DocumentsContract walk. Runs on IO. */
    private fun walk(tree: Uri, docId: String, path: String, out: MutableList<ScannedEntry>) {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, docId)
        val cols = arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED,
        )
        val dirs = ArrayList<Pair<String, String>>()
        app.contentResolver.query(children, cols, null, null, null)?.use { c ->
            while (c.moveToNext()) {
                val id = c.getString(0)
                val name = c.getString(1) ?: continue
                val isDir = c.getString(2) == DocumentsContract.Document.MIME_TYPE_DIR
                val rel = if (path.isEmpty()) name else "$path/$name"
                val mtime = if (c.isNull(4)) 0L else c.getLong(4)
                if (isDir) {
                    out += ScannedEntry(rel, true, 0, mtime, null)
                    dirs += id to rel
                } else {
                    val size = if (c.isNull(3)) 0L else c.getLong(3)
                    out += ScannedEntry(rel, false, size, mtime, DocumentsContract.buildDocumentUriUsingTree(tree, id))
                }
                if (out.size % 200 == 0) _state.update { it?.copy(found = out.size) }
            }
        } ?: error("Keine Antwort vom Dokumentanbieter für „$path“")
        for ((id, rel) in dirs) walk(tree, id, rel, out)
    }

    fun setVolume(volume: String) {
        val v = volume.take(MAX_VOLUME)
        if (_state.value?.volumeId == v) return
        SLog.i(TAG, "UI: Volume-Name „$v“")
        _state.update { it?.copy(volumeId = v) }
        if (entries.isNotEmpty()) replan()
    }

    private fun replan() {
        val s = _state.value ?: return
        val json = entriesJson()
        _state.update { it?.copy(scanning = true, error = null) }
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                if (!NativeBridge.isLoaded) NativeResult.Err("Native Bibliothek nicht geladen", false)
                else parseEnvelope(NativeBridge.nativeFolderPlan(json, s.volumeId)) { FolderPlan.from(it as JSONObject) }
            }
            if (_state.value?.treeUri != s.treeUri) return@launch
            when (result) {
                is NativeResult.Ok -> {
                    val p = result.value
                    SLog.i(TAG, "Layout „${p.volumeId}“: ${p.files} Dateien, ${p.dirs} Ordner, ${p.sectors} Sektoren (%.1f MiB), VIDEO_TS ${p.videoTsFiles ?: "nein"}, Warnungen ${p.warnings}".format(p.mib))
                    _state.update { it?.copy(scanning = false, plan = p, found = entries.size) }
                }
                is NativeResult.Err -> {
                    SLog.w(TAG, "Layout abgelehnt: ${result.message}")
                    _state.update { it?.copy(scanning = false, plan = null, error = result.message) }
                }
            }
        }
    }

    fun entriesJson(): String {
        val arr = JSONArray()
        for (e in entries) {
            arr.put(JSONObject().put("path", e.path).put("is_dir", e.isDir).put("size", e.size).put("mtime_ms", e.mtimeMs))
        }
        return arr.toString()
    }

    fun clear() {
        SLog.i(TAG, "UI: Ordner verworfen")
        scanJob?.cancel()
        _state.value = null
        entries = emptyList()
    }

    /**
     * Called by Rust (burner read-ahead thread, `jni_burn.rs`) for file [index] of [entriesJson]:
     * a detached read-only fd, or -1. Must not throw.
     */
    @JvmStatic
    fun openFd(index: Int): Int {
        val e = entries.getOrNull(index)
        if (e?.uri == null) {
            SLog.e(TAG, "openFd($index): kein solcher Dateieintrag (${entries.size} bekannt)")
            return -1
        }
        return try {
            // Closing a detached ParcelFileDescriptor leaves the fd alone; it only frees the wrapper.
            app.contentResolver.openFileDescriptor(e.uri, "r")?.use { pfd ->
                val size = pfd.statSize
                if (size >= 0 && size != e.size) SLog.w(TAG, "„${e.path}“: jetzt $size B, beim Scan ${e.size} B")
                val fd = pfd.detachFd()
                SLog.d(TAG, "openFd($index) „${e.path}“ → fd $fd")
                fd
            } ?: -1
        } catch (t: Throwable) {
            SLog.e(TAG, "openFd($index) „${e.path}“ fehlgeschlagen", t)
            -1
        }
    }

    private fun displayName(tree: Uri, docId: String): String = runCatching {
        app.contentResolver.query(DocumentsContract.buildDocumentUriUsingTree(tree, docId), arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) c.getString(0) else null
        }
    }.getOrNull() ?: docId.substringAfterLast('/').substringAfterLast(':').ifEmpty { "Ordner" }
}

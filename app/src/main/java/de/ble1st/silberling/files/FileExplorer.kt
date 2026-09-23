package de.ble1st.silberling.files

import android.app.Application
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.provider.DocumentsContract
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import de.ble1st.silberling.NativeBridge
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.IsoManager
import de.ble1st.silberling.usb.NativeResult
import de.ble1st.silberling.usb.parseEnvelope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

enum class ExplorerSource(val label: String) { DRIVE("Disc im Laufwerk"), ISO("ISO-Datei") }

/** What an export is for: a file the user saves, or a temporary copy handed to a viewer app. */
enum class ExportTarget { SAVE, OPEN }

data class ExportRun(
    val name: String,
    val target: ExportTarget,
    val progress: ExportProgress? = null,
    val report: ExportReport? = null,
    val error: String? = null,
    val cancelRequested: Boolean = false,
) {
    val running: Boolean get() = report == null && error == null
}

data class ExplorerState(
    val source: ExplorerSource = ExplorerSource.DRIVE,
    val info: FsInfo? = null,
    /** Folder names from the root down. */
    val path: List<String> = emptyList(),
    val entries: List<FsEntry> = emptyList(),
    val loading: Boolean = false,
    val error: String? = null,
    val export: ExportRun? = null,
) {
    val pathString: String get() = path.joinToString("/")
}

/**
 * The small file explorer: browses a data disc in the drive or an opened ISO file and copies
 * single files out. Rust reads the disc **raw** (`discfs`); CSS-protected video cannot be
 * exported, the Rust side refuses it and says so.
 */
object FileExplorer {
    private const val TAG = "files"
    private const val PROGRESS_POLL_MS = 300L
    private const val CACHE_DIR = "explorer"

    private lateinit var app: Application
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private val _state = MutableStateFlow(ExplorerState())
    val state: StateFlow<ExplorerState> = _state.asStateFlow()

    fun init(application: Application) {
        app = application
    }

    private suspend fun <T> call(what: String, exclusive: Boolean = false, block: (Long) -> NativeResult<T>): NativeResult<T> {
        if (!NativeBridge.isLoaded) return NativeResult.Err("Native Bibliothek nicht geladen", false)
        return when (_state.value.source) {
            ExplorerSource.DRIVE -> DriveManager.explorerCall(what, exclusive, block)
            ExplorerSource.ISO -> IsoManager.explorerCall(block)
        }
    }

    fun selectSource(source: ExplorerSource) {
        if (_state.value.source == source) return
        if (_state.value.export?.running == true) return
        SLog.i(TAG, "UI: Quelle ${source.label}")
        _state.value = ExplorerState(source = source)
        scope.launch(Dispatchers.IO) { NativeBridge.nativeFsClose() }
    }

    /** Opens the file system afresh and lists the current folder (or the root if it is gone). */
    fun refresh(why: String) {
        val s = _state.value
        if (s.loading || s.export?.running == true) return
        SLog.i(TAG, "Explorer neu einlesen (${s.source.label}): $why")
        _state.update { it.copy(loading = true, error = null) }
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val opened = call("öffnen") { parseEnvelope(NativeBridge.nativeFsOpen(it)) { v -> FsInfo.from(v as JSONObject) } }
            when (opened) {
                is NativeResult.Ok -> {
                    SLog.i(TAG, "Dateisystem ${opened.value.filesystem} „${opened.value.volumeId}“ nach ${SystemClock.elapsedRealtime() - started} ms")
                    _state.update { it.copy(info = opened.value) }
                    list(_state.value.path, fallbackToRoot = true)
                }
                is NativeResult.Err -> {
                    SLog.w(TAG, "Dateisystem nicht zu öffnen: ${opened.message}")
                    _state.update { it.copy(loading = false, info = null, entries = emptyList(), path = emptyList(), error = opened.message) }
                }
            }
        }
    }

    /** Called when the disc/image went away. */
    fun clear(why: String) {
        if (_state.value.info == null && _state.value.error == null) return
        if (_state.value.export?.running == true) return
        SLog.i(TAG, "Explorer geleert: $why")
        _state.update { ExplorerState(source = it.source) }
        scope.launch(Dispatchers.IO) { NativeBridge.nativeFsClose() }
    }

    fun enter(entry: FsEntry) {
        if (!entry.isDir || _state.value.loading) return
        SLog.i(TAG, "UI: Ordner „${entry.name}“ öffnen")
        list(_state.value.path + entry.name)
    }

    /** Jumps to the folder at [depth] (0 = root) of the current path. */
    fun goTo(depth: Int) {
        val s = _state.value
        if (s.loading || depth >= s.path.size) return
        SLog.i(TAG, "UI: zurück nach „/${s.path.take(depth).joinToString("/")}“")
        list(s.path.take(depth))
    }

    /** Back one level; false at the root (lets the system back gesture through). */
    fun up(): Boolean {
        val s = _state.value
        if (s.path.isEmpty()) return false
        goTo(s.path.size - 1)
        return true
    }

    private fun list(path: List<String>, fallbackToRoot: Boolean = false) {
        _state.update { it.copy(loading = true, error = null) }
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val joined = path.joinToString("/")
            val result = call("Ordner") { parseEnvelope(NativeBridge.nativeFsList(it, joined)) { v -> FsListing.from(v as JSONObject) } }
            val ms = SystemClock.elapsedRealtime() - started
            when (result) {
                is NativeResult.Ok -> {
                    val dirs = result.value.entries.count { it.isDir }
                    SLog.i(TAG, "„/$joined“: $dirs Ordner, ${result.value.entries.size - dirs} Dateien, $ms ms")
                    _state.update { it.copy(loading = false, info = result.value.info, path = path, entries = result.value.entries) }
                }
                is NativeResult.Err -> {
                    SLog.w(TAG, "„/$joined“ nicht lesbar nach $ms ms: ${result.message}")
                    if (fallbackToRoot && path.isNotEmpty()) {
                        list(emptyList())
                    } else {
                        _state.update { it.copy(loading = false, error = result.message) }
                    }
                }
            }
        }
    }

    /** Copies [entry] into the document the user created with the system "save as" dialog. */
    fun exportTo(entry: FsEntry, uri: Uri) {
        SLog.i(TAG, "UI: „${entry.name}“ (${entry.size} B) speichern nach $uri")
        runExport(entry, ExportTarget.SAVE, cleanup = {
            runCatching { DocumentsContract.deleteDocument(app.contentResolver, uri) }
                .onSuccess { SLog.i(TAG, "Unvollständige Datei gelöscht: $uri") }
                .onFailure { SLog.w(TAG, "Unvollständige Datei nicht löschbar ($uri): ${it.message}") }
        }) {
            val pfd = app.contentResolver.openFileDescriptor(uri, "wt")
                ?: runCatching { app.contentResolver.openFileDescriptor(uri, "w") }.getOrNull()
                ?: error("kein Schreib-Dateideskriptor für $uri")
            pfd.detachFd()
        }
    }

    /** Copies [entry] into the app cache and hands it to a viewer app. */
    fun open(entry: FsEntry) {
        SLog.i(TAG, "UI: „${entry.name}“ (${entry.size} B) öffnen")
        val dir = File(app.cacheDir, CACHE_DIR)
        // Only the last opened file is kept.
        dir.deleteRecursively()
        dir.mkdirs()
        val file = File(dir, entry.name.replace('/', '_'))
        runExport(entry, ExportTarget.OPEN, cleanup = { file.delete() }, onComplete = { view(file) }) {
            ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_WRITE_ONLY or ParcelFileDescriptor.MODE_CREATE or ParcelFileDescriptor.MODE_TRUNCATE).detachFd()
        }
    }

    private fun runExport(entry: FsEntry, target: ExportTarget, cleanup: () -> Unit, onComplete: () -> Unit = {}, openFd: () -> Int) {
        val s = _state.value
        if (s.export?.running == true || s.loading) {
            SLog.w(TAG, "Export ignoriert: läuft schon oder Ordner lädt")
            return
        }
        val path = (s.path + entry.name).joinToString("/")
        _state.update { it.copy(export = ExportRun(entry.name, target)) }
        val poller = scope.launch(Dispatchers.Default) {
            while (isActive) {
                delay(PROGRESS_POLL_MS)
                val p = parseEnvelope(NativeBridge.nativeFsProgress()) { ExportProgress.from(it as JSONObject) }
                if (p is NativeResult.Ok) withContext(Dispatchers.Main) { _state.update { st -> st.copy(export = st.export?.copy(progress = p.value)) } }
            }
        }
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val result = call("Export", exclusive = true) { handle ->
                val fd = try {
                    openFd()
                } catch (e: Exception) {
                    SLog.e(TAG, "Ziel nicht zu öffnen", e)
                    return@call NativeResult.Err("Ziel nicht beschreibbar: ${e.message}", false)
                }
                SLog.i(TAG, "Export „/$path“ → fd $fd (Besitz geht an Rust)")
                parseEnvelope(NativeBridge.nativeFsExport(handle, path, fd)) { ExportReport.from(it as JSONObject) }
            }
            poller.cancel()
            val ms = SystemClock.elapsedRealtime() - started
            when (result) {
                is NativeResult.Ok -> {
                    val r = result.value
                    SLog.i(TAG, "Export „${r.name}“: ${if (r.complete) "vollständig" else "UNVOLLSTÄNDIG"} – ${r.bytes}/${r.size} B, ${r.meanKbps} kB/s, unlesbar ${r.unreadable}, CSS ${r.css}, $ms ms: ${r.text}")
                    if (!r.complete) withContext(Dispatchers.IO) { cleanup() }
                    _state.update { it.copy(export = it.export?.copy(report = r)) }
                    if (r.complete) onComplete()
                }
                is NativeResult.Err -> {
                    SLog.w(TAG, "Export fehlgeschlagen nach $ms ms: ${result.message}")
                    withContext(Dispatchers.IO) { cleanup() }
                    _state.update { it.copy(export = it.export?.copy(error = result.message)) }
                }
            }
        }
    }

    fun cancelExport() {
        if (_state.value.export?.running != true) return
        SLog.w(TAG, "UI: Export abbrechen")
        NativeBridge.nativeFsCancel()
        _state.update { it.copy(export = it.export?.copy(cancelRequested = true)) }
    }

    fun dismissExport() = _state.update { if (it.export?.running == true) it else it.copy(export = null) }

    fun mimeOf(name: String): String =
        MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"

    private fun view(file: File) {
        val uri = FileProvider.getUriForFile(app, "${app.packageName}.fileprovider", file)
        val mime = mimeOf(file.name)
        SLog.i(TAG, "Übergebe „${file.name}“ ($mime, ${file.length()} B) an eine Anzeige-App")
        val intent = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        try {
            app.startActivity(Intent.createChooser(intent, file.name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (e: ActivityNotFoundException) {
            SLog.w(TAG, "Keine App für $mime: ${e.message}")
            _state.update { it.copy(export = it.export?.copy(error = "Keine App zum Öffnen von $mime gefunden – „Speichern unter …“ geht trotzdem.")) }
        }
    }
}

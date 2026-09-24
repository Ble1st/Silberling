package de.ble1st.silberling.ui.files

import androidx.compose.ui.semantics.Role
import androidx.compose.ui.res.stringResource
import de.ble1st.silberling.R
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContract
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.InsertDriveFile
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import de.ble1st.silberling.files.ExplorerSource
import de.ble1st.silberling.files.ExplorerState
import de.ble1st.silberling.files.ExportRun
import de.ble1st.silberling.files.ExportTarget
import de.ble1st.silberling.files.FileExplorer
import de.ble1st.silberling.files.FsEntry
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.DriveState
import de.ble1st.silberling.usb.IsoManager
import de.ble1st.silberling.usb.Medium
import java.util.Locale

private const val TAG = "ui/files"

/** "Save as" with a MIME type chosen per file (the stock contract fixes it at creation). */
private class SaveAs : ActivityResultContract<Pair<String, String>, Uri?>() {
    override fun createIntent(context: Context, input: Pair<String, String>): Intent =
        Intent(Intent.ACTION_CREATE_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType(input.second)
            .putExtra(Intent.EXTRA_TITLE, input.first)

    override fun parseResult(resultCode: Int, intent: Intent?): Uri? = if (resultCode == Activity.RESULT_OK) intent?.data else null
}

/**
 * The small file explorer: data CDs/DVDs in the drive or an ISO file, browse and copy files out.
 * Reads the disc raw – protected films cannot be exported (the Rust side refuses with a message).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FilesScreen() {
    val s by FileExplorer.state.collectAsStateWithLifecycle()
    val drive by DriveManager.state.collectAsStateWithLifecycle()
    val iso by IsoManager.state.collectAsStateWithLifecycle()
    val c = drive as? DriveState.Connected
    val discReady = c?.status?.let { it.ready && it.medium == Medium.PRESENT } == true && c.busy != DriveManager.BURN_BUSY
    val isoHandle = iso?.handle

    // Follow the source: a disc arriving or leaving, an ISO being opened or closed.
    LaunchedEffect(s.source, discReady, isoHandle) {
        val available = when (s.source) {
            ExplorerSource.DRIVE -> discReady
            ExplorerSource.ISO -> isoHandle != null
        }
        if (available) FileExplorer.refresh("Quelle bereit") else FileExplorer.clear("Quelle nicht (mehr) da")
    }

    val exporting = s.export?.running == true
    val view = LocalView.current
    DisposableEffect(exporting) {
        // A long export must not stop because the screen went off.
        view.keepScreenOn = exporting
        onDispose { view.keepScreenOn = false }
    }
    BackHandler(enabled = s.path.isNotEmpty()) { FileExplorer.up() }

    val pickIso = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        SLog.i(TAG, "ISO-Auswahl: ${uri ?: "abgebrochen"}")
        uri?.let(IsoManager::open)
    }
    var chosen by remember { mutableStateOf<FsEntry?>(null) }
    var saving by remember { mutableStateOf<FsEntry?>(null) }
    val saveAs = rememberLauncherForActivityResult(SaveAs()) { uri ->
        val entry = saving
        SLog.i(TAG, "Speichern-Dialog: ${uri ?: "abgebrochen"} für „${entry?.name}“")
        if (uri != null && entry != null) FileExplorer.exportTo(entry, uri)
        saving = null
    }

    Scaffold(
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.files_title)) },
                actions = {
                    IconButton(onClick = { FileExplorer.refresh("Knopf") }, enabled = !s.loading && !exporting) {
                        Icon(Icons.Filled.Refresh, contentDescription = stringResource(R.string.files_refresh))
                    }
                },
            )
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding).padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ExplorerSource.entries.forEach { src ->
                    FilterChip(
                        selected = s.source == src,
                        onClick = { FileExplorer.selectSource(src) },
                        enabled = !exporting,
                        label = {
                            Text(
                                stringResource(
                                    when (src) {
                                        ExplorerSource.DRIVE -> R.string.files_source_drive
                                        ExplorerSource.ISO -> R.string.files_source_iso
                                    },
                                ),
                            )
                        },
                    )
                }
            }
            SourceLine(s, c, discReady, iso?.label, onPickIso = { pickIso.launch(arrayOf("*/*")) })
            s.export?.let { ExportCard(it) }
            if (s.info != null) Breadcrumbs(s)
            if (s.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
            s.error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
            if (s.info != null && !s.loading && s.entries.isEmpty() && s.error == null) {
                Text(stringResource(R.string.files_empty_folder), style = MaterialTheme.typography.bodySmall)
            }
            LazyColumn(Modifier.weight(1f)) {
                items(s.entries, key = { it.name }) { e ->
                    EntryRow(e) {
                        if (e.isDir) FileExplorer.enter(e) else chosen = e
                    }
                    HorizontalDivider()
                }
            }
        }
    }

    chosen?.let { e ->
        AlertDialog(
            onDismissRequest = { chosen = null },
            icon = { Icon(Icons.AutoMirrored.Filled.InsertDriveFile, contentDescription = null) },
            title = { Text(e.name) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(stringResource(R.string.files_size_exact, formatSize(e.size), e.size))
                    Text(stringResource(R.string.files_modified, e.modified))
                    e.lba?.let { Text(stringResource(R.string.files_lba, it), style = MaterialTheme.typography.bodySmall) }
                    if (e.hidden) Text(stringResource(R.string.files_hidden), style = MaterialTheme.typography.bodySmall)
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    chosen = null
                    saving = e
                    saveAs.launch(e.name to FileExplorer.mimeOf(e.name))
                }) { Text(stringResource(R.string.files_save_as)) }
            },
            dismissButton = {
                TextButton(onClick = {
                    chosen = null
                    FileExplorer.open(e)
                }) { Text(stringResource(R.string.files_open)) }
            },
        )
    }
}

@Composable
private fun SourceLine(s: ExplorerState, c: DriveState.Connected?, discReady: Boolean, isoLabel: String?, onPickIso: () -> Unit) {
    val small = MaterialTheme.typography.bodySmall
    when (s.source) {
        ExplorerSource.DRIVE -> when {
            c == null -> Text(stringResource(R.string.files_no_drive), style = small)
            c.busy == DriveManager.BURN_BUSY -> Text(stringResource(R.string.files_drive_burning), style = small)
            !discReady -> Text(stringResource(R.string.files_no_disc, c.status?.readiness ?: stringResource(R.string.files_status_unknown)), style = small)
            else -> Unit
        }
        ExplorerSource.ISO -> Row(verticalAlignment = Alignment.CenterVertically) {
            Text(isoLabel?.let { "„$it“" } ?: stringResource(R.string.files_no_iso), style = small, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
            OutlinedButton(onClick = onPickIso) {
                Icon(Icons.Filled.FolderOpen, contentDescription = null)
                Spacer(Modifier.width(6.dp))
                Text(if (isoLabel == null) stringResource(R.string.files_pick_iso) else stringResource(R.string.files_pick_other_iso))
            }
        }
    }
    s.info?.let { i ->
        val also = if (i.also.isEmpty()) "" else " · " + i.also.joinToString(" · ")
        Text(stringResource(R.string.files_volume_info, i.filesystem, i.volumeId.ifEmpty { stringResource(R.string.files_volume_unnamed) }, formatSize(i.sectors * 2048)) + also, style = small, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun Breadcrumbs(s: ExplorerState) {
    Row(Modifier.horizontalScroll(rememberScrollState()), verticalAlignment = Alignment.CenterVertically) {
        val names = listOf(s.info?.volumeId?.ifEmpty { null } ?: stringResource(R.string.files_disc)) + s.path
        names.forEachIndexed { depth, name ->
            if (depth > 0) Icon(Icons.Filled.ChevronRight, contentDescription = null, modifier = Modifier.size(16.dp))
            TextButton(onClick = { FileExplorer.goTo(depth) }, enabled = depth < s.path.size && !s.loading) {
                Text(name, maxLines = 1)
            }
        }
    }
}

@Composable
private fun EntryRow(e: FsEntry, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .clickable(
                onClickLabel = stringResource(if (e.isDir) R.string.files_open_folder else R.string.files_file_options),
                role = Role.Button,
                onClick = onClick,
            )
            .padding(vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            if (e.isDir) Icons.Filled.Folder else Icons.AutoMirrored.Filled.InsertDriveFile,
            contentDescription = null,
            tint = if (e.isDir) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(e.name, maxLines = 2, overflow = TextOverflow.Ellipsis, color = if (e.hidden) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface)
            val meta = if (e.isDir) e.modified else "${formatSize(e.size)} · ${e.modified}"
            Text(meta, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun ExportCard(run: ExportRun) {
    val css = run.report?.css == true
    val failed = run.error != null || (run.report != null && !run.report.complete)
    val colors = if (failed) CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer) else CardDefaults.cardColors()
    Card(Modifier.fillMaxWidth(), colors = colors) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            val verb = stringResource(if (run.target == ExportTarget.OPEN) R.string.files_open else R.string.files_save)
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (css) Icon(Icons.Filled.Lock, contentDescription = stringResource(R.string.files_css_protected), modifier = Modifier.size(18.dp))
                if (css) Spacer(Modifier.width(6.dp))
                Text(stringResource(R.string.files_export_title, verb, run.name), style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (run.running) {
                val p = run.progress
                if (p == null) LinearProgressIndicator(Modifier.fillMaxWidth()) else LinearProgressIndicator(progress = { p.fraction }, modifier = Modifier.fillMaxWidth())
                p?.let {
                    Text(
                        stringResource(R.string.files_progress, formatSize(it.done), formatSize(it.total)) + (if (it.unreadable > 0) stringResource(R.string.files_unreadable, it.unreadable) else ""),
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                TextButton(onClick = FileExplorer::cancelExport, enabled = !run.cancelRequested) {
                    Text(if (run.cancelRequested) stringResource(R.string.files_cancelling) else stringResource(R.string.action_cancel))
                }
            } else {
                run.report?.let { r ->
                    Text(r.text, style = MaterialTheme.typography.bodySmall)
                    if (r.complete) Text(stringResource(R.string.files_export_stats, formatSize(r.bytes), (r.ms / 1000.0).toString(), r.meanKbps.toString()), style = MaterialTheme.typography.bodySmall)
                }
                run.error?.let { Text(it, style = MaterialTheme.typography.bodySmall) }
                TextButton(onClick = FileExplorer::dismissExport) { Text(stringResource(R.string.action_ok)) }
            }
        }
    }
}

private fun formatSize(bytes: Long): String = when {
    bytes < 1024 -> "$bytes B"
    bytes < 1024L * 1024 -> String.format(Locale.GERMANY, "%.1f KiB", bytes / 1024.0)
    bytes < 1024L * 1024 * 1024 -> String.format(Locale.GERMANY, "%.1f MiB", bytes / 1_048_576.0)
    else -> String.format(Locale.GERMANY, "%.2f GiB", bytes / 1_073_741_824.0)
}

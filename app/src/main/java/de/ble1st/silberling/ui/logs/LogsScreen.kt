package de.ble1st.silberling.ui.logs

import android.content.pm.ApplicationInfo
import android.widget.Toast
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ArrowDropDown
import androidx.compose.material.icons.filled.Flag
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Share
import androidx.compose.material.icons.filled.VerticalAlignBottom
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.viewmodel.compose.viewModel
import de.ble1st.silberling.log.LogExporter
import de.ble1st.silberling.log.LogLevel
import de.ble1st.silberling.log.LogLine
import de.ble1st.silberling.log.LogSystem
import de.ble1st.silberling.log.SLog
import kotlinx.coroutines.launch
import java.io.File

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LogsScreen(vm: LogsViewModel = viewModel()) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val lines by vm.visibleLines.collectAsState()
    val files by vm.files.collectAsState()
    val selected by vm.selected.collectAsState()
    val filter by vm.filter.collectAsState()
    val follow by vm.follow.collectAsState()
    val recordingLevel by vm.recordingLevel.collectAsState()
    val debuggable = remember { (context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0 }

    var menuOpen by remember { mutableStateOf(false) }
    var showMarker by remember { mutableStateOf(false) }
    var pendingCrash by remember { mutableStateOf<CrashTest?>(null) }
    var exporting by remember { mutableStateOf(false) }

    Scaffold(
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        topBar = {
            TopAppBar(
                title = { Text("Logs") },
                actions = {
                    IconButton(onClick = { showMarker = true }) { Icon(Icons.Filled.Flag, contentDescription = "Marker setzen") }
                    IconButton(
                        enabled = !exporting,
                        onClick = {
                            exporting = true
                            scope.launch {
                                try {
                                    val zip = vm.exportZip(context)
                                    context.startActivity(LogExporter.shareIntent(context, zip))
                                } catch (t: Throwable) {
                                    SLog.e("LogsScreen", "Log-Export fehlgeschlagen", t)
                                    Toast.makeText(context, "Export fehlgeschlagen: ${t.message}", Toast.LENGTH_LONG).show()
                                } finally {
                                    exporting = false
                                }
                            }
                        },
                    ) { Icon(Icons.Filled.Share, contentDescription = "Logs teilen") }
                    Box {
                        IconButton(onClick = { menuOpen = true }) { Icon(Icons.Filled.MoreVert, contentDescription = "Mehr") }
                        DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                            MenuHeader("Aufzeichnungs-Level")
                            LogLevel.entries.forEach { level ->
                                DropdownMenuItem(
                                    text = { Text(level.name) },
                                    leadingIcon = { RadioButton(selected = level == recordingLevel, onClick = null) },
                                    onClick = {
                                        vm.setRecordingLevel(level)
                                        menuOpen = false
                                    },
                                )
                            }
                            if (debuggable) {
                                HorizontalDivider()
                                MenuHeader("Absturz-Tests")
                                CrashTest.entries.forEach { test ->
                                    DropdownMenuItem(
                                        text = { Text(test.label) },
                                        enabled = test == CrashTest.KOTLIN || LogSystem.isNative,
                                        onClick = {
                                            pendingCrash = test
                                            menuOpen = false
                                        },
                                    )
                                }
                            }
                        }
                    }
                },
            )
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding)) {
            FileSelector(files, selected, onOpen = vm::refreshFiles, onSelect = vm::select)
            FilterBar(filter, follow, onFilter = vm::setFilter, onFollow = vm::setFollow)
            HorizontalDivider(Modifier.padding(top = 4.dp))
            LogList(lines, follow, Modifier.weight(1f))
        }
    }

    if (showMarker) {
        var text by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { showMarker = false },
            title = { Text("Marker setzen") },
            text = {
                Column {
                    Text("Wird als USER MARK ins Log geschrieben, z. B. „Laufwerk jetzt angesteckt“.")
                    Spacer(Modifier.height(12.dp))
                    OutlinedTextField(value = text, onValueChange = { text = it }, singleLine = true, modifier = Modifier.fillMaxWidth())
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    vm.mark(text)
                    showMarker = false
                }) { Text("Setzen") }
            },
            dismissButton = { TextButton(onClick = { showMarker = false }) { Text("Abbrechen") } },
        )
    }

    pendingCrash?.let { test ->
        AlertDialog(
            onDismissRequest = { pendingCrash = null },
            title = { Text("${test.label} auslösen?") },
            text = { Text("${test.explanation}\n\nDie App wird dabei beendet. Danach neu starten und das Log prüfen.") },
            confirmButton = {
                TextButton(onClick = {
                    pendingCrash = null
                    vm.crash(test)
                }) { Text("Abstürzen lassen") }
            },
            dismissButton = { TextButton(onClick = { pendingCrash = null }) { Text("Abbrechen") } },
        )
    }
}

@Composable
private fun MenuHeader(text: String) {
    Text(text, style = MaterialTheme.typography.labelMedium, modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp))
}

@Composable
private fun FileSelector(files: List<LogFileInfo>, selected: File?, onOpen: () -> Unit, onSelect: (File) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box(Modifier.padding(horizontal = 8.dp)) {
        TextButton(onClick = {
            onOpen()
            open = true
        }) {
            Text(selected?.name ?: "Keine Log-Datei", maxLines = 1, overflow = TextOverflow.Ellipsis)
            Icon(Icons.Filled.ArrowDropDown, contentDescription = null)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            files.forEach { info ->
                DropdownMenuItem(
                    text = { Text("${info.file.name}  (${info.sizeBytes / 1024} KiB)${if (info.isCurrent) "  • aktuell" else ""}") },
                    onClick = {
                        onSelect(info.file)
                        open = false
                    },
                )
            }
        }
    }
}

@Composable
private fun FilterBar(filter: LogFilter, follow: Boolean, onFilter: (LogFilter) -> Unit, onFollow: (Boolean) -> Unit) {
    var levelMenu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Box {
            TextButton(onClick = { levelMenu = true }) { Text("≥ ${filter.minLevel.letter}") }
            DropdownMenu(expanded = levelMenu, onDismissRequest = { levelMenu = false }) {
                LogLevel.entries.forEach { level ->
                    DropdownMenuItem(text = { Text("ab ${level.name}") }, onClick = {
                        onFilter(filter.copy(minLevel = level))
                        levelMenu = false
                    })
                }
            }
        }
        OutlinedTextField(
            value = filter.module,
            onValueChange = { onFilter(filter.copy(module = it)) },
            placeholder = { Text("Modul") },
            singleLine = true,
            textStyle = MaterialTheme.typography.bodySmall,
            modifier = Modifier.weight(1f).padding(end = 4.dp),
        )
        OutlinedTextField(
            value = filter.query,
            onValueChange = { onFilter(filter.copy(query = it)) },
            placeholder = { Text("Suche") },
            singleLine = true,
            textStyle = MaterialTheme.typography.bodySmall,
            modifier = Modifier.weight(1.4f),
        )
        IconToggleButton(checked = follow, onCheckedChange = onFollow) {
            Icon(
                Icons.Filled.VerticalAlignBottom,
                contentDescription = "Live mitlaufen",
                tint = if (follow) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline,
            )
        }
    }
}

@Composable
private fun LogList(lines: List<LogLine>, follow: Boolean, modifier: Modifier) {
    val state = rememberLazyListState()
    LaunchedEffect(lines.size, follow) {
        if (follow && lines.isNotEmpty()) state.scrollToItem(lines.lastIndex)
    }
    if (lines.isEmpty()) {
        Box(modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Text("Keine passenden Zeilen") }
        return
    }
    SelectionContainer(modifier) {
        LazyColumn(state = state, modifier = Modifier.fillMaxSize().padding(horizontal = 6.dp)) {
            items(count = lines.size) { index ->
                val line = lines[index]
                Text(
                    line.display,
                    fontFamily = FontFamily.Monospace,
                    fontSize = 10.sp,
                    lineHeight = 12.sp,
                    color = levelColor(line.level),
                )
            }
        }
    }
}

@Composable
private fun levelColor(level: LogLevel?): Color = when (level) {
    LogLevel.ERROR -> MaterialTheme.colorScheme.error
    LogLevel.WARN -> if (isSystemInDarkTheme()) Color(0xFFFFB74D) else Color(0xFF9A5B00)
    LogLevel.INFO -> MaterialTheme.colorScheme.onSurface
    LogLevel.DEBUG -> MaterialTheme.colorScheme.onSurfaceVariant
    LogLevel.TRACE, null -> MaterialTheme.colorScheme.outline
}

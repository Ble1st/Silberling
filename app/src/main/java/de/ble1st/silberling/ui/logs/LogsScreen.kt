package de.ble1st.silberling.ui.logs

import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.contentDescription
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.ui.res.stringResource
import de.ble1st.silberling.R
import de.ble1st.silberling.BuildConfig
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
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
    val resources = LocalResources.current
    val scope = rememberCoroutineScope()
    val lines by vm.visibleLines.collectAsStateWithLifecycle()
    val files by vm.files.collectAsStateWithLifecycle()
    val selected by vm.selected.collectAsStateWithLifecycle()
    val filter by vm.filter.collectAsStateWithLifecycle()
    val follow by vm.follow.collectAsStateWithLifecycle()
    val recordingLevel by vm.recordingLevel.collectAsStateWithLifecycle()
    // Compile-Zeit statt FLAG_DEBUGGABLE: in Release-Builds entfernt R8 das Menü samt Aufrufen.
    val debuggable = BuildConfig.DEBUG

    var menuOpen by remember { mutableStateOf(false) }
    var showMarker by remember { mutableStateOf(false) }
    var pendingCrash by remember { mutableStateOf<CrashTest?>(null) }
    var exporting by remember { mutableStateOf(false) }

    Scaffold(
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.logs_title)) },
                actions = {
                    IconButton(onClick = { showMarker = true }) { Icon(Icons.Filled.Flag, contentDescription = stringResource(R.string.logs_marker_set)) }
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
                                    Toast.makeText(context, resources.getString(R.string.logs_export_failed, t.message ?: ""), Toast.LENGTH_LONG).show()
                                } finally {
                                    exporting = false
                                }
                            }
                        },
                    ) { Icon(Icons.Filled.Share, contentDescription = stringResource(R.string.logs_share)) }
                    Box {
                        IconButton(onClick = { menuOpen = true }) { Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.action_more)) }
                        DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                            MenuHeader(stringResource(R.string.logs_recording_level))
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
                                MenuHeader(stringResource(R.string.logs_crash_tests))
                                CrashTest.entries.forEach { test ->
                                    DropdownMenuItem(
                                        text = { Text(stringResource(test.label)) },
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
            title = { Text(stringResource(R.string.logs_marker_set)) },
            text = {
                Column {
                    Text(stringResource(R.string.logs_marker_explanation))
                    Spacer(Modifier.height(12.dp))
                    OutlinedTextField(value = text, onValueChange = { text = it }, singleLine = true, modifier = Modifier.fillMaxWidth())
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    vm.mark(text)
                    showMarker = false
                }) { Text(stringResource(R.string.logs_marker_confirm)) }
            },
            dismissButton = { TextButton(onClick = { showMarker = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }

    pendingCrash?.let { test ->
        AlertDialog(
            onDismissRequest = { pendingCrash = null },
            title = { Text(stringResource(R.string.logs_crash_confirm_title, stringResource(test.label))) },
            text = { Text(stringResource(R.string.logs_crash_confirm_body, stringResource(test.explanation))) },
            confirmButton = {
                TextButton(onClick = {
                    pendingCrash = null
                    vm.crash(test)
                }) { Text(stringResource(R.string.logs_crash_confirm)) }
            },
            dismissButton = { TextButton(onClick = { pendingCrash = null }) { Text(stringResource(R.string.action_cancel)) } },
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
            Text(selected?.name ?: stringResource(R.string.logs_no_file), maxLines = 1, overflow = TextOverflow.Ellipsis)
            Icon(Icons.Filled.ArrowDropDown, contentDescription = null)
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            files.forEach { info ->
                DropdownMenuItem(
                    text = {
                        val entry = stringResource(R.string.logs_file_entry, info.file.name, info.sizeBytes / 1024)
                        Text(if (info.isCurrent) stringResource(R.string.logs_file_entry_current, entry) else entry)
                    },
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
    val levelFilterDescription = stringResource(R.string.logs_filter_level_description, filter.minLevel.name)
    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Box {
            TextButton(
                onClick = { levelMenu = true },
                modifier = Modifier.semantics { contentDescription = levelFilterDescription },
            ) { Text("≥ ${filter.minLevel.letter}") }
            DropdownMenu(expanded = levelMenu, onDismissRequest = { levelMenu = false }) {
                LogLevel.entries.forEach { level ->
                    DropdownMenuItem(text = { Text(stringResource(R.string.logs_filter_level_from, level.name)) }, onClick = {
                        onFilter(filter.copy(minLevel = level))
                        levelMenu = false
                    })
                }
            }
        }
        OutlinedTextField(
            value = filter.module,
            onValueChange = { onFilter(filter.copy(module = it)) },
            placeholder = { Text(stringResource(R.string.logs_filter_module)) },
            singleLine = true,
            textStyle = MaterialTheme.typography.bodySmall,
            modifier = Modifier.weight(1f).padding(end = 4.dp),
        )
        OutlinedTextField(
            value = filter.query,
            onValueChange = { onFilter(filter.copy(query = it)) },
            placeholder = { Text(stringResource(R.string.logs_filter_search)) },
            singleLine = true,
            textStyle = MaterialTheme.typography.bodySmall,
            modifier = Modifier.weight(1.4f),
        )
        IconToggleButton(checked = follow, onCheckedChange = onFollow) {
            Icon(
                Icons.Filled.VerticalAlignBottom,
                contentDescription = stringResource(R.string.logs_follow),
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
        Box(modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Text(stringResource(R.string.logs_no_matching_lines)) }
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

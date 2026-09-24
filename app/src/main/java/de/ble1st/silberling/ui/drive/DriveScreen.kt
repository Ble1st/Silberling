package de.ble1st.silberling.ui.drive

import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.res.stringResource
import de.ble1st.silberling.R
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Album
import androidx.compose.material.icons.filled.LocalFireDepartment
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Eject
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.automirrored.filled.Login
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PowerOff
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Troubleshoot
import androidx.compose.material.icons.filled.Usb
import androidx.compose.material.icons.filled.UsbOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.player.PlaybackSource
import de.ble1st.silberling.usb.BlankInfo
import de.ble1st.silberling.usb.ActionReport
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.DriveState
import de.ble1st.silberling.usb.DriveStatus
import de.ble1st.silberling.usb.IsoManager
import de.ble1st.silberling.usb.Medium
import de.ble1st.silberling.usb.Tray

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DriveScreen() {
    // Lifecycle-aware: the subscription drives DriveManager's status polling.
    val state by DriveManager.state.collectAsStateWithLifecycle()
    val powerHint by DriveManager.powerHint.collectAsStateWithLifecycle()
    var menuOpen by remember { mutableStateOf(false) }
    var confirmReset by remember { mutableStateOf(false) }
    val iso by IsoManager.state.collectAsStateWithLifecycle()
    val pickIso = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        SLog.i("ui/drive", "ISO-Auswahl: ${uri ?: "abgebrochen"}")
        uri?.let(IsoManager::open)
    }

    Scaffold(
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.nav_drive)) },
                actions = {
                    IconButton(onClick = { DriveManager.scan("Aktualisieren-Knopf") }) {
                        Icon(Icons.Filled.Refresh, contentDescription = stringResource(R.string.drive_search_again))
                    }
                    Box {
                        IconButton(onClick = { menuOpen = true }) { Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.action_more)) }
                        DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                            DropdownMenuItem(text = { Text(stringResource(R.string.drive_reconnect)) }, onClick = {
                                menuOpen = false
                                DriveManager.reconnect()
                            })
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.drive_usb_reset)) },
                                enabled = state is DriveState.Connected,
                                onClick = {
                                    menuOpen = false
                                    confirmReset = true
                                },
                            )
                            DropdownMenuItem(text = { Text(stringResource(R.string.drive_open_iso)) }, onClick = {
                                menuOpen = false
                                SLog.i("ui/drive", "Menü: ISO-Datei öffnen")
                                // ISO MIME types vary by provider (application/x-iso9660-image, octet-stream, …).
                                pickIso.launch(arrayOf("*/*"))
                            })
                        }
                    }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            powerHint?.let { PowerHintCard(it) }
            when (val s = state) {
                DriveState.NoDevice -> Message(
                    Icons.Filled.UsbOff,
                    stringResource(R.string.drive_none_title),
                    stringResource(R.string.drive_none_body),
                ) { OutlinedButton(onClick = { DriveManager.scan("Suchen-Knopf") }) { Text(stringResource(R.string.drive_search_again)) } }
                is DriveState.NeedsPermission -> Message(Icons.Filled.Usb, s.label, stringResource(R.string.drive_needs_permission)) {
                    Button(onClick = { DriveManager.requestPermission(s.device) }) { Text(stringResource(R.string.drive_grant_access)) }
                }
                is DriveState.PermissionDenied -> Message(Icons.Filled.Usb, s.label, stringResource(R.string.drive_permission_denied)) {
                    Button(onClick = { DriveManager.requestPermission(s.device) }) { Text(stringResource(R.string.drive_ask_again)) }
                }
                is DriveState.Unsupported -> Message(Icons.Filled.ErrorOutline, s.label, s.reason)
                is DriveState.Connecting -> Message(Icons.Filled.Usb, s.label, s.step) { CircularProgressIndicator() }
                is DriveState.Failed -> Message(Icons.Filled.ErrorOutline, s.label, s.message) {
                    Button(onClick = { DriveManager.reconnect() }) { Text(stringResource(R.string.drive_reconnect)) }
                }
                is DriveState.Connected -> Connected(s)
            }
            iso?.let { IsoSection(it) }
        }
    }

    if (confirmReset) {
        AlertDialog(
            onDismissRequest = { confirmReset = false },
            title = { Text(stringResource(R.string.drive_usb_reset_title)) },
            text = { Text(stringResource(R.string.drive_usb_reset_body)) },
            confirmButton = {
                TextButton(onClick = {
                    confirmReset = false
                    DriveManager.usbReset()
                }) { Text(stringResource(R.string.drive_usb_reset_confirm)) }
            },
            dismissButton = { TextButton(onClick = { confirmReset = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

/**
 * Phase 6.2: why the drive vanished. Shown above everything else because without it the user
 * only sees "no drive" and has no way to tell a brownout from a loose plug.
 */
@Composable
private fun PowerHintCard(hint: String) {
    Card(colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Filled.PowerOff, contentDescription = null, tint = MaterialTheme.colorScheme.onErrorContainer)
                Text(stringResource(R.string.drive_power_title), style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.onErrorContainer)
            }
            Text(hint, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onErrorContainer)
            TextButton(onClick = { DriveManager.dismissPowerHint() }, modifier = Modifier.align(Alignment.End)) { Text(stringResource(R.string.drive_power_ack)) }
        }
    }
}

@Composable
private fun Message(icon: ImageVector, title: String, text: String, action: (@Composable () -> Unit)? = null) {
    Column(
        Modifier
            .fillMaxWidth()
            .padding(top = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, contentDescription = null, modifier = Modifier.size(56.dp), tint = MaterialTheme.colorScheme.primary)
        Text(title, style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
        Text(text, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center)
        action?.invoke()
    }
}

@Composable
private fun Connected(s: DriveState.Connected) {
    StatusCard(s.info.title, s.status, s.statusError)

    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), modifier = Modifier.fillMaxWidth()) {
        Button(
            onClick = {
                SLog.i("ui/drive", "Knopf: Auswerfen")
                DriveManager.eject()
            },
            enabled = s.busy == null,
            modifier = Modifier.weight(1f),
        ) {
            Icon(Icons.Filled.Eject, contentDescription = null)
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.drive_eject))
        }
        OutlinedButton(
            onClick = {
                SLog.i("ui/drive", "Knopf: Einziehen")
                DriveManager.load()
            },
            enabled = s.busy == null,
            modifier = Modifier.weight(1f),
        ) {
            Icon(Icons.AutoMirrored.Filled.Login, contentDescription = null)
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.drive_load))
        }
    }
    if (s.info.canLoad != true) {
        Text(
            stringResource(R.string.drive_load_unknown),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }

    s.busy?.let { busy ->
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(R.string.busy_running, busy), style = MaterialTheme.typography.bodyMedium)
            LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
    s.lastResult?.let { ResultCard(it) }

    DiscSection(
        listing = s.listing,
        listingError = s.listingError,
        readTest = s.readTest,
        busy = s.busy != null,
        onRelist = DriveManager::listDisc,
        onReadTest = DriveManager::readTest,
        analysis = s.analysis,
        analysisError = s.analysisError,
        source = PlaybackSource.DRIVE,
        onAnalyze = DriveManager::analyze,
    )

    InfoCard(s.info.rows)

    OutlinedButton(
        onClick = {
            SLog.i("ui/drive", "Knopf: Rohling prüfen")
            DriveManager.inspectMedium()
        },
        enabled = s.busy == null,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Icon(Icons.Filled.LocalFireDepartment, contentDescription = null)
        Spacer(Modifier.width(8.dp))
        Text(stringResource(R.string.burnscreen_inspect))
    }

    s.blank?.let { BlankCard(it) }
    s.blankError?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
    s.blank?.let { b -> if (b.burnable && b.canSimulate && s.burn == null) TestBurnButton(b, s.busy == null) }
    s.burn?.let { BurnCard(it, running = s.busy == DriveManager.BURN_BUSY) }

    OutlinedButton(
        onClick = {
            SLog.i("ui/drive", "Knopf: Diagnose-Dump")
            DriveManager.diagnose()
        },
        enabled = s.busy == null,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Icon(Icons.Filled.Troubleshoot, contentDescription = null)
        Spacer(Modifier.width(8.dp))
        Text(stringResource(R.string.drive_diagnose))
    }

    s.diagnose?.let { text ->
        AlertDialog(
            onDismissRequest = DriveManager::dismissDiagnose,
            title = { Text(stringResource(R.string.drive_diagnose)) },
            text = {
                Column {
                    Text(stringResource(R.string.drive_diagnose_hint), style = MaterialTheme.typography.bodySmall)
                    Spacer(Modifier.height(8.dp))
                    SelectionContainer {
                        Text(
                            text,
                            fontFamily = FontFamily.Monospace,
                            fontSize = 9.sp,
                            lineHeight = 11.sp,
                            modifier = Modifier
                                .heightIn(max = 480.dp)
                                .verticalScroll(rememberScrollState()),
                        )
                    }
                }
            },
            confirmButton = { TextButton(onClick = DriveManager::dismissDiagnose) { Text(stringResource(R.string.action_close)) } },
        )
    }
}

@Composable
private fun StatusCard(title: String, status: DriveStatus?, error: String?) {
    Card(Modifier.fillMaxWidth()) {
        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(
                if (status?.tray == Tray.OPEN) Icons.Filled.Eject else Icons.Filled.Album,
                contentDescription = null,
                modifier = Modifier.size(48.dp),
                tint = if (status?.medium == Medium.PRESENT) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outline,
            )
            Spacer(Modifier.width(16.dp))
            // liveRegion: TalkBack sagt Schublade/Disc-Wechsel von selbst an, ohne dass man hinnavigiert.
            Column(Modifier.semantics { liveRegion = LiveRegionMode.Polite }, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                if (status == null) {
                    Text(stringResource(R.string.drive_status_querying), style = MaterialTheme.typography.bodyMedium)
                } else {
                    Text(
                        when (status.tray) {
                            Tray.OPEN -> stringResource(R.string.drive_tray_open)
                            Tray.CLOSED -> stringResource(R.string.drive_tray_closed)
                            Tray.UNKNOWN -> stringResource(R.string.drive_tray_unknown)
                        },
                        style = MaterialTheme.typography.bodyLarge,
                    )
                    Text(
                        when (status.medium) {
                            Medium.PRESENT -> stringResource(R.string.drive_disc_present) + (status.profileName?.let { ": $it" } ?: "")
                            Medium.ABSENT -> stringResource(R.string.drive_disc_absent)
                            Medium.UNKNOWN -> stringResource(R.string.drive_disc_unknown)
                        } + if (status.ready) stringResource(R.string.drive_ready_suffix) else "",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    if (!status.ready) Text(status.readiness, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    status.event?.let { Text(stringResource(R.string.drive_event, it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.tertiary) }
                }
                error?.let { Text(stringResource(R.string.drive_query_failed, it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            }
        }
    }
}

@Composable
private fun ResultCard(report: ActionReport) {
    val color = if (report.ok) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(if (report.ok) Icons.Filled.CheckCircle else Icons.Filled.ErrorOutline, contentDescription = null, tint = color)
                Spacer(Modifier.width(8.dp))
                Text(report.message, color = color, style = MaterialTheme.typography.bodyMedium)
            }
            if (!report.ok) {
                report.steps.forEach { Text("• $it", style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace) }
            }
        }
    }
}

/**
 * Phase 7.2: what the blank in the tray is. Nothing here has been written to – the whole
 * inspection is read-only, which is why this card can appear for a pressed DVD too.
 */
@Composable
internal fun BlankCard(b: BlankInfo) {
    val color = if (b.burnable) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(if (b.burnable) Icons.Filled.CheckCircle else Icons.Filled.ErrorOutline, contentDescription = null, tint = color)
                Spacer(Modifier.width(8.dp))
                Text(b.verdict, color = color, style = MaterialTheme.typography.bodyMedium)
            }
            val rows = buildList {
                add(stringResource(R.string.burn_row_medium) to b.profileName)
                b.discStatus?.let { add(stringResource(R.string.blank_row_state) to if (b.erasable) stringResource(R.string.blank_erasable, it) else it) }
                b.capacityMib?.let { add(stringResource(R.string.blank_row_capacity) to stringResource(R.string.blank_capacity_value, it, b.capacityBlocks.toString())) }
                b.nextWritable?.let { add(stringResource(R.string.blank_row_next_writable) to stringResource(R.string.blank_sector, it.toString())) }
                if (b.speeds.isNotEmpty()) {
                    add(stringResource(R.string.blank_row_speeds) to b.speeds.joinToString(", ") { it.label(b.oneXKbps) } + stringResource(R.string.blank_one_x, "%.1f".format(b.oneXKbps).removeSuffix(",0").removeSuffix(".0")))
                }
                add(stringResource(R.string.blank_row_underrun) to stringResource(if (b.underrunProof) R.string.yes else R.string.no))
                add(stringResource(R.string.blank_row_can_simulate) to stringResource(if (b.canSimulate) R.string.yes else R.string.no))
            }
            rows.forEach { (k, v) ->
                Row {
                    Text(stringResource(R.string.label_colon, k), style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
                    Text(v, style = MaterialTheme.typography.bodySmall)
                }
            }
            b.hints.forEach { Text("• $it", style = MaterialTheme.typography.bodySmall) }
            Text(stringResource(R.string.blank_read_only, b.ms), style = MaterialTheme.typography.labelSmall)
        }
    }
}

@Composable
private fun InfoCard(rows: List<Pair<String, String>>) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp)) {
            Text(stringResource(R.string.nav_drive), style = MaterialTheme.typography.titleSmall)
            Spacer(Modifier.height(6.dp))
            rows.forEachIndexed { i, (label, value) ->
                if (i > 0) HorizontalDivider(Modifier.padding(vertical = 4.dp))
                Row {
                    Text(label, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(0.38f))
                    Text(value, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(0.62f))
                }
            }
        }
    }
}

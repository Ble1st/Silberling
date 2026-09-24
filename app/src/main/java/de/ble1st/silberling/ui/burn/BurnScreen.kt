package de.ble1st.silberling.ui.burn

import androidx.compose.foundation.selection.toggleable
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.res.stringResource
import de.ble1st.silberling.R
import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.LocalFireDepartment
import androidx.compose.material.icons.filled.Science
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.FilterChip
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import kotlinx.coroutines.delay
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import de.ble1st.silberling.burn.BurnImage
import de.ble1st.silberling.burn.FolderSource
import de.ble1st.silberling.burn.PickedFolder
import de.ble1st.silberling.burn.PickedImage
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.ui.drive.BlankCard
import de.ble1st.silberling.ui.drive.BurnCard
import de.ble1st.silberling.ui.drive.SpeedChooser
import de.ble1st.silberling.ui.drive.durationEstimate
import de.ble1st.silberling.usb.BlankInfo
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.DriveState
import de.ble1st.silberling.usb.ImageProbe

private const val TAG = "ui/burn"

/**
 * Step 7.5: burning an image file. Pick the file, check the blank, choose speed and simulation,
 * burn. Only files the user brings in – there is deliberately no way to pick the disc in the
 * drive as a source (`KONZEPT-BRENNEN.md` §1).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BurnScreen() {
    val drive by DriveManager.state.collectAsStateWithLifecycle()
    val picked by BurnImage.state.collectAsStateWithLifecycle()
    val folder by FolderSource.state.collectAsStateWithLifecycle()
    var folderMode by rememberSaveable { mutableStateOf(false) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        SLog.i(TAG, "Image-Auswahl: ${uri ?: "abgebrochen"}")
        uri?.let(BurnImage::pick)
    }
    val pickFolder = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        SLog.i(TAG, "Ordner-Auswahl: ${uri ?: "abgebrochen"}")
        uri?.let(FolderSource::pick)
    }

    Scaffold(
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        topBar = { TopAppBar(title = { Text(stringResource(R.string.nav_burn)) }) },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                stringResource(R.string.burnscreen_intro),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            val c = drive as? DriveState.Connected
            val burning = c?.busy == DriveManager.BURN_BUSY
            androidx.compose.foundation.layout.Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(selected = !folderMode, onClick = {
                    SLog.i(TAG, "Quelle: Image-Datei")
                    folderMode = false
                }, enabled = !burning, label = { Text(stringResource(R.string.burnscreen_source_image)) })
                FilterChip(selected = folderMode, onClick = {
                    SLog.i(TAG, "Quelle: Ordner")
                    folderMode = true
                }, enabled = !burning, label = { Text(stringResource(R.string.burnscreen_source_folder)) })
            }
            if (folderMode) {
                FolderCard(folder, enabled = !burning) {
                    SLog.i(TAG, "Knopf: Ordner wählen")
                    pickFolder.launch(null)
                }
            } else {
                ImageCard(picked, enabled = !burning) {
                    SLog.i(TAG, "Knopf: Image-Datei wählen")
                    // ISO MIME types vary by provider (application/x-iso9660-image, octet-stream, …).
                    pick.launch(arrayOf("*/*"))
                }
            }
            if (c == null) {
                Text(stringResource(R.string.burnscreen_no_drive), style = MaterialTheme.typography.bodyMedium)
                return@Column
            }
            OutlinedButton(
                onClick = {
                    SLog.i(TAG, "Knopf: Rohling prüfen")
                    DriveManager.inspectMedium()
                },
                enabled = c.busy == null,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(Icons.Filled.LocalFireDepartment, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text(if (c.blank == null) stringResource(R.string.burnscreen_inspect) else stringResource(R.string.burnscreen_inspect_again))
            }
            if (c.busy != null && !burning) Text(stringResource(R.string.busy_ellipsis, c.busy), style = MaterialTheme.typography.bodySmall)
            c.blank?.let { BlankCard(it) }
            c.blankError?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
            val blank = c.blank
            if (blank != null && c.burn == null) {
                if (folderMode) {
                    val f = folder
                    val plan = f?.plan
                    if (f != null && plan != null && !f.scanning) {
                        BurnOptions(plan.asProbe(), blank, enabled = c.busy == null) { mib, speed, simulate, verify ->
                            DriveManager.startFolderBurn(plan.volumeId, mib, speed, simulate, verify)
                        }
                    }
                } else {
                    val p = picked
                    val probe = p?.probe
                    if (p != null && probe != null) {
                        BurnOptions(probe, blank, enabled = c.busy == null) { mib, speed, simulate, verify ->
                            DriveManager.startImageBurn(p.uri, p.label, mib, speed, simulate, verify)
                        }
                    }
                }
            }
            c.burn?.let { BurnCard(it, running = burning) }
        }
    }
}

@Composable
private fun FolderCard(folder: PickedFolder?, enabled: Boolean, onPick: () -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(stringResource(R.string.burnscreen_folder_title), style = MaterialTheme.typography.titleSmall)
            when {
                folder == null -> Text(
                    stringResource(R.string.burnscreen_folder_none),
                    style = MaterialTheme.typography.bodySmall,
                )
                else -> {
                    Row(stringResource(R.string.burnscreen_source_folder), folder.name)
                    if (folder.scanning) {
                        Text(stringResource(R.string.burnscreen_scanning) + if (folder.found > 0) stringResource(R.string.burnscreen_scanning_found, folder.found) else "", style = MaterialTheme.typography.bodySmall)
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    }
                    folder.error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
                    VolumeField(folder.volumeId, enabled && !folder.scanning)
                    folder.plan?.let { p ->
                        Row(stringResource(R.string.burnscreen_row_content), stringResource(R.string.burnscreen_content_value, p.files, p.dirs - 1))
                        Row(stringResource(R.string.burn_size), stringResource(R.string.burnscreen_folder_size_value, "%.1f".format(p.dataBytes / 1048576.0), "%.1f".format(p.mib), p.sectors))
                        p.videoTsFiles?.let { n -> Row(stringResource(R.string.burnscreen_row_dvd_video), stringResource(R.string.burnscreen_dvd_video_value, n, p.titleSets?.toString() ?: "?")) }
                        Row(
                            stringResource(R.string.burnscreen_row_filesystem),
                            "UDF 1.02 + ISO 9660/Joliet" + if (p.isoRenamed > 0) stringResource(R.string.burnscreen_iso_renamed, p.isoRenamed) else "",
                        )
                        p.warnings.forEach { Warning(it) }
                    }
                }
            }
            OutlinedButton(onClick = onPick, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
                Icon(Icons.Filled.Folder, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text(if (folder == null) stringResource(R.string.burnscreen_pick_folder) else stringResource(R.string.burnscreen_pick_other_folder))
            }
        }
    }
}

/** The disc name; applied after a short pause in typing (the layout is planned again). */
@Composable
private fun VolumeField(current: String, enabled: Boolean) {
    var text by remember(current) { mutableStateOf(current) }
    LaunchedEffect(text) {
        if (text == current) return@LaunchedEffect
        delay(700)
        FolderSource.setVolume(text)
    }
    OutlinedTextField(
        value = text,
        onValueChange = { text = it.take(30) },
        enabled = enabled,
        singleLine = true,
        label = { Text(stringResource(R.string.burnscreen_volume_name)) },
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun ImageCard(picked: PickedImage?, enabled: Boolean, onPick: () -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(stringResource(R.string.burnscreen_source_image), style = MaterialTheme.typography.titleSmall)
            when {
                picked == null -> Text(stringResource(R.string.burnscreen_image_none), style = MaterialTheme.typography.bodySmall)
                picked.probing -> {
                    Text(stringResource(R.string.burnscreen_image_probing, picked.label), style = MaterialTheme.typography.bodySmall)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
                picked.error != null -> Text(stringResource(R.string.burnscreen_image_error, picked.label, picked.error), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                picked.probe != null -> ProbeRows(picked.probe)
            }
            OutlinedButton(onClick = onPick, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
                Icon(Icons.Filled.FolderOpen, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text(if (picked == null) stringResource(R.string.burnscreen_pick_image) else stringResource(R.string.burnscreen_pick_other_image))
            }
        }
    }
}

@Composable
private fun ProbeRows(p: ImageProbe) {
    Row(stringResource(R.string.listing_col_file), p.label)
    Row(stringResource(R.string.burn_size), stringResource(R.string.burnscreen_image_size_value, "%.1f".format(p.mib), p.sectors))
    Row(stringResource(R.string.burnscreen_row_filesystem), p.filesystem)
    p.volumeId?.let { Row(stringResource(R.string.burnscreen_row_volume), it) }
    if (!p.recognised) {
        Warning(stringResource(R.string.burnscreen_not_recognised))
    }
}

@Composable
private fun Row(k: String, v: String) {
    androidx.compose.foundation.layout.Row {
        Text(stringResource(R.string.label_colon, k), style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
        Text(v, style = MaterialTheme.typography.bodySmall)
    }
}

@Composable
private fun Warning(text: String) {
    androidx.compose.foundation.layout.Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Filled.Warning, contentDescription = stringResource(R.string.cd_warning), tint = MaterialTheme.colorScheme.error)
        Spacer(Modifier.width(8.dp))
        Text(text, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
    }
}

/** Speed, simulation, fit, and the button – with a confirmation before a real burn. */
@Composable
private fun BurnOptions(probe: ImageProbe, b: BlankInfo, enabled: Boolean, onStart: (mib: Int, speed: Long?, simulate: Boolean, verify: Boolean) -> Unit) {
    val context = LocalContext.current
    val notifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        SLog.i(TAG, "Benachrichtigungs-Berechtigung: ${if (granted) "erteilt" else "verweigert"}")
    }
    var speed by remember(b) { mutableStateOf(b.speeds.map { it.kbps }.minOrNull()) }
    // The first burn of a file should be a simulation – default on wherever the medium can do it.
    var simulate by remember(b, probe) { mutableStateOf(b.canSimulate) }
    var confirm by remember { mutableStateOf(false) }
    var verify by remember { mutableStateOf(true) }
    val mib = probe.mib.toLong().coerceAtLeast(1)
    val free = b.freeOrCapacityBlocks
    val fits = free == null || probe.sectors <= free
    val mustSimulate = !probe.recognised
    val start = {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            SLog.i(TAG, "Frage Benachrichtigungs-Berechtigung an (Fortschritt im Hintergrund)")
            notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        onStart(mib.toInt(), speed, simulate, verify)
    }

    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(stringResource(R.string.nav_burn), style = MaterialTheme.typography.titleSmall)
            when {
                !b.burnable -> {
                    Warning(stringResource(R.string.burnscreen_not_burnable, b.verdict))
                    return@Column
                }
                !fits -> {
                    Warning(stringResource(R.string.burnscreen_does_not_fit, mib, free!! * 2048 / 1048576))
                    return@Column
                }
                mustSimulate && !b.canSimulate -> {
                    Warning(stringResource(R.string.burnscreen_nothing_to_do, b.profileName))
                    return@Column
                }
            }
            free?.let { Text(stringResource(R.string.burnscreen_usage, mib, it * 2048 / 1048576), style = MaterialTheme.typography.bodySmall) }
            SpeedChooser(b, speed) { speed = it }
            speed?.let { Text(durationEstimate(b, it, mib), style = MaterialTheme.typography.bodySmall) }
            androidx.compose.foundation.layout.Row(
                // Ganze Zeile schaltbar (größere Trefferfläche, TalkBack liest Titel + Zustand zusammen).
                Modifier.toggleable(
                    value = simulate,
                    enabled = b.canSimulate && !mustSimulate,
                    role = Role.Switch,
                    onValueChange = {
                        SLog.i(TAG, "Schalter Simulation: $it")
                        simulate = it
                    },
                ),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(stringResource(R.string.burnscreen_simulation), style = MaterialTheme.typography.bodyMedium)
                    Text(
                        when {
                            !b.canSimulate -> stringResource(R.string.burnscreen_cannot_simulate, b.profileName)
                            mustSimulate -> stringResource(R.string.burnscreen_simulate_only)
                            simulate -> stringResource(R.string.burnscreen_simulate_on)
                            else -> stringResource(R.string.burnscreen_simulate_off)
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = simulate, onCheckedChange = null, enabled = b.canSimulate && !mustSimulate)
            }
            if (!simulate) {
                androidx.compose.foundation.layout.Row(
                    Modifier.toggleable(
                        value = verify,
                        role = Role.Switch,
                        onValueChange = {
                            SLog.i(TAG, "Schalter Prüfen: $it")
                            verify = it
                        },
                    ),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(stringResource(R.string.burnscreen_verify), style = MaterialTheme.typography.bodyMedium)
                        Text(
                            if (verify) stringResource(R.string.burnscreen_verify_on)
                            else stringResource(R.string.burnscreen_verify_off),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(checked = verify, onCheckedChange = null)
                }
            }
            if (!simulate && b.erasable && b.discStatus != null && b.discStatus != "leer") {
                Warning(stringResource(R.string.burnscreen_not_empty, b.discStatus))
            }
            Text(
                stringResource(R.string.burnscreen_power_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (simulate) {
                OutlinedButton(onClick = {
                    SLog.i(TAG, "Knopf: Simulation starten")
                    start()
                }, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
                    Icon(Icons.Filled.Science, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.burnscreen_start_simulation))
                }
            } else {
                Button(
                    onClick = {
                        SLog.i(TAG, "Knopf: Brennen … (Bestätigung folgt)")
                        confirm = true
                    },
                    enabled = enabled,
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(Icons.Filled.LocalFireDepartment, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text(stringResource(R.string.burnscreen_burn_button))
                }
            }
        }
    }

    if (confirm) {
        AlertDialog(
            onDismissRequest = {
                SLog.i(TAG, "Brand-Bestätigung verworfen")
                confirm = false
            },
            title = { Text(stringResource(R.string.burnscreen_confirm_title)) },
            text = {
                Text(
                    stringResource(
                        R.string.burnscreen_confirm_body,
                        probe.label,
                        mib,
                        b.profileName,
                        speed?.let { "%.1fx".format(it / b.oneXKbps) } ?: stringResource(R.string.burnscreen_speed_drive_choice_long),
                    ) + " " + stringResource(if (b.erasable) R.string.burnscreen_confirm_erasable else R.string.burnscreen_confirm_write_once) +
                        " " + stringResource(R.string.burnscreen_confirm_abort),
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    SLog.w(TAG, "Echter Brand bestätigt: „${probe.label}“, ${b.profileName}, Tempo ${speed ?: "Laufwerkswahl"}")
                    confirm = false
                    start()
                }) { Text(stringResource(R.string.nav_burn)) }
            },
            dismissButton = {
                TextButton(onClick = {
                    SLog.i(TAG, "Brand-Bestätigung: Abbrechen")
                    confirm = false
                }) { Text(stringResource(R.string.action_cancel)) }
            },
        )
    }
}

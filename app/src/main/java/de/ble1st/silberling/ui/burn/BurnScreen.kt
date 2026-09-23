package de.ble1st.silberling.ui.burn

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
        topBar = { TopAppBar(title = { Text("Brennen") }) },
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
                "Gebrannt wird, was du mitbringst – eine Image-Datei (ISO) oder ein Ordner. Keine Kopie einer Disc.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            val c = drive as? DriveState.Connected
            val burning = c?.busy == DriveManager.BURN_BUSY
            androidx.compose.foundation.layout.Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(selected = !folderMode, onClick = {
                    SLog.i(TAG, "Quelle: Image-Datei")
                    folderMode = false
                }, enabled = !burning, label = { Text("Image-Datei") })
                FilterChip(selected = folderMode, onClick = {
                    SLog.i(TAG, "Quelle: Ordner")
                    folderMode = true
                }, enabled = !burning, label = { Text("Ordner") })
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
                Text("Kein Laufwerk verbunden – Laufwerk über den Hub mit Netzteil anschließen.", style = MaterialTheme.typography.bodyMedium)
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
                Text(if (c.blank == null) "Rohling prüfen" else "Rohling erneut prüfen")
            }
            if (c.busy != null && !burning) Text("${c.busy} …", style = MaterialTheme.typography.bodySmall)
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
            Text("Ordner (wird als UDF-Disc mit ISO-9660-Brücke gebrannt)", style = MaterialTheme.typography.titleSmall)
            when {
                folder == null -> Text(
                    "Noch keiner gewählt. Ein Ordner mit VIDEO_TS darin (oder VIDEO_TS selbst) wird als DVD-Video gebrannt.",
                    style = MaterialTheme.typography.bodySmall,
                )
                else -> {
                    Row("Ordner", folder.name)
                    if (folder.scanning) {
                        Text("Wird durchsucht … ${if (folder.found > 0) "${folder.found} Einträge" else ""}", style = MaterialTheme.typography.bodySmall)
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    }
                    folder.error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
                    VolumeField(folder.volumeId, enabled && !folder.scanning)
                    folder.plan?.let { p ->
                        Row("Inhalt", "${p.files} Dateien, ${p.dirs - 1} Unterordner")
                        Row("Größe", "%.1f MiB Daten, Disc %.1f MiB (%d Sektoren)".format(p.dataBytes / 1048576.0, p.mib, p.sectors))
                        p.videoTsFiles?.let { n -> Row("DVD-Video", "VIDEO_TS mit $n Dateien, ${p.titleSets} Titelsätze – in Player-Reihenfolge") }
                        Row(
                            "Dateisystem",
                            "UDF 1.02 + ISO 9660/Joliet" + if (p.isoRenamed > 0) " (für reines ISO 9660 ${p.isoRenamed} Namen gekürzt)" else "",
                        )
                        p.warnings.forEach { Warning(it) }
                    }
                }
            }
            OutlinedButton(onClick = onPick, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
                Icon(Icons.Filled.Folder, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text(if (folder == null) "Ordner wählen …" else "Anderen Ordner wählen …")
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
        label = { Text("Name der Disc") },
        modifier = Modifier.fillMaxWidth(),
    )
}

@Composable
private fun ImageCard(picked: PickedImage?, enabled: Boolean, onPick: () -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("Image-Datei", style = MaterialTheme.typography.titleSmall)
            when {
                picked == null -> Text("Noch keine gewählt.", style = MaterialTheme.typography.bodySmall)
                picked.probing -> {
                    Text("„${picked.label}“ wird geprüft …", style = MaterialTheme.typography.bodySmall)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
                picked.error != null -> Text("„${picked.label}“: ${picked.error}", color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                picked.probe != null -> ProbeRows(picked.probe)
            }
            OutlinedButton(onClick = onPick, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
                Icon(Icons.Filled.FolderOpen, contentDescription = null)
                Spacer(Modifier.width(8.dp))
                Text(if (picked == null) "Image-Datei wählen …" else "Andere Datei wählen …")
            }
        }
    }
}

@Composable
private fun ProbeRows(p: ImageProbe) {
    Row("Datei", p.label)
    Row("Größe", "%.1f MiB (%d Sektoren)".format(p.mib, p.sectors))
    Row("Dateisystem", p.filesystem)
    p.volumeId?.let { Row("Volume", it) }
    if (!p.recognised) {
        Warning("Kein Disc-Image erkannt – echtes Brennen ist gesperrt, nur eine Simulation ist möglich.")
    }
}

@Composable
private fun Row(k: String, v: String) {
    androidx.compose.foundation.layout.Row {
        Text("$k: ", style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
        Text(v, style = MaterialTheme.typography.bodySmall)
    }
}

@Composable
private fun Warning(text: String) {
    androidx.compose.foundation.layout.Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Filled.Warning, contentDescription = null, tint = MaterialTheme.colorScheme.error)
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
            Text("Brennen", style = MaterialTheme.typography.titleSmall)
            when {
                !b.burnable -> {
                    Warning("Auf dieses Medium kann nicht gebrannt werden: ${b.verdict}")
                    return@Column
                }
                !fits -> {
                    Warning("Passt nicht: $mib MiB nötig, frei sind ${free!! * 2048 / 1048576} MiB.")
                    return@Column
                }
                mustSimulate && !b.canSimulate -> {
                    Warning("Die Datei ist kein erkanntes Disc-Image, und ${b.profileName} kann nicht simulieren – hier gibt es nichts zu tun.")
                    return@Column
                }
            }
            free?.let { Text("Belegt $mib von ${it * 2048 / 1048576} MiB freiem Platz.", style = MaterialTheme.typography.bodySmall) }
            SpeedChooser(b, speed) { speed = it }
            speed?.let { Text(durationEstimate(b, it, mib), style = MaterialTheme.typography.bodySmall) }
            androidx.compose.foundation.layout.Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Simulation (Laser aus)", style = MaterialTheme.typography.bodyMedium)
                    Text(
                        when {
                            !b.canSimulate -> "${b.profileName} kann nicht simulieren."
                            mustSimulate -> "Nur Simulation – die Datei ist kein erkanntes Disc-Image."
                            simulate -> "Alles läuft wie echt, der Rohling bleibt leer."
                            else -> "Aus: es wird wirklich gebrannt."
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = simulate,
                    onCheckedChange = {
                        SLog.i(TAG, "Schalter Simulation: $it")
                        simulate = it
                    },
                    enabled = b.canSimulate && !mustSimulate,
                )
            }
            if (!simulate) {
                androidx.compose.foundation.layout.Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text("Danach prüfen", style = MaterialTheme.typography.bodyMedium)
                        Text(
                            if (verify) "Die Disc wird zurückgelesen und mit der Datei verglichen (dauert etwa so lange wie das Brennen)."
                            else "Aus: ob die Disc lesbar ist, zeigt sich erst beim Benutzen.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(checked = verify, onCheckedChange = {
                        SLog.i(TAG, "Schalter Prüfen: $it")
                        verify = it
                    })
                }
            }
            if (!simulate && b.erasable && b.discStatus != null && b.discStatus != "leer") {
                Warning("Der Rohling ist nicht leer (${b.discStatus}) – sein Inhalt wird überschrieben.")
            }
            Text(
                "Das Laufwerk sollte am Netzteil des Hubs hängen. Während des Brennens bleibt der Bildschirm an; im Hintergrund läuft es mit Benachrichtigung weiter.",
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
                    Text("Simulation starten")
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
                    Text("Brennen …")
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
            title = { Text("Wirklich brennen?") },
            text = {
                Text(
                    "„${probe.label}“ ($mib MiB) wird auf die ${b.profileName} gebrannt, " +
                        "Tempo ${speed?.let { "%.1fx".format(it / b.oneXKbps) } ?: "nach Wahl des Laufwerks"}. " +
                        (if (b.erasable) "Der bisherige Inhalt geht verloren. " else "Der Rohling ist danach abgeschlossen und nicht mehr beschreibbar. ") +
                        "Ein Abbruch oder Stromausfall mittendrin macht ihn unbrauchbar.",
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    SLog.w(TAG, "Echter Brand bestätigt: „${probe.label}“, ${b.profileName}, Tempo ${speed ?: "Laufwerkswahl"}")
                    confirm = false
                    start()
                }) { Text("Brennen") }
            },
            dismissButton = {
                TextButton(onClick = {
                    SLog.i(TAG, "Brand-Bestätigung: Abbrechen")
                    confirm = false
                }) { Text("Abbrechen") }
            },
        )
    }
}

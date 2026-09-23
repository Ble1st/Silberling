package de.ble1st.silberling.ui.drive

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Science
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.usb.BlankInfo
import de.ble1st.silberling.usb.BurnRun
import de.ble1st.silberling.usb.DriveManager

private const val TAG = "ui/burn"

/** Sizes offered for the test pattern, in MiB; larger ones are dropped when the blank is smaller. */
private val TEST_SIZES_MIB = listOf(50, 200, 650)

/**
 * Phase 7.4: the button for a simulated burn and its dialog. Only shown for a blank that can be
 * burned and simulated; the laser stays off and the blank stays blank.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TestBurnButton(b: BlankInfo, enabled: Boolean) {
    var open by remember { mutableStateOf(false) }
    OutlinedButton(
        onClick = {
            SLog.i(TAG, "Knopf: Probebrand …")
            open = true
        },
        enabled = enabled,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Icon(Icons.Filled.Science, contentDescription = null)
        Spacer(Modifier.width(8.dp))
        Text("Probebrand (Simulation) …")
    }
    if (!open) return

    val sizes = TEST_SIZES_MIB.filter { b.capacityMib == null || it <= b.capacityMib!! }.ifEmpty { listOf(TEST_SIZES_MIB.first()) }
    val speeds = b.speeds.map { it.kbps }.distinct().sorted()
    var size by remember { mutableStateOf(sizes.first()) }
    // Slowest offered speed by default: the first test is about the path, not about records.
    var speed by remember { mutableStateOf(speeds.firstOrNull()) }

    AlertDialog(
        onDismissRequest = { open = false },
        title = { Text("Probebrand") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    "Es wird ein Testmuster „gebrannt“, aber mit ausgeschaltetem Laser (Test-Write). " +
                        "Der Rohling bleibt leer. Geprüft werden Übertragung, Tempo, Puffer, Abschluss und Strom.",
                    style = MaterialTheme.typography.bodySmall,
                )
                Text("Größe", style = MaterialTheme.typography.labelLarge)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    sizes.forEach { mib -> FilterChip(selected = size == mib, onClick = { size = mib }, label = { Text("$mib MiB") }) }
                }
                Text("Schreibtempo", style = MaterialTheme.typography.labelLarge)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    speeds.forEach { k ->
                        FilterChip(selected = speed == k, onClick = { speed = k }, label = { Text("%.1fx".format(k / b.oneXKbps)) })
                    }
                    FilterChip(selected = speed == null, onClick = { speed = null }, label = { Text("Laufwerk wählt") })
                }
                speed?.let { k ->
                    // The drive's kB/s count raw frames; on a CD only 2048 of every 2352 bytes are
                    // our data (1x = 153.6 kB/s of user data against 176.4 raw).
                    val userKbps = k / b.oneXKbps * (if (b.oneXKbps < 1000) 153.6 else b.oneXKbps)
                    val seconds = (size * 1048576L / (userKbps * 1000)).toLong()
                    Text("Dauer beim Schreiben ≈ ${seconds / 60} min ${seconds % 60} s (+ Abschließen)", style = MaterialTheme.typography.bodySmall)
                }
                Text(
                    "Das Laufwerk sollte am Netzteil des Hubs hängen. Der Bildschirm bleibt während des Probebrands an.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        confirmButton = {
            TextButton(onClick = {
                SLog.i(TAG, "Probebrand starten: $size MiB, Tempo ${speed ?: "Laufwerkswahl"}")
                open = false
                DriveManager.startTestBurn(size, speed)
            }) { Text("Starten") }
        },
        dismissButton = { TextButton(onClick = { open = false }) { Text("Abbrechen") } },
    )
}

/** Progress while the test burn runs, the "Brennbilanz" afterwards. */
@Composable
fun BurnCard(run: BurnRun, running: Boolean) {
    if (running) KeepScreenOn()
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("Probebrand (Simulation), ${run.sizeMib} MiB", style = MaterialTheme.typography.titleSmall)
            run.power?.let { p ->
                if (!p.external) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(Icons.Filled.Warning, contentDescription = null, tint = MaterialTheme.colorScheme.error)
                        Spacer(Modifier.width(8.dp))
                        Text(
                            "Das Laufwerk scheint aus dem Handyakku versorgt zu werden – Netzteil des Hubs prüfen.",
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
            val report = run.report
            val p = run.progress
            when {
                report != null -> ReportView(report)
                run.error != null -> Text(run.error, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                p == null -> {
                    Text("Rohling wird geprüft, Schreibparameter werden gesetzt …", style = MaterialTheme.typography.bodySmall)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
                p.phase == "Write" -> {
                    LinearProgressIndicator(progress = { p.fraction }, modifier = Modifier.fillMaxWidth())
                    Text(
                        "${p.doneMib} / ${p.totalMib} MiB (%.0f %%), %.2f MiB/s".format(p.fraction * 100, p.rateKbps * 1000 / 1048576.0) +
                            (p.bufferPercent?.let { ", Laufwerkspuffer $it %" } ?: ""),
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
                else -> {
                    Text(p.phaseText + (p.phasePercent?.let { " – %.0f %%".format(it) } ?: " …"), style = MaterialTheme.typography.bodySmall)
                    val fraction = p.phasePercent?.let { (it / 100).toFloat() }
                    if (fraction != null) LinearProgressIndicator(progress = { fraction }, modifier = Modifier.fillMaxWidth())
                    else LinearProgressIndicator(Modifier.fillMaxWidth())
                }
            }
            if (running) {
                OutlinedButton(onClick = DriveManager::cancelBurn, enabled = !run.cancelRequested, modifier = Modifier.fillMaxWidth()) {
                    Text(if (run.cancelRequested) "Wird abgebrochen …" else "Abbrechen")
                }
            } else {
                TextButton(onClick = DriveManager::dismissBurn) { Text("Schließen") }
            }
        }
    }
}

@Composable
private fun ReportView(r: de.ble1st.silberling.usb.BurnReport) {
    val ok = !r.failed
    val color = if (ok) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error
    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(if (ok) Icons.Filled.CheckCircle else Icons.Filled.ErrorOutline, contentDescription = null, tint = color)
        Spacer(Modifier.width(8.dp))
        Text(
            if (ok) "Probebrand durchgelaufen – der Rohling ist weiterhin leer." else (r.error ?: "Probebrand fehlgeschlagen"),
            color = color,
            style = MaterialTheme.typography.bodyMedium,
        )
    }
    val rows = buildList {
        add("Medium" to r.profile)
        add("Sektoren" to "${r.writtenSectors} von ${r.writeSectors}")
        add("Dauer" to "%.1f s, davon Schreiben %.1f s".format(r.durationMs / 1000.0, r.writeMs / 1000.0))
        add("Rate" to "Mittel %.2f MiB/s".format(r.meanKbps * 1000 / 1048576.0) + (r.minKbps?.let { ", Minimum %.2f MiB/s".format(it * 1000 / 1048576.0) } ?: ""))
        add("Tempo-Vorgabe" to (r.writeKbps?.let { "$it kB/s" } ?: "Laufwerkswahl"))
        r.bufferMinPercent?.let { add("Puffer-Tiefstand" to "$it %") }
        r.errorCode?.let { add("Fehlerart" to it) }
    }
    rows.forEach { (k, v) ->
        Row {
            Text("$k: ", style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
            Text(v, style = MaterialTheme.typography.bodySmall)
        }
    }
    r.steps.filter { it.second >= 1000 }.forEach { (what, ms) ->
        Text("• $what: %.1f s".format(ms / 1000.0), style = MaterialTheme.typography.bodySmall)
    }
}

/** A burn must not be interrupted by the screen timing out and the app going to the background. */
@Composable
private fun KeepScreenOn() {
    val view = LocalView.current
    DisposableEffect(view) {
        SLog.i(TAG, "Bildschirm bleibt während des Brennens an")
        view.keepScreenOn = true
        onDispose {
            view.keepScreenOn = false
            SLog.i(TAG, "Bildschirm darf wieder aus")
        }
    }
}

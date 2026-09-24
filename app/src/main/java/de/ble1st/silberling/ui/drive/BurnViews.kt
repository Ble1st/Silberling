package de.ble1st.silberling.ui.drive

import androidx.compose.ui.res.stringResource
import de.ble1st.silberling.R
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
        Text(stringResource(R.string.burn_test_button))
    }
    if (!open) return

    val sizes = TEST_SIZES_MIB.filter { b.capacityMib == null || it <= b.capacityMib!! }.ifEmpty { listOf(TEST_SIZES_MIB.first()) }
    val speeds = b.speeds.map { it.kbps }.distinct().sorted()
    var size by remember { mutableStateOf(sizes.first()) }
    // Slowest offered speed by default: the first test is about the path, not about records.
    var speed by remember { mutableStateOf(speeds.firstOrNull()) }

    AlertDialog(
        onDismissRequest = { open = false },
        title = { Text(stringResource(R.string.burn_test_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    stringResource(R.string.burn_test_explanation),
                    style = MaterialTheme.typography.bodySmall,
                )
                Text(stringResource(R.string.burn_size), style = MaterialTheme.typography.labelLarge)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    sizes.forEach { mib -> FilterChip(selected = size == mib, onClick = { size = mib }, label = { Text(stringResource(R.string.burn_size_mib, mib)) }) }
                }
                SpeedChooser(b, speed) { speed = it }
                speed?.let { Text(durationEstimate(b, it, size.toLong()), style = MaterialTheme.typography.bodySmall) }
                Text(
                    stringResource(R.string.burn_test_power_hint),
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
            }) { Text(stringResource(R.string.burn_start)) }
        },
        dismissButton = { TextButton(onClick = { open = false }) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/** The drive's write speeds as chips, plus "Laufwerk wählt" (null). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SpeedChooser(b: BlankInfo, speed: Long?, onChange: (Long?) -> Unit) {
    Text(stringResource(R.string.burn_write_speed), style = MaterialTheme.typography.labelLarge)
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        b.speeds.map { it.kbps }.distinct().sorted().forEach { k ->
            FilterChip(selected = speed == k, onClick = { onChange(k) }, label = { Text("%.1fx".format(k / b.oneXKbps)) })
        }
        FilterChip(selected = speed == null, onClick = { onChange(null) }, label = { Text(stringResource(R.string.burn_speed_drive_choice)) })
    }
}

/**
 * How long writing [mib] takes at [kbps]. The drive's kB/s count raw frames; on a CD only 2048
 * of every 2352 bytes are our data (1x = 153.6 kB/s of user data against 176.4 raw).
 */
@Composable
fun durationEstimate(b: BlankInfo, kbps: Long, mib: Long): String {
    val userKbps = kbps / b.oneXKbps * (if (b.oneXKbps < 1000) 153.6 else b.oneXKbps)
    val seconds = (mib * 1048576L / (userKbps * 1000)).toLong()
    return stringResource(R.string.burn_duration_estimate, seconds / 60, seconds % 60)
}

/** Progress while a burn runs, the "Brennbilanz" afterwards. */
@Composable
fun BurnCard(run: BurnRun, running: Boolean) {
    if (running) KeepScreenOn()
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(run.title, style = MaterialTheme.typography.titleSmall)
            if (running && !run.simulate && run.progress?.phase != "Verify") {
                Text(
                    stringResource(R.string.burn_real_warning),
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            run.power?.let { p ->
                if (!p.external) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(Icons.Filled.Warning, contentDescription = stringResource(R.string.cd_warning), tint = MaterialTheme.colorScheme.error)
                        Spacer(Modifier.width(8.dp))
                        Text(
                            stringResource(R.string.burn_power_battery_warning),
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
            val report = run.report
            val p = run.progress
            when {
                report != null -> ReportView(report, run.simulate)
                run.error != null -> Text(run.error, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                p == null -> {
                    Text(stringResource(R.string.burn_preparing), style = MaterialTheme.typography.bodySmall)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                }
                p.countsSectors -> {
                    if (p.phase == "Verify") Text(stringResource(R.string.burn_verifying), style = MaterialTheme.typography.bodySmall)
                    LinearProgressIndicator(progress = { p.fraction }, modifier = Modifier.fillMaxWidth())
                    Text(
                        stringResource(R.string.burn_progress, p.doneMib, p.totalMib, "%.0f".format(p.fraction * 100), "%.2f".format(p.rateKbps * 1000 / 1048576.0)) +
                            (p.bufferPercent?.let { stringResource(R.string.burn_progress_buffer, it) } ?: ""),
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
                    Text(if (run.cancelRequested) stringResource(R.string.files_cancelling) else stringResource(R.string.action_cancel))
                }
            } else {
                TextButton(onClick = DriveManager::dismissBurn) { Text(stringResource(R.string.action_close)) }
            }
        }
    }
}

@Composable
private fun ReportView(r: de.ble1st.silberling.usb.BurnReport, simulate: Boolean) {
    val ok = !r.failed
    val color = if (ok) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error
    Row(verticalAlignment = Alignment.CenterVertically) {
        Icon(if (ok) Icons.Filled.CheckCircle else Icons.Filled.ErrorOutline, contentDescription = null, tint = color)
        Spacer(Modifier.width(8.dp))
        Text(
            when {
                ok && simulate -> stringResource(R.string.burn_result_simulated)
                ok -> stringResource(R.string.burn_result_ok)
                else -> r.error ?: stringResource(R.string.burn_result_failed)
            },
            color = color,
            style = MaterialTheme.typography.bodyMedium,
        )
    }
    val rows = buildList {
        add(stringResource(R.string.burn_row_medium) to r.profile)
        add(stringResource(R.string.burn_row_source) to r.image)
        add(stringResource(R.string.burn_row_sectors) to stringResource(R.string.burn_sectors_value, r.writtenSectors, r.writeSectors))
        add(stringResource(R.string.burn_row_duration) to stringResource(R.string.burn_duration_value, "%.1f".format(r.durationMs / 1000.0), "%.1f".format(r.writeMs / 1000.0)))
        val mibs = { kbps: Long -> "%.2f MiB/s".format(kbps * 1000 / 1048576.0) }
        add(
            stringResource(R.string.burn_row_rate) to (r.steadyKbps?.let { stringResource(R.string.burn_rate_steady, mibs(it)) } ?: "") + stringResource(R.string.burn_rate_mean, mibs(r.meanKbps)) +
                (r.minKbps?.let { stringResource(R.string.burn_rate_min, mibs(it)) } ?: ""),
        )
        r.rampUpMs?.let { add(stringResource(R.string.burn_row_ramp_up) to stringResource(R.string.burn_ramp_up_value, "%.1f".format(it / 1000.0))) }
        add(stringResource(R.string.burn_row_speed) to (r.writeKbps?.let { stringResource(R.string.burn_kbps, it) } ?: stringResource(R.string.burn_speed_drive_choice_short)))
        r.bufferMinPercent?.let { add(stringResource(R.string.burn_row_buffer_min) to stringResource(R.string.burn_percent, it)) }
        r.errorCode?.let { add(stringResource(R.string.burn_row_error_code) to it) }
    }
    r.verify?.let { v ->
        val vColor = if (v.passed) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(if (v.passed) Icons.Filled.CheckCircle else Icons.Filled.ErrorOutline, contentDescription = null, tint = vColor)
            Spacer(Modifier.width(8.dp))
            Text(v.text, color = vColor, style = MaterialTheme.typography.bodyMedium)
        }
        if (v.compared > 0) {
            Text(stringResource(R.string.burn_verify_stats, "%.1f".format(v.ms / 1000.0), "%.2f".format(v.meanKbps * 1000 / 1048576.0)), style = MaterialTheme.typography.bodySmall)
        }
    }
    if (ok && simulate) {
        Text(
            stringResource(R.string.burn_phantom_track_hint),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
    rows.forEach { (k, v) ->
        Row {
            Text(stringResource(R.string.label_colon, k), style = MaterialTheme.typography.bodySmall, fontWeight = FontWeight.Medium)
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

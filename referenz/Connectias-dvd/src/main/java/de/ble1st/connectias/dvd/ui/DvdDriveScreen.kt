package de.ble1st.connectias.dvd.ui

import android.hardware.usb.UsbDevice
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Eject
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel

/**
 * Picks the USB-OTG optical drive to play from — the app's entry point into DVD playback.
 *
 * Also still hosts the bring-up diagnostics (SCSI sector test, VIDEO_TS listing, native dvdnav
 * open) that this screen originally existed for. They stay because the hardware path is the part
 * that fails in the field (a drive that needs a power-cycle, a disc the CSS handshake chokes on)
 * and the status log below them is how that gets diagnosed with the phone away from the dev PC —
 * but they are folded away behind [DiagnosticsSection] so they are no longer the primary action.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DvdDriveScreen(
    onBack: () -> Unit,
    onPlay: (UsbDevice) -> Unit,
    modifier: Modifier = Modifier,
    viewModel: DvdDriveViewModel = viewModel(),
) {
    val uiState by viewModel.uiState.collectAsState()

    LaunchedEffect(Unit) { viewModel.refreshDevices() }

    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = { Text("DVD-Laufwerk") },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Zurück")
                    }
                },
                actions = {
                    IconButton(onClick = { viewModel.refreshDevices() }, enabled = !uiState.isRunning) {
                        Icon(Icons.Filled.Refresh, contentDescription = "USB-Geräte aktualisieren")
                    }
                },
            )
        },
    ) { innerPadding ->
        Column(modifier = Modifier.padding(innerPadding).padding(horizontal = 16.dp)) {
            if (uiState.devices.isEmpty()) {
                Text(
                    "Kein USB-Gerät gefunden. Laufwerk per OTG anschließen und oben rechts aktualisieren.",
                    modifier = Modifier.padding(vertical = 12.dp),
                    style = MaterialTheme.typography.bodyMedium,
                )
            }

            uiState.devices.forEach { device ->
                DeviceCard(
                    device = device,
                    isRunning = uiState.isRunning,
                    onPlay = { onPlay(device) },
                    onEject = { viewModel.ejectDrive(device) },
                    onSectorTest = { viewModel.requestPermissionAndTest(device) },
                    onListVideoTs = { viewModel.listVideoTs(device) },
                    onNativeTest = { viewModel.runNativeDvdTest(device) },
                )
            }

            Spacer(Modifier.height(16.dp))

            if (uiState.isRunning) {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                Spacer(Modifier.height(8.dp))
            }

            if (uiState.statusLines.isNotEmpty()) {
                Text("Status", style = MaterialTheme.typography.titleMedium)
                LazyColumn {
                    items(uiState.statusLines) { line ->
                        Text(line, style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        }
    }
}

@Composable
private fun DeviceCard(
    device: UsbDevice,
    isRunning: Boolean,
    onPlay: () -> Unit,
    onEject: () -> Unit,
    onSectorTest: () -> Unit,
    onListVideoTs: () -> Unit,
    onNativeTest: () -> Unit,
) {
    Card(modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp)) {
        Column(Modifier.padding(16.dp)) {
            Text(device.productName ?: device.deviceName, style = MaterialTheme.typography.titleMedium)
            Text(
                "%s · %04x:%04x".format(device.manufacturerName ?: device.deviceName, device.vendorId, device.productId),
                style = MaterialTheme.typography.bodySmall,
            )

            Spacer(Modifier.height(12.dp))

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Button(onClick = onPlay, enabled = !isRunning) {
                    Icon(Icons.Filled.PlayArrow, contentDescription = null)
                    Spacer(Modifier.width(ButtonIconSpacing))
                    Text("Abspielen")
                }
                OutlinedButton(onClick = onEject, enabled = !isRunning) {
                    Icon(Icons.Filled.Eject, contentDescription = null)
                    Spacer(Modifier.width(ButtonIconSpacing))
                    Text("Auswerfen")
                }
            }

            DiagnosticsSection(
                isRunning = isRunning,
                onSectorTest = onSectorTest,
                onListVideoTs = onListVideoTs,
                onNativeTest = onNativeTest,
            )
        }
    }
}

@Composable
private fun DiagnosticsSection(
    isRunning: Boolean,
    onSectorTest: () -> Unit,
    onListVideoTs: () -> Unit,
    onNativeTest: () -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }

    TextButton(onClick = { expanded = !expanded }) {
        Icon(
            if (expanded) Icons.Filled.ExpandLess else Icons.Filled.ExpandMore,
            contentDescription = null,
        )
        Spacer(Modifier.width(ButtonIconSpacing))
        Text("Diagnose")
    }

    AnimatedVisibility(visible = expanded) {
        // FlowRow, not a horizontally scrolled Row: these labels are long enough to run off the
        // right edge on a phone, and off-screen buttons in a diagnostics panel are buttons nobody
        // finds when they actually need them.
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = onSectorTest, enabled = !isRunning) { Text("Sektor-Test") }
            OutlinedButton(onClick = onListVideoTs, enabled = !isRunning) { Text("VIDEO_TS auflisten") }
            OutlinedButton(onClick = onNativeTest, enabled = !isRunning) { Text("Nativer DVD-Test (JNI)") }
        }
    }
}

private val ButtonIconSpacing = 8.dp

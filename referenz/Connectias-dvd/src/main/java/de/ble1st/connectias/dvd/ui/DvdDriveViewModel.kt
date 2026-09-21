package de.ble1st.connectias.dvd.ui

import android.app.Application
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbManager
import androidx.core.content.ContextCompat
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import de.ble1st.connectias.dvd.core.DvdNativeBridge
import de.ble1st.connectias.dvd.core.DvdNavEvent
import de.ble1st.connectias.dvd.core.NativeSectorSource
import de.ble1st.connectias.dvd.core.NativeTitleKeySource
import de.ble1st.connectias.dvd.css.CssAuthenticatedSectorSource
import de.ble1st.connectias.dvd.css.CssTitleKeyProvider
import de.ble1st.connectias.dvd.usb.SectorCache
import de.ble1st.connectias.dvd.udf.UdfVolume
import de.ble1st.connectias.dvd.usb.UsbMassStorageDevice
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import timber.log.Timber

private const val ACTION_USB_PERMISSION = "de.ble1st.connectias.dvd.USB_PERMISSION"

data class DvdDriveUiState(
    val devices: List<UsbDevice> = emptyList(),
    val statusLines: List<String> = emptyList(),
    val isRunning: Boolean = false,
)

/** Spike 0: proves USB-Host SCSI sector access to an optical drive works without root. */
class DvdDriveViewModel(application: Application) : AndroidViewModel(application) {

    private val usbManager = application.getSystemService(Context.USB_SERVICE) as UsbManager
    private val _uiState = MutableStateFlow(DvdDriveUiState())
    val uiState: StateFlow<DvdDriveUiState> = _uiState.asStateFlow()

    private enum class PendingAction { SPIKE0, LIST_VIDEO_TS, NATIVE_DVD_TEST, EJECT }

    private var pendingAction: PendingAction = PendingAction.SPIKE0

    private val permissionReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != ACTION_USB_PERMISSION) return
            val device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
            val granted = intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)
            Timber.i("USB-Berechtigung für %s: %s (Aktion=%s)", device?.deviceName, granted, pendingAction)
            appendStatus(if (granted) "Berechtigung erteilt für ${device?.deviceName}" else "Berechtigung verweigert")
            if (granted && device != null) runAction(device, pendingAction)
        }
    }

    init {
        ContextCompat.registerReceiver(
            application,
            permissionReceiver,
            IntentFilter(ACTION_USB_PERMISSION),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
    }

    fun refreshDevices() {
        val list = usbManager.deviceList.values.toList()
        Timber.i("USB: %d Gerät(e) gefunden", list.size)
        list.forEach { Timber.d("USB-Gerät: %s (vendor=%04x, product=%04x)", it.deviceName, it.vendorId, it.productId) }
        _uiState.value = _uiState.value.copy(devices = list, statusLines = emptyList())
    }

    fun requestPermissionAndTest(device: UsbDevice) = ensurePermissionThen(device, PendingAction.SPIKE0)

    fun listVideoTs(device: UsbDevice) = ensurePermissionThen(device, PendingAction.LIST_VIDEO_TS)

    /** Every action goes through here — USB permission grants don't reliably survive unplug/replug, so each button must be able to (re-)request it on its own instead of silently no-op'ing. */
    private fun ensurePermissionThen(device: UsbDevice, action: PendingAction) {
        if (usbManager.hasPermission(device)) {
            runAction(device, action)
            return
        }
        pendingAction = action
        val app = getApplication<Application>()
        val intent = Intent(ACTION_USB_PERMISSION).setPackage(app.packageName)
        val pendingIntent = PendingIntent.getBroadcast(
            app,
            0,
            intent,
            PendingIntent.FLAG_MUTABLE,
        )
        Timber.i("USB: Fordere Berechtigung an für %s (Aktion=%s)", device.deviceName, action)
        appendStatus("Fordere USB-Berechtigung an …")
        usbManager.requestPermission(device, pendingIntent)
    }

    private fun runAction(device: UsbDevice, action: PendingAction) {
        _uiState.value = _uiState.value.copy(isRunning = true)
        viewModelScope.launch {
            withContext(Dispatchers.IO) {
                when (action) {
                    PendingAction.SPIKE0 -> executeSpike0(device)
                    PendingAction.LIST_VIDEO_TS -> executeUdfListing(device)
                    PendingAction.NATIVE_DVD_TEST -> executeNativeDvdTest(device)
                    PendingAction.EJECT -> executeEject(device)
                }
            }
            _uiState.value = _uiState.value.copy(isRunning = false)
        }
    }

    private fun executeSpike0(device: UsbDevice) {
        Timber.i("Spike 0: Starte USB-Sektor-Test auf %s", device.deviceName)
        val connection = usbManager.openDevice(device)
        if (connection == null) {
            Timber.e("Spike 0: openDevice() fehlgeschlagen")
            appendStatus("Öffnen des Geräts fehlgeschlagen")
            return
        }

        val massStorage = UsbMassStorageDevice.open(connection, device)
        if (massStorage == null) {
            appendStatus("Kein Mass-Storage-Interface gefunden")
            connection.close()
            return
        }

        massStorage.inquiry()?.let { inquiry ->
            val vendor = String(inquiry, 8, 8).trim()
            val product = String(inquiry, 16, 16).trim()
            Timber.i("Spike 0: INQUIRY OK – Vendor=%s Product=%s", vendor, product)
            appendStatus("Laufwerk: $vendor $product")
        } ?: appendStatus("INQUIRY fehlgeschlagen")

        val ready = massStorage.testUnitReady()
        Timber.i("Spike 0: TEST UNIT READY = %s", ready)
        appendStatus("Medium bereit: $ready")

        massStorage.readCapacity()?.let { (lastLba, blockSize) ->
            val megabytes = (lastLba + 1) * blockSize / 1024 / 1024
            Timber.i("Spike 0: READ CAPACITY – letzte LBA=%d, Blockgröße=%d (%d MB)", lastLba, blockSize, megabytes)
            appendStatus("Kapazität: $megabytes MB (Blockgröße $blockSize)")
        } ?: appendStatus("READ CAPACITY fehlgeschlagen")

        massStorage.readSector(0)?.let { sector ->
            val hex = sector.take(16).joinToString(" ") { "%02x".format(it) }
            Timber.i("Spike 0: Sektor 0 gelesen (%d Bytes), erste 16 Byte: %s", sector.size, hex)
            appendStatus("Sektor 0 gelesen (${sector.size} B): $hex")
        } ?: appendStatus("Sektor-0-Lesen fehlgeschlagen")

        // Sektor 0-15 ist die reservierte System Area (i.d.R. Nullbytes). Der ISO9660/UDF
        // Volume Descriptor beginnt bei Sektor 16 — testet zugleich den neuen gechunkten
        // Mehrblock-Read (4 Sektoren in einem Rutsch).
        massStorage.readSectors(startLba = 16, count = 4)?.let { data ->
            val hex = data.take(16).joinToString(" ") { "%02x".format(it) }
            val ascii = data.slice(1..5).map { it.toInt().toChar() }.joinToString("") { if (it.isLetterOrDigit()) it.toString() else "." }
            Timber.i("Spike 0: Sektor 16-19 gelesen (%d Bytes), erste 16 Byte: %s, ASCII[1..5]=%s", data.size, hex, ascii)
            appendStatus("Sektor 16-19 gelesen (${data.size} B): $hex (Tag: $ascii)")
        } ?: appendStatus("Sektor-16-19-Lesen fehlgeschlagen")

        connection.close()
        Timber.i("Spike 0: Test abgeschlossen")
        appendStatus("Test abgeschlossen.")
    }

    fun runNativeDvdTest(device: UsbDevice) = ensurePermissionThen(device, PendingAction.NATIVE_DVD_TEST)

    fun ejectDrive(device: UsbDevice) = ensurePermissionThen(device, PendingAction.EJECT)

    private fun executeEject(device: UsbDevice) {
        Timber.i("USB: Werfe Medium aus auf %s", device.deviceName)
        val connection = usbManager.openDevice(device)
        if (connection == null) {
            appendStatus("Öffnen des Geräts fehlgeschlagen")
            return
        }

        val massStorage = UsbMassStorageDevice.open(connection, device)
        if (massStorage == null) {
            appendStatus("Kein Mass-Storage-Interface gefunden")
            connection.close()
            return
        }

        val ejected = massStorage.eject()
        Timber.i("USB: Eject -> %s", ejected)
        appendStatus(if (ejected) "Medium ausgeworfen" else "Auswerfen fehlgeschlagen (siehe Logcat)")
        connection.close()
    }

    private fun executeNativeDvdTest(device: UsbDevice) {
        Timber.i("JNI: Starte nativen DVD-Test (libdvdnav/read/css) auf %s", device.deviceName)
        val connection = usbManager.openDevice(device)
        if (connection == null) {
            appendStatus("Öffnen des Geräts fehlgeschlagen")
            return
        }

        val massStorage = UsbMassStorageDevice.open(connection, device)
        if (massStorage == null) {
            appendStatus("Kein Mass-Storage-Interface gefunden")
            connection.close()
            return
        }

        val lastLba = massStorage.readCapacity()?.first?.toInt() ?: Int.MAX_VALUE

        Timber.i("CSS: Starte AUTHENTICATE-Handshake")
        val sectorSource = CssAuthenticatedSectorSource(massStorage)
        if (sectorSource.session != null) {
            appendStatus("CSS-Authentifizierung erfolgreich (AGID=${sectorSource.session?.agid})")
        } else {
            appendStatus("CSS-Authentifizierung fehlgeschlagen (siehe Logcat) — Menü/IFO sollten trotzdem lesbar sein, VOB-Sektoren evtl. nicht")
        }

        val cache = SectorCache(lastLba) { lba, count -> sectorSource.readSectors(lba, count) }
        val titleKeyProvider = CssTitleKeyProvider(massStorage)
        val bridge = DvdNativeBridge(
            NativeSectorSource { lba, count -> cache.readSectors(lba, count) },
            NativeTitleKeySource { lba -> titleKeyProvider.titleKey(lba) },
        )
        val openStart = System.currentTimeMillis()
        if (!bridge.open()) {
            appendStatus("dvdnav_open_stream() fehlgeschlagen (siehe Logcat)")
            sectorSource.close()
            connection.close()
            return
        }
        val openSeconds = (System.currentTimeMillis() - openStart) / 1000.0

        val title = bridge.getTitleString()
        val titles = bridge.getNumberOfTitles()
        Timber.i("JNI: Disc-Titel=%s, Anzahl Titel=%d, geöffnet in %.1f s", title, titles, openSeconds)
        appendStatus("JNI: Disc-Titel=$title, Titel-Anzahl=$titles (geöffnet in %.1f s)".format(openSeconds))
        appendStatus(cache.statsLine())
        cache.logStats()

        val outputDir = File(getApplication<Application>().cacheDir, "dvd-dumps").apply { mkdirs() }
        val outputFile = File(outputDir, "native-dump.mpg")
        val buffer = ByteArray(2048)
        var blocksWritten = 0
        val maxBlocks = 4000

        outputFile.outputStream().use { out ->
            var finished = false
            while (!finished && blocksWritten < maxBlocks) {
                when (bridge.getNextBlock(buffer)) {
                    DvdNavEvent.BLOCK_OK -> {
                        out.write(buffer)
                        blocksWritten++
                    }
                    DvdNavEvent.STOP, DvdNavEvent.ERROR -> finished = true
                    else -> Unit // NOP, VTS/CELL-Wechsel, Nav-Paket etc. – nichts zu schreiben
                }
            }
        }

        bridge.close()
        sectorSource.close()
        connection.close()

        Timber.i(
            "JNI: %d Blöcke (%d Bytes) nach %s geschrieben",
            blocksWritten,
            blocksWritten * 2048,
            outputFile.absolutePath,
        )
        appendStatus("JNI: $blocksWritten Blöcke geschrieben -> ${outputFile.name}")
        appendStatus(cache.statsLine())
        cache.logStats()
    }

    private fun executeUdfListing(device: UsbDevice) {
        Timber.i("UDF: Starte VIDEO_TS-Auflistung auf %s", device.deviceName)
        val connection = usbManager.openDevice(device)
        if (connection == null) {
            appendStatus("Öffnen des Geräts fehlgeschlagen")
            return
        }

        val massStorage = UsbMassStorageDevice.open(connection, device)
        if (massStorage == null) {
            appendStatus("Kein Mass-Storage-Interface gefunden")
            connection.close()
            return
        }

        val volume = UdfVolume.open { lba, count -> massStorage.readSectors(lba, count) }
        if (volume == null) {
            appendStatus("UDF-Volume konnte nicht geöffnet werden")
            connection.close()
            return
        }

        val root = volume.readRootDirectory()
        if (root == null) {
            appendStatus("Root-Verzeichnis nicht lesbar")
            connection.close()
            return
        }
        Timber.i("UDF: Root-Verzeichnis: %s", root.joinToString { it.name })
        appendStatus("Root: " + root.joinToString { it.name })

        val videoTs = root.find { it.isDirectory && it.name.equals("VIDEO_TS", ignoreCase = true) }
        if (videoTs == null) {
            appendStatus("Kein VIDEO_TS-Verzeichnis gefunden")
            connection.close()
            return
        }

        val files = volume.readDirectory(videoTs.icb)
        if (files == null) {
            appendStatus("VIDEO_TS konnte nicht gelesen werden")
            connection.close()
            return
        }

        files.sortedBy { it.name }.forEach { file ->
            val size = volume.fileSize(file.icb)
            Timber.i("UDF: VIDEO_TS/%s (%s Bytes)", file.name, size)
            appendStatus("VIDEO_TS/${file.name} (${size ?: "?"} B)")
        }

        connection.close()
        Timber.i("UDF: Auflistung abgeschlossen")
        appendStatus("UDF-Auflistung abgeschlossen.")
    }

    private fun appendStatus(line: String) {
        _uiState.value = _uiState.value.copy(statusLines = _uiState.value.statusLines + line)
    }

    override fun onCleared() {
        super.onCleared()
        getApplication<Application>().unregisterReceiver(permissionReceiver)
    }
}

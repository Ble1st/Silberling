package de.ble1st.silberling.usb

import android.app.Application
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbManager
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import de.ble1st.silberling.NativeBridge
import de.ble1st.silberling.burn.BurnImage
import de.ble1st.silberling.burn.BurnService
import de.ble1st.silberling.burn.FolderSource
import de.ble1st.silberling.burn.SimulationMemory
import de.ble1st.silberling.log.SLog
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

sealed interface DriveState {
    data object NoDevice : DriveState
    data class NeedsPermission(val device: UsbDevice, val label: String) : DriveState
    data class PermissionDenied(val device: UsbDevice, val label: String) : DriveState
    data class Unsupported(val label: String, val reason: String) : DriveState
    data class Connecting(val label: String, val step: String) : DriveState
    data class Failed(val label: String, val message: String) : DriveState
    data class Connected(
        val label: String,
        val info: DriveInfo,
        val status: DriveStatus? = null,
        val statusError: String? = null,
        /** Name of the running user action; status polling pauses meanwhile. */
        val busy: String? = null,
        val lastResult: ActionReport? = null,
        val diagnose: String? = null,
        /** VIDEO_TS listing of the inserted disc; read automatically once per disc. */
        val listing: DiscListing? = null,
        val listingError: String? = null,
        val readTest: ReadTestResult? = null,
        /** libdvdread IFO analysis (titles, runtimes, menus); read automatically after the listing. */
        val analysis: DiscAnalysis? = null,
        val analysisError: String? = null,
        /** Phase 7.2: verdict on a blank, asked for by hand. Read-only, writes nothing. */
        val blank: BlankInfo? = null,
        val blankError: String? = null,
        /** Phase 7.4/7.5: the burn (test pattern or image file), running or finished. */
        val burn: BurnRun? = null,
    ) : DriveState
}

/**
 * Owns the one USB drive session: discovery (attach/detach broadcasts + scans), permission,
 * opening and claiming the Bulk-Only interface, handing the fd to Rust, status polling and
 * user actions. All state changes happen on the main thread; every native call runs on one
 * serial dispatcher so the drive never sees two commands at once and closing waits for a
 * running command.
 */
object DriveManager {
    private const val TAG = "usb"
    private const val ACTION_USB_PERMISSION = "de.ble1st.silberling.USB_PERMISSION"
    private const val POLL_INTERVAL_MS = 1000L
    /**
     * Read speed for everything we do with a disc (≈4x DVD). Playback needs ≈1.3x, listing and
     * analysis only seek; full speed costs current the phone alone cannot deliver (the drive
     * drew ≈1.8 A and dropped off the bus mid-analysis, see logs/device-20260922b).
     */
    private const val READ_KBPS = 4 * 1385

    /** `busy` label while burning; also what PowerWatch stamps onto its samples. */
    const val BURN_BUSY = "Brennen"
    private const val BURN_POLL_MS = 500L
    private const val POWER_RECHECK_MS = 5_000L

    private lateinit var app: Application
    private var usbManager: UsbManager? = null
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    @OptIn(ExperimentalCoroutinesApi::class)
    private val nativeDispatcher = Dispatchers.IO.limitedParallelism(1)

    private val _state = MutableStateFlow<DriveState>(DriveState.NoDevice)
    val state: StateFlow<DriveState> = _state.asStateFlow()

    /**
     * Phase 6.2: why the drive vanished, when the power readings point at a brownout. Survives
     * the session (the state goes back to [DriveState.NoDevice] on a disconnect, which carries
     * no room for an explanation) and is cleared once a drive is connected again.
     */
    private val _powerHint = MutableStateFlow<String?>(null)
    val powerHint: StateFlow<String?> = _powerHint.asStateFlow()

    fun dismissPowerHint() {
        SLog.i(TAG, "Stromhinweis weggewischt")
        _powerHint.value = null
    }

    private class Session(
        val device: UsbDevice,
        val label: String,
        val connection: UsbDeviceConnection,
        val iface: UsbInterface,
        val handle: Long,
        val openedAt: Long = SystemClock.elapsedRealtime(),
    )

    private sealed interface OpenResult {
        data class Opened(val session: Session) : OpenResult
        data class Unsupported(val reason: String) : OpenResult
        data class Failed(val message: String) : OpenResult
    }

    private var session: Session? = null
    private var connecting: String? = null
    private var permissionAskedFor: String? = null
    /** deviceNames whose INQUIRY said "not an optical drive" (e.g. an NVMe bridge in the same hub). */
    private val notOptical = mutableSetOf<String>()
    private var pollJob: Job? = null
    private var pollErrors = 0

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val device = IntentCompat.getParcelableExtra(intent, UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
            SLog.i(TAG, "Broadcast ${intent.action}: ${device?.let(UsbDescriptors::summary)}")
            when (intent.action) {
                UsbManager.ACTION_USB_DEVICE_ATTACHED -> {
                    device?.let { SLog.d(TAG, UsbDescriptors.describe(it, usbManager?.hasPermission(it) == true)) }
                    permissionAskedFor = null
                    scan("angesteckt")
                }
                UsbManager.ACTION_USB_DEVICE_DETACHED -> onDetached(device)
                ACTION_USB_PERMISSION -> {
                    val granted = intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)
                    SLog.i(TAG, "Berechtigung für ${device?.deviceName}: ${if (granted) "erteilt" else "verweigert"}")
                    when {
                        device == null -> scan("Berechtigungsantwort ohne Gerät")
                        granted -> connect(device)
                        else -> _state.value = DriveState.PermissionDenied(device, UsbDescriptors.label(device))
                    }
                }
            }
        }
    }

    fun init(application: Application) {
        app = application
        usbManager = app.getSystemService(UsbManager::class.java)
        val hostFeature = app.packageManager.hasSystemFeature(PackageManager.FEATURE_USB_HOST)
        SLog.i(TAG, "DriveManager: USB-Host-Feature=$hostFeature, UsbManager=${usbManager != null}")
        val filter = IntentFilter().apply {
            addAction(UsbManager.ACTION_USB_DEVICE_ATTACHED)
            addAction(UsbManager.ACTION_USB_DEVICE_DETACHED)
            addAction(ACTION_USB_PERMISSION)
        }
        // Not exported: the USB broadcasts come from the system, the permission answer via our own PendingIntent.
        ContextCompat.registerReceiver(app, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        scope.launch {
            _state.subscriptionCount.map { it > 0 }.distinctUntilChanged().collect { observed ->
                SLog.d(TAG, "Laufwerksanzeige sichtbar: $observed")
                updatePolling(observed)
            }
        }
        // Phase 6.2: `busy` already names what the drive is doing ("Lesetest", "Wiedergabe",
        // "Auswerfen", …). Feeding it to PowerWatch from here keeps the load label correct for
        // every action without a call at each site.
        scope.launch {
            _state.map { (it as? DriveState.Connected)?.busy }.distinctUntilChanged().collect { busy ->
                if (busy == null) PowerWatch.idle() else PowerWatch.busy(busy)
            }
        }
        scan("App-Start")
    }

    /** The activity was (re)started by the system's USB_DEVICE_ATTACHED activity match. */
    fun onActivityIntent(intent: Intent?) {
        if (intent?.action != UsbManager.ACTION_USB_DEVICE_ATTACHED) return
        val device = IntentCompat.getParcelableExtra(intent, UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
        SLog.i(TAG, "Activity per USB-Anstecken geöffnet: ${device?.let(UsbDescriptors::summary)}")
        scan("Activity-Intent")
    }

    fun scan(reason: String) {
        val usb = usbManager ?: run {
            SLog.w(TAG, "Scan ($reason): kein UsbManager – Gerät ohne USB-Host?")
            _state.value = DriveState.NoDevice
            return
        }
        val devices = usb.deviceList.values.toList()
        SLog.i(TAG, "USB-Scan ($reason): ${devices.size} Gerät(e)")
        devices.forEach { SLog.d(TAG, "  ${UsbDescriptors.summary(it)}, Berechtigung=${usb.hasPermission(it)}") }

        session?.let { s ->
            if (devices.any { it.deviceName == s.device.deviceName }) {
                SLog.d(TAG, "Sitzung mit ${s.label} besteht weiter")
                return
            }
            closeSession("Gerät nicht mehr in der USB-Liste")
        }
        if (connecting != null) {
            SLog.d(TAG, "Verbindungsaufbau zu $connecting läuft bereits")
            return
        }
        notOptical.retainAll(devices.map { it.deviceName }.toSet())
        val candidates = devices
            .filter { UsbDescriptors.isMassStorage(it) && it.deviceName !in notOptical }
            .sortedByDescending { UsbDescriptors.opticalScore(UsbDescriptors.interfaces(it)) }
        if (candidates.size > 1) {
            SLog.i(TAG, "Mehrere Massenspeicher, Reihenfolge: " + candidates.joinToString { "${UsbDescriptors.label(it)} (Wertung ${UsbDescriptors.opticalScore(UsbDescriptors.interfaces(it))})" })
        }
        if (notOptical.isNotEmpty()) SLog.d(TAG, "Übergangen (kein optisches Laufwerk): $notOptical")
        val candidate = candidates.firstOrNull()
        if (candidate == null) {
            if (devices.isNotEmpty()) SLog.i(TAG, "Kein (optisches) USB-Laufwerk unter den angeschlossenen Geräten")
            _state.value = DriveState.NoDevice
            return
        }
        val label = UsbDescriptors.label(candidate)
        if (usb.hasPermission(candidate)) {
            connect(candidate)
        } else {
            _state.value = DriveState.NeedsPermission(candidate, label)
            if (permissionAskedFor != candidate.deviceName) requestPermission(candidate)
        }
    }

    fun requestPermission(device: UsbDevice) {
        val usb = usbManager ?: return
        permissionAskedFor = device.deviceName
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
        val intent = PendingIntent.getBroadcast(app, 0, Intent(ACTION_USB_PERMISSION).setPackage(app.packageName), flags)
        SLog.i(TAG, "Frage USB-Berechtigung an: ${UsbDescriptors.summary(device)}")
        usb.requestPermission(device, intent)
    }

    fun reconnect() {
        SLog.i(TAG, "UI: Neu verbinden")
        closeSession("Neu verbinden angefordert")
        permissionAskedFor = null
        scan("Neu verbinden")
    }

    fun eject() = runAction("Auswerfen", NativeBridge::nativeDriveEject)

    fun load() = runAction("Einziehen", NativeBridge::nativeDriveLoad)

    fun usbReset() = runAction("USB-Reset", NativeBridge::nativeDriveUsbReset)

    fun diagnose() {
        val s = session ?: return
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != null) {
            SLog.w(TAG, "Diagnose ignoriert: beschäftigt mit ${current.busy}")
            return
        }
        SLog.i(TAG, "UI: Diagnose-Dump angefordert")
        updateConnected { it.copy(busy = "Diagnose", diagnose = null) }
        scope.launch {
            val result = withContext(nativeDispatcher) {
                parseEnvelope(NativeBridge.nativeDriveDiagnose(s.handle)) { it as String }
            }
            if (session !== s) return@launch
            when (result) {
                is NativeResult.Ok -> updateConnected { it.copy(busy = null, diagnose = result.value) }
                is NativeResult.Err -> if (result.disconnected) {
                    handleDisconnect(s)
                } else {
                    updateConnected { it.copy(busy = null, diagnose = "Diagnose fehlgeschlagen: ${result.message}") }
                }
            }
        }
    }

    fun dismissDiagnose() = updateConnected { it.copy(diagnose = null) }

    /**
     * Phase 7.2: judge the medium in the tray. Sends read-only commands only – no write, no
     * format, no mode select – so this is safe to press with any disc inserted.
     */
    fun inspectMedium() {
        val s = session ?: return
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != null) {
            SLog.w(TAG, "Rohling prüfen ignoriert: beschäftigt mit ${current.busy}")
            return
        }
        SLog.i(TAG, "UI: Rohling prüfen angefordert")
        updateConnected { it.copy(busy = "Rohling prüfen", blank = null, blankError = null) }
        scope.launch {
            val result = withContext(nativeDispatcher) {
                parseEnvelope(NativeBridge.nativeDriveInspectMedium(s.handle)) { BlankInfo.from(it as JSONObject) }
            }
            if (session !== s) return@launch
            when (result) {
                is NativeResult.Ok -> {
                    val b = result.value
                    SLog.i(TAG, "Rohling: ${b.profileName}, ${b.verdict} (${b.ms} ms)")
                    updateConnected { it.copy(busy = null, blank = b) }
                }
                is NativeResult.Err -> if (result.disconnected) {
                    handleDisconnect(s)
                } else {
                    updateConnected { it.copy(busy = null, blankError = "Rohling prüfen fehlgeschlagen: ${result.message}") }
                }
            }
        }
    }

    fun dismissBlank() = updateConnected { it.copy(blank = null, blankError = null) }

    /**
     * Phase 7.4: simulated burn ("Probebrand") of a test pattern onto the blank in the tray. The
     * laser stays off and the blank stays blank; Rust refuses anything but a simulation here.
     */
    fun startTestBurn(sizeMib: Int, writeKbps: Long?) {
        val sectors = sizeMib.toLong() * 1024 * 1024 / 2048
        val request = JSONObject().apply {
            put("sectors", sectors)
            put("write_kbps", writeKbps ?: JSONObject.NULL)
            put("simulate", true)
        }.toString()
        SLog.i(TAG, "UI: Probebrand $sizeMib MiB ($sectors Sektoren), Tempo ${writeKbps?.let { "$it kB/s" } ?: "Laufwerkswahl"}")
        runBurn(BurnRun("Probebrand (Simulation), $sizeMib MiB", simulate = true, sizeMib = sizeMib, writeKbps = writeKbps)) { s ->
            NativeBridge.nativeBurnTest(s.handle, request)
        }
    }

    /**
     * Phase 7.5: burns the image file behind [uri] – simulated (laser off) or for real. Rust
     * probes the file again, inspects the blank again and refuses a real burn of a file without
     * ISO 9660/UDF or one that does not fit. The fd is opened on the drive dispatcher right
     * before the burn and owned by Rust from then on. With [verify] (7.6), Rust reads the disc
     * back afterwards and compares it with the file.
     */
    fun startImageBurn(uri: Uri, label: String, sizeMib: Int, writeKbps: Long?, simulate: Boolean, verify: Boolean) {
        val request = JSONObject().apply {
            put("write_kbps", writeKbps ?: JSONObject.NULL)
            put("simulate", simulate)
            put("verify", verify)
        }.toString()
        SLog.i(TAG, "UI: ${if (simulate) "Simulation" else "ECHTER Brand"} von „$label“ ($sizeMib MiB), Tempo ${writeKbps?.let { "$it kB/s" } ?: "Laufwerkswahl"}")
        val title = if (simulate) "„$label“ – Simulation" else "„$label“ – wird gebrannt"
        runBurn(BurnRun(title, simulate = simulate, sizeMib = sizeMib, writeKbps = writeKbps)) { s ->
            when (val fd = BurnImage.openForRust(uri)) {
                is NativeResult.Err -> JSONObject().put("ok", false).put("error", fd.message).put("disconnected", false).toString()
                is NativeResult.Ok -> NativeBridge.nativeBurnImage(s.handle, fd.value, label, request)
            }
        }
    }

    /**
     * Phase 8: burns the folder picked in [FolderSource] as a UDF 1.02 disc – simulated or for
     * real, with the same checks as an image (Rust plans the layout again from the same scan).
     */
    fun startFolderBurn(volumeId: String, sizeMib: Int, writeKbps: Long?, simulate: Boolean, verify: Boolean) {
        val entries = FolderSource.entriesJson()
        val request = JSONObject().apply {
            put("write_kbps", writeKbps ?: JSONObject.NULL)
            put("simulate", simulate)
            put("verify", verify)
        }.toString()
        SLog.i(TAG, "UI: ${if (simulate) "Simulation" else "ECHTER Brand"} von Ordner „$volumeId“ ($sizeMib MiB, ${entries.length} B Liste), Tempo ${writeKbps?.let { "$it kB/s" } ?: "Laufwerkswahl"}")
        val title = if (simulate) "Ordner „$volumeId“ – Simulation" else "Ordner „$volumeId“ – wird gebrannt"
        runBurn(BurnRun(title, simulate = simulate, sizeMib = sizeMib, writeKbps = writeKbps)) { s ->
            NativeBridge.nativeBurnFolder(s.handle, entries, volumeId, request)
        }
    }

    /**
     * Runs one burn. The native [call] blocks for the whole burn on [nativeDispatcher]. Progress
     * comes from a second coroutine that polls `nativeBurnProgress` – which takes no drive lock –
     * twice a second. Power is checked at the start and again after [POWER_RECHECK_MS] of real
     * work, when the drive draws what it draws while burning. [BurnService] keeps the process in
     * the foreground (and the CPU awake) meanwhile.
     */
    private fun runBurn(run: BurnRun, call: (Session) -> String?) {
        val s = session ?: return
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != null) {
            SLog.w(TAG, "Brand ignoriert: beschäftigt mit ${current.busy}")
            return
        }
        val power = PowerWatch.checkExternalSupply(app, "vor dem Brand")
        updateConnected { it.copy(busy = BURN_BUSY, burn = run.copy(power = power)) }
        BurnService.start(app)
        val started = SystemClock.elapsedRealtime()
        val poller = scope.launch(Dispatchers.Default) {
            var rechecked = false
            while (isActive) {
                delay(BURN_POLL_MS)
                val p = NativeBridge.nativeBurnProgress()?.let { runCatching { BurnProgress.from(JSONObject(it)) }.getOrNull() } ?: continue
                var check: PowerCheck? = null
                if (!rechecked && p.phase == "Write" && SystemClock.elapsedRealtime() - started > POWER_RECHECK_MS) {
                    rechecked = true
                    check = PowerWatch.checkExternalSupply(app, "während des Schreibens")
                }
                withContext(Dispatchers.Main) {
                    updateConnected { c -> c.copy(burn = c.burn?.let { b -> b.copy(progress = p, power = check ?: b.power) }) }
                }
            }
        }
        scope.launch {
            val result = withContext(nativeDispatcher) {
                parseEnvelope(call(s)) { BurnReport.from(it as JSONObject) }
            }
            poller.cancel()
            if (session !== s) return@launch
            when (result) {
                is NativeResult.Ok -> {
                    val r = result.value
                    SLog.i(TAG, "${run.title}: ${if (r.failed) "fehlgeschlagen: ${r.error}" else "fertig"} – ${r.writtenSectors}/${r.writeSectors} Sektoren, ${r.meanKbps} kB/s im Mittel, ${r.durationMs} ms")
                    if (r.simulate && r.writtenSectors > 0) SimulationMemory.remember(app, r.profile, r.writtenSectors)
                    r.verify?.let { v -> SLog.i(TAG, "Prüfung: ${if (v.passed) "bestanden" else "NICHT bestanden"} – ${v.text}") }
                    if (!r.simulate && r.writtenSectors > 0) {
                        // The blank is gone; what is in the tray now is a disc with a file system.
                        SLog.i(TAG, "Echter Brand vorbei – Rohlingsbericht verworfen, Dateiliste wird gelesen")
                        updateConnected { it.copy(busy = null, burn = it.burn?.copy(report = r), blank = null, listing = null, listingError = null, analysis = null) }
                        listDisc()
                    } else {
                        updateConnected { it.copy(busy = null, burn = it.burn?.copy(report = r)) }
                    }
                }
                is NativeResult.Err -> if (result.disconnected) {
                    handleDisconnect(s)
                } else {
                    SLog.w(TAG, "${run.title}: nicht gestartet/abgebrochen: ${result.message}")
                    updateConnected { it.copy(busy = null, burn = it.burn?.copy(error = result.message)) }
                }
            }
        }
    }

    fun cancelBurn() {
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != BURN_BUSY) return
        SLog.w(TAG, "UI: Brand abbrechen")
        NativeBridge.nativeBurnCancel()
        updateConnected { it.copy(burn = it.burn?.copy(cancelRequested = true)) }
    }

    /** `busy` label while the file explorer copies a file off the disc. */
    const val EXPORT_BUSY = "Datei exportieren"

    /**
     * File explorer access to the drive (see `ui/files`). [block] gets the native handle and runs
     * on [nativeDispatcher], so it never overlaps another drive command. Refused while burning;
     * with [exclusive] (an export, minutes long) only when the drive is idle, and the drive is
     * marked [EXPORT_BUSY] meanwhile so polling and the automatic listing pause.
     */
    suspend fun <T> explorerCall(what: String, exclusive: Boolean, block: (Long) -> NativeResult<T>): NativeResult<T> {
        val s = session ?: return NativeResult.Err("Kein Laufwerk verbunden", false)
        val current = _state.value as? DriveState.Connected ?: return NativeResult.Err("Laufwerk nicht bereit", false)
        if (current.busy == BURN_BUSY || (exclusive && current.busy != null)) {
            SLog.w(TAG, "Explorer ($what) abgelehnt: beschäftigt mit ${current.busy}")
            return NativeResult.Err("Laufwerk ist beschäftigt: ${current.busy}", false)
        }
        if (exclusive) updateConnected { it.copy(busy = EXPORT_BUSY) }
        val result = withContext(nativeDispatcher) {
            if (exclusive) setSpeed(s.handle, READ_KBPS, "Explorer: $what")
            block(s.handle)
        }
        if (exclusive) updateConnected { if (it.busy == EXPORT_BUSY) it.copy(busy = null) else it }
        if (result is NativeResult.Err && result.disconnected && session === s) handleDisconnect(s)
        return result
    }

    fun dismissBurn() = updateConnected { if (it.busy == BURN_BUSY) it else it.copy(burn = null) }

    fun listDisc() {
        val s = session ?: return
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != null) return
        SLog.i(TAG, "Dateiliste der Disc wird gelesen")
        updateConnected { it.copy(busy = "Disc lesen", listingError = null) }
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val result = withContext(nativeDispatcher) {
                setSpeed(s.handle, READ_KBPS, "vor der Dateiliste")
                parseEnvelope(NativeBridge.nativeDriveListing(s.handle)) { DiscListing.from(it as JSONObject) }
            }
            if (session !== s) return@launch
            val ms = SystemClock.elapsedRealtime() - started
            when (result) {
                is NativeResult.Ok -> {
                    val l = result.value
                    SLog.i(TAG, "Dateiliste: „${l.title}“, ${l.files.size} Dateien in VIDEO_TS, ${l.warnings.size} Warnungen, $ms ms")
                    updateConnected { it.copy(busy = null, listing = l) }
                    if (l.hasVideoTs) analyze() else SLog.i(TAG, "Kein VIDEO_TS – keine IFO-Analyse")
                }
                is NativeResult.Err -> if (result.disconnected) {
                    handleDisconnect(s)
                } else {
                    SLog.w(TAG, "Dateiliste fehlgeschlagen nach $ms ms: ${result.message}")
                    // The phantom track a simulation leaves behind looks exactly like this.
                    val sim = if (result.message.startsWith("Disc nicht lesbar")) SimulationMemory.describe(app) else null
                    sim?.let { SLog.i(TAG, "Hinweis zur unlesbaren Disc: $it") }
                    updateConnected { it.copy(busy = null, listingError = result.message + (sim?.let { s -> "\n$s" } ?: "")) }
                }
            }
        }
    }

    /** IFO analysis via libdvdread: title overview with runtimes, languages, menus. */
    fun analyze() {
        val s = session ?: return
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != null) {
            SLog.w(TAG, "Analyse ignoriert: beschäftigt mit ${current.busy}")
            return
        }
        SLog.i(TAG, "Disc wird analysiert (IFO via libdvdread)")
        updateConnected { it.copy(busy = "Disc analysieren", analysisError = null) }
        scope.launch {
            val started = SystemClock.elapsedRealtime()
            val result = withContext(nativeDispatcher) { parseEnvelope(NativeBridge.nativeDriveAnalyze(s.handle)) { DiscAnalysis.from(it as JSONObject) } }
            if (session !== s) return@launch
            val ms = SystemClock.elapsedRealtime() - started
            when (result) {
                is NativeResult.Ok -> {
                    val a = result.value
                    SLog.i(TAG, "Analyse: ${a.titles.size} Titel, Haupttitel ${a.mainTitle}, ${a.menus.size} Menü-Sprachblöcke, Regionen ${a.regions}, ${a.warnings.size} Warnungen, $ms ms")
                    updateConnected { it.copy(busy = null, analysis = a) }
                }
                is NativeResult.Err -> if (result.disconnected) {
                    handleDisconnect(s)
                } else {
                    SLog.w(TAG, "Analyse fehlgeschlagen nach $ms ms: ${result.message}")
                    updateConnected { it.copy(busy = null, analysisError = result.message) }
                }
            }
        }
    }

    fun readTest() {
        val s = session ?: return
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != null) return
        SLog.i(TAG, "UI: Lesetest angefordert")
        updateConnected { it.copy(busy = "Lesetest", readTest = null) }
        scope.launch {
            SLog.i(TAG, "Strom vor Lesetest: ${PowerProbe.snapshot(app)}")
            val result = withContext(nativeDispatcher) { parseEnvelope(NativeBridge.nativeDriveReadTest(s.handle)) { ReadTestResult.from(it as JSONObject) } }
            SLog.i(TAG, "Strom nach Lesetest: ${PowerProbe.snapshot(app)}")
            if (session !== s) return@launch
            when (result) {
                is NativeResult.Ok -> updateConnected { it.copy(busy = null, readTest = result.value) }
                is NativeResult.Err -> if (result.disconnected) {
                    handleDisconnect(s)
                } else {
                    updateConnected { it.copy(busy = null, lastResult = ActionReport(false, "Lesetest fehlgeschlagen: ${result.message}", emptyList(), 0, null, false)) }
                }
            }
        }
    }

    /**
     * Prepares the inserted disc as a playback stream (listing, CSS keys, capacity) on the
     * drive's serial dispatcher. On success the drive is marked busy ("Wiedergabe") until
     * [playbackEnded]: status polling and user actions pause so they don't compete with the
     * stream's read-ahead for the drive.
     */
    suspend fun openPlaybackStream(): NativeResult<StreamInfo> {
        val s = session ?: return NativeResult.Err("Kein Laufwerk verbunden", false)
        val current = _state.value as? DriveState.Connected ?: return NativeResult.Err("Laufwerk nicht bereit", false)
        if (current.busy != null) return NativeResult.Err("Laufwerk ist beschäftigt: ${current.busy}", false)
        SLog.i(TAG, "Wiedergabe-Stream wird vorbereitet (Handle ${s.handle})")
        updateConnected { it.copy(busy = "Wiedergabe wird vorbereitet") }
        val started = SystemClock.elapsedRealtime()
        val result = withContext(nativeDispatcher) { parseEnvelope(NativeBridge.nativeStreamOpenDrive(s.handle)) { StreamInfo.from(it as JSONObject) } }
        val ms = SystemClock.elapsedRealtime() - started
        if (session !== s) return NativeResult.Err("Laufwerk wurde während der Vorbereitung getrennt", true)
        when (result) {
            is NativeResult.Ok -> {
                SLog.i(TAG, "Wiedergabe-Stream ${result.value.handle} bereit nach $ms ms: „${result.value.title}“, ${result.value.size} B, CSS-Titel ${result.value.cssTitles}")
                updateConnected { it.copy(busy = "Wiedergabe") }
            }
            is NativeResult.Err -> {
                SLog.w(TAG, "Wiedergabe-Stream fehlgeschlagen nach $ms ms: ${result.message}")
                if (result.disconnected) handleDisconnect(s) else updateConnected { it.copy(busy = null) }
            }
        }
        return result
    }

    /** The playback stream is closed; polling and actions resume. */
    fun playbackEnded(reason: String) {
        SLog.i(TAG, "Wiedergabe beendet ($reason) – Status-Abfrage läuft wieder")
        updateConnected { if (it.busy == "Wiedergabe") it.copy(busy = null) else it }
        val s = session ?: return
        scope.launch { withContext(nativeDispatcher) { setSpeed(s.handle, READ_KBPS, "nach der Wiedergabe") } }
    }

    /** Runs on [nativeDispatcher]. Never fails an operation: the drive may simply refuse. */
    private fun setSpeed(handle: Long, kbps: Int, why: String) {
        when (val r = parseEnvelope(NativeBridge.nativeDriveSetSpeed(handle, kbps)) { it.toString() }) {
            is NativeResult.Ok -> SLog.i(TAG, "Lesegeschwindigkeit $why auf $kbps kB/s: ${r.value}")
            is NativeResult.Err -> SLog.w(TAG, "Lesegeschwindigkeit $why nicht gesetzt: ${r.message}")
        }
    }

    /** The stream saw the drive vanish (ENXIO); treat like any other disconnect. */
    fun playbackLostDrive() {
        val s = session ?: return
        handleDisconnect(s)
    }

    private fun runAction(name: String, call: (Long) -> String?) {
        val s = session ?: return
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != null) {
            SLog.w(TAG, "$name ignoriert: beschäftigt mit ${current.busy}")
            return
        }
        SLog.i(TAG, "UI: $name angefordert (Status: ${current.status})")
        updateConnected { it.copy(busy = name, lastResult = null) }
        scope.launch {
            SLog.i(TAG, "Strom vor $name: ${PowerProbe.snapshot(app)}")
            val result = withContext(nativeDispatcher) { parseEnvelope(call(s.handle)) { ActionReport.from(it as JSONObject) } }
            SLog.i(TAG, "Strom nach $name: ${PowerProbe.snapshot(app)}")
            if (session !== s) return@launch
            when (result) {
                is NativeResult.Ok -> {
                    val report = result.value
                    val line = "$name: ${report.message} [${report.steps.joinToString(" | ")}]"
                    if (report.ok) SLog.i(TAG, line) else SLog.w(TAG, line)
                    if (report.disconnected) {
                        handleDisconnect(s)
                    } else {
                        updateConnected { it.copy(busy = null, lastResult = report, status = report.status ?: it.status) }
                    }
                }
                is NativeResult.Err -> if (result.disconnected) {
                    handleDisconnect(s)
                } else {
                    SLog.w(TAG, "$name: ${result.message}")
                    updateConnected {
                        it.copy(busy = null, lastResult = ActionReport(false, "$name fehlgeschlagen: ${result.message}", emptyList(), 0, null, false))
                    }
                }
            }
        }
    }

    private fun connect(device: UsbDevice) {
        if (session != null || connecting != null) {
            SLog.d(TAG, "connect(${device.deviceName}) übersprungen: Sitzung=${session?.label}, verbinde=$connecting")
            return
        }
        val label = UsbDescriptors.label(device)
        connecting = device.deviceName
        _state.value = DriveState.Connecting(label, "USB-Verbindung wird geöffnet")
        scope.launch {
            val result = withContext(nativeDispatcher) { openSession(device, label) }
            connecting = null
            when (result) {
                is OpenResult.Opened -> {
                    session = result.session
                    PowerWatch.start(app, "Laufwerk $label verbunden")
                    _powerHint.value = null
                    _state.value = DriveState.Connecting(label, "Laufwerk wird identifiziert")
                    identify(result.session)
                }
                is OpenResult.Unsupported -> _state.value = DriveState.Unsupported(label, result.reason)
                is OpenResult.Failed -> _state.value = DriveState.Failed(label, result.message)
            }
        }
    }

    /** Runs on [nativeDispatcher]. */
    private fun openSession(device: UsbDevice, label: String): OpenResult {
        val usb = usbManager ?: return OpenResult.Failed("Kein UsbManager")
        SLog.i(TAG, "=== Öffne ${UsbDescriptors.summary(device)} ===")
        SLog.i(TAG, "Strom vor dem Öffnen: ${PowerProbe.snapshot(app)}")
        SLog.i(TAG, UsbDescriptors.describe(device, hasPermission = true))
        if (!NativeBridge.isLoaded) return OpenResult.Failed("Native Bibliothek nicht geladen: ${NativeBridge.loadError}")

        val selection = when (val r = UsbDescriptors.select(UsbDescriptors.interfaces(device))) {
            is SelectionResult.Found -> r.selection
            is SelectionResult.NotFound -> {
                SLog.w(TAG, "Keine nutzbare Schnittstelle: ${r.reason}")
                return OpenResult.Unsupported(r.reason)
            }
        }
        SLog.i(TAG, "Gewählt: ${selection.iface}; IN ${selection.bulkIn}; OUT ${selection.bulkOut}")

        val connection = usb.openDevice(device)
            ?: return OpenResult.Failed("openDevice() lieferte null – Berechtigung entzogen oder Gerät schon wieder weg").also { SLog.e(TAG, it.message) }
        SLog.i(TAG, UsbDescriptors.describeRaw(connection.rawDescriptors))
        SLog.i(TAG, "Seriennummer laut Verbindung: ${runCatching { connection.serial }.getOrElse { "nicht lesbar (${it.message})" }}")

        val iface = device.getInterface(selection.iface.index)
        val claimed = connection.claimInterface(iface, true)
        SLog.i(TAG, "claimInterface(Nr. ${iface.id}, Alt ${iface.alternateSetting}, force=true) → $claimed")
        if (!claimed) {
            connection.close()
            return OpenResult.Failed("Schnittstelle ${iface.id} konnte nicht übernommen werden (claimInterface fehlgeschlagen)")
        }
        val altSettings = UsbDescriptors.interfaces(device).count { it.id == selection.iface.id }
        if (altSettings > 1 || iface.alternateSetting != 0) {
            val ok = connection.setInterface(iface)
            SLog.i(TAG, "setInterface(Nr. ${iface.id}, Alt ${iface.alternateSetting}) bei $altSettings Alternativen → $ok")
        }

        val fd = connection.fileDescriptor
        SLog.i(TAG, "usbfs-Dateideskriptor $fd geht an Rust")
        val opened = parseEnvelope(
            NativeBridge.nativeDriveOpen(
                fd, iface.id, selection.bulkIn.address, selection.bulkOut.address,
                selection.bulkIn.maxPacketSize, selection.bulkOut.maxPacketSize, label,
            ),
        ) { (it as JSONObject).getLong("handle") }
        return when (opened) {
            is NativeResult.Ok -> {
                SLog.i(TAG, "Sitzung offen: Handle ${opened.value}")
                OpenResult.Opened(Session(device, label, connection, iface, opened.value))
            }
            is NativeResult.Err -> {
                SLog.e(TAG, "nativeDriveOpen fehlgeschlagen: ${opened.message}")
                connection.releaseInterface(iface)
                connection.close()
                OpenResult.Failed(opened.message)
            }
        }
    }

    private suspend fun identify(s: Session) {
        val result = withContext(nativeDispatcher) {
            parseEnvelope(NativeBridge.nativeDriveIdentify(s.handle)) { DriveInfo.from(it as JSONObject) }
        }
        if (session !== s) return
        when (result) {
            is NativeResult.Ok -> {
                SLog.i(TAG, "Identifiziert: ${result.value.title} (${result.value.revision}), Mechanik ${result.value.mechanism}")
                if (result.value.peripheralType != 5) {
                    SLog.w(TAG, "${s.label} ist kein CD/DVD-Laufwerk (Gerätetyp ${result.value.peripheralType}) – übergehe es und suche weiter")
                    notOptical += s.device.deviceName
                    closeSession("kein optisches Laufwerk")
                    scan("nächster Kandidat")
                    return
                }
                _state.value = DriveState.Connected(s.label, result.value)
                updatePolling()
            }
            is NativeResult.Err -> if (result.disconnected) {
                handleDisconnect(s)
            } else {
                SLog.w(TAG, "Identifikation fehlgeschlagen: ${result.message}")
                _state.value = DriveState.Failed(s.label, "Identifikation fehlgeschlagen: ${result.message}")
            }
        }
    }

    private fun updatePolling(observed: Boolean = _state.subscriptionCount.value > 0) {
        val shouldPoll = observed && session != null && _state.value is DriveState.Connected
        if (shouldPoll && pollJob?.isActive != true) {
            SLog.d(TAG, "Status-Abfrage startet (alle $POLL_INTERVAL_MS ms)")
            pollJob = scope.launch {
                while (isActive) {
                    pollOnce()
                    delay(POLL_INTERVAL_MS)
                }
            }
        } else if (!shouldPoll && pollJob != null) {
            SLog.d(TAG, "Status-Abfrage pausiert")
            pollJob?.cancel()
            pollJob = null
        }
    }

    private suspend fun pollOnce() {
        val s = session ?: return
        val current = _state.value as? DriveState.Connected ?: return
        if (current.busy != null) return
        val result = withContext(nativeDispatcher) {
            parseEnvelope(NativeBridge.nativeDriveStatus(s.handle)) { DriveStatus.from(it as JSONObject) }
        }
        if (session !== s) return
        when (result) {
            is NativeResult.Ok -> {
                if (pollErrors > 0) SLog.i(TAG, "Status-Abfrage wieder ok nach $pollErrors Fehler(n)")
                pollErrors = 0
                val status = result.value
                val discReady = status.ready && status.medium == Medium.PRESENT
                updateConnected {
                    if (discReady || (it.listing == null && it.listingError == null && it.readTest == null && it.analysis == null && it.analysisError == null)) {
                        it.copy(status = status, statusError = null)
                    } else {
                        SLog.i(TAG, "Disc nicht mehr bereit (${status.readiness}) – Dateiliste und Analyse verworfen")
                        it.copy(status = status, statusError = null, listing = null, listingError = null, readTest = null, analysis = null, analysisError = null)
                    }
                }
                val now = _state.value as? DriveState.Connected
                if (discReady && now != null && now.busy == null && now.listing == null && now.listingError == null) {
                    SLog.i(TAG, "Disc bereit (${status.profileName}) – lese Dateiliste automatisch")
                    listDisc()
                }
            }
            is NativeResult.Err -> if (result.disconnected) {
                handleDisconnect(s)
            } else {
                pollErrors++
                if (pollErrors <= 3 || pollErrors % 30 == 0) SLog.w(TAG, "Status-Abfrage fehlgeschlagen ($pollErrors×): ${result.message}")
                updateConnected { it.copy(statusError = result.message) }
            }
        }
    }

    private fun onDetached(device: UsbDevice?) {
        val s = session
        if (s != null && (device == null || device.deviceName == s.device.deviceName)) {
            _powerHint.value = PowerWatch.onDisconnect(app, "USB-Broadcast „abgezogen“")
            closeSession("Gerät abgezogen")
        }
        permissionAskedFor = null
        scan("abgezogen")
    }

    private fun handleDisconnect(s: Session) {
        SLog.w(TAG, "Laufwerk ${s.label} antwortet nicht mehr (getrennt)")
        if (session === s) {
            _powerHint.value = PowerWatch.onDisconnect(app, "Kommando meldet ENODEV")
            closeSession("Verbindung verloren")
        }
        scan("Verbindung verloren")
    }

    private fun closeSession(reason: String) {
        val s = session ?: return
        session = null
        pollJob?.cancel()
        pollJob = null
        pollErrors = 0
        val seconds = (SystemClock.elapsedRealtime() - s.openedAt) / 1000
        SLog.i(TAG, "Schließe Sitzung mit ${s.label} nach $seconds s: $reason")
        PowerWatch.stop(reason)
        _state.value = DriveState.NoDevice
        scope.launch(nativeDispatcher) {
            NativeBridge.nativeDriveClose(s.handle)
            runCatching { s.connection.releaseInterface(s.iface) }.onFailure { SLog.w(TAG, "releaseInterface: ${it.message}") }
            s.connection.close()
            SLog.i(TAG, "Sitzung geschlossen (Handle ${s.handle})")
        }
    }

    private fun updateConnected(transform: (DriveState.Connected) -> DriveState.Connected) {
        _state.update { if (it is DriveState.Connected) transform(it) else it }
    }
}

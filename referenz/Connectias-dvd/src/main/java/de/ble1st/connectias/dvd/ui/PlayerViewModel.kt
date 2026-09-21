package de.ble1st.connectias.dvd.ui

import android.app.Application
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbManager
import android.os.ParcelFileDescriptor
import androidx.core.content.ContextCompat
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import de.ble1st.connectias.dvd.core.DvdBlockPump
import de.ble1st.connectias.dvd.core.DvdNativeBridge
import de.ble1st.connectias.dvd.core.DvdTitleInfo
import de.ble1st.connectias.dvd.core.NativeSectorSource
import de.ble1st.connectias.dvd.core.NativeTitleKeySource
import de.ble1st.connectias.dvd.core.readTitleDurationsSeconds
import de.ble1st.connectias.dvd.css.CssAuthenticatedSectorSource
import de.ble1st.connectias.dvd.css.CssTitleKeyProvider
import de.ble1st.connectias.dvd.player.VlcController
import de.ble1st.connectias.dvd.usb.SectorCache
import de.ble1st.connectias.dvd.usb.UsbMassStorageDevice
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.videolan.libvlc.MediaPlayer
import org.videolan.libvlc.interfaces.IMedia
import org.videolan.libvlc.util.VLCVideoLayout
import timber.log.Timber

private const val ACTION_USB_PERMISSION = "de.ble1st.connectias.dvd.PLAYER_USB_PERMISSION"

/** Sentinel raw stream id for "subtitles explicitly disabled" — no real DVD sub-stream id is negative. */
private const val SUBTITLES_OFF_ID = -1

private val OFF_TRACK = DvdTrackUi(id = SUBTITLES_OFF_ID, label = "Aus", language = null)

/** The in-screen status log is a debugging aid, not a transcript — an hour of playback shouldn't grow it without bound. */
private const val MAX_STATUS_LINES = 200

private val LANGUAGE_NAMES = mapOf(
    "de" to "Deutsch", "en" to "Englisch", "fr" to "Französisch", "es" to "Spanisch",
    "it" to "Italienisch", "nl" to "Niederländisch", "ja" to "Japanisch", "zh" to "Chinesisch",
    "pt" to "Portugiesisch", "ru" to "Russisch", "ko" to "Koreanisch", "sv" to "Schwedisch",
    "no" to "Norwegisch", "da" to "Dänisch", "fi" to "Finnisch", "pl" to "Polnisch",
    "tr" to "Türkisch", "ar" to "Arabisch", "cs" to "Tschechisch", "hu" to "Ungarisch",
)

private fun languageDisplayName(code: String?): String = code?.let { LANGUAGE_NAMES[it] ?: it.uppercase() } ?: "Unbekannt"

/** H:MM:SS / M:SS, for status-log lines about a jump target. */
private fun formatPosition(seconds: Double): String {
    val total = seconds.toInt().coerceAtLeast(0)
    return if (total >= 3600) "%d:%02d:%02d".format(total / 3600, (total % 3600) / 60, total % 60)
    else "%d:%02d".format(total / 60, total % 60)
}

enum class PlayerMode { LOADING, TITLE_PICKER, PLAYING }

/**
 * An audio/subtitle track as shown in the UI. [id] is the raw MPEG-PS sub-stream id (same as
 * [de.ble1st.connectias.dvd.core.DvdAudioTrack.streamId]/[de.ble1st.connectias.dvd.core.DvdSubtitleTrack.streamId])
 * — selecting a track sets [DvdBlockPump.selectedAudioStreamId]/[DvdBlockPump.selectedSpuStreamId]
 * directly, no libVLC track-id matching involved (see [PlayerViewModel.applyTrackSelection] for why).
 * [language] (if known) is what persists the user's choice across title/chapter switches, not [id].
 */
data class DvdTrackUi(val id: Int, val label: String, val language: String?)

data class PlayerUiState(
    val mode: PlayerMode = PlayerMode.LOADING,
    val isPlaying: Boolean = false,
    val errorMessage: String? = null,
    val titleString: String? = null,
    val titles: List<DvdTitleInfo> = emptyList(),
    val currentTitle: Int? = null,
    val audioTracks: List<DvdTrackUi> = emptyList(),
    val currentAudioTrack: Int = -1,
    val subtitleTracks: List<DvdTrackUi> = emptyList(),
    val currentSubtitleTrack: Int = SUBTITLES_OFF_ID,
    val statusLines: List<String> = emptyList(),
    /**
     * True from a seek/chapter jump until libVLC reports it is playing again — the whole byte
     * stream is rebuilt in between (see [PlayerViewModel.navigateAndRestartStream]), so the picture
     * is frozen on the last pre-jump frame for a moment and the UI should say so rather than look
     * like nothing happened.
     */
    val isBuffering: Boolean = false,
    /** Seconds, from [DvdBlockPump]'s throttled position sampling — see [PlayerViewModel.startPlayback]. */
    val currentPositionSeconds: Double = 0.0,
    /** From the title's own IFO-parsed duration (see [DvdTitleInfo.durationSeconds]); null hides the seek bar. */
    val totalDurationSeconds: Double? = null,
)

/**
 * Own title/chapter picker in place of the disc's authored on-screen menu (still-frame highlight
 * navigation turned out to be slow and fragile over a USB-OTG optical drive — see
 * connectias-dvd-architecture memory). Every title on the disc is listed directly (see
 * [DvdNativeBridge.listTitles]), including bonus-feature titles a real menu might otherwise gate
 * behind its own buttons.
 */
class PlayerViewModel(application: Application) : AndroidViewModel(application) {

    private val usbManager = application.getSystemService(Context.USB_SERVICE) as UsbManager
    private val _uiState = MutableStateFlow(PlayerUiState())
    val uiState: StateFlow<PlayerUiState> = _uiState.asStateFlow()

    private val vlcController = VlcController(application)

    // Session-scoped: opened once per disc, survive across title switches.
    private var connection: UsbDeviceConnection? = null
    private var sectorSource: CssAuthenticatedSectorSource? = null
    private var sectorCache: SectorCache? = null
    private var bridge: DvdNativeBridge? = null

    // Playback-scoped: torn down and recreated on every title switch, seek and chapter jump.
    private var pump: DvdBlockPump? = null
    private var pipeReadEnd: ParcelFileDescriptor? = null
    private var pipeWriteEnd: ParcelFileDescriptor? = null

    /**
     * Serializes title start / seek / chapter jump / teardown — each one tears the stream down and
     * rebuilds it, and two of those overlapping would put two pump threads on one `dvdnav_t` or
     * close the session out from under a running navigation.
     *
     * A plain lock rather than a coroutine `Mutex` on purpose: [stopPlayback]/[onCleared] are called
     * from Compose's `onDispose` on the main thread and cannot suspend, and blocking the main thread
     * on a coroutine mutex whose holder needs the main dispatcher to resume would deadlock outright.
     * Everything guarded here is short and does no disc I/O.
     */
    private val navigationLock = ReentrantLock()

    /**
     * Set while a stream teardown is in flight. Closing the pipe's write end makes libVLC hit EOF
     * and fire `EndReached`, which for a seek/chapter jump/title switch means "we pulled the rug",
     * not "the title is over" — the event handler must not report the end of playback for it.
     * Cleared again when libVLC reports the rebuilt stream is playing.
     */
    @Volatile private var streamRestartInProgress = false

    // The user's chosen language survives title/chapter switches even though the raw stream ids
    // resolved from it don't (a new title/PGC can use a different physical slot for the same
    // language) — see applyTrackSelection. "off" = subtitles explicitly disabled; null = no
    // explicit choice yet, follow the default (first audio track / subtitles off).
    private var preferredAudioLanguage: String? = null
    private var preferredSubtitleLanguage: String? = null

    private val permissionReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != ACTION_USB_PERMISSION) return
            val device = intent.getParcelableExtra(UsbManager.EXTRA_DEVICE, UsbDevice::class.java)
            val granted = intent.getBooleanExtra(UsbManager.EXTRA_PERMISSION_GRANTED, false)
            if (granted && device != null) {
                appendStatus("USB-Berechtigung erteilt")
                openDiscAndListTitles(device)
            } else {
                _uiState.value = _uiState.value.copy(mode = PlayerMode.TITLE_PICKER, errorMessage = "USB-Berechtigung verweigert")
            }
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

    /** Every call must be able to (re-)request USB permission itself — grants don't reliably survive an unplug/replug. */
    fun start(device: UsbDevice) {
        preferredAudioLanguage = null
        preferredSubtitleLanguage = null
        _uiState.value = PlayerUiState(mode = PlayerMode.LOADING)
        if (usbManager.hasPermission(device)) {
            openDiscAndListTitles(device)
            return
        }
        appendStatus("Fordere USB-Berechtigung an …")
        val app = getApplication<Application>()
        val intent = Intent(ACTION_USB_PERMISSION).setPackage(app.packageName)
        val pendingIntent = PendingIntent.getBroadcast(app, 0, intent, PendingIntent.FLAG_MUTABLE)
        usbManager.requestPermission(device, pendingIntent)
    }

    private fun openDiscAndListTitles(device: UsbDevice) {
        viewModelScope.launch {
            val titles = withContext(Dispatchers.IO) { setUpDiscSession(device) }
            _uiState.value = _uiState.value.copy(
                mode = PlayerMode.TITLE_PICKER,
                titles = titles.orEmpty(),
                errorMessage = if (titles == null) "Disc konnte nicht geöffnet werden (siehe Logcat)" else null,
            )
        }
    }

    private fun setUpDiscSession(device: UsbDevice): List<DvdTitleInfo>? {
        appendStatus("Öffne USB-Gerät …")
        val conn = usbManager.openDevice(device)
        if (conn == null) {
            Timber.e("Player: openDevice() fehlgeschlagen")
            appendStatus("Fehler: Öffnen des USB-Geräts fehlgeschlagen")
            return null
        }
        connection = conn

        val massStorage = UsbMassStorageDevice.open(conn, device)
        if (massStorage == null) {
            Timber.e("Player: Kein Mass-Storage-Interface gefunden")
            appendStatus("Fehler: Kein Mass-Storage-Interface gefunden")
            conn.close()
            connection = null
            return null
        }
        appendStatus("Mass-Storage-Interface bereit")

        val lastLba = massStorage.readCapacity()?.first?.toInt() ?: Int.MAX_VALUE

        appendStatus("CSS-AUTHENTICATE-Handshake …")
        val source = CssAuthenticatedSectorSource(massStorage)
        sectorSource = source
        if (source.session != null) {
            appendStatus("CSS-Authentifizierung erfolgreich (AGID=${source.session?.agid})")
        } else {
            Timber.w("Player: CSS-Authentifizierung zunächst fehlgeschlagen — ein Retry beim ersten Sektor-Read kann das noch beheben")
            appendStatus("CSS-Authentifizierung zunächst fehlgeschlagen — Retry beim ersten Sektor-Read")
        }

        val cache = SectorCache(lastLba) { lba, count -> source.readSectors(lba, count) }
        sectorCache = cache

        // Title keys come straight from the authenticated drive (fast + reliable) instead of
        // libdvdcss's slow statistical crack — via the patched libdvdcss title-key hook.
        val titleKeyProvider = CssTitleKeyProvider(massStorage)

        appendStatus("Öffne dvdnav-Stream (Title-Keys vom Laufwerk) …")
        val nativeBridge = DvdNativeBridge(
            NativeSectorSource { lba, count -> cache.readSectors(lba, count) },
            NativeTitleKeySource { lba -> titleKeyProvider.titleKey(lba) },
        )
        val openStart = System.currentTimeMillis()
        if (!nativeBridge.open()) {
            Timber.e("Player: dvdnav_open_stream() fehlgeschlagen")
            appendStatus("Fehler: dvdnav_open_stream() fehlgeschlagen")
            tearDownSession()
            return null
        }
        bridge = nativeBridge
        val openSeconds = (System.currentTimeMillis() - openStart) / 1000.0
        val discTitle = nativeBridge.getTitleString()
        _uiState.value = _uiState.value.copy(titleString = discTitle)
        appendStatus("dvdnav geöffnet in %.1f s – Disc-Titel: %s".format(openSeconds, discTitle))
        appendStatus(cache.statsLine())
        cache.logStats()

        val titles = nativeBridge.listTitles()
        appendStatus("${titles.size} Titel auf der Disc gefunden")

        // Own IFO parsing (see readTitleDurationsSeconds kdoc for why not dvdnav_describe_title_chapters)
        // — never touches dvdnav_t, so a parse miss here just means no duration shown, not a crash.
        val durations = readTitleDurationsSeconds { lba, count -> cache.readSectors(lba, count) }
        return titles.map { it.copy(durationSeconds = durations[it.title]) }
    }

    /** Starts (or switches to) [title]/[part] — always called from the title picker. */
    fun playTitle(title: Int, part: Int = 1) {
        _uiState.value = _uiState.value.copy(mode = PlayerMode.LOADING)
        val duration = uiState.value.titles.find { it.title == title }?.durationSeconds
        viewModelScope.launch {
            val ok = withContext(Dispatchers.IO) { navigationLock.withLock { startPlayback(title, part) } }
            _uiState.value = _uiState.value.copy(
                mode = if (ok) PlayerMode.PLAYING else PlayerMode.TITLE_PICKER,
                isPlaying = ok,
                isBuffering = ok,
                currentTitle = if (ok) title else null,
                currentPositionSeconds = 0.0,
                totalDurationSeconds = if (ok) duration else null,
                errorMessage = if (ok) null else "Wiedergabe konnte nicht gestartet werden (siehe Logcat)",
            )
        }
    }

    private fun startPlayback(title: Int, part: Int): Boolean {
        val nativeBridge = bridge ?: return false
        if (!tearDownPlaybackOnly()) return false

        if (!nativeBridge.partPlay(title, part)) {
            Timber.e("Player: dvdnav_part_play(%d, %d) fehlgeschlagen", title, part)
            appendStatus("Konnte Titel $title nicht starten (siehe Logcat)")
            return false
        }
        appendStatus("Titel $title, Kapitel $part gestartet")
        beginPlaybackStream(nativeBridge, verbose = true)
        return true
    }

    /**
     * Builds a fresh pipe + [DvdBlockPump] + libVLC `Media` around wherever dvdnav currently stands,
     * and starts playing. Must only be called with no pump thread alive (dvdnav isn't thread-safe)
     * and after whatever navigation the caller wanted has already happened.
     *
     * Rebuilding all three on every jump — rather than keeping one long-lived stream and navigating
     * inside it — is deliberate, and is what makes a seek as fast as picking that spot from the
     * title picker: libVLC's `:file-caching` buffer (see [VlcController]) otherwise still holds
     * seconds of pre-jump content that it plays out before the jump becomes visible, its input clock
     * only re-references itself on stream-time gaps > 60s (`src/input/clock.c`), and dvdnav's own
     * `DVDNAV_HOP_CHANNEL` discontinuity signal — which VLC's native DVD module turns into an
     * `ES_OUT_RESET_PCR` — has no way through a plain byte pipe.
     */
    private fun beginPlaybackStream(nativeBridge: DvdNativeBridge, verbose: Boolean) {
        val pipe = ParcelFileDescriptor.createPipe()
        pipeReadEnd = pipe[0]
        pipeWriteEnd = pipe[1]

        val newPump = DvdBlockPump(
            nativeBridge,
            ParcelFileDescriptor.AutoCloseOutputStream(pipe[1]),
            // A new title/PGC or a mid-playback audio/SPU stream change can change which raw
            // stream ids exist — re-resolve the user's chosen *language* against the current list.
            // Fires on the pump thread itself, so touching dvdnav here (getAudioTracks/etc.) is safe.
            onDomainEvent = { applyTrackSelection() },
            onPosition = { seconds -> _uiState.value = _uiState.value.copy(currentPositionSeconds = seconds) },
        )
        pump = newPump
        // Safe here even though it touches dvdnav (getAudioTracks/getSubtitleTracks): the pump
        // thread hasn't started yet, so nothing else can be calling dvdnav_get_next_block()
        // concurrently. Must run before newPump.start() so selection is in place before the first
        // sector is even considered for forwarding.
        applyTrackSelection()
        newPump.start()

        vlcController.setEventListener(mediaPlayerEventListener)
        vlcController.playFromPipe(pipe[0])
        if (verbose) appendStatus("Block-Pump gestartet, libVLC: warte auf ersten Block …")
    }

    /**
     * Runs one dvdnav navigation call ([navigate], e.g. `dvdnav_time_search`) with the pump stopped,
     * then rebuilds the stream around the new position — see [beginPlaybackStream] for why the
     * rebuild is the point, and [DvdBlockPump] for why navigating from inside a running pump was
     * dropped.
     *
     * A failed [navigate] is *not* a failure here: those calls all bail out before jumping, so
     * dvdnav is still exactly where it was and the stream is rebuilt anyway rather than leaving the
     * user with a torn-down pipe and no picture. Returns whether a stream is running afterwards —
     * false only when we couldn't safely touch dvdnav at all.
     */
    private fun navigateAndRestartStream(description: String, navigate: (DvdNativeBridge) -> Boolean): Boolean {
        val nativeBridge = bridge ?: return false
        // Read before the teardown nulls it out; @Volatile, so reading it while the pump still runs is fine.
        val wasInStillFrame = pump?.isInStillFrame == true
        if (!tearDownPlaybackOnly()) {
            appendStatus("$description: Pump-Thread reagiert nicht, Navigation abgebrochen")
            return false
        }
        // dvdnav_time_search() refuses outright while a still frame is active ("Cannot seek in a
        // still frame", libdvdnav searching.c), so clear it first — but only when we really are in
        // one: an unnecessary still_skip() on top of an unrelated VM transition is what took the
        // whole device down once (see connectias-dvd-architecture memory). Chapter search clears
        // the flag itself (searching.c sets position_current.still = 0), so this is really only
        // load-bearing for seeks.
        if (wasInStillFrame) nativeBridge.stillSkip()

        if (!navigate(nativeBridge)) {
            Timber.w("Player: %s fehlgeschlagen", description)
            appendStatus("$description fehlgeschlagen")
        }
        beginPlaybackStream(nativeBridge, verbose = false)
        return true
    }

    /** Serializes navigation against title switches/teardown and keeps the UI in its "rebuilding" state meanwhile. */
    private fun runNavigation(description: String, navigate: (DvdNativeBridge) -> Boolean) {
        if (uiState.value.mode != PlayerMode.PLAYING) return
        _uiState.value = _uiState.value.copy(isBuffering = true)
        viewModelScope.launch {
            val streamRunning = withContext(Dispatchers.IO) {
                navigationLock.withLock { navigateAndRestartStream(description, navigate) }
            }
            // Normally libVLC's Playing event clears this once the picture is actually back; if no
            // stream came up at all, nothing would ever clear it and the spinner would stick.
            if (!streamRunning) _uiState.value = _uiState.value.copy(isBuffering = false)
        }
    }

    private val mediaPlayerEventListener = MediaPlayer.EventListener { event ->
        when (event.type) {
            MediaPlayer.Event.Playing -> {
                streamRestartInProgress = false
                // isPlaying tracks reality, not intent: a rebuilt stream always comes up playing,
                // so a seek made while paused resumes rather than silently lying about the state.
                _uiState.value = _uiState.value.copy(isPlaying = true, isBuffering = false)
            }
            MediaPlayer.Event.EndReached -> {
                // Every teardown closes the pipe's write end, which libVLC sees as EOF — during a
                // seek/chapter jump/title switch that is us, not the end of the title.
                if (!streamRestartInProgress) {
                    appendStatus("libVLC: Ende erreicht")
                    _uiState.value = _uiState.value.copy(isPlaying = false, isBuffering = false)
                }
            }
            MediaPlayer.Event.EncounteredError -> {
                appendStatus("libVLC: Fehler bei der Wiedergabe")
                _uiState.value = _uiState.value.copy(isPlaying = false, isBuffering = false)
            }
            // The sector filter controls which single audio/SPU stream libVLC can even
            // *discover* (see applyTrackSelection), but discovering isn't the same as
            // decoding: subtitles default to off regardless, and a mid-playback audio switch
            // makes a *new* ES appear without libVLC deciding on its own to switch its active
            // decode selection away from the old, now-silent one. So: whatever id just
            // appeared is — by construction, since the filter never forwards more than one
            // stream of each kind at a time — exactly the one we want selected right now.
            MediaPlayer.Event.ESAdded -> when (event.esChangedType) {
                IMedia.Track.Type.Audio -> vlcController.setAudioTrack(event.esChangedID)
                IMedia.Track.Type.Text -> vlcController.setSubtitleTrack(event.esChangedID)
            }
            else -> Unit
        }
    }

    /**
     * Reads the disc's IFO-declared audio/subtitle tracks — real language names, straight from
     * dvdnav, no libVLC involved — and resolves [preferredAudioLanguage]/[preferredSubtitleLanguage]
     * to the matching raw stream id, which it writes directly to [DvdBlockPump.selectedAudioStreamId]/
     * [DvdBlockPump.selectedSpuStreamId]. This is what keeps the user's chosen language selected
     * across chapter/title switches instead of reverting to whatever plays by default.
     *
     * Deliberately does *not* try to correlate these with libVLC's own track list/ids: three
     * attempts at that (raw-byte match, then position match) both turned out wrong on a real
     * device — libVLC's generic PS demuxer's track-id scheme isn't reliably predictable from
     * source reading (see connectias-dvd-architecture memory for the full story). Instead,
     * `DvdBlockPump` filters the MPEG-PS byte stream itself before it ever reaches libVLC (see
     * [de.ble1st.connectias.dvd.core.PsSectorFilter]), so libVLC only ever discovers the one
     * audio/SPU stream we already let through — no id correlation needed on that side at all.
     */
    private fun applyTrackSelection() {
        val nativeBridge = bridge ?: return
        val audioTracks = nativeBridge.getAudioTracks()
        val subtitleTracks = nativeBridge.getSubtitleTracks()

        val audioStreamId = preferredAudioLanguage?.let { lang -> audioTracks.find { it.language == lang }?.streamId }
            ?: audioTracks.firstOrNull()?.streamId
            ?: SUBTITLES_OFF_ID
        val subtitleStreamId = when {
            preferredSubtitleLanguage == "off" -> SUBTITLES_OFF_ID
            preferredSubtitleLanguage != null -> subtitleTracks.find { it.language == preferredSubtitleLanguage }?.streamId ?: SUBTITLES_OFF_ID
            else -> SUBTITLES_OFF_ID // no explicit choice yet -> subtitles off by default
        }

        pump?.selectedAudioStreamId = audioStreamId
        pump?.selectedSpuStreamId = subtitleStreamId
        // Turning subtitles off just makes the filter stop forwarding new SPU packets — it doesn't
        // clear whatever's already drawn on screen, since that needs an actual "clear" command
        // from the stream we're now withholding. Force it via libVLC directly instead of waiting.
        if (subtitleStreamId == SUBTITLES_OFF_ID) vlcController.setSubtitleTrack(SUBTITLES_OFF_ID)

        _uiState.value = _uiState.value.copy(
            audioTracks = audioTracks.map { track ->
                DvdTrackUi(id = track.streamId, label = "${languageDisplayName(track.language)} (${track.channels} Kan.)", language = track.language)
            },
            currentAudioTrack = audioStreamId,
            subtitleTracks = listOf(OFF_TRACK) + subtitleTracks.map { track ->
                val label = if (track.forced) "${languageDisplayName(track.language)} (Forced)" else languageDisplayName(track.language)
                DvdTrackUi(id = track.streamId, label = label, language = track.language)
            },
            currentSubtitleTrack = subtitleStreamId,
        )
    }

    private fun appendStatus(line: String) {
        _uiState.value = _uiState.value.copy(statusLines = (_uiState.value.statusLines + line).takeLast(MAX_STATUS_LINES))
    }

    fun attachVideo(videoLayout: VLCVideoLayout) = vlcController.attach(videoLayout)
    fun detachVideo() = vlcController.detach()

    fun togglePlayPause() {
        if (vlcController.isPlaying) vlcController.pause() else vlcController.play()
        _uiState.value = _uiState.value.copy(isPlaying = vlcController.isPlaying)
    }

    /**
     * Pauses/resumes without touching dvdnav or the pump: pausing libVLC simply stops it draining
     * the pipe, the pipe fills, and the pump blocks in its `write()` — no data is lost and nothing
     * needs to be torn down. Used to stop playback (and the USB reads behind it) while the app is
     * in the background, see `PlayerScreen`.
     */
    fun setPaused(paused: Boolean) {
        if (uiState.value.mode != PlayerMode.PLAYING) return
        if (paused && vlcController.isPlaying) vlcController.pause() else if (!paused && !vlcController.isPlaying) vlcController.play()
        _uiState.value = _uiState.value.copy(isPlaying = vlcController.isPlaying)
    }

    /** [id] is the raw MPEG-PS sub-stream id (see [DvdTrackUi]) — written straight to the pump's filter, no libVLC call needed. */
    fun selectAudioTrack(id: Int) {
        preferredAudioLanguage = uiState.value.audioTracks.find { it.id == id }?.language
        pump?.selectedAudioStreamId = id
        _uiState.value = _uiState.value.copy(currentAudioTrack = id)
    }

    fun selectSubtitleTrack(id: Int) {
        preferredSubtitleLanguage = if (id == SUBTITLES_OFF_ID) "off" else uiState.value.subtitleTracks.find { it.id == id }?.language
        pump?.selectedSpuStreamId = id
        // Stops new SPU packets, but doesn't clear whatever's already drawn — force it directly
        // (see applyTrackSelection). A switch to a *different* language relies on ESAdded instead,
        // same as audio, since the old subtitle's own next display-clear command would otherwise
        // never arrive once we stop forwarding its stream.
        if (id == SUBTITLES_OFF_ID) vlcController.setSubtitleTrack(SUBTITLES_OFF_ID)
        _uiState.value = _uiState.value.copy(currentSubtitleTrack = id)
    }

    fun nextChapter() = runNavigation("Nächstes Kapitel") { it.chapterSearch(forward = true) }
    fun previousChapter() = runNavigation("Vorheriges Kapitel") { it.chapterSearch(forward = false) }

    /**
     * Seeks to [seconds] within the current title via `dvdnav_time_search()`, then rebuilds the
     * byte stream around the new position (see [navigateAndRestartStream]) — not a libVLC seek: the
     * pipe libVLC reads from is non-seekable (see `player/VlcController`), dvdnav owns all
     * positioning. Deliberately does not touch [preferredAudioLanguage]/[preferredSubtitleLanguage]
     * or [DvdBlockPump.selectedAudioStreamId]/[DvdBlockPump.selectedSpuStreamId] — a seek within
     * the same title/PGC doesn't change which raw stream ids exist, so the currently selected
     * language stays selected exactly as it was before the seek, and the rebuilt stream's
     * `ESAdded` re-selects it on libVLC's side.
     */
    fun seekTo(seconds: Double) {
        val ticks = (seconds * 90000.0).toLong().coerceAtLeast(0)
        // Show the target right away: the rebuilt stream's first position sample is a moment off,
        // and without this the slider thumb would visibly snap back to the pre-seek position first.
        _uiState.value = _uiState.value.copy(currentPositionSeconds = seconds)
        runNavigation("Sprung auf ${formatPosition(seconds)}") { it.timeSearch(ticks) }
    }

    /** Stops the current title's playback and returns to the title picker — disc session (USB/CSS/dvdnav) stays open, so switching to another title/bonus feature doesn't need a fresh USB-permission round trip. */
    fun backToTitles() {
        viewModelScope.launch {
            withContext(Dispatchers.IO) { navigationLock.withLock { tearDownPlaybackOnly() } }
            _uiState.value = _uiState.value.copy(
                mode = PlayerMode.TITLE_PICKER,
                isPlaying = false,
                isBuffering = false,
                currentTitle = null,
                currentPositionSeconds = 0.0,
                totalDurationSeconds = null,
            )
        }
    }

    fun stopPlayback() {
        vlcController.stop()
        // Only release dvdnav/USB once the pump thread is provably gone — dvdnav_close() racing a
        // live dvdnav_get_next_block() would be a native crash, so a leaked session (this branch
        // should not be reachable now that the teardown closes the pipe fd) is the lesser evil.
        if (tearDownPlaybackOnly()) tearDownSession() else Timber.e("Player: Session bleibt offen, Pump-Thread lebt noch")
        _uiState.value = PlayerUiState()
    }

    /**
     * Stops the pump and closes the pipe. Returns whether the pump thread is provably gone — the
     * caller **must not** touch [DvdNativeBridge] on a `false`, because a surviving pump thread is
     * still calling `dvdnav_get_next_block()` and racing that with any other dvdnav call is what
     * has hard-crashed the test device before.
     *
     * Order matters: the pump spends most of its life blocked in a pipe `write()` (that blocking
     * *is* the flow control), and neither the `running` flag nor an interrupt gets it out of there
     * — closing the write-end fd does, by making the write fail. So signal first, close the fds,
     * and only then join. Closing the write end is also what gives libVLC its EOF; our read-end
     * copy can go at the same time, since libVLC's `fd://` access module dups the descriptor.
     */
    private fun tearDownPlaybackOnly(): Boolean {
        val stopping = pump ?: return true
        streamRestartInProgress = true
        stopping.requestStop()
        pipeWriteEnd?.close()
        pipeWriteEnd = null
        pipeReadEnd?.close()
        pipeReadEnd = null
        if (!stopping.awaitExit()) {
            // Deliberately keep the reference: a thread we can't account for must not be forgotten,
            // or the next beginPlaybackStream() would put a *second* one on the same dvdnav_t.
            Timber.e("Player: Block-Pump-Thread nicht beendet — dvdnav wird nicht angefasst")
            return false
        }
        pump = null
        return true
    }

    private fun tearDownSession() {
        bridge?.close()
        bridge = null
        sectorCache?.logStats()
        sectorCache = null
        sectorSource?.close()
        sectorSource = null
        connection?.close()
        connection = null
    }

    override fun onCleared() {
        super.onCleared()
        getApplication<Application>().unregisterReceiver(permissionReceiver)
        vlcController.release()
        if (tearDownPlaybackOnly()) tearDownSession() else Timber.e("Player: Session bleibt offen, Pump-Thread lebt noch")
    }
}

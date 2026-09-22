package de.ble1st.silberling.player

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.view.KeyEvent
import androidx.core.content.ContextCompat
import android.os.SystemClock
import android.system.Os
import android.view.MotionEvent
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import androidx.core.view.isVisible
import de.ble1st.silberling.NativeBridge
import de.ble1st.silberling.log.MemoryReport
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.DriveState
import de.ble1st.silberling.usb.IsoManager
import de.ble1st.silberling.usb.NativeResult
import de.ble1st.silberling.usb.StreamInfo
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.videolan.libvlc.LibVLC
import org.videolan.libvlc.Media
import org.videolan.libvlc.MediaPlayer
import org.videolan.libvlc.interfaces.IMedia
import org.videolan.libvlc.util.VLCVideoLayout
import java.util.Locale

enum class PlaybackSource(val label: String) { DRIVE("Disc im Laufwerk"), ISO("ISO-Datei") }

enum class Phase { IDLE, OPENING, PLAYING, ERROR }

/** A selectable entry; [id] is VLC 4's string track id, or [OFF] for "disable this type". */
data class Track(val id: String, val name: String) {
    companion object {
        const val OFF = ""
    }
}

data class ChapterInfo(val index: Int, val name: String, val offsetMs: Long, val durationMs: Long)

/** UI-level player flags shared with the scaffold and the activity (bottom bar, PiP, keys). */
object PlayerUi {
    /** Video fills the screen, system bars hidden, overlay controls. */
    val fullscreen = MutableStateFlow(false)
    /** The activity is in picture-in-picture: show nothing but the video. */
    val pip = MutableStateFlow(false)
    /** Incremented to ask the scaffold to switch to the player tab (notification tap). */
    val openPlayer = MutableStateFlow(0)
}

data class PlaybackState(
    val phase: Phase = Phase.IDLE,
    val source: PlaybackSource? = null,
    val step: String? = null,
    val error: String? = null,
    val discTitle: String = "",
    val paused: Boolean = false,
    val videoVisible: Boolean = false,
    val timeMs: Long = 0,
    val lengthMs: Long = 0,
    val title: Int = -1,
    val titles: List<String> = emptyList(),
    val inMenu: Boolean = false,
    val chapter: Int = -1,
    val chapters: Int = 0,
    val audio: List<Track> = emptyList(),
    val audioId: String = Track.OFF,
    val spu: List<Track> = emptyList(),
    val spuId: String = Track.OFF,
    val videoSize: String? = null,
    val stats: String? = null,
    val chapterList: List<ChapterInfo> = emptyList(),
    /** Saved position for this disc, offered until accepted or dismissed. */
    val resume: ResumePoint? = null,
    val resumeTitleName: String? = null,
    /** Sectors the disc would not give up, delivered as silence/blocks instead (Phase 6.3). */
    val lostSectors: Long = 0,
)

/**
 * Plays a disc (drive or ISO) with libVLC: Rust stream → [DiscProxyFd] → `Media(fd)` with the
 * dvdnav demux forced, so VLC runs the real DVD menus (highlights, buttons, remote-control
 * navigation). Owns the one [LibVLC] instance and at most one [MediaPlayer].
 */
object PlaybackManager {
    private const val TAG = "player"
    private const val VLC_TAG = "vlc"
    private const val VLC_MOUSE_LEFT = 0

    private lateinit var app: Application
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    /** VLC's stop()/release() join its threads and can block for seconds on a slow read. */
    @OptIn(ExperimentalCoroutinesApi::class)
    private val vlcDispatcher = Dispatchers.IO.limitedParallelism(1)

    private val _state = MutableStateFlow(PlaybackState())
    val state: StateFlow<PlaybackState> = _state.asStateFlow()

    private var libVlc: LibVLC? = null
    private var player: MediaPlayer? = null
    private var proxy: DiscProxyFd? = null
    private var stream: StreamInfo? = null
    private var layout: VLCVideoLayout? = null
    private var statsJob: Job? = null
    /** Increments per play()/stop(); an open that finishes after a stop is discarded. */
    private var generation = 0
    private var startedAt = 0L
    private var lastTimeLog = 0L
    private var touchCount = 0
    private lateinit var prefs: PlayerPrefs
    val preferences: PlayerPrefs get() = prefs
    private var discKey: String? = null
    /** Accepted resume point, applied once VLC is in that title and knows its length. */
    private var pendingResume: ResumePoint? = null
    private var pendingResumeSince = 0L
    /** Title chosen in the title overview; applied as soon as VLC knows the title list. */
    private var pendingTitle: Int? = null
    private var pendingTitleSince = 0L
    private var pendingTitleRequested = false
    private var statsTicks = 0
    private var focusRequest: AudioFocusRequest? = null
    private var resumeOnFocusGain = false
    private var noisyRegistered = false
    private val noisyReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) {
                SLog.i(TAG, "Kopfhörer/Bluetooth-Audio getrennt (BECOMING_NOISY) → Pause")
                pause()
            }
        }
    }
    private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
        when (change) {
            AudioManager.AUDIOFOCUS_LOSS -> {
                SLog.i(TAG, "Audio-Fokus verloren (dauerhaft) → Pause")
                resumeOnFocusGain = false
                pause()
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                resumeOnFocusGain = player?.isPlaying == true
                SLog.i(TAG, "Audio-Fokus kurz verloren → Pause (weiter danach: $resumeOnFocusGain)")
                pause()
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> SLog.i(TAG, "Audio-Fokus: leiser stellen erbeten – ignoriert")
            AudioManager.AUDIOFOCUS_GAIN -> {
                SLog.i(TAG, "Audio-Fokus zurück (weiter: $resumeOnFocusGain)")
                if (resumeOnFocusGain) resume()
                resumeOnFocusGain = false
            }
        }
    }

    fun init(application: Application) {
        app = application
        prefs = PlayerPrefs(application)
        scope.launch {
            DriveManager.state.collect { s ->
                if (_state.value.source == PlaybackSource.DRIVE && _state.value.phase != Phase.IDLE && _state.value.phase != Phase.ERROR && s !is DriveState.Connected) {
                    SLog.w(TAG, "Laufwerk nicht mehr verbunden (${s::class.simpleName}) – Wiedergabe endet")
                    stop("Laufwerk getrennt", error = "Laufwerk wurde getrennt")
                }
            }
        }
    }

    private fun vlc(): LibVLC = libVlc ?: run {
        // Must be set before libdvdcss is loaded/initialised inside libVLC: its diagnostics go
        // to stderr, which the log system captures into the session log.
        Os.setenv("DVDCSS_VERBOSE", "2", true)
        Os.setenv("DVDCSS_CACHE", "off", true)
        // libdvdread otherwise runs initAllCSSKeys() on open: libdvdcss scans up to 2000 blocks
        // of every VOB for scrambled sectors (we already cleared them) → ≈20 s before the menu
        // on the first device test. With this, only VOBs actually opened are scanned, once each.
        Os.setenv("DVDREAD_NOKEYS", "1", true)
        SLog.i(TAG, "DVDCSS_VERBOSE=2, DVDCSS_CACHE=off, DVDREAD_NOKEYS=1 gesetzt")
        val started = SystemClock.elapsedRealtime()
        val options = mutableListOf("-vv", "--dvdnav-menu", "--no-sub-autodetect-file")
        LibVLC(app, options).also {
            SLog.i(TAG, "LibVLC ${LibVLC.version()} (${LibVLC.changeset()}, ${LibVLC.compiler()}) erzeugt in ${SystemClock.elapsedRealtime() - started} ms, Optionen $options")
            libVlc = it
        }
    }

    /** [startTitle]: TT_SRPT number from the title overview (= VLC title index); null = disc start / menu. */
    fun play(source: PlaybackSource, startTitle: Int? = null) {
        val current = _state.value
        if (current.phase == Phase.OPENING || current.phase == Phase.PLAYING) {
            SLog.w(TAG, "UI: Abspielen ignoriert – Phase ${current.phase}")
            return
        }
        if (!NativeBridge.isLoaded) {
            _state.value = PlaybackState(phase = Phase.ERROR, source = source, error = "Native Bibliothek nicht geladen")
            return
        }
        SLog.i(TAG, "UI: Abspielen von ${source.label}" + (startTitle?.let { ", direkt Titel $it" } ?: ""))
        pendingTitle = startTitle
        pendingTitleSince = SystemClock.elapsedRealtime()
        pendingTitleRequested = false
        _state.value = PlaybackState(phase = Phase.OPENING, source = source, step = "Disc vorbereiten (Dateiliste, CSS-Schlüssel) …")
        startedAt = SystemClock.elapsedRealtime()
        val gen = ++generation
        scope.launch {
            // Not cancellable: the native open runs to completion anyway; a stale result is closed.
            val opened = when (source) {
                PlaybackSource.DRIVE -> DriveManager.openPlaybackStream()
                PlaybackSource.ISO -> IsoManager.openPlaybackStream()
            }
            if (gen != generation) {
                SLog.i(TAG, "Öffnen wurde abgebrochen – verwerfe Ergebnis")
                if (opened is NativeResult.Ok) {
                    NativeBridge.nativeStreamClose(opened.value.handle)
                    if (source == PlaybackSource.DRIVE) DriveManager.playbackEnded("Öffnen abgebrochen")
                }
                return@launch
            }
            when (opened) {
                is NativeResult.Err -> {
                    SLog.w(TAG, "Stream nicht zu öffnen: ${opened.message}")
                    _state.update { it.copy(phase = Phase.ERROR, step = null, error = opened.message) }
                }
                is NativeResult.Ok -> startVlc(source, opened.value)
            }
        }
    }

    private fun startVlc(source: PlaybackSource, info: StreamInfo) {
        stream = info
        SLog.i(TAG, "Stream ${info.handle}: „${info.title}“, ${info.size} B, CSS-Titel ${info.cssTitles}, vorbereitet in ${SystemClock.elapsedRealtime() - startedAt} ms")
        _state.update { it.copy(step = "VLC startet …", discTitle = info.title) }
        val px = try {
            DiscProxyFd(
                app, info.handle, info.size, info.title,
                onDisconnected = { scope.launch { onStreamLostDrive() } },
                onClosed = { scope.launch { if (source == PlaybackSource.DRIVE) DriveManager.playbackEnded("Stream ${info.handle} geschlossen") } },
            )
        } catch (e: Exception) {
            SLog.e(TAG, "openProxyFileDescriptor fehlgeschlagen", e)
            NativeBridge.nativeStreamClose(info.handle)
            if (source == PlaybackSource.DRIVE) DriveManager.playbackEnded("Proxy-fd fehlgeschlagen")
            _state.update { it.copy(phase = Phase.ERROR, step = null, error = "Proxy-Dateideskriptor: ${e.message}") }
            return
        }
        proxy = px
        try {
            val lib = vlc()
            val mp = MediaPlayer(lib)
            mp.setEventListener(::onEvent)
            val media = Media(lib, px.pfd.fileDescriptor)
            // Force the dvdnav demux (VLC's "dvd" shortcut): the fd is a raw disc image, and
            // only dvdnav gives menus. Caching: the drive needs up to seconds after a seek.
            // Language preferences go to dvdnav's player registers (dvdnav_*_language_select);
            // the disc's own programming then picks streams and menus accordingly.
            val options = mutableListOf(":demux=dvd", ":file-caching=3000", ":disc-caching=3000")
            prefs.menuLanguage.takeIf { it.isNotEmpty() }?.let { options += ":menu-language=$it" }
            prefs.audioLanguage.takeIf { it.isNotEmpty() }?.let { options += ":audio-language=$it" }
            prefs.subtitleLanguage.takeIf { it.isNotEmpty() }?.let { options += ":sub-language=$it" }
            options.forEach { media.addOption(it); SLog.d(TAG, "Media-Option $it") }
            mp.media = media
            media.release()
            player = mp
            layout?.let { attach(mp, it) } ?: SLog.w(TAG, "Noch keine Video-Fläche – Wiedergabe startet ohne Bild")
            mp.play()
            SLog.i(TAG, "MediaPlayer.play() für fd ${px.pfd.fd} aufgerufen")
            val key = "${info.title}|${info.size}"
            discKey = key
            val saved = prefs.resume(key).takeIf { pendingTitle == null }
            SLog.i(TAG, "Disc-Schlüssel „$key“, gespeicherter Punkt: $saved" + (pendingTitle?.let { " (nicht angeboten: Titel $it direkt gewählt)" } ?: ""))
            _state.update { it.copy(phase = Phase.PLAYING, step = null, resume = saved) }
            startStats()
            PlaybackService.start(app)
            requestFocus()
            registerNoisy()
        } catch (e: Exception) {
            SLog.e(TAG, "VLC-Start fehlgeschlagen", e)
            stop("VLC-Start fehlgeschlagen", error = "VLC: ${e.message}")
        }
    }

    private fun onStreamLostDrive() {
        SLog.w(TAG, "Stream meldet: Laufwerk weg (ENXIO)")
        stop("Laufwerk antwortet nicht mehr", error = "Laufwerk wurde getrennt")
        DriveManager.playbackLostDrive()
    }

    fun stop(reason: String = "UI: Stopp", error: String? = null) {
        saveResumePoint("Stopp")
        generation++
        statsJob?.cancel()
        statsJob = null
        val mp = player
        val px = proxy
        player = null
        proxy = null
        stream = null
        discKey = null
        pendingResume = null
        pendingTitle = null
        val src = _state.value.source
        SLog.i(TAG, "Wiedergabe stoppen: $reason (Player ${mp != null}, Proxy ${px != null}, lief ${(SystemClock.elapsedRealtime() - startedAt) / 1000} s)")
        _state.value = PlaybackState(phase = if (error != null) Phase.ERROR else Phase.IDLE, source = src, error = error)
        if (mp == null && px == null) return
        PlaybackService.stop(app)
        abandonFocus()
        unregisterNoisy()
        scope.launch {
            withContext(vlcDispatcher) {
                val t = SystemClock.elapsedRealtime()
                mp?.let {
                    it.setEventListener(null)
                    it.stop()
                    SLog.d(TAG, "MediaPlayer.stop() nach ${SystemClock.elapsedRealtime() - t} ms")
                }
            }
            mp?.let {
                if (layout != null) it.detachViews()
                it.release()
            }
            px?.close()
            SLog.i(TAG, "Wiedergabe gestoppt")
        }
    }

    // --- Video surface ------------------------------------------------------------------------

    fun attachLayout(v: VLCVideoLayout) {
        SLog.d(TAG, "Video-Fläche verfügbar (${v.width}×${v.height})")
        layout = v
        player?.let {
            attach(it, v)
            it.setVideoTrackEnabled(true)
            SLog.i(TAG, "Videospur wieder aktiv")
        }
    }

    /**
     * The video surface goes away (other tab, app in background) but playback continues with
     * sound only, as the VLC app does: the video track is disabled so the vout isn't left
     * without a surface, and re-enabled in [attachLayout].
     */
    fun detachLayout(v: VLCVideoLayout) {
        if (layout !== v) return
        layout = null
        val mp = player ?: return SLog.d(TAG, "Video-Fläche verschwindet (keine Wiedergabe)")
        SLog.i(TAG, "Video-Fläche verschwindet – Wiedergabe läuft ohne Bild weiter")
        mp.setVideoTrackEnabled(false)
        mp.detachViews()
    }

    private fun attach(mp: MediaPlayer, v: VLCVideoLayout) {
        mp.attachViews(v, null, true, false)
        mp.videoScale = MediaPlayer.ScaleType.SURFACE_BEST_FIT
        SLog.i(TAG, "attachViews (Untertitel-/Menü-Overlay-Fläche an, SurfaceView), Skalierung BEST_FIT, Layout ${v.width}×${v.height}")
    }

    // --- Controls -----------------------------------------------------------------------------

    fun navigate(direction: Int, name: String) {
        val mp = player ?: return
        SLog.i(TAG, "UI: Navigation $name (Titel ${_state.value.title}, Menü ${_state.value.inMenu})")
        mp.navigate(direction)
    }

    fun menu() {
        val mp = player ?: return
        SLog.i(TAG, "UI: Hauptmenü (setTitle(0) → dvdnav_menu_call Root)")
        mp.title = 0
    }

    fun togglePause() {
        val mp = player ?: return
        if (mp.isPlaying) pause() else resume()
    }

    fun pause() {
        val mp = player ?: return
        if (!mp.isPlaying) return
        SLog.i(TAG, "Pause (Zeit ${mp.time} ms)")
        mp.pause()
        saveResumePoint("Pause")
    }

    fun resume() {
        val mp = player ?: return
        if (mp.isPlaying) return
        SLog.i(TAG, "Weiter (Zeit ${mp.time} ms)")
        requestFocus()
        mp.play()
    }

    /** Relative seek within the current title; not in menus (dvdnav would leave the menu). */
    fun jump(deltaMs: Long) {
        val mp = player ?: return
        if (_state.value.inMenu) return SLog.d(TAG, "Springen ${deltaMs / 1000} s im Menü ignoriert")
        val len = mp.length
        val target = (mp.time + deltaMs).coerceIn(0, if (len > 0) len - 1000 else Long.MAX_VALUE)
        SLog.i(TAG, "Springen ${if (deltaMs > 0) "+" else ""}${deltaMs / 1000} s: ${mp.time} → $target ms")
        mp.setTime(target, false)
        _state.update { it.copy(timeMs = target) }
    }

    fun seekTo(ms: Long) {
        val mp = player ?: return
        if (_state.value.inMenu) return SLog.d(TAG, "Suchen im Menü ignoriert")
        SLog.i(TAG, "Suchen: ${mp.time} → $ms ms (Länge ${mp.length})")
        mp.setTime(ms.coerceAtLeast(0), false)
        _state.update { it.copy(timeMs = ms) }
    }

    fun setChapter(index: Int) {
        val mp = player ?: return
        SLog.i(TAG, "UI: Kapitel ${index + 1} (${_state.value.chapterList.getOrNull(index)?.name})")
        mp.chapter = index
    }

    fun acceptResume() {
        val mp = player ?: return
        val r = _state.value.resume ?: return
        SLog.i(TAG, "UI: Fortsetzen → Titel ${r.title}, ${r.timeMs} ms (Kapitel ${r.chapter + 1})")
        pendingResume = r
        pendingResumeSince = SystemClock.elapsedRealtime()
        _state.update { it.copy(resume = null) }
        if (mp.title == r.title) applyPendingResume() else mp.title = r.title
    }

    fun dismissResume() {
        SLog.i(TAG, "UI: Fortsetzen verworfen")
        _state.update { it.copy(resume = null) }
    }

    private fun applyPendingResume() {
        val mp = player ?: return
        val r = pendingResume ?: return
        if (mp.title != r.title || mp.length <= 0) {
            if (SystemClock.elapsedRealtime() - pendingResumeSince > 15_000) {
                SLog.w(TAG, "Fortsetzen aufgegeben: Titel ${mp.title} statt ${r.title}, Länge ${mp.length}")
                pendingResume = null
            }
            return
        }
        pendingResume = null
        SLog.i(TAG, "Fortsetzen: Titel ${r.title} erreicht (Länge ${mp.length} ms) → setTime(${r.timeMs})")
        mp.setTime(r.timeMs, false)
    }

    /**
     * Phase 6.4: write the position right now, from outside — when the activity stops, when the
     * drive vanishes, before anything that might be the last thing this process does. VLC's
     * MediaPlayer is only safe to ask from the main thread, which is where all callers sit.
     */
    fun saveResumeNow(why: String) = saveResumePoint(why)

    private fun saveResumePoint(why: String) {
        val key = discKey ?: return
        val mp = player ?: return
        val s = _state.value
        val time = runCatching { mp.time }.getOrDefault(-1)
        val len = runCatching { mp.length }.getOrDefault(-1)
        if (s.inMenu || s.title < 1 || time < 0 || pendingResume != null) return
        // „Kurz vor Ende“ sind die letzten 2 Minuten, bei kurzen Titeln nur das letzte Zehntel –
        // sonst gilt ein 75-Sekunden-Bonustitel von der ersten Sekunde an als fast zu Ende.
        if (len > 0 && time > len - minOf(120_000L, len / 10)) {
            if (prefs.clearResume(key)) SLog.i(TAG, "Fortsetzen ($why): kurz vor Ende von Titel ${s.title} – Punkt gelöscht")
            return
        }
        if (time < 30_000) return
        prefs.saveResume(key, ResumePoint(s.title, time, s.chapter, System.currentTimeMillis()))
        SLog.i(TAG, "Fortsetzen-Punkt ($why): Titel ${s.title}, $time ms, Kapitel ${s.chapter + 1}")
    }

    /** Hardware keys (remote, keyboard, gamepad). Returns true when consumed. */
    fun onKey(keyCode: Int): Boolean {
        if (player == null || _state.value.phase != Phase.PLAYING) return false
        val inMenu = _state.value.inMenu
        val handled = when (keyCode) {
            KeyEvent.KEYCODE_DPAD_UP -> inMenu.also { if (it) navigate(MediaPlayer.Navigate.Up, "Hoch (Taste)") }
            KeyEvent.KEYCODE_DPAD_DOWN -> inMenu.also { if (it) navigate(MediaPlayer.Navigate.Down, "Runter (Taste)") }
            KeyEvent.KEYCODE_DPAD_LEFT -> true.also { if (inMenu) navigate(MediaPlayer.Navigate.Left, "Links (Taste)") else jump(-10_000) }
            KeyEvent.KEYCODE_DPAD_RIGHT -> true.also { if (inMenu) navigate(MediaPlayer.Navigate.Right, "Rechts (Taste)") else jump(10_000) }
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER, KeyEvent.KEYCODE_BUTTON_A ->
                true.also { if (inMenu) navigate(MediaPlayer.Navigate.Activate, "OK (Taste)") else togglePause() }
            KeyEvent.KEYCODE_SPACE, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, KeyEvent.KEYCODE_HEADSETHOOK -> true.also { togglePause() }
            KeyEvent.KEYCODE_MEDIA_PLAY -> true.also { resume() }
            KeyEvent.KEYCODE_MEDIA_PAUSE -> true.also { pause() }
            KeyEvent.KEYCODE_MEDIA_NEXT, KeyEvent.KEYCODE_PAGE_DOWN -> true.also { chapter(1) }
            KeyEvent.KEYCODE_MEDIA_PREVIOUS, KeyEvent.KEYCODE_PAGE_UP -> true.also { chapter(-1) }
            KeyEvent.KEYCODE_MEDIA_FAST_FORWARD -> true.also { jump(30_000) }
            KeyEvent.KEYCODE_MEDIA_REWIND -> true.also { jump(-10_000) }
            KeyEvent.KEYCODE_MENU, KeyEvent.KEYCODE_M, KeyEvent.KEYCODE_BUTTON_START, KeyEvent.KEYCODE_MEDIA_TOP_MENU -> true.also { menu() }
            KeyEvent.KEYCODE_MEDIA_STOP -> true.also { stop("Taste Stopp") }
            else -> false
        }
        SLog.d(TAG, "Taste ${KeyEvent.keyCodeToString(keyCode)} → ${if (handled) "verarbeitet" else "durchgereicht"} (Menü $inMenu)")
        return handled
    }

    /** Picture-in-picture makes sense only while a film is visibly playing on the player screen. */
    fun canEnterPip(): Boolean {
        val s = _state.value
        return player != null && layout != null && s.phase == Phase.PLAYING && s.videoVisible && !s.paused
    }

    private fun requestFocus() {
        val am = app.getSystemService(AudioManager::class.java)
        val req = focusRequest ?: AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build())
            .setOnAudioFocusChangeListener(focusListener)
            .setWillPauseWhenDucked(false)
            .build()
            .also { focusRequest = it }
        val r = am.requestAudioFocus(req)
        SLog.i(TAG, "Audio-Fokus angefordert → ${if (r == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) "erteilt" else "Code $r"}")
    }

    private fun abandonFocus() {
        focusRequest?.let { app.getSystemService(AudioManager::class.java).abandonAudioFocusRequest(it) }
        focusRequest = null
        resumeOnFocusGain = false
    }

    private fun registerNoisy() {
        if (noisyRegistered) return
        ContextCompat.registerReceiver(app, noisyReceiver, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY), ContextCompat.RECEIVER_NOT_EXPORTED)
        noisyRegistered = true
    }

    private fun unregisterNoisy() {
        if (!noisyRegistered) return
        runCatching { app.unregisterReceiver(noisyReceiver) }
        noisyRegistered = false
    }

    fun chapter(delta: Int) {
        val mp = player ?: return
        SLog.i(TAG, "UI: Kapitel ${if (delta > 0) "vor" else "zurück"} (aktuell ${mp.chapter})")
        if (delta > 0) mp.nextChapter() else mp.previousChapter()
    }

    fun selectTitle(index: Int) {
        val mp = player ?: return
        SLog.i(TAG, "UI: Titel $index (${_state.value.titles.getOrNull(index)})")
        mp.title = index
    }

    fun selectAudio(id: String) = selectTrack(IMedia.Track.Type.Audio, id, "Tonspur")

    fun selectSpu(id: String) = selectTrack(IMedia.Track.Type.Text, id, "Untertitel")

    private fun selectTrack(type: Int, id: String, what: String) {
        val mp = player ?: return
        if (id == Track.OFF) {
            mp.unselectTrackType(type)
            SLog.i(TAG, "UI: $what aus")
        } else {
            val ok = mp.selectTrack(id)
            SLog.i(TAG, "UI: $what $id → $ok")
        }
        refreshTracks()
    }

    /** Touch on the video layout, [e] in layout coordinates. Tap = move + press + release. */
    fun touch(v: VLCVideoLayout, e: MotionEvent): Boolean {
        val mp = player ?: return false
        val action = when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> MotionEvent.ACTION_DOWN
            MotionEvent.ACTION_UP -> MotionEvent.ACTION_UP
            MotionEvent.ACTION_MOVE -> MotionEvent.ACTION_MOVE
            else -> return false
        }
        val surface = findVideoSurface(v)
        val layoutLoc = IntArray(2).also { v.getLocationOnScreen(it) }
        val surfLoc = IntArray(2).also { surface?.getLocationOnScreen(it) }
        val sx = e.x + layoutLoc[0] - surfLoc[0]
        val sy = e.y + layoutLoc[1] - surfLoc[1]
        val sw = surface?.width ?: v.width
        val sh = surface?.height ?: v.height
        // Window (surface) pixels: VLC's vout converts them to video coordinates itself using
        // its own placement (letterbox, aspect) before dvdnav_mouse_select/_activate.
        val x = Math.round(sx)
        val y = Math.round(sy)
        val log = action != MotionEvent.ACTION_MOVE || touchCount % 10 == 0
        touchCount++
        if (log) {
            SLog.i(
                TAG,
                "Touch ${actionName(action)}: Layout (${fmt(e.x)}, ${fmt(e.y)}) von ${v.width}×${v.height}, " +
                    "Surface bei (${surfLoc[0] - layoutLoc[0]}, ${surfLoc[1] - layoutLoc[1]}) ${sw}×$sh → VLC ($x, $y), Menü ${_state.value.inMenu}",
            )
        }
        // Button value goes to VLC unconverted (vlc_mouse: 0 = LEFT, 1 = CENTER). Only LEFT
        // release fires "mouse-clicked" → dvdnav_mouse_activate; the first device test sent 1 and
        // taps only ever highlighted (via mouse-moved), never activated.
        if (action == MotionEvent.ACTION_DOWN) mp.vlcVout.sendMouseEvent(MotionEvent.ACTION_MOVE, VLC_MOUSE_LEFT, x, y)
        mp.vlcVout.sendMouseEvent(action, VLC_MOUSE_LEFT, x, y)
        return true
    }

    private fun findVideoSurface(v: View): SurfaceView? {
        if (v is SurfaceView && v.isVisible) return v
        if (v is ViewGroup) for (i in 0 until v.childCount) findVideoSurface(v.getChildAt(i))?.let { return it }
        return null
    }

    private fun actionName(a: Int) = when (a) {
        MotionEvent.ACTION_DOWN -> "DOWN"
        MotionEvent.ACTION_UP -> "UP"
        else -> "MOVE"
    }

    // --- Events and state ---------------------------------------------------------------------

    private fun onEvent(e: MediaPlayer.Event) {
        val mp = player ?: return
        when (e.type) {
            MediaPlayer.Event.TimeChanged -> {
                _state.update { it.copy(timeMs = e.timeChanged) }
                val now = SystemClock.elapsedRealtime()
                if (now - lastTimeLog >= 10_000) {
                    lastTimeLog = now
                    SLog.d(VLC_TAG, "Zeit ${e.timeChanged} ms / ${mp.length} ms, Titel ${mp.title}, Kapitel ${mp.chapter}")
                }
                return
            }
            MediaPlayer.Event.PositionChanged -> return
            MediaPlayer.Event.Buffering -> {
                if (e.buffering == 0f || e.buffering >= 100f) SLog.d(VLC_TAG, "Puffer ${e.buffering} %")
                return
            }
            MediaPlayer.Event.Opening -> SLog.i(VLC_TAG, "Ereignis Opening (nach ${SystemClock.elapsedRealtime() - startedAt} ms)")
            MediaPlayer.Event.Playing -> {
                SLog.i(VLC_TAG, "Ereignis Playing (nach ${SystemClock.elapsedRealtime() - startedAt} ms)")
                _state.update { it.copy(paused = false) }
            }
            MediaPlayer.Event.Paused -> {
                SLog.i(VLC_TAG, "Ereignis Paused")
                _state.update { it.copy(paused = true) }
            }
            MediaPlayer.Event.Stopped -> SLog.i(VLC_TAG, "Ereignis Stopped")
            MediaPlayer.Event.EndReached -> {
                SLog.i(VLC_TAG, "Ereignis EndReached")
                discKey?.let { prefs.clearResume(it) }
                discKey = null
                stop("Ende erreicht")
                return
            }
            MediaPlayer.Event.EncounteredError -> {
                SLog.e(VLC_TAG, "Ereignis EncounteredError – Details im VLC-Log (logcat) davor")
                stop("VLC-Fehler", error = "VLC konnte die Disc nicht abspielen (Details im Log)")
                return
            }
            MediaPlayer.Event.Vout -> {
                SLog.i(VLC_TAG, "Ereignis Vout: ${e.voutCount} Video-Ausgabe(n)")
                _state.update { it.copy(videoVisible = e.voutCount > 0) }
            }
            MediaPlayer.Event.LengthChanged -> SLog.i(VLC_TAG, "Ereignis LengthChanged: ${e.lengthChanged} ms")
            MediaPlayer.Event.SeekableChanged -> SLog.i(VLC_TAG, "Ereignis SeekableChanged: ${e.seekable}")
            MediaPlayer.Event.PausableChanged -> SLog.i(VLC_TAG, "Ereignis PausableChanged: ${e.pausable}")
            MediaPlayer.Event.ESAdded, MediaPlayer.Event.ESDeleted, MediaPlayer.Event.ESSelected -> {
                val kind = when (e.type) {
                    MediaPlayer.Event.ESAdded -> "ESAdded"
                    MediaPlayer.Event.ESDeleted -> "ESDeleted"
                    else -> "ESSelected"
                }
                SLog.d(VLC_TAG, "Ereignis $kind: Typ ${esType(e.esChangedType)}, ID ${e.esChangedID}")
                refreshTracks()
            }
            else -> SLog.d(VLC_TAG, "Ereignis 0x${Integer.toHexString(e.type)}")
        }
        refreshNav()
    }

    private fun esType(t: Int) = when (t) {
        0 -> "Audio"
        1 -> "Video"
        2 -> "Untertitel"
        else -> t.toString()
    }

    private fun refreshNav() {
        val mp = player ?: return
        val titles = mp.titles
        val title = mp.title
        val inMenu = titles?.getOrNull(title)?.isMenu == true
        val chapters = if (title >= 0) mp.getChapters(title)?.size ?: 0 else 0
        val names = titles?.mapIndexed { i, t -> t.name?.takeIf { it.isNotBlank() } ?: if (t.isMenu) "Menü" else "Titel $i" } ?: emptyList()
        val old = _state.value
        val chapterList = if (old.title == title && old.chapters == chapters && old.chapterList.size == chapters) {
            old.chapterList
        } else {
            (if (title >= 0) mp.getChapters(title) else null)?.mapIndexed { i, c ->
                ChapterInfo(i, c.name?.takeIf { it.isNotBlank() } ?: "Kapitel ${i + 1}", c.timeOffset, c.duration)
            } ?: emptyList()
        }
        val resumeName = old.resume?.let { r -> names.getOrNull(r.title) }
        if (old.title != title || old.titles != names || old.inMenu != inMenu || old.chapters != chapters) {
            SLog.i(TAG, "Navigation: Titel $title/${names.size} (${names.getOrNull(title)}), Menü $inMenu, Kapitel ${mp.chapter}/$chapters, Länge ${mp.length} ms")
            if (old.titles != names) {
                titles?.forEachIndexed { i, t -> SLog.d(TAG, "  Titel $i: „${t.name}“ ${t.duration} ms, Menü ${t.isMenu}, interaktiv ${t.isInteractive}") }
            }
        }
        _state.update {
            it.copy(title = title, titles = names, inMenu = inMenu, chapter = mp.chapter, chapters = chapters, lengthMs = mp.length, chapterList = chapterList, resumeTitleName = resumeName)
        }
        if (pendingResume != null) applyPendingResume()
        pendingTitle?.let { applyPendingTitle(mp, it, names.size) }
    }

    private fun applyPendingTitle(mp: MediaPlayer, wanted: Int, known: Int) {
        when {
            mp.title == wanted -> {
                SLog.i(TAG, "Direktstart: Titel $wanted läuft (Länge ${mp.length} ms)")
                pendingTitle = null
            }
            SystemClock.elapsedRealtime() - pendingTitleSince > 15_000 -> {
                SLog.w(TAG, "Direktstart aufgegeben: Titel $wanted, VLC steht nach 15 s auf Titel ${mp.title} ($known Titel bekannt, Sprung angefordert: $pendingTitleRequested)")
                pendingTitle = null
            }
            !pendingTitleRequested && known > wanted -> {
                SLog.i(TAG, "Direktstart: VLC kennt $known Titel, springe von Titel ${mp.title} zu Titel $wanted")
                pendingTitleRequested = true
                mp.title = wanted
            }
        }
    }

    private fun refreshTracks() {
        val mp = player ?: return
        fun tracks(type: Int) = mp.getTracks(type)?.map { t ->
            Track(t.id, listOfNotNull(t.name?.takeIf { it.isNotBlank() } ?: t.id, t.language?.takeIf { it.isNotBlank() }?.let { "[$it]" }, t.codec).joinToString(" "))
        } ?: emptyList()
        fun selected(type: Int) = runCatching { mp.getSelectedTrack(type)?.id }.getOrNull() ?: Track.OFF
        val audio = listOf(Track(Track.OFF, "Aus")) + tracks(IMedia.Track.Type.Audio)
        val spu = listOf(Track(Track.OFF, "Aus")) + tracks(IMedia.Track.Type.Text)
        val audioId = selected(IMedia.Track.Type.Audio)
        val spuId = selected(IMedia.Track.Type.Text)
        val vt = runCatching { mp.getSelectedTrack(IMedia.Track.Type.Video) as? IMedia.VideoTrack }.getOrNull()
        val video = vt?.let { "${it.width}×${it.height}, SAR ${it.sarNum}:${it.sarDen}, ${if (it.frameRateDen > 0) String.format(Locale.GERMANY, "%.2f", it.frameRateNum.toDouble() / it.frameRateDen) else "?"} fps" }
        val old = _state.value
        if (old.audio != audio || old.spu != spu || old.videoSize != video || old.audioId != audioId || old.spuId != spuId) {
            SLog.i(TAG, "Spuren: Video $video; Ton „$audioId“ von $audio; Untertitel „$spuId“ von $spu")
        }
        _state.update { it.copy(audio = audio, audioId = audioId, spu = spu, spuId = spuId, videoSize = video) }
    }

    private fun startStats() {
        statsJob?.cancel()
        statsJob = scope.launch {
            while (isActive) {
                delay(1000)
                val handle = stream?.handle ?: break
                val json = withContext(Dispatchers.IO) { NativeBridge.nativeStreamStats(handle) }
                val line = runCatching {
                    val v = JSONObject(json ?: return@runCatching null).optJSONObject("value") ?: return@runCatching null
                    val css = v.optJSONObject("css")
                    val seconds = (SystemClock.elapsedRealtime() - startedAt) / 1000.0
                    buildString {
                        append(String.format(Locale.GERMANY, "%.1f MiB gelesen (Ø %.2f MiB/s)", v.optLong("bytes") / 1048576.0, v.optLong("bytes") / 1048576.0 / seconds))
                        append(" · Vorrat ${v.optInt("ahead_blocks")} Blöcke")
                        append(" · ${v.optLong("stalls")} Wartezeiten (max ${v.optDouble("max_stall_ms").toLong()} ms)")
                        if (css != null && css.optLong("descrambled") > 0) append(" · CSS ${css.optLong("descrambled")} entschl.")
                        if (css != null && css.optLong("no_key") > 0) append(", ${css.optLong("no_key")} ohne Schlüssel")
                        if (v.optLong("zero_filled_sectors") > 0) append(" · ${v.optLong("zero_filled_sectors")} unlesbar")
                    }
                }.getOrNull()
                val lost = runCatching {
                    JSONObject(json ?: return@runCatching 0L).optJSONObject("value")?.optJSONObject("bad")?.optLong("total") ?: 0L
                }.getOrDefault(0L)
                _state.update { it.copy(stats = line, lostSectors = lost) }
                refreshNav()
                statsTicks++
                if (statsTicks % 10 == 0) saveResumePoint("periodisch")
                // Phase 6.6: the block cache, VLC's decoders and the surfaces all sit in native
                // memory, so a long film is the case where a leak would show up.
                if (statsTicks % 30 == 0) {
                    MemoryReport.log(app, "Wiedergabe läuft seit $statsTicks s")
                    // onTrimMemory no longer reports pressure reliably (deprecated since API 34),
                    // so we ask the system ourselves and give the block cache back in time.
                    if (MemoryReport.underPressure(app) && NativeBridge.isLoaded) {
                        SLog.w(TAG, "System meldet Speichernot – Blockcache wird verkleinert")
                        withContext(Dispatchers.IO) {
                            runCatching { NativeBridge.nativeStreamTrim(4, "Speichernot während der Wiedergabe") }
                                .onFailure { SLog.w(TAG, "nativeStreamTrim fehlgeschlagen: ${it.message}") }
                        }
                    }
                }
            }
        }
    }

    private fun fmt(v: Float) = String.format(Locale.US, "%.0f", v)
}

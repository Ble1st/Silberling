package de.ble1st.connectias.dvd.core

/** Called synchronously from native code (JNI) on whatever thread drives [DvdNativeBridge]. */
internal fun interface NativeSectorSource {
    fun readSectors(lba: Int, count: Int): ByteArray?
}

/**
 * Called synchronously from the patched libdvdcss (via JNI) whenever it needs a CSS title key.
 * Returns the 5-byte final title key for the title at [lba] (all zeros = unencrypted title), or
 * null to let libdvdcss fall back to its statistical crack.
 */
internal fun interface NativeTitleKeySource {
    fun getTitleKey(lba: Int): ByteArray?
}

/** Timber/Log priority-style dvdnav block events (see dvdnav_events.h). */
internal object DvdNavEvent {
    const val BLOCK_OK = 0
    const val NOP = 1
    const val STILL_FRAME = 2
    const val SPU_STREAM_CHANGE = 3
    const val AUDIO_STREAM_CHANGE = 4
    const val VTS_CHANGE = 5
    const val CELL_CHANGE = 6
    const val NAV_PACKET = 7
    const val STOP = 8
    const val HIGHLIGHT = 9
    const val SPU_CLUT_CHANGE = 10
    const val HOP_CHANNEL = 12
    const val WAIT = 13
    const val ERROR = -1
}

/**
 * One title on the disc, as listed by our own title/chapter picker (see `PlayerViewModel`) instead
 * of the disc's authored on-screen menu — this is what makes menu-only bonus features/specials
 * reachable, since every title (not just whichever the menu's buttons happen to link to) is listed.
 * [durationSeconds] is filled in separately by `PlayerViewModel` from
 * [de.ble1st.connectias.dvd.core.readTitleDurationsSeconds] (own IFO parsing, not dvdnav — see that
 * function's kdoc for why), null until then or if that parse failed for this title.
 */
data class DvdTitleInfo(val title: Int, val chapterCount: Int, val durationSeconds: Double? = null)

/**
 * One audio track as declared in the disc's IFO attribute table, matched to libVLC's raw PS
 * elementary-stream id (see [DvdNativeBridge.getAudioTracks] for why this lookup is necessary at
 * all — our pipe-fed libVLC instance has no IFO access of its own).
 */
data class DvdAudioTrack(val streamId: Int, val language: String?, val channels: Int)

data class DvdSubtitleTrack(val streamId: Int, val language: String?, val forced: Boolean)

/**
 * JNI wrapper around libdvdnav opened via `dvdnav_open_stream()` — the native side never touches
 * USB/SCSI directly, it calls back into [sectorSource] for every sector it needs (see dvd_bridge.c).
 */
internal class DvdNativeBridge(
    private val sectorSource: NativeSectorSource,
    private val titleKeySource: NativeTitleKeySource,
) {
    private var handle: Long = 0

    fun open(): Boolean {
        handle = nativeOpen(sectorSource, titleKeySource)
        return handle != 0L
    }

    fun getTitleString(): String? = if (handle != 0L) nativeGetTitleString(handle) else null

    fun getNumberOfTitles(): Int = if (handle != 0L) nativeGetNumberOfTitles(handle) else 0

    /** Fills [buffer] (must be 2048 bytes) with the next block and returns the [DvdNavEvent], or [DvdNavEvent.ERROR]. */
    fun getNextBlock(buffer: ByteArray): Int = if (handle != 0L) nativeGetNextBlock(handle, buffer) else DvdNavEvent.ERROR

    /**
     * Ends the current still-frame hold (see [DvdNavEvent.STILL_FRAME] docs on [de.ble1st.connectias.dvd.core.DvdBlockPump])
     * and resumes normal block delivery. Must only be called from the same thread driving [getNextBlock].
     */
    fun stillSkip() {
        if (handle != 0L) nativeStillSkip(handle)
    }

    /**
     * Seconds the still frame from the most recent [DvdNavEvent.STILL_FRAME] should be displayed
     * for, or 0xff (255) if infinite (waits for user interaction). Only meaningful right after such
     * an event; call before any other native call that might advance dvdnav's state.
     */
    fun getLastStillLength(): Int = if (handle != 0L) nativeGetLastStillLength(handle) else 0xff

    /** Plays [title] (1-based) from its start. */
    fun titlePlay(title: Int): Boolean = handle != 0L && nativeTitlePlay(handle, title)

    /** Plays [title] (1-based) starting at [part] (1-based chapter). */
    fun partPlay(title: Int, part: Int): Boolean = handle != 0L && nativePartPlay(handle, title, part)

    fun chapterSearch(forward: Boolean): Boolean = handle != 0L && nativeChapterSearch(handle, forward)

    /** dvdnav_get_current_time(): current stream position in 90kHz PTS ticks — divide by 90000 for seconds. */
    fun getCurrentTimeTicks(): Long = if (handle != 0L) nativeGetCurrentTime(handle) else 0L

    /**
     * dvdnav_time_search(): seeks within the current program chain to [ptsTicks] (90kHz units,
     * i.e. seconds * 90000). Returns false (a harmless no-op, dvdnav stays where it was) if e.g.
     * called during a still frame — see [de.ble1st.connectias.dvd.core.DvdBlockPump] for why this
     * must run with the pump stopped. Deliberately not `dvdnav_time_play()`
     * (native header marks it "Currently unimplemented!") — `dvdnav_time_search()` only touches
     * already-active VM/PGC state, no fresh IFO handle, same low-risk category as [chapterSearch].
     */
    fun timeSearch(ptsTicks: Long): Boolean = handle != 0L && nativeTimeSearch(handle, ptsTicks)

    /**
     * [DvdTitleInfo] for [title] (1-based), or null if it doesn't exist. Uses
     * `dvdnav_get_number_of_parts()`, not `dvdnav_describe_title_chapters()` — the latter crashed
     * (SIGSEGV in `ifoOpen()`/`DVDReadBytes()`) on a real device under our stream-mode setup, so no
     * per-title duration is available, only chapter count.
     */
    fun describeTitle(title: Int): DvdTitleInfo? {
        if (handle == 0L) return null
        val chapters = nativeGetNumberOfParts(handle, title)
        if (chapters <= 0) return null
        return DvdTitleInfo(title, chapters)
    }

    /** Every title on the disc, in title-number order — includes bonus-feature titles a real menu might gate behind its own buttons. */
    fun listTitles(): List<DvdTitleInfo> = (1..getNumberOfTitles()).mapNotNull(::describeTitle)

    /** Audio tracks declared in the IFO, matched to libVLC's ES ids by [DvdAudioTrack.streamId]. */
    fun getAudioTracks(): List<DvdAudioTrack> {
        if (handle == 0L) return emptyList()
        val raw = nativeGetAudioTracks(handle) ?: return emptyList()
        return (raw.indices step 4).map { i ->
            DvdAudioTrack(streamId = raw[i + 1], language = unpackLangCode(raw[i + 2]), channels = raw[i + 3])
        }
    }

    /** Subtitle tracks declared in the IFO, matched to libVLC's ES ids by [DvdSubtitleTrack.streamId]. */
    fun getSubtitleTracks(): List<DvdSubtitleTrack> {
        if (handle == 0L) return emptyList()
        val raw = nativeGetSpuTracks(handle) ?: return emptyList()
        return (raw.indices step 3).map { i ->
            DvdSubtitleTrack(streamId = raw[i], language = unpackLangCode(raw[i + 1]), forced = raw[i + 2] != 0)
        }
    }

    fun close() {
        if (handle != 0L) {
            nativeClose(handle)
            handle = 0
        }
    }

    /** lang_code is a packed 2-char ISO 639 code (e.g. 'e'<<8|'n'); 0 or 0xffff both mean "not set". */
    private fun unpackLangCode(packed: Int): String? {
        if (packed == 0 || packed == 0xffff) return null
        val c1 = ((packed shr 8) and 0xFF).toChar()
        val c2 = (packed and 0xFF).toChar()
        if (!c1.isLetter() || !c2.isLetter()) return null
        return "$c1$c2".lowercase()
    }

    private external fun nativeOpen(sectorSource: NativeSectorSource, titleKeySource: NativeTitleKeySource): Long
    private external fun nativeGetTitleString(handle: Long): String?
    private external fun nativeGetNumberOfTitles(handle: Long): Int
    private external fun nativeGetNextBlock(handle: Long, buffer: ByteArray): Int
    private external fun nativeStillSkip(handle: Long)
    private external fun nativeGetLastStillLength(handle: Long): Int
    private external fun nativeTitlePlay(handle: Long, title: Int): Boolean
    private external fun nativePartPlay(handle: Long, title: Int, part: Int): Boolean
    private external fun nativeGetNumberOfParts(handle: Long, title: Int): Int
    private external fun nativeGetAudioTracks(handle: Long): IntArray?
    private external fun nativeGetSpuTracks(handle: Long): IntArray?
    private external fun nativeChapterSearch(handle: Long, forward: Boolean): Boolean
    private external fun nativeGetCurrentTime(handle: Long): Long
    private external fun nativeTimeSearch(handle: Long, ptsTicks: Long): Boolean
    private external fun nativeClose(handle: Long)

    companion object {
        init {
            System.loadLibrary("dvdbridge")
        }
    }
}

package de.ble1st.connectias.dvd.player

import android.content.Context
import android.os.ParcelFileDescriptor
import org.videolan.libvlc.LibVLC
import org.videolan.libvlc.Media
import org.videolan.libvlc.MediaPlayer
import org.videolan.libvlc.util.VLCVideoLayout

/** See the kdoc on [VlcController.playFromPipe] for why this value and not something much larger. */
private const val FILE_CACHING_MS = 5000

/**
 * Owns a single libVLC instance + [MediaPlayer] for DVD main-title playback.
 *
 * Fed via a pipe (see `core.DvdBlockPump`) rather than libVLC's native media-callback API
 * (`libvlc_media_new_callbacks`) that the architecture plan originally assumed — that custom-I/O
 * constructor is not exposed by the current public Android bindings (verified 2026-07-24 against
 * the actual libvlcjni 3.x source and javadoc for 3.3–3.7: `Media` only has path/Uri/
 * FileDescriptor/AssetFileDescriptor constructors). `Media(LibVLC, FileDescriptor)` maps to
 * libVLC's `fd://` access module, which handles a non-seekable pipe fine — matches the plan's own
 * decision that dvdnav, not libVLC, owns all seeking/chapter jumps anyway.
 */
internal class VlcController(context: Context) {
    // LibVLC's constructor mutates the options list itself (adds default --aout/--android-display-chroma
    // if not already set) — must be a mutable list, emptyList()/listOf() would crash with
    // UnsupportedOperationException.
    private val libVlc = LibVLC(context, mutableListOf())
    private val mediaPlayer = MediaPlayer(libVlc)

    fun attach(videoLayout: VLCVideoLayout) {
        mediaPlayer.attachViews(videoLayout, null, true, false)
        // SURFACE_FILL was tried first for simplicity (stretches to the container's exact shape,
        // no letterboxing) but that also discards the video's true, pixel-aspect-corrected display
        // ratio entirely (verified against libvlc-android's VideoHelper source: the FILL branch is
        // a no-op, ar/dar are never applied) — visibly wrong on real DVDs, which use non-square
        // pixels. SURFACE_BEST_FIT is libVLC's own default: letterboxes/pillarboxes to the video's
        // true display aspect, read by libVLC itself straight from the decoded MPEG-2 stream — no
        // wiring needed on our side.
        mediaPlayer.setVideoScale(MediaPlayer.ScaleType.SURFACE_BEST_FIT)
    }

    fun detach() {
        mediaPlayer.detachViews()
    }

    /**
     * Starts playback from the read end of a pipe fed by [de.ble1st.connectias.dvd.core.DvdBlockPump].
     *
     * `:file-caching` (confirmed present as a real libVLC core option — "Caching value for local
     * files, in milliseconds", `strings` on the vendored `libvlc.so` — `fd://`, the access module
     * `Media(LibVLC, FileDescriptor)` maps to, is categorized under the same "file" caching group as
     * plain local files, not `network-caching`/`live-caching`) raised well above its ~300ms default:
     * this is libVLC's own, already-battle-tested read-ahead/stall-resilience buffer, letting its
     * demux thread ride through the short USB-OTG read stalls that were causing playback stutter,
     * instead of us reimplementing the same idea as a custom Kotlin-side thread + queue (tried, then
     * reverted — see connectias-dvd-architecture memory for why). [FILE_CACHING_MS] is a few seconds,
     * not multi-minute: unlike a from-scratch read-ahead buffer, VLC's cache value also gates how
     * long it waits before starting playback in the first place, so setting it too high would trade
     * stutter for a long delay before the picture even appears.
     *
     * Since seeks and chapter jumps rebuild the media rather than navigating inside it (see
     * `PlayerViewModel.navigateAndRestartStream`), that start-up delay is now also *the* latency of
     * every jump — [FILE_CACHING_MS] is the one knob trading jump responsiveness against stutter
     * resilience. It buys back less wall-clock time than its value suggests, since the drive reads
     * well above real-time playback rate, but it is the first thing to tune if jumps feel sluggish.
     */
    fun playFromPipe(pipeReadEnd: ParcelFileDescriptor) {
        val media = Media(libVlc, pipeReadEnd.fileDescriptor)
        media.addOption(":file-caching=$FILE_CACHING_MS")
        mediaPlayer.setMedia(media)
        media.release()
        mediaPlayer.play()
    }

    fun play() = mediaPlayer.play()
    fun pause() = mediaPlayer.pause()
    fun stop() = mediaPlayer.stop()
    val isPlaying: Boolean get() = mediaPlayer.isPlaying

    // DvdBlockPump's sector filter means libVLC only ever *discovers* the one audio/SPU stream
    // we've decided to let through the pipe (see PlayerViewModel.applyTrackSelection) — but a
    // newly-appearing stream still isn't automatically *decoded*: subtitles default to "off"
    // regardless, and switching which physical audio stream we forward mid-playback makes a *new*
    // ES appear without libVLC ever deciding to switch its active decode selection to it (the old,
    // now-silent one stays selected). PlayerViewModel's MediaPlayer.Event.ESAdded handler calls
    // these to explicitly select whatever id just appeared — these ids are libVLC's own opaque
    // ones (that's fine here, we're not trying to correlate them with anything, just echoing back
    // the id the ESAdded event itself just handed us).
    fun setAudioTrack(id: Int) {
        mediaPlayer.setAudioTrack(id)
    }

    fun setSubtitleTrack(id: Int) {
        mediaPlayer.setSpuTrack(id)
    }

    fun setEventListener(listener: MediaPlayer.EventListener) {
        mediaPlayer.setEventListener(listener)
    }

    fun release() {
        mediaPlayer.stop()
        detach()
        mediaPlayer.release()
        libVlc.release()
    }
}

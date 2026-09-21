package de.ble1st.connectias.dvd.core

import java.io.IOException
import java.io.OutputStream
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
import timber.log.Timber

/**
 * Fired on the pump thread whenever dvdnav crosses into a new title/PGC ([DvdNavEvent.VTS_CHANGE])
 * or the set of available audio/subpicture streams changes ([DvdNavEvent.AUDIO_STREAM_CHANGE]/
 * [DvdNavEvent.SPU_STREAM_CHANGE]) — the disc's declared audio/SPU tracks (and their raw stream ids,
 * see [DvdNativeBridge.getAudioTracks]) can change across these, so the caller should re-resolve its
 * stored language preference to a current [DvdBlockPump.selectedAudioStreamId]/[selectedSpuStreamId]
 * rather than trust the old one.
 */
internal fun interface DvdDomainListener {
    fun onDomainEvent(event: Int)
}

/** Fired on the pump thread with the latest playback position, throttled — see [POSITION_SAMPLE_INTERVAL_BLOCKS]. */
internal fun interface DvdPositionListener {
    fun onPosition(seconds: Double)
}

/** Safety net for discs authored with an indefinite still and no reachable button. */
private const val STILL_FRAME_TIMEOUT_MS = 30_000L

/** Sampling dvdnav_get_current_time() every block would be a JNI call per 2 KB for no real UI benefit. */
private const val POSITION_SAMPLE_INTERVAL_BLOCKS = 25

/** Only ever used as a "recheck your state" token — the queue carries no other message. */
private val WAKE = Any()

/**
 * Pumps [DvdNativeBridge.getNextBlock] into [output] on a dedicated thread until playback ends
 * (STOP/ERROR) or [requestStop] + [awaitExit] are called. libVLC reads from the other end of the
 * same pipe (see `player/VlcController`) — writing blocks naturally provides backpressure once the
 * pipe's kernel buffer fills, so no manual flow control is needed here. Read-ahead/stutter smoothing
 * is libVLC's own job (`:file-caching=` media option set in `VlcController.playFromPipe`), not this
 * class's — see connectias-dvd-architecture memory for why an earlier from-scratch Kotlin-side
 * read-ahead buffer here was reverted in favor of that.
 *
 * **This class does not navigate.** `dvdnav_t` is not thread-safe, so nothing outside this thread
 * may touch [DvdNativeBridge] while the pump is alive. Seeks and chapter jumps therefore stop the
 * pump, run the dvdnav call with no pump thread in existence, and start a *fresh* pump plus a fresh
 * pipe and libVLC `Media` (see `PlayerViewModel.navigateAndRestartStream`) — the earlier design
 * queued navigation commands onto this thread instead, which was thread-safe but left libVLC's own
 * multi-second `file-caching` buffer full of pre-jump content that it then dutifully played out
 * before the jump became visible. Restarting the stream is what makes a seek as fast as starting a
 * title at that position, and it also drops the SCR/PTS discontinuity problem entirely (libVLC's
 * input clock only re-references itself automatically on gaps > 60s, `src/input/clock.c`, and the
 * `DVDNAV_HOP_CHANNEL` event real VLC turns into an `ES_OUT_RESET_PCR` cannot be forwarded through
 * a plain byte pipe at all).
 *
 * A `STILL_FRAME` event (e.g. an unskippable FBI-warning screen before a title's main content)
 * pauses block delivery entirely until its own authored duration elapses, [STILL_FRAME_TIMEOUT_MS]
 * elapses as a safety net for an infinite still with no other way out, or the pump is stopped —
 * the latter being how a seek/chapter jump gets out of a still ([isInStillFrame] tells the caller
 * whether it must clear dvdnav's still flag before seeking).
 */
internal class DvdBlockPump(
    private val bridge: DvdNativeBridge,
    private val output: OutputStream,
    private val onDomainEvent: DvdDomainListener = DvdDomainListener {},
    private val onPosition: DvdPositionListener = DvdPositionListener {},
) {
    @Volatile private var running = true
    private val wakeSignal = ArrayBlockingQueue<Any>(1)
    private val thread = Thread(::run, "dvd-block-pump")

    /**
     * True while the loop is parked on a still frame. `dvdnav_time_search()` refuses outright in
     * that state ("Cannot seek in a still frame", libdvdnav `searching.c`), so a caller seeking out
     * of a still has to clear the flag via [DvdNativeBridge.stillSkip] first — but only then, since
     * a stray `still_skip()` on top of an unrelated VM transition once corrupted dvdnav's state
     * badly enough to take the whole device down (see connectias-dvd-architecture memory).
     */
    @Volatile var isInStillFrame = false
        private set

    /**
     * Raw MPEG-PS sub-stream ids (see [PsSectorFilter]) of the audio/SPU
     * tracks currently allowed through to libVLC — everything else in `private_stream_1` is
     * dropped before it ever reaches the pipe. -1 = none selected (SPU off, or audio not yet
     * resolved). Plain `@Volatile` fields: unlike navigation, writing these doesn't touch
     * `dvdnav_t` at all, just gates which buffers this thread forwards, so they need neither the
     * pump thread nor a stream restart.
     */
    @Volatile var selectedAudioStreamId: Int = -1
    @Volatile var selectedSpuStreamId: Int = -1

    // Stateful across sectors (multi-sector PES payloads) — see PsSectorFilter kdoc. One instance
    // per pump/playback session, matching the sector stream it parses.
    private val sectorFilter = PsSectorFilter()

    fun start() = thread.start()

    /**
     * Signals the loop to stop and returns immediately. Does *not* unblock a pump currently stuck
     * in a pipe write() (peer not reading, kernel buffer full) — the caller owns the pipe and must
     * close its write-end fd for that, which is exactly why this is split from [awaitExit].
     */
    fun requestStop() {
        running = false
        wakeSignal.offer(WAKE) // unblock a still-frame wait, if any
    }

    /**
     * Waits up to [timeoutMillis] for the thread to actually exit and reports whether it did.
     * Callers **must** check the result before touching [DvdNativeBridge]: a pump thread that is
     * still alive is still calling `dvdnav_get_next_block()`, and racing that with any other dvdnav
     * call is the exact failure mode that has crashed this subsystem before.
     */
    fun awaitExit(timeoutMillis: Long = 5000): Boolean {
        thread.join(timeoutMillis)
        return !thread.isAlive
    }

    private fun run() {
        val buffer = ByteArray(2048)
        var blocksSinceSample = 0
        output.use { out ->
            try {
                while (running) {
                    when (val event = bridge.getNextBlock(buffer)) {
                        DvdNavEvent.BLOCK_OK -> {
                            if (sectorFilter.shouldForwardSector(buffer, selectedAudioStreamId, selectedSpuStreamId)) out.write(buffer)
                            if (++blocksSinceSample >= POSITION_SAMPLE_INTERVAL_BLOCKS) {
                                blocksSinceSample = 0
                                onPosition.onPosition(bridge.getCurrentTimeTicks() / 90000.0)
                            }
                        }
                        DvdNavEvent.VTS_CHANGE, DvdNavEvent.AUDIO_STREAM_CHANGE, DvdNavEvent.SPU_STREAM_CHANGE ->
                            onDomainEvent.onDomainEvent(event)
                        DvdNavEvent.STILL_FRAME -> waitForStillFrameEnd()
                        DvdNavEvent.STOP, DvdNavEvent.ERROR -> {
                            Timber.i("DVD-Block-Pump: Wiedergabe beendet (Event=%d)", event)
                            return@use
                        }
                        else -> Unit // NOP, Nav-Paket etc. – nichts zu schreiben
                    }
                }
            } catch (e: IOException) {
                Timber.d(e, "DVD-Block-Pump: Ausgabe-Stream geschlossen, beende Pumpe")
            }
        }
    }

    private fun waitForStillFrameEnd() {
        // dvdnav tells us how long this still is authored to last (in seconds), or 0xff for an
        // infinite one. Non-infinite stills are often just a disc-authored pause with no button at
        // all (e.g. an FBI warning before the main title) — treating every still as a 30s-or-
        // interaction wait would otherwise stall those for up to 30s for nothing.
        val stillLength = bridge.getLastStillLength()
        val isInfinite = stillLength == 0xff
        val timeoutMs = if (isInfinite) STILL_FRAME_TIMEOUT_MS else stillLength * 1000L
        val deadline = System.currentTimeMillis() + timeoutMs
        isInStillFrame = true
        try {
            while (running) {
                val remaining = deadline - System.currentTimeMillis()
                if (remaining <= 0) {
                    if (isInfinite) {
                        Timber.w("DVD-Block-Pump: Standbild-Timeout (unendlich, keine Interaktion), überspringe")
                    } else {
                        Timber.d("DVD-Block-Pump: Standbild-Dauer (%ds) abgelaufen, überspringe", stillLength)
                    }
                    // Only ever called here, where nothing else has moved dvdnav in the meantime:
                    // still_skip() layered on top of another VM transition corrupts dvdnav's state
                    // (see connectias-dvd-architecture memory). A seek/chapter jump out of a still
                    // stops the pump instead, and handles the flag itself — see [isInStillFrame].
                    bridge.stillSkip()
                    return
                }
                wakeSignal.poll(remaining, TimeUnit.MILLISECONDS) // null = timed out, token = re-check `running`
            }
        } finally {
            isInStillFrame = false
        }
    }
}

package de.ble1st.silberling.player

import android.content.Context
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.ProxyFileDescriptorCallback
import android.os.SystemClock
import android.os.storage.StorageManager
import android.system.ErrnoException
import android.system.OsConstants
import de.ble1st.silberling.NativeBridge
import de.ble1st.silberling.log.SLog

/**
 * Exposes a Rust playback stream (`nativeStream*`) as a real, seekable file descriptor via
 * [StorageManager.openProxyFileDescriptor], so libVLC opens it like a file (`fd://`) and its
 * own dvdnav/dvdread/dvdcss read the disc image through it (PLAN.md decision 2).
 *
 * Every read VLC makes arrives in [ProxyFileDescriptorCallback.onRead] on [thread] and goes
 * straight to Rust, which serves it from its read-ahead cache (already CSS-decrypted).
 * Closing the fd (and every dup VLC made of it) triggers [onRelease] → the stream is closed.
 */
class DiscProxyFd(
    context: Context,
    private val streamHandle: Long,
    private val size: Long,
    private val label: String,
    /** Called on [thread] when Rust reports the drive gone (ENXIO). */
    private val onDisconnected: () -> Unit,
    /** Called on [thread] once the stream is closed. */
    private val onClosed: () -> Unit,
) {
    private val thread = HandlerThread("proxy-fd-$streamHandle").apply { start() }
    val pfd: ParcelFileDescriptor

    private var reads = 0L
    private var bytes = 0L
    private var slowReads = 0L
    private var maxReadMs = 0L
    private var lastOffsetEnd = -1L
    private var jumps = 0L
    private var lastLog = SystemClock.elapsedRealtime()
    private var sizes = sortedMapOf<Int, Long>()
    private var disconnected = false
    private var released = false

    private val callback = object : ProxyFileDescriptorCallback() {
        override fun onGetSize(): Long {
            SLog.d(TAG, "onGetSize → $size B")
            return size
        }

        override fun onRead(offset: Long, size: Int, data: ByteArray): Int {
            val started = SystemClock.elapsedRealtime()
            if (reads < 40) SLog.d(TAG, "onRead #$reads offset=$offset (Sektor ${offset / 2048}${if (offset % 2048 != 0L) "+${offset % 2048}" else ""}) size=$size")
            if (lastOffsetEnd >= 0 && offset != lastOffsetEnd) {
                jumps++
                if (jumps <= 200) SLog.d(TAG, "Sprung: ${lastOffsetEnd / 2048} → Sektor ${offset / 2048} (${(offset - lastOffsetEnd) / 2048} Sektoren)")
            }
            val n = NativeBridge.nativeStreamRead(streamHandle, offset, size, data)
            val ms = SystemClock.elapsedRealtime() - started
            reads++
            sizes.merge(size, 1L, Long::plus)
            if (ms > maxReadMs) maxReadMs = ms
            if (ms >= 500) {
                slowReads++
                SLog.w(TAG, "Langsamer Lesezugriff: offset=$offset size=$size dauerte $ms ms")
            }
            if (n < 0) {
                val errno = -n
                SLog.w(TAG, "onRead(offset=$offset, size=$size) → errno $errno (${OsConstants.errnoName(errno)}) nach $ms ms")
                if (errno == OsConstants.ENXIO && !disconnected) {
                    disconnected = true
                    onDisconnected()
                }
                throw ErrnoException("onRead", errno)
            }
            bytes += n
            lastOffsetEnd = offset + n
            if (n < size && offset + n < this@DiscProxyFd.size) SLog.w(TAG, "Kurzer Lesezugriff: $n von $size B bei $offset")
            val now = SystemClock.elapsedRealtime()
            if (now - lastLog >= 5000) {
                lastLog = now
                logSummary("läuft")
            }
            return n
        }

        override fun onRelease() {
            logSummary("freigegeben")
            release("fd freigegeben")
        }
    }

    init {
        val sm = context.getSystemService(StorageManager::class.java)
        pfd = sm.openProxyFileDescriptor(ParcelFileDescriptor.MODE_READ_ONLY, callback, Handler(thread.looper))
        SLog.i(TAG, "Proxy-fd ${pfd.fd} für Stream $streamHandle („$label“, $size B) auf Thread ${thread.name}")
    }

    private fun logSummary(what: String) {
        SLog.i(TAG, "Proxy-fd $what: $reads Lesezugriffe, ${bytes / 1_048_576} MiB, $jumps Sprünge, $slowReads langsam (max $maxReadMs ms), Größen $sizes")
    }

    /** Closes our end; the stream closes once VLC has closed its dups too ([onRelease]). */
    fun close() {
        SLog.i(TAG, "Proxy-fd schließen (Stream $streamHandle)")
        runCatching { pfd.close() }.onFailure { SLog.w(TAG, "pfd.close: ${it.message}") }
    }

    private fun release(reason: String) {
        if (released) return
        released = true
        SLog.i(TAG, "Stream $streamHandle wird geschlossen: $reason")
        NativeBridge.nativeStreamClose(streamHandle)
        onClosed()
        thread.quitSafely()
    }

    private companion object {
        const val TAG = "proxyfd"
    }
}

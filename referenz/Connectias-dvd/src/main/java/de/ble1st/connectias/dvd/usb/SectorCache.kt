package de.ble1st.connectias.dvd.usb

import timber.log.Timber

private const val SECTOR_SIZE = 2048

/** Sectors per cache line = one read-ahead unit. Matches the USB per-transfer cap so a line is one bulkTransfer. */
private const val LINE_BLOCKS = 32

/** LRU cap: 128 lines × 32 × 2048 B = 8 MB of raw (still-scrambled) sector data. */
private const val MAX_LINES = 128

/**
 * LRU sector cache with read-ahead in front of the (slow) USB SCSI reader.
 *
 * Every uncached access reads a whole [LINE_BLOCKS]-sector line in a single USB round-trip, so the
 * many sequential single-block reads that libdvdread/libdvdcss do (walking IFO/NAV structures, and
 * especially scanning VOBs during CSS title-key recovery) turn into one USB transfer per 32 blocks
 * instead of one per block — plus the repeated IFO/NAV re-reads become cache hits. This is the
 * "kleiner LRU-Sektorcache" the architecture plan called for but was never built until playback
 * made the cost visible (dvdnav open took minutes).
 *
 * Caches the raw bytes the drive returns (still CSS-scrambled) — libdvdcss descrambles above us via
 * the dvdnav stream callbacks, so cache reuse is always byte-identical and CSS-safe.
 */
class SectorCache(
    private val lastLba: Int,
    private val read: (lba: Int, count: Int) -> ByteArray?,
) {
    private val lines = object : LinkedHashMap<Int, ByteArray>(MAX_LINES, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Int, ByteArray>): Boolean = size > MAX_LINES
    }

    // Instrumentation so an on-device run can show where the time actually goes.
    private var requestedBlocks = 0L
    private var underlyingReads = 0L
    private var underlyingBlocks = 0L

    @Synchronized
    fun readSectors(lba: Int, count: Int): ByteArray? {
        if (count <= 0) return ByteArray(0)
        requestedBlocks += count
        val out = ByteArray(count * SECTOR_SIZE)
        var done = 0
        while (done < count) {
            val cur = lba + done
            val lineStart = (cur / LINE_BLOCKS) * LINE_BLOCKS
            val line = lines[lineStart] ?: loadLine(lineStart) ?: return null
            val lineBlocks = line.size / SECTOR_SIZE
            val offsetInLine = cur - lineStart
            val take = minOf(lineBlocks - offsetInLine, count - done)
            if (take <= 0) return null // requested sector lies past this (disc-end-clamped) line
            System.arraycopy(line, offsetInLine * SECTOR_SIZE, out, done * SECTOR_SIZE, take * SECTOR_SIZE)
            done += take
        }
        return out
    }

    private fun loadLine(lineStart: Int): ByteArray? {
        val want = (lastLba - lineStart + 1).coerceAtMost(LINE_BLOCKS)
        if (want <= 0) return null
        val data = read(lineStart, want) ?: return null
        underlyingReads++
        underlyingBlocks += want
        lines[lineStart] = data
        return data
    }

    @Synchronized
    fun statsLine(): String {
        val hitRate = if (requestedBlocks > 0) 100.0 * (requestedBlocks - underlyingBlocks) / requestedBlocks else 0.0
        return "Cache: %d angefragte Blöcke, %d USB-Reads (%d Blöcke), Trefferquote %.1f%%".format(
            requestedBlocks, underlyingReads, underlyingBlocks, hitRate,
        )
    }

    fun logStats() = Timber.i(statsLine())
}

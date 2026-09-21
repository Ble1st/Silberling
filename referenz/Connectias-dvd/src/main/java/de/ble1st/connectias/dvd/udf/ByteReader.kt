package de.ble1st.connectias.dvd.udf

/** Minimal little-endian binary cursor over a ByteArray, as used throughout ECMA-167/UDF structures. */
internal class ByteReader(private val data: ByteArray, private var pos: Int = 0) {
    val remaining: Int get() = data.size - pos

    fun seek(position: Int) {
        pos = position
    }

    fun skip(count: Int) {
        pos += count
    }

    fun u8(): Int = data[pos++].toInt() and 0xFF

    fun u16(): Int {
        val v = (data[pos].toInt() and 0xFF) or ((data[pos + 1].toInt() and 0xFF) shl 8)
        pos += 2
        return v
    }

    fun u32(): Long {
        val v = (data[pos].toLong() and 0xFF) or
            ((data[pos + 1].toLong() and 0xFF) shl 8) or
            ((data[pos + 2].toLong() and 0xFF) shl 16) or
            ((data[pos + 3].toLong() and 0xFF) shl 24)
        pos += 4
        return v
    }

    fun u64(): Long {
        val lo = u32()
        val hi = u32()
        return (hi shl 32) or lo
    }

    fun bytes(count: Int): ByteArray {
        val out = data.copyOfRange(pos, pos + count)
        pos += count
        return out
    }
}

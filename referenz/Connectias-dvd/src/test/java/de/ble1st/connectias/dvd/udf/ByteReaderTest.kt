package de.ble1st.connectias.dvd.udf

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test

class ByteReaderTest {

    @Test
    fun `reads unsigned integers little-endian`() {
        val data = byteArrayOf(0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08)
        val reader = ByteReader(data)

        assertEquals(0x0201, reader.u16())
        assertEquals(0x0403, reader.u16())
    }

    @Test
    fun `reads a 32-bit value little-endian`() {
        val data = byteArrayOf(0x78, 0x56, 0x34, 0x12)
        assertEquals(0x12345678L, ByteReader(data).u32())
    }

    @Test
    fun `reads a 64-bit value as two little-endian 32-bit halves`() {
        val data = byteArrayOf(
            0x01, 0x00, 0x00, 0x00, // low 32 bits = 1
            0x02, 0x00, 0x00, 0x00, // high 32 bits = 2
        )
        assertEquals((2L shl 32) or 1L, ByteReader(data).u64())
    }

    @Test
    fun `skip and seek move the cursor`() {
        val data = byteArrayOf(0x00, 0x11, 0x22, 0x33, 0x44)
        val reader = ByteReader(data)

        reader.skip(2)
        assertEquals(0x22, reader.u8())

        reader.seek(0)
        assertEquals(0x00, reader.u8())
    }

    @Test
    fun `bytes copies a range and advances the cursor`() {
        val data = byteArrayOf(0x01, 0x02, 0x03, 0x04, 0x05)
        val reader = ByteReader(data, pos = 1)

        val slice = reader.bytes(3)

        assertArrayEquals(byteArrayOf(0x02, 0x03, 0x04), slice)
        assertEquals(0x05, reader.u8())
    }

    @Test
    fun `remaining reflects bytes left after the cursor`() {
        val reader = ByteReader(ByteArray(10), pos = 4)
        assertEquals(6, reader.remaining)
    }
}

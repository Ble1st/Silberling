package de.ble1st.connectias.dvd.udf

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Builds a valid 16-byte ECMA-167 Descriptor Tag, with a correctly computed checksum byte. */
private fun buildTag(identifier: Int, version: Int, serialNumber: Int, location: Long): ByteArray {
    val tag = ByteArray(16)
    tag[0] = (identifier and 0xFF).toByte()
    tag[1] = ((identifier ushr 8) and 0xFF).toByte()
    tag[2] = (version and 0xFF).toByte()
    tag[3] = ((version ushr 8) and 0xFF).toByte()
    // tag[4] = checksum, filled in below
    tag[5] = 0 // reserved
    tag[6] = (serialNumber and 0xFF).toByte()
    tag[7] = ((serialNumber ushr 8) and 0xFF).toByte()
    // tag[8..11] = descriptorCRC + descriptorCRCLength, unused by parseTag
    for (i in 0 until 4) tag[12 + i] = ((location ushr (8 * i)) and 0xFF).toByte()

    var checksum = 0
    for (i in 0..15) {
        if (i == 4) continue
        checksum += tag[i].toInt() and 0xFF
    }
    tag[4] = (checksum and 0xFF).toByte()
    return tag
}

class UdfTagTest {

    @Test
    fun `parses a well-formed tag`() {
        val data = buildTag(identifier = UdfTagId.FILE_SET_DESCRIPTOR, version = 2, serialNumber = 1, location = 1000)

        val tag = parseTag(data)

        assertEquals(UdfTagId.FILE_SET_DESCRIPTOR, tag?.identifier)
        assertEquals(2, tag?.version)
        assertEquals(1, tag?.serialNumber)
        assertEquals(1000L, tag?.location)
    }

    @Test
    fun `rejects a tag with a corrupted checksum`() {
        val data = buildTag(identifier = UdfTagId.FILE_ENTRY, version = 2, serialNumber = 1, location = 5)
        data[4] = (data[4] + 1).toByte() // corrupt the checksum byte itself

        assertNull(parseTag(data))
    }

    @Test
    fun `rejects data shorter than 16 bytes`() {
        assertNull(parseTag(ByteArray(10)))
    }

    @Test
    fun `parses a tag at a non-zero offset`() {
        val tag = buildTag(identifier = UdfTagId.PARTITION_DESCRIPTOR, version = 3, serialNumber = 7, location = 42)
        val data = ByteArray(20) + tag // 20 bytes of padding before the tag

        val parsed = parseTag(data, offset = 20)

        assertEquals(UdfTagId.PARTITION_DESCRIPTOR, parsed?.identifier)
        assertEquals(42L, parsed?.location)
    }
}

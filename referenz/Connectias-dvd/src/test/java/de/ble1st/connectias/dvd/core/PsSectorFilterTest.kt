package de.ble1st.connectias.dvd.core

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

private const val AUDIO_STREAM = 0x80
private const val SPU_STREAM = 0x20

/**
 * Builds one PS pack sector with a `private_stream_1` (0xBD) PES packet carrying [subStreamId] as
 * its first payload byte, sized to [sectorSize]. No stuffing, no system header, no PTS/DTS (all
 * optional per ISO/IEC 13818-1 — this filter only inspects the fields it needs).
 */
private fun buildPrivateStream1Sector(subStreamId: Int, payloadLength: Int, sectorSize: Int): ByteArray {
    val buf = ByteArray(sectorSize)
    buf[0] = 0x00; buf[1] = 0x00; buf[2] = 0x01; buf[3] = 0xBA.toByte() // pack_start_code
    // buf[4..12]: SCR + mux_rate, contents irrelevant to the filter
    buf[13] = 0x00 // no stuffing

    buf[14] = 0x00; buf[15] = 0x00; buf[16] = 0x01; buf[17] = 0xBD.toByte() // PES start code, private_stream_1
    val pesPacketLength = payloadLength + 3 // 3-byte optional-header prefix + payload, no header_data
    buf[18] = ((pesPacketLength ushr 8) and 0xFF).toByte()
    buf[19] = (pesPacketLength and 0xFF).toByte()
    buf[20] = 0x80.toByte() // '10' marker bits (10000000)
    buf[21] = 0x00
    buf[22] = 0x00 // header_data_length = 0
    buf[23] = subStreamId.toByte() // first payload byte = DVD sub-stream id
    return buf
}

/** A mid-PES continuation sector: only a fresh pack_header, no PES header of its own. */
private fun buildContinuationSector(sectorSize: Int): ByteArray {
    val buf = ByteArray(sectorSize)
    buf[0] = 0x00; buf[1] = 0x00; buf[2] = 0x01; buf[3] = 0xBA.toByte()
    buf[13] = 0x00
    return buf
}

private fun buildVideoSector(sectorSize: Int): ByteArray {
    val buf = ByteArray(sectorSize)
    buf[0] = 0x00; buf[1] = 0x00; buf[2] = 0x01; buf[3] = 0xBA.toByte()
    buf[13] = 0x00
    buf[14] = 0x00; buf[15] = 0x00; buf[16] = 0x01; buf[17] = 0xE0.toByte() // video stream id
    buf[18] = 0x00; buf[19] = 0x05 // arbitrary length, never inspected further for non-0xBD streams
    return buf
}

class PsSectorFilterTest {

    @Test
    fun `forwards a sector with no pack start code (fail-open)`() {
        val filter = PsSectorFilter()
        assertTrue(filter.shouldForwardSector(ByteArray(10), selectedAudioStreamId = AUDIO_STREAM, selectedSpuStreamId = SPU_STREAM))
    }

    @Test
    fun `always forwards a non-private_stream_1 stream, for example video`() {
        val filter = PsSectorFilter()
        val sector = buildVideoSector(40)
        assertTrue(filter.shouldForwardSector(sector, selectedAudioStreamId = 0x99, selectedSpuStreamId = 0x99))
    }

    @Test
    fun `forwards audio matching the selected audio stream id`() {
        val filter = PsSectorFilter()
        val sector = buildPrivateStream1Sector(subStreamId = AUDIO_STREAM, payloadLength = 17, sectorSize = 40)
        assertTrue(filter.shouldForwardSector(sector, selectedAudioStreamId = AUDIO_STREAM, selectedSpuStreamId = SPU_STREAM))
    }

    @Test
    fun `drops audio not matching the selected audio stream id`() {
        val filter = PsSectorFilter()
        val sector = buildPrivateStream1Sector(subStreamId = 0x81, payloadLength = 17, sectorSize = 40)
        assertFalse(filter.shouldForwardSector(sector, selectedAudioStreamId = AUDIO_STREAM, selectedSpuStreamId = SPU_STREAM))
    }

    @Test
    fun `forwards a subpicture matching the selected SPU stream id`() {
        val filter = PsSectorFilter()
        val sector = buildPrivateStream1Sector(subStreamId = SPU_STREAM, payloadLength = 17, sectorSize = 40)
        assertTrue(filter.shouldForwardSector(sector, selectedAudioStreamId = AUDIO_STREAM, selectedSpuStreamId = SPU_STREAM))
    }

    @Test
    fun `drops a subpicture not matching the selected SPU stream id`() {
        val filter = PsSectorFilter()
        val sector = buildPrivateStream1Sector(subStreamId = SPU_STREAM, payloadLength = 17, sectorSize = 40)
        assertFalse(filter.shouldForwardSector(sector, selectedAudioStreamId = AUDIO_STREAM, selectedSpuStreamId = 0x21))
    }

    @Test
    fun `a continuation sector inherits the forward decision of the PES packet it belongs to`() {
        val filter = PsSectorFilter()
        // payload is 15 bytes total but this 30-byte sector only has room for 7 -> continues
        val firstSector = buildPrivateStream1Sector(subStreamId = AUDIO_STREAM, payloadLength = 15, sectorSize = 30)
        val firstResult = filter.shouldForwardSector(firstSector, selectedAudioStreamId = AUDIO_STREAM, selectedSpuStreamId = SPU_STREAM)
        assertTrue(firstResult)

        // the continuation sector has no PES header of its own, no matching stream id to check —
        // it must still honor the decision made for the packet it's continuing
        val continuation = buildContinuationSector(20)
        val secondResult = filter.shouldForwardSector(continuation, selectedAudioStreamId = 0x00, selectedSpuStreamId = 0x00)
        assertTrue(secondResult == firstResult)
    }
}

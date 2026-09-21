package de.ble1st.connectias.dvd.udf

/** Descriptor Tag identifiers (ECMA-167 §14.2, subset relevant to locating VIDEO_TS files). */
internal object UdfTagId {
    const val PRIMARY_VOLUME_DESCRIPTOR = 1
    const val ANCHOR_VOLUME_DESCRIPTOR_POINTER = 2
    const val PARTITION_DESCRIPTOR = 5
    const val LOGICAL_VOLUME_DESCRIPTOR = 6
    const val TERMINATING_DESCRIPTOR = 8
    const val FILE_SET_DESCRIPTOR = 256
    const val FILE_IDENTIFIER_DESCRIPTOR = 257
    const val FILE_ENTRY = 261
    const val EXTENDED_FILE_ENTRY = 266
}

/** ECMA-167 §7.2 Descriptor Tag — the 16-byte header prefixing every UDF structure. */
internal data class UdfTag(val identifier: Int, val version: Int, val serialNumber: Int, val location: Long)

/** Parses+validates the tag's checksum (sum of bytes 0-3 and 5-15, mod 256) — cheap but effective garbage filter. */
internal fun parseTag(data: ByteArray, offset: Int = 0): UdfTag? {
    if (data.size < offset + 16) return null

    var checksum = 0
    for (i in 0..15) {
        if (i == 4) continue // TagChecksum byte itself is excluded from its own sum
        checksum += data[offset + i].toInt() and 0xFF
    }
    if ((checksum and 0xFF) != (data[offset + 4].toInt() and 0xFF)) return null

    val reader = ByteReader(data, offset)
    val identifier = reader.u16()
    val version = reader.u16()
    reader.skip(2) // checksum (1) + reserved (1), already validated above
    val serialNumber = reader.u16()
    reader.skip(4) // descriptorCRC + descriptorCRCLength
    val location = reader.u32()
    return UdfTag(identifier, version, serialNumber, location)
}

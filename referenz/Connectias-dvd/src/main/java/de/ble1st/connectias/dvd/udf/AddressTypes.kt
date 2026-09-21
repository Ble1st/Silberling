package de.ble1st.connectias.dvd.udf

/** extent_ad (ECMA-167 §3.7.1): a byte length + starting logical block, volume-relative (not partition-relative). */
internal data class ExtentAd(val length: Long, val location: Long)

internal fun readExtentAd(reader: ByteReader): ExtentAd {
    val length = reader.u32()
    val location = reader.u32()
    return ExtentAd(length, location)
}

/** long_ad (ECMA-167 §4.14.14.2): partition-relative block address + which partition it's relative to. */
internal data class LongAd(val length: Long, val logicalBlockNumber: Long, val partitionReferenceNumber: Int)

internal fun readLongAd(reader: ByteReader): LongAd {
    val length = reader.u32()
    val block = reader.u32()
    val partitionRef = reader.u16()
    reader.skip(6) // implementationUse
    return LongAd(length, block, partitionRef)
}

/** short_ad (ECMA-167 §4.14.14.1): partition-relative block address, implicit partition (always partition 0 here). */
internal data class ShortAd(val length: Long, val logicalBlockNumber: Long)

internal fun readShortAd(reader: ByteReader): ShortAd {
    val raw = reader.u32()
    val length = raw and 0x3FFFFFFFL // top 2 bits encode the allocation/extent type, not part of the byte length
    val block = reader.u32()
    return ShortAd(length, block)
}

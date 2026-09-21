package de.ble1st.connectias.dvd.udf

/** ECMA-167 §3.10.3 — gives the physical starting sector of the (single, for DVD-Video) partition. */
internal data class UdfPartitionDescriptor(
    val partitionNumber: Int,
    val partitionStartingLocation: Long,
    val partitionLength: Long,
)

internal fun parsePartitionDescriptor(data: ByteArray): UdfPartitionDescriptor {
    val reader = ByteReader(data, 16) // skip tag
    reader.skip(4) // volumeDescriptorSequenceNumber
    reader.skip(2) // partitionFlags
    val partitionNumber = reader.u16()
    reader.skip(32) // partitionContents (regid)
    reader.skip(128) // partitionContentsUse
    reader.skip(4) // accessType
    val start = reader.u32()
    val length = reader.u32()
    return UdfPartitionDescriptor(partitionNumber, start, length)
}

/** ECMA-167 §3.10.6 — its logicalVolumeContentsUse field is a long_ad pointing at the File Set Descriptor. */
internal data class UdfLogicalVolumeDescriptor(val fileSetDescriptorLocation: LongAd)

internal fun parseLogicalVolumeDescriptor(data: ByteArray): UdfLogicalVolumeDescriptor {
    val reader = ByteReader(data, 16)
    reader.skip(4) // volumeDescriptorSequenceNumber
    reader.skip(64) // descriptorCharacterSet
    reader.skip(128) // logicalVolumeIdentifier
    reader.skip(4) // logicalBlockSize
    reader.skip(32) // domainIdentifier
    val fileSetDescriptorLocation = readLongAd(reader) // logicalVolumeContentsUse
    return UdfLogicalVolumeDescriptor(fileSetDescriptorLocation)
}

/** ECMA-167 §4.14.1 — its rootDirectoryICB points at the File Entry for the disc's root directory. */
internal data class UdfFileSetDescriptor(val rootDirectoryIcb: LongAd)

internal fun parseFileSetDescriptor(data: ByteArray): UdfFileSetDescriptor {
    val reader = ByteReader(data, 16)
    reader.skip(12) // recordingDateAndTime
    reader.skip(2 + 2) // interchangeLevel, maximumInterchangeLevel
    reader.skip(4 + 4) // characterSetList, maximumCharacterSetList
    reader.skip(4 + 4) // fileSetNumber, fileSetDescriptorNumber
    reader.skip(64) // logicalVolumeIdentifierCharacterSet
    reader.skip(128) // logicalVolumeIdentifier
    reader.skip(64) // fileSetCharacterSet
    reader.skip(32) // fileSetIdentifier
    reader.skip(32) // copyrightFileIdentifier
    reader.skip(32) // abstractFileIdentifier
    val rootDirectoryIcb = readLongAd(reader)
    return UdfFileSetDescriptor(rootDirectoryIcb)
}

internal enum class UdfAllocationType { SHORT_AD, LONG_AD, EMBEDDED, UNSUPPORTED }

/** ECMA-167 §4.14.9 — describes one file/directory: its size and where its data extents live. */
internal data class UdfFileEntry(
    val informationLength: Long,
    val allocationType: UdfAllocationType,
    val allocationDescriptorsData: ByteArray,
)

internal fun parseFileEntry(data: ByteArray): UdfFileEntry {
    val icbTagReader = ByteReader(data, 16)
    icbTagReader.skip(4 + 2 + 2 + 2 + 1 + 1 + 6) // up to icbTag.flags
    val icbFlags = icbTagReader.u16()
    val allocationType = when (icbFlags and 0x7) {
        0 -> UdfAllocationType.SHORT_AD
        1 -> UdfAllocationType.LONG_AD
        3 -> UdfAllocationType.EMBEDDED
        else -> UdfAllocationType.UNSUPPORTED
    }

    // icbTag is 20 bytes (16..36); informationLength (u64) follows uid/gid/permissions/fileLinkCount/
    // recordFormat/recordDisplayAttributes/recordLength (20 more bytes) at offset 56.
    val reader = ByteReader(data, 56)
    val informationLength = reader.u64()
    reader.skip(8) // logicalBlocksRecorded
    reader.skip(12 * 3) // accessDateAndTime, modificationDateAndTime, attributeDateAndTime
    reader.skip(4) // checkpoint
    reader.skip(16) // extendedAttributeICB (long_ad)
    reader.skip(32) // implementationIdentifier
    reader.skip(8) // uniqueID
    val lengthOfExtendedAttributes = reader.u32().toInt()
    val lengthOfAllocationDescriptors = reader.u32().toInt()
    reader.skip(lengthOfExtendedAttributes)
    val allocationDescriptorsData = reader.bytes(lengthOfAllocationDescriptors)

    return UdfFileEntry(informationLength, allocationType, allocationDescriptorsData)
}

internal data class UdfDirent(val name: String, val isDirectory: Boolean, val icb: LongAd)

/** Parses a directory's raw data (a sequence of File Identifier Descriptors, ECMA-167 §4.14.4). */
internal fun parseFileIdentifierDescriptors(data: ByteArray): List<UdfDirent> {
    val results = mutableListOf<UdfDirent>()
    var offset = 0
    while (offset + 16 <= data.size) {
        val tag = parseTag(data, offset) ?: break
        if (tag.identifier != UdfTagId.FILE_IDENTIFIER_DESCRIPTOR) break

        val reader = ByteReader(data, offset + 16)
        reader.skip(2) // fileVersionNumber
        val characteristics = reader.u8()
        val fileIdLength = reader.u8()
        val icb = readLongAd(reader)
        val implUseLength = reader.u16()
        reader.skip(implUseLength)

        val isDirectory = (characteristics and 0x02) != 0
        val isDeleted = (characteristics and 0x04) != 0
        val isParent = (characteristics and 0x08) != 0

        val name = if (fileIdLength > 0) decodeDstring(reader.bytes(fileIdLength)) else ""

        val recordLength = 38 + implUseLength + fileIdLength
        offset += (recordLength + 3) / 4 * 4 // each FID is padded to a 4-byte boundary

        if (!isParent && !isDeleted && fileIdLength > 0) {
            results.add(UdfDirent(name, isDirectory, icb))
        }
    }
    return results
}

/** OSTA CS0 "dstring": first byte is a compression id (8 = Latin-1, 16 = 16-bit big-endian Unicode). */
private fun decodeDstring(bytes: ByteArray): String {
    if (bytes.isEmpty()) return ""
    val compressionId = bytes[0].toInt() and 0xFF
    return if (compressionId == 16) {
        val chars = CharArray((bytes.size - 1) / 2) { i ->
            (((bytes[1 + i * 2].toInt() and 0xFF) shl 8) or (bytes[2 + i * 2].toInt() and 0xFF)).toChar()
        }
        String(chars)
    } else {
        String(bytes, 1, bytes.size - 1, Charsets.US_ASCII)
    }
}

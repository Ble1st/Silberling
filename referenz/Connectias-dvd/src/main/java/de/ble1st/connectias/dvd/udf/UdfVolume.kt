package de.ble1st.connectias.dvd.udf

import timber.log.Timber

private const val SECTOR_SIZE = 2048
private const val ANCHOR_SECTOR = 256

/** Abstracts the physical sector source (USB SCSI, a file, whatever) away from the UDF parsing logic. */
internal fun interface SectorSource {
    fun readSectors(lba: Int, count: Int): ByteArray?
}

/**
 * Minimal UDF (ECMA-167) reader: just enough of the descriptor chain — Anchor → Volume Descriptor
 * Sequence → Partition/Logical Volume → File Set → File Entry → File Identifier Descriptors — to
 * walk from the root directory down to the IFO and VOB files under VIDEO_TS and read their bytes.
 *
 * Assumes a single partition with short_ad allocation descriptors, which covers the vast majority
 * of real DVD-Video discs (they're mastered by a handful of authoring tools that all do this).
 */
internal class UdfVolume private constructor(
    private val sectors: SectorSource,
    private val partitionStart: Long,
    private val rootIcb: LongAd,
) {
    internal data class Entry(val name: String, val isDirectory: Boolean, val icb: LongAd)

    fun readRootDirectory(): List<Entry>? = readDirectory(rootIcb)

    fun readDirectory(icb: LongAd): List<Entry>? {
        val entry = readFileEntry(icb) ?: return null
        val data = readFileData(entry) ?: return null
        return parseFileIdentifierDescriptors(data).map { Entry(it.name, it.isDirectory, it.icb) }
    }

    fun readFile(icb: LongAd): ByteArray? {
        val entry = readFileEntry(icb) ?: return null
        return readFileData(entry)
    }

    fun fileSize(icb: LongAd): Long? = readFileEntry(icb)?.informationLength

    private fun readFileEntry(icb: LongAd): UdfFileEntry? {
        val lba = (partitionStart + icb.logicalBlockNumber).toInt()
        val data = sectors.readSectors(lba, 1) ?: return null
        val tag = parseTag(data) ?: return null
        if (tag.identifier != UdfTagId.FILE_ENTRY && tag.identifier != UdfTagId.EXTENDED_FILE_ENTRY) {
            Timber.w("UDF: Erwartete File Entry bei LBA=%d, fand Tag=%d", lba, tag.identifier)
            return null
        }
        return parseFileEntry(data)
    }

    private fun readFileData(entry: UdfFileEntry): ByteArray? {
        if (entry.allocationType != UdfAllocationType.SHORT_AD) {
            Timber.w("UDF: Nicht unterstützter Allocation-Typ %s (nur SHORT_AD implementiert)", entry.allocationType)
            return null
        }
        val output = ByteArray(entry.informationLength.toInt())
        val reader = ByteReader(entry.allocationDescriptorsData)
        var written = 0
        while (reader.remaining >= 8 && written < output.size) {
            val extent = readShortAd(reader)
            if (extent.length == 0L) break
            val blocks = ((extent.length + SECTOR_SIZE - 1) / SECTOR_SIZE).toInt()
            val lba = (partitionStart + extent.logicalBlockNumber).toInt()
            val chunk = sectors.readSectors(lba, blocks) ?: return null
            val toCopy = minOf(extent.length.toInt(), output.size - written)
            System.arraycopy(chunk, 0, output, written, toCopy)
            written += toCopy
        }
        return output
    }

    companion object {
        fun open(sectors: SectorSource): UdfVolume? {
            val anchorData = sectors.readSectors(ANCHOR_SECTOR, 1)
            if (anchorData == null) {
                Timber.e("UDF: Anchor-Sektor %d nicht lesbar", ANCHOR_SECTOR)
                return null
            }
            val anchorTag = parseTag(anchorData)
            if (anchorTag == null || anchorTag.identifier != UdfTagId.ANCHOR_VOLUME_DESCRIPTOR_POINTER) {
                Timber.e("UDF: Kein gültiger Anchor-Deskriptor bei Sektor %d", ANCHOR_SECTOR)
                return null
            }
            val mainVds = readExtentAd(ByteReader(anchorData, 16))
            Timber.i("UDF: Anchor OK, Volume Descriptor Sequence bei LBA=%d (%d Bytes)", mainVds.location, mainVds.length)

            var partition: UdfPartitionDescriptor? = null
            var logicalVolume: UdfLogicalVolumeDescriptor? = null
            val vdsBlocks = ((mainVds.length + SECTOR_SIZE - 1) / SECTOR_SIZE).toInt()
            for (i in 0 until vdsBlocks) {
                val lba = (mainVds.location + i).toInt()
                val descriptorData = sectors.readSectors(lba, 1) ?: continue
                val tag = parseTag(descriptorData) ?: continue
                when (tag.identifier) {
                    UdfTagId.PARTITION_DESCRIPTOR -> partition = parsePartitionDescriptor(descriptorData)
                    UdfTagId.LOGICAL_VOLUME_DESCRIPTOR -> logicalVolume = parseLogicalVolumeDescriptor(descriptorData)
                }
                if (tag.identifier == UdfTagId.TERMINATING_DESCRIPTOR) break
            }

            if (partition == null || logicalVolume == null) {
                Timber.e("UDF: Partition- oder Logical-Volume-Deskriptor nicht in der VDS gefunden")
                return null
            }
            Timber.i(
                "UDF: Partition-Start=LBA %d, Länge=%d Blöcke",
                partition.partitionStartingLocation,
                partition.partitionLength,
            )

            val fsdLba = (partition.partitionStartingLocation + logicalVolume.fileSetDescriptorLocation.logicalBlockNumber).toInt()
            val fsdData = sectors.readSectors(fsdLba, 1)
            if (fsdData == null) {
                Timber.e("UDF: File Set Descriptor bei LBA %d nicht lesbar", fsdLba)
                return null
            }
            val fsdTag = parseTag(fsdData)
            if (fsdTag == null || fsdTag.identifier != UdfTagId.FILE_SET_DESCRIPTOR) {
                Timber.e("UDF: Kein gültiger File Set Descriptor bei LBA %d", fsdLba)
                return null
            }
            val fileSet = parseFileSetDescriptor(fsdData)
            Timber.i("UDF: File Set Descriptor OK, Root-ICB Block=%d", fileSet.rootDirectoryIcb.logicalBlockNumber)

            return UdfVolume(sectors, partition.partitionStartingLocation, fileSet.rootDirectoryIcb)
        }
    }
}

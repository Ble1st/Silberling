package de.ble1st.connectias.dvd.usb

import java.nio.ByteBuffer
import java.nio.ByteOrder

/** USB Mass Storage Bulk-Only Transport (BBB): Command/Status Block Wrapper framing. */
private const val CBW_SIGNATURE = 0x43425355 // "USBC"
private const val CSW_SIGNATURE = 0x53425355 // "USBS"
internal const val CBW_LENGTH = 31
internal const val CSW_LENGTH = 13

internal enum class Direction { IN, OUT, NONE }

internal fun buildCbw(tag: Int, dataLength: Int, direction: Direction, lun: Int, cdb: ByteArray): ByteArray {
    require(cdb.size <= 16) { "CDB darf höchstens 16 Byte lang sein" }
    val buffer = ByteBuffer.allocate(CBW_LENGTH).order(ByteOrder.LITTLE_ENDIAN)
    buffer.putInt(CBW_SIGNATURE)
    buffer.putInt(tag)
    buffer.putInt(dataLength)
    buffer.put(if (direction == Direction.IN) 0x80.toByte() else 0x00)
    buffer.put(lun.toByte())
    buffer.put(cdb.size.toByte())
    buffer.put(cdb)
    repeat(16 - cdb.size) { buffer.put(0) }
    return buffer.array()
}

internal data class Csw(val tag: Int, val dataResidue: Int, val status: Int)

internal fun parseCsw(bytes: ByteArray): Csw? {
    if (bytes.size < CSW_LENGTH) return null
    val buffer = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
    if (buffer.int != CSW_SIGNATURE) return null
    val tag = buffer.int
    val residue = buffer.int
    val status = buffer.get().toInt() and 0xFF
    return Csw(tag, residue, status)
}

internal fun cdbInquiry(allocationLength: Int = 36): ByteArray =
    byteArrayOf(0x12, 0x00, 0x00, 0x00, allocationLength.toByte(), 0x00)

internal fun cdbTestUnitReady(): ByteArray =
    byteArrayOf(0x00, 0x00, 0x00, 0x00, 0x00, 0x00)

internal fun cdbReadCapacity10(): ByteArray =
    byteArrayOf(0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0)

/** READ(10): liest [blockCount] logische Blöcke ab [lba]. Für optische Laufwerke: 1 Block = 2048 Byte. */
internal fun cdbRead10(lba: Int, blockCount: Int): ByteArray {
    val cdb = ByteArray(10)
    cdb[0] = 0x28
    cdb[2] = (lba ushr 24).toByte()
    cdb[3] = (lba ushr 16).toByte()
    cdb[4] = (lba ushr 8).toByte()
    cdb[5] = lba.toByte()
    cdb[7] = (blockCount ushr 8).toByte()
    cdb[8] = blockCount.toByte()
    return cdb
}

/**
 * START STOP UNIT (0x1B). Für Eject: loadEject=true, start=false → Schublade öffnen / Medium
 * auswerfen. loadEject=true, start=true würde die Schublade wieder einziehen.
 */
internal fun cdbStartStopUnit(loadEject: Boolean, start: Boolean): ByteArray {
    val cdb = ByteArray(6)
    cdb[0] = 0x1B
    cdb[4] = (((if (loadEject) 1 else 0) shl 1) or (if (start) 1 else 0)).toByte()
    return cdb
}

/** PREVENT ALLOW MEDIUM REMOVAL (0x1E). prevent=false gibt ein evtl. gesperrtes Medium wieder frei. */
internal fun cdbPreventAllowMediumRemoval(prevent: Boolean): ByteArray {
    val cdb = ByteArray(6)
    cdb[0] = 0x1E
    cdb[4] = if (prevent) 0x01 else 0x00
    return cdb
}

internal fun cdbRequestSense(allocationLength: Int = 18): ByteArray =
    byteArrayOf(0x03, 0x00, 0x00, 0x00, allocationLength.toByte(), 0x00)

/** Fixed-format SCSI sense data (SPC), as returned by REQUEST SENSE. */
internal data class SenseData(val senseKey: Int, val additionalSenseCode: Int, val additionalSenseCodeQualifier: Int)

internal fun parseSenseData(bytes: ByteArray): SenseData? {
    if (bytes.size < 14) return null
    return SenseData(
        senseKey = bytes[2].toInt() and 0x0F,
        additionalSenseCode = bytes[12].toInt() and 0xFF,
        additionalSenseCodeQualifier = bytes[13].toInt() and 0xFF,
    )
}

/** REPORT KEY/SEND KEY key-format values (SFF8090/MMC), see [cdbReportKey]/[cdbSendKey]. */
internal object CssKeyFormat {
    const val AGID = 0x00
    const val CHALLENGE = 0x01
    const val KEY1 = 0x02
    const val KEY2 = 0x03
    const val TITLE = 0x04
    const val INVALIDATE_AGID = 0x3F
}

private const val GPCMD_REPORT_KEY = 0xA4
private const val GPCMD_SEND_KEY = 0xA3
private const val GPCMD_READ_DVD_STRUCTURE = 0xAD
private const val DVD_STRUCT_DISCKEY = 0x02

/** Full disc-key structure = 4-byte header + 2048-byte disc key. */
internal const val DISC_KEY_STRUCT_SIZE = 2048
internal const val DISC_KEY_ALLOC = DISC_KEY_STRUCT_SIZE + 4

/**
 * READ DVD STRUCTURE (0xAD), format = disc key (0x02). The drive returns [DISC_KEY_ALLOC] bytes:
 * a 4-byte header (2-byte length + 2 reserved) followed by the 2048-byte (bus-key-shuffled) disc key.
 */
internal fun cdbReadDiscKey(agid: Int): ByteArray {
    val cdb = ByteArray(12)
    cdb[0] = GPCMD_READ_DVD_STRUCTURE.toByte()
    cdb[7] = DVD_STRUCT_DISCKEY.toByte()
    cdb[8] = (DISC_KEY_ALLOC ushr 8).toByte()
    cdb[9] = DISC_KEY_ALLOC.toByte()
    cdb[10] = (agid shl 6).toByte()
    return cdb
}

/**
 * REPORT KEY (0xA4), format = title key (0x04), for the sector at [lba]. Returns 12 bytes; the
 * 5-byte (bus-key-shuffled) title key is at offset 5. Unlike the AUTHENTICATE key formats, the
 * title-key CDB also carries the LBA in bytes 2..5.
 */
internal fun cdbReportTitleKey(agid: Int, lba: Int): ByteArray {
    val cdb = ByteArray(12)
    cdb[0] = GPCMD_REPORT_KEY.toByte()
    cdb[2] = (lba ushr 24).toByte()
    cdb[3] = (lba ushr 16).toByte()
    cdb[4] = (lba ushr 8).toByte()
    cdb[5] = lba.toByte()
    cdb[8] = 0x00
    cdb[9] = 0x0C
    cdb[10] = ((agid shl 6) or CssKeyFormat.TITLE).toByte()
    return cdb
}

/**
 * REPORT KEY (0xA4) and SEND KEY (0xA3) share a 12-byte CDB (MMC): LBA at [2..5] (unused for
 * CSS authentication), allocation/parameter-list length at [8..9] (big-endian), and
 * AGID (bits 7-6) | KeyFormat (bits 5-0) at [10].
 */
private fun cdbKeyExchange(opcode: Int, keyFormat: Int, agid: Int, length: Int): ByteArray {
    val cdb = ByteArray(12)
    cdb[0] = opcode.toByte()
    cdb[8] = (length ushr 8).toByte()
    cdb[9] = length.toByte()
    cdb[10] = ((agid shl 6) or keyFormat).toByte()
    return cdb
}

internal fun cdbReportKey(keyFormat: Int, agid: Int, allocationLength: Int): ByteArray =
    cdbKeyExchange(GPCMD_REPORT_KEY, keyFormat, agid, allocationLength)

internal fun cdbSendKey(keyFormat: Int, agid: Int, parameterListLength: Int): ByteArray =
    cdbKeyExchange(GPCMD_SEND_KEY, keyFormat, agid, parameterListLength)

internal fun senseKeyName(key: Int): String = when (key) {
    0x0 -> "NO SENSE"
    0x1 -> "RECOVERED ERROR"
    0x2 -> "NOT READY"
    0x3 -> "MEDIUM ERROR"
    0x4 -> "HARDWARE ERROR"
    0x5 -> "ILLEGAL REQUEST"
    0x6 -> "UNIT ATTENTION"
    0x7 -> "DATA PROTECT"
    0xB -> "ABORTED COMMAND"
    else -> "UNKNOWN(0x%X)".format(key)
}

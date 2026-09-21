package de.ble1st.connectias.dvd.usb

import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbEndpoint
import android.hardware.usb.UsbInterface
import timber.log.Timber

private const val MASS_STORAGE_CLASS = 0x08
private const val BULK_ONLY_PROTOCOL = 0x50
private const val TRANSFER_TIMEOUT_MS = 5000

/** Conservative per-request cap so a single bulkTransfer() stays well within what every USB host controller handles reliably. */
private const val MAX_BLOCKS_PER_TRANSFER = 32

// USB control-request constants (see USB 2.0 spec §9.4, Mass Storage BOT spec §3.1).
private const val REQUEST_TYPE_STANDARD_ENDPOINT_OUT = 0x02
private const val REQUEST_TYPE_CLASS_INTERFACE_OUT = 0x21
private const val REQUEST_CLEAR_FEATURE = 0x01
private const val FEATURE_ENDPOINT_HALT = 0x00
private const val REQUEST_BULK_ONLY_MASS_STORAGE_RESET = 0xFF

/**
 * Raw USB Mass Storage (Bulk-Only Transport) SCSI command channel.
 *
 * Talks directly to the device's Bulk-Only interface via [UsbDeviceConnection.bulkTransfer] —
 * no libaums/filesystem assumptions, since an optical drive uses the MMC command set and a
 * UDF filesystem, not FAT32.
 *
 * Includes BOT-spec error recovery (endpoint STALL clear, Bulk-Only Mass Storage Reset,
 * REQUEST SENSE for diagnostics) so a single flaky command doesn't wedge the whole session —
 * important since we can't assume every drive is as cooperative as the one this was built against.
 */
class UsbMassStorageDevice private constructor(
    private val connection: UsbDeviceConnection,
    private val usbInterface: UsbInterface,
    private val bulkIn: UsbEndpoint,
    private val bulkOut: UsbEndpoint,
) {
    private var tag = 1

    /** SCSI INQUIRY — returns the raw 36-byte response (vendor/product strings at offset 8/16). */
    fun inquiry(): ByteArray? = runCommand(cdbInquiry(), Direction.IN, 36)

    fun testUnitReady(): Boolean = runCommand(cdbTestUnitReady(), Direction.NONE, 0) != null

    /**
     * Wirft das Medium aus (Schublade öffnen). Gibt vorher eine evtl. gesetzte Removal-Sperre
     * frei — manche Laufwerke lehnen START STOP UNIT mit LoEj sonst mit ILLEGAL REQUEST ab.
     * Das Freigeben darf scheitern (nicht jedes Gerät unterstützt 0x1E), der Eject zählt.
     */
    fun eject(): Boolean {
        runCommand(cdbPreventAllowMediumRemoval(prevent = false), Direction.NONE, 0)
        return runCommand(cdbStartStopUnit(loadEject = true, start = false), Direction.NONE, 0) != null
    }

    /** Zieht die Schublade wieder ein bzw. lädt das Medium. */
    fun loadTray(): Boolean =
        runCommand(cdbStartStopUnit(loadEject = true, start = true), Direction.NONE, 0) != null

    /** Returns (lastLogicalBlockAddress, blockSizeBytes), or null on failure. */
    fun readCapacity(): Pair<Long, Int>? {
        val data = runCommand(cdbReadCapacity10(), Direction.IN, 8) ?: return null
        val lastLba = beInt(data, 0)
        val blockSize = beInt(data, 4)
        return (lastLba.toLong() and 0xFFFFFFFFL) to blockSize
    }

    /** SCSI REPORT KEY (0xA4) — one step of the CSS AUTHENTICATE handshake (see CssAuthenticator). */
    fun reportKey(keyFormat: Int, agid: Int, allocationLength: Int): ByteArray? =
        runCommand(cdbReportKey(keyFormat, agid, allocationLength), Direction.IN, allocationLength)

    /**
     * SCSI SEND KEY (0xA3) — one step of the CSS AUTHENTICATE handshake (see CssAuthenticator).
     * [buffer] must already be the full wire payload (2-byte length header + reserved + data),
     * since the drive is picky about the exact layout, not just the meaningful byte count.
     */
    fun sendKey(keyFormat: Int, agid: Int, buffer: ByteArray): Boolean =
        runCommand(cdbSendKey(keyFormat, agid, buffer.size), Direction.OUT, buffer.size, outData = buffer) != null

    /** READ DVD STRUCTURE (disc key) — returns the raw 2048-byte, still bus-key-shuffled disc-key structure. */
    fun readDiscKeyStructure(agid: Int): ByteArray? {
        val data = runCommand(cdbReadDiscKey(agid), Direction.IN, DISC_KEY_ALLOC) ?: return null
        if (data.size < DISC_KEY_ALLOC) return null
        return data.copyOfRange(4, DISC_KEY_ALLOC)
    }

    /** REPORT KEY (title key) for [lba] — returns the raw 5-byte, still bus-key-shuffled title key. */
    fun reportTitleKey(agid: Int, lba: Int): ByteArray? {
        val data = runCommand(cdbReportTitleKey(agid, lba), Direction.IN, 12) ?: return null
        if (data.size < 10) return null
        return data.copyOfRange(5, 10)
    }

    fun readSector(lba: Int, sectorSize: Int = 2048): ByteArray? = readSectors(lba, count = 1, sectorSize)

    /** Reads [count] consecutive sectors starting at [startLba], transparently chunked into safe-sized transfers. */
    fun readSectors(startLba: Int, count: Int, sectorSize: Int = 2048): ByteArray? {
        if (count <= 0) return ByteArray(0)
        val output = ByteArray(count * sectorSize)
        var lba = startLba
        var remaining = count
        var offset = 0
        while (remaining > 0) {
            val chunkBlocks = minOf(remaining, MAX_BLOCKS_PER_TRANSFER)
            val chunk = runCommand(cdbRead10(lba, chunkBlocks), Direction.IN, chunkBlocks * sectorSize)
            if (chunk == null) {
                Timber.e("USB: readSectors fehlgeschlagen bei LBA=%d (%d Blöcke)", lba, chunkBlocks)
                return null
            }
            System.arraycopy(chunk, 0, output, offset, chunk.size)
            offset += chunk.size
            lba += chunkBlocks
            remaining -= chunkBlocks
        }
        return output
    }

    /** One attempt per BOT phase; on failure this is a signal for [runCommand] to recover and retry. */
    private sealed interface RawResult {
        data class Success(val data: ByteArray) : RawResult
        data class CommandFailed(val cswStatus: Int) : RawResult
        data object TransportError : RawResult
    }

    private fun runCommandOnce(cdb: ByteArray, direction: Direction, dataLength: Int, outData: ByteArray? = null): RawResult {
        val currentTag = tag++
        val cbw = buildCbw(currentTag, dataLength, direction, lun = 0, cdb = cdb)

        val cbwSent = connection.bulkTransfer(bulkOut, cbw, cbw.size, TRANSFER_TIMEOUT_MS)
        if (cbwSent != cbw.size) {
            Timber.e("USB: CBW-Versand fehlgeschlagen (%d/%d Bytes gesendet)", cbwSent, cbw.size)
            return RawResult.TransportError
        }

        var data: ByteArray? = null
        if (dataLength > 0 && direction == Direction.IN) {
            val buffer = ByteArray(dataLength)
            val read = connection.bulkTransfer(bulkIn, buffer, dataLength, TRANSFER_TIMEOUT_MS)
            if (read < 0) {
                Timber.e("USB: Datenphase (IN) fehlgeschlagen")
                return RawResult.TransportError
            }
            data = buffer.copyOf(read)
        } else if (dataLength > 0 && direction == Direction.OUT) {
            val payload = requireNotNull(outData) { "OUT-Datenphase ohne Nutzdaten angefordert" }
            val sent = connection.bulkTransfer(bulkOut, payload, dataLength, TRANSFER_TIMEOUT_MS)
            if (sent != dataLength) {
                Timber.e("USB: Datenphase (OUT) fehlgeschlagen (%d/%d Bytes gesendet)", sent, dataLength)
                return RawResult.TransportError
            }
        }

        val cswBuffer = ByteArray(CSW_LENGTH)
        val cswRead = connection.bulkTransfer(bulkIn, cswBuffer, CSW_LENGTH, TRANSFER_TIMEOUT_MS)
        if (cswRead != CSW_LENGTH) {
            Timber.e("USB: CSW-Empfang fehlgeschlagen (%d Bytes gelesen)", cswRead)
            return RawResult.TransportError
        }

        val csw = parseCsw(cswBuffer)
        if (csw == null) {
            Timber.e("USB: CSW-Signatur ungültig")
            return RawResult.TransportError
        }
        if (csw.status != 0) return RawResult.CommandFailed(csw.status)
        return RawResult.Success(data ?: ByteArray(0))
    }

    /**
     * Runs [cdb], recovering once on failure per the BOT spec: a valid "command failed" CSW
     * (status 1) just needs SENSE data + a retry; a phase error (status 2) or a transport-level
     * failure (no valid CSW at all) means the device's state machine is desynced and needs a
     * full Bulk-Only Mass Storage Reset before retrying.
     */
    private fun runCommand(cdb: ByteArray, direction: Direction, dataLength: Int, outData: ByteArray? = null, isRetry: Boolean = false): ByteArray? {
        return when (val result = runCommandOnce(cdb, direction, dataLength, outData)) {
            is RawResult.Success -> result.data
            is RawResult.CommandFailed -> {
                if (isRetry) {
                    Timber.w("USB: Kommando erneut fehlgeschlagen (CSW-Status=%d), gebe auf", result.cswStatus)
                    return null
                }
                Timber.w("USB: Kommando fehlgeschlagen (CSW-Status=%d)", result.cswStatus)
                logSenseData()
                if (result.cswStatus == 2) massStorageReset() else { clearHalt(bulkIn); clearHalt(bulkOut) }
                runCommand(cdb, direction, dataLength, outData, isRetry = true)
            }
            RawResult.TransportError -> {
                if (isRetry) {
                    Timber.e("USB: Transport-Fehler auch nach Reset, gebe auf")
                    return null
                }
                Timber.w("USB: Transport-Fehler, Bulk-Only-Reset und Wiederholung")
                massStorageReset()
                runCommand(cdb, direction, dataLength, outData, isRetry = true)
            }
        }
    }

    private fun logSenseData() {
        when (val result = runCommandOnce(cdbRequestSense(), Direction.IN, 18)) {
            is RawResult.Success -> {
                val sense = parseSenseData(result.data)
                if (sense != null) {
                    Timber.w(
                        "USB: SENSE KEY=0x%X (%s) ASC=0x%02X ASCQ=0x%02X",
                        sense.senseKey,
                        senseKeyName(sense.senseKey),
                        sense.additionalSenseCode,
                        sense.additionalSenseCodeQualifier,
                    )
                }
            }
            else -> Timber.w("USB: REQUEST SENSE fehlgeschlagen")
        }
    }

    /** CLEAR_FEATURE(ENDPOINT_HALT) — clears a stalled bulk endpoint without resetting the whole session. */
    private fun clearHalt(endpoint: UsbEndpoint) {
        val result = connection.controlTransfer(
            REQUEST_TYPE_STANDARD_ENDPOINT_OUT,
            REQUEST_CLEAR_FEATURE,
            FEATURE_ENDPOINT_HALT,
            endpoint.address,
            null,
            0,
            TRANSFER_TIMEOUT_MS,
        )
        Timber.d("USB: CLEAR_FEATURE(ENDPOINT_HALT) auf 0x%02x -> %d", endpoint.address, result)
    }

    /** Bulk-Only Mass Storage Reset (class-specific request) — resyncs the device's BOT state machine. */
    private fun massStorageReset() {
        val result = connection.controlTransfer(
            REQUEST_TYPE_CLASS_INTERFACE_OUT,
            REQUEST_BULK_ONLY_MASS_STORAGE_RESET,
            0x00,
            usbInterface.id,
            null,
            0,
            TRANSFER_TIMEOUT_MS,
        )
        Timber.w("USB: Bulk-Only Mass Storage Reset -> %d", result)
        clearHalt(bulkIn)
        clearHalt(bulkOut)
    }

    private fun beInt(bytes: ByteArray, offset: Int): Int =
        ((bytes[offset].toInt() and 0xFF) shl 24) or
            ((bytes[offset + 1].toInt() and 0xFF) shl 16) or
            ((bytes[offset + 2].toInt() and 0xFF) shl 8) or
            (bytes[offset + 3].toInt() and 0xFF)

    companion object {
        /** Finds the Bulk-Only Mass Storage interface on [device] and claims it, or null if none exists. */
        fun open(connection: UsbDeviceConnection, device: UsbDevice): UsbMassStorageDevice? {
            for (i in 0 until device.interfaceCount) {
                val iface: UsbInterface = device.getInterface(i)
                if (iface.interfaceClass != MASS_STORAGE_CLASS || iface.interfaceProtocol != BULK_ONLY_PROTOCOL) {
                    continue
                }

                var inEndpoint: UsbEndpoint? = null
                var outEndpoint: UsbEndpoint? = null
                for (e in 0 until iface.endpointCount) {
                    val endpoint = iface.getEndpoint(e)
                    if (endpoint.type != UsbConstants.USB_ENDPOINT_XFER_BULK) continue
                    if (endpoint.direction == UsbConstants.USB_DIR_IN) inEndpoint = endpoint else outEndpoint = endpoint
                }

                if (inEndpoint == null || outEndpoint == null) {
                    Timber.w("USB: Mass-Storage-Interface ohne passende Bulk-Endpoints")
                    continue
                }
                if (!connection.claimInterface(iface, true)) {
                    Timber.w("USB: claimInterface() fehlgeschlagen")
                    continue
                }
                return UsbMassStorageDevice(connection, iface, inEndpoint, outEndpoint)
            }
            Timber.w("USB: Kein Bulk-Only-Mass-Storage-Interface auf %s gefunden", device.deviceName)
            return null
        }
    }
}

package de.ble1st.connectias.dvd.css

import de.ble1st.connectias.dvd.usb.CssKeyFormat
import de.ble1st.connectias.dvd.usb.UsbMassStorageDevice
import timber.log.Timber

/**
 * Result of a successful [CssAuthenticator.authenticate]. [agid] is passed to
 * [CssAuthenticator.invalidate] when done; [busKey] (5 bytes, 0..255) is the session key needed
 * to de-shuffle disc/title keys read from the drive in the same session (see [CssTitleKeyProvider]).
 */
internal data class CssSession(val agid: Int, val busKey: IntArray) {
    override fun equals(other: Any?): Boolean =
        this === other || (other is CssSession && agid == other.agid && busKey.contentEquals(other.busKey))

    override fun hashCode(): Int = 31 * agid + busKey.contentHashCode()
}

/**
 * Performs the SCSI CSS AUTHENTICATE handshake (REPORT KEY/SEND KEY, ports libdvdcss's
 * `GetBusKey()` from src/css.c against our own Bulk-Only Transport instead of an OS ioctl).
 *
 * libdvdcss's stream-mode (`dvdcss_open_stream`, used by the native JNI bridge) never performs
 * this handshake itself — it only software-cracks CSS keys from sector bytes it's handed. But
 * real drive firmware refuses to release CSS-scrambled sectors via plain READ(10) until this
 * handshake has completed (SCSI sense KEY=0x5 ASC=0x6F ASCQ=0x03 "key not established" otherwise)
 * — so we run it ourselves once per USB session, before the drive is asked for VOB sectors.
 *
 * Byte order note: the drive's key1/challenge/key2 fields travel over the wire in reverse byte
 * order relative to how [CssCryptKey.cryptKey] consumes/produces them — this mirrors GetBusKey()
 * exactly, reversal included, since a single flipped array would make SEND KEY(key2) get silently
 * rejected by the drive with no useful diagnostic.
 */
internal object CssAuthenticator {

    fun authenticate(device: UsbMassStorageDevice): CssSession? {
        val agid = allocateAgid(device) ?: return null

        // "Any values should work" (libdvdcss) — a fixed, non-secret challenge is fine since the
        // whole point of the exchange is proving we know the CSS player-key algorithm, not secrecy
        // of the challenge itself.
        val hostChallenge = IntArray(10) { it }
        val reversedChallenge = IntArray(10) { hostChallenge[9 - it] }
        if (!device.sendKey(CssKeyFormat.CHALLENGE, agid, challengeSendBuffer(reversedChallenge))) {
            Timber.e("CSS: SEND KEY (challenge) fehlgeschlagen")
            invalidate(device, agid)
            return null
        }

        val key1Response = device.reportKey(CssKeyFormat.KEY1, agid, allocationLength = 12)
        if (key1Response == null || key1Response.size < 9) {
            Timber.e("CSS: REPORT KEY (key1) fehlgeschlagen")
            invalidate(device, agid)
            return null
        }
        val key1 = IntArray(5) { key1Response.byteAt(8 - it) }

        var variant = -1
        for (candidate in 0 until 32) {
            if (CssCryptKey.cryptKey(0, candidate, hostChallenge).contentEquals(key1)) {
                variant = candidate
                break
            }
        }
        if (variant == -1) {
            Timber.e("CSS: Laufwerk hat sich nicht authentifiziert (kein passender Variant unter 32)")
            invalidate(device, agid)
            return null
        }
        Timber.d("CSS: Laufwerk authentifiziert, Variant=%d", variant)

        val challengeResponse = device.reportKey(CssKeyFormat.CHALLENGE, agid, allocationLength = 16)
        if (challengeResponse == null || challengeResponse.size < 14) {
            Timber.e("CSS: REPORT KEY (challenge) fehlgeschlagen")
            invalidate(device, agid)
            return null
        }
        val driveChallenge = IntArray(10) { challengeResponse.byteAt(13 - it) }

        val key2 = CssCryptKey.cryptKey(1, variant, driveChallenge)
        val reversedKey2 = IntArray(5) { key2[4 - it] }
        if (!device.sendKey(CssKeyFormat.KEY2, agid, key2SendBuffer(reversedKey2))) {
            Timber.e("CSS: SEND KEY (key2) fehlgeschlagen — Laufwerk hat Authentifizierung abgelehnt")
            invalidate(device, agid)
            return null
        }

        // Bus key: needed to de-shuffle disc/title keys the drive returns in this session
        // (see CssTitleKeyProvider). The drive stays authenticated (ASF=1) after this, so plain
        // READ(10) of scrambled sectors works too.
        val busKeyInput = IntArray(10) { if (it < 5) key1[it] else key2[it - 5] }
        val busKey = CssCryptKey.cryptKey(2, variant, busKeyInput)
        Timber.i(
            "CSS: Authentifizierung erfolgreich (AGID=%d, BusKey=%s)",
            agid,
            busKey.joinToString(":") { "%02x".format(it) },
        )
        return CssSession(agid, busKey)
    }

    fun invalidate(device: UsbMassStorageDevice, agid: Int) {
        device.reportKey(CssKeyFormat.INVALIDATE_AGID, agid, allocationLength = 0)
    }

    /** Requests a fresh AGID; on failure, invalidates AGIDs 0..3 in turn to clear a hung session and retries. */
    private fun allocateAgid(device: UsbMassStorageDevice): Int? {
        var response = device.reportKey(CssKeyFormat.AGID, agid = 0, allocationLength = 8)
        for (i in 0 until 4) {
            if (response != null) break
            Timber.w("CSS: REPORT KEY (AGID) fehlgeschlagen, invalidiere AGID %d und versuche erneut", i)
            device.reportKey(CssKeyFormat.INVALIDATE_AGID, agid = i, allocationLength = 0)
            response = device.reportKey(CssKeyFormat.AGID, agid = i, allocationLength = 8)
        }
        if (response == null || response.size < 8) {
            Timber.e("CSS: konnte keine AGID erhalten")
            return null
        }
        return (response.byteAt(7) ushr 6) and 0x3
    }

    /** SEND KEY(challenge) wire payload: 2-byte length header (0x000E) + 2 reserved + 10-byte challenge, in a 16-byte buffer (MMC field width; matches libdvdcss's ioctl_SendChallenge byte-for-byte). */
    private fun challengeSendBuffer(reversedChallenge: IntArray): ByteArray {
        val buffer = ByteArray(16)
        buffer[1] = 0x0E
        for (i in reversedChallenge.indices) buffer[4 + i] = reversedChallenge[i].toByte()
        return buffer
    }

    /** SEND KEY(key2) wire payload: 2-byte length header (0x000A) + 2 reserved + 5-byte key2, in a 12-byte buffer (matches libdvdcss's ioctl_SendKey2 byte-for-byte). */
    private fun key2SendBuffer(reversedKey2: IntArray): ByteArray {
        val buffer = ByteArray(12)
        buffer[1] = 0x0A
        for (i in reversedKey2.indices) buffer[4 + i] = reversedKey2[i].toByte()
        return buffer
    }

    private fun ByteArray.byteAt(index: Int): Int = this[index].toInt() and 0xFF
}

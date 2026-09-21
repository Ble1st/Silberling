package de.ble1st.connectias.dvd.css

import de.ble1st.connectias.dvd.usb.UsbMassStorageDevice
import timber.log.Timber

private const val MAX_ATTEMPTS = 10

/**
 * Wraps [device] with the CSS AUTHENTICATE handshake and automatic re-authentication on a failed
 * read. Some drives don't stick on the very first handshake — observed in practice right after a
 * UNIT ATTENTION from the drive having just been connected — so a failed [readSectors] call
 * invalidates the AGID, re-authenticates, and retries, up to [MAX_ATTEMPTS] times total.
 */
internal class CssAuthenticatedSectorSource(private val device: UsbMassStorageDevice) {

    var session: CssSession? = CssAuthenticator.authenticate(device)
        private set

    fun readSectors(lba: Int, count: Int): ByteArray? {
        var result: ByteArray? = null
        var attempt = 0
        while (result == null && attempt < MAX_ATTEMPTS) {
            result = device.readSectors(lba, count)
            if (result == null) {
                attempt++
                Timber.w("CSS: Sektor-Read fehlgeschlagen (LBA=%d), re-authentifiziere (Versuch %d/%d)", lba, attempt, MAX_ATTEMPTS)
                session?.let { CssAuthenticator.invalidate(device, it.agid) }
                session = CssAuthenticator.authenticate(device)
            }
        }
        return result
    }

    /** Invalidates the current AGID, if any. Safe to call even if authentication never succeeded. */
    fun close() {
        session?.let { CssAuthenticator.invalidate(device, it.agid) }
        session = null
    }
}

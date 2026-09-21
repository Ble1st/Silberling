package de.ble1st.connectias.dvd.css

import de.ble1st.connectias.dvd.usb.UsbMassStorageDevice
import timber.log.Timber

/**
 * Retrieves CSS title keys directly from the (authenticated) drive over SCSI, instead of letting
 * libdvdcss guess them by scanning VOBs. Feeds the patched libdvdcss title-key hook (see
 * `dvd_bridge.c` / `dvdcss_set_stream_titlekey_cb`).
 *
 * Mirrors libdvdcss's device-mode `dvdcss_disckey`/`dvdcss_titlekey` flow, ported onto our USB
 * transport:
 *  - disc key (once): GetBusKey → READ DVD STRUCTURE(disc key) → de-shuffle with the session bus
 *    key → try player keys ([CssCrypto.decryptDiscKey]).
 *  - title key (per LBA): fresh GetBusKey → REPORT KEY(title, lba) → de-shuffle → decrypt with the
 *    disc key. A fresh authentication per title is required because the bus key must match the key
 *    read in the same session (same reason libdvdcss re-auths each time).
 *
 * All methods are synchronized: the hook is called from libdvdcss on the block-pump thread, which
 * also drives plain sector reads on the same device — serialize to keep the drive's session state
 * coherent.
 */
internal class CssTitleKeyProvider(private val device: UsbMassStorageDevice) {

    private var discKey: IntArray? = null
    private var discKeyAttempted = false

    @Synchronized
    private fun ensureDiscKey(): IntArray? {
        if (discKeyAttempted) return discKey
        discKeyAttempted = true

        val session = CssAuthenticator.authenticate(device)
        if (session == null) {
            Timber.w("CSS: Disc-Key — Authentifizierung fehlgeschlagen")
            return null
        }
        val struct = device.readDiscKeyStructure(session.agid)
        if (struct == null) {
            Timber.w("CSS: READ DVD STRUCTURE (Disc-Key) fehlgeschlagen")
            return null
        }
        // De-shuffle the 2048-byte structure with the session bus key, then recover via player keys.
        val shuffled = IntArray(struct.size) { (struct[it].toInt() and 0xFF) xor session.busKey[4 - (it % 5)] }
        val recovered = CssCrypto.decryptDiscKey(shuffled)
        if (recovered == null) {
            Timber.w("CSS: Disc-Key mit keinem Player-Key entschlüsselbar")
        } else {
            Timber.i("CSS: Disc-Key beschafft: %s", recovered.joinToString(":") { "%02x".format(it) })
        }
        discKey = recovered
        return recovered
    }

    /**
     * Returns the 5-byte final title key for the title starting at [lba] (all zeros = unencrypted
     * title), or null if it couldn't be retrieved (caller then falls back to cracking).
     */
    @Synchronized
    fun titleKey(lba: Int): ByteArray? {
        val dk = ensureDiscKey() ?: return null

        val session = CssAuthenticator.authenticate(device)
        if (session == null) {
            Timber.w("CSS: Title-Key (LBA=%d) — Authentifizierung fehlgeschlagen", lba)
            return null
        }
        val raw = device.reportTitleKey(session.agid, lba)
        if (raw == null) {
            Timber.w("CSS: REPORT KEY (Title-Key, LBA=%d) fehlgeschlagen", lba)
            return null
        }
        val key = IntArray(5) { (raw[it].toInt() and 0xFF) xor session.busKey[4 - (it % 5)] }
        if (key.all { it == 0 }) {
            Timber.d("CSS: Title-Key bei LBA=%d ist leer (unverschlüsselter Titel)", lba)
            return ByteArray(5)
        }
        val title = CssCrypto.decryptTitleKey(dk, key)
        Timber.d("CSS: Title-Key bei LBA=%d beschafft: %s", lba, title.joinToString(":") { "%02x".format(it) })
        return ByteArray(5) { title[it].toByte() }
    }
}

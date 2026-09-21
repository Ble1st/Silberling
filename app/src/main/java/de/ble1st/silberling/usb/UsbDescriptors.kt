package de.ble1st.silberling.usb

import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice

data class EndpointDesc(val address: Int, val type: Int, val maxPacketSize: Int, val interval: Int) {
    val isIn: Boolean get() = address and 0x80 != 0
    val isBulk: Boolean get() = type == UsbConstants.USB_ENDPOINT_XFER_BULK

    override fun toString(): String =
        "EP 0x%02X %s %s max %d B, Intervall %d".format(address, if (isIn) "IN " else "OUT", UsbDescriptors.typeName(type), maxPacketSize, interval)
}

/** [index] is the position for [UsbDevice.getInterface]; [id] is bInterfaceNumber. */
data class InterfaceDesc(
    val index: Int,
    val id: Int,
    val alternateSetting: Int,
    val interfaceClass: Int,
    val subclass: Int,
    val protocol: Int,
    val endpoints: List<EndpointDesc>,
) {
    override fun toString(): String =
        "Interface #%d (Nr. %d, Alt %d) Klasse 0x%02X/%02X/%02X %s".format(
            index, id, alternateSetting, interfaceClass, subclass, protocol, UsbDescriptors.interfaceKind(interfaceClass, subclass, protocol),
        )
}

data class BulkOnlySelection(val iface: InterfaceDesc, val bulkIn: EndpointDesc, val bulkOut: EndpointDesc)

sealed interface SelectionResult {
    data class Found(val selection: BulkOnlySelection) : SelectionResult
    data class NotFound(val reason: String) : SelectionResult
}

object UsbDescriptors {
    const val CLASS_MASS_STORAGE = 0x08
    const val PROTOCOL_BULK_ONLY = 0x50
    const val PROTOCOL_UAS = 0x62

    /** Optical drives use MMC-2 (0x02), SFF-8070i (0x05) or SCSI transparent (0x06); prefer in that order of commonness. */
    private val SUBCLASS_PREFERENCE = listOf(0x06, 0x02, 0x05)

    fun interfaces(device: UsbDevice): List<InterfaceDesc> = (0 until device.interfaceCount).map { i ->
        val iface = device.getInterface(i)
        InterfaceDesc(
            index = i,
            id = iface.id,
            alternateSetting = iface.alternateSetting,
            interfaceClass = iface.interfaceClass,
            subclass = iface.interfaceSubclass,
            protocol = iface.interfaceProtocol,
            endpoints = (0 until iface.endpointCount).map { e ->
                val ep = iface.getEndpoint(e)
                EndpointDesc(ep.address, ep.type, ep.maxPacketSize, ep.interval)
            },
        )
    }

    fun isMassStorage(device: UsbDevice): Boolean =
        device.deviceClass == CLASS_MASS_STORAGE || interfaces(device).any { it.interfaceClass == CLASS_MASS_STORAGE }

    /**
     * Ranking among several mass-storage devices (e.g. a hub with an NVMe bridge next to the
     * drive): MMC-2/ATAPI or SFF-8070i subclasses are almost always optical, SCSI transparent
     * may be anything. Only INQUIRY (after permission) knows for sure.
     */
    fun opticalScore(ifaces: List<InterfaceDesc>): Int = when {
        ifaces.any { it.interfaceClass == CLASS_MASS_STORAGE && it.subclass in setOf(0x02, 0x05) } -> 2
        ifaces.any { it.interfaceClass == CLASS_MASS_STORAGE && it.protocol == PROTOCOL_BULK_ONLY } -> 1
        else -> 0
    }

    fun select(ifaces: List<InterfaceDesc>): SelectionResult {
        val bot = ifaces
            .filter { it.interfaceClass == CLASS_MASS_STORAGE && it.protocol == PROTOCOL_BULK_ONLY }
            .sortedWith(compareBy({ SUBCLASS_PREFERENCE.indexOf(it.subclass).let { i -> if (i < 0) 99 else i } }, { it.alternateSetting }))
        for (iface in bot) {
            val bulkIn = iface.endpoints.firstOrNull { it.isBulk && it.isIn }
            val bulkOut = iface.endpoints.firstOrNull { it.isBulk && !it.isIn }
            if (bulkIn != null && bulkOut != null) return SelectionResult.Found(BulkOnlySelection(iface, bulkIn, bulkOut))
        }
        val massStorage = ifaces.filter { it.interfaceClass == CLASS_MASS_STORAGE }
        val reason = when {
            massStorage.isEmpty() -> "Das Gerät hat keine USB-Mass-Storage-Schnittstelle (Klasse 08) – kein Laufwerk?"
            bot.isNotEmpty() -> "Bulk-Only-Schnittstelle ohne Bulk-IN/OUT-Endpunkte gefunden – Deskriptoren fehlerhaft"
            massStorage.any { it.protocol == PROTOCOL_UAS } -> "Das Gerät bietet nur UAS (Protokoll 0x62) an, Bulk-Only fehlt – wird noch nicht unterstützt"
            else -> "Mass-Storage mit Protokoll %s wird nicht unterstützt (nur Bulk-Only 0x50)".format(
                massStorage.joinToString { "0x%02X".format(it.protocol) },
            )
        }
        return SelectionResult.NotFound(reason)
    }

    fun label(device: UsbDevice): String {
        val name = listOfNotNull(device.manufacturerName?.trim(), device.productName?.trim()).filter { it.isNotEmpty() }.joinToString(" ")
        return name.ifEmpty { "USB %04X:%04X".format(device.vendorId, device.productId) }
    }

    fun summary(device: UsbDevice): String =
        "%s [%04X:%04X] %s, Klasse 0x%02X, %d Interface(s)".format(
            device.deviceName, device.vendorId, device.productId, label(device), device.deviceClass, device.interfaceCount,
        )

    /** Everything the Android API tells us about [device], one line per item. */
    fun describe(device: UsbDevice, hasPermission: Boolean): String = buildString {
        appendLine("USB-Gerät ${device.deviceName} (id ${device.deviceId})")
        appendLine("  VID:PID %04X:%04X, Version %s".format(device.vendorId, device.productId, device.version))
        appendLine("  Hersteller „${device.manufacturerName}“, Produkt „${device.productName}“")
        val serial = if (hasPermission) runCatching { device.serialNumber }.getOrElse { "nicht lesbar: ${it.message}" } else "(erst nach Berechtigung)"
        appendLine("  Seriennummer: $serial")
        appendLine("  Geräteklasse 0x%02X/%02X/%02X".format(device.deviceClass, device.deviceSubclass, device.deviceProtocol))
        for (c in 0 until device.configurationCount) {
            val cfg = device.getConfiguration(c)
            appendLine(
                "  Konfiguration ${cfg.id} „${cfg.name}“: max. ${cfg.maxPower} mA, " +
                    "${if (cfg.isSelfPowered) "eigene Stromversorgung" else "bus-powered"}, Remote-Wakeup ${cfg.isRemoteWakeup}, " +
                    "${cfg.interfaceCount} Interface(s)",
            )
        }
        for (iface in interfaces(device)) {
            appendLine("  $iface")
            iface.endpoints.forEach { appendLine("    $it") }
        }
    }.trimEnd()

    /** Walks the raw descriptor blob from `UsbDeviceConnection.getRawDescriptors()`. */
    fun describeRaw(raw: ByteArray?): String {
        if (raw == null) return "Rohdeskriptoren nicht verfügbar"
        return buildString {
            appendLine("Rohdeskriptoren (${raw.size} Bytes):")
            var pos = 0
            while (pos + 2 <= raw.size) {
                val len = raw[pos].toInt() and 0xFF
                val type = raw[pos + 1].toInt() and 0xFF
                if (len < 2 || pos + len > raw.size) {
                    appendLine("  @%d: ungültige Länge %d, Rest: %s".format(pos, len, hex(raw, pos, raw.size - pos)))
                    break
                }
                appendLine("  @%-4d %-26s %s".format(pos, descriptorName(type) + decodeRaw(raw, pos, type, len), hex(raw, pos, len)))
                pos += len
            }
        }.trimEnd()
    }

    private fun decodeRaw(raw: ByteArray, pos: Int, type: Int, len: Int): String {
        fun u8(o: Int) = raw[pos + o].toInt() and 0xFF
        fun u16(o: Int) = u8(o) or (u8(o + 1) shl 8)
        return when {
            type == 1 && len >= 18 -> " USB %x.%02x".format(u16(2) shr 8, u16(2) and 0xFF)
            type == 2 && len >= 9 -> " %d mA".format(u8(8) * 2)
            type == 5 && len >= 7 -> " 0x%02X".format(u8(2))
            else -> ""
        }
    }

    private fun descriptorName(type: Int): String = when (type) {
        0x01 -> "DEVICE"
        0x02 -> "CONFIGURATION"
        0x04 -> "INTERFACE"
        0x05 -> "ENDPOINT"
        0x0B -> "INTERFACE_ASSOCIATION"
        0x0F -> "BOS"
        0x21 -> "CLASS(HID/0x21)"
        0x24 -> "CS_INTERFACE"
        0x25 -> "CS_ENDPOINT"
        0x30 -> "SS_EP_COMPANION"
        else -> "TYP 0x%02X".format(type)
    }

    fun interfaceKind(cls: Int, subclass: Int, protocol: Int): String {
        if (cls != CLASS_MASS_STORAGE) return "(keine Mass-Storage)"
        val sub = when (subclass) {
            0x01 -> "RBC"
            0x02 -> "MMC-2/ATAPI"
            0x04 -> "UFI"
            0x05 -> "SFF-8070i"
            0x06 -> "SCSI transparent"
            else -> "Subklasse 0x%02X".format(subclass)
        }
        val proto = when (protocol) {
            0x00, 0x01 -> "CBI"
            PROTOCOL_BULK_ONLY -> "Bulk-Only"
            PROTOCOL_UAS -> "UAS"
            else -> "Protokoll 0x%02X".format(protocol)
        }
        return "(Mass Storage, $sub, $proto)"
    }

    fun typeName(type: Int) = when (type) {
        UsbConstants.USB_ENDPOINT_XFER_CONTROL -> "CONTROL"
        UsbConstants.USB_ENDPOINT_XFER_ISOC -> "ISO"
        UsbConstants.USB_ENDPOINT_XFER_BULK -> "BULK"
        UsbConstants.USB_ENDPOINT_XFER_INT -> "INT"
        else -> "?"
    }

    fun hex(bytes: ByteArray, offset: Int = 0, length: Int = bytes.size): String =
        (offset until offset + length).joinToString(" ") { "%02X".format(bytes[it].toInt() and 0xFF) }
}

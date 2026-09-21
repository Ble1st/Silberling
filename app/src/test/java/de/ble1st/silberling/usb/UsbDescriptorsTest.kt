package de.ble1st.silberling.usb

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class UsbDescriptorsTest {
    private fun bulk(address: Int) = EndpointDesc(address, type = 2, maxPacketSize = 512, interval = 0)

    private fun iface(index: Int, sub: Int, proto: Int, alt: Int = 0, eps: List<EndpointDesc> = listOf(bulk(0x81), bulk(0x02))) =
        InterfaceDesc(index, id = 0, alternateSetting = alt, interfaceClass = 8, subclass = sub, protocol = proto, endpoints = eps)

    @Test
    fun picksBulkOnlyOverUasAlternate() {
        val uas = iface(1, 0x06, UsbDescriptors.PROTOCOL_UAS, alt = 1, eps = listOf(bulk(0x83), bulk(0x04), bulk(0x85), bulk(0x06)))
        val result = UsbDescriptors.select(listOf(uas, iface(0, 0x06, 0x50)))
        val found = (result as SelectionResult.Found).selection
        assertEquals(0, found.iface.index)
        assertEquals(0x81, found.bulkIn.address)
        assertEquals(0x02, found.bulkOut.address)
    }

    @Test
    fun prefersScsiTransparentThenMmc() {
        val result = UsbDescriptors.select(listOf(iface(0, 0x05, 0x50), iface(1, 0x02, 0x50)))
        assertEquals(1, ((result as SelectionResult.Found).selection.iface.index))
    }

    @Test
    fun explainsWhyNothingFits() {
        val uasOnly = UsbDescriptors.select(listOf(iface(0, 0x06, UsbDescriptors.PROTOCOL_UAS)))
        assertTrue((uasOnly as SelectionResult.NotFound).reason.contains("UAS"))
        val hid = UsbDescriptors.select(listOf(InterfaceDesc(0, 0, 0, 3, 1, 1, emptyList())))
        assertTrue((hid as SelectionResult.NotFound).reason.contains("keine USB-Mass-Storage"))
        val noEndpoints = UsbDescriptors.select(listOf(iface(0, 0x06, 0x50, eps = listOf(bulk(0x81)))))
        assertTrue((noEndpoints as SelectionResult.NotFound).reason.contains("Endpunkte"))
    }

    @Test
    fun opticalDriveRanksAboveNvmeBridge() {
        // Real descriptors from the log: JMS583 NVMe bridge (08/06/50 + UAS) vs. Hitachi-LG drive (08/02/50).
        val jms583 = listOf(iface(0, 0x06, 0x50), iface(1, 0x06, UsbDescriptors.PROTOCOL_UAS, alt = 1))
        val hlds = listOf(iface(0, 0x02, 0x50))
        assertTrue(UsbDescriptors.opticalScore(hlds) > UsbDescriptors.opticalScore(jms583))
    }
}

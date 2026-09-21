package de.ble1st.silberling.log

import de.ble1st.silberling.ui.logs.LogFilter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LogLineParserTest {
    // Exactly what format.rs produces (see its prefix_has_seven_whitespace_separated_fields test).
    private val own = "2026-09-21 14:03:22.007 +000012.345678 W   4711 Default_Dispatcher kt/LogSystem         | Nachricht mit | Trenner"

    @Test
    fun parsesOwnFormat() {
        val line = LogLineParser.parse(own)
        assertEquals(LogLevel.WARN, line.level)
        assertEquals("kt/LogSystem", line.module)
        assertEquals("14:03:22.007 W kt/LogSystem | Nachricht mit | Trenner", line.display)
    }

    @Test
    fun parsesLogcatThreadtimeWithShortAndLongTag() {
        val short = LogLineParser.parse("2026-09-21 14:03:22.123  1234  1256 E VLC     : main decoder error")
        assertEquals(LogLevel.ERROR, short.level)
        assertEquals("VLC", short.module)
        assertEquals("14:03:22.123 E VLC | main decoder error", short.display)

        val long = LogLineParser.parse("2026-09-21 14:03:22.123  1234  1256 I Choreographer: Skipped 31 frames!")
        assertEquals(LogLevel.INFO, long.level)
        assertEquals("Choreographer", long.module)
    }

    @Test
    fun unknownLinesHaveNoLevel() {
        val line = LogLineParser.parse("# Fortsetzung von session-X.log (Teil 2)")
        assertNull(line.level)
        assertNull(line.module)
    }

    @Test
    fun filterCombinesLevelModuleAndQuery() {
        val line = LogLineParser.parse(own)
        assertTrue(LogFilter(minLevel = LogLevel.INFO, module = "logsys", query = "trenner").matches(line))
        assertFalse(LogFilter(minLevel = LogLevel.ERROR).matches(line))
        assertFalse(LogFilter(module = "usb").matches(line))
        assertTrue(LogFilter(minLevel = LogLevel.ERROR).matches(LogLineParser.parse("ohne Format")))
    }
}

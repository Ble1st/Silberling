package de.ble1st.silberling.ui.drive

import android.content.res.Configuration
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.tooling.preview.Preview
import de.ble1st.silberling.player.PlaybackSource
import de.ble1st.silberling.ui.theme.SilberlingTheme
import de.ble1st.silberling.usb.BlankInfo
import de.ble1st.silberling.usb.DiscAnalysis
import de.ble1st.silberling.usb.DiscTitle
import de.ble1st.silberling.usb.WriteSpeed

// Previews for the stateless cards (hell, dunkel, große Schrift). Everything that reads the
// DriveManager/PlaybackManager singletons stays out – those need a device.

private val sampleAnalysis = DiscAnalysis(
    volumeId = "BEISPIEL_DVD",
    provider = "Studio",
    specification = "DVD-Video",
    regions = listOf(2),
    titles = listOf(
        DiscTitle(1, 1, 24, 1, 6_120_000, emptyList(), "PAL 16:9 720x576", listOf("de AC3 6ch", "en AC3 6ch"), listOf("de", "en"), emptyList()),
        DiscTitle(2, 2, 1, 1, 95_000, emptyList(), "PAL 4:3 720x576", listOf("de AC3 2ch"), emptyList(), emptyList()),
        DiscTitle(3, 3, 1, 1, 12_000, emptyList(), "PAL 4:3 720x576", emptyList(), emptyList(), emptyList()),
    ),
    menus = emptyList(),
    mainTitle = 1,
    warnings = emptyList(),
    ms = 830,
)

private val sampleBlank = BlankInfo(
    profileName = "DVD+R",
    writable = true,
    discStatus = "leer",
    erasable = false,
    capacityBlocks = 2_295_104,
    nextWritable = 0,
    freeBlocks = 2_295_104,
    speeds = listOf(WriteSpeed(5540), WriteSpeed(11080)),
    oneXKbps = 1385.0,
    underrunProof = true,
    canSimulate = false,
    burnable = true,
    verdict = "Leerer DVD+R – kann gebrannt werden",
    hints = listOf("DVD+R kann nicht simulieren (kein Test-Write)."),
    ms = 412,
)

@Preview(name = "Hell", showBackground = true)
@Preview(name = "Dunkel", showBackground = true, uiMode = Configuration.UI_MODE_NIGHT_YES)
@Preview(name = "Große Schrift", showBackground = true, fontScale = 1.5f)
@Composable
private fun TitleOverviewCardPreview() {
    SilberlingTheme {
        Surface { TitleOverviewCard(sampleAnalysis, PlaybackSource.DRIVE, canPlay = true) }
    }
}

@Preview(name = "Hell", showBackground = true)
@Preview(name = "Dunkel", showBackground = true, uiMode = Configuration.UI_MODE_NIGHT_YES)
@Preview(name = "Große Schrift", showBackground = true, fontScale = 1.5f)
@Composable
private fun BlankCardPreview() {
    SilberlingTheme {
        Surface { BlankCard(sampleBlank) }
    }
}

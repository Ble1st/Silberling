package de.ble1st.silberling.ui.drive

import androidx.compose.ui.res.stringResource
import de.ble1st.silberling.R
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Speed
import androidx.compose.material3.Card
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.player.PlaybackSource
import de.ble1st.silberling.usb.DiscAnalysis
import de.ble1st.silberling.usb.DiscListing
import de.ble1st.silberling.usb.IsoManager
import de.ble1st.silberling.usb.IsoState
import de.ble1st.silberling.usb.CssSummary
import de.ble1st.silberling.usb.ReadTestResult
import java.util.Locale

/** VIDEO_TS listing plus read-test controls, shared by the drive and the ISO source. */
@Composable
fun DiscSection(
    listing: DiscListing?,
    listingError: String?,
    readTest: ReadTestResult?,
    busy: Boolean,
    onRelist: () -> Unit,
    onReadTest: () -> Unit,
    analysis: DiscAnalysis?,
    analysisError: String?,
    source: PlaybackSource,
    onAnalyze: () -> Unit,
) {
    listingError?.let {
        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(stringResource(R.string.listing_fs_unreadable), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.error)
                Text(it, style = MaterialTheme.typography.bodySmall)
                OutlinedButton(onClick = onRelist, enabled = !busy) { Text(stringResource(R.string.listing_reread)) }
            }
        }
    }
    analysis?.let { TitleOverviewCard(it, source, canPlay = !busy) }
    analysisError?.let {
        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(stringResource(R.string.listing_ifo_failed), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.error)
                Text(it, style = MaterialTheme.typography.bodySmall)
                OutlinedButton(onClick = onAnalyze, enabled = !busy) { Text(stringResource(R.string.listing_reanalyze)) }
            }
        }
    }
    listing?.let { ListingCard(it, busy, onRelist) }
    if (listing != null || listingError != null) {
        OutlinedButton(
            onClick = {
                SLog.i("ui/drive", "Knopf: Lesetest")
                onReadTest()
            },
            enabled = !busy,
            modifier = Modifier.fillMaxWidth(),
        ) {
            Icon(Icons.Filled.Speed, contentDescription = null)
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.listing_read_test_button))
        }
    }
    readTest?.let { ReadTestCard(it) }
}

@Composable
private fun ListingCard(l: DiscListing, busy: Boolean, onRelist: () -> Unit) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(l.title, style = MaterialTheme.typography.titleMedium)
                    Text(
                        stringResource(R.string.listing_summary, mib(l.totalSectors), l.files.size, l.durationMs),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                IconButton(onClick = onRelist, enabled = !busy) { Icon(Icons.Filled.Refresh, contentDescription = stringResource(R.string.listing_reread)) }
            }
            val facts = buildList {
                if (l.application.isNotBlank()) add(stringResource(R.string.listing_fact_application) to l.application)
                if (l.recorded.isNotBlank()) add(stringResource(R.string.listing_fact_recorded) to l.recorded)
                l.titleSets?.let { add(stringResource(R.string.listing_fact_title_sets) to it.toString()) }
                l.regions?.let { add(stringResource(R.string.listing_fact_regions) to if (it.isEmpty()) stringResource(R.string.listing_regions_all) else it.joinToString(", ")) }
                l.provider?.takeIf { it.isNotBlank() }?.let { add(stringResource(R.string.listing_fact_provider) to it) }
                if (l.root.isNotEmpty()) add(stringResource(R.string.listing_fact_root) to l.root.joinToString(", "))
            }
            facts.forEach { (k, v) ->
                Row {
                    Text(k, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(0.32f))
                    Text(v, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(0.68f))
                }
            }
            if (!l.hasVideoTs) {
                Text(stringResource(R.string.listing_no_video_ts), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
            }
            l.warnings.forEach { Text("⚠ $it", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.tertiary) }
            if (l.files.isNotEmpty()) {
                Spacer(Modifier.height(4.dp))
                HorizontalDivider()
                Row(Modifier.padding(vertical = 2.dp)) {
                    Mono(stringResource(R.string.listing_col_file), Modifier.weight(0.34f))
                    Mono(stringResource(R.string.listing_col_size), Modifier.weight(0.22f))
                    Mono("LBA", Modifier.weight(0.22f))
                    Mono(stringResource(R.string.listing_col_kind), Modifier.weight(0.22f))
                }
                HorizontalDivider()
                l.files.forEach { f ->
                    Row {
                        Mono(f.name, Modifier.weight(0.34f))
                        Mono(mib(f.sectors), Modifier.weight(0.22f))
                        Mono(f.lba?.toString() ?: "–", Modifier.weight(0.22f))
                        Mono(f.kind + if (f.contiguous) "" else " ✂", Modifier.weight(0.22f))
                    }
                    f.note?.let { Text("  $it", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.tertiary) }
                }
            }
        }
    }
}

@Composable
private fun ReadTestCard(result: ReadTestResult) {
    val regions = result.regions
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(stringResource(R.string.listing_read_test), style = MaterialTheme.typography.titleSmall)
            result.css?.let { CssFacts(it) }
            result.cssError?.let { Text(stringResource(R.string.listing_css_failed, it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            if (regions.isEmpty()) Text(stringResource(R.string.listing_no_regions), style = MaterialTheme.typography.bodySmall)
            regions.forEach { r ->
                Text(r.name, style = MaterialTheme.typography.bodyMedium)
                Text(
                    stringResource(R.string.listing_region_speed, r.start, r.readOk, r.requested, fmt(r.seconds), fmt(r.mibPerS)),
                    style = MaterialTheme.typography.bodySmall,
                )
                if (r.scrambledRefused > 0 || r.scrambledBits > 0) {
                    Text(
                        stringResource(R.string.listing_region_scrambled, r.scrambledRefused, r.scrambledBits) +
                            (r.firstScrambled?.let { stringResource(R.string.listing_region_first_scrambled, it) } ?: ""),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.tertiary,
                    )
                }
                if (r.descrambled > 0 || r.noKey > 0) {
                    Text(
                        stringResource(R.string.listing_region_descrambled, r.descrambled) + (if (r.noKey > 0) stringResource(R.string.listing_region_no_key, r.noKey) else "") +
                            stringResource(R.string.listing_region_start_codes, pct(r.startCodesBefore, r.scrambledBits), pct(r.startCodesAfter, r.descrambled)),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (r.noKey > 0) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                    )
                }
                if (r.errors > 0) Text(stringResource(R.string.listing_region_errors, r.errors), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                r.stopped?.let { Text(stringResource(R.string.listing_region_stopped, it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            }
        }
    }
}

@Composable
private fun CssFacts(c: CssSummary) {
    val facts = buildList {
        add(stringResource(R.string.css_fact_protection) to c.protection)
        add(stringResource(R.string.css_fact_disc_regions) to c.discRegions.joinToString(", ").ifEmpty { stringResource(R.string.css_regions_all) })
        c.driveRegions?.let { add(stringResource(R.string.css_fact_drive) to stringResource(R.string.titles_region, it.joinToString(", ")) + (c.driveRegionState?.let { s -> " ($s)" } ?: "")) }
        add(stringResource(R.string.css_fact_disc_key) to (c.discKey?.let { stringResource(R.string.css_disc_key_value, it, c.playerKey.toString()) } ?: stringResource(R.string.css_disc_key_none)))
        add(stringResource(R.string.css_fact_title_keys) to stringResource(R.string.css_title_keys_value, c.keyedTitles, c.titles.size, c.ms))
    }
    facts.forEach { (k, v) ->
        Row {
            Text(k, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(0.32f))
            Text(v, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(0.68f))
        }
    }
    c.titles.filter { it.error != null }.forEach {
        Text("⚠ ${it.file}: ${it.error}", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
    }
}

private fun pct(part: Long, whole: Long): String = if (whole <= 0) "–" else String.format(Locale.GERMANY, "%.0f %%", 100.0 * part / whole)

/** ISO image source (SAF); shown on the drive screen independent of the drive state. */
@Composable
fun IsoSection(s: IsoState) {
    Card(Modifier.fillMaxWidth()) {
        Row(Modifier.padding(start = 12.dp, top = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.iso_label, s.label), style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                s.sectors?.let { Text(mib(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
            IconButton(onClick = { IsoManager.close() }) { Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.iso_close)) }
        }
    }
    s.busy?.let { busy ->
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(R.string.busy_running, busy), style = MaterialTheme.typography.bodyMedium)
            LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
    DiscSection(
        listing = s.listing,
        listingError = s.error,
        readTest = s.readTest,
        busy = s.busy != null,
        onRelist = IsoManager::listing,
        onReadTest = IsoManager::readTest,
        analysis = s.analysis,
        analysisError = s.analysisError,
        source = PlaybackSource.ISO,
        onAnalyze = IsoManager::analyze,
    )
}

@Composable
private fun Mono(text: String, modifier: Modifier) {
    Text(text, fontFamily = FontFamily.Monospace, fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = modifier)
}

private fun mib(sectors: Long): String {
    val bytes = sectors * 2048
    return when {
        bytes >= 1L shl 30 -> String.format(Locale.GERMANY, "%.2f GiB", bytes / 1073741824.0)
        bytes >= 1L shl 20 -> String.format(Locale.GERMANY, "%.1f MiB", bytes / 1048576.0)
        else -> String.format(Locale.GERMANY, "%.0f KiB", bytes / 1024.0)
    }
}

private fun fmt(v: Double) = String.format(Locale.GERMANY, "%.2f", v)

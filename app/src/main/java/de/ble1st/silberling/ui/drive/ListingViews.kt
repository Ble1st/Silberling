package de.ble1st.silberling.ui.drive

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
                Text("Dateisystem nicht lesbar", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.error)
                Text(it, style = MaterialTheme.typography.bodySmall)
                OutlinedButton(onClick = onRelist, enabled = !busy) { Text("Erneut lesen") }
            }
        }
    }
    analysis?.let { TitleOverviewCard(it, source, canPlay = !busy) }
    analysisError?.let {
        Card(Modifier.fillMaxWidth()) {
            Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("IFO-Analyse fehlgeschlagen", style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.error)
                Text(it, style = MaterialTheme.typography.bodySmall)
                OutlinedButton(onClick = onAnalyze, enabled = !busy) { Text("Erneut analysieren") }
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
            Text("Lesetest (Tempo + Verschlüsselung)")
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
                        "${mib(l.totalSectors)} · ${l.files.size} Dateien in VIDEO_TS · gelesen in ${l.durationMs} ms",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                IconButton(onClick = onRelist, enabled = !busy) { Icon(Icons.Filled.Refresh, contentDescription = "Neu lesen") }
            }
            val facts = buildList {
                if (l.application.isNotBlank()) add("Erstellt mit" to l.application)
                if (l.recorded.isNotBlank()) add("Aufgenommen" to l.recorded)
                l.titleSets?.let { add("Titelsets" to it.toString()) }
                l.regions?.let { add("Regionen" to if (it.isEmpty()) "alle / keine Angabe" else it.joinToString(", ")) }
                l.provider?.takeIf { it.isNotBlank() }?.let { add("Anbieter" to it) }
                if (l.root.isNotEmpty()) add("Wurzel" to l.root.joinToString(", "))
            }
            facts.forEach { (k, v) ->
                Row {
                    Text(k, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.weight(0.32f))
                    Text(v, style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(0.68f))
                }
            }
            if (!l.hasVideoTs) {
                Text("Kein VIDEO_TS-Ordner – keine Video-DVD.", color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
            }
            l.warnings.forEach { Text("⚠ $it", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.tertiary) }
            if (l.files.isNotEmpty()) {
                Spacer(Modifier.height(4.dp))
                HorizontalDivider()
                Row(Modifier.padding(vertical = 2.dp)) {
                    Mono("Datei", Modifier.weight(0.34f))
                    Mono("Größe", Modifier.weight(0.22f))
                    Mono("LBA", Modifier.weight(0.22f))
                    Mono("Art", Modifier.weight(0.22f))
                }
                HorizontalDivider()
                l.files.forEach { f ->
                    Row {
                        Mono(f.name, Modifier.weight(0.34f))
                        Mono(mib(f.sectors), Modifier.weight(0.22f))
                        Mono(f.lba?.toString() ?: "–", Modifier.weight(0.22f))
                        Mono(f.kind + if (f.contiguous) "" else " ✂", Modifier.weight(0.22f))
                    }
                    f.note?.let { Text("  $it", fontSize = 10.sp, color = MaterialTheme.colorScheme.tertiary) }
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
            Text("Lesetest", style = MaterialTheme.typography.titleSmall)
            result.css?.let { CssFacts(it) }
            result.cssError?.let { Text("CSS fehlgeschlagen: $it", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            if (regions.isEmpty()) Text("Keine Bereiche getestet.", style = MaterialTheme.typography.bodySmall)
            regions.forEach { r ->
                Text(r.name, style = MaterialTheme.typography.bodyMedium)
                Text(
                    "ab LBA ${r.start}: ${r.readOk}/${r.requested} Sektoren gelesen in ${fmt(r.seconds)} s → ${fmt(r.mibPerS)} MiB/s",
                    style = MaterialTheme.typography.bodySmall,
                )
                if (r.scrambledRefused > 0 || r.scrambledBits > 0) {
                    Text(
                        "CSS: ${r.scrambledRefused} Sektoren vom Laufwerk verweigert, ${r.scrambledBits} mit Scrambling-Bit" +
                            (r.firstScrambled?.let { ", erster bei LBA $it" } ?: ""),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.tertiary,
                    )
                }
                if (r.descrambled > 0 || r.noKey > 0) {
                    Text(
                        "Entschlüsselt: ${r.descrambled} Sektoren" + (if (r.noKey > 0) ", ${r.noKey} ohne Title-Key" else "") +
                            " · MPEG-Startcodes vorher ${pct(r.startCodesBefore, r.scrambledBits)}, nachher ${pct(r.startCodesAfter, r.descrambled)}",
                        style = MaterialTheme.typography.bodySmall,
                        color = if (r.noKey > 0) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                    )
                }
                if (r.errors > 0) Text("${r.errors} Lesefehler", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
                r.stopped?.let { Text("Abgebrochen: $it", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
            }
        }
    }
}

@Composable
private fun CssFacts(c: CssSummary) {
    val facts = buildList {
        add("Schutz" to c.protection)
        add("Disc-Regionen" to c.discRegions.joinToString(", ").ifEmpty { "alle" })
        c.driveRegions?.let { add("Laufwerk" to "Region ${it.joinToString(", ")}" + (c.driveRegionState?.let { s -> " ($s)" } ?: "")) }
        add("Disc-Key" to (c.discKey?.let { "$it (Player-Key ${c.playerKey})" } ?: "– nicht nötig/gefunden"))
        add("Title-Keys" to "${c.keyedTitles}/${c.titles.size} VOBs mit Schlüssel, ${c.ms} ms")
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
                Text("ISO: ${s.label}", style = MaterialTheme.typography.titleSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                s.sectors?.let { Text(mib(it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
            }
            IconButton(onClick = { IsoManager.close() }) { Icon(Icons.Filled.Close, contentDescription = "ISO schließen") }
        }
    }
    s.busy?.let { busy ->
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text("$busy läuft …", style = MaterialTheme.typography.bodyMedium)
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

package de.ble1st.silberling.ui.drive

import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import de.ble1st.silberling.R
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.Card
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.player.PlaybackManager
import de.ble1st.silberling.player.PlaybackSource
import de.ble1st.silberling.player.PlayerUi
import de.ble1st.silberling.usb.DiscAnalysis
import de.ble1st.silberling.usb.DiscTitle
import de.ble1st.silberling.usb.formatDuration

/** Starts [title] directly and switches to the player tab. */
fun playTitle(source: PlaybackSource, title: Int) {
    SLog.i("ui/drive", "Knopf: Titel $title direkt abspielen (${source.label})")
    PlaybackManager.play(source, startTitle = title)
    PlayerUi.openPlayer.value++
}

/** Title overview from the libdvdread analysis: runtimes, chapters, languages, menus. */
@Composable
fun TitleOverviewCard(a: DiscAnalysis, source: PlaybackSource, canPlay: Boolean) {
    var showAll by rememberSaveable(a.volumeId) { mutableStateOf(false) }
    var showMenus by rememberSaveable(a.volumeId) { mutableStateOf(false) }
    // Many discs carry dozens of tiny titles (logos, trailers, menus-as-titles): short ones fold away.
    val relevant = a.titles.filter { it.durationMs >= 60_000 || it.number == a.mainTitle }
    val shown = if (showAll || relevant.isEmpty()) a.titles else relevant
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(stringResource(R.string.titles_header, a.titles.size), style = MaterialTheme.typography.titleSmall)
            val facts = buildList {
                if (a.regions.isNotEmpty()) add(stringResource(R.string.titles_region, a.regions.joinToString("/")))
                if (a.provider.isNotBlank()) add(a.provider)
                add(stringResource(R.string.titles_analyzed_in, a.ms))
            }
            Text(facts.joinToString(" · "), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            shown.forEach { t ->
                HorizontalDivider()
                TitleRow(t, main = t.number == a.mainTitle, enabled = canPlay) { playTitle(source, t.number) }
            }
            if (relevant.isNotEmpty() && relevant.size < a.titles.size) {
                TextButton(onClick = { showAll = !showAll }) {
                    Text(if (showAll) stringResource(R.string.titles_only_long) else stringResource(R.string.titles_show_all, a.titles.size, a.titles.size - relevant.size))
                }
            }
            if (a.menus.isNotEmpty()) {
                OutlinedButton(onClick = { showMenus = !showMenus }, modifier = Modifier.fillMaxWidth()) {
                    Text(if (showMenus) stringResource(R.string.titles_menus_hide) else stringResource(R.string.titles_menus_show, a.menus.size))
                }
                if (showMenus) {
                    a.menus.forEach { m ->
                        Text("${m.domain} [${m.lang.ifEmpty { "?" }}]", style = MaterialTheme.typography.labelLarge)
                        m.pgcs.forEach { p ->
                            val buttons = p.buttons?.let { stringResource(R.string.titles_menu_buttons, it) } ?: ""
                            val still = if (p.still.isNotEmpty() && p.still != "keine") stringResource(R.string.titles_menu_still, p.still) else ""
                            Text("  PGC ${p.number}: ${p.kind}, ${formatDuration(p.durationMs)}$still$buttons", style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
            a.warnings.forEach { Text("⚠ $it", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
        }
    }
}

@Composable
private fun TitleRow(t: DiscTitle, main: Boolean, enabled: Boolean, onPlay: () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                if (main) Icon(Icons.Filled.Star, contentDescription = stringResource(R.string.titles_main), tint = MaterialTheme.colorScheme.primary)
                Text(
                    stringResource(R.string.titles_row, t.number, formatDuration(t.durationMs)),
                    style = MaterialTheme.typography.bodyLarge,
                    color = if (main) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                )
            }
            val line = buildList {
                add(pluralStringResource(R.plurals.titles_chapters, t.chapters, t.chapters))
                if (t.angles > 1) add(stringResource(R.string.titles_angles, t.angles))
                if (t.video.isNotEmpty()) add(t.video)
            }
            Text(line.joinToString(" · "), style = MaterialTheme.typography.bodySmall)
            if (t.audio.isNotEmpty()) Text(stringResource(R.string.titles_audio, t.audio.joinToString(", ")), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (t.subtitles.isNotEmpty()) Text(stringResource(R.string.titles_subtitles, t.subtitles.joinToString(", ")), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        FilledTonalIconButton(onClick = onPlay, enabled = enabled) {
            Icon(Icons.Filled.PlayArrow, contentDescription = stringResource(R.string.titles_play, t.number))
        }
    }
}

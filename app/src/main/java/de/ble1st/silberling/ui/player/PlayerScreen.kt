package de.ble1st.silberling.ui.player

import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.selection.selectable
import androidx.compose.material3.RadioButton
import androidx.compose.ui.res.stringResource
import de.ble1st.silberling.R
import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.view.MotionEvent
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.ClosedCaption
import androidx.compose.material.icons.filled.Forward30
import androidx.compose.material.icons.filled.Fullscreen
import androidx.compose.material.icons.filled.FullscreenExit
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Replay10
import androidx.compose.material.icons.filled.SkipNext
import androidx.compose.material.icons.filled.SkipPrevious
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.player.ChapterInfo
import de.ble1st.silberling.player.LANGUAGES
import de.ble1st.silberling.player.Phase
import de.ble1st.silberling.player.PlaybackManager
import de.ble1st.silberling.player.PlaybackSource
import de.ble1st.silberling.player.PlaybackState
import de.ble1st.silberling.player.PlayerUi
import de.ble1st.silberling.player.Track
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.DriveState
import de.ble1st.silberling.usb.IsoManager
import de.ble1st.silberling.usb.Medium
import de.ble1st.silberling.usb.formatDuration
import kotlinx.coroutines.delay
import org.videolan.libvlc.MediaPlayer
import org.videolan.libvlc.util.VLCVideoLayout
import java.util.Locale

private const val TAG = "ui/player"

@Composable
fun PlayerScreen() {
    val s by PlaybackManager.state.collectAsStateWithLifecycle()
    val drive by DriveManager.state.collectAsStateWithLifecycle()
    val iso by IsoManager.state.collectAsStateWithLifecycle()
    val pip by PlayerUi.pip.collectAsStateWithLifecycle()
    val activity = LocalActivity.current
    val landscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE

    // Fullscreen: by button, or by turning the phone to landscape while playing. "Leave
    // fullscreen" in landscape locks portrait until the next fullscreen request or stop.
    var requested by rememberSaveable { mutableStateOf(false) }
    var lockedPortrait by rememberSaveable { mutableStateOf(false) }
    val fullscreen = pip || (s.phase == Phase.PLAYING && (requested || (landscape && !lockedPortrait)))

    LaunchedEffect(fullscreen) {
        SLog.i(TAG, "Vollbild: $fullscreen (angefordert $requested, quer $landscape, Hochformat gesperrt $lockedPortrait, PiP $pip)")
        PlayerUi.fullscreen.value = fullscreen
    }
    LaunchedEffect(s.phase) {
        if (s.phase == Phase.IDLE || s.phase == Phase.ERROR) {
            if (requested || lockedPortrait) SLog.i(TAG, "Wiedergabe beendet – Ausrichtung wieder frei")
            requested = false
            lockedPortrait = false
            activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
    }
    DisposableEffect(Unit) {
        onDispose {
            PlayerUi.fullscreen.value = false
            activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
    }
    SystemBars(activity, hidden = fullscreen)

    val enterFullscreen = {
        SLog.i(TAG, "UI: Vollbild an")
        requested = true
        lockedPortrait = false
        activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
    }
    val exitFullscreen = {
        SLog.i(TAG, "UI: Vollbild aus")
        requested = false
        if (landscape) lockedPortrait = true
        activity?.requestedOrientation = if (landscape) ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT else ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
    }

    // One structure for all modes so the VLCVideoLayout (first child) is never recreated.
    Column(
        Modifier
            .fillMaxSize()
            .then(if (fullscreen) Modifier.background(Color.Black) else Modifier.windowInsetsPadding(WindowInsets.statusBars)),
    ) {
        VideoBox(s, fullscreen, pip, onExitFullscreen = exitFullscreen)
        if (!fullscreen) {
            Column(
                Modifier
                    .weight(1f)
                    .verticalScroll(rememberScrollState())
                    .padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when (s.phase) {
                    Phase.IDLE, Phase.ERROR -> {
                        SourcePicker(s, drive, iso?.handle != null, iso?.label)
                        LanguageSettings()
                    }
                    Phase.OPENING -> {
                        Text(s.step ?: stringResource(R.string.player_opening), style = MaterialTheme.typography.bodyMedium)
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                        OutlinedButton(onClick = { PlaybackManager.stop("UI: Abbrechen") }) { Text(stringResource(R.string.action_cancel)) }
                    }
                    Phase.PLAYING -> InlineControls(s, onFullscreen = enterFullscreen)
                }
            }
        }
    }
}

@Composable
private fun SystemBars(activity: Activity?, hidden: Boolean) {
    DisposableEffect(activity, hidden) {
        val window = activity?.window
        if (window != null) {
            val c = WindowCompat.getInsetsController(window, window.decorView)
            if (hidden) {
                c.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                c.hide(WindowInsetsCompat.Type.systemBars())
            } else {
                c.show(WindowInsetsCompat.Type.systemBars())
            }
        }
        onDispose {
            if (hidden && window != null) WindowCompat.getInsetsController(window, window.decorView).show(WindowInsetsCompat.Type.systemBars())
        }
    }
}

@SuppressLint("ClickableViewAccessibility")
@Composable
private fun VideoBox(s: PlaybackState, fullscreen: Boolean, pip: Boolean, onExitFullscreen: () -> Unit) {
    var controlsVisible by remember { mutableStateOf(true) }
    var poke by remember { mutableIntStateOf(0) }
    val inMenu by rememberUpdatedState(s.inMenu)
    val fs by rememberUpdatedState(fullscreen)
    var view by remember { mutableStateOf<VLCVideoLayout?>(null) }

    // Auto-hide the overlay while a film plays; it stays while paused.
    LaunchedEffect(controlsVisible, s.paused, poke, fullscreen, s.inMenu) {
        if (fullscreen && controlsVisible && !s.paused && !s.inMenu) {
            delay(4000)
            controlsVisible = false
        }
    }

    // App in background (not PiP): let VLC drop the video, keep the sound; back → re-attach.
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner) {
        val obs = LifecycleEventObserver { _, event ->
            val v = view ?: return@LifecycleEventObserver
            when (event) {
                Lifecycle.Event.ON_STOP -> if (!PlayerUi.pip.value) {
                    SLog.i(TAG, "App im Hintergrund – Bild aus, Ton läuft weiter")
                    PlaybackManager.detachLayout(v)
                }
                Lifecycle.Event.ON_START -> {
                    SLog.i(TAG, "App im Vordergrund – Bild an")
                    PlaybackManager.attachLayout(v)
                }
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(obs)
        onDispose { lifecycleOwner.lifecycle.removeObserver(obs) }
    }

    Box(
        Modifier
            .then(if (fullscreen) Modifier.fillMaxSize() else Modifier.fillMaxWidth().aspectRatio(16f / 9f))
            .background(Color.Black),
        contentAlignment = Alignment.Center,
    ) {
        AndroidView(
            factory = { ctx ->
                VLCVideoLayout(ctx).also { layout ->
                    layout.setOnTouchListener { v, e ->
                        val consumed = PlaybackManager.touch(v as VLCVideoLayout, e)
                        // Outside menus a tap on the picture shows/hides the fullscreen controls.
                        if (fs && !inMenu && e.actionMasked == MotionEvent.ACTION_UP && e.eventTime - e.downTime < 300) {
                            controlsVisible = !controlsVisible
                            poke++
                        }
                        consumed
                    }
                    view = layout
                    PlaybackManager.attachLayout(layout)
                }
            },
            update = { it.keepScreenOn = s.phase == Phase.PLAYING && !s.paused },
            onRelease = {
                view = null
                PlaybackManager.detachLayout(it)
            },
            modifier = Modifier.matchParentSize(),
        )
        if (s.phase != Phase.PLAYING) {
            Text(
                when (s.phase) {
                    Phase.OPENING -> stringResource(R.string.player_preparing)
                    Phase.ERROR -> stringResource(R.string.player_failed)
                    else -> stringResource(R.string.player_idle)
                },
                color = Color.White,
            )
        } else if (!s.videoVisible) {
            Text(stringResource(R.string.player_waiting_video), color = Color.White)
        }
        if (fullscreen && !pip && s.phase == Phase.PLAYING) {
            if (s.inMenu) {
                MenuTopBar(s, onExitFullscreen)
            } else {
                AnimatedVisibility(controlsVisible, enter = fadeIn(), exit = fadeOut(), modifier = Modifier.matchParentSize()) {
                    FullscreenOverlay(
                        s,
                        onHide = { controlsVisible = false },
                        onInteract = { poke++ },
                        onExitFullscreen = onExitFullscreen,
                    )
                }
            }
        }
    }
}

/** In a DVD menu taps belong to the menu buttons, so only a slim bar at the top. */
@Composable
private fun MenuTopBar(s: PlaybackState, onExitFullscreen: () -> Unit) {
    Box(Modifier.fillMaxSize()) {
        Row(
            Modifier
                .align(Alignment.TopCenter)
                .fillMaxWidth()
                .background(Color.Black.copy(alpha = 0.45f))
                .windowInsetsPadding(WindowInsets.safeDrawing)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(stringResource(R.string.player_menu_overlay_title, s.discTitle.ifBlank { "DVD" }), color = Color.White, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
            s.resume?.let { r ->
                TextButton(onClick = PlaybackManager::acceptResume) { Text(stringResource(R.string.player_resume_at, time(r.timeMs)), color = Color.White) }
            }
            IconButton(onClick = { PlaybackManager.stop() }) { Icon(Icons.Filled.Stop, stringResource(R.string.player_stop), tint = Color.White) }
            IconButton(onClick = onExitFullscreen) { Icon(Icons.Filled.FullscreenExit, stringResource(R.string.player_exit_fullscreen), tint = Color.White) }
        }
    }
}

@Composable
private fun FullscreenOverlay(s: PlaybackState, onHide: () -> Unit, onInteract: () -> Unit, onExitFullscreen: () -> Unit) {
    var chapters by remember { mutableStateOf(false) }
    Box(
        Modifier
            .fillMaxSize()
            .background(Color.Black.copy(alpha = 0.4f))
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onHide),
    ) {
        Column(
            Modifier
                .fillMaxSize()
                .windowInsetsPadding(WindowInsets.safeDrawing)
                .padding(horizontal = 12.dp, vertical = 4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(s.discTitle.ifBlank { "DVD" }, color = Color.White, style = MaterialTheme.typography.titleMedium, maxLines = 1)
                    Text(where(s), color = Color.White.copy(alpha = 0.8f), style = MaterialTheme.typography.bodySmall, maxLines = 1)
                }
                TrackIconMenu(Icons.Filled.MusicNote, stringResource(R.string.player_audio_track), s.audio, s.audioId, onInteract, PlaybackManager::selectAudio)
                TrackIconMenu(Icons.Filled.ClosedCaption, stringResource(R.string.player_subtitles), s.spu, s.spuId, onInteract, PlaybackManager::selectSpu)
                IconButton(onClick = { chapters = true; onInteract() }, enabled = s.chapterList.isNotEmpty()) {
                    Icon(Icons.AutoMirrored.Filled.List, stringResource(R.string.player_chapters), tint = Color.White)
                }
                IconButton(onClick = { PlaybackManager.menu(); onInteract() }) { Icon(Icons.Filled.Menu, stringResource(R.string.player_dvd_menu), tint = Color.White) }
                IconButton(onClick = { PlaybackManager.stop() }) { Icon(Icons.Filled.Stop, stringResource(R.string.player_stop), tint = Color.White) }
                IconButton(onClick = onExitFullscreen) { Icon(Icons.Filled.FullscreenExit, stringResource(R.string.player_exit_fullscreen), tint = Color.White) }
            }
            s.resume?.let { r ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.player_last_position_short, s.resumeTitleName ?: stringResource(R.string.player_title_n, r.title), time(r.timeMs)), color = Color.White, modifier = Modifier.weight(1f))
                    TextButton(onClick = PlaybackManager::acceptResume) { Text(stringResource(R.string.player_resume)) }
                    TextButton(onClick = PlaybackManager::dismissResume) { Text(stringResource(R.string.player_discard)) }
                }
            }
            Spacer(Modifier.weight(1f))
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) {
                BigButton(Icons.Filled.SkipPrevious, stringResource(R.string.player_chapter_prev)) { PlaybackManager.chapter(-1); onInteract() }
                BigButton(Icons.Filled.Replay10, stringResource(R.string.player_back_10)) { PlaybackManager.jump(-10_000); onInteract() }
                BigButton(if (s.paused) Icons.Filled.PlayArrow else Icons.Filled.Pause, stringResource(if (s.paused) R.string.player_play else R.string.player_pause), size = 72) { PlaybackManager.togglePause(); onInteract() }
                BigButton(Icons.Filled.Forward30, stringResource(R.string.player_forward_30)) { PlaybackManager.jump(30_000); onInteract() }
                BigButton(Icons.Filled.SkipNext, stringResource(R.string.player_chapter_next)) { PlaybackManager.chapter(1); onInteract() }
            }
            Spacer(Modifier.weight(1f))
            SeekBar(s, light = true, onInteract = onInteract)
        }
    }
    if (chapters) ChapterDialog(s) { chapters = false }
}

@Composable
private fun BigButton(icon: ImageVector, label: String, size: Int = 56, onClick: () -> Unit) {
    IconButton(onClick = onClick, modifier = Modifier.padding(horizontal = 6.dp).size(size.dp)) {
        Icon(icon, contentDescription = label, tint = Color.White, modifier = Modifier.size((size * 0.7).dp))
    }
}

@Composable
private fun SeekBar(s: PlaybackState, light: Boolean, onInteract: () -> Unit = {}) {
    var dragging by remember { mutableStateOf(false) }
    var dragValue by remember { mutableFloatStateOf(0f) }
    val enabled = !s.inMenu && s.lengthMs > 0
    val position = if (s.lengthMs > 0) (s.timeMs.toFloat() / s.lengthMs).coerceIn(0f, 1f) else 0f
    val shown = if (dragging) dragValue else position
    val color = if (light) Color.White else MaterialTheme.colorScheme.onSurface
    Column {
        Slider(
            value = shown,
            onValueChange = {
                dragging = true
                dragValue = it
                onInteract()
            },
            onValueChangeFinished = {
                PlaybackManager.seekTo((dragValue * s.lengthMs).toLong())
                dragging = false
            },
            enabled = enabled,
            colors = if (light) SliderDefaults.colors(thumbColor = Color.White, activeTrackColor = Color.White) else SliderDefaults.colors(),
        )
        Row {
            Text(time((shown * s.lengthMs).toLong()), color = color, style = MaterialTheme.typography.bodySmall)
            Spacer(Modifier.weight(1f))
            Text(if (s.lengthMs > 0) "-" + time(s.lengthMs - (shown * s.lengthMs).toLong()) else "", color = color, style = MaterialTheme.typography.bodySmall)
        }
    }
}

@Composable
private fun InlineControls(s: PlaybackState, onFullscreen: () -> Unit) {
    var chapters by remember { mutableStateOf(false) }
    var dpad by rememberSaveable { mutableStateOf(false) }

    s.resume?.let { r ->
        Card(Modifier.fillMaxWidth()) {
            Row(Modifier.padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.player_last_position, s.resumeTitleName ?: stringResource(R.string.player_title_n, r.title), r.chapter + 1, time(r.timeMs)), modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                TextButton(onClick = PlaybackManager::acceptResume) { Text(stringResource(R.string.player_resume)) }
                TextButton(onClick = PlaybackManager::dismissResume) { Text(stringResource(R.string.player_discard)) }
            }
        }
    }

    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(s.discTitle.ifBlank { "DVD" }, style = MaterialTheme.typography.titleSmall)
            Text(where(s) + if (s.paused) stringResource(R.string.player_paused_suffix) else "", style = MaterialTheme.typography.bodySmall)
        }
        IconButton(onClick = { PlaybackManager.stop() }) { Icon(Icons.Filled.Stop, contentDescription = stringResource(R.string.player_stop)) }
        IconButton(onClick = onFullscreen) { Icon(Icons.Filled.Fullscreen, contentDescription = stringResource(R.string.player_fullscreen)) }
    }

    SeekBar(s, light = false)

    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly, verticalAlignment = Alignment.CenterVertically) {
        Pad(Icons.Filled.SkipPrevious, stringResource(R.string.player_chapter_prev)) { PlaybackManager.chapter(-1) }
        Pad(Icons.Filled.Replay10, stringResource(R.string.player_back_10), enabled = !s.inMenu) { PlaybackManager.jump(-10_000) }
        Pad(if (s.paused) Icons.Filled.PlayArrow else Icons.Filled.Pause, stringResource(if (s.paused) R.string.player_play else R.string.player_pause)) { PlaybackManager.togglePause() }
        Pad(Icons.Filled.Forward30, stringResource(R.string.player_forward_30), enabled = !s.inMenu) { PlaybackManager.jump(30_000) }
        Pad(Icons.Filled.SkipNext, stringResource(R.string.player_chapter_next)) { PlaybackManager.chapter(1) }
    }

    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        OutlinedButton(onClick = { PlaybackManager.menu() }) {
            Icon(Icons.Filled.Menu, contentDescription = null)
            Text(" " + stringResource(R.string.player_menu))
        }
        OutlinedButton(onClick = { chapters = true }, enabled = s.chapterList.isNotEmpty() && !s.inMenu) {
            Icon(Icons.AutoMirrored.Filled.List, contentDescription = null)
            Text(" " + stringResource(R.string.player_chapters))
        }
        TrackMenu(stringResource(R.string.player_audio), s.audio, s.audioId, PlaybackManager::selectAudio)
        TrackMenu(stringResource(R.string.player_subtitles), s.spu, s.spuId, PlaybackManager::selectSpu)
        TrackMenu(stringResource(R.string.player_title), s.titles.mapIndexed { i, n -> Track(i.toString(), n) }, s.title.toString()) { PlaybackManager.selectTitle(it.toInt()) }
    }

    // D-pad for DVD menus (dvdnav button select/activate); open by default while in a menu.
    if (s.inMenu || dpad) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                Pad(Icons.Filled.KeyboardArrowUp, stringResource(R.string.player_nav_up)) { PlaybackManager.navigate(MediaPlayer.Navigate.Up, "Hoch") }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Pad(Icons.AutoMirrored.Filled.KeyboardArrowLeft, stringResource(R.string.player_nav_left)) { PlaybackManager.navigate(MediaPlayer.Navigate.Left, "Links") }
                    FilledTonalButton(onClick = { PlaybackManager.navigate(MediaPlayer.Navigate.Activate, "OK") }, modifier = Modifier.padding(4.dp)) { Text(stringResource(R.string.action_ok)) }
                    Pad(Icons.AutoMirrored.Filled.KeyboardArrowRight, stringResource(R.string.player_nav_right)) { PlaybackManager.navigate(MediaPlayer.Navigate.Right, "Rechts") }
                }
                Pad(Icons.Filled.KeyboardArrowDown, stringResource(R.string.player_nav_down)) { PlaybackManager.navigate(MediaPlayer.Navigate.Down, "Runter") }
            }
        }
    }
    if (!s.inMenu) {
        TextButton(onClick = { dpad = !dpad }) { Text(if (dpad) stringResource(R.string.player_dpad_hide) else stringResource(R.string.player_dpad_show)) }
    }

    s.videoSize?.let { Text(stringResource(R.string.player_video_size, it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    s.stats?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
    // Phase 6.3: a scratched disc plays on with gaps rather than stopping. Say so, otherwise the
    // stutter looks like a bug in the player instead of a mark on the disc.
    if (s.lostSectors > 0) {
        Text(
            stringResource(R.string.player_lost_sectors, s.lostSectors),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.error,
        )
    }
    Text(
        stringResource(R.string.player_tip),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )

    if (chapters) ChapterDialog(s) { chapters = false }
}

@Composable
private fun ChapterDialog(s: PlaybackState, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_close)) } },
        title = { Text(stringResource(R.string.player_chapter_dialog_title, s.titles.getOrNull(s.title) ?: stringResource(R.string.player_title_n, s.title))) },
        text = {
            LazyColumn {
                items(s.chapterList, key = ChapterInfo::index) { c ->
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .selectable(selected = c.index == s.chapter, role = Role.Button) {
                                PlaybackManager.setChapter(c.index)
                                onDismiss()
                            }
                            .padding(vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            (if (c.index == s.chapter) "▶ " else "") + "${c.index + 1}. ${c.name}",
                            modifier = Modifier.weight(1f),
                            style = MaterialTheme.typography.bodyMedium,
                            color = if (c.index == s.chapter) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface,
                        )
                        Text("${time(c.offsetMs)} (${time(c.durationMs)})", style = MaterialTheme.typography.bodySmall)
                    }
                    HorizontalDivider()
                }
            }
        },
    )
}

@Composable
private fun SourcePicker(s: PlaybackState, drive: DriveState, isoOpen: Boolean, isoLabel: String?) {
    val context = LocalContext.current
    val notifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        SLog.i(TAG, "Benachrichtigungs-Berechtigung: ${if (granted) "erteilt" else "verweigert"}")
    }
    val play = { source: PlaybackSource, title: Int? ->
        // The media notification (background controls) needs this on Android 13+; playback works without.
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            SLog.i(TAG, "Frage Benachrichtigungs-Berechtigung an")
            notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
        PlaybackManager.play(source, title)
    }
    s.error?.let {
        Card(Modifier.fillMaxWidth()) {
            Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(12.dp))
        }
    }
    val connected = drive as? DriveState.Connected
    val discReady = connected?.status?.let { it.ready && it.medium == Medium.PRESENT } == true
    val driveHint = when {
        connected == null -> stringResource(R.string.player_src_no_drive)
        connected.busy != null -> stringResource(R.string.player_src_busy, connected.busy)
        !discReady -> stringResource(R.string.player_src_no_disc)
        else -> connected.listing?.title?.let { "„$it“" } ?: stringResource(R.string.player_src_disc_ready)
    }
    Text(stringResource(R.string.burn_row_source), style = MaterialTheme.typography.titleSmall)
    Button(
        onClick = { play(PlaybackSource.DRIVE, null) },
        enabled = discReady && connected.busy == null,
        modifier = Modifier.fillMaxWidth(),
    ) { Text(stringResource(R.string.player_play_disc)) }
    val main = connected?.analysis?.let { a -> a.titles.firstOrNull { it.number == a.mainTitle } }
    if (main != null && discReady) {
        OutlinedButton(
            onClick = { SLog.i(TAG, "Knopf: Haupttitel ${main.number} direkt"); play(PlaybackSource.DRIVE, main.number) },
            enabled = connected.busy == null,
            modifier = Modifier.fillMaxWidth(),
        ) { Text(stringResource(R.string.player_play_main_title, main.number, formatDuration(main.durationMs))) }
    }
    Text(driveHint, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    FilledTonalButton(
        onClick = { play(PlaybackSource.ISO, null) },
        enabled = isoOpen,
        modifier = Modifier.fillMaxWidth(),
    ) { Text(stringResource(R.string.player_play_iso)) }
    Text(
        if (isoOpen) "„$isoLabel“" else stringResource(R.string.player_no_iso_hint),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** Preferred languages, handed to dvdnav on the next start (the disc decides what it offers). */
@Composable
private fun LanguageSettings() {
    val prefs = PlaybackManager.preferences
    var audio by remember { mutableStateOf(prefs.audioLanguage) }
    var sub by remember { mutableStateOf(prefs.subtitleLanguage) }
    var menu by remember { mutableStateOf(prefs.menuLanguage) }
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(stringResource(R.string.player_pref_languages), style = MaterialTheme.typography.titleSmall)
            LanguageRow(stringResource(R.string.player_audio), audio) { audio = it; prefs.audioLanguage = it }
            LanguageRow(stringResource(R.string.player_subtitles), sub) { sub = it; prefs.subtitleLanguage = it }
            LanguageRow(stringResource(R.string.player_menus), menu) { menu = it; prefs.menuLanguage = it }
            Text(
                stringResource(R.string.player_pref_languages_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun LanguageRow(label: String, code: String, onSelect: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(label, modifier = Modifier.width(96.dp), style = MaterialTheme.typography.bodyMedium)
        Box {
            OutlinedButton(onClick = { open = true }) { Text(LANGUAGES.firstOrNull { it.code == code }?.let { stringResource(it.label) } ?: code) }
            DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                LANGUAGES.forEach { l ->
                    DropdownMenuItem(
                        text = { Text(stringResource(l.label)) },
                        leadingIcon = { RadioButton(selected = l.code == code, onClick = null) },
                        onClick = {
                            open = false
                            onSelect(l.code)
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun Pad(icon: ImageVector, label: String, enabled: Boolean = true, onClick: () -> Unit) {
    FilledTonalIconButton(onClick = onClick, enabled = enabled, modifier = Modifier.padding(2.dp).size(48.dp)) { Icon(icon, contentDescription = label) }
}

@Composable
private fun TrackMenu(label: String, tracks: List<Track>, selected: String, onSelect: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        OutlinedButton(onClick = { open = true }, enabled = tracks.size > 1) {
            Text(stringResource(R.string.label_value, label, tracks.firstOrNull { it.id == selected }?.name?.take(16) ?: "–"), maxLines = 1)
        }
        TrackDropdown(open, tracks, selected, { open = false }, onSelect)
    }
}

@Composable
private fun TrackIconMenu(icon: ImageVector, label: String, tracks: List<Track>, selected: String, onInteract: () -> Unit, onSelect: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { open = true; onInteract() }, enabled = tracks.size > 1) { Icon(icon, contentDescription = label, tint = Color.White) }
        TrackDropdown(open, tracks, selected, { open = false }, onSelect)
    }
}

@Composable
private fun TrackDropdown(open: Boolean, tracks: List<Track>, selected: String, onDismiss: () -> Unit, onSelect: (String) -> Unit) {
    DropdownMenu(expanded = open, onDismissRequest = onDismiss) {
        tracks.forEach { t ->
            DropdownMenuItem(
                text = { Text(t.name) },
                leadingIcon = { RadioButton(selected = t.id == selected, onClick = null) },
                onClick = {
                    onDismiss()
                    onSelect(t.id)
                },
            )
        }
    }
}

@Composable
private fun where(s: PlaybackState): String =
    if (s.inMenu) {
        stringResource(R.string.player_dvd_menu)
    } else {
        (s.titles.getOrNull(s.title) ?: stringResource(R.string.player_title_n, s.title)) +
            (if (s.chapters > 0) stringResource(R.string.player_where_chapter, s.chapter + 1, s.chapters) else "") +
            " · ${time(s.timeMs)} / ${time(s.lengthMs)}"
    }

private fun time(ms: Long): String {
    if (ms <= 0) return "0:00"
    val s = ms / 1000
    return if (s >= 3600) String.format(Locale.GERMANY, "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) else String.format(Locale.GERMANY, "%d:%02d", s / 60, s % 60)
}

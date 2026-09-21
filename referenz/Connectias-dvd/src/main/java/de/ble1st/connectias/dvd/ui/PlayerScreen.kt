package de.ble1st.connectias.dvd.ui

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.pm.ActivityInfo
import android.hardware.usb.UsbDevice
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.Fullscreen
import androidx.compose.material.icons.filled.FullscreenExit
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.SkipNext
import androidx.compose.material.icons.filled.SkipPrevious
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.viewModel
import de.ble1st.connectias.dvd.core.DvdTitleInfo
import kotlinx.coroutines.delay
import org.videolan.libvlc.util.VLCVideoLayout

/** How long the fullscreen controls stay up after the last touch, YouTube-style. */
private const val CONTROLS_AUTO_HIDE_MS = 3500L

private fun Context.findActivity(): Activity? {
    var context = this
    while (context is ContextWrapper) {
        if (context is Activity) return context
        context = context.baseContext
    }
    return null
}

/**
 * Hides the system status/nav bars and forces landscape while [isFullscreen], restoring both on
 * exit — the "wie bei YouTube" fullscreen the user asked for. Requires
 * `MainActivity.configChanges` to include orientation/screenSize (see AndroidManifest.xml):
 * without it, forcing orientation here would make the OS recreate the whole Activity, which would
 * tear down and rebuild the entire USB/CSS/dvdnav session via [PlayerScreen]'s
 * `DisposableEffect(device)` on every single fullscreen toggle.
 */
@Composable
private fun ApplyFullscreenWindowState(isFullscreen: Boolean) {
    val view = LocalView.current
    if (view.isInEditMode) return
    DisposableEffect(isFullscreen) {
        val activity = view.context.findActivity()
        val window = activity?.window
        val insetsController = window?.let { WindowCompat.getInsetsController(it, view) }
        if (window != null && insetsController != null) {
            WindowCompat.setDecorFitsSystemWindows(window, !isFullscreen)
            if (isFullscreen) {
                insetsController.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                insetsController.hide(WindowInsetsCompat.Type.systemBars())
                activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            } else {
                insetsController.show(WindowInsetsCompat.Type.systemBars())
                activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            }
        }
        onDispose {
            if (window != null && insetsController != null) {
                WindowCompat.setDecorFitsSystemWindows(window, true)
                insetsController.show(WindowInsetsCompat.Type.systemBars())
                activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PlayerScreen(
    device: UsbDevice,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    viewModel: PlayerViewModel = viewModel(),
) {
    val uiState by viewModel.uiState.collectAsState()
    var isFullscreen by remember { mutableStateOf(false) }
    // Fullscreen only: the controls float over the picture, so they have to get out of the way on
    // their own. Outside fullscreen they sit in their own space below the video and always show.
    var controlsVisible by remember { mutableStateOf(true) }
    // Bumped by every touch inside the controls, which re-arms the auto-hide timer below — without
    // it the bar would vanish mid-drag on the seek bar.
    var controlsTouchTick by remember { mutableIntStateOf(0) }
    val showControls = !isFullscreen || controlsVisible
    // Measured, not hardcoded: the overlaid TopAppBar's real rendered height (varies with font
    // scale/theme) — content below it needs this as top padding or the bar covers its first row
    // (real bug: "jetzt fehlt titel 1" — the top app bar was drawn *over* TitlePicker's list with
    // no padding reserved for it, hiding "Titel 1" underneath, not actually missing from the data).
    var topBarHeightPx by remember { mutableStateOf(0) }
    val density = LocalDensity.current

    DisposableEffect(device) {
        viewModel.start(device)
        onDispose { viewModel.stopPlayback() }
    }

    ApplyFullscreenWindowState(isFullscreen)

    // A DVD title runs for well over any screen timeout with no touch input at all — without this
    // the display would blank mid-film (and on this project's USB-OTG setup, waking it back up is
    // the one interaction that must not be needed).
    val view = LocalView.current
    val keepScreenOn = uiState.mode == PlayerMode.PLAYING && uiState.isPlaying
    DisposableEffect(keepScreenOn) {
        view.keepScreenOn = keepScreenOn
        onDispose { view.keepScreenOn = false }
    }

    LaunchedEffect(isFullscreen, controlsVisible, controlsTouchTick, uiState.mode) {
        if (isFullscreen && controlsVisible && uiState.mode == PlayerMode.PLAYING) {
            delay(CONTROLS_AUTO_HIDE_MS)
            controlsVisible = false
        }
    }

    // Back leaves fullscreen first instead of the whole player — the usual expectation, and it also
    // gives a way out if the controls are hidden and the tap-to-show gesture isn't obvious yet.
    BackHandler(enabled = isFullscreen) {
        isFullscreen = false
        controlsVisible = true
    }

    // Leaving playback (back to the title picker, or a failed start) must not strand the user in a
    // forced-landscape screen with no system bars and no top bar to get out by.
    LaunchedEffect(uiState.mode) {
        if (uiState.mode != PlayerMode.PLAYING) {
            isFullscreen = false
            controlsVisible = true
        }
    }

    // Stop playing — and with it the USB reads feeding it — while the app isn't on screen, then
    // pick up where it left off. Only pausing libVLC, so the pipe/pump/dvdnav session survives
    // untouched (see PlayerViewModel.setPaused).
    val lifecycleOwner = LocalLifecycleOwner.current
    var wasPlayingBeforeBackground by remember { mutableStateOf(false) }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_STOP -> {
                    // Read straight from the flow, not from this composition's captured uiState —
                    // the observer outlives the composition pass that created it.
                    wasPlayingBeforeBackground = viewModel.uiState.value.isPlaying
                    viewModel.setPaused(true)
                }
                Lifecycle.Event.ON_START -> if (wasPlayingBeforeBackground) viewModel.setPaused(false)
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    // Plain Box, not Scaffold: controls/status log are overlaid *on top of* the video (like
    // YouTube's fullscreen), not laid out as Column siblings that claim their own screen space
    // below it — the previous Column+weight(1f) layout put the video in a box that only got
    // "the space left over after the controls", so fullscreen was never actually full-screen (real
    // bug report 2026-07-25: "es wird durch die Steuerelemente nach oben gedrückt"). The AndroidView
    // stays at this exact, unconditional call site regardless of mode/fullscreen — only its sibling
    // overlays (title picker, top bar, controls) are conditionally shown — so toggling fullscreen
    // never tears down and recreates the video surface (same lesson as the 2026-07-25 "video output
    // creation failed" bug, see connectias-dvd-architecture memory).
    Box(modifier = modifier.fillMaxSize()) {
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { context -> VLCVideoLayout(context).also { viewModel.attachVideo(it) } },
            onRelease = { viewModel.detachVideo() },
        )
        val contentTopPadding = if (isFullscreen) 0.dp else with(density) { topBarHeightPx.toDp() }
        when (uiState.mode) {
            PlayerMode.LOADING -> LoadingOverlay(errorMessage = uiState.errorMessage, modifier = Modifier.fillMaxSize().padding(top = contentTopPadding))
            PlayerMode.TITLE_PICKER -> TitlePicker(
                titles = uiState.titles,
                errorMessage = uiState.errorMessage,
                onSelect = { title -> viewModel.playTitle(title) },
                modifier = Modifier.fillMaxSize().padding(top = contentTopPadding),
            )
            PlayerMode.PLAYING -> Unit // video shows through; controls overlay below
        }

        // Transparent tap catcher over the video. Deliberately a sibling *before* the top bar and
        // the controls in this Box: Compose hit-tests the topmost child first, so those keep their
        // own clicks and only taps on bare video land here.
        if (uiState.mode == PlayerMode.PLAYING) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .pointerInput(isFullscreen) {
                        detectTapGestures { if (isFullscreen) controlsVisible = !controlsVisible }
                    },
            )
        }

        // A seek/chapter jump rebuilds the whole stream (see PlayerViewModel.navigateAndRestartStream),
        // so the last pre-jump frame stays on screen for a moment. Without this the jump looks like
        // it did nothing — which is exactly how the old, much slower in-stream seek was reported.
        if (uiState.isBuffering) {
            CircularProgressIndicator(modifier = Modifier.align(Alignment.Center))
        }

        if (!isFullscreen) {
            TopAppBar(
                title = { Text(uiState.titleString ?: "DVD-Wiedergabe") },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Zurück")
                    }
                },
                modifier = Modifier.align(Alignment.TopStart).fillMaxWidth().onSizeChanged { topBarHeightPx = it.height },
            )
        }

        if (uiState.mode == PlayerMode.PLAYING && showControls) {
            Column(
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    // Watches touches in the Initial pass, so it sees them without consuming any —
                    // the buttons and the slider underneath still work normally, this only re-arms
                    // the auto-hide timer.
                    .pointerInput(Unit) {
                        awaitPointerEventScope {
                            while (true) {
                                awaitPointerEvent(PointerEventPass.Initial)
                                controlsTouchTick++
                            }
                        }
                    }
                    .background(
                        if (isFullscreen) Color.Black.copy(alpha = 0.6f) else MaterialTheme.colorScheme.surface,
                    ),
            ) {
                PlaybackControls(
                    uiState = uiState,
                    viewModel = viewModel,
                    isFullscreen = isFullscreen,
                    onToggleFullscreen = {
                        isFullscreen = !isFullscreen
                        controlsVisible = true
                    },
                )
                if (!isFullscreen) StatusLog(lines = uiState.statusLines)
            }
        }
    }
}

@Composable
private fun LoadingOverlay(errorMessage: String?, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier.fillMaxSize().background(MaterialTheme.colorScheme.background),
        contentAlignment = Alignment.Center,
    ) {
        if (errorMessage != null) {
            Text(errorMessage, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
        } else {
            CircularProgressIndicator()
        }
    }
}

/**
 * Own replacement for the disc's authored on-screen menu — lists every title on the disc
 * (see [DvdTitleInfo]), including bonus-feature titles a real menu might otherwise gate behind its
 * own buttons. Duration comes from [de.ble1st.connectias.dvd.core.readTitleDurationsSeconds] (own
 * IFO parsing, not `dvdnav_describe_title_chapters()` — that crashed on a real device, see
 * connectias-dvd-architecture memory) and may be missing for a given title if that parse didn't
 * find/understand its VTS; the "Hauptfilm" label is just the longest title *among those with a
 * known duration*, a heuristic, not a disc-authored fact.
 */
@Composable
private fun TitlePicker(
    titles: List<DvdTitleInfo>,
    errorMessage: String?,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    // Opaque background: this overlays the (unconditionally mounted, see PlayerScreen) video
    // surface, which would otherwise show through as a blank/black area behind the list.
    Column(modifier = modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        errorMessage?.let {
            Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp))
        }
        if (titles.isEmpty()) {
            Box(modifier = Modifier.weight(1f).fillMaxSize(), contentAlignment = Alignment.Center) {
                Text("Keine Titel gefunden")
            }
            return
        }

        val mainFeatureTitle = titles.mapNotNull { it.durationSeconds?.let { d -> it.title to d } }
            .maxByOrNull { it.second }?.first

        LazyColumn(modifier = Modifier.weight(1f).fillMaxWidth().padding(16.dp)) {
            items(titles) { title ->
                Card(
                    onClick = { onSelect(title.title) },
                    modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                ) {
                    Column(Modifier.padding(12.dp)) {
                        val label = if (title.title == mainFeatureTitle) "Titel ${title.title} — Hauptfilm" else "Titel ${title.title}"
                        Text(label, style = MaterialTheme.typography.titleMedium)
                        val details = "${title.chapterCount} Kapitel" + (title.durationSeconds?.let { " — ${formatDuration(it)}" } ?: "")
                        Text(details, style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        }
    }
}

private fun formatDuration(seconds: Double): String {
    val totalSeconds = seconds.toInt()
    val h = totalSeconds / 3600
    val m = (totalSeconds % 3600) / 60
    val s = totalSeconds % 60
    return if (h > 0) "%d:%02d:%02d".format(h, m, s) else "%d:%02d".format(m, s)
}

@Composable
private fun PlaybackControls(
    uiState: PlayerUiState,
    viewModel: PlayerViewModel,
    isFullscreen: Boolean,
    onToggleFullscreen: () -> Unit,
) {
    Column(modifier = Modifier.padding(16.dp)) {
        SeekBar(
            currentSeconds = uiState.currentPositionSeconds,
            totalSeconds = uiState.totalDurationSeconds,
            onSeek = viewModel::seekTo,
        )

        Row {
            IconButton(onClick = { viewModel.togglePlayPause() }) {
                Icon(
                    if (uiState.isPlaying) Icons.Filled.Pause else Icons.Filled.PlayArrow,
                    contentDescription = if (uiState.isPlaying) "Pause" else "Abspielen",
                )
            }
            IconButton(onClick = { viewModel.backToTitles() }) {
                Icon(Icons.AutoMirrored.Filled.List, contentDescription = "Titelauswahl")
            }
            IconButton(onClick = { viewModel.previousChapter() }) {
                Icon(Icons.Filled.SkipPrevious, contentDescription = "Vorheriges Kapitel")
            }
            IconButton(onClick = { viewModel.nextChapter() }) {
                Icon(Icons.Filled.SkipNext, contentDescription = "Nächstes Kapitel")
            }
            IconButton(onClick = onToggleFullscreen) {
                Icon(
                    if (isFullscreen) Icons.Filled.FullscreenExit else Icons.Filled.Fullscreen,
                    contentDescription = if (isFullscreen) "Vollbild verlassen" else "Vollbild",
                )
            }
        }

        if (!isFullscreen) {
            TrackPicker(
                label = "Ton",
                tracks = uiState.audioTracks,
                selectedId = uiState.currentAudioTrack,
                onSelect = viewModel::selectAudioTrack,
            )
            TrackPicker(
                label = "Untertitel",
                tracks = uiState.subtitleTracks,
                selectedId = uiState.currentSubtitleTrack,
                onSelect = viewModel::selectSubtitleTrack,
            )
        }
    }
}

/**
 * YouTube-style scrub bar: dragging updates a local [dragValueSeconds] only, [onSeek] (→
 * `PlayerViewModel.seekTo`) fires once on release, not continuously — a live drag would otherwise
 * fire a real `dvdnav_time_search()` many times per second, each of which tears down and rebuilds
 * the pump, pipe and libVLC media (see `PlayerViewModel.navigateAndRestartStream`).
 * [totalSeconds] is null whenever [de.ble1st.connectias.dvd.core.readTitleDurationsSeconds]
 * couldn't determine this title's duration — no scrub target exists then, so the bar is hidden
 * entirely rather than shown non-functional.
 */
@Composable
private fun SeekBar(currentSeconds: Double, totalSeconds: Double?, onSeek: (Double) -> Unit) {
    if (totalSeconds == null || totalSeconds <= 0.0) return
    var dragValueSeconds by remember { mutableStateOf<Float?>(null) }
    val shownSeconds = (dragValueSeconds ?: currentSeconds.toFloat()).coerceIn(0f, totalSeconds.toFloat())

    Column(modifier = Modifier.fillMaxWidth()) {
        Slider(
            value = shownSeconds,
            valueRange = 0f..totalSeconds.toFloat(),
            onValueChange = { dragValueSeconds = it },
            onValueChangeFinished = {
                dragValueSeconds?.let { onSeek(it.toDouble()) }
                dragValueSeconds = null
            },
        )
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(formatDuration(shownSeconds.toDouble()), style = MaterialTheme.typography.bodySmall)
            Text(formatDuration(totalSeconds), style = MaterialTheme.typography.bodySmall)
        }
    }
}

/** Live setup/playback progress — visible in-screen since the phone can't stay on adb while the OTG drive is attached. */
@Composable
private fun StatusLog(lines: List<String>) {
    if (lines.isEmpty()) return
    val listState = rememberLazyListState()
    LaunchedEffect(lines.size) {
        if (lines.isNotEmpty()) listState.animateScrollToItem(lines.lastIndex)
    }

    LazyColumn(
        state = listState,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = 140.dp)
            .background(MaterialTheme.colorScheme.surfaceVariant)
            .padding(8.dp),
    ) {
        items(lines) { line ->
            Text(line, style = MaterialTheme.typography.bodySmall)
        }
    }
}

@Composable
private fun TrackPicker(
    label: String,
    tracks: List<DvdTrackUi>,
    selectedId: Int,
    onSelect: (Int) -> Unit,
) {
    if (tracks.isEmpty()) return
    var expanded by remember { mutableStateOf(false) }
    val selectedName = tracks.find { it.id == selectedId }?.label ?: "—"

    Box {
        TextButton(onClick = { expanded = true }, modifier = Modifier.fillMaxWidth()) {
            Text("$label: $selectedName")
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            tracks.forEach { track ->
                DropdownMenuItem(
                    text = { Text(track.label) },
                    onClick = {
                        onSelect(track.id)
                        expanded = false
                    },
                )
            }
        }
    }
}

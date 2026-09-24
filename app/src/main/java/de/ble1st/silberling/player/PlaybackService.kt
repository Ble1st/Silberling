package de.ble1st.silberling.player

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.media.session.MediaSession
import android.media.session.PlaybackState as SessionState
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.content.ContextCompat
import de.ble1st.silberling.MainActivity
import de.ble1st.silberling.R
import de.ble1st.silberling.log.MemoryReport
import de.ble1st.silberling.log.SLog
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * Keeps playback alive while the app is in the background or the screen is off: foreground
 * service (type mediaPlayback) with a media notification, a [MediaSession] for headset and
 * Bluetooth media buttons, and a partial wake lock so the USB reads keep flowing. Started by
 * [PlaybackManager] when VLC starts, stopped when playback ends.
 */
class PlaybackService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var session: MediaSession? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var started = false
    private var screenRegistered = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        SLog.i(TAG, "Dienst erzeugt")
        createChannel()
        session = MediaSession(this, "Silberling").apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() = cmd("Session: Play") { PlaybackManager.resume() }
                override fun onPause() = cmd("Session: Pause") { PlaybackManager.pause() }
                override fun onSkipToNext() = cmd("Session: Weiter") { PlaybackManager.chapter(1) }
                override fun onSkipToPrevious() = cmd("Session: Zurück") { PlaybackManager.chapter(-1) }
                override fun onFastForward() = cmd("Session: Vorspulen") { PlaybackManager.jump(30_000) }
                override fun onRewind() = cmd("Session: Zurückspulen") { PlaybackManager.jump(-10_000) }
                override fun onSeekTo(pos: Long) = cmd("Session: Suchen $pos") { PlaybackManager.seekTo(pos) }
                override fun onStop() = cmd("Session: Stopp") { PlaybackManager.stop("Mediensteuerung: Stopp") }
            })
            setSessionActivity(contentIntent())
            isActive = true
        }
        wakeLock = getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Silberling:Wiedergabe")
            .apply {
                setReferenceCounted(false)
                acquire(6 * 60 * 60 * 1000L)
            }
        SLog.i(TAG, "Wakelock gehalten (max. 6 h)")
        SLog.i(TAG, MemoryReport.line(this, "Dienst gestartet"))
        ContextCompat.registerReceiver(
            this,
            screenReceiver,
            IntentFilter().apply {
                addAction(Intent.ACTION_SCREEN_OFF)
                addAction(Intent.ACTION_SCREEN_ON)
            },
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        screenRegistered = true
        startWatchdog()
        scope.launch {
            PlaybackManager.state
                .map { NotificationContent(it.discTitle, it.paused, it.inMenu, it.titles.getOrNull(it.title), it.chapter, it.chapters, it.timeMs / 5000, it.lengthMs) }
                .distinctUntilChanged()
                .collect { update(it) }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_TOGGLE -> cmd("Benachrichtigung: Play/Pause") { PlaybackManager.togglePause() }
            ACTION_NEXT -> cmd("Benachrichtigung: Kapitel vor") { PlaybackManager.chapter(1) }
            ACTION_PREV -> cmd("Benachrichtigung: Kapitel zurück") { PlaybackManager.chapter(-1) }
            ACTION_STOP -> cmd("Benachrichtigung: Stopp") { PlaybackManager.stop("Benachrichtigung: Stopp") }
        }
        if (!started) {
            started = true
            val s = PlaybackManager.state.value
            val n = build(NotificationContent(s.discTitle, s.paused, s.inMenu, null, s.chapter, s.chapters, 0, s.lengthMs))
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(NOTIFICATION_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
            } else {
                startForeground(NOTIFICATION_ID, n)
            }
            SLog.i(TAG, "Vordergrund-Dienst läuft (Benachrichtigung $NOTIFICATION_ID)")
        }
        return START_NOT_STICKY
    }

    /**
     * Phase 6.5: playback is meant to survive the screen going off — this is where the log says
     * whether it actually did. A stutter that only happens with a dark screen (Doze, CPU
     * governor) is otherwise invisible, since there is nobody watching when it happens.
     */
    private val screenReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val s = PlaybackManager.state.value
            SLog.i(
                TAG,
                "Bildschirm ${if (intent.action == Intent.ACTION_SCREEN_OFF) "aus" else "an"}: " +
                    "Wiedergabe ${s.phase}${if (s.paused) " (pausiert)" else ""}, ${s.timeMs} ms, Wakelock ${wakeLock?.isHeld == true}",
            )
            SLog.i(TAG, MemoryReport.line(context, "Bildschirm ${if (intent.action == Intent.ACTION_SCREEN_OFF) "aus" else "an"}"))
        }
    }

    /**
     * Phase 6.5: a foreground service that outlives its playback keeps a wake lock and a
     * notification for nothing. Nobody would notice except the battery, so the service watches
     * itself and shuts down rather than lingering.
     */
    private fun startWatchdog() {
        scope.launch {
            while (true) {
                delay(WATCHDOG_INTERVAL_MS)
                val s = PlaybackManager.state.value
                if (s.phase == Phase.PLAYING || s.phase == Phase.OPENING) continue
                SLog.w(TAG, "Wachhund: Dienst läuft, aber Wiedergabe ist ${s.phase} – Dienst wird beendet")
                stopSelf()
                return@launch
            }
        }
    }

    override fun onDestroy() {
        SLog.i(TAG, "Dienst endet")
        if (screenRegistered) {
            runCatching { unregisterReceiver(screenReceiver) }.onFailure { SLog.w(TAG, "unregisterReceiver: ${it.message}") }
            screenRegistered = false
        }
        scope.cancel()
        session?.run {
            isActive = false
            release()
        }
        wakeLock?.takeIf { it.isHeld }?.release()
        SLog.i(TAG, "Wakelock freigegeben")
        super.onDestroy()
    }

    private fun cmd(what: String, action: () -> Unit) {
        SLog.i(TAG, what)
        action()
    }

    private data class NotificationContent(
        val disc: String,
        val paused: Boolean,
        val inMenu: Boolean,
        val titleName: String?,
        val chapter: Int,
        val chapters: Int,
        val timeBucket: Long,
        val lengthMs: Long,
    )

    private fun update(c: NotificationContent) {
        if (!started) return
        val s = PlaybackManager.state.value
        session?.setPlaybackState(
            SessionState.Builder()
                .setActions(
                    SessionState.ACTION_PLAY or SessionState.ACTION_PAUSE or SessionState.ACTION_PLAY_PAUSE or
                        SessionState.ACTION_SKIP_TO_NEXT or SessionState.ACTION_SKIP_TO_PREVIOUS or SessionState.ACTION_STOP or
                        SessionState.ACTION_FAST_FORWARD or SessionState.ACTION_REWIND or SessionState.ACTION_SEEK_TO,
                )
                .setState(if (c.paused) SessionState.STATE_PAUSED else SessionState.STATE_PLAYING, s.timeMs, if (c.paused) 0f else 1f)
                .build(),
        )
        session?.setMetadata(
            android.media.MediaMetadata.Builder()
                .putString(android.media.MediaMetadata.METADATA_KEY_TITLE, c.disc.ifBlank { getString(R.string.player_disc_fallback) })
                .putString(android.media.MediaMetadata.METADATA_KEY_ARTIST, subtitle(c))
                .putLong(android.media.MediaMetadata.METADATA_KEY_DURATION, c.lengthMs)
                .build(),
        )
        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, build(c))
    }

    private fun subtitle(c: NotificationContent) = when {
        c.inMenu -> getString(R.string.player_dvd_menu)
        c.chapters > 0 -> (c.titleName ?: getString(R.string.notif_film)) + getString(R.string.player_where_chapter, c.chapter + 1, c.chapters)
        else -> c.titleName ?: getString(R.string.notif_channel_playback)
    }

    private fun build(c: NotificationContent): Notification {
        val b = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setContentTitle(c.disc.ifBlank { getString(R.string.player_disc_fallback) })
            .setContentText(subtitle(c))
            .setContentIntent(contentIntent())
            .setOngoing(!c.paused)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setCategory(Notification.CATEGORY_TRANSPORT)
            .addAction(action(android.R.drawable.ic_media_previous, getString(R.string.player_chapter_prev), ACTION_PREV))
            .addAction(
                if (c.paused) action(android.R.drawable.ic_media_play, getString(R.string.player_play), ACTION_TOGGLE)
                else action(android.R.drawable.ic_media_pause, getString(R.string.player_pause), ACTION_TOGGLE),
            )
            .addAction(action(android.R.drawable.ic_media_next, getString(R.string.player_chapter_next), ACTION_NEXT))
            .addAction(action(android.R.drawable.ic_menu_close_clear_cancel, getString(R.string.player_stop), ACTION_STOP))
            .setStyle(Notification.MediaStyle().setMediaSession(session?.sessionToken).setShowActionsInCompactView(0, 1, 2))
        return b.build()
    }

    private fun action(icon: Int, title: String, action: String): Notification.Action {
        val pi = PendingIntent.getService(
            this, action.hashCode(), Intent(this, PlaybackService::class.java).setAction(action),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return Notification.Action.Builder(android.graphics.drawable.Icon.createWithResource(this, icon), title, pi).build()
    }

    private fun contentIntent(): PendingIntent = PendingIntent.getActivity(
        this, 0,
        Intent(this, MainActivity::class.java).setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
            .putExtra(MainActivity.EXTRA_OPEN_PLAYER, true),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun createChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL_ID, getString(R.string.notif_channel_playback), NotificationManager.IMPORTANCE_LOW).apply {
                    description = getString(R.string.notif_channel_playback_description)
                    setShowBadge(false)
                },
            )
            SLog.i(TAG, "Benachrichtigungskanal „$CHANNEL_ID“ angelegt")
        }
    }

    companion object {
        private const val TAG = "service"
        private const val CHANNEL_ID = "wiedergabe"
        private const val NOTIFICATION_ID = 42
        private const val WATCHDOG_INTERVAL_MS = 30_000L
        private const val ACTION_TOGGLE = "de.ble1st.silberling.TOGGLE"
        private const val ACTION_NEXT = "de.ble1st.silberling.NEXT"
        private const val ACTION_PREV = "de.ble1st.silberling.PREV"
        private const val ACTION_STOP = "de.ble1st.silberling.STOP"

        fun start(context: Context) {
            SLog.i(TAG, "Dienst wird gestartet")
            ContextCompat.startForegroundService(context, Intent(context, PlaybackService::class.java))
        }

        fun stop(context: Context) {
            SLog.i(TAG, "Dienst wird beendet")
            context.stopService(Intent(context, PlaybackService::class.java))
        }
    }
}

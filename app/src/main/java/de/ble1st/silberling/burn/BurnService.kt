package de.ble1st.silberling.burn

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
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.content.ContextCompat
import de.ble1st.silberling.MainActivity
import de.ble1st.silberling.R
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.usb.BurnRun
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.DriveState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * Step 7.5: keeps a burn alive when the app goes to the background or the screen goes off – a
 * burn that stalls halfway is a lost blank. Foreground service (type connectedDevice: the USB
 * drive), a progress notification and a partial wake lock. Started by [DriveManager] when a burn
 * starts; stops itself as soon as the drive is no longer burning, leaving a result notification.
 */
class BurnService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var wakeLock: PowerManager.WakeLock? = null
    private var started = false
    private var lastRun: BurnRun? = null
    private var screenRegistered = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        SLog.i(TAG, "Brenn-Dienst erzeugt")
        createChannel()
        wakeLock = getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Silberling:Brennen")
            .apply {
                setReferenceCounted(false)
                acquire(WAKE_LOCK_MAX_MS)
            }
        SLog.i(TAG, "Wakelock gehalten (max. ${WAKE_LOCK_MAX_MS / 3_600_000} h)")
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
    }

    /** Whether the burn survives the screen going off is exactly what the log has to show. */
    private val screenReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val c = DriveManager.state.value as? DriveState.Connected
            val p = c?.burn?.progress
            val where = when {
                c?.busy != DriveManager.BURN_BUSY -> "kein Brand aktiv"
                p == null -> "Brand läuft (Vorbereitung)"
                else -> "Brand läuft (${p.phaseText}, ${p.doneMib}/${p.totalMib} MiB)"
            }
            SLog.i(TAG, "Bildschirm ${if (intent.action == Intent.ACTION_SCREEN_OFF) "aus" else "an"}: $where, Wakelock ${wakeLock?.isHeld == true}")
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (started) return START_NOT_STICKY
        started = true
        if (!goForeground()) {
            stopSelf()
            return START_NOT_STICKY
        }
        scope.launch {
            DriveManager.state
                .map { s -> (s as? DriveState.Connected)?.let { c -> if (c.busy == DriveManager.BURN_BUSY) c.burn else null } }
                // Progress changes twice a second; the notification only needs whole percents.
                .distinctUntilChanged { a, b -> a?.let(::bucket) == b?.let(::bucket) }
                .collect { run ->
                    if (run == null) {
                        finish()
                    } else {
                        lastRun = run
                        getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, progressNotification(run))
                    }
                }
        }
        return START_NOT_STICKY
    }

    private fun goForeground(): Boolean {
        val n = progressNotification(null)
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(NOTIFICATION_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
            } else {
                startForeground(NOTIFICATION_ID, n)
            }
            SLog.i(TAG, "Vordergrund-Dienst läuft (Typ connectedDevice, Benachrichtigung $NOTIFICATION_ID)")
            true
        } catch (e: Exception) {
            // Without the foreground the burn still runs as long as the screen stays on (the burn
            // card keeps it on); in the background Android may freeze the process.
            SLog.e(TAG, "Vordergrund-Dienst verweigert – Brand läuft ohne Schutz weiter, Bildschirm anlassen!", e)
            false
        }
    }

    /** The burn is over: result notification instead of the progress one, then stop. */
    private fun finish() {
        val final = (DriveManager.state.value as? DriveState.Connected)?.burn ?: lastRun
        val nm = getSystemService(NotificationManager::class.java)
        val (title, text) = when {
            final == null -> getString(R.string.burn_notif_ended) to getString(R.string.burn_notif_drive_gone)
            final.report?.failed == false && final.report.verify?.passed == false -> getString(R.string.burn_notif_verify_failed) to final.report.verify.text
            final.report?.failed == false -> getString(
                if (final.simulate) R.string.burn_notif_simulated else if (final.report.verify?.passed == true) R.string.burn_notif_verified else R.string.burn_notif_done,
            ) to final.title
            final.report != null -> getString(R.string.burn_notif_failed) to (final.report.error ?: final.title)
            final.error != null -> getString(R.string.burn_notif_not_started) to final.error
            else -> getString(R.string.burn_notif_ended) to getString(R.string.burn_notif_drive_gone_details)
        }
        SLog.i(TAG, "Brennen vorbei: $title – $text")
        nm.notify(RESULT_NOTIFICATION_ID, base().setContentTitle(title).setContentText(text).setAutoCancel(true).build())
        stopSelf()
    }

    override fun onDestroy() {
        SLog.i(TAG, "Brenn-Dienst endet")
        if (screenRegistered) {
            runCatching { unregisterReceiver(screenReceiver) }.onFailure { SLog.w(TAG, "unregisterReceiver: ${it.message}") }
            screenRegistered = false
        }
        scope.cancel()
        wakeLock?.takeIf { it.isHeld }?.release()
        SLog.i(TAG, "Wakelock freigegeben")
        super.onDestroy()
    }

    private fun bucket(r: BurnRun): String {
        val p = r.progress ?: return "start"
        val percent = if (p.countsSectors) (p.fraction * 100).toInt() else p.phasePercent?.toInt() ?: -1
        return "${p.phase}/$percent/${r.cancelRequested}"
    }

    private fun progressNotification(run: BurnRun?): Notification {
        val p = run?.progress
        val b = base()
            .setContentTitle(run?.title ?: getString(R.string.burn_notif_title_default))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_PROGRESS)
        when {
            run?.cancelRequested == true -> b.setContentText(getString(R.string.burn_notif_cancelling)).setProgress(0, 0, true)
            p == null -> b.setContentText(getString(R.string.burn_notif_checking_blank)).setProgress(0, 0, true)
            p.countsSectors -> b.setContentText(getString(if (p.phase == "Verify") R.string.burn_notif_verify_progress_mib else R.string.burn_notif_progress_mib, p.doneMib, p.totalMib)).setProgress(1000, (p.fraction * 1000).toInt(), false)
            else -> {
                b.setContentText(p.phasePercent?.let { getString(R.string.burn_notif_phase_percent, p.phaseText, it) } ?: getString(R.string.burn_notif_phase_pending, p.phaseText))
                p.phasePercent?.let { b.setProgress(100, it.toInt(), false) } ?: b.setProgress(0, 0, true)
            }
        }
        return b.build()
    }

    private fun base(): Notification.Builder = Notification.Builder(this, CHANNEL_ID)
        .setSmallIcon(R.mipmap.ic_launcher)
        .setContentIntent(
            PendingIntent.getActivity(
                this, 1,
                Intent(this, MainActivity::class.java).setFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            ),
        )
        .setVisibility(Notification.VISIBILITY_PUBLIC)

    private fun createChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        if (nm.getNotificationChannel(CHANNEL_ID) == null) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL_ID, getString(R.string.burn_notif_channel), NotificationManager.IMPORTANCE_LOW).apply {
                    description = getString(R.string.burn_notif_channel_description)
                    setShowBadge(false)
                },
            )
            SLog.i(TAG, "Benachrichtigungskanal „$CHANNEL_ID“ angelegt")
        }
    }

    companion object {
        private const val TAG = "burn/service"
        private const val CHANNEL_ID = "brennen"
        private const val NOTIFICATION_ID = 43
        private const val RESULT_NOTIFICATION_ID = 44
        /** A full DVD at 1x takes about an hour; the close chain adds minutes. */
        private const val WAKE_LOCK_MAX_MS = 3 * 60 * 60 * 1000L

        fun start(context: Context) {
            SLog.i(TAG, "Brenn-Dienst wird gestartet")
            try {
                ContextCompat.startForegroundService(context, Intent(context, BurnService::class.java))
            } catch (e: Exception) {
                SLog.e(TAG, "Brenn-Dienst nicht startbar – Brand läuft ohne Schutz weiter", e)
            }
        }
    }
}

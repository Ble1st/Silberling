package de.ble1st.silberling

import android.app.PictureInPictureParams
import android.content.Intent
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.util.Rational
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.lifecycleScope
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.player.PlaybackManager
import de.ble1st.silberling.player.PlayerUi
import de.ble1st.silberling.ui.nav.AppScaffold
import de.ble1st.silberling.ui.theme.SilberlingTheme
import de.ble1st.silberling.usb.DriveManager
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        SLog.i(TAG, "onCreate: action=${intent?.action}")
        DriveManager.onActivityIntent(intent)
        handlePlayerExtra(intent)
        setContent {
            SilberlingTheme {
                AppScaffold()
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            // Android 12+: the system itself animates into PiP on the home gesture while a film
            // runs – smoother than entering it from onUserLeaveHint.
            lifecycleScope.launch {
                PlaybackManager.state.map { PlaybackManager.canEnterPip() }.distinctUntilChanged().collect { eligible ->
                    val ok = runCatching { setPictureInPictureParams(pipParams(autoEnter = eligible)) }
                        .onFailure { SLog.w(TAG, "setPictureInPictureParams: ${it.message}") }.isSuccess
                    SLog.i(TAG, "Bild im Bild automatisch: $eligible (gesetzt: $ok)")
                }
            }
        }
    }

    private fun pipParams(autoEnter: Boolean): PictureInPictureParams {
        val b = PictureInPictureParams.Builder().setAspectRatio(Rational(16, 9))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) b.setAutoEnterEnabled(autoEnter).setSeamlessResizeEnabled(true)
        return b.build()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        SLog.i(TAG, "onNewIntent: action=${intent.action}, data=${intent.data}, extras=${intent.extras?.keySet()}")
        DriveManager.onActivityIntent(intent)
        handlePlayerExtra(intent)
    }

    private fun handlePlayerExtra(intent: Intent?) {
        if (intent?.getBooleanExtra(EXTRA_OPEN_PLAYER, false) == true) {
            SLog.i(TAG, "Aus der Benachrichtigung: Player-Tab öffnen")
            PlayerUi.openPlayer.value++
        }
    }

    /** Remote controls, keyboards and gamepads drive the player (keys no focused view consumed). */
    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (PlaybackManager.onKey(keyCode)) return true
        return super.onKeyDown(keyCode, event)
    }

    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            SLog.d(TAG, "onUserLeaveHint: Bild im Bild übernimmt das System (Auto-Enter: ${PlaybackManager.canEnterPip()})")
            return
        }
        if (PlaybackManager.canEnterPip()) {
            SLog.i(TAG, "App wird verlassen während ein Film läuft → Bild im Bild")
            val ok = runCatching {
                enterPictureInPictureMode(pipParams(autoEnter = false))
            }.onFailure { SLog.w(TAG, "Bild im Bild nicht möglich: ${it.message}") }.getOrDefault(false)
            SLog.i(TAG, "enterPictureInPictureMode → $ok")
        }
    }

    override fun onPictureInPictureModeChanged(isInPictureInPictureMode: Boolean, newConfig: Configuration) {
        super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
        SLog.i(TAG, "Bild im Bild: $isInPictureInPictureMode")
        PlayerUi.pip.value = isInPictureInPictureMode
    }

    override fun onStop() {
        super.onStop()
        // A visible PiP window only pauses the activity; being stopped while still in PiP mode
        // means the user swiped the window away → end playback like the VLC app does.
        if (isInPictureInPictureMode) {
            SLog.i(TAG, "Bild-im-Bild-Fenster geschlossen → Wiedergabe endet")
            PlaybackManager.stop("Bild im Bild geschlossen")
            return
        }
        // Phase 6.4: from here on Android may kill the process at any time without telling us,
        // so the position is written now rather than waiting for the next periodic save.
        PlaybackManager.saveResumeNow("App im Hintergrund")
    }

    companion object {
        private const val TAG = "MainActivity"
        const val EXTRA_OPEN_PLAYER = "de.ble1st.silberling.OPEN_PLAYER"
    }
}

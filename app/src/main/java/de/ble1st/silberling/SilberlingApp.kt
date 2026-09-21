package de.ble1st.silberling

import android.app.Application
import de.ble1st.silberling.log.LifecycleLogger
import de.ble1st.silberling.log.LogSystem
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.player.PlaybackManager
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.IsoManager

class SilberlingApp : Application() {
    override fun onCreate() {
        super.onCreate()
        LogSystem.init(this)
        registerActivityLifecycleCallbacks(LifecycleLogger)
        DriveManager.init(this)
        IsoManager.init(this)
        PlaybackManager.init(this)
        SLog.i(TAG, "Application.onCreate abgeschlossen")
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        SLog.w(TAG, "onTrimMemory(level=$level)")
    }

    private companion object {
        const val TAG = "App"
    }
}

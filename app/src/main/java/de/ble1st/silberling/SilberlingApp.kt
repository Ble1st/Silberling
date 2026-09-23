package de.ble1st.silberling

import android.app.Application
import de.ble1st.silberling.burn.BurnImage
import de.ble1st.silberling.burn.FolderSource
import de.ble1st.silberling.files.FileExplorer
import de.ble1st.silberling.log.LifecycleLogger
import de.ble1st.silberling.log.LogSystem
import de.ble1st.silberling.log.MemoryReport
import de.ble1st.silberling.log.SLog
import de.ble1st.silberling.player.PlaybackManager
import de.ble1st.silberling.usb.DriveManager
import de.ble1st.silberling.usb.IsoManager

class SilberlingApp : Application() {
    override fun onCreate() {
        super.onCreate()
        LogSystem.init(this)
        registerActivityLifecycleCallbacks(LifecycleLogger)
        if (NativeBridge.isLoaded) NativeBridge.nativeSetKeyCacheDir(java.io.File(filesDir, "css-keys").absolutePath)
        DriveManager.init(this)
        IsoManager.init(this)
        BurnImage.init(this)
        FileExplorer.init(this)
        FolderSource.init(this)
        PlaybackManager.init(this)
        MemoryReport.log(this, "Start")
        SLog.i(TAG, "Application.onCreate abgeschlossen")
    }

    /**
     * Phase 6.6: give the block cache back before Android decides to kill us instead. The stream
     * keeps its read-ahead window whatever we ask for, so playback survives the trim.
     */
    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        SLog.w(TAG, "onTrimMemory(level=$level = ${MemoryReport.trimLevelName(level)})")
        SLog.w(TAG, MemoryReport.line(this, "beim Trimmen"))
        val budget = MemoryReport.cacheBudgetMib(level)
        if (budget == null) {
            SLog.i(TAG, "Kein Speicherdruck für uns – Blockcache bleibt unverändert")
            return
        }
        if (!NativeBridge.isLoaded) return
        runCatching { NativeBridge.nativeStreamTrim(budget, MemoryReport.trimLevelName(level)) }
            .onFailure { SLog.w(TAG, "nativeStreamTrim fehlgeschlagen: ${it.message}") }
        SLog.i(TAG, MemoryReport.line(this, "nach dem Trimmen"))
    }

    private companion object {
        const val TAG = "App"
    }
}

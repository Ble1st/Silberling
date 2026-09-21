package de.ble1st.silberling.log

import android.app.ActivityManager
import android.app.Application
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.os.Build
import android.os.Process
import de.ble1st.silberling.NativeBridge
import java.util.Locale
import java.util.TimeZone

/** Everything about the device and build that could matter when reading a log from someone's phone. */
object SessionHeader {
    private const val TAG = "session"

    fun log(app: Application) {
        val pm = app.packageManager
        val pkg = pm.getPackageInfo(app.packageName, 0)
        val versionCode = if (Build.VERSION.SDK_INT >= 28) pkg.longVersionCode else @Suppress("DEPRECATION") pkg.versionCode.toLong()
        val debuggable = (app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0
        val am = app.getSystemService(ActivityManager::class.java)
        val mem = ActivityManager.MemoryInfo().also { am.getMemoryInfo(it) }
        val display = app.resources.displayMetrics
        val native = if (NativeBridge.isLoaded) runCatching { NativeBridge.nativeVersion() }.getOrElse { "Fehler: $it" } else "nicht geladen: ${NativeBridge.loadError}"

        SLog.i(TAG, buildString {
            appendLine("===== Silberling Sitzung ${LogSystem.sessionId} =====")
            appendLine("App: ${app.packageName} ${pkg.versionName} (Code $versionCode), debuggable=$debuggable, targetSdk=${app.applicationInfo.targetSdkVersion}")
            appendLine("Installiert: ${pkg.firstInstallTime.asDate()}, aktualisiert: ${pkg.lastUpdateTime.asDate()}")
            appendLine("Native: $native")
            appendLine("Gerät: ${Build.MANUFACTURER} ${Build.MODEL} (brand=${Build.BRAND}, device=${Build.DEVICE}, product=${Build.PRODUCT}, hardware=${Build.HARDWARE}, board=${Build.BOARD})")
            if (Build.VERSION.SDK_INT >= 31) appendLine("SoC: ${Build.SOC_MANUFACTURER} ${Build.SOC_MODEL}")
            appendLine("Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT}), Patch ${Build.VERSION.SECURITY_PATCH}, Build ${Build.VERSION.INCREMENTAL}")
            appendLine("Fingerprint: ${Build.FINGERPRINT}")
            appendLine("ABIs: ${Build.SUPPORTED_ABIS.joinToString()}")
            appendLine("USB-Host: ${pm.hasSystemFeature(PackageManager.FEATURE_USB_HOST)}, USB-Accessory: ${pm.hasSystemFeature(PackageManager.FEATURE_USB_ACCESSORY)}")
            appendLine("Speicher: memoryClass=${am.memoryClass} MB, large=${am.largeMemoryClass} MB, RAM gesamt=${mem.totalMem / 1_048_576} MB, frei=${mem.availMem / 1_048_576} MB, lowRam=${am.isLowRamDevice}")
            appendLine("Display: ${display.widthPixels}x${display.heightPixels} px, density=${display.density}")
            appendLine("Prozess: pid=${Process.myPid()}, uid=${Process.myUid()}${if (Build.VERSION.SDK_INT >= 28) ", name=${Application.getProcessName()}" else ""}")
            appendLine("Locale: ${Locale.getDefault()}, Zeitzone: ${TimeZone.getDefault().id}")
            append("Log: dir=${LogSystem.logDir}, Datei=${LogSystem.currentLogFile()}, Level=${LogSystem.level()}, Backend=${SLog.backend::class.simpleName}")
        })
    }

    private fun Long.asDate(): String =
        java.text.SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.US).format(java.util.Date(this))
}

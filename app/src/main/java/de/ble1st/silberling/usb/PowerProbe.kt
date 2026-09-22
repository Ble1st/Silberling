package de.ble1st.silberling.usb

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager

/**
 * Battery reading for the log. A bus-powered drive draws from the phone over OTG; comparing the
 * current before and after tray motion or a long read shows whether a powered hub is needed.
 *
 * [PowerSample] is the structured form [PowerWatch] keeps in its ring buffer; [snapshot] is the
 * one-line text for the log.
 */
data class PowerSample(
    val atMs: Long,
    /** Battery charge in percent, or -1. */
    val level: Int,
    /** Raw CURRENT_NOW. The API says µA; Samsung and others report mA. Negative = discharging. */
    val currentNow: Int,
    val currentAverage: Int,
    val voltageMv: Int,
    val tempTenthC: Int?,
    val plugged: String,
    /** What the drive was doing when this was taken ("Ruhe", "Lesen", "Schublade", …). */
    val load: String,
) {
    /** Discharge as a positive number, in whatever unit the phone reports. */
    val drain: Int get() = if (currentNow < 0) -currentNow else 0

    fun line(): String =
        "$level %, $plugged, CURRENT_NOW=$currentNow, CURRENT_AVERAGE=$currentAverage, $voltageMv mV" +
            (tempTenthC?.let { ", %.1f °C".format(it / 10.0) } ?: "") + ", Last: $load"
}

object PowerProbe {
    fun sample(context: Context, load: String): PowerSample {
        val bm = context.getSystemService(BatteryManager::class.java)
        val sticky = runCatching { context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED)) }.getOrNull()
        val plugged = when (sticky?.getIntExtra(BatteryManager.EXTRA_PLUGGED, -1)) {
            0 -> "Akku"
            BatteryManager.BATTERY_PLUGGED_AC -> "Netzteil"
            BatteryManager.BATTERY_PLUGGED_USB -> "USB"
            BatteryManager.BATTERY_PLUGGED_WIRELESS -> "kabellos"
            BatteryManager.BATTERY_PLUGGED_DOCK -> "Dock"
            else -> "?"
        }
        return PowerSample(
            atMs = System.currentTimeMillis(),
            level = bm?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY) ?: -1,
            currentNow = bm?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW) ?: 0,
            currentAverage = bm?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_AVERAGE) ?: 0,
            voltageMv = sticky?.getIntExtra(BatteryManager.EXTRA_VOLTAGE, -1) ?: -1,
            tempTenthC = sticky?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Int.MIN_VALUE)?.takeIf { it != Int.MIN_VALUE },
            plugged = plugged,
            load = load,
        )
    }

    /** One line for the log; the unit caveat is spelled out because it differs per vendor. */
    fun snapshot(context: Context): String {
        val s = sample(context, PowerWatch.load)
        return "Akku ${s.level} %, Quelle ${s.plugged}, CURRENT_NOW=${s.currentNow} (µA laut API, Samsung: mA; negativ = Entladen), " +
            "CURRENT_AVERAGE=${s.currentAverage}, ${s.voltageMv} mV" + (s.tempTenthC?.let { ", %.1f °C".format(it / 10.0) } ?: "")
    }
}

package de.ble1st.silberling.usb

import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager

/**
 * Battery snapshot for the log. A bus-powered drive draws from the phone over OTG; comparing
 * the current before and after tray motion shows whether a Y-cable/hub is needed.
 */
object PowerProbe {
    fun snapshot(context: Context): String {
        val bm = context.getSystemService(BatteryManager::class.java)
        val sticky = runCatching { context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED)) }.getOrNull()
        val level = bm?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY)
        val currentNow = bm?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_NOW)
        val currentAvg = bm?.getIntProperty(BatteryManager.BATTERY_PROPERTY_CURRENT_AVERAGE)
        val plugged = when (sticky?.getIntExtra(BatteryManager.EXTRA_PLUGGED, -1)) {
            0 -> "Akku"
            BatteryManager.BATTERY_PLUGGED_AC -> "Netzteil"
            BatteryManager.BATTERY_PLUGGED_USB -> "USB"
            BatteryManager.BATTERY_PLUGGED_WIRELESS -> "kabellos"
            BatteryManager.BATTERY_PLUGGED_DOCK -> "Dock"
            else -> "?"
        }
        val voltage = sticky?.getIntExtra(BatteryManager.EXTRA_VOLTAGE, -1)
        val temp = sticky?.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, Int.MIN_VALUE)?.takeIf { it != Int.MIN_VALUE }
        // The API says µA, but Samsung (and others) report mA; log the raw value with both readings.
        return "Akku $level %, Quelle $plugged, CURRENT_NOW=$currentNow (µA laut API, Samsung: mA; negativ = Entladen), " +
            "CURRENT_AVERAGE=$currentAvg, $voltage mV" +
            (temp?.let { ", %.1f °C".format(it / 10.0) } ?: "")
    }
}

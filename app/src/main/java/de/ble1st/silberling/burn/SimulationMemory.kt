package de.ble1st.silberling.burn

import android.content.Context
import de.ble1st.silberling.R
import de.ble1st.silberling.log.SLog
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * Remembers the last simulated burn across app restarts. After a Test-Write burn the GP57ES40
 * showed the untouched CD-R as a CD-ROM carrying the simulated track (capacity = the simulated
 * sectors + 2 run-out blocks) until the drive had been without power (logs/device-20260923b).
 * A disc that then refuses to be read is explained with this.
 */
object SimulationMemory {
    private const val TAG = "burn/sim"
    private const val PREFS = "burn"

    fun remember(context: Context, profile: String, sectors: Long) {
        SLog.i(TAG, "Simulation gemerkt: $sectors Sektoren auf $profile")
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putLong("sim_at", System.currentTimeMillis())
            .putLong("sim_sectors", sectors)
            .putString("sim_profile", profile)
            .apply()
    }

    /** "Letzte Simulation: 23.09. 13:48, 25600 Sektoren (50 MiB) auf CD-R", or null. */
    fun describe(context: Context): String? {
        val p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val at = p.getLong("sim_at", 0).takeIf { it > 0 } ?: return null
        val sectors = p.getLong("sim_sectors", 0)
        val when_ = SimpleDateFormat("dd.MM. HH:mm", Locale.GERMANY).format(Date(at))
        return context.resources.getQuantityString(R.plurals.burn_last_simulation, sectors.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(), when_, sectors, sectors * 2048 / 1048576, p.getString("sim_profile", "?"))
    }
}

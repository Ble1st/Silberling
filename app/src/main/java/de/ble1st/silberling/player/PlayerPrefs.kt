package de.ble1st.silberling.player

import android.content.Context
import android.content.SharedPreferences
import androidx.annotation.StringRes
import androidx.core.content.edit
import de.ble1st.silberling.R
import de.ble1st.silberling.log.SLog

/** A language choice for dvdnav's player registers; [code] "" = keep the disc's default. */
data class Language(val code: String, @StringRes val label: Int)

val LANGUAGES = listOf(
    Language("", R.string.lang_disc_default),
    Language("de", R.string.lang_de),
    Language("en", R.string.lang_en),
    Language("fr", R.string.lang_fr),
    Language("es", R.string.lang_es),
    Language("it", R.string.lang_it),
    Language("nl", R.string.lang_nl),
)

/** Where a disc was left: title (1-based, never the menu), time within it, chapter for display. */
data class ResumePoint(val title: Int, val timeMs: Long, val chapter: Int, val savedAt: Long)

/**
 * Player settings and per-disc resume points (SharedPreferences, private to the app).
 * A disc is identified by its UDF volume id plus its size in bytes — enough to tell apart
 * the discs of one household; pressings of the same film share the point, which is fine.
 */
class PlayerPrefs(context: Context) {
    private val prefs: SharedPreferences = context.getSharedPreferences("player", Context.MODE_PRIVATE)

    var audioLanguage: String
        get() = prefs.getString(KEY_AUDIO, "de") ?: "de"
        set(v) = prefs.edit { putString(KEY_AUDIO, v) }.also { SLog.i(TAG, "Bevorzugte Tonsprache → „$v“") }

    var subtitleLanguage: String
        get() = prefs.getString(KEY_SUB, "") ?: ""
        set(v) = prefs.edit { putString(KEY_SUB, v) }.also { SLog.i(TAG, "Bevorzugte Untertitelsprache → „$v“") }

    var menuLanguage: String
        get() = prefs.getString(KEY_MENU, "de") ?: "de"
        set(v) = prefs.edit { putString(KEY_MENU, v) }.also { SLog.i(TAG, "Bevorzugte Menüsprache → „$v“") }

    fun resume(discKey: String): ResumePoint? {
        val raw = prefs.getString(KEY_RESUME + discKey, null) ?: return null
        val p = raw.split(';').mapNotNull { it.toLongOrNull() }
        if (p.size != 4) {
            SLog.w(TAG, "Fortsetzen-Eintrag für „$discKey“ unlesbar: $raw")
            return null
        }
        return ResumePoint(p[0].toInt(), p[1], p[2].toInt(), p[3])
    }

    fun saveResume(discKey: String, point: ResumePoint) {
        prefs.edit { putString(KEY_RESUME + discKey, "${point.title};${point.timeMs};${point.chapter};${point.savedAt}") }
    }

    /** True when there was a point to delete. */
    fun clearResume(discKey: String): Boolean {
        if (!prefs.contains(KEY_RESUME + discKey)) return false
        prefs.edit { remove(KEY_RESUME + discKey) }
        SLog.i(TAG, "Fortsetzen-Punkt für „$discKey“ gelöscht")
        return true
    }

    private companion object {
        const val TAG = "player"
        const val KEY_AUDIO = "lang_audio"
        const val KEY_SUB = "lang_sub"
        const val KEY_MENU = "lang_menu"
        const val KEY_RESUME = "resume:"
    }
}

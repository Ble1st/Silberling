package de.ble1st.silberling.usb

import org.json.JSONArray
import org.json.JSONObject

/** IFO analysis via libdvdread (`dvdread/model.rs` `DiscInfo`). Only what the UI shows. */
data class DiscAnalysis(
    val volumeId: String,
    val provider: String,
    val specification: String,
    val regions: List<Int>,
    val titles: List<DiscTitle>,
    val menus: List<DiscMenu>,
    val mainTitle: Int?,
    val warnings: List<String>,
    val ms: Long,
) {
    companion object {
        fun from(o: JSONObject) = DiscAnalysis(
            volumeId = o.optString("volume_id"),
            provider = o.optString("provider"),
            specification = o.optString("specification"),
            regions = o.optJSONArray("regions").map { a, i -> a.getInt(i) },
            titles = o.optJSONArray("titles").map { a, i -> DiscTitle.from(a.getJSONObject(i)) },
            menus = o.optJSONArray("menus").map { a, i -> DiscMenu.from(a.getJSONObject(i)) },
            mainTitle = if (o.isNull("main_title")) null else o.optInt("main_title"),
            warnings = o.optJSONArray("warnings").map { a, i -> a.getString(i) },
            ms = o.optLong("ms"),
        )
    }
}

data class DiscTitle(
    /** TT_SRPT number = VLC title index (VLC's title 0 is the menu). */
    val number: Int,
    val titleSet: Int,
    val chapters: Int,
    val angles: Int,
    val durationMs: Long,
    val chapterMs: List<Long>,
    val video: String,
    val audio: List<String>,
    val subtitles: List<String>,
    val flags: List<String>,
) {
    companion object {
        fun from(o: JSONObject): DiscTitle {
            val v = o.optJSONObject("video") ?: JSONObject()
            return DiscTitle(
                number = o.optInt("number"),
                titleSet = o.optInt("title_set"),
                chapters = o.optInt("chapters"),
                angles = o.optInt("angles"),
                durationMs = o.optLong("duration_ms"),
                chapterMs = o.optJSONArray("chapter_ms").map { a, i -> a.getLong(i) },
                video = listOf(v.optString("standard"), v.optString("aspect"), v.optString("resolution")).filter { it.isNotEmpty() }.joinToString(" "),
                audio = o.optJSONArray("audio").map { a, i ->
                    val s = a.getJSONObject(i)
                    "${lang(s.optString("lang"))} ${s.optString("format")} ${s.optInt("channels")}ch" + ext(s.optString("extension"))
                },
                subtitles = o.optJSONArray("subtitles").map { a, i ->
                    val s = a.getJSONObject(i)
                    lang(s.optString("lang")) + ext(s.optString("extension"))
                },
                flags = o.optJSONArray("flags").map { a, i -> a.getString(i) },
            )
        }

        private fun lang(l: String) = l.ifEmpty { "??" }

        private fun ext(e: String) = if (e.isEmpty() || e == "normal") "" else " ($e)"
    }
}

data class DiscMenu(val domain: String, val lang: String, val pgcs: List<DiscMenuPgc>) {
    companion object {
        fun from(o: JSONObject) = DiscMenu(
            domain = o.optString("domain"),
            lang = o.optString("lang"),
            pgcs = o.optJSONArray("pgcs").map { a, i ->
                val p = a.getJSONObject(i)
                DiscMenuPgc(
                    number = p.optInt("number"),
                    kind = p.optString("kind"),
                    durationMs = p.optLong("duration_ms"),
                    still = p.optString("still"),
                    buttons = if (p.isNull("buttons") || !p.has("buttons")) null else p.optInt("buttons"),
                )
            },
        )
    }
}

data class DiscMenuPgc(val number: Int, val kind: String, val durationMs: Long, val still: String, val buttons: Int?)

/** h:mm:ss / m:ss. */
fun formatDuration(ms: Long): String {
    val s = ms / 1000
    return if (s >= 3600) "%d:%02d:%02d".format(s / 3600, s / 60 % 60, s % 60) else "%d:%02d".format(s / 60, s % 60)
}

private fun <T> JSONArray?.map(f: (JSONArray, Int) -> T): List<T> = if (this == null) emptyList() else (0 until length()).map { f(this, it) }

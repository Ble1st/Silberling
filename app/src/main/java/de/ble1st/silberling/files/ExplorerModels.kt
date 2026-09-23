package de.ble1st.silberling.files

import org.json.JSONArray
import org.json.JSONObject

/** File system of the browsed disc/image (`discfs::FsInfo`). */
data class FsInfo(val filesystem: String, val volumeId: String, val also: List<String>, val sectors: Long) {
    companion object {
        fun from(o: JSONObject) = FsInfo(
            filesystem = o.optString("filesystem"),
            volumeId = o.optString("volume_id"),
            also = o.optJSONArray("also").strings(),
            sectors = o.optLong("sectors"),
        )
    }
}

data class FsEntry(val name: String, val isDir: Boolean, val hidden: Boolean, val size: Long, val modified: String, val lba: Long?) {
    companion object {
        fun from(o: JSONObject) = FsEntry(
            name = o.optString("name"),
            isDir = o.optBoolean("is_dir"),
            hidden = o.optBoolean("hidden"),
            size = o.optLong("size"),
            modified = o.optString("modified"),
            lba = if (o.isNull("lba")) null else o.optLong("lba"),
        )
    }
}

data class FsListing(val info: FsInfo, val entries: List<FsEntry>) {
    companion object {
        fun from(o: JSONObject): FsListing {
            val arr = o.getJSONArray("entries")
            return FsListing(FsInfo.from(o.getJSONObject("info")), List(arr.length()) { FsEntry.from(arr.getJSONObject(it)) })
        }
    }
}

data class ExportProgress(val name: String, val done: Long, val total: Long, val unreadable: Long) {
    val fraction: Float get() = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else 0f

    companion object {
        fun from(o: JSONObject) = ExportProgress(o.optString("name"), o.optLong("done"), o.optLong("total"), o.optLong("unreadable"))
    }
}

data class ExportReport(
    val name: String,
    val path: String,
    val bytes: Long,
    val size: Long,
    val unreadable: Long,
    val ms: Long,
    val meanKbps: Int,
    val stopped: String?,
    val css: Boolean,
    val complete: Boolean,
    val text: String,
) {
    companion object {
        fun from(o: JSONObject) = ExportReport(
            name = o.optString("name"),
            path = o.optString("path"),
            bytes = o.optLong("bytes"),
            size = o.optLong("size"),
            unreadable = o.optJSONObject("unreadable")?.optLong("total") ?: 0,
            ms = o.optLong("ms"),
            meanKbps = o.optInt("mean_kbps"),
            stopped = if (o.isNull("stopped")) null else o.optString("stopped"),
            css = o.optBoolean("css"),
            complete = o.optBoolean("complete"),
            text = o.optString("text"),
        )
    }
}

private fun JSONArray?.strings(): List<String> = if (this == null) emptyList() else List(length()) { getString(it) }

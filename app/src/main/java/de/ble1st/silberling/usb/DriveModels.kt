package de.ble1st.silberling.usb

import org.json.JSONArray
import org.json.JSONObject

/** Result of a native drive call, decoded from the JSON envelope built in `jni_drive.rs`. */
sealed interface NativeResult<out T> {
    data class Ok<T>(val value: T) : NativeResult<T>
    data class Err(val message: String, val disconnected: Boolean) : NativeResult<Nothing>
}

fun <T> parseEnvelope(json: String?, value: (Any) -> T): NativeResult<T> {
    if (json == null) return NativeResult.Err("Keine Antwort aus der nativen Schicht", false)
    return try {
        val obj = JSONObject(json)
        if (obj.optBoolean("ok")) {
            NativeResult.Ok(value(obj.get("value")))
        } else {
            NativeResult.Err(obj.optString("error", "unbekannter Fehler"), obj.optBoolean("disconnected"))
        }
    } catch (e: Exception) {
        NativeResult.Err("Antwort nicht lesbar: ${e.message} – ${json.take(200)}", false)
    }
}

enum class Tray { OPEN, CLOSED, UNKNOWN }

enum class Medium { PRESENT, ABSENT, UNKNOWN }

data class DriveStatus(
    val tray: Tray,
    val medium: Medium,
    val ready: Boolean,
    val readiness: String,
    val profileName: String?,
    val event: String?,
    val sense: String?,
) {
    companion object {
        fun from(o: JSONObject) = DriveStatus(
            tray = when (o.optString("tray")) {
                "open" -> Tray.OPEN
                "closed" -> Tray.CLOSED
                else -> Tray.UNKNOWN
            },
            medium = when (o.optString("medium")) {
                "present" -> Medium.PRESENT
                "absent" -> Medium.ABSENT
                else -> Medium.UNKNOWN
            },
            ready = o.optBoolean("ready"),
            readiness = o.optString("readiness"),
            profileName = o.optStringOrNull("profile_name"),
            event = o.optStringOrNull("event"),
            sense = o.optStringOrNull("sense"),
        )
    }
}

data class DriveInfo(
    val vendor: String,
    val product: String,
    val revision: String,
    /** SCSI peripheral device type; 5 = CD/DVD (MMC). */
    val peripheralType: Int,
    val mechanism: String,
    val canEject: Boolean?,
    val canLoad: Boolean?,
    val rows: List<Pair<String, String>>,
) {
    val title: String get() = "$vendor $product".trim()

    companion object {
        fun from(o: JSONObject): DriveInfo {
            val inquiry = o.getJSONObject("inquiry")
            val rows = o.optJSONArray("rows") ?: JSONArray()
            return DriveInfo(
                vendor = inquiry.optString("vendor"),
                product = inquiry.optString("product"),
                revision = inquiry.optString("revision"),
                peripheralType = inquiry.optInt("peripheral_type", -1),
                mechanism = o.optString("mechanism"),
                canEject = o.optBooleanOrNull("can_eject"),
                canLoad = o.optBooleanOrNull("can_load"),
                rows = (0 until rows.length()).map { i -> rows.getJSONArray(i).let { it.getString(0) to it.getString(1) } },
            )
        }
    }
}

data class ActionReport(
    val ok: Boolean,
    val message: String,
    val steps: List<String>,
    val durationMs: Long,
    val status: DriveStatus?,
    val disconnected: Boolean,
) {
    companion object {
        fun from(o: JSONObject): ActionReport {
            val steps = o.optJSONArray("steps") ?: JSONArray()
            return ActionReport(
                ok = o.optBoolean("ok"),
                message = o.optString("message"),
                steps = (0 until steps.length()).map { steps.getString(it) },
                durationMs = o.optLong("duration_ms"),
                status = o.optJSONObject("status")?.let(DriveStatus::from),
                disconnected = o.optBoolean("disconnected"),
            )
        }
    }
}

private fun JSONObject.optStringOrNull(key: String): String? = if (isNull(key) || !has(key)) null else getString(key)

private fun JSONObject.optBooleanOrNull(key: String): Boolean? = if (isNull(key) || !has(key)) null else getBoolean(key)

data class VideoTsFile(
    val name: String,
    val size: Long,
    val lba: Long?,
    val sectors: Long,
    val kind: String,
    val contiguous: Boolean,
    val note: String?,
)

data class DiscListing(
    val volumeId: String,
    val logicalVolumeId: String,
    val application: String,
    val recorded: String,
    val totalSectors: Long,
    val root: List<String>,
    val hasVideoTs: Boolean,
    val files: List<VideoTsFile>,
    val titleSets: Int?,
    val regions: List<Int>?,
    val provider: String?,
    val warnings: List<String>,
    val durationMs: Long,
) {
    val title: String get() = logicalVolumeId.ifBlank { volumeId }.ifBlank { "(ohne Namen)" }

    companion object {
        fun from(o: JSONObject): DiscListing {
            val files = o.optJSONArray("files") ?: JSONArray()
            return DiscListing(
                volumeId = o.optString("volume_id"),
                logicalVolumeId = o.optString("logical_volume_id"),
                application = o.optString("application"),
                recorded = o.optString("recorded"),
                totalSectors = o.optLong("total_sectors"),
                root = o.optJSONArray("root").strings(),
                hasVideoTs = o.optBoolean("has_video_ts"),
                files = (0 until files.length()).map { i ->
                    val f = files.getJSONObject(i)
                    VideoTsFile(
                        name = f.optString("name"),
                        size = f.optLong("size"),
                        lba = if (f.isNull("lba")) null else f.optLong("lba"),
                        sectors = f.optLong("sectors"),
                        kind = f.optString("kind"),
                        contiguous = f.optBoolean("contiguous", true),
                        note = f.optStringOrNull("note"),
                    )
                },
                titleSets = if (o.isNull("title_sets") || !o.has("title_sets")) null else o.optInt("title_sets"),
                regions = o.optJSONArray("regions")?.let { a -> (0 until a.length()).map { a.getInt(it) } },
                provider = o.optStringOrNull("provider"),
                warnings = o.optJSONArray("warnings").strings(),
                durationMs = o.optLong("duration_ms"),
            )
        }
    }
}

data class ReadRegion(
    val name: String,
    val start: Long,
    val requested: Long,
    val readOk: Long,
    val scrambledRefused: Long,
    val scrambledBits: Long,
    val errors: Long,
    val firstScrambled: Long?,
    val seconds: Double,
    val mibPerS: Double,
    val stopped: String?,
    val descrambled: Long,
    val noKey: Long,
    val startCodesBefore: Long,
    val startCodesAfter: Long,
) {
    companion object {
        fun listFrom(o: JSONObject): List<ReadRegion> {
            val a = o.optJSONArray("regions") ?: JSONArray()
            return (0 until a.length()).map { i ->
                val r = a.getJSONObject(i)
                ReadRegion(
                    name = r.optString("name"),
                    start = r.optLong("start"),
                    requested = r.optLong("requested"),
                    readOk = r.optLong("read_ok"),
                    scrambledRefused = r.optLong("scrambled_refused"),
                    scrambledBits = r.optLong("scrambled_bits"),
                    errors = r.optLong("errors"),
                    firstScrambled = if (r.isNull("first_scrambled")) null else r.optLong("first_scrambled"),
                    seconds = r.optDouble("seconds"),
                    mibPerS = r.optDouble("mib_per_s"),
                    stopped = r.optStringOrNull("stopped"),
                    descrambled = r.optLong("descrambled"),
                    noKey = r.optLong("no_key"),
                    startCodesBefore = r.optLong("start_codes_before"),
                    startCodesAfter = r.optLong("start_codes_after"),
                )
            }
        }
    }
}

/** CSS keys as found by the read test (`crate::css::CssKeys`). */
data class CssSummary(
    val protection: String,
    val discRegions: List<Int>,
    val driveRegions: List<Int>?,
    val driveRegionState: String?,
    val discKey: String?,
    val playerKey: Int?,
    val titles: List<CssTitle>,
    val ms: Long,
) {
    val keyedTitles get() = titles.count { it.key != null }

    companion object {
        fun from(o: JSONObject): CssSummary {
            val t = o.optJSONArray("titles") ?: JSONArray()
            return CssSummary(
                protection = o.optString("protection"),
                discRegions = o.optJSONArray("disc_regions").ints(),
                driveRegions = if (o.isNull("drive_regions")) null else o.optJSONArray("drive_regions").ints(),
                driveRegionState = o.optStringOrNull("drive_region_state"),
                discKey = o.optStringOrNull("disc_key"),
                playerKey = if (o.isNull("player_key")) null else o.optInt("player_key"),
                titles = (0 until t.length()).map { i ->
                    val k = t.getJSONObject(i)
                    CssTitle(k.optString("file"), k.optLong("start"), k.optStringOrNull("key"), k.optString("flags"), k.optStringOrNull("error"))
                },
                ms = o.optLong("ms"),
            )
        }
    }
}

data class CssTitle(val file: String, val start: Long, val key: String?, val flags: String, val error: String?)

data class ReadTestResult(val regions: List<ReadRegion>, val css: CssSummary?, val cssError: String?) {
    companion object {
        fun from(o: JSONObject) = ReadTestResult(
            regions = ReadRegion.listFrom(o),
            css = o.optJSONObject("css")?.let(CssSummary::from),
            cssError = o.optStringOrNull("css_error"),
        )
    }
}

/** Answer of `nativeStreamOpen*`. */
data class StreamInfo(val handle: Long, val size: Long, val title: String, val cssTitles: Int?) {
    companion object {
        fun from(o: JSONObject) = StreamInfo(
            handle = o.getLong("handle"),
            size = o.getLong("size"),
            title = o.optString("title"),
            cssTitles = o.optJSONObject("css")?.optInt("titles"),
        )
    }
}

private fun JSONArray?.ints(): List<Int> = if (this == null) emptyList() else (0 until length()).map { getInt(it) }

private fun JSONArray?.strings(): List<String> = if (this == null) emptyList() else (0 until length()).map { getString(it) }

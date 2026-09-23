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

private fun JSONObject.optLongOrNull(key: String): Long? = if (isNull(key) || !has(key)) null else getLong(key)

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

/**
 * Answer of `nativeDriveInspectMedium` (Phase 7.2): what the blank in the tray is and whether we
 * would burn on it. Purely the result of read-only commands.
 */
data class BlankInfo(
    val profileName: String,
    val writable: Boolean,
    val discStatus: String?,
    val erasable: Boolean,
    val capacityBlocks: Long?,
    val nextWritable: Long?,
    /** Sectors still free for a burn; null when the drive did not say (then the capacity counts). */
    val freeBlocks: Long?,
    val speeds: List<WriteSpeed>,
    /** 1x in kB/s for this medium: 176.4 on a CD (raw frames, as drives count), 1385 on a DVD. */
    val oneXKbps: Double,
    val underrunProof: Boolean,
    val canSimulate: Boolean,
    val burnable: Boolean,
    val verdict: String,
    val hints: List<String>,
    val ms: Long,
) {
    val capacityMib: Long? get() = capacityBlocks?.let { it * 2048 / (1024 * 1024) }
    val freeOrCapacityBlocks: Long? get() = freeBlocks ?: capacityBlocks

    companion object {
        fun from(o: JSONObject) = BlankInfo(
            profileName = o.optString("profile_name"),
            writable = !o.isNull("writable"),
            discStatus = o.optStringOrNull("disc_status"),
            erasable = o.optBoolean("erasable"),
            capacityBlocks = o.optLongOrNull("capacity_blocks"),
            nextWritable = o.optLongOrNull("next_writable"),
            freeBlocks = o.optLongOrNull("free_blocks"),
            speeds = o.optJSONArray("speeds").let { a ->
                if (a == null) emptyList() else (0 until a.length()).map { WriteSpeed.from(a.getJSONObject(it)) }
            },
            oneXKbps = o.optDouble("one_x_kbps", 1385.0),
            underrunProof = o.optBoolean("underrun_proof"),
            canSimulate = o.optBoolean("can_simulate"),
            burnable = o.optBoolean("burnable"),
            verdict = o.optString("verdict"),
            hints = o.optJSONArray("hints").strings(),
            ms = o.optLong("ms"),
        )
    }
}

/**
 * One write speed the drive offers. The multiplier needs the medium's own 1x rate – 176.4 kB/s on a
 * CD, 1385 on a DVD – so it is passed in rather than baked in.
 */
data class WriteSpeed(val kbps: Long) {
    fun factor(oneXKbps: Double): Double = kbps / oneXKbps

    /** "4,0x" – the way every burner shows it. */
    fun label(oneXKbps: Double): String = "%.1fx".format(factor(oneXKbps))

    companion object {
        fun from(o: JSONObject) = WriteSpeed(o.optLong("write_kbps"))
    }
}

/** Live state of a running burn, from `nativeBurnProgress`. */
data class BurnProgress(
    val phase: String,
    val phaseText: String,
    val doneSectors: Long,
    val totalSectors: Long,
    val rateKbps: Long,
    val bufferPercent: Int?,
    val queueChunks: Int,
    /** Progress of a closing/formatting step as the drive reports it. */
    val phasePercent: Double?,
) {
    /** Writing and verifying both count sectors; the other phases only have the drive's percent. */
    val countsSectors: Boolean get() = phase == "Write" || phase == "Verify"
    val fraction: Float get() = if (totalSectors > 0) (doneSectors.toFloat() / totalSectors).coerceIn(0f, 1f) else 0f
    val doneMib: Long get() = doneSectors * 2048 / (1024 * 1024)
    val totalMib: Long get() = totalSectors * 2048 / (1024 * 1024)

    companion object {
        fun from(o: JSONObject) = BurnProgress(
            phase = o.optString("phase"),
            phaseText = o.optString("phase_text"),
            doneSectors = o.optLong("done_sectors"),
            totalSectors = o.optLong("total_sectors"),
            rateKbps = o.optLong("rate_kbps"),
            bufferPercent = if (o.isNull("buffer_percent")) null else o.optInt("buffer_percent"),
            queueChunks = o.optInt("queue_chunks"),
            phasePercent = if (o.isNull("phase_percent")) null else o.optDouble("phase_percent"),
        )
    }
}

/** The "Brennbilanz" – written at the end of every burn, successful or not. */
data class BurnReport(
    val failed: Boolean,
    val profile: String,
    val simulate: Boolean,
    val image: String,
    val writtenSectors: Long,
    val writeSectors: Long,
    val writeKbps: Long?,
    val durationMs: Long,
    val writeMs: Long,
    val meanKbps: Long,
    /** Mean after the drive's spin-up/calibration; null for images shorter than that. */
    val steadyKbps: Long?,
    val rampUpMs: Long?,
    val minKbps: Long?,
    val bufferMinPercent: Int?,
    val errorCode: String?,
    val error: String?,
    val steps: List<Pair<String, Long>>,
    /** Read-back comparison after a real burn (7.6), null when none ran. */
    val verify: VerifyResult?,
) {
    companion object {
        fun from(o: JSONObject): BurnReport {
            val r = o.getJSONObject("report")
            val layout = r.optJSONObject("layout")
            val steps = r.optJSONArray("steps")
            return BurnReport(
                failed = o.optBoolean("failed"),
                profile = r.optString("profile"),
                simulate = r.optBoolean("simulate"),
                image = r.optString("image"),
                writtenSectors = r.optLong("written_sectors"),
                writeSectors = layout?.optLong("write_sectors") ?: 0,
                writeKbps = r.optLongOrNull("write_kbps"),
                durationMs = r.optLong("duration_ms"),
                writeMs = r.optLong("write_ms"),
                meanKbps = r.optLong("mean_kbps"),
                steadyKbps = r.optLongOrNull("steady_kbps"),
                rampUpMs = r.optLongOrNull("ramp_up_ms"),
                minKbps = r.optLongOrNull("min_kbps"),
                bufferMinPercent = if (r.isNull("buffer_min_percent")) null else r.optInt("buffer_min_percent"),
                errorCode = r.optStringOrNull("error_code"),
                error = r.optStringOrNull("error"),
                steps = if (steps == null) emptyList() else (0 until steps.length()).map {
                    val s = steps.getJSONObject(it)
                    s.optString("what") to s.optLong("ms")
                },
                verify = r.optJSONObject("verify")?.let(VerifyResult::from),
            )
        }
    }
}

/**
 * KONZEPT-BRENNEN §4.5: while burning, the drive has to hang on the hub's power supply. The
 * proof is positive: the phone is being charged (the hub feeds back) even though the drive
 * works. A phone discharging under load means the drive most likely runs off the battery.
 */
data class PowerCheck(val external: Boolean, val line: String)

/** Rust's `burn::verify::VerifyReport`. */
data class VerifyResult(
    val passed: Boolean,
    val text: String,
    val sectors: Long,
    val compared: Long,
    val mismatched: Long,
    val unreadable: Long,
    val ms: Long,
    val meanKbps: Long,
) {
    companion object {
        fun from(o: JSONObject) = VerifyResult(
            passed = o.optBoolean("passed"),
            text = o.optString("text"),
            sectors = o.optLong("sectors"),
            compared = o.optLong("compared"),
            mismatched = o.optLong("mismatched"),
            unreadable = o.optLong("unreadable"),
            ms = o.optLong("ms"),
            meanKbps = o.optLong("mean_kbps"),
        )
    }
}

/** A burn (test pattern or ISO file, simulated or real): what was asked for, how far it got, how it ended. */
data class BurnRun(
    /** For the card and the notification, e.g. "Probebrand (Simulation), 50 MiB". */
    val title: String,
    val simulate: Boolean,
    val sizeMib: Int,
    val writeKbps: Long?,
    val progress: BurnProgress? = null,
    val power: PowerCheck? = null,
    val report: BurnReport? = null,
    val error: String? = null,
    val cancelRequested: Boolean = false,
)

/** What Rust found in an image file before burning (`image::file::ImageProbe`). */
data class ImageProbe(
    val label: String,
    val bytes: Long,
    val sectors: Long,
    val iso9660: Boolean,
    val udf: Boolean,
    val volumeId: String?,
    val filesystem: String,
) {
    /** Only a recognised image may be burned for real; anything may be simulated. */
    val recognised: Boolean get() = iso9660 || udf
    val mib: Double get() = bytes / 1048576.0

    companion object {
        fun from(o: JSONObject) = ImageProbe(
            label = o.optString("label"),
            bytes = o.optLong("bytes"),
            sectors = o.optLong("sectors"),
            iso9660 = o.optBoolean("iso9660"),
            udf = o.optBoolean("udf"),
            volumeId = o.optStringOrNull("volume_id"),
            filesystem = o.optString("filesystem"),
        )
    }
}

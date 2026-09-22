package de.ble1st.silberling.log

import android.app.ActivityManager
import android.content.ComponentCallbacks2
import android.content.Context
import android.os.Debug
import java.io.File

/**
 * Phase 6.6 — where the memory goes. Java heap is only a small part of it here: the block cache
 * in Rust, libVLC's decoders and the surfaces all live in native memory, which `Runtime` does
 * not see. RSS from `/proc/self/statm` is the number that decides whether Android kills us, so
 * it is the one that leads the line.
 */
object MemoryReport {
    private const val PAGE_SIZE = 4096L

    /** One line for the log, e.g. at phase changes and every 30 s while playing. */
    fun line(context: Context, why: String): String {
        val rt = Runtime.getRuntime()
        val javaUsed = (rt.totalMemory() - rt.freeMemory()) / 1_048_576
        val javaMax = rt.maxMemory() / 1_048_576
        val nativeUsed = Debug.getNativeHeapAllocatedSize() / 1_048_576
        val nativeTotal = Debug.getNativeHeapSize() / 1_048_576
        val rssMib = rss() / 1_048_576
        val am = context.getSystemService(ActivityManager::class.java)
        val info = ActivityManager.MemoryInfo().also { runCatching { am?.getMemoryInfo(it) } }
        val limit = am?.memoryClass ?: -1
        return "Speicher ($why): RSS $rssMib MiB, Java-Heap $javaUsed/$javaMax MiB (Grenze $limit MiB), " +
            "Native-Heap $nativeUsed/$nativeTotal MiB, System frei ${info.availMem / 1_048_576} MiB" +
            (if (info.lowMemory) " — SYSTEM KNAPP" else "")
    }

    fun log(context: Context, why: String) = SLog.i(TAG, line(context, why))

    /** Resident set size in bytes, or 0 if `/proc/self/statm` cannot be read. */
    fun rss(): Long = runCatching {
        val fields = File("/proc/self/statm").readText().trim().split(' ')
        fields[1].toLong() * PAGE_SIZE
    }.getOrDefault(0L)

    /**
     * True when the system itself says memory is short. Since API 34 the fine-grained
     * `onTrimMemory` levels are deprecated and a modern Android mostly only ever sends
     * `TRIM_MEMORY_UI_HIDDEN` — which says nothing about pressure. So we ask instead of waiting
     * to be told; this is checked from the playback stats tick.
     */
    fun underPressure(context: Context): Boolean {
        val am = context.getSystemService(ActivityManager::class.java) ?: return false
        val info = ActivityManager.MemoryInfo()
        runCatching { am.getMemoryInfo(info) }.onFailure { return false }
        return info.lowMemory || info.availMem < info.threshold * 2
    }

    /** Human-readable name of an [ComponentCallbacks2] trim level. */
    @Suppress("DEPRECATION") // Deprecated since API 34, but minSdk is 26 and old devices still send them.
    fun trimLevelName(level: Int): String = when (level) {
        ComponentCallbacks2.TRIM_MEMORY_COMPLETE -> "COMPLETE (wir sind als Nächstes dran)"
        ComponentCallbacks2.TRIM_MEMORY_MODERATE -> "MODERATE"
        ComponentCallbacks2.TRIM_MEMORY_BACKGROUND -> "BACKGROUND"
        ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN -> "UI_HIDDEN (Oberfläche unsichtbar)"
        ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL -> "RUNNING_CRITICAL"
        ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW -> "RUNNING_LOW"
        ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE -> "RUNNING_MODERATE"
        else -> "unbekannt"
    }

    /**
     * How much the playback block cache may still use at a trim level, in MiB. UI_HIDDEN means
     * only that the app moved to the background — with a foreground service that is the normal
     * case for us, so the cache stays. The real pressure levels cut it down hard; the stream
     * enforces its own floor so playback never starves.
     */
    @Suppress("DEPRECATION") // See trimLevelName.
    fun cacheBudgetMib(level: Int): Int? = when (level) {
        ComponentCallbacks2.TRIM_MEMORY_COMPLETE, ComponentCallbacks2.TRIM_MEMORY_RUNNING_CRITICAL -> 2
        ComponentCallbacks2.TRIM_MEMORY_MODERATE, ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW -> 4
        ComponentCallbacks2.TRIM_MEMORY_BACKGROUND, ComponentCallbacks2.TRIM_MEMORY_RUNNING_MODERATE -> 8
        else -> null
    }

    private const val TAG = "mem"
}

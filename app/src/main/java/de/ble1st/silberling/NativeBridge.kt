package de.ble1st.silberling

/** JNI surface of `rust/silberling-core` (see `jni_api.rs`). */
object NativeBridge {
    val loadError: Throwable? = try {
        System.loadLibrary("silberling_core")
        null
    } catch (t: Throwable) {
        t
    }

    val isLoaded: Boolean get() = loadError == null

    /** Opens the session log file and installs panic/signal/stdio capture. Returns the file path. */
    @JvmStatic external fun nativeInit(logDir: String, sessionId: String, minLevel: Int): String?

    @JvmStatic external fun nativeLog(level: Int, module: String, thread: String, tid: Int, message: String)

    @JvmStatic external fun nativeSetLevel(level: Int)

    @JvmStatic external fun nativeGetLevel(): Int

    @JvmStatic external fun nativeFlush()

    @JvmStatic external fun nativeCurrentLogFile(): String?

    @JvmStatic external fun nativeVersion(): String

    // --- Drive (see jni_drive.rs). All return a JSON envelope {"ok":…,"value"|"error":…}. ---

    /** Takes the usbfs fd of an open connection with the Bulk-Only interface already claimed. */
    @JvmStatic external fun nativeDriveOpen(
        fd: Int,
        interfaceNumber: Int,
        endpointIn: Int,
        endpointOut: Int,
        maxPacketIn: Int,
        maxPacketOut: Int,
        label: String,
    ): String?

    /** Blocks until a running command on this drive has finished. */
    @JvmStatic external fun nativeDriveClose(handle: Long)

    @JvmStatic external fun nativeDriveIdentify(handle: Long): String?

    @JvmStatic external fun nativeDriveStatus(handle: Long): String?

    @JvmStatic external fun nativeDriveEject(handle: Long): String?

    @JvmStatic external fun nativeDriveLoad(handle: Long): String?

    @JvmStatic external fun nativeDriveDiagnose(handle: Long): String?

    /** Judges the blank in the tray (BlankInfo JSON). Read-only: sends no write command. */
    @JvmStatic external fun nativeDriveInspectMedium(handle: Long): String?

    /**
     * Step 7.4: simulated burn of a test pattern (laser off). Blocks for the whole burn – call it
     * on the drive dispatcher. `request`: `{"sectors":…,"write_kbps":…|null,"simulate":true}`.
     */
    @JvmStatic external fun nativeBurnTest(handle: Long, request: String): String?

    /** Looks at an image file (size, ISO 9660/UDF). Takes ownership of [fd] and closes it. JSON envelope. */
    @JvmStatic external fun nativeImageProbe(fd: Int, label: String): String?

    /**
     * Burns an image file, simulated or for real; blocks for the whole burn. Takes ownership of
     * [fd]. [request] is `{"write_kbps":…,"simulate":…}`; the answer is like [nativeBurnTest].
     */
    @JvmStatic external fun nativeBurnImage(handle: Long, fd: Int, label: String, request: String): String?

    /**
     * Phase 8: the UDF layout a folder would get (LayoutSummary JSON), no drive needed.
     * [entries] is a JSON list of `{path, is_dir, size, mtime_ms}`.
     */
    @JvmStatic external fun nativeFolderPlan(entries: String, volumeId: String): String?

    /**
     * Phase 8: burns a folder as UDF 1.02; blocks for the whole burn. Rust opens the files through
     * `FolderSource.openFd(index)`. [request] and the answer as for [nativeBurnImage].
     */
    @JvmStatic external fun nativeBurnFolder(handle: Long, entries: String, volumeId: String, request: String): String?

    /** Latest progress of the running burn (JSON) or null. Safe from any thread, no drive lock. */
    @JvmStatic external fun nativeBurnProgress(): String?

    /** Asks the running burn to stop (honoured until the last WRITE). */
    @JvmStatic external fun nativeBurnCancel()

    @JvmStatic external fun nativeDriveUsbReset(handle: Long): String?

    /** UDF + VIDEO_TS listing of the inserted disc (DiscListing JSON). */
    @JvmStatic external fun nativeDriveListing(handle: Long): String?

    /** Throughput / encryption read test ({regions, stats}). */
    @JvmStatic external fun nativeDriveReadTest(handle: Long): String?

    /** Full IFO analysis via libdvdread (DiscInfo JSON); also dumps every IFO into the log. */
    @JvmStatic external fun nativeDriveAnalyze(handle: Long): String?

    /** SET STREAMING / SET CD SPEED; kbps <= 0 = back to maximum (SpeedReport JSON). */
    @JvmStatic external fun nativeDriveSetSpeed(handle: Long, kbps: Int): String?

    /** Directory for the per-disc CSS title-key cache. */
    @JvmStatic external fun nativeSetKeyCacheDir(dir: String)

    // --- ISO image source (see jni_iso.rs). The fd is detached and owned by Rust afterwards. ---

    @JvmStatic external fun nativeIsoOpen(fd: Int, label: String): String?

    @JvmStatic external fun nativeIsoClose(handle: Long)

    @JvmStatic external fun nativeIsoListing(handle: Long): String?

    @JvmStatic external fun nativeIsoReadTest(handle: Long): String?

    @JvmStatic external fun nativeIsoAnalyze(handle: Long): String?

    // --- Playback stream (see jni_stream.rs): the disc as a seekable byte stream for libVLC. ---

    /** Prepares the inserted disc (listing, CSS keys) → {handle, size, title, css}. Slow (seconds). */
    @JvmStatic external fun nativeStreamOpenDrive(driveHandle: Long): String?

    @JvmStatic external fun nativeStreamOpenIso(isoHandle: Long): String?

    /** Fills [buf] from byte [offset]; returns bytes read (0 = end) or -errno. Hot path, no JSON. */
    @JvmStatic external fun nativeStreamRead(handle: Long, offset: Long, size: Int, buf: ByteArray): Int

    @JvmStatic external fun nativeStreamStats(handle: Long): String?

    /** Shrinks every open stream's block cache to [keepMib] (Phase 6.6, called from onTrimMemory). */
    @JvmStatic external fun nativeStreamTrim(keepMib: Int, why: String)

    @JvmStatic external fun nativeStreamClose(handle: Long)

    // --- File explorer (see jni_fs.rs): data discs/images, raw reads only (no CSS). ---

    /** Opens (afresh) the file system of a drive or ISO handle → FsInfo JSON. */
    @JvmStatic external fun nativeFsOpen(handle: Long): String?

    /** Lists [path] ("" = root) → {info, path, entries}. Reopens if the source/medium changed. */
    @JvmStatic external fun nativeFsList(handle: Long, path: String): String?

    /** Copies the file at [path] into [fd] (owned by Rust from here on) → ExportReport. Blocks. */
    @JvmStatic external fun nativeFsExport(handle: Long, path: String, fd: Int): String?

    /** Progress of the running export (JSON envelope) or null. No lock, any thread. */
    @JvmStatic external fun nativeFsProgress(): String?

    @JvmStatic external fun nativeFsCancel()

    /** Forgets the cached file system (medium changed / source closed). */
    @JvmStatic external fun nativeFsClose()

    @JvmStatic external fun nativeTestPanic()

    @JvmStatic external fun nativeTestSegfault()
}

/*
 * JNI bridge between dvdnav_open_stream()'s dvd_reader_stream_cb and a Kotlin-side
 * sector source (our USB SCSI/MMC reader). libdvdread's pf_seek/pf_read operate in
 * byte offsets that are always block-aligned (DVD_VIDEO_LB_LEN = 2048), so we just
 * track the current LBA and translate each read into a call to Kotlin's
 * readSectors(lba, count): ByteArray?.
 */
#include <jni.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <android/log.h>
#include <dvdnav/dvdnav.h>
#include <dvdnav/dvdnav_events.h>
#include <dvdread/dvd_reader.h>
#include <dvdread/ifo_types.h>
#include <dvdcss/dvdcss.h>

#define LOG_TAG "DvdNativeBridge"
#define LOGI(...) __android_log_print(ANDROID_LOG_INFO, LOG_TAG, __VA_ARGS__)
#define LOGE(...) __android_log_print(ANDROID_LOG_ERROR, LOG_TAG, __VA_ARGS__)

typedef struct {
    JavaVM *jvm;
    jobject sector_source; // global ref to the Kotlin NativeSectorSource
    jmethodID read_sectors_method; // readSectors(II)[B
    jobject title_key_source; // global ref to the Kotlin NativeTitleKeySource
    jmethodID get_title_key_method; // getTitleKey(I)[B
    int64_t current_lba;
    dvdnav_t *dvdnav;
    // Set from the dvdnav_still_event_t payload whenever nativeGetNextBlock returns
    // DVDNAV_STILL_FRAME; seconds to display, or 0xff for an infinite (menu) still. See
    // nativeGetLastStillLength.
    int32_t last_still_length;
} dvd_bridge_t;

/*
 * Title-key hook installed into our patched libdvdcss via dvdcss_set_stream_titlekey_cb().
 * In stream mode libdvdcss would otherwise brute-force-crack each title key (slow, sometimes
 * fails); instead we call back into Kotlin, which fetches the key straight from the
 * CSS-authenticated drive over SCSI. Returns 0 with the 5-byte key written to p_title_key, or
 * -1 to let libdvdcss fall back to cracking.
 */
static int bridge_title_key(void *priv, int lba, uint8_t *p_title_key) {
    dvd_bridge_t *bridge = (dvd_bridge_t *) priv;
    if (bridge == NULL || bridge->title_key_source == NULL) {
        return -1;
    }

    JNIEnv *env;
    if ((*bridge->jvm)->GetEnv(bridge->jvm, (void **) &env, JNI_VERSION_1_6) != JNI_OK) {
        LOGE("bridge_title_key: calling thread not attached to the JVM");
        return -1;
    }

    jbyteArray result = (jbyteArray) (*env)->CallObjectMethod(
        env, bridge->title_key_source, bridge->get_title_key_method, (jint) lba);

    if ((*env)->ExceptionCheck(env)) {
        (*env)->ExceptionDescribe(env);
        (*env)->ExceptionClear(env);
        return -1;
    }
    if (result == NULL) {
        return -1; // Kotlin couldn't get the key -> fall back to cracking
    }

    jsize len = (*env)->GetArrayLength(env, result);
    if (len < 5) {
        (*env)->DeleteLocalRef(env, result);
        return -1;
    }
    (*env)->GetByteArrayRegion(env, result, 0, 5, (jbyte *) p_title_key);
    (*env)->DeleteLocalRef(env, result);
    return 0;
}

static int bridge_seek(void *p_stream, uint64_t pos) {
    dvd_bridge_t *bridge = (dvd_bridge_t *) p_stream;
    bridge->current_lba = (int64_t) (pos / DVD_VIDEO_LB_LEN);
    return 0;
}

static int bridge_read(void *p_stream, void *buffer, int len) {
    dvd_bridge_t *bridge = (dvd_bridge_t *) p_stream;

    JNIEnv *env;
    if ((*bridge->jvm)->GetEnv(bridge->jvm, (void **) &env, JNI_VERSION_1_6) != JNI_OK) {
        LOGE("bridge_read: calling thread not attached to the JVM");
        return -1;
    }

    int block_count = len / DVD_VIDEO_LB_LEN;
    if (block_count <= 0) {
        return 0;
    }

    jbyteArray result = (jbyteArray) (*env)->CallObjectMethod(
        env, bridge->sector_source, bridge->read_sectors_method,
        (jint) bridge->current_lba, (jint) block_count);

    if ((*env)->ExceptionCheck(env)) {
        (*env)->ExceptionDescribe(env);
        (*env)->ExceptionClear(env);
        return -1;
    }
    if (result == NULL) {
        LOGE("bridge_read: readSectors(%lld, %d) returned null", (long long) bridge->current_lba, block_count);
        return -1;
    }

    jsize result_len = (*env)->GetArrayLength(env, result);
    jsize to_copy = result_len < len ? result_len : len;
    (*env)->GetByteArrayRegion(env, result, 0, to_copy, (jbyte *) buffer);
    (*env)->DeleteLocalRef(env, result);

    bridge->current_lba += block_count;
    return (int) to_copy;
}

static dvd_reader_stream_cb g_stream_cb = {
    .pf_seek = bridge_seek,
    .pf_read = bridge_read,
    .pf_readv = NULL, // libdvdread falls back to pf_read when this is unset
};

JNIEXPORT jlong JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeOpen(JNIEnv *env, jobject thiz, jobject sector_source, jobject title_key_source) {
    (void) thiz;

    dvd_bridge_t *bridge = calloc(1, sizeof(dvd_bridge_t));
    if (bridge == NULL) {
        return 0;
    }

    (*env)->GetJavaVM(env, &bridge->jvm);
    bridge->sector_source = (*env)->NewGlobalRef(env, sector_source);

    jclass source_class = (*env)->GetObjectClass(env, sector_source);
    bridge->read_sectors_method = (*env)->GetMethodID(env, source_class, "readSectors", "(II)[B");
    (*env)->DeleteLocalRef(env, source_class);

    if (bridge->read_sectors_method == NULL) {
        LOGE("nativeOpen: Kotlin object has no readSectors(II)[B method");
        (*env)->DeleteGlobalRef(env, bridge->sector_source);
        free(bridge);
        return 0;
    }

    bridge->title_key_source = (*env)->NewGlobalRef(env, title_key_source);
    jclass tk_class = (*env)->GetObjectClass(env, title_key_source);
    bridge->get_title_key_method = (*env)->GetMethodID(env, tk_class, "getTitleKey", "(I)[B");
    (*env)->DeleteLocalRef(env, tk_class);

    if (bridge->get_title_key_method == NULL) {
        LOGE("nativeOpen: Kotlin object has no getTitleKey(I)[B method");
        (*env)->DeleteGlobalRef(env, bridge->sector_source);
        (*env)->DeleteGlobalRef(env, bridge->title_key_source);
        free(bridge);
        return 0;
    }

    // Install the title-key hook into libdvdcss *before* opening the stream, so the disc/title
    // keys are fetched from the drive during open instead of cracked.
    dvdcss_set_stream_titlekey_cb(bridge_title_key, bridge);

    dvdnav_t *dvdnav = NULL;
    dvdnav_status_t status = dvdnav_open_stream(&dvdnav, bridge, &g_stream_cb);
    if (status != DVDNAV_STATUS_OK || dvdnav == NULL) {
        LOGE("nativeOpen: dvdnav_open_stream failed");
        dvdcss_set_stream_titlekey_cb(NULL, NULL);
        (*env)->DeleteGlobalRef(env, bridge->sector_source);
        (*env)->DeleteGlobalRef(env, bridge->title_key_source);
        free(bridge);
        return 0;
    }

    bridge->dvdnav = dvdnav;

    // PGC-based positioning: dvdnav_time_search()/dvdnav_get_position()/dvdnav_sector_search()
    // otherwise default to PG-based (i.e. relative to the *current chapter's* start, not the
    // title's) — but dvdnav_get_current_time() is always PGC-absolute regardless of this flag
    // (confirmed in libdvdnav 7.0.0's real dvdnav.c/searching.c), and so is our own IFO-parsed
    // total duration (IfoTitleDurations.kt sums the whole PGC's playback_time). Without this flag,
    // nativeTimeSearch's target (computed on that same title-absolute scale) is silently
    // misinterpreted as "N seconds past wherever the current chapter happens to start", landing on
    // the wrong cell (or past the end of the searched range, which searching.c's dvdnav_time_search
    // handles by simply failing) for almost any seek beyond chapter 1.
    dvdnav_set_PGC_positioning_flag(dvdnav, 1);

    LOGI("nativeOpen: dvdnav_open_stream OK");
    return (jlong) (intptr_t) bridge;
}

JNIEXPORT jstring JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeGetTitleString(JNIEnv *env, jobject thiz, jlong handle) {
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return NULL;

    const char *title = NULL;
    dvdnav_get_title_string(bridge->dvdnav, &title);
    if (title == NULL) return NULL;
    return (*env)->NewStringUTF(env, title);
}

JNIEXPORT jint JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeGetNumberOfTitles(JNIEnv *env, jobject thiz, jlong handle) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return 0;

    int32_t titles = 0;
    dvdnav_get_number_of_titles(bridge->dvdnav, &titles);
    return (jint) titles;
}

JNIEXPORT jint JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeGetNextBlock(JNIEnv *env, jobject thiz, jlong handle, jbyteArray out_buffer) {
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return -1;

    unsigned char buf[DVD_VIDEO_LB_LEN];
    int32_t event = 0;
    int32_t len = 0;

    if (dvdnav_get_next_block(bridge->dvdnav, buf, &event, &len) != DVDNAV_STATUS_OK) {
        LOGE("nativeGetNextBlock: %s", dvdnav_err_to_string(bridge->dvdnav));
        return -1;
    }

    if (event == DVDNAV_BLOCK_OK) {
        (*env)->SetByteArrayRegion(env, out_buffer, 0, len, (jbyte *) buf);
    } else if (event == DVDNAV_WAIT) {
        // Multi-angle sync point, not menu-related — always fine to resume immediately.
        dvdnav_wait_skip(bridge->dvdnav);
    } else if (event == DVDNAV_STILL_FRAME) {
        // dvdnav writes a dvdnav_still_event_t into buf instead of block data for this event.
        // length is authored seconds, or 0xff for an infinite (menu) still — stash it for
        // nativeGetLastStillLength so Kotlin can time the wait instead of always guessing.
        dvdnav_still_event_t *still_event = (dvdnav_still_event_t *) buf;
        bridge->last_still_length = still_event->length;
    }
    // DVDNAV_STILL_FRAME is intentionally *not* auto-skipped here: a still is how DVD menus
    // stay on screen. The Kotlin-side pump pauses on this event and only calls
    // nativeStillSkip() once the user has activated a button (or the still's own duration /
    // a safety timeout elapses), so the menu doesn't flash by before it can be interacted with.

    return (jint) event;
}

/** Seconds the most recent DVDNAV_STILL_FRAME should be displayed for, or 0xff if infinite. */
JNIEXPORT jint JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeGetLastStillLength(JNIEnv *env, jobject thiz, jlong handle) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL) return 0xff;
    return (jint) bridge->last_still_length;
}

/** dvdnav_title_play(): plays the given title (1-based) from its start. */
JNIEXPORT jboolean JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeTitlePlay(JNIEnv *env, jobject thiz, jlong handle, jint title) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return JNI_FALSE;

    return dvdnav_title_play(bridge->dvdnav, (int32_t) title) == DVDNAV_STATUS_OK ? JNI_TRUE : JNI_FALSE;
}

/** dvdnav_part_play(): plays the given title (1-based) starting at the given part/chapter (1-based). */
JNIEXPORT jboolean JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativePartPlay(JNIEnv *env, jobject thiz, jlong handle, jint title, jint part) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return JNI_FALSE;

    return dvdnav_part_play(bridge->dvdnav, (int32_t) title, (int32_t) part) == DVDNAV_STATUS_OK ? JNI_TRUE : JNI_FALSE;
}

/**
 * dvdnav_get_number_of_parts(): chapter count for [title] (1-based), or 0 if the title doesn't
 * exist. Used to build our own title/chapter picker (see PlayerViewModel) instead of relying on
 * the disc's authored menu — this also surfaces bonus-feature titles that on a real player would
 * normally only be reachable by navigating that menu.
 *
 * Deliberately NOT `dvdnav_describe_title_chapters()`: that one crashed with a SIGSEGV inside
 * `ifoOpen()`/`DVDReadBytes()` on a real device (2026-07-25) — it opens a *fresh* IFO handle for
 * the title rather than reusing state already loaded by `dvdnav_open_stream()`, and something in
 * that path doesn't hold up under our stream-mode (no real block device) setup.
 * `dvdnav_get_number_of_parts()` only reads already-loaded VMG/VTS title-count data, no fresh IFO
 * open — much lower risk, at the cost of not being able to show a per-title duration.
 */
JNIEXPORT jint JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeGetNumberOfParts(JNIEnv *env, jobject thiz, jlong handle, jint title) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return 0;

    int32_t parts = 0;
    if (dvdnav_get_number_of_parts(bridge->dvdnav, (int32_t) title, &parts) != DVDNAV_STATUS_OK) {
        return 0;
    }
    return (jint) parts;
}

/**
 * Maps a DVD-Video audio_attr_t.audio_format code (a spec-fixed 3-bit IFO field) to the base
 * MPEG-PS stream/sub-stream ID its samples are packetized under — standard DVD-Video/MPEG-PS
 * convention (not dvdnav-specific): AC-3 and DTS/SDDS ride in private_stream_1 (0xBD) with a
 * one-byte sub-stream ID prefix, MPEG audio uses the plain ISO 11172 audio stream IDs directly.
 * Matches how VLC's own PS demuxer (modules/demux/mpeg/ps.h) classifies these same ranges.
 */
static int audio_format_base_id(int format) {
    switch (format) {
        case 0: return 0x80; // AC-3
        case 2: case 3: return 0xC0; // MPEG-1 / MPEG-2 extension
        case 4: return 0xA0; // LPCM
        case 6: return 0x88; // DTS
        case 7: return 0x90; // SDDS
        default: return -1;
    }
}

/**
 * Flattened [physicalNum, mpegStreamId, langCodePacked, channelCount] per declared, present audio
 * stream (lang_code == 0 means the VTSI_MAT slot is unused). Needed because our pipe-fed libVLC
 * instance only sees a raw MPEG-PS byte stream with no IFO access, so it cannot know real track
 * languages on its own (see PlayerViewModel) — we read them here and match by mpegStreamId, which
 * VLC's PS demuxer uses directly as its ES track id for these private_stream_1 sub-streams.
 */
JNIEXPORT jintArray JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeGetAudioTracks(JNIEnv *env, jobject thiz, jlong handle) {
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return NULL;

    jint values[8 * 4];
    int count = 0;
    for (uint8_t n = 0; n < 8; n++) {
        audio_attr_t attr;
        if (dvdnav_get_audio_attr(bridge->dvdnav, n, &attr) != DVDNAV_STATUS_OK) continue;
        if (attr.lang_code == 0) continue;
        int base = audio_format_base_id(attr.audio_format);
        if (base < 0) continue;
        values[count * 4 + 0] = (jint) n;
        values[count * 4 + 1] = (jint) (base + n);
        values[count * 4 + 2] = (jint) attr.lang_code;
        values[count * 4 + 3] = (jint) attr.channels + 1; // IFO stores channel count minus 1
        count++;
    }

    jintArray result = (*env)->NewIntArray(env, count * 4);
    if (count > 0) {
        (*env)->SetIntArrayRegion(env, result, 0, count * 4, values);
    }
    return result;
}

/**
 * Flattened [mpegStreamId, langCodePacked, isForced] per declared, present subpicture stream.
 * Subpicture streams always ride in private_stream_1 sub-IDs 0x20-0x3F (one fixed format, unlike
 * audio) — mpegStreamId = 0x20 + physical stream number.
 */
JNIEXPORT jintArray JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeGetSpuTracks(JNIEnv *env, jobject thiz, jlong handle) {
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return NULL;

    jint values[32 * 3];
    int count = 0;
    for (uint8_t n = 0; n < 32; n++) {
        subp_attr_t attr;
        if (dvdnav_get_spu_attr(bridge->dvdnav, n, &attr) != DVDNAV_STATUS_OK) continue;
        if (attr.lang_code == 0) continue;
        values[count * 3 + 0] = (jint) (0x20 + n);
        values[count * 3 + 1] = (jint) attr.lang_code;
        values[count * 3 + 2] = (attr.code_extension == 9) ? 1 : 0; // 9 = "Forced" per DVD-Video spec
        count++;
    }

    jintArray result = (*env)->NewIntArray(env, count * 3);
    if (count > 0) {
        (*env)->SetIntArrayRegion(env, result, 0, count * 3, values);
    }
    return result;
}

/** dvdnav_get_current_time(): current stream position in 90kHz PTS ticks (divide by 90000 for seconds). */
JNIEXPORT jlong JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeGetCurrentTime(JNIEnv *env, jobject thiz, jlong handle) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return 0;

    return (jlong) dvdnav_get_current_time(bridge->dvdnav);
}

/**
 * dvdnav_time_search(): seeks within the current program chain to [pts_ticks] (90kHz units, same
 * as nativeGetCurrentTime) via cell-time interpolation. Unlike the crash-prone
 * dvdnav_describe_title_chapters() (see nativeGetNumberOfParts docs), this only touches in-memory
 * VM state already active during normal playback (dvdnav's vm_lock + current PGC/cell) — no fresh
 * ifoOpen(), same risk category as nativeChapterSearch below. Returns false without side effects
 * if e.g. called during a still frame (dvdnav rejects that itself).
 */
JNIEXPORT jboolean JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeTimeSearch(JNIEnv *env, jobject thiz, jlong handle, jlong pts_ticks) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return JNI_FALSE;

    return dvdnav_time_search(bridge->dvdnav, (uint64_t) pts_ticks) == DVDNAV_STATUS_OK ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT jboolean JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeChapterSearch(JNIEnv *env, jobject thiz, jlong handle, jboolean forward) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return JNI_FALSE;

    dvdnav_status_t status = forward
        ? dvdnav_next_pg_search(bridge->dvdnav)
        : dvdnav_prev_pg_search(bridge->dvdnav);
    return status == DVDNAV_STATUS_OK ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT void JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeStillSkip(JNIEnv *env, jobject thiz, jlong handle) {
    (void) env;
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL || bridge->dvdnav == NULL) return;
    dvdnav_still_skip(bridge->dvdnav);
}

JNIEXPORT void JNICALL
Java_de_ble1st_connectias_dvd_core_DvdNativeBridge_nativeClose(JNIEnv *env, jobject thiz, jlong handle) {
    (void) thiz;
    dvd_bridge_t *bridge = (dvd_bridge_t *) (intptr_t) handle;
    if (bridge == NULL) return;

    // Detach the hook before freeing the bridge so a stray call can't use a dangling priv.
    dvdcss_set_stream_titlekey_cb(NULL, NULL);

    if (bridge->dvdnav != NULL) {
        dvdnav_close(bridge->dvdnav);
    }
    if (bridge->sector_source != NULL) {
        (*env)->DeleteGlobalRef(env, bridge->sector_source);
    }
    if (bridge->title_key_source != NULL) {
        (*env)->DeleteGlobalRef(env, bridge->title_key_source);
    }
    free(bridge);
}

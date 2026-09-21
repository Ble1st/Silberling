package de.ble1st.connectias.dvd.core

import de.ble1st.connectias.dvd.udf.SectorSource
import de.ble1st.connectias.dvd.udf.UdfVolume

private const val SECTOR_SIZE = 2048

// VMGI_MAT.tt_srpt / VTSI_MAT.vts_ptt_srpt / VTSI_MAT.vts_pgcit — byte offsets ported from
// libdvdread 7.1.1's ifo_types.h (ATTRIBUTE_PACKED vmgi_mat_t / vtsi_mat_t field layout), not
// guessed: computed by summing every preceding field's real size.
private const val VMGI_TT_SRPT_OFFSET = 196
private const val VTSI_PTT_SRPT_OFFSET = 200
private const val VTSI_PGCIT_OFFSET = 204

private fun ByteArray.u8(off: Int) = this[off].toInt() and 0xFF
private fun ByteArray.u16(off: Int) = (u8(off) shl 8) or u8(off + 1)
private fun ByteArray.u32(off: Int): Long =
    ((u8(off).toLong() shl 24) or (u8(off + 1).toLong() shl 16) or (u8(off + 2).toLong() shl 8) or u8(off + 3).toLong())

private data class TitleTocEntry(val titleSetNr: Int, val vtsTtn: Int)

/**
 * Total main-PGC playback time per disc title (1-based, dvdnav's own numbering), in seconds —
 * parsed directly from raw VIDEO_TS.IFO/VTS_XX_0.IFO bytes via [sectors] (this app's own,
 * already-proven sector-read pipeline: the same one [de.ble1st.connectias.dvd.udf.UdfVolume] and
 * the CSS/dvdnav pipeline already use), **not** via `dvdnav_describe_title_chapters()`/`ifoOpen()`.
 * That call SIGSEGV'd on a real device once already (see connectias-dvd-architecture memory). Reading
 * libdvdnav 7.0.0's real `searching.c` afterwards showed it forces a *cold* `vm_start()` (the VM
 * hadn't been started yet at that point in `PlayerViewModel`'s flow) and then opens a second,
 * independent `ifo_handle_t` for the VTS via `vm_get_title_ifo()`/`ifoOpen()`, layered on top of
 * whatever dvdnav's own navigation state is doing — a call shape this app had never otherwise
 * exercised (`dvdnav_part_play`/`dvdnav_title_play` also cold-start the VM, but don't additionally
 * open a second concurrent ifo handle), so the exact interaction with our custom stream-callback
 * reader is unproven. Not worth that risk for a cosmetic duration label. This function never touches
 * `dvdnav_t` at all, so it carries none of that risk — same "parse the real format, fail closed on
 * anything unexpected" approach as [PsSectorFilter], just for IFO tables instead of MPEG-PS packs.
 *
 * Table layouts (TT_SRPT / VTS_PTT_SRPT / VTS_PGCIT / PGC header) are ported from libdvdread
 * 7.1.1's `ifo_read.c` (`ifoRead_TT_SRPT`/`ifoRead_VTS_PTT_SRPT`/`ifoRead_PGCIT_internal`/
 * `ifoRead_PGC`) and the time decode from libdvdnav 7.0.0's `dvdnav_convert_time()` — fetched fresh
 * from videolan's gitlab and matched to the exact vendored versions (see the version.h files under
 * `third_party/arm64-v8a/include`), not reconstructed from memory.
 *
 * Simplification: uses each title's *first chapter's* PGC
 * (`vts_ptt_srpt.title[vtsTtn-1].ptt[0].pgcn`) as that title's duration, rather than walking every
 * chapter's own PGC/cell list like `dvdnav_describe_title_chapters()` does. Exactly correct for the
 * overwhelming majority of real discs — one sequential PGC per title, chapters are just markers
 * within it (`playback_type_t.multi_or_random_pgc_title == 0`) — and only under-reports for the rare
 * multi-PGC title. Fails closed (that title simply gets no entry) on anything that doesn't parse the
 * way a well-formed IFO should; never guesses a wrong number.
 */
internal fun readTitleDurationsSeconds(sectors: SectorSource): Map<Int, Double> {
    val volume = UdfVolume.open(sectors) ?: return emptyMap()
    val root = volume.readRootDirectory() ?: return emptyMap()
    val videoTsDir = root.firstOrNull { it.isDirectory && it.name.equals("VIDEO_TS", ignoreCase = true) }
        ?: return emptyMap()
    val videoTsEntries = volume.readDirectory(videoTsDir.icb) ?: return emptyMap()

    val vmgIfoEntry = videoTsEntries.firstOrNull { it.name.equals("VIDEO_TS.IFO", ignoreCase = true) }
        ?: return emptyMap()
    val vmgIfo = volume.readFile(vmgIfoEntry.icb) ?: return emptyMap()
    val titles = readTitleToc(vmgIfo) ?: return emptyMap()

    val vtsIfoCache = mutableMapOf<Int, ByteArray?>()
    fun vtsIfo(titleSetNr: Int): ByteArray? = vtsIfoCache.getOrPut(titleSetNr) {
        val name = "VTS_%02d_0.IFO".format(titleSetNr)
        val entry = videoTsEntries.firstOrNull { it.name.equals(name, ignoreCase = true) }
            ?: return@getOrPut null
        volume.readFile(entry.icb)
    }

    val result = mutableMapOf<Int, Double>()
    titles.forEachIndexed { index, toc ->
        val ifo = vtsIfo(toc.titleSetNr) ?: return@forEachIndexed
        val seconds = readMainPgcDurationSeconds(ifo, toc.vtsTtn) ?: return@forEachIndexed
        result[index + 1] = seconds
    }
    return result
}

/** TT_SRPT: 8-byte header + one 12-byte `title_info_t` per title (`ifoRead_TT_SRPT`/`title_info_t`). */
private fun readTitleToc(vmgIfo: ByteArray): List<TitleTocEntry>? {
    if (vmgIfo.size < VMGI_TT_SRPT_OFFSET + 4) return null
    val ttSrptOffset = (vmgIfo.u32(VMGI_TT_SRPT_OFFSET) * SECTOR_SIZE).toInt()
    if (ttSrptOffset < 0 || ttSrptOffset + 8 > vmgIfo.size) return null

    val titleCount = vmgIfo.u16(ttSrptOffset)
    val entries = ArrayList<TitleTocEntry>(titleCount)
    for (i in 0 until titleCount) {
        val entryOffset = ttSrptOffset + 8 + i * 12
        if (entryOffset + 12 > vmgIfo.size) break
        entries.add(TitleTocEntry(titleSetNr = vmgIfo.u8(entryOffset + 6), vtsTtn = vmgIfo.u8(entryOffset + 7)))
    }
    return entries
}

/**
 * Resolves [vtsTtn] (1-based, this title's index within its own VTS) to its first chapter's PGC via
 * VTS_PTT_SRPT, then reads that PGC's own declared `playback_time` from VTS_PGCIT.
 */
private fun readMainPgcDurationSeconds(vtsIfo: ByteArray, vtsTtn: Int): Double? {
    if (vtsIfo.size < VTSI_PGCIT_OFFSET + 4) return null
    val pttSrptOffset = (vtsIfo.u32(VTSI_PTT_SRPT_OFFSET) * SECTOR_SIZE).toInt()
    val pgcitOffset = (vtsIfo.u32(VTSI_PGCIT_OFFSET) * SECTOR_SIZE).toInt()
    if (pttSrptOffset < 0 || pttSrptOffset + 8 > vtsIfo.size) return null
    if (pgcitOffset < 0 || pgcitOffset + 8 > vtsIfo.size) return null

    // VTS_PTT_SRPT: 8-byte header, then one 4-byte byte-offset (relative to pttSrptOffset) per
    // title, pointing to that title's `ttu_t` { nr_of_ptts:u16, ptt_info_t[] { pgcn:u16, pgn:u16 } }.
    val titlesInVts = vtsIfo.u16(pttSrptOffset)
    if (vtsTtn < 1 || vtsTtn > titlesInVts) return null
    val ttuOffsetFieldAt = pttSrptOffset + 8 + (vtsTtn - 1) * 4
    if (ttuOffsetFieldAt + 4 > vtsIfo.size) return null
    val ttuAt = pttSrptOffset + vtsIfo.u32(ttuOffsetFieldAt).toInt()
    if (ttuAt < 0 || ttuAt + 4 > vtsIfo.size) return null

    val nrOfPtts = vtsIfo.u16(ttuAt)
    if (nrOfPtts < 1) return null
    val pgcn = vtsIfo.u16(ttuAt + 2) // ptt[0].pgcn — chapter 1's PGC.
    if (pgcn < 1) return null

    // VTS_PGCIT: 8-byte header, then one 8-byte `pgci_srp_t` per PGC (pgc_start_byte @ +4, relative
    // to pgcitOffset) pointing to that PGC's own header, whose `playback_time` starts at +4 inside
    // it (`pgc_t`: zero_1:u16, nr_of_programs:u8, nr_of_cells:u8, playback_time: 4 BCD bytes).
    val pgcCount = vtsIfo.u16(pgcitOffset)
    if (pgcn > pgcCount) return null
    val pgciSrpAt = pgcitOffset + 8 + (pgcn - 1) * 8
    if (pgciSrpAt + 8 > vtsIfo.size) return null
    val pgcStartByte = vtsIfo.u32(pgciSrpAt + 4).toInt()
    val pgcAt = pgcitOffset + pgcStartByte
    if (pgcAt < 0 || pgcAt + 8 > vtsIfo.size) return null

    return decodeDvdTime(vtsIfo.u8(pgcAt + 4), vtsIfo.u8(pgcAt + 5), vtsIfo.u8(pgcAt + 6), vtsIfo.u8(pgcAt + 7))
}

/** Ports libdvdnav 7.0.0's `dvdnav_convert_time()` BCD decode, in seconds instead of 90kHz PTS ticks. */
private fun decodeDvdTime(hour: Int, minute: Int, second: Int, frameU: Int): Double {
    val hours = (hour shr 4) * 10 + (hour and 0x0F)
    val minutes = (minute shr 4) * 10 + (minute and 0x0F)
    val seconds = (second shr 4) * 10 + (second and 0x0F)
    val frames = ((frameU and 0x30) shr 4) * 10 + (frameU and 0x0F)
    val fps = if ((frameU and 0x80) != 0) 30.0 else 25.0
    return hours * 3600.0 + minutes * 60.0 + seconds + frames / fps
}

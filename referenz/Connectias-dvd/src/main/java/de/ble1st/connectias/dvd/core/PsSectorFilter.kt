package de.ble1st.connectias.dvd.core

private const val PACK_START_CODE = 0xBA
private const val SYSTEM_HEADER_CODE = 0xBB
private const val PRIVATE_STREAM_1 = 0xBD

/**
 * Decides whether a 2048-byte DVD VOB sector should be forwarded to libVLC, by parsing it as an
 * ISO/IEC 13818-1 Program Stream pack — not by trying to correlate dvdnav's IFO-declared audio/SPU
 * tracks against libVLC's own track list, which three separate attempts (raw MPEG sub-stream id,
 * then position-based matching) both failed to get right on a real device (see
 * connectias-dvd-architecture memory): libVLC's generic PS demuxer (the only one usable here, since
 * there's no block device for VLC's own DVD-aware access module to open) assigns track ids from its
 * own internal `es_out` numbering, unrelated to the physical stream byte and never reliably
 * reproducible from source reading alone.
 *
 * Instead: only `private_stream_1` (0xBD) sub-streams — the DVD container for AC-3/DTS/LPCM audio
 * and subpicture/subtitle data — are ever filtered by [selectedAudioStreamId]/[selectedSpuStreamId]
 * (raw MPEG-PS sub-stream ids, same numbering as [DvdAudioTrack.streamId]/[DvdSubtitleTrack.streamId]).
 * Every other sector (video, nav packs, system headers, anything unrecognized) is forwarded
 * unconditionally. libVLC then only ever discovers the one audio/SPU stream we actually let
 * through — no track-id correlation needed on the libVLC side at all.
 *
 * Fails *open* (forwards) whenever the sector doesn't parse the way a well-formed DVD pack should —
 * an unhandled edge case here should mean "some data leaks through it shouldn't" (an occasional
 * wrong-language frame), not "video/audio breaks entirely".
 *
 * Stateful, one instance per playback session (owned by `DvdBlockPump`, whose sectors always arrive
 * in stream order). This matters because a single `private_stream_1` PES packet — subtitle bitmaps
 * especially, routinely tens of KB — spans many consecutive VOB sectors, but only the *first* one
 * carries a start code and sub-stream id; every later sector until `PES_packet_length` is exhausted
 * is raw continuation payload with no header at all (ISO/IEC 13818-1: a multiplexer never interleaves
 * another stream's data into the middle of one stream's PES packet). A stateless per-sector version
 * of this filter fell through its own fail-open path on every one of those headerless continuation
 * sectors — forwarding them regardless of which stream (or forward/drop decision) they actually
 * belonged to, corrupting whatever PES packet libVLC's own demuxer thought was still open. That's
 * why subtitles rendered correctly only when a whole SPU unit happened to fit in a single sector, and
 * silently failed otherwise ("manchmal da manchmal nicht" — on-device report, see
 * connectias-dvd-architecture memory).
 */
internal class PsSectorFilter {
    private var continuationBytesRemaining = 0
    private var forwardContinuation = true

    fun shouldForwardSector(buf: ByteArray, selectedAudioStreamId: Int, selectedSpuStreamId: Int): Boolean {
        fun u8(i: Int) = buf[i].toInt() and 0xFF
        fun hasStartCode(i: Int) = i + 2 < buf.size && u8(i) == 0x00 && u8(i + 1) == 0x00 && u8(i + 2) == 0x01

        if (buf.size < 4 || !hasStartCode(0) || u8(3) != PACK_START_CODE) {
            continuationBytesRemaining = 0
            return true
        }

        // pack_header: 9 fixed bytes (SCR + mux_rate) then 1 byte whose low 3 bits are
        // stuffing_length, followed by that many 0xFF stuffing bytes (ISO/IEC 13818-1 §2.5.3.4).
        // Every sector — continuation or not — starts with its own fresh pack_header.
        var pos = 4 + 9
        if (pos >= buf.size) {
            continuationBytesRemaining = 0
            return true
        }
        val stuffingLen = u8(pos) and 0x07
        pos += 1 + stuffingLen

        // Optional system_header (§2.5.3.5) — periodically present, not on every pack.
        if (pos + 5 < buf.size && hasStartCode(pos) && u8(pos + 3) == SYSTEM_HEADER_CODE) {
            val headerLength = (u8(pos + 4) shl 8) or u8(pos + 5)
            pos += 6 + headerLength
        }

        // Mid-PES-packet continuation sector: no header here, everything from `pos` onward is more
        // of the payload whose stream we already identified. Apply that earlier decision to the
        // whole sector — a payload that happens to end partway through this sector, with a new PES
        // header starting right after, is the one case this slightly over/under-forwards, which is
        // exactly the kind of edge case this filter already accepts failing open on.
        if (continuationBytesRemaining > 0) {
            val bytesInThisSector = (buf.size - pos).coerceAtLeast(0)
            continuationBytesRemaining = (continuationBytesRemaining - bytesInThisSector).coerceAtLeast(0)
            return forwardContinuation
        }

        if (pos + 3 >= buf.size || !hasStartCode(pos)) return true
        val streamId = u8(pos + 3)
        val pesPacketLengthPos = pos + 4
        if (pesPacketLengthPos + 1 >= buf.size) return true
        val pesPacketLength = (u8(pesPacketLengthPos) shl 8) or u8(pesPacketLengthPos + 1)
        pos = pesPacketLengthPos + 2

        if (streamId != PRIVATE_STREAM_1) return true // video / nav pack / other — always forward

        // MPEG-2 PES optional header starts with the '10' marker bits; anything else (e.g. a
        // private_stream_2 nav pack's simpler layout) isn't this shape — forward rather than guess.
        if (pos + 2 >= buf.size || (u8(pos) shr 6) != 0x02) return true
        val headerDataLength = u8(pos + 2)
        val payloadStart = pos + 3 + headerDataLength
        if (payloadStart >= buf.size) return true

        // First payload byte of a private_stream_1 packet is the DVD sub-stream id: 0x20-0x3f for
        // subpicture, everything else (0x80-0x8f AC-3, 0x88-0x8f DTS, 0xa0-0xaf LPCM, ...) is audio.
        val subStreamId = u8(payloadStart)
        val forward = if ((subStreamId and 0xE0) == 0x20) {
            subStreamId == selectedSpuStreamId
        } else {
            subStreamId == selectedAudioStreamId
        }

        // PES_packet_length counts everything after itself: the 3-byte optional-header prefix,
        // header_data, and the payload — so this tells us whether the payload continues past this
        // sector, and if so how much of it (and today's forward/drop decision) still remains.
        val payloadLength = pesPacketLength - 3 - headerDataLength
        val bytesOfPayloadInThisSector = buf.size - payloadStart
        if (payloadLength > bytesOfPayloadInThisSector) {
            continuationBytesRemaining = payloadLength - bytesOfPayloadInThisSector
            forwardContinuation = forward
        }
        return forward
    }
}

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::FileExt;
use std::sync::Arc;

use matroska_demuxer::{
    ContentCompAlgo, ContentEncodingValue, Frame, MatroskaFile, TrackEntry, TrackType,
};

use crate::subtitles::{self, SubtitleNormalizeResult};
use crate::types::{
    ErrorCode, ErrorDto, HlsSegmentSpec, MkvAudioCodec, MkvAudioTrackInfo, MkvCuePoint,
    MkvEmbeddedSubtitle, MkvHeaderStripping, MkvMetadata, MkvVideoTrackInfo, WarnCode, WarningDto,
    CHUNK_SIZE_BYTES, MAX_SUBTITLE_BYTES,
};

pub const EBML_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];
pub const PREAD_BUFFER_BYTES: usize = CHUNK_SIZE_BYTES; // 256 KB
const HIGH_BITRATE_THRESHOLD_BPS: u64 = 20_000_000;
const HIGH_FPS_THRESHOLD_MILLI: u32 = 59_000;

// EBML Element IDs used by the lightweight Cues reader.
const ID_SEGMENT: u32 = 0x1853_8067;
const ID_SEEK_HEAD: u32 = 0x114D_9B74;
const ID_SEEK: u32 = 0x4DBB;
const ID_SEEK_ID: u32 = 0x53AB;
const ID_SEEK_POSITION: u32 = 0x53AC;
const ID_CUES: u32 = 0x1C53_BB6B;
const ID_CUE_POINT: u32 = 0xBB;
const ID_CUE_TIME: u32 = 0xB3;
const ID_CUE_TRACK_POSITIONS: u32 = 0xB7;
const ID_CUE_TRACK: u32 = 0xF7;
const ID_CUE_CLUSTER_POSITION: u32 = 0xF1;
const ID_CUE_RELATIVE_POSITION: u32 = 0xF0;
const ID_CLUSTER: u32 = 0x1F43_B675;

const AAC_SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

/// Returns `true` if `header` begins with the 4-byte EBML signature `1A 45 DF A3`.
pub fn is_ebml_magic(header: &[u8]) -> bool {
    header.len() >= EBML_MAGIC.len() && header[..EBML_MAGIC.len()] == EBML_MAGIC
}

/// Positioned `pread64`-backed reader with EINTR retry and a bounded 256 KB buffer.
/// Does not mutate the OS file descriptor's global seek offset.
pub struct PreadReader {
    file: Arc<File>,
    pos: u64,
    len: u64,
    buf: Vec<u8>,
    buf_start: u64,
    buf_len: usize,
}

impl PreadReader {
    pub fn new(file: Arc<File>, file_size: u64) -> Self {
        Self {
            file,
            pos: 0,
            len: file_size,
            buf: vec![0u8; PREAD_BUFFER_BYTES],
            buf_start: 0,
            buf_len: 0,
        }
    }

    pub fn position(&self) -> u64 {
        self.pos
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn read_at_retry(file: &File, dst: &mut [u8], offset: u64) -> io::Result<usize> {
        loop {
            match file.read_at(dst, offset) {
                Ok(n) => return Ok(n),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
    }

    fn refill(&mut self) -> io::Result<usize> {
        if self.pos >= self.len {
            self.buf_start = self.pos;
            self.buf_len = 0;
            return Ok(0);
        }
        let remaining = (self.len - self.pos) as usize;
        let to_read = remaining.min(self.buf.len());
        let n = Self::read_at_retry(&self.file, &mut self.buf[..to_read], self.pos)?;
        self.buf_start = self.pos;
        self.buf_len = n;
        Ok(n)
    }
}

impl Read for PreadReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.pos >= self.len {
            return Ok(0);
        }

        // Fast path: serve from buffered window when `pos` lies inside it.
        if self.buf_len > 0 {
            let buf_end = self.buf_start.saturating_add(self.buf_len as u64);
            if self.pos >= self.buf_start && self.pos < buf_end {
                let offset = (self.pos - self.buf_start) as usize;
                let available = self.buf_len - offset;
                let n = available.min(out.len());
                out[..n].copy_from_slice(&self.buf[offset..offset + n]);
                self.pos = self.pos.saturating_add(n as u64);
                return Ok(n);
            }
        }

        // Bypass buffer for large reads to avoid an extra copy.
        if out.len() >= self.buf.len() {
            let remaining = (self.len - self.pos) as usize;
            let to_read = remaining.min(out.len());
            let n = Self::read_at_retry(&self.file, &mut out[..to_read], self.pos)?;
            self.pos = self.pos.saturating_add(n as u64);
            return Ok(n);
        }

        let filled = self.refill()?;
        if filled == 0 {
            return Ok(0);
        }
        let n = filled.min(out.len());
        out[..n].copy_from_slice(&self.buf[..n]);
        self.pos = self.pos.saturating_add(n as u64);
        Ok(n)
    }
}

impl Seek for PreadReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let new_pos: i128 = match style {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(delta) => (self.len as i128) + (delta as i128),
            SeekFrom::Current(delta) => (self.pos as i128) + (delta as i128),
        };
        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start of file",
            ));
        }
        self.pos = (new_pos as u64).min(self.len);
        Ok(self.pos)
    }
}

/// Parsed fields from an ISO/IEC 14496-15 `AVCDecoderConfigurationRecord`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAvcc {
    pub profile_idc: u8,
    pub level_idc: u8,
    pub nal_length_size: u8,
    pub sps_list: Vec<Vec<u8>>,
    pub pps_list: Vec<Vec<u8>>,
    pub max_num_reorder_frames: Option<u8>,
}

/// Parsed fields from an ISO/IEC 14496-3 `AudioSpecificConfig`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAsc {
    pub audio_object_type: u8,
    pub sampling_frequency_index: u8,
    pub sample_rate: u32,
    pub channel_config: u8,
}

/// Demuxed MKV packet with normalized timestamps and optional header stripping applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MkvPacket {
    pub track_number: u64,
    pub is_video: bool,
    pub is_keyframe: bool,
    pub timestamp_ns: u64,
    pub pts_ms: u64,
    pub pts_90k: u64,
    pub duration_ns: Option<u64>,
    pub data: Vec<u8>,
}

/// Strictly parses an `AVCDecoderConfigurationRecord` (`CodecPrivate` for `V_MPEG4/ISO/AVC`).
/// Rejects `lengthSizeMinusOne == 2` (3-byte length prefix) and truncated payloads.
pub fn parse_avcc(data: &[u8]) -> Result<ParsedAvcc, ErrorDto> {
    if data.len() < 7 {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "AVCC CodecPrivate is truncated (< 7 bytes)",
        ));
    }
    if data[0] != 1 {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            format!("unsupported AVCC configurationVersion={}", data[0]),
        ));
    }

    let profile_idc = data[1];
    let level_idc = data[3];
    let length_size_minus_one = data[4] & 0x03;
    let nal_length_size = match length_size_minus_one {
        0 => 1,
        1 => 2,
        3 => 4,
        2 => {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                "invalid AVCC lengthSizeMinusOne=2 (3-byte NAL length is not supported)",
            ));
        }
        _ => unreachable!(),
    };

    let num_sps = (data[5] & 0x1F) as usize;
    let mut cursor = 6usize;
    let mut sps_list = Vec::with_capacity(num_sps);
    for _ in 0..num_sps {
        if cursor + 2 > data.len() {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                "AVCC truncated while reading SPS length",
            ));
        }
        let sps_len = u16::from_be_bytes([data[cursor], data[cursor + 1]]) as usize;
        cursor += 2;
        if cursor + sps_len > data.len() {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                "AVCC truncated while reading SPS payload",
            ));
        }
        sps_list.push(data[cursor..cursor + sps_len].to_vec());
        cursor += sps_len;
    }

    if cursor + 1 > data.len() {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "AVCC truncated while reading numOfPictureParameterSets",
        ));
    }
    let num_pps = data[cursor] as usize;
    cursor += 1;
    let mut pps_list = Vec::with_capacity(num_pps);
    for _ in 0..num_pps {
        if cursor + 2 > data.len() {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                "AVCC truncated while reading PPS length",
            ));
        }
        let pps_len = u16::from_be_bytes([data[cursor], data[cursor + 1]]) as usize;
        cursor += 2;
        if cursor + pps_len > data.len() {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                "AVCC truncated while reading PPS payload",
            ));
        }
        pps_list.push(data[cursor..cursor + pps_len].to_vec());
        cursor += pps_len;
    }

    if sps_list.is_empty() {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "AVCC contains zero SPS entries",
        ));
    }

    let max_num_reorder_frames = sps_list
        .first()
        .and_then(|sps| parse_sps_max_reorder_frames(sps));

    Ok(ParsedAvcc {
        profile_idc,
        level_idc,
        nal_length_size,
        sps_list,
        pps_list,
        max_num_reorder_frames,
    })
}

/// Parses `AudioSpecificConfig` (`CodecPrivate` for `A_AAC`).
pub fn parse_audio_specific_config(data: &[u8]) -> Result<ParsedAsc, ErrorDto> {
    if data.len() < 2 {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "AudioSpecificConfig is truncated (< 2 bytes)",
        ));
    }
    let mut br = BitReader::new(data);
    let mut aot = br.read_bits(5).ok_or_else(|| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "AudioSpecificConfig missing audioObjectType",
        )
    })? as u8;
    if aot == 31 {
        let ext = br.read_bits(6).ok_or_else(|| {
            ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                "AudioSpecificConfig truncated extended audioObjectType",
            )
        })? as u8;
        aot = 32u8.saturating_add(ext);
    }

    let freq_idx = br.read_bits(4).ok_or_else(|| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "AudioSpecificConfig missing samplingFrequencyIndex",
        )
    })? as u8;
    let sample_rate = if freq_idx == 0x0F {
        br.read_bits(24).ok_or_else(|| {
            ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                "AudioSpecificConfig missing explicit samplingFrequency",
            )
        })?
    } else if (freq_idx as usize) < AAC_SAMPLE_RATES.len() {
        AAC_SAMPLE_RATES[freq_idx as usize]
    } else {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            format!("invalid AAC samplingFrequencyIndex={freq_idx}"),
        ));
    };

    let channel_config = br.read_bits(4).ok_or_else(|| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "AudioSpecificConfig missing channelConfiguration",
        )
    })? as u8;

    Ok(ParsedAsc {
        audio_object_type: aot,
        sampling_frequency_index: freq_idx,
        sample_rate,
        channel_config,
    })
}

/// Extracts Matroska Header Stripping (`ContentCompAlgo == 3` / `Stripping`) settings from a track.
pub fn extract_header_stripping(track: &TrackEntry) -> Option<MkvHeaderStripping> {
    let encodings = track.content_encodings()?;
    for enc in encodings {
        if let ContentEncodingValue::Compression(comp) = enc.encoding() {
            if comp.algo() == ContentCompAlgo::Stripping {
                if let Some(settings) = comp.settings() {
                    if !settings.is_empty() {
                        return Some(MkvHeaderStripping {
                            prefix: settings.to_vec(),
                        });
                    }
                }
            }
        }
    }
    None
}

/// Prepends `header_stripping.prefix` (if any) to a raw frame payload.
pub fn apply_header_stripping(data: &[u8], stripping: Option<&MkvHeaderStripping>) -> Vec<u8> {
    match stripping {
        Some(hs) if !hs.prefix.is_empty() => {
            let mut out = Vec::with_capacity(hs.prefix.len() + data.len());
            out.extend_from_slice(&hs.prefix);
            out.extend_from_slice(data);
            out
        }
        _ => data.to_vec(),
    }
}

/// Converts a timestamp in nanoseconds to the 90 kHz MPEG-TS clock domain.
#[inline]
pub fn ns_to_90k(timestamp_ns: u64) -> u64 {
    ((timestamp_ns as u128) * 90_000 / 1_000_000_000) as u64
}

/// Finds the last `MkvCuePoint` with `time_ns <= target_time_ns`.
pub fn find_cue_for_time_ns(cues: &[MkvCuePoint], target_time_ns: u64) -> Option<&MkvCuePoint> {
    if cues.is_empty() {
        return None;
    }
    let idx = match cues.binary_search_by_key(&target_time_ns, |c| c.time_ns) {
        Ok(i) => i,
        Err(0) => 0,
        Err(i) => i - 1,
    };
    cues.get(idx)
}

/// Inspects an MKV/WebM file via `PreadReader` + `matroska-demuxer`, validating codecs,
/// extracting `Cues` (non-fatal when absent), and detecting embedded subtitle tracks.
pub fn inspect_mkv(file: Arc<File>, file_size: u64) -> Result<MkvMetadata, ErrorDto> {
    if file_size < EBML_MAGIC.len() as u64 {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "MKV file is too small to contain an EBML header",
        ));
    }

    let mut magic = [0u8; 4];
    let n = file.read_at(&mut magic, 0).map_err(|e| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            format!("failed reading EBML header: {e}"),
        )
    })?;
    if n < 4 || !is_ebml_magic(&magic) {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "invalid EBML magic bytes",
        ));
    }

    let reader = PreadReader::new(Arc::clone(&file), file_size);
    let mkv = MatroskaFile::open(reader).map_err(|e| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            format!("EBML/Matroska parse failed: {e}"),
        )
    })?;

    let timestamp_scale_ns = mkv.info().timestamp_scale().get().max(1);
    let duration_ms = mkv.info().duration().and_then(|d| {
        if !d.is_finite() || d < 0.0 {
            return None;
        }
        let ns = d * (timestamp_scale_ns as f64);
        Some((ns / 1_000_000.0).round() as u64)
    });

    let tracks = mkv.tracks();
    let mut warnings = Vec::new();

    let video = select_and_validate_video(tracks, file_size, duration_ms, &mut warnings)?;
    let audio_selection = select_and_validate_audio(tracks, &mut warnings)?;
    let embedded_subtitle = select_embedded_subtitle(tracks, &mut warnings);

    let cues = parse_mkv_cues(&file, file_size, video.track_number, timestamp_scale_ns);
    if cues.is_empty() {
        warnings.push(WarningDto {
            code: ErrorCode::ErrMediaMkvNoCues.as_str().to_string(),
            detail: "MKV container has no Cues index; seek and virtual HLS are unavailable"
                .to_string(),
        });
    }

    let codec_summary = build_codec_summary(&video, audio_selection.track.as_ref());

    Ok(MkvMetadata {
        timestamp_scale_ns,
        duration_ms,
        video,
        audio: audio_selection.track,
        cues,
        embedded_subtitle,
        warnings,
        codec_summary,
        needs_ac3_check: audio_selection.needs_ac3_check,
        needs_eac3_check: audio_selection.needs_eac3_check,
        needs_hevc_check: false,
        needs_vp9_check: false,
        pending_probe_reason: audio_selection.pending_probe_reason,
    })
}

/// Streams packets starting from `cue` (or from the beginning of the file if `None`),
/// invoking `on_packet` for each video/audio frame with header stripping applied.
/// Return `Ok(true)` from `on_packet` to continue or `Ok(false)` to stop early.
pub fn for_each_packet_from_cue<F>(
    file: Arc<File>,
    file_size: u64,
    metadata: &MkvMetadata,
    cue: Option<&MkvCuePoint>,
    mut on_packet: F,
) -> Result<(), ErrorDto>
where
    F: FnMut(MkvPacket) -> Result<bool, ErrorDto>,
{
    let reader = PreadReader::new(file, file_size);
    let mut mkv = MatroskaFile::open(reader).map_err(|e| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            format!("failed reopening MKV for packet read: {e}"),
        )
    })?;

    if let Some(c) = cue {
        let seek_ts = c.time_ns / metadata.timestamp_scale_ns.max(1);
        mkv.seek(seek_ts).map_err(|e| {
            ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                format!("MKV seek to cue failed: {e}"),
            )
        })?;
    }

    let video_track = metadata.video.track_number;
    let audio_track = metadata.audio.as_ref().map(|a| a.track_number);
    let scale = metadata.timestamp_scale_ns.max(1);

    let mut frame = Frame::default();
    loop {
        let has_next = mkv.next_frame(&mut frame).map_err(|e| {
            ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                format!("failed reading MKV frame: {e}"),
            )
        })?;
        if !has_next {
            break;
        }

        let is_video = frame.track == video_track;
        let is_audio = audio_track.is_some_and(|at| at == frame.track);
        if !is_video && !is_audio {
            continue;
        }

        let stripping = if is_video {
            metadata.video.header_stripping.as_ref()
        } else {
            metadata
                .audio
                .as_ref()
                .and_then(|a| a.header_stripping.as_ref())
        };

        let timestamp_ns = frame.timestamp.saturating_mul(scale);
        let duration_ns = frame.duration.map(|d| d.saturating_mul(scale));
        let pkt = MkvPacket {
            track_number: frame.track,
            is_video,
            is_keyframe: frame.is_keyframe.unwrap_or(false),
            timestamp_ns,
            pts_ms: timestamp_ns / 1_000_000,
            pts_90k: ns_to_90k(timestamp_ns),
            duration_ns,
            data: apply_header_stripping(&frame.data, stripping),
        };

        if !on_packet(pkt)? {
            break;
        }
    }

    Ok(())
}

/// Reads ordered video/audio packets starting from `cue` (or file start if `None`).
pub fn read_packets_from_cue(
    file: Arc<File>,
    file_size: u64,
    metadata: &MkvMetadata,
    cue: Option<&MkvCuePoint>,
    max_packets: Option<usize>,
) -> Result<Vec<MkvPacket>, ErrorDto> {
    let mut packets = Vec::new();
    for_each_packet_from_cue(file, file_size, metadata, cue, |pkt| {
        packets.push(pkt);
        if let Some(limit) = max_packets {
            if packets.len() >= limit {
                return Ok(false);
            }
        }
        Ok(true)
    })?;
    Ok(packets)
}

/// Reads ordered video/audio packets whose timestamps fall within `[start_time_ns, end_time_ns)`.
/// Seeks using `cue` if provided (otherwise scans from file start).
pub fn read_packets_for_range(
    file: Arc<File>,
    file_size: u64,
    metadata: &MkvMetadata,
    cue: Option<&MkvCuePoint>,
    start_time_ns: u64,
    end_time_ns: Option<u64>,
) -> Result<Vec<MkvPacket>, ErrorDto> {
    let mut packets = Vec::new();
    for_each_packet_from_cue(file, file_size, metadata, cue, |pkt| {
        if pkt.timestamp_ns < start_time_ns {
            return Ok(true);
        }
        if let Some(end) = end_time_ns {
            if pkt.timestamp_ns >= end {
                return Ok(false);
            }
        }
        packets.push(pkt);
        Ok(true)
    })?;
    Ok(packets)
}

/// Convenience helper for `virtual_hls.rs` to read all packets belonging to an `HlsSegmentSpec`.
pub fn read_packets_for_segment(
    file: Arc<File>,
    file_size: u64,
    metadata: &MkvMetadata,
    segment: &HlsSegmentSpec,
) -> Result<Vec<MkvPacket>, ErrorDto> {
    let cue = find_cue_for_time_ns(&metadata.cues, segment.start_time_ns);
    read_packets_for_range(
        file,
        file_size,
        metadata,
        cue,
        segment.start_time_ns,
        Some(segment.end_time_ns),
    )
}

/// Extracts and normalizes the selected embedded text subtitle track (bounded by `MAX_SUBTITLE_BYTES`).
pub fn extract_embedded_subtitle(
    file: Arc<File>,
    file_size: u64,
    metadata: &MkvMetadata,
) -> Result<Option<SubtitleNormalizeResult>, ErrorDto> {
    let Some(sub_track) = metadata.embedded_subtitle.as_ref() else {
        return Ok(None);
    };

    let reader = PreadReader::new(file, file_size);
    let mut mkv = MatroskaFile::open(reader).map_err(|e| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            format!("failed reopening MKV for subtitle extraction: {e}"),
        )
    })?;

    let scale = metadata.timestamp_scale_ns.max(1);
    let is_ass = sub_track.codec_id == "S_TEXT/ASS" || sub_track.codec_id == "S_TEXT/SSA";
    let mut raw_bytes = Vec::new();
    if is_ass && !sub_track.codec_private.is_empty() {
        if sub_track.codec_private.len() > MAX_SUBTITLE_BYTES {
            return Err(ErrorDto::new(
                ErrorCode::ErrSubTooLarge,
                format!("embedded subtitle exceeds {MAX_SUBTITLE_BYTES} bytes"),
            ));
        }
        raw_bytes.extend_from_slice(&sub_track.codec_private);
        if !raw_bytes.ends_with(b"\n") {
            raw_bytes.push(b'\n');
        }
    }

    let mut cue_idx: u64 = 1;
    let mut frame = Frame::default();
    while mkv.next_frame(&mut frame).map_err(|e| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            format!("failed reading MKV subtitle frame: {e}"),
        )
    })? {
        if frame.track != sub_track.track_number {
            continue;
        }
        let payload = apply_header_stripping(&frame.data, sub_track.header_stripping.as_ref());
        let text = String::from_utf8_lossy(&payload);
        let start_ms = frame.timestamp.saturating_mul(scale) / 1_000_000;
        let dur_ms = frame
            .duration
            .map(|d| d.saturating_mul(scale) / 1_000_000)
            .unwrap_or(2_500);
        let end_ms = start_ms.saturating_add(dur_ms);

        let line = if is_ass {
            format_ass_dialogue_from_mkv_block(text.as_ref(), start_ms, end_ms)
        } else {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let block = format!(
                "{cue_idx}\n{} --> {}\n{trimmed}\n\n",
                format_srt_ts(start_ms),
                format_srt_ts(end_ms)
            );
            cue_idx += 1;
            block
        };

        if raw_bytes.len().saturating_add(line.len()) > MAX_SUBTITLE_BYTES {
            return Err(ErrorDto::new(
                ErrorCode::ErrSubTooLarge,
                format!("embedded subtitle exceeds {MAX_SUBTITLE_BYTES} bytes"),
            ));
        }
        raw_bytes.extend_from_slice(line.as_bytes());
    }

    if raw_bytes.is_empty() {
        return Ok(None);
    }

    let normalized = subtitles::normalize_subtitle_bytes(&raw_bytes, None, None, false)?;
    Ok(Some(normalized))
}

struct AudioSelection {
    track: Option<MkvAudioTrackInfo>,
    needs_ac3_check: bool,
    needs_eac3_check: bool,
    pending_probe_reason: Option<String>,
}

fn select_and_validate_video(
    tracks: &[TrackEntry],
    file_size: u64,
    duration_ms: Option<u64>,
    warnings: &mut Vec<WarningDto>,
) -> Result<MkvVideoTrackInfo, ErrorDto> {
    let video_track = tracks
        .iter()
        .find(|t| t.track_type() == TrackType::Video && t.flag_enabled())
        .or_else(|| tracks.iter().find(|t| t.track_type() == TrackType::Video))
        .ok_or_else(|| {
            ErrorDto::new(
                ErrorCode::ErrMediaContainerUnsupported,
                "MKV container has no video track",
            )
        })?;

    let codec_id = video_track.codec_id();
    if codec_id != "V_MPEG4/ISO/AVC" {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaVideoCodecUnsupported,
            format!("unsupported MKV video codec_id={codec_id}"),
        ));
    }

    let avcc_raw = video_track.codec_private().ok_or_else(|| {
        ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "H.264 MKV video track is missing CodecPrivate (AVCC)",
        )
    })?;
    let avcc = parse_avcc(avcc_raw)?;

    match avcc.profile_idc {
        66 | 77 | 100 => {}
        110 => {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaVideoCodecUnsupported,
                "H.264 Hi10P (profile_idc=110) is unsupported",
            ));
        }
        122 => {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaVideoCodecUnsupported,
                "H.264 High 4:2:2 (profile_idc=122) is unsupported",
            ));
        }
        244 => {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaVideoCodecUnsupported,
                "H.264 High 4:4:4 (profile_idc=244) is unsupported",
            ));
        }
        other => {
            return Err(ErrorDto::new(
                ErrorCode::ErrMediaVideoCodecUnsupported,
                format!("H.264 profile_idc={other} is unsupported"),
            ));
        }
    }

    if avcc.level_idc > 42 {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaVideoCodecUnsupported,
            format!("H.264 level_idc={} exceeds maximum 42 (L4.2)", avcc.level_idc),
        ));
    }

    let (width, height) = match video_track.video() {
        Some(v) => (
            v.pixel_width().get() as u32,
            v.pixel_height().get() as u32,
        ),
        None => (0, 0),
    };

    let default_duration_ns = video_track.default_duration().map(|d| d.get());
    let est_fps_milli = default_duration_ns.and_then(|ns| {
        if ns == 0 {
            None
        } else {
            Some((1_000_000_000_000u64 / ns) as u32)
        }
    });
    let est_bitrate_bps = duration_ms.and_then(|ms| {
        if ms == 0 {
            None
        } else {
            Some((file_size.saturating_mul(8).saturating_mul(1_000)) / ms)
        }
    });

    if avcc.level_idc == 42 {
        warnings.push(WarningDto::new(
            WarnCode::WarnMediaHighProfileOrFps,
            "H.264 Level 4.2 may exceed legacy TV decoder limits",
        ));
    } else if est_fps_milli.is_some_and(|fps| fps >= HIGH_FPS_THRESHOLD_MILLI) {
        warnings.push(WarningDto::new(
            WarnCode::WarnMediaHighProfileOrFps,
            "High frame rate (>= 59/60 fps) may exceed legacy TV decoder limits",
        ));
    } else if est_bitrate_bps.is_some_and(|bps| bps > HIGH_BITRATE_THRESHOLD_BPS) {
        warnings.push(WarningDto::new(
            WarnCode::WarnMediaHighProfileOrFps,
            "Estimated bitrate exceeds 20 Mbps and may stutter on legacy TVs",
        ));
    }

    Ok(MkvVideoTrackInfo {
        track_number: video_track.track_number().get(),
        codec_id: codec_id.to_string(),
        width,
        height,
        profile_idc: avcc.profile_idc,
        level_idc: avcc.level_idc,
        nal_length_size: avcc.nal_length_size,
        sps_list: avcc.sps_list,
        pps_list: avcc.pps_list,
        max_num_reorder_frames: avcc.max_num_reorder_frames,
        avcc_raw: avcc_raw.to_vec(),
        header_stripping: extract_header_stripping(video_track),
        default_duration_ns,
    })
}

fn audio_priority(codec: MkvAudioCodec) -> u8 {
    match codec {
        MkvAudioCodec::AacLc => 0,
        MkvAudioCodec::Mp3 => 1,
        MkvAudioCodec::Ac3 => 2,
        MkvAudioCodec::Eac3 => 3,
    }
}

fn classify_audio_track(track: &TrackEntry) -> Result<Option<MkvAudioTrackInfo>, ErrorDto> {
    let codec_id = track.codec_id();
    let sample_rate_from_track = track
        .audio()
        .map(|a| a.sampling_frequency().round() as u32)
        .unwrap_or(0);
    let channels_from_track = track
        .audio()
        .map(|a| a.channels().get().min(u8::MAX as u64) as u8)
        .unwrap_or(0);
    let language = track
        .language_bcp47()
        .or_else(|| track.language())
        .map(str::to_string);
    let header_stripping = extract_header_stripping(track);

    match codec_id {
        "A_AAC" => {
            let asc_raw = match track.codec_private() {
                Some(raw) if !raw.is_empty() => raw,
                _ => return Ok(None),
            };
            let asc = parse_audio_specific_config(asc_raw)?;
            if asc.audio_object_type != 2 {
                // Reject AAC Main (1), HE-AAC (5/29), etc. as incompatible candidates.
                return Ok(None);
            }
            Ok(Some(MkvAudioTrackInfo {
                track_number: track.track_number().get(),
                codec: MkvAudioCodec::AacLc,
                codec_id: codec_id.to_string(),
                language,
                sample_rate: if asc.sample_rate > 0 {
                    asc.sample_rate
                } else {
                    sample_rate_from_track
                },
                channels: if asc.channel_config > 0 {
                    asc.channel_config
                } else {
                    channels_from_track
                },
                audio_specific_config: asc_raw.to_vec(),
                sampling_frequency_index: Some(asc.sampling_frequency_index),
                header_stripping,
            }))
        }
        "A_AAC/MPEG4/LC" | "A_AAC/MPEG2/LC" => {
            let asc_raw = track.codec_private().unwrap_or(&[]).to_vec();
            let parsed = if asc_raw.len() >= 2 {
                parse_audio_specific_config(&asc_raw).ok()
            } else {
                None
            };
            let sample_rate = parsed
                .as_ref()
                .map(|p| p.sample_rate)
                .unwrap_or(sample_rate_from_track);
            let freq_idx = parsed
                .as_ref()
                .map(|p| p.sampling_frequency_index)
                .or_else(|| sample_rate_to_aac_index(sample_rate));
            let channels = parsed
                .as_ref()
                .map(|p| p.channel_config)
                .filter(|&c| c > 0)
                .unwrap_or(channels_from_track);
            Ok(Some(MkvAudioTrackInfo {
                track_number: track.track_number().get(),
                codec: MkvAudioCodec::AacLc,
                codec_id: codec_id.to_string(),
                language,
                sample_rate,
                channels,
                audio_specific_config: asc_raw,
                sampling_frequency_index: freq_idx,
                header_stripping,
            }))
        }
        "A_MPEG/L3" => Ok(Some(MkvAudioTrackInfo {
            track_number: track.track_number().get(),
            codec: MkvAudioCodec::Mp3,
            codec_id: codec_id.to_string(),
            language,
            sample_rate: sample_rate_from_track,
            channels: channels_from_track,
            audio_specific_config: Vec::new(),
            sampling_frequency_index: None,
            header_stripping,
        })),
        "A_AC3" => Ok(Some(MkvAudioTrackInfo {
            track_number: track.track_number().get(),
            codec: MkvAudioCodec::Ac3,
            codec_id: codec_id.to_string(),
            language,
            sample_rate: sample_rate_from_track,
            channels: channels_from_track,
            audio_specific_config: Vec::new(),
            sampling_frequency_index: None,
            header_stripping,
        })),
        "A_EAC3" => Ok(Some(MkvAudioTrackInfo {
            track_number: track.track_number().get(),
            codec: MkvAudioCodec::Eac3,
            codec_id: codec_id.to_string(),
            language,
            sample_rate: sample_rate_from_track,
            channels: channels_from_track,
            audio_specific_config: Vec::new(),
            sampling_frequency_index: None,
            header_stripping,
        })),
        _ => Ok(None),
    }
}

fn sample_rate_to_aac_index(rate: u32) -> Option<u8> {
    AAC_SAMPLE_RATES
        .iter()
        .position(|&r| r == rate)
        .map(|i| i as u8)
}

fn select_and_validate_audio(
    tracks: &[TrackEntry],
    warnings: &mut Vec<WarningDto>,
) -> Result<AudioSelection, ErrorDto> {
    let audio_tracks: Vec<&TrackEntry> = tracks
        .iter()
        .filter(|t| t.track_type() == TrackType::Audio && t.flag_enabled())
        .collect();

    if audio_tracks.is_empty() {
        return Ok(AudioSelection {
            track: None,
            needs_ac3_check: false,
            needs_eac3_check: false,
            pending_probe_reason: None,
        });
    }

    let mut best: Option<MkvAudioTrackInfo> = None;
    for track in &audio_tracks {
        if let Some(candidate) = classify_audio_track(track)? {
            let replace = match &best {
                None => true,
                Some(current) => audio_priority(candidate.codec) < audio_priority(current.codec),
            };
            if replace {
                best = Some(candidate);
            }
        }
    }

    let Some(selected) = best else {
        let seen: Vec<&str> = audio_tracks.iter().map(|t| t.codec_id()).collect();
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaAudioCodecUnsupported,
            format!(
                "no compatible MKV audio track found (available: {})",
                seen.join(", ")
            ),
        ));
    };

    let (needs_ac3_check, needs_eac3_check, pending_probe_reason) = match selected.codec {
        MkvAudioCodec::Ac3 => {
            let reason = "AC-3 audio requires TV CAPABILITY_PROBE validation".to_string();
            warnings.push(WarningDto::new(
                WarnCode::WarnPendingCapabilityProbe,
                reason.clone(),
            ));
            (true, false, Some(reason))
        }
        MkvAudioCodec::Eac3 => {
            let reason = "E-AC-3 audio requires TV CAPABILITY_PROBE validation".to_string();
            warnings.push(WarningDto::new(
                WarnCode::WarnPendingCapabilityProbe,
                reason.clone(),
            ));
            (false, true, Some(reason))
        }
        _ => (false, false, None),
    };

    Ok(AudioSelection {
        track: Some(selected),
        needs_ac3_check,
        needs_eac3_check,
        pending_probe_reason,
    })
}

fn is_spanish_lang(lang: Option<&str>) -> bool {
    let Some(l) = lang else {
        return false;
    };
    let lower = l.trim().to_ascii_lowercase();
    lower == "es" || lower.starts_with("es-") || lower == "spa"
}

fn select_embedded_subtitle(
    tracks: &[TrackEntry],
    warnings: &mut Vec<WarningDto>,
) -> Option<MkvEmbeddedSubtitle> {
    let mut best_text: Option<(u8, MkvEmbeddedSubtitle)> = None;

    for track in tracks.iter().filter(|t| t.track_type() == TrackType::Subtitle) {
        let codec_id = track.codec_id();
        match codec_id {
            "S_TEXT/UTF8" | "S_TEXT/ASS" | "S_TEXT/SSA" => {
                let lang = track
                    .language_bcp47()
                    .or_else(|| track.language())
                    .map(str::to_string);
                let prio = if is_spanish_lang(lang.as_deref()) {
                    0
                } else {
                    1
                };
                if best_text.as_ref().is_none_or(|(p, _)| prio < *p) {
                    best_text = Some((
                        prio,
                        MkvEmbeddedSubtitle {
                            track_number: track.track_number().get(),
                            codec_id: codec_id.to_string(),
                            language: lang,
                            codec_private: track.codec_private().unwrap_or(&[]).to_vec(),
                            header_stripping: extract_header_stripping(track),
                        },
                    ));
                }
            }
            "S_HDMV/PGS" | "S_VOBSUB" => {
                warnings.push(WarningDto {
                    code: ErrorCode::ErrSubImageFormatUnsupported.as_str().to_string(),
                    detail: format!(
                        "embedded image subtitle track {} ({codec_id}) is unsupported (no OCR)",
                        track.track_number().get()
                    ),
                });
            }
            _ => {}
        }
    }

    best_text.map(|(_, sub)| sub)
}

fn build_codec_summary(video: &MkvVideoTrackInfo, audio: Option<&MkvAudioTrackInfo>) -> String {
    let profile = match video.profile_idc {
        66 => "BP",
        77 => "MP",
        100 => "HP",
        _ => "H264",
    };
    let v_str = format!(
        "H.264 {profile}@L{}.{}",
        video.level_idc / 10,
        video.level_idc % 10
    );
    let a_str = match audio {
        None => "no-audio",
        Some(a) => match a.codec {
            MkvAudioCodec::AacLc => "AAC-LC",
            MkvAudioCodec::Mp3 => "MP3",
            MkvAudioCodec::Ac3 => "AC-3",
            MkvAudioCodec::Eac3 => "E-AC-3",
        },
    };
    format!("MKV {v_str} + {a_str}")
}

fn format_srt_ts(total_ms: u64) -> String {
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let total_mins = total_secs / 60;
    let mins = total_mins % 60;
    let hours = total_mins / 60;
    format!("{hours:02}:{mins:02}:{secs:02},{ms:03}")
}

fn format_ass_ts(total_ms: u64) -> String {
    let cs = (total_ms % 1000) / 10;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let total_mins = total_secs / 60;
    let mins = total_mins % 60;
    let hours = total_mins / 60;
    format!("{hours}:{mins:02}:{secs:02}.{cs:02}")
}

fn format_ass_dialogue_from_mkv_block(block_text: &str, start_ms: u64, end_ms: u64) -> String {
    let trimmed = block_text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // MKV ASS/SSA block payload format:
    // ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text
    let parts: Vec<&str> = trimmed.splitn(9, ',').collect();
    if parts.len() == 9 {
        let layer = parts[1];
        let style = parts[2];
        let name = parts[3];
        let ml = parts[4];
        let mr = parts[5];
        let mv = parts[6];
        let effect = parts[7];
        let text = parts[8];
        format!(
            "Dialogue: {layer},{},{},{style},{name},{ml},{mr},{mv},{effect},{text}\n",
            format_ass_ts(start_ms),
            format_ass_ts(end_ms)
        )
    } else {
        format!(
            "Dialogue: 0,{},{},Default,,0,0,0,,{trimmed}\n",
            format_ass_ts(start_ms),
            format_ass_ts(end_ms)
        )
    }
}

// ---------------------------------------------------------------------------
// Minimal EBML Cues parser (matroska-demuxer 0.8.3 does not expose cue_points)
// ---------------------------------------------------------------------------

fn read_vint(reader: &mut PreadReader, mask_marker: bool) -> Option<(u64, u8)> {
    let mut first = [0u8; 1];
    if reader.read(&mut first).ok()? != 1 {
        return None;
    }
    let b = first[0];
    if b == 0 {
        return None;
    }
    let len = b.leading_zeros() as u8 + 1;
    if len > 8 {
        return None;
    }
    let mut val = if mask_marker {
        (b & (0xFFu8.checked_shr(len as u32).unwrap_or(0))) as u64
    } else {
        b as u64
    };
    for _ in 1..len {
        let mut next = [0u8; 1];
        if reader.read(&mut next).ok()? != 1 {
            return None;
        }
        val = (val << 8) | (next[0] as u64);
    }
    Some((val, len))
}

fn read_ebml_header(reader: &mut PreadReader) -> Option<(u32, u64, bool)> {
    let (id, _) = read_vint(reader, false)?;
    let (size, size_len) = read_vint(reader, true)?;
    let unknown_size = size_len <= 8 && size == ((1u64 << (7 * size_len)) - 1);
    Some((id as u32, size, unknown_size))
}

fn read_uint(reader: &mut PreadReader, size: u64) -> Option<u64> {
    if size == 0 || size > 8 {
        return None;
    }
    let mut buf = [0u8; 8];
    let n = size as usize;
    reader.read_exact(&mut buf[8 - n..]).ok()?;
    Some(u64::from_be_bytes(buf))
}

fn parse_mkv_cues(
    file: &Arc<File>,
    file_size: u64,
    video_track_number: u64,
    timestamp_scale_ns: u64,
) -> Vec<MkvCuePoint> {
    let mut reader = PreadReader::new(Arc::clone(file), file_size);

    // Skip EBML Header element.
    let Some((_, ebml_size, ebml_unk)) = read_ebml_header(&mut reader) else {
        return Vec::new();
    };
    if ebml_unk {
        return Vec::new();
    }
    let seg_start = reader.position().saturating_add(ebml_size);
    if reader.seek(SeekFrom::Start(seg_start)).is_err() {
        return Vec::new();
    }

    let Some((seg_id, seg_size, seg_unk)) = read_ebml_header(&mut reader) else {
        return Vec::new();
    };
    if seg_id != ID_SEGMENT {
        return Vec::new();
    }
    let seg_data_offset = reader.position();
    let seg_end = if seg_unk {
        file_size
    } else {
        seg_data_offset.saturating_add(seg_size).min(file_size)
    };

    // Scan top-level Segment elements looking for SeekHead (to jump directly to Cues) or Cues itself.
    let mut pos = seg_data_offset;
    while pos < seg_end {
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let Some((id, size, unk)) = read_ebml_header(&mut reader) else {
            break;
        };
        let payload_start = reader.position();
        if id == ID_CUES {
            let cues_end = if unk {
                seg_end
            } else {
                payload_start.saturating_add(size).min(seg_end)
            };
            return parse_cues_payload(
                &mut reader,
                payload_start,
                cues_end,
                seg_data_offset,
                video_track_number,
                timestamp_scale_ns,
            );
        } else if id == ID_SEEK_HEAD && !unk {
            let sh_end = payload_start.saturating_add(size).min(seg_end);
            if let Some(rel_cues_pos) = find_cues_in_seek_head(&mut reader, payload_start, sh_end) {
                let abs_cues = seg_data_offset.saturating_add(rel_cues_pos);
                if abs_cues < file_size && reader.seek(SeekFrom::Start(abs_cues)).is_ok() {
                    if let Some((cid, csize, cunk)) = read_ebml_header(&mut reader) {
                        if cid == ID_CUES {
                            let cp_start = reader.position();
                            let cp_end = if cunk {
                                seg_end
                            } else {
                                cp_start.saturating_add(csize).min(seg_end)
                            };
                            return parse_cues_payload(
                                &mut reader,
                                cp_start,
                                cp_end,
                                seg_data_offset,
                                video_track_number,
                                timestamp_scale_ns,
                            );
                        }
                    }
                }
            }
        } else if id == ID_CLUSTER && unk {
            // Unknown-size Cluster means we can't skip past it safely.
            break;
        }

        if unk {
            break;
        }
        let next = payload_start.saturating_add(size);
        if next <= pos {
            break;
        }
        pos = next;
    }

    Vec::new()
}

fn find_cues_in_seek_head(reader: &mut PreadReader, start: u64, end: u64) -> Option<u64> {
    let mut pos = start;
    while pos < end {
        reader.seek(SeekFrom::Start(pos)).ok()?;
        let (id, size, unk) = read_ebml_header(reader)?;
        let payload_start = reader.position();
        if unk {
            break;
        }
        let elem_end = payload_start.saturating_add(size).min(end);
        if id == ID_SEEK {
            let mut seek_id: Option<u32> = None;
            let mut seek_pos: Option<u64> = None;
            let mut inner = payload_start;
            while inner < elem_end {
                reader.seek(SeekFrom::Start(inner)).ok()?;
                let (iid, isize, iunk) = read_ebml_header(reader)?;
                let ipayload = reader.position();
                if iunk {
                    break;
                }
                if iid == ID_SEEK_ID {
                    if let Some(v) = read_uint(reader, isize) {
                        seek_id = Some(v as u32);
                    }
                } else if iid == ID_SEEK_POSITION {
                    seek_pos = read_uint(reader, isize);
                }
                let inext = ipayload.saturating_add(isize);
                if inext <= inner {
                    break;
                }
                inner = inext;
            }
            if seek_id == Some(ID_CUES) {
                if let Some(p) = seek_pos {
                    return Some(p);
                }
            }
        }
        if elem_end <= pos {
            break;
        }
        pos = elem_end;
    }
    None
}

fn parse_cues_payload(
    reader: &mut PreadReader,
    start: u64,
    end: u64,
    seg_data_offset: u64,
    video_track_number: u64,
    timestamp_scale_ns: u64,
) -> Vec<MkvCuePoint> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos < end {
        if reader.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let Some((id, size, unk)) = read_ebml_header(reader) else {
            break;
        };
        let payload_start = reader.position();
        if unk {
            break;
        }
        let elem_end = payload_start.saturating_add(size).min(end);
        if id == ID_CUE_POINT {
            let mut cue_time: Option<u64> = None;
            let mut track_positions: Vec<(u64, u64, Option<u64>)> = Vec::new();
            let mut inner = payload_start;
            while inner < elem_end {
                if reader.seek(SeekFrom::Start(inner)).is_err() {
                    break;
                }
                let Some((iid, isize, iunk)) = read_ebml_header(reader) else {
                    break;
                };
                let ipayload = reader.position();
                if iunk {
                    break;
                }
                let iend = ipayload.saturating_add(isize).min(elem_end);
                if iid == ID_CUE_TIME {
                    cue_time = read_uint(reader, isize);
                } else if iid == ID_CUE_TRACK_POSITIONS {
                    let mut ctrack: Option<u64> = None;
                    let mut ccluster: Option<u64> = None;
                    let mut crel: Option<u64> = None;
                    let mut tpos = ipayload;
                    while tpos < iend {
                        if reader.seek(SeekFrom::Start(tpos)).is_err() {
                            break;
                        }
                        let Some((tid, tsize, tunk)) = read_ebml_header(reader) else {
                            break;
                        };
                        let tpayload = reader.position();
                        if tunk {
                            break;
                        }
                        match tid {
                            ID_CUE_TRACK => ctrack = read_uint(reader, tsize),
                            ID_CUE_CLUSTER_POSITION => ccluster = read_uint(reader, tsize),
                            ID_CUE_RELATIVE_POSITION => crel = read_uint(reader, tsize),
                            _ => {}
                        }
                        let tnext = tpayload.saturating_add(tsize);
                        if tnext <= tpos {
                            break;
                        }
                        tpos = tnext;
                    }
                    if let (Some(t), Some(cl)) = (ctrack, ccluster) {
                        track_positions.push((t, cl, crel));
                    }
                }
                if iend <= inner {
                    break;
                }
                inner = iend;
            }

            if let Some(t) = cue_time {
                let time_ns = t.saturating_mul(timestamp_scale_ns);
                for (tr, rel_cluster, rel_pos) in track_positions {
                    if tr == video_track_number {
                        out.push(MkvCuePoint {
                            time_ns,
                            cluster_pos: seg_data_offset.saturating_add(rel_cluster),
                            relative_pos: rel_pos,
                        });
                    }
                }
            }
        }
        if elem_end <= pos {
            break;
        }
        pos = elem_end;
    }

    out.sort_by_key(|c| (c.time_ns, c.cluster_pos));
    out
}

// ---------------------------------------------------------------------------
// Bitstream reader (for AudioSpecificConfig & best-effort SPS VUI reorder depth)
// ---------------------------------------------------------------------------

struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn read_bit(&mut self) -> Option<u32> {
        let byte_idx = self.bit_pos / 8;
        if byte_idx >= self.data.len() {
            return None;
        }
        let bit_idx = 7 - (self.bit_pos % 8);
        self.bit_pos += 1;
        Some(((self.data[byte_idx] >> bit_idx) & 1) as u32)
    }

    fn read_bits(&mut self, count: usize) -> Option<u32> {
        let mut val = 0u32;
        for _ in 0..count {
            val = (val << 1) | self.read_bit()?;
        }
        Some(val)
    }

    fn skip_bits(&mut self, count: usize) -> Option<()> {
        let new_pos = self.bit_pos.checked_add(count)?;
        if new_pos > self.data.len() * 8 {
            return None;
        }
        self.bit_pos = new_pos;
        Some(())
    }

    fn read_ue(&mut self) -> Option<u32> {
        let mut zeros = 0usize;
        while self.read_bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        if zeros == 0 {
            return Some(0);
        }
        let rest = self.read_bits(zeros)?;
        Some((1u32 << zeros) - 1 + rest)
    }

    fn read_se(&mut self) -> Option<i32> {
        let code = self.read_ue()?;
        let val = ((code + 1) / 2) as i32;
        if code % 2 == 0 {
            Some(-val)
        } else {
            Some(val)
        }
    }
}

fn remove_emulation_prevention(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0usize;
    for &b in nal {
        if zeros >= 2 && b == 0x03 {
            zeros = 0;
            continue;
        }
        out.push(b);
        if b == 0 {
            zeros += 1;
        } else {
            zeros = 0;
        }
    }
    out
}

fn parse_sps_max_reorder_frames(sps: &[u8]) -> Option<u8> {
    if sps.len() < 4 || (sps[0] & 0x1F) != 7 {
        return None;
    }
    let rbsp = remove_emulation_prevention(&sps[1..]);
    let mut br = BitReader::new(&rbsp);
    let profile_idc = br.read_bits(8)? as u8;
    let _constraint_flags = br.read_bits(8)?;
    let _level_idc = br.read_bits(8)?;
    let _seq_param_set_id = br.read_ue()?;

    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma_format_idc = br.read_ue()?;
        if chroma_format_idc == 3 {
            let _separate_colour_plane_flag = br.read_bit()?;
        }
        let _bit_depth_luma_minus8 = br.read_ue()?;
        let _bit_depth_chroma_minus8 = br.read_ue()?;
        let _qpprime_y_zero_transform_bypass_flag = br.read_bit()?;
        let seq_scaling_matrix_present_flag = br.read_bit()?;
        if seq_scaling_matrix_present_flag == 1 {
            let count = if chroma_format_idc != 3 { 8 } else { 12 };
            for i in 0..count {
                if br.read_bit()? == 1 {
                    let list_size = if i < 6 { 16 } else { 64 };
                    let mut last_scale = 8i32;
                    let mut next_scale = 8i32;
                    for _ in 0..list_size {
                        if next_scale != 0 {
                            let delta = br.read_se()?;
                            next_scale = (last_scale + delta + 256) % 256;
                        }
                        if next_scale != 0 {
                            last_scale = next_scale;
                        }
                    }
                }
            }
        }
    }

    let _log2_max_frame_num_minus4 = br.read_ue()?;
    let pic_order_cnt_type = br.read_ue()?;
    if pic_order_cnt_type == 0 {
        let _log2_max_pic_order_cnt_lsb_minus4 = br.read_ue()?;
    } else if pic_order_cnt_type == 1 {
        let _delta_pic_order_always_zero_flag = br.read_bit()?;
        let _offset_for_non_ref_pic = br.read_se()?;
        let _offset_for_top_to_bottom_field = br.read_se()?;
        let num_ref = br.read_ue()?;
        for _ in 0..num_ref {
            let _ = br.read_se()?;
        }
    }
    let _max_num_ref_frames = br.read_ue()?;
    let _gaps = br.read_bit()?;
    let _pic_width_in_mbs_minus1 = br.read_ue()?;
    let _pic_height_in_map_units_minus1 = br.read_ue()?;
    let frame_mbs_only_flag = br.read_bit()?;
    if frame_mbs_only_flag == 0 {
        let _mb_adaptive_frame_field_flag = br.read_bit()?;
    }
    let _direct_8x8_inference_flag = br.read_bit()?;
    let frame_cropping_flag = br.read_bit()?;
    if frame_cropping_flag == 1 {
        let _ = br.read_ue()?;
        let _ = br.read_ue()?;
        let _ = br.read_ue()?;
        let _ = br.read_ue()?;
    }
    let vui_present = br.read_bit()?;
    if vui_present != 1 {
        return None;
    }

    // Parse VUI parameters up to bitstream_restriction_flag -> max_num_reorder_frames.
    if br.read_bit()? == 1 {
        let aspect_ratio_idc = br.read_bits(8)?;
        if aspect_ratio_idc == 255 {
            br.skip_bits(32)?;
        }
    }
    if br.read_bit()? == 1 {
        let _overscan_appropriate = br.read_bit()?;
    }
    if br.read_bit()? == 1 {
        br.skip_bits(4)?;
        if br.read_bit()? == 1 {
            br.skip_bits(24)?;
        }
    }
    if br.read_bit()? == 1 {
        let _ = br.read_ue()?;
        let _ = br.read_ue()?;
    }
    if br.read_bit()? == 1 {
        br.skip_bits(65)?;
    }
    let nal_hrd_present = br.read_bit()?;
    if nal_hrd_present == 1 {
        skip_hrd_params(&mut br)?;
    }
    let vcl_hrd_present = br.read_bit()?;
    if vcl_hrd_present == 1 {
        skip_hrd_params(&mut br)?;
    }
    if nal_hrd_present == 1 || vcl_hrd_present == 1 {
        let _low_delay_hrd_flag = br.read_bit()?;
    }
    let _pic_struct_present_flag = br.read_bit()?;
    let bitstream_restriction_flag = br.read_bit()?;
    if bitstream_restriction_flag != 1 {
        return None;
    }
    let _motion_vectors_over_pic_boundaries_flag = br.read_bit()?;
    let _max_bytes_per_pic_denom = br.read_ue()?;
    let _max_bits_per_mb_denom = br.read_ue()?;
    let _log2_max_mv_length_horizontal = br.read_ue()?;
    let _log2_max_mv_length_vertical = br.read_ue()?;
    let max_num_reorder_frames = br.read_ue()?;
    Some(max_num_reorder_frames.min(u8::MAX as u32) as u8)
}

fn skip_hrd_params(br: &mut BitReader<'_>) -> Option<()> {
    let cpb_cnt_minus1 = br.read_ue()?;
    br.skip_bits(8)?;
    for _ in 0..=cpb_cnt_minus1 {
        let _ = br.read_ue()?;
        let _ = br.read_ue()?;
        let _ = br.read_bit()?;
    }
    br.skip_bits(20)?;
    Some(())
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    // --- Synthetic EBML builder helpers for self-contained MKV unit tests ---

    fn ebml_id(id: u32) -> Vec<u8> {
        let bytes = id.to_be_bytes();
        let first_nz = bytes.iter().position(|&b| b != 0).unwrap_or(3);
        bytes[first_nz..].to_vec()
    }

    fn ebml_size(size: u64) -> Vec<u8> {
        if size < 0x7F {
            vec![0x80 | (size as u8)]
        } else if size < 0x3FFF {
            vec![0x40 | ((size >> 8) as u8), size as u8]
        } else if size < 0x1F_FFFF {
            vec![
                0x20 | ((size >> 16) as u8),
                (size >> 8) as u8,
                size as u8,
            ]
        } else {
            vec![
                0x10 | ((size >> 24) as u8),
                (size >> 16) as u8,
                (size >> 8) as u8,
                size as u8,
            ]
        }
    }

    fn ebml_elem(id: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = ebml_id(id);
        out.extend_from_slice(&ebml_size(payload.len() as u64));
        out.extend_from_slice(payload);
        out
    }

    fn ebml_uint(id: u32, val: u64) -> Vec<u8> {
        let bytes = val.to_be_bytes();
        let first_nz = bytes.iter().position(|&b| b != 0).unwrap_or(7);
        ebml_elem(id, &bytes[first_nz..])
    }

    fn ebml_str(id: u32, s: &str) -> Vec<u8> {
        ebml_elem(id, s.as_bytes())
    }

    fn ebml_float64(id: u32, val: f64) -> Vec<u8> {
        ebml_elem(id, &val.to_be_bytes())
    }

    fn make_avcc(profile_idc: u8, level_idc: u8, length_size_minus_one: u8) -> Vec<u8> {
        let sps = [0x67, profile_idc, 0x00, level_idc];
        let pps = [0x68, 0xCE, 0x3C, 0x80];
        let mut out = vec![
            1,
            profile_idc,
            0x00,
            level_idc,
            0xFC | (length_size_minus_one & 0x03),
            0xE1, // 1 SPS
        ];
        out.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        out.extend_from_slice(&sps);
        out.push(1); // 1 PPS
        out.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        out.extend_from_slice(&pps);
        out
    }

    fn make_aac_asc(aot: u8, freq_idx: u8, channels: u8) -> Vec<u8> {
        let b0 = (aot << 3) | (freq_idx >> 1);
        let b1 = ((freq_idx & 1) << 7) | (channels << 3);
        vec![b0, b1]
    }

    fn make_video_track(track_num: u64, codec_id: &str, codec_private: &[u8], hs: Option<&[u8]>) -> Vec<u8> {
        let mut video = Vec::new();
        video.extend_from_slice(&ebml_uint(0xB0, 1280)); // PixelWidth
        video.extend_from_slice(&ebml_uint(0xBA, 720)); // PixelHeight

        let mut te = Vec::new();
        te.extend_from_slice(&ebml_uint(0xD7, track_num)); // TrackNumber
        te.extend_from_slice(&ebml_uint(0x73C5, track_num * 100)); // TrackUID
        te.extend_from_slice(&ebml_uint(0x83, 1)); // TrackType = Video
        te.extend_from_slice(&ebml_str(0x86, codec_id)); // CodecID
        te.extend_from_slice(&ebml_elem(0x63A2, codec_private)); // CodecPrivate
        te.extend_from_slice(&ebml_elem(0xE0, &video)); // Video
        if let Some(prefix) = hs {
            let mut comp = Vec::new();
            comp.extend_from_slice(&ebml_uint(0x4254, 3)); // ContentCompAlgo = Header Stripping (3)
            comp.extend_from_slice(&ebml_elem(0x4255, prefix)); // ContentCompSettings
            let ce = ebml_elem(0x5034, &comp); // ContentCompression
            let enc = ebml_elem(0x6240, &ce); // ContentEncoding
            te.extend_from_slice(&ebml_elem(0x6D80, &enc)); // ContentEncodings
        }
        ebml_elem(0xAE, &te)
    }

    fn make_audio_track(track_num: u64, codec_id: &str, codec_private: Option<&[u8]>) -> Vec<u8> {
        let mut audio = Vec::new();
        audio.extend_from_slice(&ebml_float64(0xB5, 48_000.0)); // SamplingFrequency
        audio.extend_from_slice(&ebml_uint(0x9F, 2)); // Channels

        let mut te = Vec::new();
        te.extend_from_slice(&ebml_uint(0xD7, track_num)); // TrackNumber
        te.extend_from_slice(&ebml_uint(0x73C5, track_num * 100)); // TrackUID
        te.extend_from_slice(&ebml_uint(0x83, 2)); // TrackType = Audio
        te.extend_from_slice(&ebml_str(0x86, codec_id)); // CodecID
        if let Some(cp) = codec_private {
            te.extend_from_slice(&ebml_elem(0x63A2, cp)); // CodecPrivate
        }
        te.extend_from_slice(&ebml_elem(0xE1, &audio)); // Audio
        ebml_elem(0xAE, &te)
    }

    fn make_subtitle_track(track_num: u64, codec_id: &str, lang: &str) -> Vec<u8> {
        let mut te = Vec::new();
        te.extend_from_slice(&ebml_uint(0xD7, track_num)); // TrackNumber
        te.extend_from_slice(&ebml_uint(0x73C5, track_num * 100)); // TrackUID
        te.extend_from_slice(&ebml_uint(0x83, 17)); // TrackType = Subtitle
        te.extend_from_slice(&ebml_str(0x22B59C, lang)); // Language
        te.extend_from_slice(&ebml_str(0x86, codec_id)); // CodecID
        ebml_elem(0xAE, &te)
    }

    fn make_simple_block(track_num: u8, rel_ts: i16, keyframe: bool, payload: &[u8]) -> Vec<u8> {
        let mut data = Vec::with_capacity(4 + payload.len());
        data.push(0x80 | track_num);
        data.extend_from_slice(&rel_ts.to_be_bytes());
        data.push(if keyframe { 0x80 } else { 0x00 });
        data.extend_from_slice(payload);
        ebml_elem(0xA3, &data)
    }

    fn build_mkv(tracks_payload: &[u8], cluster_blocks: &[Vec<u8>], with_cues: bool) -> Vec<u8> {
        // EBML Header
        let mut header = Vec::new();
        header.extend_from_slice(&ebml_uint(0x4286, 1)); // EBMLVersion
        header.extend_from_slice(&ebml_uint(0x42F7, 1)); // EBMLReadVersion
        header.extend_from_slice(&ebml_uint(0x42F2, 4)); // EBMLMaxIDLength
        header.extend_from_slice(&ebml_uint(0x42F3, 8)); // EBMLMaxSizeLength
        header.extend_from_slice(&ebml_str(0x4282, "matroska")); // DocType
        header.extend_from_slice(&ebml_uint(0x4287, 4)); // DocTypeVersion
        header.extend_from_slice(&ebml_uint(0x4285, 2)); // DocTypeReadVersion
        let ebml_hdr = ebml_elem(0x1A45_DFA3, &header);

        // Info
        let mut info = Vec::new();
        info.extend_from_slice(&ebml_uint(0x2AD7B1, 1_000_000)); // TimestampScale = 1ms
        info.extend_from_slice(&ebml_float64(0x4489, 10_000.0)); // Duration = 10s
        info.extend_from_slice(&ebml_str(0x4D80, "vid2local-test")); // MuxingApp
        info.extend_from_slice(&ebml_str(0x5741, "vid2local-test")); // WritingApp
        let info_elem = ebml_elem(0x1549_A966, &info);

        // Tracks
        let tracks_elem = ebml_elem(0x1654_AE6B, tracks_payload);

        // Cluster
        let mut cluster_body = ebml_uint(0xE7, 0); // Cluster Timestamp = 0
        for b in cluster_blocks {
            cluster_body.extend_from_slice(b);
        }
        let cluster_elem = ebml_elem(ID_CLUSTER, &cluster_body);

        // Segment body
        let mut seg_body = Vec::new();
        seg_body.extend_from_slice(&info_elem);
        seg_body.extend_from_slice(&tracks_elem);
        let cluster_rel_offset = seg_body.len() as u64;
        seg_body.extend_from_slice(&cluster_elem);

        if with_cues {
            let mut tp = Vec::new();
            tp.extend_from_slice(&ebml_uint(ID_CUE_TRACK, 1));
            tp.extend_from_slice(&ebml_uint(ID_CUE_CLUSTER_POSITION, cluster_rel_offset));
            let mut cp = Vec::new();
            cp.extend_from_slice(&ebml_uint(ID_CUE_TIME, 0));
            cp.extend_from_slice(&ebml_elem(ID_CUE_TRACK_POSITIONS, &tp));
            let cues = ebml_elem(ID_CUES, &ebml_elem(ID_CUE_POINT, &cp));
            seg_body.extend_from_slice(&cues);
        }

        let seg_elem = ebml_elem(ID_SEGMENT, &seg_body);
        let mut file = ebml_hdr;
        file.extend_from_slice(&seg_elem);
        file
    }

    fn write_temp_mkv(bytes: &[u8]) -> (NamedTempFile, Arc<File>, u64) {
        let mut tmp = NamedTempFile::new().expect("create temp mkv");
        tmp.write_all(bytes).expect("write temp mkv");
        tmp.flush().expect("flush temp mkv");
        let file = Arc::new(tmp.reopen().expect("reopen temp mkv"));
        let size = bytes.len() as u64;
        (tmp, file, size)
    }

    #[test]
    fn detects_ebml_magic() {
        assert!(is_ebml_magic(&[0x1A, 0x45, 0xDF, 0xA3, 0x01]));
        assert!(!is_ebml_magic(&[0x00, 0x00, 0x00, 0x18]));
        assert!(!is_ebml_magic(&[0x1A, 0x45]));
    }

    #[test]
    fn avcc_accepts_valid_length_sizes_and_rejects_two() {
        for (lsm1, expected) in [(0u8, 1u8), (1, 2), (3, 4)] {
            let avcc = make_avcc(100, 41, lsm1);
            let parsed = parse_avcc(&avcc).expect("valid lengthSizeMinusOne");
            assert_eq!(parsed.profile_idc, 100);
            assert_eq!(parsed.level_idc, 41);
            assert_eq!(parsed.nal_length_size, expected);
            assert_eq!(parsed.sps_list.len(), 1);
            assert_eq!(parsed.pps_list.len(), 1);
        }

        let bad = make_avcc(100, 41, 2);
        let err = parse_avcc(&bad).expect_err("lengthSizeMinusOne=2 must fail");
        assert_eq!(err.code, ErrorCode::ErrMediaMkvParseFailed.as_str());

        let trunc = &bad[..4];
        let err2 = parse_avcc(trunc).expect_err("truncated AVCC must fail");
        assert_eq!(err2.code, ErrorCode::ErrMediaMkvParseFailed.as_str());
    }

    #[test]
    fn corrupt_ebml_returns_parse_failed() {
        let mut garbage = EBML_MAGIC.to_vec();
        garbage.extend_from_slice(&[0xFF, 0xFE, 0xFD, 0xFC, 0x00, 0x01]);
        let (_tmp, file, size) = write_temp_mkv(&garbage);
        let err = inspect_mkv(file, size).expect_err("corrupt EBML must fail");
        assert_eq!(err.code, ErrorCode::ErrMediaMkvParseFailed.as_str());
    }

    #[test]
    fn missing_cues_is_non_fatal_warning_not_error() {
        let avcc = make_avcc(77, 40, 3);
        let mut tracks = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc, None);
        tracks.extend_from_slice(&make_audio_track(2, "A_AAC", Some(&make_aac_asc(2, 3, 2))));
        let block = make_simple_block(1, 0, true, &[0x00, 0x00, 0x00, 0x02, 0x65, 0x88]);
        let mkv_bytes = build_mkv(&tracks, &[block], false);
        let (_tmp, file, size) = write_temp_mkv(&mkv_bytes);

        let meta = inspect_mkv(file, size).expect("missing cues should not fail inspect_mkv");
        assert!(meta.cues.is_empty());
        assert!(meta
            .warnings
            .iter()
            .any(|w| w.code == ErrorCode::ErrMediaMkvNoCues.as_str()));
        assert_eq!(meta.video.profile_idc, 77);
        assert_eq!(meta.audio.as_ref().unwrap().codec, MkvAudioCodec::AacLc);
    }

    #[test]
    fn parses_cues_and_applies_header_stripping_on_packet_read() {
        let avcc = make_avcc(100, 41, 3);
        let hs_prefix = [0x00, 0x00, 0x00];
        let mut tracks = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc, Some(&hs_prefix));
        tracks.extend_from_slice(&make_audio_track(2, "A_MPEG/L3", None));
        let v_block = make_simple_block(1, 0, true, &[0x02, 0x65, 0x88]);
        let a_block = make_simple_block(2, 20, true, &[0xFF, 0xFB, 0x90, 0x00]);
        let mkv_bytes = build_mkv(&tracks, &[v_block, a_block], true);
        let (_tmp, file, size) = write_temp_mkv(&mkv_bytes);

        let meta = inspect_mkv(Arc::clone(&file), size).expect("inspect should succeed");
        assert_eq!(meta.cues.len(), 1);
        assert_eq!(meta.cues[0].time_ns, 0);
        assert_eq!(
            meta.video.header_stripping.as_ref().unwrap().prefix,
            hs_prefix
        );

        let packets = read_packets_from_cue(file, size, &meta, Some(&meta.cues[0]), None)
            .expect("packet read should succeed");
        assert_eq!(packets.len(), 2);
        assert!(packets[0].is_video);
        assert!(packets[0].is_keyframe);
        assert_eq!(packets[0].data, vec![0x00, 0x00, 0x00, 0x02, 0x65, 0x88]);
        assert!(!packets[1].is_video);
        assert_eq!(packets[1].pts_ms, 20);
        assert_eq!(packets[1].pts_90k, 1_800);
    }

    #[test]
    fn video_allowlist_rejects_hi10p_and_high_level_and_warns_l42() {
        for bad_profile in [110u8, 122, 244] {
            let avcc = make_avcc(bad_profile, 41, 3);
            let tracks = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc, None);
            let mkv_bytes = build_mkv(&tracks, &[], true);
            let (_tmp, file, size) = write_temp_mkv(&mkv_bytes);
            let err = inspect_mkv(file, size).expect_err("disallowed profile must fail");
            assert_eq!(err.code, ErrorCode::ErrMediaVideoCodecUnsupported.as_str());
        }

        let avcc_l50 = make_avcc(100, 50, 3);
        let tracks_l50 = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc_l50, None);
        let mkv_l50 = build_mkv(&tracks_l50, &[], true);
        let (_tmp, file, size) = write_temp_mkv(&mkv_l50);
        let err = inspect_mkv(file, size).expect_err("L5.0 must fail");
        assert_eq!(err.code, ErrorCode::ErrMediaVideoCodecUnsupported.as_str());

        let avcc_l42 = make_avcc(100, 42, 3);
        let tracks_l42 = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc_l42, None);
        let mkv_l42 = build_mkv(&tracks_l42, &[], true);
        let (_tmp, file, size) = write_temp_mkv(&mkv_l42);
        let meta = inspect_mkv(file, size).expect("L4.2 should be allowed with warning");
        assert!(meta
            .warnings
            .iter()
            .any(|w| w.code == WarnCode::WarnMediaHighProfileOrFps.as_str()));
    }

    #[test]
    fn audio_priority_aac_over_mp3_over_ac3_and_rejects_unsupported_only() {
        let avcc = make_avcc(100, 40, 3);

        // AC-3 + MP3 + AAC-LC -> picks AAC-LC, no probe warning
        let mut t1 = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc, None);
        t1.extend_from_slice(&make_audio_track(2, "A_AC3", None));
        t1.extend_from_slice(&make_audio_track(3, "A_MPEG/L3", None));
        t1.extend_from_slice(&make_audio_track(4, "A_AAC", Some(&make_aac_asc(2, 3, 2))));
        let (_tmp1, f1, s1) = write_temp_mkv(&build_mkv(&t1, &[], true));
        let m1 = inspect_mkv(f1, s1).expect("inspect t1");
        assert_eq!(m1.audio.as_ref().unwrap().codec, MkvAudioCodec::AacLc);
        assert!(!m1.needs_ac3_check);

        // AC-3 + MP3 -> picks MP3, no probe warning
        let mut t2 = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc, None);
        t2.extend_from_slice(&make_audio_track(2, "A_AC3", None));
        t2.extend_from_slice(&make_audio_track(3, "A_MPEG/L3", None));
        let (_tmp2, f2, s2) = write_temp_mkv(&build_mkv(&t2, &[], true));
        let m2 = inspect_mkv(f2, s2).expect("inspect t2");
        assert_eq!(m2.audio.as_ref().unwrap().codec, MkvAudioCodec::Mp3);
        assert!(!m2.needs_ac3_check);

        // AC-3 only -> marks needs_ac3_check + WARN_PENDING_CAPABILITY_PROBE
        let mut t3 = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc, None);
        t3.extend_from_slice(&make_audio_track(2, "A_AC3", None));
        let (_tmp3, f3, s3) = write_temp_mkv(&build_mkv(&t3, &[], true));
        let m3 = inspect_mkv(f3, s3).expect("inspect t3");
        assert_eq!(m3.audio.as_ref().unwrap().codec, MkvAudioCodec::Ac3);
        assert!(m3.needs_ac3_check);
        assert!(m3
            .warnings
            .iter()
            .any(|w| w.code == WarnCode::WarnPendingCapabilityProbe.as_str()));

        // HE-AAC (AOT=5) or Opus/DTS only -> ERR_MEDIA_AUDIO_CODEC_UNSUPPORTED
        let mut t4 = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc, None);
        t4.extend_from_slice(&make_audio_track(2, "A_AAC", Some(&make_aac_asc(5, 3, 2))));
        t4.extend_from_slice(&make_audio_track(3, "A_OPUS", None));
        t4.extend_from_slice(&make_audio_track(4, "A_DTS", None));
        let (_tmp4, f4, s4) = write_temp_mkv(&build_mkv(&t4, &[], true));
        let err = inspect_mkv(f4, s4).expect_err("unsupported audio only must fail");
        assert_eq!(err.code, ErrorCode::ErrMediaAudioCodecUnsupported.as_str());
    }

    #[test]
    fn subtitle_detection_prefers_spanish_text_and_warns_image_formats() {
        let avcc = make_avcc(100, 40, 3);
        let mut tracks = make_video_track(1, "V_MPEG4/ISO/AVC", &avcc, None);
        tracks.extend_from_slice(&make_subtitle_track(2, "S_HDMV/PGS", "eng"));
        tracks.extend_from_slice(&make_subtitle_track(3, "S_VOBSUB", "spa"));
        tracks.extend_from_slice(&make_subtitle_track(4, "S_TEXT/UTF8", "eng"));
        tracks.extend_from_slice(&make_subtitle_track(5, "S_TEXT/ASS", "spa"));

        let (_tmp, file, size) = write_temp_mkv(&build_mkv(&tracks, &[], true));
        let meta = inspect_mkv(file, size).expect("inspect with mixed subtitles");

        let sub = meta.embedded_subtitle.expect("should select Spanish ASS");
        assert_eq!(sub.track_number, 5);
        assert_eq!(sub.codec_id, "S_TEXT/ASS");
        assert_eq!(sub.language.as_deref(), Some("spa"));

        let img_warnings = meta
            .warnings
            .iter()
            .filter(|w| w.code == ErrorCode::ErrSubImageFormatUnsupported.as_str())
            .count();
        assert_eq!(img_warnings, 2);
    }

    #[test]
    fn pread_reader_supports_seek_and_bounded_reads() {
        let data: Vec<u8> = (0u8..=255).cycle().take(300_000).collect();
        let (_tmp, file, size) = write_temp_mkv(&data);
        let mut r = PreadReader::new(file, size);

        let mut head = [0u8; 16];
        r.read_exact(&mut head).expect("read head");
        assert_eq!(&head, &data[..16]);

        r.seek(SeekFrom::Start(270_000)).expect("seek past 256KB");
        let mut mid = [0u8; 32];
        r.read_exact(&mut mid).expect("read mid");
        assert_eq!(&mid, &data[270_000..270_032]);

        r.seek(SeekFrom::End(-10)).expect("seek near end");
        let mut tail = [0u8; 10];
        r.read_exact(&mut tail).expect("read tail");
        assert_eq!(&tail, &data[data.len() - 10..]);
    }
}

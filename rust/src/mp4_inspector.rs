use std::fs::File;
use std::os::unix::fs::FileExt;

use crate::types::{
    ErrorCode, ErrorDto, MediaInspection, Mp4Tx3gTrackInfo, WarnCode, WarningDto, MAX_MOOV_BYTES,
    MAX_SUBTITLE_BYTES,
};

const AVI_MAGIC_RIFF: &[u8; 4] = b"RIFF";
const AVI_MAGIC_AVI: &[u8; 4] = b"AVI ";
const FLV_MAGIC: &[u8; 3] = b"FLV";
const ASF_WMV_MAGIC: [u8; 16] = [
    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const EBML_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

const HIGH_BITRATE_WARN_BPS: f64 = 20_000_000.0;
const HIGH_FPS_WARN_THRESHOLD: f64 = 59.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VideoCodecKind {
    H264 { profile_idc: u8, level_idc: u8 },
    Hevc,
    Vp9,
}

impl VideoCodecKind {
    fn summary(self) -> String {
        match self {
            Self::H264 {
                profile_idc,
                level_idc,
            } => {
                let profile = match profile_idc {
                    66 => "Baseline",
                    77 => "Main",
                    100 => "High",
                    _ => "Unknown",
                };
                format!(
                    "H.264 {} L{}.{}",
                    profile,
                    level_idc / 10,
                    level_idc % 10
                )
            }
            Self::Hevc => "HEVC".to_string(),
            Self::Vp9 => "VP9".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioCodecKind {
    AacLc,
    Mp3,
    Ac3,
    Eac3,
    Incompatible(&'static str),
}

impl AudioCodecKind {
    fn priority_rank(self) -> Option<u8> {
        match self {
            Self::AacLc => Some(1),
            Self::Mp3 => Some(2),
            Self::Ac3 | Self::Eac3 => Some(3),
            Self::Incompatible(_) => None,
        }
    }

    fn summary(self) -> &'static str {
        match self {
            Self::AacLc => "AAC-LC",
            Self::Mp3 => "MP3",
            Self::Ac3 => "AC-3",
            Self::Eac3 => "E-AC-3",
            Self::Incompatible(label) => label,
        }
    }
}

#[derive(Debug, Clone)]
struct VideoTrackInfo {
    codec: VideoCodecKind,
    duration_s: f64,
    nominal_fps: f64,
    is_vfr: bool,
}

#[derive(Debug, Clone)]
struct AudioTrackInfo {
    track_id: u32,
    codec: AudioCodecKind,
}

#[derive(Debug, Default)]
struct ParsedMoov {
    mvhd_duration_s: f64,
    video_tracks: Vec<VideoTrackInfo>,
    audio_tracks: Vec<AudioTrackInfo>,
    tx3g_tracks: Vec<Mp4Tx3gTrackInfo>,
}

#[derive(Debug, Clone, Copy)]
struct BoxRef<'a> {
    box_type: [u8; 4],
    payload: &'a [u8],
}

struct BoxIter<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> BoxIter<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, offset: 0 }
    }
}

impl<'a> Iterator for BoxIter<'a> {
    type Item = Result<BoxRef<'a>, (ErrorCode, String)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.offset >= self.data.len() {
            return None;
        }
        let rem = self.data.len() - self.offset;
        if rem < 8 {
            return Some(Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                format!("Truncated MP4 box header at offset {}", self.offset),
            )));
        }

        let size_u32 = u32::from_be_bytes([
            self.data[self.offset],
            self.data[self.offset + 1],
            self.data[self.offset + 2],
            self.data[self.offset + 3],
        ]);
        let box_type = [
            self.data[self.offset + 4],
            self.data[self.offset + 5],
            self.data[self.offset + 6],
            self.data[self.offset + 7],
        ];

        let (header_len, total_len) = if size_u32 == 0 {
            (8usize, rem)
        } else if size_u32 == 1 {
            if rem < 16 {
                return Some(Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    format!(
                        "Truncated largesize header for box '{}' at offset {}",
                        box_name(&box_type),
                        self.offset
                    ),
                )));
            }
            let large = u64::from_be_bytes([
                self.data[self.offset + 8],
                self.data[self.offset + 9],
                self.data[self.offset + 10],
                self.data[self.offset + 11],
                self.data[self.offset + 12],
                self.data[self.offset + 13],
                self.data[self.offset + 14],
                self.data[self.offset + 15],
            ]);
            if large < 16 {
                return Some(Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    format!(
                        "Invalid largesize {} for box '{}'",
                        large,
                        box_name(&box_type)
                    ),
                )));
            }
            let total = match usize::try_from(large) {
                Ok(v) if v <= rem => v,
                _ => {
                    return Some(Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        format!(
                            "Box '{}' largesize {} exceeds parent bounds ({})",
                            box_name(&box_type),
                            large,
                            rem
                        ),
                    )));
                }
            };
            (16usize, total)
        } else {
            let total = size_u32 as usize;
            if total < 8 || total > rem {
                return Some(Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    format!(
                        "Invalid size {} for box '{}' (remaining {})",
                        total,
                        box_name(&box_type),
                        rem
                    ),
                )));
            }
            (8usize, total)
        };

        let payload_start = match self.offset.checked_add(header_len) {
            Some(v) => v,
            None => {
                return Some(Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "Box payload offset overflow".to_string(),
                )));
            }
        };
        let box_end = match self.offset.checked_add(total_len) {
            Some(v) if v <= self.data.len() => v,
            _ => {
                return Some(Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "Box end offset overflow".to_string(),
                )));
            }
        };

        self.offset = box_end;
        Some(Ok(BoxRef {
            box_type,
            payload: &self.data[payload_start..box_end],
        }))
    }
}

fn box_name(b: &[u8; 4]) -> String {
    b.iter()
        .map(|&c| {
            if c.is_ascii_graphic() || c == b' ' {
                c as char
            } else {
                '?'
            }
        })
        .collect()
}

fn read_exact_at(file: &File, mut offset: u64, buf: &mut [u8]) -> Result<(), (ErrorCode, String)> {
    let mut done = 0usize;
    while done < buf.len() {
        let n = file.read_at(&mut buf[done..], offset).map_err(|e| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                format!("read_at failed at offset {}: {}", offset, e),
            )
        })?;
        if n == 0 {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                format!("Unexpected EOF at offset {}", offset),
            ));
        }
        offset = offset.checked_add(n as u64).ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "File offset overflow while reading".to_string(),
            )
        })?;
        done += n;
    }
    Ok(())
}

fn check_magic_container(file: &File, file_size: u64) -> Result<(), (ErrorCode, String)> {
    let sample_len = usize::try_from(file_size.min(16)).unwrap_or(16);
    if sample_len == 0 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Empty media file".to_string(),
        ));
    }
    let mut magic = [0u8; 16];
    read_exact_at(file, 0, &mut magic[..sample_len])?;

    if sample_len >= 12 && &magic[0..4] == AVI_MAGIC_RIFF && &magic[8..12] == AVI_MAGIC_AVI {
        return Err((
            ErrorCode::ErrMediaContainerUnsupported,
            "AVI container is unsupported".to_string(),
        ));
    }
    if sample_len >= 16 && magic == ASF_WMV_MAGIC {
        return Err((
            ErrorCode::ErrMediaContainerUnsupported,
            "WMV/ASF container is unsupported".to_string(),
        ));
    }
    if sample_len >= 3 && &magic[0..3] == FLV_MAGIC {
        return Err((
            ErrorCode::ErrMediaContainerUnsupported,
            "FLV container is unsupported".to_string(),
        ));
    }
    if sample_len >= 4 && magic[0..4] == EBML_MAGIC {
        return Err((
            ErrorCode::ErrMediaContainerUnsupported,
            "Matroska/WebM container is unsupported".to_string(),
        ));
    }
    Ok(())
}

fn read_top_box_header(
    file: &File,
    offset: u64,
    file_size: u64,
) -> Result<(u64, u64, [u8; 4]), (ErrorCode, String)> {
    let rem = file_size.checked_sub(offset).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "Box offset past EOF".to_string(),
        )
    })?;
    if rem < 8 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("Truncated top-level box header at offset {}", offset),
        ));
    }

    let mut hdr = [0u8; 8];
    read_exact_at(file, offset, &mut hdr)?;
    let size_u32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];

    if size_u32 == 0 {
        return Ok((8, rem, box_type));
    }
    if size_u32 == 1 {
        if rem < 16 {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                format!(
                    "Truncated largesize header for top-level box '{}'",
                    box_name(&box_type)
                ),
            ));
        }
        let mut ext = [0u8; 8];
        read_exact_at(file, offset + 8, &mut ext)?;
        let large = u64::from_be_bytes(ext);
        if large < 16 || large > rem {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                format!(
                    "Invalid largesize {} for top-level box '{}' (remaining {})",
                    large,
                    box_name(&box_type),
                    rem
                ),
            ));
        }
        return Ok((16, large, box_type));
    }

    let total = u64::from(size_u32);
    if total < 8 || total > rem {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!(
                "Invalid size {} for top-level box '{}' (remaining {})",
                total,
                box_name(&box_type),
                rem
            ),
        ));
    }
    Ok((8, total, box_type))
}

fn scan_file_meta_for_iloc(
    file: &File,
    mut offset: u64,
    end: u64,
) -> Result<(), (ErrorCode, String)> {
    // `meta` is normally a FullBox (4-byte version+flags). Skip it if present.
    let rem = end.saturating_sub(offset);
    if rem < 4 {
        return Ok(());
    }
    offset = offset.checked_add(4).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "meta offset overflow".to_string(),
        )
    })?;
    while offset < end {
        let (hdr_len, total_len, box_type) = match read_top_box_header(file, offset, end) {
            Ok(v) => v,
            Err(_) => {
                // Non-FullBox QuickTime meta edge case; stop cleanly without rejecting valid files.
                return Ok(());
            }
        };
        if &box_type == b"iloc" {
            return Err((
                ErrorCode::ErrMediaContainerUnsupported,
                "MP4 contains unsupported 'iloc' box in meta".to_string(),
            ));
        }
        if hdr_len == 0 || total_len < hdr_len {
            break;
        }
        offset = offset.checked_add(total_len).ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "meta child offset overflow".to_string(),
            )
        })?;
    }
    Ok(())
}

fn check_ftyp_brand(file: &File, payload_start: u64, payload_len: u64) -> Result<(), (ErrorCode, String)> {
    if payload_len < 4 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated ftyp box".to_string(),
        ));
    }
    let mut major = [0u8; 4];
    read_exact_at(file, payload_start, &mut major)?;
    match &major {
        b"avi " | b"AVI " | b"wmv " | b"WMV " | b"flv " | b"FLV " | b"webm" | b"matr" => {
            Err((
                ErrorCode::ErrMediaContainerUnsupported,
                format!("Unsupported container brand '{}'", box_name(&major)),
            ))
        }
        _ => Ok(()),
    }
}

pub fn inspect_mp4(
    file: &File,
    file_size: u64,
    _file_name: &str,
) -> Result<MediaInspection, (ErrorCode, String)> {
    check_magic_container(file, file_size)?;

    let mut ftyp: Option<(u64, u64)> = None;
    let mut moov: Option<(u64, u64, u64)> = None; // (start, header_len, total_len)
    let mut mdat: Option<(u64, u64, u64)> = None; // (start, header_len, total_len)

    let mut offset = 0u64;
    while offset < file_size {
        let (hdr_len, total_len, box_type) = read_top_box_header(file, offset, file_size)?;
        let box_end = offset.checked_add(total_len).ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "Top-level box end overflow".to_string(),
            )
        })?;
        match &box_type {
            b"ftyp" => {
                check_ftyp_brand(file, offset + hdr_len, total_len - hdr_len)?;
                if ftyp.is_none() {
                    ftyp = Some((offset, total_len));
                }
            }
            b"moof" => {
                return Err((
                    ErrorCode::ErrMediaContainerUnsupported,
                    "Fragmented MP4 ('moof') is unsupported".to_string(),
                ));
            }
            b"moov" => {
                if moov.is_some() {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Duplicate top-level 'moov' box".to_string(),
                    ));
                }
                // Enforce 32 MB limit BEFORE reading moov into RAM.
                if total_len > MAX_MOOV_BYTES {
                    return Err((
                        ErrorCode::ErrMediaMp4MoovTooLarge,
                        format!(
                            "moov size {} bytes exceeds maximum {} bytes",
                            total_len, MAX_MOOV_BYTES
                        ),
                    ));
                }
                moov = Some((offset, hdr_len, total_len));
            }
            b"mdat" => {
                if mdat.is_some() {
                    return Err((
                        ErrorCode::ErrMediaContainerUnsupported,
                        "Multiple 'mdat' boxes are unsupported".to_string(),
                    ));
                }
                mdat = Some((offset, hdr_len, total_len));
            }
            b"meta" => {
                scan_file_meta_for_iloc(file, offset + hdr_len, box_end)?;
            }
            // Skip free / skip / uuid / other top-level boxes by offset without reading payload.
            _ => {}
        }
        offset = box_end;
    }

    let (ftyp_start, ftyp_len) = ftyp.ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "Missing top-level 'ftyp' box".to_string(),
        )
    })?;
    let (moov_start, moov_hdr_len, moov_len) = moov.ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "Missing top-level 'moov' box".to_string(),
        )
    })?;
    let (mdat_start, mdat_header_len, mdat_total_len) = mdat.ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "Missing top-level 'mdat' box".to_string(),
        )
    })?;

    let mdat_payload_start = mdat_start.checked_add(mdat_header_len).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "mdat payload start overflow".to_string(),
        )
    })?;
    let mdat_payload_end = mdat_start.checked_add(mdat_total_len).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "mdat payload end overflow".to_string(),
        )
    })?;
    let mdat_payload_len = mdat_payload_end.checked_sub(mdat_payload_start).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "mdat payload length underflow".to_string(),
        )
    })?;

    // Read moov (guaranteed <= MAX_MOOV_BYTES) and release raw_moov immediately after parsing.
    let moov_len_usize = usize::try_from(moov_len).map_err(|_| {
        (
            ErrorCode::ErrMediaMp4MoovTooLarge,
            "moov size does not fit in usize".to_string(),
        )
    })?;
    let moov_hdr_usize = usize::try_from(moov_hdr_len).map_err(|_| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "moov header length invalid".to_string(),
        )
    })?;
    let mut raw_moov = vec![0u8; moov_len_usize];
    read_exact_at(file, moov_start, &mut raw_moov)?;
    let parsed = parse_moov(&raw_moov[moov_hdr_usize..])?;
    drop(raw_moov);

    if parsed.video_tracks.is_empty() {
        return Err((
            ErrorCode::ErrMediaContainerUnsupported,
            "MP4 contains no video track".to_string(),
        ));
    }

    let video = &parsed.video_tracks[0];
    let duration_s = if video.duration_s > 0.0 {
        video.duration_s
    } else {
        parsed.mvhd_duration_s
    };

    // Audio prioritization: AAC-LC (1) > MP3 (2) > AC-3/E-AC-3 (3).
    let mut selected_audio: Option<&AudioTrackInfo> = None;
    let mut best_rank = u8::MAX;
    if !parsed.audio_tracks.is_empty() {
        for track in &parsed.audio_tracks {
            if let Some(rank) = track.codec.priority_rank() {
                if rank < best_rank {
                    best_rank = rank;
                    selected_audio = Some(track);
                }
            }
        }
        if selected_audio.is_none() {
            let names: Vec<&str> = parsed
                .audio_tracks
                .iter()
                .map(|t| t.codec.summary())
                .collect();
            return Err((
                ErrorCode::ErrMediaAudioCodecUnsupported,
                format!(
                    "No compatible audio track found (available: {})",
                    names.join(", ")
                ),
            ));
        }
    }

    let (selected_audio_track_id, force_faststart, drop_track_ids) = match selected_audio {
        None => (None, false, Vec::new()),
        Some(chosen) => {
            let primary_id = parsed.audio_tracks[0].track_id;
            let force = chosen.track_id != primary_id;
            let drops = parsed
                .audio_tracks
                .iter()
                .filter(|t| {
                    if force {
                        t.track_id != chosen.track_id
                    } else {
                        t.codec.priority_rank().is_none()
                    }
                })
                .map(|t| t.track_id)
                .collect();
            (Some(chosen.track_id), force, drops)
        }
    };

    let needs_ac3_check = matches!(selected_audio.map(|t| t.codec), Some(AudioCodecKind::Ac3));
    let needs_eac3_check = matches!(selected_audio.map(|t| t.codec), Some(AudioCodecKind::Eac3));
    let needs_hevc_check = matches!(video.codec, VideoCodecKind::Hevc);
    let needs_vp9_check = matches!(video.codec, VideoCodecKind::Vp9);

    let mut warnings = Vec::new();

    // WARN_MEDIA_HIGH_PROFILE_OR_FPS: L4.2, >20 Mbps, or >=59 fps (when duration_s > 0).
    let mut high_reasons: Vec<String> = Vec::new();
    if let VideoCodecKind::H264 { level_idc: 42, .. } = video.codec {
        high_reasons.push("H.264 L4.2".to_string());
    }
    if duration_s > 0.0 {
        let avg_bitrate_bps = (mdat_payload_len as f64 * 8.0) / duration_s;
        if avg_bitrate_bps > HIGH_BITRATE_WARN_BPS {
            high_reasons.push(format!("{:.1} Mbps", avg_bitrate_bps / 1_000_000.0));
        }
        if video.nominal_fps >= HIGH_FPS_WARN_THRESHOLD {
            high_reasons.push(format!("{:.2} fps", video.nominal_fps));
        }
    }
    if !high_reasons.is_empty() {
        warnings.push(WarningDto::new(
            WarnCode::WarnMediaHighProfileOrFps,
            high_reasons.join(", "),
        ));
    }

    // WARN_PENDING_CAPABILITY_PROBE for single AC-3/E-AC-3 or HEVC/VP9.
    let mut pending_reasons: Vec<&'static str> = Vec::new();
    if needs_hevc_check {
        pending_reasons.push("HEVC");
    }
    if needs_vp9_check {
        pending_reasons.push("VP9");
    }
    if needs_ac3_check {
        pending_reasons.push("AC-3");
    }
    if needs_eac3_check {
        pending_reasons.push("E-AC-3");
    }
    let pending_probe_reason = if pending_reasons.is_empty() {
        None
    } else {
        let reason = pending_reasons.join(", ");
        warnings.push(WarningDto::new(
            WarnCode::WarnPendingCapabilityProbe,
            format!("Pending CAPABILITY_PROBE for {}", reason),
        ));
        Some(reason)
    };

    let codec_summary = match selected_audio {
        Some(audio) => format!("{} + {}", video.codec.summary(), audio.codec.summary()),
        None => format!("{} (no audio)", video.codec.summary()),
    };

    let nominal_fps_milli = if video.nominal_fps > 0.0 && video.nominal_fps.is_finite() {
        let milli = (video.nominal_fps * 1000.0).round();
        if milli >= 1.0 && milli <= u32::MAX as f64 {
            Some(milli as u32)
        } else {
            None
        }
    } else {
        None
    };

    Ok(MediaInspection {
        file_size,
        ftyp_start,
        ftyp_len,
        moov_start,
        moov_len,
        mdat_start,
        mdat_header_len,
        mdat_payload_start,
        mdat_payload_end,
        moov_before_mdat: moov_start < mdat_start,
        force_faststart,
        selected_audio_track_id,
        drop_track_ids,
        codec_summary,
        warnings,
        needs_ac3_check,
        needs_eac3_check,
        needs_hevc_check,
        needs_vp9_check,
        pending_probe_reason,
        nominal_fps_milli,
        is_vfr: video.is_vfr,
        tx3g_tracks: parsed.tx3g_tracks,
    })
}

pub fn select_preferred_tx3g_track(tracks: &[Mp4Tx3gTrackInfo]) -> Option<&Mp4Tx3gTrackInfo> {
    if let Some(spanish) = tracks.iter().find(|t| {
        !t.sample_sizes.is_empty()
            && (t.language.eq_ignore_ascii_case("spa") || t.language.eq_ignore_ascii_case("es"))
    }) {
        return Some(spanish);
    }
    tracks.iter().find(|t| !t.sample_sizes.is_empty())
}

pub fn extract_tx3g_track_as_srt(file: &File, track: &Mp4Tx3gTrackInfo) -> Result<Vec<u8>, ErrorDto> {
    // Enforce MAX_SUBTITLE_BYTES strictly BEFORE allocating any sample buffers.
    let mut total_bytes: u64 = 0;
    for &sz in &track.sample_sizes {
        total_bytes = total_bytes
            .checked_add(u64::from(sz))
            .ok_or_else(|| ErrorDto::new(ErrorCode::ErrSubTooLarge, "tx3g sample size sum overflow"))?;
        if total_bytes > MAX_SUBTITLE_BYTES as u64 {
            return Err(ErrorDto::new(
                ErrorCode::ErrSubTooLarge,
                format!(
                    "Embedded tx3g track size exceeds {} bytes",
                    MAX_SUBTITLE_BYTES
                ),
            ));
        }
    }

    let sample_count = track
        .sample_offsets
        .len()
        .min(track.sample_sizes.len())
        .min(track.sample_times_ms.len());

    const BATCH_MAX_BYTES: usize = 64 * 1024;
    let mut batch_buf: Vec<u8> = Vec::with_capacity(BATCH_MAX_BYTES.min(total_bytes as usize));
    let mut out = String::new();
    let mut cue_index: usize = 1;

    let mut i = 0usize;
    while i < sample_count {
        let first_off = track.sample_offsets[i];
        let first_len = track.sample_sizes[i] as usize;
        if first_len < 2 {
            i += 1;
            continue;
        }

        // Coalesce contiguous samples into a single pread64 batch up to BATCH_MAX_BYTES.
        let mut batch_end_idx = i + 1;
        let mut batch_len = first_len;
        let mut cur_end_off = match first_off.checked_add(first_len as u64) {
            Some(v) => v,
            None => {
                return Err(ErrorDto::new(
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "tx3g sample offset overflow",
                ));
            }
        };

        while batch_end_idx < sample_count {
            let next_off = track.sample_offsets[batch_end_idx];
            let next_len = track.sample_sizes[batch_end_idx] as usize;
            if next_off != cur_end_off {
                break;
            }
            let new_batch_len = match batch_len.checked_add(next_len) {
                Some(v) if v <= BATCH_MAX_BYTES => v,
                _ => break,
            };
            cur_end_off = match next_off.checked_add(next_len as u64) {
                Some(v) => v,
                None => break,
            };
            batch_len = new_batch_len;
            batch_end_idx += 1;
        }

        batch_buf.resize(batch_len, 0);
        read_exact_at(file, first_off, &mut batch_buf)
            .map_err(|(code, msg)| ErrorDto::new(code, msg))?;

        let mut cursor = 0usize;
        for idx in i..batch_end_idx {
            let sz = track.sample_sizes[idx] as usize;
            let sample = &batch_buf[cursor..cursor + sz];
            cursor += sz;

            let (start_ms, end_ms) = track.sample_times_ms[idx];
            if let Some(text) = decode_tx3g_sample_text(sample) {
                if end_ms > start_ms || !text.is_empty() {
                    out.push_str(&cue_index.to_string());
                    out.push('\n');
                    out.push_str(&format_srt_timestamp(start_ms));
                    out.push_str(" --> ");
                    out.push_str(&format_srt_timestamp(end_ms.max(start_ms)));
                    out.push('\n');
                    out.push_str(&text);
                    out.push_str("\n\n");
                    cue_index += 1;
                }
            }
        }

        i = batch_end_idx;
    }

    Ok(out.into_bytes())
}

fn decode_tx3g_sample_text(sample: &[u8]) -> Option<String> {
    if sample.len() < 2 {
        return None;
    }
    let text_len = u16::from_be_bytes([sample[0], sample[1]]) as usize;
    if text_len == 0 {
        return None;
    }
    // Strip trailing style boxes (styl, hlit, etc.) by slicing strictly to [2 .. 2 + text_len].
    let end = 2usize.saturating_add(text_len).min(sample.len());
    let raw = &sample[2..end];
    if raw.is_empty() {
        return None;
    }

    let decoded = if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let mut units = Vec::with_capacity((raw.len() - 2) / 2);
        for chunk in raw[2..].chunks_exact(2) {
            units.push(u16::from_be_bytes([chunk[0], chunk[1]]));
        }
        String::from_utf16_lossy(&units)
    } else if raw.len() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
        let mut units = Vec::with_capacity((raw.len() - 2) / 2);
        for chunk in raw[2..].chunks_exact(2) {
            units.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        String::from_utf16_lossy(&units)
    } else if raw.len() >= 3 && raw[0] == 0xEF && raw[1] == 0xBB && raw[2] == 0xBF {
        String::from_utf8_lossy(&raw[3..]).into_owned()
    } else {
        String::from_utf8_lossy(raw).into_owned()
    };

    let normalized = decoded
        .trim_end_matches('\0')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn format_srt_timestamp(total_ms: u64) -> String {
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let total_mins = total_secs / 60;
    let mins = total_mins % 60;
    let hours = total_mins / 60;
    format!("{hours:02}:{mins:02}:{secs:02},{ms:03}")
}

fn parse_moov(payload: &[u8]) -> Result<ParsedMoov, (ErrorCode, String)> {
    let mut parsed = ParsedMoov::default();

    for item in BoxIter::new(payload) {
        let b = item?;
        match &b.box_type {
            b"mvex" => {
                return Err((
                    ErrorCode::ErrMediaContainerUnsupported,
                    "Fragmented MP4 ('mvex' inside 'moov') is unsupported".to_string(),
                ));
            }
            b"mvhd" => {
                parsed.mvhd_duration_s = parse_mvhd_duration_s(b.payload)?;
            }
            b"trak" => {
                parse_trak(b.payload, &mut parsed)?;
            }
            b"meta" => {
                scan_slice_meta_for_iloc(b.payload)?;
            }
            b"udta" => {
                scan_udta_for_iloc(b.payload)?;
            }
            _ => {}
        }
    }

    Ok(parsed)
}

fn scan_slice_meta_for_iloc(payload: &[u8]) -> Result<(), (ErrorCode, String)> {
    if payload.len() < 4 {
        return Ok(());
    }
    for item in BoxIter::new(&payload[4..]) {
        let b = match item {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        if &b.box_type == b"iloc" {
            return Err((
                ErrorCode::ErrMediaContainerUnsupported,
                "MP4 contains unsupported 'iloc' box in meta".to_string(),
            ));
        }
    }
    Ok(())
}

fn scan_udta_for_iloc(payload: &[u8]) -> Result<(), (ErrorCode, String)> {
    for item in BoxIter::new(payload) {
        let b = match item {
            Ok(v) => v,
            Err(_) => return Ok(()),
        };
        if &b.box_type == b"meta" {
            scan_slice_meta_for_iloc(b.payload)?;
        }
    }
    Ok(())
}

fn parse_mvhd_duration_s(payload: &[u8]) -> Result<f64, (ErrorCode, String)> {
    if payload.len() < 4 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated 'mvhd' box".to_string(),
        ));
    }
    let version = payload[0];
    let (timescale, duration) = if version == 0 {
        if payload.len() < 20 {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                "Truncated 'mvhd' v0 box".to_string(),
            ));
        }
        let ts = u32::from_be_bytes([payload[12], payload[13], payload[14], payload[15]]);
        let dur = u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]) as u64;
        (ts, dur)
    } else if version == 1 {
        if payload.len() < 32 {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                "Truncated 'mvhd' v1 box".to_string(),
            ));
        }
        let ts = u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
        let dur = u64::from_be_bytes([
            payload[24], payload[25], payload[26], payload[27], payload[28], payload[29],
            payload[30], payload[31],
        ]);
        (ts, dur)
    } else {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("Unsupported 'mvhd' version {}", version),
        ));
    };

    if timescale == 0 {
        Ok(0.0)
    } else {
        Ok(duration as f64 / timescale as f64)
    }
}

fn parse_trak(payload: &[u8], out: &mut ParsedMoov) -> Result<(), (ErrorCode, String)> {
    let mut track_id: Option<u32> = None;
    let mut mdia_payload: Option<&[u8]> = None;

    for item in BoxIter::new(payload) {
        let b = item?;
        match &b.box_type {
            b"tkhd" => {
                track_id = Some(parse_tkhd_track_id(b.payload)?);
            }
            b"mdia" => {
                mdia_payload = Some(b.payload);
            }
            b"meta" => {
                scan_slice_meta_for_iloc(b.payload)?;
            }
            b"udta" => {
                scan_udta_for_iloc(b.payload)?;
            }
            _ => {}
        }
    }

    let mdia = match mdia_payload {
        Some(m) => m,
        None => return Ok(()),
    };
    let track_id = track_id.unwrap_or(0);

    let mut mdhd_timescale = 0u32;
    let mut mdhd_duration_s = 0.0f64;
    let mut mdhd_language = String::from("und");
    let mut handler_type: Option<[u8; 4]> = None;
    let mut minf_payload: Option<&[u8]> = None;

    for item in BoxIter::new(mdia) {
        let b = item?;
        match &b.box_type {
            b"mdhd" => {
                let (ts, dur_s, lang) = parse_mdhd(b.payload)?;
                mdhd_timescale = ts;
                mdhd_duration_s = dur_s;
                mdhd_language = lang;
            }
            b"hdlr" => {
                if b.payload.len() < 12 {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Truncated 'hdlr' box".to_string(),
                    ));
                }
                handler_type = Some([b.payload[8], b.payload[9], b.payload[10], b.payload[11]]);
            }
            b"minf" => {
                minf_payload = Some(b.payload);
            }
            _ => {}
        }
    }

    let minf = match minf_payload {
        Some(m) => m,
        None => return Ok(()),
    };
    let handler = handler_type.unwrap_or([0; 4]);

    let mut stbl_payload: Option<&[u8]> = None;
    for item in BoxIter::new(minf) {
        let b = item?;
        if &b.box_type == b"stbl" {
            stbl_payload = Some(b.payload);
        }
    }

    let stbl = match stbl_payload {
        Some(s) => s,
        None => return Ok(()),
    };

    let mut seen_stco = false;
    let mut seen_co64 = false;
    let mut stco_payload: Option<&[u8]> = None;
    let mut co64_payload: Option<&[u8]> = None;
    let mut stts_payload: Option<&[u8]> = None;
    let mut stsc_payload: Option<&[u8]> = None;
    let mut stsz_payload: Option<&[u8]> = None;
    let mut stsd_payload: Option<&[u8]> = None;
    let mut stts_stats: Option<(f64, bool)> = None; // (nominal_fps, is_vfr)

    for item in BoxIter::new(stbl) {
        let b = item?;
        match &b.box_type {
            b"saio" => {
                return Err((
                    ErrorCode::ErrMediaContainerUnsupported,
                    "MP4 contains unsupported 'saio' box in stbl".to_string(),
                ));
            }
            b"stco" => {
                if seen_stco || seen_co64 {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Duplicate stco/co64 box in stbl".to_string(),
                    ));
                }
                validate_table_box(b.payload, 4, "stco")?;
                seen_stco = true;
                stco_payload = Some(b.payload);
            }
            b"co64" => {
                if seen_stco || seen_co64 {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Duplicate stco/co64 box in stbl".to_string(),
                    ));
                }
                validate_table_box(b.payload, 8, "co64")?;
                seen_co64 = true;
                co64_payload = Some(b.payload);
            }
            b"stts" => {
                stts_stats = Some(parse_stts(b.payload, mdhd_timescale)?);
                stts_payload = Some(b.payload);
            }
            b"stsc" => {
                validate_table_box(b.payload, 12, "stsc")?;
                stsc_payload = Some(b.payload);
            }
            b"stsz" => {
                validate_stsz(b.payload)?;
                stsz_payload = Some(b.payload);
            }
            b"stss" => {
                validate_table_box(b.payload, 4, "stss")?;
            }
            b"stsd" => {
                stsd_payload = Some(b.payload);
            }
            _ => {}
        }
    }

    let stsd = match stsd_payload {
        Some(s) => s,
        None => return Ok(()),
    };

    match &handler {
        b"vide" => {
            let codec = parse_video_stsd(stsd)?;
            let (nominal_fps, is_vfr) = stts_stats.unwrap_or((0.0, false));
            out.video_tracks.push(VideoTrackInfo {
                codec,
                duration_s: mdhd_duration_s,
                nominal_fps,
                is_vfr,
            });
        }
        b"soun" => {
            let codec = parse_audio_stsd(stsd)?;
            out.audio_tracks.push(AudioTrackInfo { track_id, codec });
        }
        b"sbtl" | b"text" => {
            if is_tx3g_stsd(stsd)? {
                if let (Some(stsz), Some(stts), Some(stsc)) =
                    (stsz_payload, stts_payload, stsc_payload)
                {
                    if let Some(track) = parse_tx3g_track(
                        track_id,
                        mdhd_language,
                        mdhd_timescale,
                        stsz,
                        stts,
                        stsc,
                        stco_payload,
                        co64_payload,
                    )? {
                        out.tx3g_tracks.push(track);
                    }
                }
            }
        }
        _ => {}
    }

    Ok(())
}

fn is_tx3g_stsd(payload: &[u8]) -> Result<bool, (ErrorCode, String)> {
    let entry_count = validate_stsd_header(payload)?;
    if entry_count == 0 {
        return Ok(false);
    }
    for item in BoxIter::new(&payload[8..]) {
        let entry = item?;
        if &entry.box_type == b"tx3g" {
            return Ok(true);
        }
    }
    Ok(false)
}

#[allow(clippy::too_many_arguments)]
fn parse_tx3g_track(
    track_id: u32,
    language: String,
    timescale: u32,
    stsz_payload: &[u8],
    stts_payload: &[u8],
    stsc_payload: &[u8],
    stco_payload: Option<&[u8]>,
    co64_payload: Option<&[u8]>,
) -> Result<Option<Mp4Tx3gTrackInfo>, (ErrorCode, String)> {
    const MAX_TX3G_SAMPLES: usize = 1_000_000;

    // 1. Parse stsz
    let default_sample_size =
        u32::from_be_bytes([stsz_payload[4], stsz_payload[5], stsz_payload[6], stsz_payload[7]]);
    let sample_count =
        u32::from_be_bytes([stsz_payload[8], stsz_payload[9], stsz_payload[10], stsz_payload[11]])
            as usize;
    if sample_count > MAX_TX3G_SAMPLES {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("tx3g sample_count {} exceeds limit", sample_count),
        ));
    }
    let mut sample_sizes = Vec::with_capacity(sample_count);
    if default_sample_size > 0 {
        sample_sizes.resize(sample_count, default_sample_size);
    } else {
        for i in 0..sample_count {
            let off = 12 + i * 4;
            sample_sizes.push(u32::from_be_bytes([
                stsz_payload[off],
                stsz_payload[off + 1],
                stsz_payload[off + 2],
                stsz_payload[off + 3],
            ]));
        }
    }

    // 2. Parse chunk offsets from stco or co64
    let chunk_offsets: Vec<u64> = if let Some(stco) = stco_payload {
        let count = validate_table_box(stco, 4, "stco")?;
        let mut offsets = Vec::with_capacity(count);
        for i in 0..count {
            let off = 8 + i * 4;
            offsets.push(u32::from_be_bytes([
                stco[off],
                stco[off + 1],
                stco[off + 2],
                stco[off + 3],
            ]) as u64);
        }
        offsets
    } else if let Some(co64) = co64_payload {
        let count = validate_table_box(co64, 8, "co64")?;
        let mut offsets = Vec::with_capacity(count);
        for i in 0..count {
            let off = 8 + i * 8;
            offsets.push(u64::from_be_bytes([
                co64[off],
                co64[off + 1],
                co64[off + 2],
                co64[off + 3],
                co64[off + 4],
                co64[off + 5],
                co64[off + 6],
                co64[off + 7],
            ]));
        }
        offsets
    } else {
        return Ok(None);
    };

    // 3. Parse stsc (first_chunk, samples_per_chunk)
    let stsc_count = validate_table_box(stsc_payload, 12, "stsc")?;
    let mut stsc_entries: Vec<(u32, u32)> = Vec::with_capacity(stsc_count);
    for i in 0..stsc_count {
        let off = 8 + i * 12;
        let first_chunk = u32::from_be_bytes([
            stsc_payload[off],
            stsc_payload[off + 1],
            stsc_payload[off + 2],
            stsc_payload[off + 3],
        ]);
        let samples_per_chunk = u32::from_be_bytes([
            stsc_payload[off + 4],
            stsc_payload[off + 5],
            stsc_payload[off + 6],
            stsc_payload[off + 7],
        ]);
        stsc_entries.push((first_chunk, samples_per_chunk));
    }

    // 4. Resolve sample file offsets from stsc + stco/co64 + stsz
    let mut sample_offsets = Vec::with_capacity(sample_sizes.len());
    let mut sample_idx = 0usize;
    let mut stsc_idx = 0usize;
    for (ci, &chunk_off) in chunk_offsets.iter().enumerate() {
        if sample_idx >= sample_sizes.len() {
            break;
        }
        let chunk_num = (ci + 1) as u32;
        while stsc_idx + 1 < stsc_entries.len() && stsc_entries[stsc_idx + 1].0 <= chunk_num {
            stsc_idx += 1;
        }
        let samples_per_chunk = match stsc_entries.get(stsc_idx) {
            Some(&(first, spc)) if first <= chunk_num => spc,
            _ => continue,
        };
        let mut cur_off = chunk_off;
        for _ in 0..samples_per_chunk {
            if sample_idx >= sample_sizes.len() {
                break;
            }
            sample_offsets.push(cur_off);
            cur_off = cur_off
                .checked_add(u64::from(sample_sizes[sample_idx]))
                .ok_or_else(|| {
                    (
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "tx3g sample offset overflow".to_string(),
                    )
                })?;
            sample_idx += 1;
        }
    }

    // 5. Parse stts into (start_ms, end_ms) per sample
    let stts_count = validate_table_box(stts_payload, 8, "stts")?;
    let mut sample_times_ms = Vec::with_capacity(sample_offsets.len());
    let mut cur_ticks: u64 = 0;
    'outer: for i in 0..stts_count {
        let off = 8 + i * 8;
        let run_count = u32::from_be_bytes([
            stts_payload[off],
            stts_payload[off + 1],
            stts_payload[off + 2],
            stts_payload[off + 3],
        ]);
        let delta = u32::from_be_bytes([
            stts_payload[off + 4],
            stts_payload[off + 5],
            stts_payload[off + 6],
            stts_payload[off + 7],
        ]);
        for _ in 0..run_count {
            if sample_times_ms.len() >= sample_offsets.len() {
                break 'outer;
            }
            let start_ms = if timescale > 0 {
                ((cur_ticks as u128 * 1000) / timescale as u128) as u64
            } else {
                0
            };
            cur_ticks = cur_ticks.saturating_add(u64::from(delta));
            let end_ms = if timescale > 0 {
                ((cur_ticks as u128 * 1000) / timescale as u128) as u64
            } else {
                0
            };
            sample_times_ms.push((start_ms, end_ms));
        }
    }

    let aligned_len = sample_offsets
        .len()
        .min(sample_sizes.len())
        .min(sample_times_ms.len());
    sample_offsets.truncate(aligned_len);
    sample_sizes.truncate(aligned_len);
    sample_times_ms.truncate(aligned_len);

    Ok(Some(Mp4Tx3gTrackInfo {
        track_id,
        language,
        sample_offsets,
        sample_sizes,
        sample_times_ms,
    }))
}

fn parse_tkhd_track_id(payload: &[u8]) -> Result<u32, (ErrorCode, String)> {
    if payload.len() < 4 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated 'tkhd' box".to_string(),
        ));
    }
    let version = payload[0];
    if version == 0 {
        if payload.len() < 16 {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                "Truncated 'tkhd' v0 box".to_string(),
            ));
        }
        Ok(u32::from_be_bytes([
            payload[12], payload[13], payload[14], payload[15],
        ]))
    } else if version == 1 {
        if payload.len() < 24 {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                "Truncated 'tkhd' v1 box".to_string(),
            ));
        }
        Ok(u32::from_be_bytes([
            payload[20], payload[21], payload[22], payload[23],
        ]))
    } else {
        Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("Unsupported 'tkhd' version {}", version),
        ))
    }
}

fn decode_mdhd_language(lang_raw: u16) -> String {
    let c1 = ((lang_raw >> 10) & 0x1F) as u8;
    let c2 = ((lang_raw >> 5) & 0x1F) as u8;
    let c3 = (lang_raw & 0x1F) as u8;
    if c1 == 0 && c2 == 0 && c3 == 0 {
        return "und".to_string();
    }
    let mut out = String::with_capacity(3);
    for c in [c1, c2, c3] {
        let ch = c.wrapping_add(0x60);
        if (b'a'..=b'z').contains(&ch) {
            out.push(ch as char);
        } else {
            out.push('u');
        }
    }
    out
}

fn parse_mdhd(payload: &[u8]) -> Result<(u32, f64, String), (ErrorCode, String)> {
    if payload.len() < 4 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated 'mdhd' box".to_string(),
        ));
    }
    let version = payload[0];
    let (ts, dur, lang) = if version == 0 {
        if payload.len() < 20 {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                "Truncated 'mdhd' v0 box".to_string(),
            ));
        }
        let ts = u32::from_be_bytes([payload[12], payload[13], payload[14], payload[15]]);
        let dur = u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]) as u64;
        let lang = if payload.len() >= 22 {
            decode_mdhd_language(u16::from_be_bytes([payload[20], payload[21]]))
        } else {
            "und".to_string()
        };
        (ts, dur, lang)
    } else if version == 1 {
        if payload.len() < 32 {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                "Truncated 'mdhd' v1 box".to_string(),
            ));
        }
        let ts = u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
        let dur = u64::from_be_bytes([
            payload[24], payload[25], payload[26], payload[27], payload[28], payload[29],
            payload[30], payload[31],
        ]);
        let lang = if payload.len() >= 34 {
            decode_mdhd_language(u16::from_be_bytes([payload[32], payload[33]]))
        } else {
            "und".to_string()
        };
        (ts, dur, lang)
    } else {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("Unsupported 'mdhd' version {}", version),
        ));
    };

    let dur_s = if ts == 0 { 0.0 } else { dur as f64 / ts as f64 };
    Ok((ts, dur_s, lang))
}

fn validate_table_box(
    payload: &[u8],
    item_size: usize,
    name: &str,
) -> Result<usize, (ErrorCode, String)> {
    if payload.len() < 8 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("Truncated '{}' box", name),
        ));
    }
    let entry_count = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
    let remaining = payload.len() - 8;
    let required = entry_count.checked_mul(item_size).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("Overflow calculating '{}' table size", name),
        )
    })?;
    if required > remaining {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!(
                "'{}' entry_count {} requires {} bytes, only {} available",
                name, entry_count, required, remaining
            ),
        ));
    }
    Ok(entry_count)
}

fn validate_stsz(payload: &[u8]) -> Result<(), (ErrorCode, String)> {
    if payload.len() < 12 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated 'stsz' box".to_string(),
        ));
    }
    let sample_size = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    if sample_size == 0 {
        let sample_count =
            u32::from_be_bytes([payload[8], payload[9], payload[10], payload[11]]) as usize;
        let required = sample_count.checked_mul(4).ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "Overflow calculating 'stsz' table size".to_string(),
            )
        })?;
        let remaining = payload.len() - 12;
        if required > remaining {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                format!(
                    "'stsz' sample_count {} requires {} bytes, only {} available",
                    sample_count, required, remaining
                ),
            ));
        }
    }
    Ok(())
}

fn parse_stts(payload: &[u8], timescale: u32) -> Result<(f64, bool), (ErrorCode, String)> {
    let entry_count = validate_table_box(payload, 8, "stts")?;
    let mut total_samples: u64 = 0;
    let mut total_delta: u64 = 0;
    let mut first_delta: Option<u32> = None;
    let mut is_vfr = false;

    for i in 0..entry_count {
        let off = 8 + i * 8;
        let count = u32::from_be_bytes([
            payload[off],
            payload[off + 1],
            payload[off + 2],
            payload[off + 3],
        ]) as u64;
        let delta = u32::from_be_bytes([
            payload[off + 4],
            payload[off + 5],
            payload[off + 6],
            payload[off + 7],
        ]);
        if count == 0 {
            continue;
        }
        if delta > 0 {
            match first_delta {
                None => first_delta = Some(delta),
                Some(fd) if fd != delta => is_vfr = true,
                Some(_) => {}
            }
        }
        let step = count.checked_mul(delta as u64).ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "Overflow in 'stts' delta sum".to_string(),
            )
        })?;
        total_samples = total_samples.checked_add(count).ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "Overflow in 'stts' sample count".to_string(),
            )
        })?;
        total_delta = total_delta.checked_add(step).ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "Overflow in 'stts' total delta".to_string(),
            )
        })?;
    }

    let fps = if timescale > 0 && total_samples > 0 && total_delta > 0 {
        (total_samples as f64 * timescale as f64) / total_delta as f64
    } else {
        0.0
    };
    Ok((fps, is_vfr))
}

fn parse_video_stsd(payload: &[u8]) -> Result<VideoCodecKind, (ErrorCode, String)> {
    let entry_count = validate_stsd_header(payload)?;
    if entry_count == 0 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Video 'stsd' has zero entries".to_string(),
        ));
    }

    let mut iter = BoxIter::new(&payload[8..]);
    let entry = iter
        .next()
        .ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "Video 'stsd' missing sample entry".to_string(),
            )
        })??;

    match &entry.box_type {
        b"avc1" | b"avc3" => parse_avc_entry(entry.payload),
        b"hvc1" | b"hev1" => Ok(VideoCodecKind::Hevc),
        b"vp09" => Ok(VideoCodecKind::Vp9),
        b"av01" => Err((
            ErrorCode::ErrMediaVideoCodecUnsupported,
            "AV1 ('av01') video codec is unsupported".to_string(),
        )),
        other => Err((
            ErrorCode::ErrMediaVideoCodecUnsupported,
            format!("Unsupported video codec '{}'", box_name(other)),
        )),
    }
}

fn parse_avc_entry(payload: &[u8]) -> Result<VideoCodecKind, (ErrorCode, String)> {
    if payload.len() < 78 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated VisualSampleEntry for avc1/avc3".to_string(),
        ));
    }
    for item in BoxIter::new(&payload[78..]) {
        let b = item?;
        if &b.box_type == b"avcC" {
            return parse_avcc(b.payload);
        }
    }
    Err((
        ErrorCode::ErrMediaMp4ParseFailed,
        "Missing 'avcC' box inside avc1/avc3 sample entry".to_string(),
    ))
}

fn parse_avcc(avcc: &[u8]) -> Result<VideoCodecKind, (ErrorCode, String)> {
    if avcc.len() < 7 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated 'avcC' box".to_string(),
        ));
    }
    let profile_idc = avcc[1];
    let level_idc = avcc[3];

    // Check explicit profile allowlist: {66 (Baseline), 77 (Main), 100 (High)}.
    match profile_idc {
        66 | 77 => {
            // ISO/IEC 14496-15 §5.3.3.1.2: DO NOT read chroma_format_idc / bit_depth_* for 66/77.
        }
        100 => {
            // Skip SPS and PPS arrays to reach extension bytes.
            let num_sps = (avcc[5] & 0x1F) as usize;
            let mut pos = 6usize;
            for _ in 0..num_sps {
                let len_end = pos.checked_add(2).ok_or_else(|| {
                    (
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "avcC SPS offset overflow".to_string(),
                    )
                })?;
                if len_end > avcc.len() {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Truncated avcC SPS length".to_string(),
                    ));
                }
                let sps_len = u16::from_be_bytes([avcc[pos], avcc[pos + 1]]) as usize;
                pos = len_end.checked_add(sps_len).ok_or_else(|| {
                    (
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "avcC SPS data offset overflow".to_string(),
                    )
                })?;
                if pos > avcc.len() {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Truncated avcC SPS payload".to_string(),
                    ));
                }
            }
            if pos >= avcc.len() {
                return Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "Truncated avcC numOfPictureParameterSets".to_string(),
                ));
            }
            let num_pps = avcc[pos] as usize;
            pos += 1;
            for _ in 0..num_pps {
                let len_end = pos.checked_add(2).ok_or_else(|| {
                    (
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "avcC PPS offset overflow".to_string(),
                    )
                })?;
                if len_end > avcc.len() {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Truncated avcC PPS length".to_string(),
                    ));
                }
                let pps_len = u16::from_be_bytes([avcc[pos], avcc[pos + 1]]) as usize;
                pos = len_end.checked_add(pps_len).ok_or_else(|| {
                    (
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "avcC PPS data offset overflow".to_string(),
                    )
                })?;
                if pos > avcc.len() {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Truncated avcC PPS payload".to_string(),
                    ));
                }
            }
            let ext_end = pos.checked_add(3).ok_or_else(|| {
                (
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "avcC extension offset overflow".to_string(),
                )
            })?;
            if ext_end > avcc.len() {
                return Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "Missing chroma_format_idc/bit_depth extension in H.264 High profile avcC"
                        .to_string(),
                ));
            }
            let chroma_format_idc = avcc[pos] & 0x03;
            let bit_depth_luma_minus8 = avcc[pos + 1] & 0x07;
            let bit_depth_chroma_minus8 = avcc[pos + 2] & 0x07;
            if chroma_format_idc != 1
                || bit_depth_luma_minus8 != 0
                || bit_depth_chroma_minus8 != 0
            {
                return Err((
                    ErrorCode::ErrMediaVideoCodecUnsupported,
                    format!(
                        "H.264 High profile unsupported chroma/bit_depth (chroma={}, luma_minus8={}, chroma_minus8={})",
                        chroma_format_idc, bit_depth_luma_minus8, bit_depth_chroma_minus8
                    ),
                ));
            }
        }
        110 => {
            return Err((
                ErrorCode::ErrMediaVideoCodecUnsupported,
                "H.264 Hi10P (profile_idc=110) is unsupported".to_string(),
            ));
        }
        122 => {
            return Err((
                ErrorCode::ErrMediaVideoCodecUnsupported,
                "H.264 High 4:2:2 (profile_idc=122) is unsupported".to_string(),
            ));
        }
        244 => {
            return Err((
                ErrorCode::ErrMediaVideoCodecUnsupported,
                "H.264 High 4:4:4 (profile_idc=244) is unsupported".to_string(),
            ));
        }
        other => {
            return Err((
                ErrorCode::ErrMediaVideoCodecUnsupported,
                format!("H.264 profile_idc={} is unsupported", other),
            ));
        }
    }

    if level_idc > 42 {
        return Err((
            ErrorCode::ErrMediaVideoCodecUnsupported,
            format!("H.264 level_idc={} exceeds maximum 42 (L4.2)", level_idc),
        ));
    }

    Ok(VideoCodecKind::H264 {
        profile_idc,
        level_idc,
    })
}

fn validate_stsd_header(payload: &[u8]) -> Result<usize, (ErrorCode, String)> {
    if payload.len() < 8 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated 'stsd' box".to_string(),
        ));
    }
    Ok(u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize)
}

fn parse_audio_stsd(payload: &[u8]) -> Result<AudioCodecKind, (ErrorCode, String)> {
    let entry_count = validate_stsd_header(payload)?;
    if entry_count == 0 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Audio 'stsd' has zero entries".to_string(),
        ));
    }

    let mut iter = BoxIter::new(&payload[8..]);
    let entry = iter
        .next()
        .ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "Audio 'stsd' missing sample entry".to_string(),
            )
        })??;

    match &entry.box_type {
        b"mp4a" => parse_mp4a_entry(entry.payload),
        b"ac-3" => Ok(AudioCodecKind::Ac3),
        b"ec-3" => Ok(AudioCodecKind::Eac3),
        b"dtsc" | b"dtsx" => Ok(AudioCodecKind::Incompatible("DTS")),
        b"mlpa" => Ok(AudioCodecKind::Incompatible("TrueHD")),
        b"Opus" | b"opus" => Ok(AudioCodecKind::Incompatible("Opus")),
        b"fLaC" | b"flac" => Ok(AudioCodecKind::Incompatible("FLAC")),
        b"ipcm" | b"fpcm" | b"twos" | b"sowt" | b"lpcm" | b"ulaw" | b"alaw" | b"raw "
        | b"in24" | b"in32" | b"fl32" | b"fl64" => Ok(AudioCodecKind::Incompatible("PCM")),
        other => {
            let _ = other;
            Ok(AudioCodecKind::Incompatible("Unknown"))
        }
    }
}

fn parse_mp4a_entry(payload: &[u8]) -> Result<AudioCodecKind, (ErrorCode, String)> {
    if payload.len() < 28 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated AudioSampleEntry for mp4a".to_string(),
        ));
    }
    let version = u16::from_be_bytes([payload[8], payload[9]]);
    let fixed_len = match version {
        0 => 28usize,
        1 => 44usize,
        2 => 64usize,
        _ => 28usize,
    };
    if payload.len() < fixed_len {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated AudioSampleEntry extension for mp4a".to_string(),
        ));
    }

    for item in BoxIter::new(&payload[fixed_len..]) {
        let b = item?;
        if &b.box_type == b"esds" {
            return parse_esds(b.payload);
        }
    }
    Ok(AudioCodecKind::Incompatible("mp4a-no-esds"))
}

fn read_descr_tag_and_len(data: &[u8], pos: &mut usize) -> Option<(u8, usize)> {
    if *pos >= data.len() {
        return None;
    }
    let tag = data[*pos];
    *pos += 1;
    let mut len: usize = 0;
    for _ in 0..4 {
        if *pos >= data.len() {
            return None;
        }
        let byte = data[*pos];
        *pos += 1;
        len = (len << 7) | ((byte & 0x7F) as usize);
        if (byte & 0x80) == 0 {
            return Some((tag, len));
        }
    }
    None
}

fn parse_esds(payload: &[u8]) -> Result<AudioCodecKind, (ErrorCode, String)> {
    if payload.len() < 4 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated 'esds' box".to_string(),
        ));
    }
    let data = &payload[4..]; // Skip version + flags.
    let mut pos = 0usize;

    let (tag, es_len) = read_descr_tag_and_len(data, &mut pos).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "Invalid ES_Descriptor header in 'esds'".to_string(),
        )
    })?;
    if tag != 0x03 {
        return Ok(AudioCodecKind::Incompatible("esds-invalid-tag"));
    }
    let es_end = pos.checked_add(es_len).unwrap_or(data.len()).min(data.len());
    if pos + 3 > es_end {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated ES_Descriptor body in 'esds'".to_string(),
        ));
    }
    pos += 2; // ES_ID
    let flags = data[pos];
    pos += 1;
    if (flags & 0x80) != 0 {
        pos = pos.saturating_add(2);
    }
    if (flags & 0x40) != 0 {
        if pos >= es_end {
            return Err((
                ErrorCode::ErrMediaMp4ParseFailed,
                "Truncated URL length in 'esds'".to_string(),
            ));
        }
        let url_len = data[pos] as usize;
        pos = pos.saturating_add(1 + url_len);
    }
    if (flags & 0x20) != 0 {
        pos = pos.saturating_add(2);
    }
    if pos >= es_end {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Missing DecoderConfigDescriptor in 'esds'".to_string(),
        ));
    }

    let (dec_tag, dec_len) = read_descr_tag_and_len(data, &mut pos).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            "Invalid DecoderConfigDescriptor header in 'esds'".to_string(),
        )
    })?;
    if dec_tag != 0x04 {
        return Ok(AudioCodecKind::Incompatible("esds-no-dec-cfg"));
    }
    let dec_end = pos.checked_add(dec_len).unwrap_or(es_end).min(es_end);
    if pos + 13 > dec_end {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "Truncated DecoderConfigDescriptor in 'esds'".to_string(),
        ));
    }
    let object_type_indication = data[pos];
    pos += 13; // objectTypeIndication (1) + streamType (1) + bufferSizeDB (3) + maxBitrate (4) + avgBitrate (4)

    match object_type_indication {
        0x69 | 0x6B => Ok(AudioCodecKind::Mp3),
        0xA5 => Ok(AudioCodecKind::Ac3),
        0xA6 => Ok(AudioCodecKind::Eac3),
        0x40 => {
            if pos >= dec_end {
                return Ok(AudioCodecKind::Incompatible("AAC-missing-asc"));
            }
            let (asc_tag, asc_len) = match read_descr_tag_and_len(data, &mut pos) {
                Some(v) => v,
                None => return Ok(AudioCodecKind::Incompatible("AAC-bad-asc")),
            };
            if asc_tag != 0x05 || asc_len == 0 || pos >= dec_end {
                return Ok(AudioCodecKind::Incompatible("AAC-no-dsi"));
            }
            let asc_end = pos.checked_add(asc_len).unwrap_or(dec_end).min(dec_end);
            let asc = &data[pos..asc_end];
            if asc.is_empty() {
                return Ok(AudioCodecKind::Incompatible("AAC-empty-asc"));
            }
            let mut aot = (asc[0] >> 3) & 0x1F;
            if aot == 31 {
                if asc.len() < 2 {
                    return Err((
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "Truncated extended AudioObjectType in 'esds'".to_string(),
                    ));
                }
                let ext = ((asc[0] & 0x07) << 3) | ((asc[1] >> 5) & 0x07);
                aot = 32 + ext;
            }
            match aot {
                2 => Ok(AudioCodecKind::AacLc),
                1 => Ok(AudioCodecKind::Incompatible("AAC-Main")),
                5 => Ok(AudioCodecKind::Incompatible("HE-AAC")),
                29 => Ok(AudioCodecKind::Incompatible("HE-AACv2")),
                _ => Ok(AudioCodecKind::Incompatible("AAC-Unsupported")),
            }
        }
        _ => Ok(AudioCodecKind::Incompatible("mp4a-unsupported-oti")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn make_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let len = (8 + payload.len()) as u32;
        let mut v = Vec::with_capacity(len as usize);
        v.extend_from_slice(&len.to_be_bytes());
        v.extend_from_slice(fourcc);
        v.extend_from_slice(payload);
        v
    }

    fn make_full_box(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
        let mut p = Vec::with_capacity(4 + payload.len());
        p.push(version);
        p.extend_from_slice(&flags.to_be_bytes()[1..4]);
        p.extend_from_slice(payload);
        make_box(fourcc, &p)
    }

    fn make_ftyp(major: &[u8; 4]) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(major);
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"isom");
        make_box(b"ftyp", &p)
    }

    fn make_mvhd(timescale: u32, duration: u32) -> Vec<u8> {
        let mut p = vec![0u8; 96];
        p[8..12].copy_from_slice(&timescale.to_be_bytes());
        p[12..16].copy_from_slice(&duration.to_be_bytes());
        make_full_box(b"mvhd", 0, 0, &p)
    }

    fn make_tkhd(track_id: u32) -> Vec<u8> {
        let mut p = vec![0u8; 80];
        p[8..12].copy_from_slice(&track_id.to_be_bytes());
        make_full_box(b"tkhd", 0, 3, &p)
    }

    fn make_mdhd(timescale: u32, duration: u32) -> Vec<u8> {
        let mut p = vec![0u8; 20];
        p[8..12].copy_from_slice(&timescale.to_be_bytes());
        p[12..16].copy_from_slice(&duration.to_be_bytes());
        make_full_box(b"mdhd", 0, 0, &p)
    }

    fn make_hdlr(handler: &[u8; 4]) -> Vec<u8> {
        let mut p = vec![0u8; 20];
        p[4..8].copy_from_slice(handler);
        make_full_box(b"hdlr", 0, 0, &p)
    }

    fn make_avcc(profile: u8, level: u8, high_ext: Option<(u8, u8, u8)>) -> Vec<u8> {
        let mut p = vec![1, profile, 0, level, 0xFF, 0xE0, 0x00];
        if let Some((chroma, luma_m8, chroma_m8)) = high_ext {
            p.push(0xFC | (chroma & 0x03));
            p.push(0xF8 | (luma_m8 & 0x07));
            p.push(0xF8 | (chroma_m8 & 0x07));
            p.push(0x00);
        }
        make_box(b"avcC", &p)
    }

    fn make_video_trak(
        track_id: u32,
        codec: &[u8; 4],
        codec_box: &[u8],
        timescale: u32,
        sample_count: u32,
        sample_delta: u32,
    ) -> Vec<u8> {
        let mut sample_entry_payload = vec![0u8; 78];
        sample_entry_payload.extend_from_slice(codec_box);
        let sample_entry = make_box(codec, &sample_entry_payload);

        let mut stsd_p = Vec::new();
        stsd_p.extend_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&sample_entry);
        let stsd = make_full_box(b"stsd", 0, 0, &stsd_p);

        let mut stts_p = Vec::new();
        stts_p.extend_from_slice(&1u32.to_be_bytes());
        stts_p.extend_from_slice(&sample_count.to_be_bytes());
        stts_p.extend_from_slice(&sample_delta.to_be_bytes());
        let stts = make_full_box(b"stts", 0, 0, &stts_p);

        let mut stco_p = Vec::new();
        stco_p.extend_from_slice(&1u32.to_be_bytes());
        stco_p.extend_from_slice(&1000u32.to_be_bytes());
        let stco = make_full_box(b"stco", 0, 0, &stco_p);

        let mut stbl_p = Vec::new();
        stbl_p.extend_from_slice(&stsd);
        stbl_p.extend_from_slice(&stts);
        stbl_p.extend_from_slice(&stco);
        let stbl = make_box(b"stbl", &stbl_p);
        let minf = make_box(b"minf", &stbl);

        let mut mdia_p = Vec::new();
        mdia_p.extend_from_slice(&make_mdhd(timescale, sample_count * sample_delta));
        mdia_p.extend_from_slice(&make_hdlr(b"vide"));
        mdia_p.extend_from_slice(&minf);
        let mdia = make_box(b"mdia", &mdia_p);

        let mut trak_p = Vec::new();
        trak_p.extend_from_slice(&make_tkhd(track_id));
        trak_p.extend_from_slice(&mdia);
        make_box(b"trak", &trak_p)
    }

    fn make_esds(oti: u8, asc: Option<&[u8]>) -> Vec<u8> {
        let mut dec = vec![oti, 0x15, 0x00, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0];
        if let Some(a) = asc {
            dec.push(0x05);
            dec.push(a.len() as u8);
            dec.extend_from_slice(a);
        }
        let mut es = vec![0x00, 0x01, 0x00, 0x04, dec.len() as u8];
        es.extend_from_slice(&dec);
        let mut p = vec![0x03, es.len() as u8];
        p.extend_from_slice(&es);
        make_full_box(b"esds", 0, 0, &p)
    }

    fn make_audio_trak(track_id: u32, codec: &[u8; 4], child_box: Option<&[u8]>) -> Vec<u8> {
        let mut entry_p = vec![0u8; 28];
        if let Some(cb) = child_box {
            entry_p.extend_from_slice(cb);
        }
        let entry = make_box(codec, &entry_p);
        let mut stsd_p = Vec::new();
        stsd_p.extend_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&entry);
        let stsd = make_full_box(b"stsd", 0, 0, &stsd_p);

        let mut stco_p = Vec::new();
        stco_p.extend_from_slice(&1u32.to_be_bytes());
        stco_p.extend_from_slice(&1000u32.to_be_bytes());
        let stco = make_full_box(b"stco", 0, 0, &stco_p);

        let mut stbl_p = Vec::new();
        stbl_p.extend_from_slice(&stsd);
        stbl_p.extend_from_slice(&stco);
        let stbl = make_box(b"stbl", &stbl_p);
        let minf = make_box(b"minf", &stbl);

        let mut mdia_p = Vec::new();
        mdia_p.extend_from_slice(&make_mdhd(48_000, 48_000));
        mdia_p.extend_from_slice(&make_hdlr(b"soun"));
        mdia_p.extend_from_slice(&minf);
        let mdia = make_box(b"mdia", &mdia_p);

        let mut trak_p = Vec::new();
        trak_p.extend_from_slice(&make_tkhd(track_id));
        trak_p.extend_from_slice(&mdia);
        make_box(b"trak", &trak_p)
    }

    fn make_mp4(moov_payload: &[u8], mdat_payload: &[u8]) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&make_ftyp(b"isom"));
        buf.extend_from_slice(&make_box(b"moov", moov_payload));
        buf.extend_from_slice(&make_box(b"mdat", mdat_payload));
        buf
    }

    fn inspect_bytes(bytes: &[u8]) -> Result<MediaInspection, (ErrorCode, String)> {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(bytes).unwrap();
        tmp.flush().unwrap();
        inspect_mp4(tmp.as_file(), bytes.len() as u64, "test.mp4")
    }

    #[test]
    fn allowlist_h264_high_8bit_and_aac_lc() {
        let mut moov = make_mvhd(1000, 10000);
        moov.extend_from_slice(&make_video_trak(
            1,
            b"avc1",
            &make_avcc(100, 41, Some((1, 0, 0))),
            30_000,
            300,
            1000,
        ));
        moov.extend_from_slice(&make_audio_trak(2, b"mp4a", Some(&make_esds(0x40, Some(&[0x12, 0x10])))));
        let res = inspect_bytes(&make_mp4(&moov, &[0u8; 64])).unwrap();
        assert_eq!(res.codec_summary, "H.264 High L4.1 + AAC-LC");
        assert!(res.warnings.is_empty());
        assert!(!res.force_faststart);
    }

    #[test]
    fn short_avcc_baseline_and_main_do_not_read_ext() {
        for profile in [66u8, 77u8] {
            let mut moov = make_mvhd(1000, 1000);
            moov.extend_from_slice(&make_video_trak(
                1,
                b"avc1",
                &make_avcc(profile, 31, None),
                24_000,
                24,
                1000,
            ));
            let res = inspect_bytes(&make_mp4(&moov, &[0u8; 16])).unwrap();
            assert!(res.selected_audio_track_id.is_none());
        }
    }

    #[test]
    fn rejects_hi10p_422_444_and_high_10bit() {
        for (profile, ext) in [
            (110u8, None),
            (122u8, None),
            (244u8, None),
            (100u8, Some((1, 2, 2))),
        ] {
            let mut moov = make_mvhd(1000, 1000);
            moov.extend_from_slice(&make_video_trak(
                1,
                b"avc1",
                &make_avcc(profile, 40, ext),
                24_000,
                24,
                1000,
            ));
            let err = inspect_bytes(&make_mp4(&moov, &[0u8; 16])).unwrap_err();
            assert_eq!(err.0, ErrorCode::ErrMediaVideoCodecUnsupported);
        }
    }

    #[test]
    fn rejects_he_aac_and_opus() {
        let mut moov_he = make_mvhd(1000, 1000);
        moov_he.extend_from_slice(&make_video_trak(1, b"avc1", &make_avcc(77, 40, None), 24_000, 24, 1000));
        moov_he.extend_from_slice(&make_audio_trak(2, b"mp4a", Some(&make_esds(0x40, Some(&[0x2B, 0x10])))));
        assert_eq!(
            inspect_bytes(&make_mp4(&moov_he, &[0u8; 16])).unwrap_err().0,
            ErrorCode::ErrMediaAudioCodecUnsupported
        );

        let mut moov_opus = make_mvhd(1000, 1000);
        moov_opus.extend_from_slice(&make_video_trak(1, b"avc1", &make_avcc(77, 40, None), 24_000, 24, 1000));
        moov_opus.extend_from_slice(&make_audio_trak(2, b"Opus", None));
        assert_eq!(
            inspect_bytes(&make_mp4(&moov_opus, &[0u8; 16])).unwrap_err().0,
            ErrorCode::ErrMediaAudioCodecUnsupported
        );
    }

    #[test]
    fn rejects_moov_over_32mb_without_reading() {
        let mut buf = make_ftyp(b"isom");
        let huge_size = (MAX_MOOV_BYTES + 1) as u32;
        buf.extend_from_slice(&huge_size.to_be_bytes());
        buf.extend_from_slice(b"moov");
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(&buf).unwrap();
        tmp.flush().unwrap();
        let fake_file_size = (buf.len() as u64) + MAX_MOOV_BYTES;
        let err = inspect_mp4(tmp.as_file(), fake_file_size, "big.mp4").unwrap_err();
        assert_eq!(err.0, ErrorCode::ErrMediaMp4MoovTooLarge);
    }

    #[test]
    fn rejects_moof_mvex_multi_mdat_no_video_saio_iloc() {
        // moof
        let mut moof = make_ftyp(b"isom");
        moof.extend_from_slice(&make_box(b"moof", &[0u8; 8]));
        assert_eq!(inspect_bytes(&moof).unwrap_err().0, ErrorCode::ErrMediaContainerUnsupported);

        // mvex
        let mut mvex_moov = make_mvhd(1000, 1000);
        mvex_moov.extend_from_slice(&make_box(b"mvex", &[0u8; 4]));
        assert_eq!(
            inspect_bytes(&make_mp4(&mvex_moov, &[0u8; 8])).unwrap_err().0,
            ErrorCode::ErrMediaContainerUnsupported
        );

        // multi-mdat
        let mut moov = make_mvhd(1000, 1000);
        moov.extend_from_slice(&make_video_trak(1, b"avc1", &make_avcc(66, 30, None), 24_000, 24, 1000));
        let mut multi = make_mp4(&moov, &[0u8; 8]);
        multi.extend_from_slice(&make_box(b"mdat", &[0u8; 8]));
        assert_eq!(inspect_bytes(&multi).unwrap_err().0, ErrorCode::ErrMediaContainerUnsupported);

        // no video
        let mut no_vid = make_mvhd(1000, 1000);
        no_vid.extend_from_slice(&make_audio_trak(1, b"mp4a", Some(&make_esds(0x40, Some(&[0x12, 0x10])))));
        assert_eq!(
            inspect_bytes(&make_mp4(&no_vid, &[0u8; 8])).unwrap_err().0,
            ErrorCode::ErrMediaContainerUnsupported
        );

        // iloc in meta inside moov
        let mut iloc_moov = make_mvhd(1000, 1000);
        let iloc = make_box(b"iloc", &[0u8; 4]);
        iloc_moov.extend_from_slice(&make_full_box(b"meta", 0, 0, &iloc));
        assert_eq!(
            inspect_bytes(&make_mp4(&iloc_moov, &[0u8; 8])).unwrap_err().0,
            ErrorCode::ErrMediaContainerUnsupported
        );

        // saio in stbl
        let saio = make_full_box(b"saio", 0, 0, &[0u8; 4]);
        let stbl = make_box(b"stbl", &saio);
        let minf = make_box(b"minf", &stbl);
        let mut mdia_p = make_mdhd(1000, 1000);
        mdia_p.extend_from_slice(&make_hdlr(b"vide"));
        mdia_p.extend_from_slice(&minf);
        let mdia = make_box(b"mdia", &mdia_p);
        let mut trak_p = make_tkhd(1);
        trak_p.extend_from_slice(&mdia);
        let mut saio_moov = make_mvhd(1000, 1000);
        saio_moov.extend_from_slice(&make_box(b"trak", &trak_p));
        assert_eq!(
            inspect_bytes(&make_mp4(&saio_moov, &[0u8; 8])).unwrap_err().0,
            ErrorCode::ErrMediaContainerUnsupported
        );
    }

    #[test]
    fn rejects_avi_wmv_flv_magic() {
        let avi = b"RIFF\x00\x00\x00\x00AVI LIST\x00\x00\x00\x00";
        assert_eq!(inspect_bytes(avi).unwrap_err().0, ErrorCode::ErrMediaContainerUnsupported);
        assert_eq!(inspect_bytes(&ASF_WMV_MAGIC).unwrap_err().0, ErrorCode::ErrMediaContainerUnsupported);
        let flv = b"FLV\x01\x05\x00\x00\x00\x09\x00\x00\x00\x00";
        assert_eq!(inspect_bytes(flv).unwrap_err().0, ErrorCode::ErrMediaContainerUnsupported);
    }

    #[test]
    fn ac3_only_sets_pending_probe_and_secondary_aac_forces_faststart() {
        // Single AC-3
        let mut moov_single = make_mvhd(1000, 1000);
        moov_single.extend_from_slice(&make_video_trak(1, b"avc1", &make_avcc(77, 40, None), 24_000, 24, 1000));
        moov_single.extend_from_slice(&make_audio_trak(2, b"ac-3", None));
        let single = inspect_bytes(&make_mp4(&moov_single, &[0u8; 16])).unwrap();
        assert!(single.needs_ac3_check);
        assert!(!single.force_faststart);
        assert!(single
            .warnings
            .iter()
            .any(|w| w.code == WarnCode::WarnPendingCapabilityProbe.as_str()));

        // Primary AC-3 + Secondary AAC-LC
        let mut moov_multi = make_mvhd(1000, 1000);
        moov_multi.extend_from_slice(&make_video_trak(1, b"avc1", &make_avcc(77, 40, None), 24_000, 24, 1000));
        moov_multi.extend_from_slice(&make_audio_trak(2, b"ac-3", None));
        moov_multi.extend_from_slice(&make_audio_trak(3, b"mp4a", Some(&make_esds(0x40, Some(&[0x12, 0x10])))));
        let multi = inspect_bytes(&make_mp4(&moov_multi, &[0u8; 16])).unwrap();
        assert_eq!(multi.selected_audio_track_id, Some(3));
        assert!(multi.force_faststart);
        assert!(!multi.needs_ac3_check);
        assert_eq!(multi.drop_track_ids, vec![2]);
        assert_eq!(multi.codec_summary, "H.264 Main L4.0 + AAC-LC");
    }

    #[test]
    fn high_profile_or_fps_warning() {
        let mut moov = make_mvhd(1000, 1000);
        moov.extend_from_slice(&make_video_trak(
            1,
            b"avc1",
            &make_avcc(100, 42, Some((1, 0, 0))),
            60_000,
            60,
            1000,
        ));
        let res = inspect_bytes(&make_mp4(&moov, &[0u8; 16])).unwrap();
        assert!(res
            .warnings
            .iter()
            .any(|w| w.code == WarnCode::WarnMediaHighProfileOrFps.as_str()));
    }

    fn encode_mdhd_lang(lang: &[u8; 3]) -> u16 {
        let c1 = u16::from(lang[0].wrapping_sub(0x60) & 0x1F);
        let c2 = u16::from(lang[1].wrapping_sub(0x60) & 0x1F);
        let c3 = u16::from(lang[2].wrapping_sub(0x60) & 0x1F);
        (c1 << 10) | (c2 << 5) | c3
    }

    fn make_mdhd_with_lang(timescale: u32, duration: u32, lang: &[u8; 3]) -> Vec<u8> {
        let mut p = vec![0u8; 20];
        p[8..12].copy_from_slice(&timescale.to_be_bytes());
        p[12..16].copy_from_slice(&duration.to_be_bytes());
        p[16..18].copy_from_slice(&encode_mdhd_lang(lang).to_be_bytes());
        make_full_box(b"mdhd", 0, 0, &p)
    }

    fn make_video_trak_stts(
        track_id: u32,
        timescale: u32,
        stts_entries: &[(u32, u32)],
    ) -> Vec<u8> {
        let mut sample_entry_payload = vec![0u8; 78];
        sample_entry_payload.extend_from_slice(&make_avcc(77, 40, None));
        let sample_entry = make_box(b"avc1", &sample_entry_payload);

        let mut stsd_p = Vec::new();
        stsd_p.extend_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&sample_entry);
        let stsd = make_full_box(b"stsd", 0, 0, &stsd_p);

        let mut stts_p = Vec::new();
        stts_p.extend_from_slice(&(stts_entries.len() as u32).to_be_bytes());
        let mut total_dur = 0u32;
        for &(count, delta) in stts_entries {
            stts_p.extend_from_slice(&count.to_be_bytes());
            stts_p.extend_from_slice(&delta.to_be_bytes());
            total_dur = total_dur.saturating_add(count.saturating_mul(delta));
        }
        let stts = make_full_box(b"stts", 0, 0, &stts_p);

        let mut stco_p = Vec::new();
        stco_p.extend_from_slice(&1u32.to_be_bytes());
        stco_p.extend_from_slice(&1000u32.to_be_bytes());
        let stco = make_full_box(b"stco", 0, 0, &stco_p);

        let mut stbl_p = Vec::new();
        stbl_p.extend_from_slice(&stsd);
        stbl_p.extend_from_slice(&stts);
        stbl_p.extend_from_slice(&stco);
        let stbl = make_box(b"stbl", &stbl_p);
        let minf = make_box(b"minf", &stbl);

        let mut mdia_p = Vec::new();
        mdia_p.extend_from_slice(&make_mdhd(timescale, total_dur));
        mdia_p.extend_from_slice(&make_hdlr(b"vide"));
        mdia_p.extend_from_slice(&minf);
        let mdia = make_box(b"mdia", &mdia_p);

        let mut trak_p = Vec::new();
        trak_p.extend_from_slice(&make_tkhd(track_id));
        trak_p.extend_from_slice(&mdia);
        make_box(b"trak", &trak_p)
    }

    fn make_tx3g_trak(
        track_id: u32,
        lang: &[u8; 3],
        timescale: u32,
        sample_offset: u32,
        sample_sizes: &[u32],
        stts_entries: &[(u32, u32)],
    ) -> Vec<u8> {
        let entry = make_box(b"tx3g", &[0u8; 24]);
        let mut stsd_p = Vec::new();
        stsd_p.extend_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&entry);
        let stsd = make_full_box(b"stsd", 0, 0, &stsd_p);

        let mut stts_p = Vec::new();
        stts_p.extend_from_slice(&(stts_entries.len() as u32).to_be_bytes());
        let mut total_dur = 0u32;
        for &(count, delta) in stts_entries {
            stts_p.extend_from_slice(&count.to_be_bytes());
            stts_p.extend_from_slice(&delta.to_be_bytes());
            total_dur = total_dur.saturating_add(count.saturating_mul(delta));
        }
        let stts = make_full_box(b"stts", 0, 0, &stts_p);

        let mut stsc_p = Vec::new();
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes()); // first_chunk = 1
        stsc_p.extend_from_slice(&(sample_sizes.len() as u32).to_be_bytes()); // samples_per_chunk
        stsc_p.extend_from_slice(&1u32.to_be_bytes()); // sample_description_index = 1
        let stsc = make_full_box(b"stsc", 0, 0, &stsc_p);

        let mut stsz_p = Vec::new();
        stsz_p.extend_from_slice(&0u32.to_be_bytes()); // default sample_size = 0
        stsz_p.extend_from_slice(&(sample_sizes.len() as u32).to_be_bytes());
        for &sz in sample_sizes {
            stsz_p.extend_from_slice(&sz.to_be_bytes());
        }
        let stsz = make_full_box(b"stsz", 0, 0, &stsz_p);

        let mut stco_p = Vec::new();
        stco_p.extend_from_slice(&1u32.to_be_bytes());
        stco_p.extend_from_slice(&sample_offset.to_be_bytes());
        let stco = make_full_box(b"stco", 0, 0, &stco_p);

        let mut stbl_p = Vec::new();
        stbl_p.extend_from_slice(&stsd);
        stbl_p.extend_from_slice(&stts);
        stbl_p.extend_from_slice(&stsc);
        stbl_p.extend_from_slice(&stsz);
        stbl_p.extend_from_slice(&stco);
        let stbl = make_box(b"stbl", &stbl_p);
        let minf = make_box(b"minf", &stbl);

        let mut mdia_p = Vec::new();
        mdia_p.extend_from_slice(&make_mdhd_with_lang(timescale, total_dur, lang));
        mdia_p.extend_from_slice(&make_hdlr(b"sbtl"));
        mdia_p.extend_from_slice(&minf);
        let mdia = make_box(b"mdia", &mdia_p);

        let mut trak_p = Vec::new();
        trak_p.extend_from_slice(&make_tkhd(track_id));
        trak_p.extend_from_slice(&mdia);
        make_box(b"trak", &trak_p)
    }

    fn make_tx3g_sample(text: &[u8], trailing_boxes: &[u8]) -> Vec<u8> {
        let mut s = Vec::with_capacity(2 + text.len() + trailing_boxes.len());
        s.extend_from_slice(&(text.len() as u16).to_be_bytes());
        s.extend_from_slice(text);
        s.extend_from_slice(trailing_boxes);
        s
    }

    #[test]
    fn populates_nominal_fps_milli_and_is_vfr_cbr_vs_vfr() {
        // CBR 23.976 fps (24000 / 1001)
        let mut moov_cbr = make_mvhd(1000, 10_000);
        moov_cbr.extend_from_slice(&make_video_trak_stts(1, 24_000, &[(240, 1001)]));
        let cbr = inspect_bytes(&make_mp4(&moov_cbr, &[0u8; 16])).unwrap();
        assert_eq!(cbr.nominal_fps_milli, Some(23_976));
        assert!(!cbr.is_vfr);

        // VFR with differing deltas (1000 and 2000)
        let mut moov_vfr = make_mvhd(1000, 10_000);
        moov_vfr.extend_from_slice(&make_video_trak_stts(1, 24_000, &[(10, 1000), (10, 2000)]));
        let vfr = inspect_bytes(&make_mp4(&moov_vfr, &[0u8; 16])).unwrap();
        assert_eq!(vfr.nominal_fps_milli, Some(16_000));
        assert!(vfr.is_vfr);
    }

    #[test]
    fn detects_tx3g_tracks_selects_spanish_and_extracts_srt_stripping_style_boxes() {
        let ftyp = make_ftyp(b"isom");
        let styl_box = make_box(b"styl", &[0, 1, 0, 0, 0, 4, 0, 1, 1, 12, 255, 255, 255, 255]);
        let eng_s1 = make_tx3g_sample(b"Hello", &styl_box);
        let spa_s1 = make_tx3g_sample("Hola mundo".as_bytes(), &styl_box);
        let spa_empty = make_tx3g_sample(b"", &[]);
        // UTF-16 BE BOM sample: "¡Adiós!"
        let mut utf16_be = vec![0xFE, 0xFF];
        for unit in "¡Adiós!".encode_utf16() {
            utf16_be.extend_from_slice(&unit.to_be_bytes());
        }
        let spa_s3 = make_tx3g_sample(&utf16_be, &styl_box);

        let mut mdat_payload = Vec::new();
        let eng_off_rel = mdat_payload.len();
        mdat_payload.extend_from_slice(&eng_s1);
        let spa_off_rel = mdat_payload.len();
        mdat_payload.extend_from_slice(&spa_s1);
        mdat_payload.extend_from_slice(&spa_empty);
        let spa_s3_len = spa_s3.len() as u32;
        mdat_payload.extend_from_slice(&spa_s3);

        // First pass to compute exact moov length and absolute mdat payload start.
        let mut moov_dummy = make_mvhd(1000, 10_000);
        moov_dummy.extend_from_slice(&make_video_trak_stts(1, 24_000, &[(24, 1000)]));
        moov_dummy.extend_from_slice(&make_tx3g_trak(
            2,
            b"eng",
            1000,
            0,
            &[eng_s1.len() as u32],
            &[(1, 2000)],
        ));
        moov_dummy.extend_from_slice(&make_tx3g_trak(
            3,
            b"spa",
            1000,
            0,
            &[spa_s1.len() as u32, spa_empty.len() as u32, spa_s3_len],
            &[(1, 2000), (1, 1000), (1, 2500)],
        ));
        let mdat_payload_start = (ftyp.len() + 8 + moov_dummy.len() + 8) as u32;

        let mut moov = make_mvhd(1000, 10_000);
        moov.extend_from_slice(&make_video_trak_stts(1, 24_000, &[(24, 1000)]));
        moov.extend_from_slice(&make_tx3g_trak(
            2,
            b"eng",
            1000,
            mdat_payload_start + eng_off_rel as u32,
            &[eng_s1.len() as u32],
            &[(1, 2000)],
        ));
        moov.extend_from_slice(&make_tx3g_trak(
            3,
            b"spa",
            1000,
            mdat_payload_start + spa_off_rel as u32,
            &[spa_s1.len() as u32, spa_empty.len() as u32, spa_s3_len],
            &[(1, 2000), (1, 1000), (1, 2500)],
        ));

        let mp4 = make_mp4(&moov, &mdat_payload);
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(&mp4).unwrap();
        tmp.flush().unwrap();

        let inspection = inspect_mp4(tmp.as_file(), mp4.len() as u64, "subs.mp4").unwrap();
        assert_eq!(inspection.tx3g_tracks.len(), 2);
        assert_eq!(inspection.tx3g_tracks[0].language, "eng");
        assert_eq!(inspection.tx3g_tracks[1].language, "spa");

        let preferred = select_preferred_tx3g_track(&inspection.tx3g_tracks).unwrap();
        assert_eq!(preferred.track_id, 3);
        assert_eq!(preferred.language, "spa");

        let srt_bytes = extract_tx3g_track_as_srt(tmp.as_file(), preferred).unwrap();
        assert!(!srt_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let srt = String::from_utf8(srt_bytes).unwrap();
        assert_eq!(
            srt,
            "1\n00:00:00,000 --> 00:00:02,000\nHola mundo\n\n2\n00:00:03,000 --> 00:00:05,500\n¡Adiós!\n\n"
        );
        assert!(!srt.contains("styl"));
    }

    #[test]
    fn extract_tx3g_rejects_over_10mb_before_allocating() {
        let tmp = NamedTempFile::new().unwrap();
        let track = Mp4Tx3gTrackInfo {
            track_id: 2,
            language: "spa".to_string(),
            sample_offsets: vec![0, 1],
            sample_sizes: vec![MAX_SUBTITLE_BYTES as u32, 1],
            sample_times_ms: vec![(0, 1000), (1000, 2000)],
        };
        let err = extract_tx3g_track_as_srt(tmp.as_file(), &track).unwrap_err();
        assert_eq!(err.code, ErrorCode::ErrSubTooLarge.as_str());
    }
}

use std::sync::Arc;

use crate::mkv_demux::{self, MkvPacket};
use crate::mpegts_mux::{
    self, MpegTsMuxer, TS_PACKET_SIZE,
};
use crate::types::{
    ErrorCode, ErrorDto, HlsSegmentSpec, MkvAudioCodec, MkvMetadata, MkvSession,
};

/// Duración mínima objetivo de un segmento Virtual VOD HLS v3 (2 segundos en ns).
pub const TARGET_SEGMENT_MIN_NS: u64 = 2_000_000_000;
/// Duración máxima ideal de un segmento Virtual VOD HLS v3 (4 segundos en ns).
/// No se cortan GOPs reales mayores (ej. 8–10 s) para preservar alineación IDR.
pub const TARGET_SEGMENT_MAX_NS: u64 = 4_000_000_000;

/// Fallback de duración de cuadro en ticks de 90 kHz (~30 fps) si `default_duration_ns` no está presente.
const DEFAULT_FRAME_DUR_90K: u64 = 3_000;
/// Fallback de duración de segmento final en ns cuando `duration_ms` es nulo o no supera el último cue.
const DEFAULT_FINAL_SEG_DUR_NS: u64 = 1_000_000_000;

/// Agrupa los `Cues` IDR del MKV en segmentos objetivo `2–4 s` alineados a keyframes.
/// Si `metadata.cues` está vacío, devuelve `Vec::new()`.
pub fn build_hls_segments(metadata: &MkvMetadata) -> Vec<HlsSegmentSpec> {
    if metadata.cues.is_empty() {
        return Vec::new();
    }

    let total_duration_ns = metadata.duration_ms.map(|ms| ms.saturating_mul(1_000_000));
    let mut segments = Vec::new();
    let mut seg_start = &metadata.cues[0];
    let mut next_index: u32 = 0;

    for cue in metadata.cues.iter().skip(1) {
        if cue.time_ns <= seg_start.time_ns {
            continue;
        }
        let elapsed_ns = cue.time_ns.saturating_sub(seg_start.time_ns);
        if elapsed_ns >= TARGET_SEGMENT_MIN_NS {
            let duration_ms = ns_to_duration_ms_nonzero(elapsed_ns);
            segments.push(HlsSegmentSpec {
                index: next_index,
                start_time_ns: seg_start.time_ns,
                end_time_ns: cue.time_ns,
                duration_ms,
                start_cluster_pos: seg_start.cluster_pos,
                end_cluster_pos: Some(cue.cluster_pos),
            });
            next_index = next_index.saturating_add(1);
            seg_start = cue;
        }
    }

    let last_cue_time_ns = metadata
        .cues
        .last()
        .map(|c| c.time_ns)
        .unwrap_or(seg_start.time_ns);
    let fallback_dur_ns = metadata
        .video
        .default_duration_ns
        .filter(|&d| d > 0)
        .unwrap_or(DEFAULT_FINAL_SEG_DUR_NS);

    let end_time_ns = match total_duration_ns {
        Some(total_ns) if total_ns > seg_start.time_ns => total_ns,
        _ if last_cue_time_ns > seg_start.time_ns => last_cue_time_ns,
        _ => seg_start.time_ns.saturating_add(fallback_dur_ns),
    };

    let final_elapsed_ns = end_time_ns.saturating_sub(seg_start.time_ns);
    segments.push(HlsSegmentSpec {
        index: next_index,
        start_time_ns: seg_start.time_ns,
        end_time_ns,
        duration_ms: ns_to_duration_ms_nonzero(final_elapsed_ns),
        start_cluster_pos: seg_start.cluster_pos,
        end_cluster_pos: None,
    });

    segments
}

/// Renderiza una media playlist Virtual VOD HLS v3 directa en RAM.
/// Nunca emite `#EXT-X-MEDIA` ni `#EXT-X-INDEPENDENT-SEGMENTS`.
pub fn render_master_m3u8(
    _session_id: &str,
    segments: &[HlsSegmentSpec],
) -> Result<String, ErrorDto> {
    if segments.is_empty() {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvNoCues,
            "MKV container has no Cues index; cannot render HLS playlist",
        ));
    }

    let max_duration_ms = segments.iter().map(|s| s.duration_ms).max().unwrap_or(0);
    let target_duration_secs = ((max_duration_ms.saturating_add(999)) / 1_000).max(1);

    let mut out = String::with_capacity(128 + segments.len() * 40);
    out.push_str("#EXTM3U\n");
    out.push_str("#EXT-X-VERSION:3\n");
    out.push_str(&format!("#EXT-X-TARGETDURATION:{target_duration_secs}\n"));
    out.push_str("#EXT-X-MEDIA-SEQUENCE:0\n");
    out.push_str("#EXT-X-PLAYLIST-TYPE:VOD\n");

    for seg in segments {
        let dur_secs = (seg.duration_ms as f64) / 1_000.0;
        out.push_str(&format!("#EXTINF:{dur_secs:.3},\n"));
        out.push_str(&format!("seg_{}.ts\n", seg.index));
    }

    out.push_str("#EXT-X-ENDLIST\n");
    Ok(out)
}

/// Remultiplexa en RAM el segmento `segment_index` a MPEG-TS (188 bytes por paquete).
/// Aplica verificación fail-fast estricta `< MAX_HLS_SEGMENT_RAM_BYTES` (15 MB) antes de alocar/añadir.
pub fn remux_hls_segment_ts(
    session: &MkvSession,
    segment_index: usize,
) -> Result<Vec<u8>, ErrorDto> {
    let segment = session
        .segments
        .iter()
        .find(|s| s.index as usize == segment_index)
        .or_else(|| session.segments.get(segment_index))
        .ok_or_else(|| {
            ErrorDto::new(
                ErrorCode::ErrMediaMkvParseFailed,
                format!("HLS segment {segment_index} not found"),
            )
        })?;

    let packets = mkv_demux::read_packets_for_segment(
        Arc::clone(&session.file),
        session.file_size,
        &session.metadata,
        segment,
    )?;

    remux_packets_to_ts(&session.metadata, &packets)
}

/// Empaqueta una secuencia de [`MkvPacket`] ya leídos en un segmento MPEG-TS independiente.
/// Cada segmento comienza con `PAT` + `PMT` (`CC = 0`) y cumple estrictamente `< 15 MB` en RAM.
pub fn remux_packets_to_ts(
    metadata: &MkvMetadata,
    packets: &[MkvPacket],
) -> Result<Vec<u8>, ErrorDto> {
    // Evaluación fail-fast preliminar antes de alocar buffers de Annex-B / PES.
    let mut est_raw_bytes: usize = TS_PACKET_SIZE * 2; // PAT + PMT
    let mut video_pts_90k = Vec::new();
    for pkt in packets {
        let extra = pkt.data.len().saturating_add(TS_PACKET_SIZE);
        mpegts_mux::check_segment_ram_limit(est_raw_bytes, extra).map_err(segment_too_large)?;
        est_raw_bytes = est_raw_bytes.saturating_add(extra);
        if pkt.is_video {
            video_pts_90k.push(pkt.pts_90k);
        }
    }

    let default_frame_dur_90k = metadata
        .video
        .default_duration_ns
        .map(mpegts_mux::ns_to_90k)
        .filter(|&d| d > 0)
        .unwrap_or(DEFAULT_FRAME_DUR_90K);

    let video_dts_90k = mpegts_mux::compute_monotonic_dts(
        &video_pts_90k,
        metadata.video.max_num_reorder_frames,
        default_frame_dur_90k,
    );

    let audio_codec = metadata.audio.as_ref().map(|a| a.codec);
    let mut mux = MpegTsMuxer::new(audio_codec);
    mux.reset_for_segment();

    let mut out = Vec::with_capacity(est_raw_bytes.min(512 * 1024));
    mpegts_mux::check_segment_ram_limit(out.len(), TS_PACKET_SIZE * 2)
        .map_err(segment_too_large)?;
    mux.emit_pat_pmt(&mut out);

    let mut video_idx = 0usize;
    let mut pes_buf = Vec::new();

    for pkt in packets {
        pes_buf.clear();
        if pkt.is_video {
            mpegts_mux::check_segment_ram_limit(out.len(), pkt.data.len())
                .map_err(segment_too_large)?;

            let annex_b = mpegts_mux::avcc_to_annex_b_with_nal_size(
                &pkt.data,
                metadata.video.nal_length_size,
                &metadata.video.sps_list,
                &metadata.video.pps_list,
            )
            .map_err(|code| {
                ErrorDto::new(code, "failed converting H.264 AVCC access unit to Annex-B")
            })?;

            // Estimación conservadora antes de packetizar en TS de 188 bytes.
            let est_pes_ts = estimate_ts_size(annex_b.len());
            mpegts_mux::check_segment_ram_limit(out.len(), est_pes_ts)
                .map_err(segment_too_large)?;

            let dts_90k = video_dts_90k[video_idx];
            video_idx += 1;
            mux.write_video_pes(&annex_b, pkt.pts_90k, dts_90k, pkt.is_keyframe, &mut pes_buf);
        } else if let Some(audio) = metadata.audio.as_ref() {
            let est_pes_ts = estimate_ts_size(pkt.data.len().saturating_add(7));
            mpegts_mux::check_segment_ram_limit(out.len(), est_pes_ts)
                .map_err(segment_too_large)?;

            let adts = if audio.codec == MkvAudioCodec::AacLc {
                let freq_idx = audio
                    .sampling_frequency_index
                    .or_else(|| mpegts_mux::sample_rate_to_adts_index(audio.sample_rate))
                    .ok_or_else(|| {
                        ErrorDto::new(
                            ErrorCode::ErrMediaMkvParseFailed,
                            format!("unsupported AAC sample rate {}", audio.sample_rate),
                        )
                    })?;
                Some(
                    mpegts_mux::build_adts_header(pkt.data.len(), freq_idx, audio.channels)
                        .map_err(|code| {
                            ErrorDto::new(code, "failed building AAC-LC ADTS header")
                        })?,
                )
            } else {
                None
            };

            mux.write_audio_pes(audio.codec, &pkt.data, pkt.pts_90k, adts, &mut pes_buf)
                .map_err(|code| ErrorDto::new(code, "failed muxing audio PES packet"))?;
        } else {
            continue;
        }

        mpegts_mux::check_segment_ram_limit(out.len(), pes_buf.len())
            .map_err(segment_too_large)?;
        out.extend_from_slice(&pes_buf);
    }

    if out.len() % TS_PACKET_SIZE != 0 {
        return Err(ErrorDto::new(
            ErrorCode::ErrInternal,
            format!(
                "MPEG-TS segment size {} is not a multiple of {TS_PACKET_SIZE}",
                out.len()
            ),
        ));
    }

    Ok(out)
}

#[inline]
fn ns_to_duration_ms_nonzero(ns: u64) -> u64 {
    if ns == 0 {
        0
    } else {
        ((ns.saturating_add(500_000)) / 1_000_000).max(1)
    }
}

#[inline]
fn estimate_ts_size(payload_len: usize) -> usize {
    // PES header <= 19 B + adaptation/PCR <= 8 B; cada paquete TS transporta hasta 184 B.
    let pes_total = payload_len.saturating_add(27);
    let ts_packets = (pes_total.saturating_add(183)) / 184;
    ts_packets.saturating_mul(TS_PACKET_SIZE)
}

#[inline]
fn segment_too_large(_code: ErrorCode) -> ErrorDto {
    ErrorDto::new(
        ErrorCode::ErrMediaMkvSegmentTooLarge,
        "HLS segment GOP exceeds 15 MB RAM budget",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mpegts_mux::{PID_PAT, PID_PMT, TS_SYNC_BYTE};
    use crate::types::{
        MkvAudioTrackInfo, MkvCuePoint, MkvVideoTrackInfo, MAX_HLS_SEGMENT_RAM_BYTES,
    };

    fn sample_metadata(cues: Vec<MkvCuePoint>, duration_ms: Option<u64>) -> MkvMetadata {
        let sps = vec![0x67, 0x42, 0x00, 0x1F];
        let pps = vec![0x68, 0xCE, 0x3C, 0x80];
        MkvMetadata {
            timestamp_scale_ns: 1_000_000,
            duration_ms,
            video: MkvVideoTrackInfo {
                track_number: 1,
                codec_id: "V_MPEG4/ISO/AVC".to_string(),
                width: 1280,
                height: 720,
                profile_idc: 66,
                level_idc: 31,
                nal_length_size: 4,
                sps_list: vec![sps],
                pps_list: vec![pps],
                max_num_reorder_frames: Some(0),
                avcc_raw: vec![0x01, 0x42, 0x00, 0x1F, 0xFF, 0xE1, 0x00, 0x04, 0x67, 0x42, 0x00, 0x1F, 0x01, 0x00, 0x04, 0x68, 0xCE, 0x3C, 0x80],
                header_stripping: None,
                default_duration_ns: Some(33_333_333),
            },
            audio: Some(MkvAudioTrackInfo {
                track_number: 2,
                codec: MkvAudioCodec::AacLc,
                codec_id: "A_AAC".to_string(),
                language: Some("spa".to_string()),
                sample_rate: 48_000,
                channels: 2,
                audio_specific_config: vec![0x11, 0x90],
                sampling_frequency_index: Some(3),
                header_stripping: None,
            }),
            cues,
            embedded_subtitle: None,
            warnings: Vec::new(),
            codec_summary: "MKV H.264 BP@L3.1 + AAC-LC".to_string(),
            needs_ac3_check: false,
            needs_eac3_check: false,
            needs_hevc_check: false,
            needs_vp9_check: false,
            pending_probe_reason: None,
        }
    }

    #[test]
    fn build_hls_segments_returns_empty_without_cues() {
        let meta = sample_metadata(Vec::new(), Some(10_000));
        assert!(build_hls_segments(&meta).is_empty());
        let err = render_master_m3u8("sid-1", &[]).expect_err("must fail without cues");
        assert_eq!(err.code, ErrorCode::ErrMediaMkvNoCues.as_str());
    }

    #[test]
    fn build_hls_segments_groups_cues_into_2_to_4s_and_preserves_long_gop() {
        let cues = vec![
            MkvCuePoint {
                time_ns: 0,
                cluster_pos: 100,
                relative_pos: None,
            },
            MkvCuePoint {
                time_ns: 1_000_000_000,
                cluster_pos: 200,
                relative_pos: None,
            },
            MkvCuePoint {
                time_ns: 2_500_000_000,
                cluster_pos: 300,
                relative_pos: None,
            },
            // GOP largo de 8.2 s (no se corta artificialmente)
            MkvCuePoint {
                time_ns: 10_700_000_000,
                cluster_pos: 400,
                relative_pos: None,
            },
        ];
        let meta = sample_metadata(cues, Some(13_100));
        let segs = build_hls_segments(&meta);
        assert_eq!(segs.len(), 3);
        assert_eq!(segs[0].index, 0);
        assert_eq!(segs[0].start_time_ns, 0);
        assert_eq!(segs[0].end_time_ns, 2_500_000_000);
        assert_eq!(segs[0].duration_ms, 2_500);
        assert_eq!(segs[0].end_cluster_pos, Some(300));

        assert_eq!(segs[1].index, 1);
        assert_eq!(segs[1].start_time_ns, 2_500_000_000);
        assert_eq!(segs[1].end_time_ns, 10_700_000_000);
        assert_eq!(segs[1].duration_ms, 8_200);
        assert_eq!(segs[1].end_cluster_pos, Some(400));

        assert_eq!(segs[2].index, 2);
        assert_eq!(segs[2].start_time_ns, 10_700_000_000);
        assert_eq!(segs[2].end_time_ns, 13_100_000_000);
        assert_eq!(segs[2].duration_ms, 2_400);
        assert_eq!(segs[2].end_cluster_pos, None);
    }

    #[test]
    fn render_master_m3u8_emits_valid_vod_v3_without_forbidden_tags() {
        let segs = vec![
            HlsSegmentSpec {
                index: 0,
                start_time_ns: 0,
                end_time_ns: 2_500_000_000,
                duration_ms: 2_500,
                start_cluster_pos: 100,
                end_cluster_pos: Some(200),
            },
            HlsSegmentSpec {
                index: 1,
                start_time_ns: 2_500_000_000,
                end_time_ns: 10_600_000_000,
                duration_ms: 8_100,
                start_cluster_pos: 200,
                end_cluster_pos: None,
            },
        ];

        let m3u8 = render_master_m3u8("sid-test", &segs).expect("valid playlist");
        assert!(m3u8.starts_with("#EXTM3U\n"));
        assert!(m3u8.contains("#EXT-X-VERSION:3\n"));
        // ceil(8.1) = 9
        assert!(m3u8.contains("#EXT-X-TARGETDURATION:9\n"));
        assert!(m3u8.contains("#EXT-X-MEDIA-SEQUENCE:0\n"));
        assert!(m3u8.contains("#EXT-X-PLAYLIST-TYPE:VOD\n"));
        assert!(m3u8.contains("#EXTINF:2.500,\nseg_0.ts\n"));
        assert!(m3u8.contains("#EXTINF:8.100,\nseg_1.ts\n"));
        assert!(m3u8.ends_with("#EXT-X-ENDLIST\n"));
        assert!(!m3u8.contains("EXT-X-MEDIA:"));
        assert!(!m3u8.contains("EXT-X-INDEPENDENT-SEGMENTS"));
    }

    #[test]
    fn remux_packets_to_ts_produces_aligned_packets_starting_with_pat_pmt() {
        let meta = sample_metadata(Vec::new(), Some(2_000));
        let idr_nal = vec![0x65, 0x88, 0x84, 0x21, 0x00, 0x01];
        let mut avcc_idr = (idr_nal.len() as u32).to_be_bytes().to_vec();
        avcc_idr.extend_from_slice(&idr_nal);

        let packets = vec![
            MkvPacket {
                track_number: 1,
                is_video: true,
                is_keyframe: true,
                timestamp_ns: 0,
                pts_ms: 0,
                pts_90k: 0,
                duration_ns: Some(33_333_333),
                data: avcc_idr,
            },
            MkvPacket {
                track_number: 2,
                is_video: false,
                is_keyframe: true,
                timestamp_ns: 0,
                pts_ms: 0,
                pts_90k: 0,
                duration_ns: Some(21_333_333),
                data: vec![0xAAu8; 64],
            },
        ];

        let ts = remux_packets_to_ts(&meta, &packets).expect("remux must succeed");
        assert!(!ts.is_empty());
        assert_eq!(ts.len() % TS_PACKET_SIZE, 0);
        for chunk in ts.chunks_exact(TS_PACKET_SIZE) {
            assert_eq!(chunk[0], TS_SYNC_BYTE);
        }
        let pid0 = (((ts[1] & 0x1F) as u16) << 8) | ts[2] as u16;
        let pid1 = (((ts[TS_PACKET_SIZE + 1] & 0x1F) as u16) << 8) | ts[TS_PACKET_SIZE + 2] as u16;
        assert_eq!(pid0, PID_PAT);
        assert_eq!(pid1, PID_PMT);
    }

    #[test]
    fn remux_packets_to_ts_rejects_gop_exceeding_15mb_fail_fast() {
        let meta = sample_metadata(Vec::new(), Some(2_000));
        let oversized = vec![0x00u8; MAX_HLS_SEGMENT_RAM_BYTES];
        let packets = vec![MkvPacket {
            track_number: 1,
            is_video: true,
            is_keyframe: true,
            timestamp_ns: 0,
            pts_ms: 0,
            pts_90k: 0,
            duration_ns: Some(33_333_333),
            data: oversized,
        }];

        let err = remux_packets_to_ts(&meta, &packets).expect_err("must reject >= 15 MB GOP");
        assert_eq!(err.code, ErrorCode::ErrMediaMkvSegmentTooLarge.as_str());
    }
}

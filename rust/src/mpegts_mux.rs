use crate::types::{ErrorCode, MkvAudioCodec, MAX_HLS_SEGMENT_RAM_BYTES};

pub const TS_PACKET_SIZE: usize = 188;
pub const TS_SYNC_BYTE: u8 = 0x47;

pub const PID_PAT: u16 = 0x0000;
pub const PID_PMT: u16 = 0x1000;
pub const PID_VIDEO: u16 = 0x0100;
pub const PID_AUDIO: u16 = 0x0101;

pub const PROGRAM_NUMBER: u16 = 0x0001;

pub const STREAM_TYPE_MP3_MPEG1: u8 = 0x03;
pub const STREAM_TYPE_MP3_MPEG2: u8 = 0x04;
pub const STREAM_TYPE_AAC_ADTS: u8 = 0x0F;
pub const STREAM_TYPE_H264: u8 = 0x1B;
pub const STREAM_TYPE_AC3: u8 = 0x81;
pub const STREAM_TYPE_EAC3: u8 = 0x87;

pub const PES_STREAM_ID_VIDEO: u8 = 0xE0;
pub const PES_STREAM_ID_AUDIO_MPEG: u8 = 0xC0;
pub const PES_STREAM_ID_PRIVATE_1: u8 = 0xBD;

pub const PCR_INTERVAL_TICKS_90K: u64 = 9_000; // 100 ms at 90 kHz
pub const MAX_ADTS_FRAME_LENGTH: usize = 8191; // 13-bit field limit

pub const ANNEX_B_START_CODE: [u8; 4] = [0x00, 0x00, 0x00, 0x01];
pub const H264_AUD_NALU: [u8; 6] = [0x00, 0x00, 0x00, 0x01, 0x09, 0xF0];

const TS_MAX_PAYLOAD_SIZE: usize = TS_PACKET_SIZE - 4; // 184 bytes
const DEFAULT_FRAME_DURATION_90K: u64 = 3_000; // 30 fps fallback

/// Convierte nanosegundos a ticks de reloj MPEG-TS de 90 kHz.
pub fn ns_to_90k(ns: u64) -> u64 {
    ((ns as u128).saturating_mul(90_000) / 1_000_000_000) as u64
}

/// Verifica que el tamaño acumulado del segmento HLS en RAM permanezca estrictamente bajo 15 MB.
pub fn check_segment_ram_limit(current_len: usize, extra_len: usize) -> Result<(), ErrorCode> {
    if current_len.saturating_add(extra_len) >= MAX_HLS_SEGMENT_RAM_BYTES {
        Err(ErrorCode::ErrMediaMkvSegmentTooLarge)
    } else {
        Ok(())
    }
}

/// Calcula el checksum CRC-32/MPEG-2 (polinomio 0x04C11DB7, init 0xFFFFFFFF, sin reflexión/xorout).
pub fn crc32_mpeg2(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= (byte as u32) << 24;
        for _ in 0..8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Construye un paquete TS PAT de 188 bytes apuntando al PMT en PID `0x1000`.
pub fn build_pat_packet(cc: u8) -> [u8; TS_PACKET_SIZE] {
    let mut pkt = [0xFFu8; TS_PACKET_SIZE];
    pkt[0] = TS_SYNC_BYTE;
    pkt[1] = 0x40 | ((PID_PAT >> 8) as u8 & 0x1F); // PUSI = 1
    pkt[2] = (PID_PAT & 0xFF) as u8;
    pkt[3] = 0x10 | (cc & 0x0F); // payload only
    pkt[4] = 0x00; // pointer_field

    let section_start = 5;
    let section_len: usize = 5 + 4 + 4; // header tail (5) + 1 program entry (4) + CRC32 (4) = 13

    pkt[section_start] = 0x00; // table_id = PAT
    pkt[section_start + 1] = 0xB0 | (((section_len >> 8) as u8) & 0x0F);
    pkt[section_start + 2] = (section_len & 0xFF) as u8;
    pkt[section_start + 3] = (PROGRAM_NUMBER >> 8) as u8; // transport_stream_id
    pkt[section_start + 4] = (PROGRAM_NUMBER & 0xFF) as u8;
    pkt[section_start + 5] = 0xC1; // reserved(11), version(00000), current_next(1)
    pkt[section_start + 6] = 0x00; // section_number
    pkt[section_start + 7] = 0x00; // last_section_number
    pkt[section_start + 8] = (PROGRAM_NUMBER >> 8) as u8; // program_number
    pkt[section_start + 9] = (PROGRAM_NUMBER & 0xFF) as u8;
    pkt[section_start + 10] = 0xE0 | (((PID_PMT >> 8) as u8) & 0x1F);
    pkt[section_start + 11] = (PID_PMT & 0xFF) as u8;

    let crc_end = section_start + 12;
    let crc = crc32_mpeg2(&pkt[section_start..crc_end]);
    pkt[crc_end..crc_end + 4].copy_from_slice(&crc.to_be_bytes());
    pkt
}

/// Construye un paquete TS PMT de 188 bytes con video H.264 (PID `0x0100`, `PCR_PID = 0x0100`)
/// y audio opcional en PID `0x0101` (MP3 como MPEG-1 `0x03`).
pub fn build_pmt_packet(audio_codec: Option<MkvAudioCodec>, cc: u8) -> [u8; TS_PACKET_SIZE] {
    build_pmt_packet_ext(audio_codec, false, cc)
}

/// Construye un paquete TS PMT de 188 bytes permitiendo elegir MP3 MPEG-1 (`0x03`) o MPEG-2 (`0x04`).
pub fn build_pmt_packet_ext(
    audio_codec: Option<MkvAudioCodec>,
    is_mpeg2_mp3: bool,
    cc: u8,
) -> [u8; TS_PACKET_SIZE] {
    let mut pkt = [0xFFu8; TS_PACKET_SIZE];
    pkt[0] = TS_SYNC_BYTE;
    pkt[1] = 0x40 | (((PID_PMT >> 8) as u8) & 0x1F); // PUSI = 1
    pkt[2] = (PID_PMT & 0xFF) as u8;
    pkt[3] = 0x10 | (cc & 0x0F); // payload only
    pkt[4] = 0x00; // pointer_field

    let section_start = 5;
    let mut pos = section_start + 12; // reserve space for PMT header

    // Video ES: H.264 / AVC (stream_type 0x1B)
    pkt[pos] = STREAM_TYPE_H264;
    pkt[pos + 1] = 0xE0 | (((PID_VIDEO >> 8) as u8) & 0x1F);
    pkt[pos + 2] = (PID_VIDEO & 0xFF) as u8;
    pkt[pos + 3] = 0xF0; // reserved + ES_info_length = 0
    pkt[pos + 4] = 0x00;
    pos += 5;

    // Audio ES opcional
    if let Some(codec) = audio_codec {
        let (stream_type, descriptors): (u8, &[u8]) = match codec {
            MkvAudioCodec::AacLc => (STREAM_TYPE_AAC_ADTS, &[]),
            MkvAudioCodec::Mp3 => (
                if is_mpeg2_mp3 {
                    STREAM_TYPE_MP3_MPEG2
                } else {
                    STREAM_TYPE_MP3_MPEG1
                },
                &[],
            ),
            MkvAudioCodec::Ac3 => (
                STREAM_TYPE_AC3,
                // Registration descriptor 0x05 ("AC-3") + AC-3 descriptor 0x6A
                &[0x05, 0x04, b'A', b'C', b'-', b'3', 0x6A, 0x01, 0x00],
            ),
            MkvAudioCodec::Eac3 => (
                STREAM_TYPE_EAC3,
                // Enhanced AC-3 descriptor 0x7A
                &[0x7A, 0x01, 0x00],
            ),
        };

        let es_info_len = descriptors.len();
        pkt[pos] = stream_type;
        pkt[pos + 1] = 0xE0 | (((PID_AUDIO >> 8) as u8) & 0x1F);
        pkt[pos + 2] = (PID_AUDIO & 0xFF) as u8;
        pkt[pos + 3] = 0xF0 | (((es_info_len >> 8) as u8) & 0x0F);
        pkt[pos + 4] = (es_info_len & 0xFF) as u8;
        pos += 5;
        pkt[pos..pos + es_info_len].copy_from_slice(descriptors);
        pos += es_info_len;
    }

    // section_length cuenta los bytes desde program_number hasta el final del CRC inclusive
    let section_len = (pos - (section_start + 3)) + 4;
    pkt[section_start] = 0x02; // table_id = PMT
    pkt[section_start + 1] = 0xB0 | (((section_len >> 8) as u8) & 0x0F);
    pkt[section_start + 2] = (section_len & 0xFF) as u8;
    pkt[section_start + 3] = (PROGRAM_NUMBER >> 8) as u8;
    pkt[section_start + 4] = (PROGRAM_NUMBER & 0xFF) as u8;
    pkt[section_start + 5] = 0xC1; // reserved(11), version(00000), current_next(1)
    pkt[section_start + 6] = 0x00; // section_number
    pkt[section_start + 7] = 0x00; // last_section_number
    pkt[section_start + 8] = 0xE0 | (((PID_VIDEO >> 8) as u8) & 0x1F); // PCR_PID = 0x0100
    pkt[section_start + 9] = (PID_VIDEO & 0xFF) as u8;
    pkt[section_start + 10] = 0xF0; // reserved + program_info_length = 0
    pkt[section_start + 11] = 0x00;

    let crc = crc32_mpeg2(&pkt[section_start..pos]);
    pkt[pos..pos + 4].copy_from_slice(&crc.to_be_bytes());
    pkt
}

/// Mapea frecuencia de muestreo (Hz) al índice estándar ADTS (0..=12).
pub fn sample_rate_to_adts_index(sample_rate: u32) -> Option<u8> {
    match sample_rate {
        96_000 => Some(0),
        88_200 => Some(1),
        64_000 => Some(2),
        48_000 => Some(3),
        44_100 => Some(4),
        32_000 => Some(5),
        24_000 => Some(6),
        22_050 => Some(7),
        16_000 => Some(8),
        12_000 => Some(9),
        11_025 => Some(10),
        8_000 => Some(11),
        7_350 => Some(12),
        _ => None,
    }
}

/// Construye un encabezado ADTS de 7 bytes para AAC-LC con `profile = 1` (`AudioObjectType - 1`).
/// Rechaza frames cuya longitud total supere `8191` bytes (límite de 13 bits de `frame_length`).
pub fn build_adts_header(
    frame_payload_len: usize,
    sampling_frequency_index: u8,
    channel_configuration: u8,
) -> Result<[u8; 7], ErrorCode> {
    let frame_length = frame_payload_len.saturating_add(7);
    if frame_length > MAX_ADTS_FRAME_LENGTH {
        return Err(ErrorCode::ErrMediaMkvParseFailed);
    }
    if sampling_frequency_index > 12 || channel_configuration > 7 {
        return Err(ErrorCode::ErrMediaMkvParseFailed);
    }

    // AAC-LC: AudioObjectType = 2 -> ADTS profile = AudioObjectType - 1 = 1
    let profile: u8 = 1;

    Ok([
        0xFF,
        0xF1, // MPEG-4 (ID=0), layer=00, protection_absent=1 (7-byte header)
        ((profile & 0x03) << 6)
            | ((sampling_frequency_index & 0x0F) << 2)
            | ((channel_configuration >> 2) & 0x01),
        ((channel_configuration & 0x03) << 6) | (((frame_length >> 11) & 0x03) as u8),
        ((frame_length >> 3) & 0xFF) as u8,
        (((frame_length & 0x07) as u8) << 5) | 0x1F,
        0xFC,
    ])
}

/// Convierte un access unit H.264 desde formato AVCC a Annex-B (`00 00 00 01`).
/// - Acepta únicamente `length_size_minus_one` en `{0, 1, 3}` (1, 2 o 4 bytes).
/// - Rechaza `length_size_minus_one == 2` (3 bytes) o payloads truncados con `ErrMediaMkvParseFailed`.
/// - Inserta `AUD` (NALU 9: `00 00 00 01 09 F0`) al inicio si no está presente.
/// - Inyecta `SPS` + `PPS` antes del primer slice IDR (`NALU type 5`).
pub fn avcc_to_annex_b(
    avcc_data: &[u8],
    length_size_minus_one: u8,
    sps_list: &[Vec<u8>],
    pps_list: &[Vec<u8>],
) -> Result<Vec<u8>, ErrorCode> {
    let nal_length_size = match length_size_minus_one {
        0 => 1usize,
        1 => 2usize,
        3 => 4usize,
        _ => return Err(ErrorCode::ErrMediaMkvParseFailed),
    };

    let mut nalus: Vec<&[u8]> = Vec::new();
    let mut offset = 0usize;
    let mut has_aud = false;
    let mut has_idr = false;
    let mut has_sps = false;
    let mut has_pps = false;

    while offset < avcc_data.len() {
        let len_end = offset
            .checked_add(nal_length_size)
            .ok_or(ErrorCode::ErrMediaMkvParseFailed)?;
        if len_end > avcc_data.len() {
            return Err(ErrorCode::ErrMediaMkvParseFailed);
        }

        let nal_len = match nal_length_size {
            1 => avcc_data[offset] as usize,
            2 => u16::from_be_bytes([avcc_data[offset], avcc_data[offset + 1]]) as usize,
            4 => u32::from_be_bytes([
                avcc_data[offset],
                avcc_data[offset + 1],
                avcc_data[offset + 2],
                avcc_data[offset + 3],
            ]) as usize,
            _ => return Err(ErrorCode::ErrMediaMkvParseFailed),
        };
        offset = len_end;

        let nal_end = offset
            .checked_add(nal_len)
            .ok_or(ErrorCode::ErrMediaMkvParseFailed)?;
        if nal_end > avcc_data.len() {
            return Err(ErrorCode::ErrMediaMkvParseFailed);
        }

        if nal_len > 0 {
            let nalu = &avcc_data[offset..nal_end];
            match nalu[0] & 0x1F {
                5 => has_idr = true,
                7 => has_sps = true,
                8 => has_pps = true,
                9 => has_aud = true,
                _ => {}
            }
            nalus.push(nalu);
        }
        offset = nal_end;
    }

    let extra_capacity = H264_AUD_NALU.len()
        + avcc_data.len()
        + nalus.len() * 4
        + if has_idr {
            sps_list.iter().map(|s| s.len() + 4).sum::<usize>()
                + pps_list.iter().map(|p| p.len() + 4).sum::<usize>()
        } else {
            0
        };

    let mut out = Vec::with_capacity(extra_capacity);
    if !has_aud {
        out.extend_from_slice(&H264_AUD_NALU);
    }

    let mut injected_params = false;
    for nalu in nalus {
        let nal_type = nalu[0] & 0x1F;
        if nal_type == 5 && !injected_params {
            if !has_sps {
                for sps in sps_list {
                    if !sps.is_empty() {
                        out.extend_from_slice(&ANNEX_B_START_CODE);
                        out.extend_from_slice(sps);
                    }
                }
            }
            if !has_pps {
                for pps in pps_list {
                    if !pps.is_empty() {
                        out.extend_from_slice(&ANNEX_B_START_CODE);
                        out.extend_from_slice(pps);
                    }
                }
            }
            injected_params = true;
        }
        out.extend_from_slice(&ANNEX_B_START_CODE);
        out.extend_from_slice(nalu);
    }

    Ok(out)
}

/// Variante de [`avcc_to_annex_b`] que recibe directamente `nal_length_size` en `{1, 2, 4}`.
pub fn avcc_to_annex_b_with_nal_size(
    avcc_data: &[u8],
    nal_length_size: u8,
    sps_list: &[Vec<u8>],
    pps_list: &[Vec<u8>],
) -> Result<Vec<u8>, ErrorCode> {
    let length_size_minus_one = match nal_length_size {
        1 => 0,
        2 => 1,
        4 => 3,
        _ => return Err(ErrorCode::ErrMediaMkvParseFailed),
    };
    avcc_to_annex_b(avcc_data, length_size_minus_one, sps_list, pps_list)
}

/// Sintetiza timestamps DTS monotónicos (90 kHz) para un grupo de cuadros en orden de decodificación.
/// - Sin B-frames (PTS no decrecientes): devuelve exactamente `DTS == PTS`.
/// - Con B-frames: aplica un offset inicial determinista por GOP (`reorder_depth * frame_dur_90k`)
///   y garantiza estrictamente `dts[i] > dts[i - 1]` y `0 <= dts[i] <= pts[i]`.
pub fn compute_monotonic_dts(
    pts_90k: &[u64],
    max_num_reorder_frames: Option<u8>,
    default_frame_dur_90k: u64,
) -> Vec<u64> {
    if pts_90k.is_empty() {
        return Vec::new();
    }

    let has_b_frames = pts_90k.windows(2).any(|w| w[1] < w[0]);
    if !has_b_frames {
        return pts_90k.to_vec();
    }

    let mut pts_sorted = pts_90k.to_vec();
    pts_sorted.sort_unstable();

    let frame_dur_90k = if default_frame_dur_90k > 0 {
        default_frame_dur_90k
    } else {
        pts_sorted
            .windows(2)
            .filter_map(|w| {
                let d = w[1].saturating_sub(w[0]);
                if d > 0 {
                    Some(d)
                } else {
                    None
                }
            })
            .min()
            .unwrap_or(DEFAULT_FRAME_DURATION_90K)
    };

    let mut observed_depth = 0usize;
    for (decode_idx, &pts) in pts_90k.iter().enumerate() {
        if let Ok(rank) = pts_sorted.binary_search(&pts) {
            if decode_idx > rank {
                observed_depth = observed_depth.max(decode_idx - rank);
            }
        }
    }

    let reorder_depth = observed_depth
        .max(max_num_reorder_frames.unwrap_or(0) as usize)
        .max(1);
    let offset = (reorder_depth as u64).saturating_mul(frame_dur_90k);

    let mut dts: Vec<u64> = Vec::with_capacity(pts_90k.len());
    for (i, &sorted_pts) in pts_sorted.iter().enumerate() {
        let raw_dts = sorted_pts.saturating_sub(offset);
        let bounded = raw_dts.min(pts_90k[i]);
        let value = if i == 0 {
            bounded
        } else {
            let min_next = dts[i - 1].saturating_add(1);
            if min_next <= pts_90k[i] {
                bounded.max(min_next)
            } else {
                pts_90k[i]
            }
        };
        dts.push(value);
    }

    dts
}

fn encode_timestamp_33bit(marker_prefix: u8, ts_90k: u64) -> [u8; 5] {
    let ts = ts_90k & ((1u64 << 33) - 1);
    [
        (marker_prefix & 0xF0) | (((ts >> 30) as u8 & 0x07) << 1) | 0x01,
        ((ts >> 22) & 0xFF) as u8,
        (((ts >> 15) & 0x7F) as u8) << 1 | 0x01,
        ((ts >> 7) & 0xFF) as u8,
        (((ts & 0x7F) as u8) << 1) | 0x01,
    ]
}

fn encode_pcr(pcr_base_90k: u64, pcr_ext: u16) -> [u8; 6] {
    let base = pcr_base_90k & ((1u64 << 33) - 1);
    let ext = pcr_ext & 0x01FF;
    [
        ((base >> 25) & 0xFF) as u8,
        ((base >> 17) & 0xFF) as u8,
        ((base >> 9) & 0xFF) as u8,
        ((base >> 1) & 0xFF) as u8,
        (((base & 0x01) as u8) << 7) | 0x7E | (((ext >> 8) as u8) & 0x01),
        (ext & 0xFF) as u8,
    ]
}

fn build_pes_header(stream_id: u8, pts_90k: u64, dts_90k: Option<u64>, payload_len: usize) -> Vec<u8> {
    let has_dts = dts_90k.map(|d| d != pts_90k).unwrap_or(false);
    let header_data_len: u8 = if has_dts { 10 } else { 5 };
    let pes_packet_len = if stream_id == PES_STREAM_ID_VIDEO {
        0u16
    } else {
        let total = 3usize + header_data_len as usize + payload_len;
        if total <= u16::MAX as usize {
            total as u16
        } else {
            0u16
        }
    };

    let mut hdr = Vec::with_capacity(9 + header_data_len as usize);
    hdr.extend_from_slice(&[0x00, 0x00, 0x01, stream_id]);
    hdr.extend_from_slice(&pes_packet_len.to_be_bytes());
    hdr.push(0x80); // marker '10'
    hdr.push(if has_dts { 0xC0 } else { 0x80 }); // PTS+DTS or PTS only
    hdr.push(header_data_len);
    hdr.extend_from_slice(&encode_timestamp_33bit(
        if has_dts { 0x30 } else { 0x20 },
        pts_90k,
    ));
    if let Some(dts) = dts_90k {
        if has_dts {
            hdr.extend_from_slice(&encode_timestamp_33bit(0x10, dts));
        }
    }
    hdr
}

/// Empaquetador MPEG-TS de 188 bytes para segmentos VOD HLS v3.
pub struct MpegTsMuxer {
    audio_codec: Option<MkvAudioCodec>,
    is_mpeg2_mp3: bool,
    cc_pat: u8,
    cc_pmt: u8,
    cc_video: u8,
    cc_audio: u8,
    last_pcr_90k: Option<u64>,
    pat_pmt_emitted: bool,
}

impl MpegTsMuxer {
    pub fn new(audio_codec: Option<MkvAudioCodec>) -> Self {
        Self::with_mpeg2_mp3(audio_codec, false)
    }

    pub fn with_mpeg2_mp3(audio_codec: Option<MkvAudioCodec>, is_mpeg2_mp3: bool) -> Self {
        Self {
            audio_codec,
            is_mpeg2_mp3,
            cc_pat: 0,
            cc_pmt: 0,
            cc_video: 0,
            cc_audio: 0,
            last_pcr_90k: None,
            pat_pmt_emitted: false,
        }
    }

    /// Reinicia contadores de continuidad y estado PSI/PCR al iniciar un nuevo segmento `seg_<n>.ts`.
    pub fn reset_for_segment(&mut self) {
        self.cc_pat = 0;
        self.cc_pmt = 0;
        self.cc_video = 0;
        self.cc_audio = 0;
        self.last_pcr_90k = None;
        self.pat_pmt_emitted = false;
    }

    /// Emite `PAT` + `PMT` al buffer de salida avanzando sus contadores de continuidad independientes.
    pub fn emit_pat_pmt(&mut self, out: &mut Vec<u8>) {
        let pat = build_pat_packet(self.cc_pat);
        self.cc_pat = (self.cc_pat + 1) & 0x0F;
        out.extend_from_slice(&pat);

        let pmt = build_pmt_packet_ext(self.audio_codec, self.is_mpeg2_mp3, self.cc_pmt);
        self.cc_pmt = (self.cc_pmt + 1) & 0x0F;
        out.extend_from_slice(&pmt);

        self.pat_pmt_emitted = true;
    }

    pub fn ensure_pat_pmt(&mut self, out: &mut Vec<u8>) {
        if !self.pat_pmt_emitted {
            self.emit_pat_pmt(out);
        }
    }

    /// Devuelve los contadores de continuidad actuales `(pat, pmt, video, audio)`.
    pub fn continuity_counters(&self) -> (u8, u8, u8, u8) {
        (self.cc_pat, self.cc_pmt, self.cc_video, self.cc_audio)
    }

    /// Empaqueta un access unit H.264 Annex-B en paquetes TS de 188 bytes sobre `PID_VIDEO` (`0x0100`).
    /// Emite PCR (`pcr_base = dts_90k`, `pcr_ext = 0`) en el primer paquete TS de cada PES de video.
    pub fn write_video_pes(
        &mut self,
        annex_b_payload: &[u8],
        pts_90k: u64,
        dts_90k: u64,
        random_access: bool,
        out: &mut Vec<u8>,
    ) {
        self.ensure_pat_pmt(out);

        let pes_header = build_pes_header(
            PES_STREAM_ID_VIDEO,
            pts_90k,
            Some(dts_90k),
            annex_b_payload.len(),
        );
        // Emitir PCR en el primer paquete TS de cada PES de video (garantiza también <= 100 ms).
        let emit_pcr = true;
        self.last_pcr_90k = Some(dts_90k);

        Self::packetize_pes(
            PID_VIDEO,
            &mut self.cc_video,
            &pes_header,
            annex_b_payload,
            if emit_pcr { Some(dts_90k) } else { None },
            random_access,
            out,
        );
    }

    /// Empaqueta un frame de audio en paquetes TS de 188 bytes sobre `PID_AUDIO` (`0x0101`).
    /// Para `AAC-LC`, requiere `adts_header: Some([u8; 7])`.
    pub fn write_audio_pes(
        &mut self,
        codec: MkvAudioCodec,
        frame_payload: &[u8],
        pts_90k: u64,
        adts_header: Option<[u8; 7]>,
        out: &mut Vec<u8>,
    ) -> Result<(), ErrorCode> {
        self.ensure_pat_pmt(out);

        let stream_id = match codec {
            MkvAudioCodec::AacLc | MkvAudioCodec::Mp3 => PES_STREAM_ID_AUDIO_MPEG,
            MkvAudioCodec::Ac3 | MkvAudioCodec::Eac3 => PES_STREAM_ID_PRIVATE_1,
        };

        let combined_payload: Vec<u8>;
        let payload_ref: &[u8] = if codec == MkvAudioCodec::AacLc {
            let hdr = adts_header.ok_or(ErrorCode::ErrMediaMkvParseFailed)?;
            combined_payload = {
                let mut v = Vec::with_capacity(7 + frame_payload.len());
                v.extend_from_slice(&hdr);
                v.extend_from_slice(frame_payload);
                v
            };
            &combined_payload
        } else {
            frame_payload
        };

        let pes_header = build_pes_header(stream_id, pts_90k, None, payload_ref.len());
        Self::packetize_pes(
            PID_AUDIO,
            &mut self.cc_audio,
            &pes_header,
            payload_ref,
            None,
            false,
            out,
        );
        Ok(())
    }

    fn packetize_pes(
        pid: u16,
        cc: &mut u8,
        pes_header: &[u8],
        payload: &[u8],
        pcr_base_90k: Option<u64>,
        random_access: bool,
        out: &mut Vec<u8>,
    ) {
        let total_len = pes_header.len() + payload.len();
        let mut cursor = 0usize;
        let mut first = true;

        while cursor < total_len {
            let remaining = total_len - cursor;
            let need_pcr = first && pcr_base_90k.is_some();
            let need_rai = first && random_access;
            let mut pkt = [0xFFu8; TS_PACKET_SIZE];
            pkt[0] = TS_SYNC_BYTE;
            pkt[1] = (if first { 0x40 } else { 0x00 }) | (((pid >> 8) as u8) & 0x1F);
            pkt[2] = (pid & 0xFF) as u8;

            let min_af_len = if need_pcr {
                8 // adaptation_field_length (1) + flags (1) + PCR (6)
            } else if need_rai {
                2 // adaptation_field_length (1) + flags (1)
            } else {
                0
            };

            let max_payload_with_af = TS_MAX_PAYLOAD_SIZE.saturating_sub(min_af_len);
            let write_af = need_pcr || need_rai || remaining < TS_MAX_PAYLOAD_SIZE;
            let payload_bytes = if write_af {
                remaining.min(max_payload_with_af)
            } else {
                remaining.min(TS_MAX_PAYLOAD_SIZE)
            };

            let payload_start = if write_af {
                let af_total = TS_MAX_PAYLOAD_SIZE - payload_bytes; // includes length byte
                let af_length = af_total - 1;
                pkt[3] = 0x30 | (*cc & 0x0F); // adaptation + payload
                pkt[4] = af_length as u8;
                if af_length >= 1 {
                    let mut flags = 0u8;
                    if need_rai {
                        flags |= 0x40;
                    }
                    if need_pcr {
                        flags |= 0x10;
                    }
                    pkt[5] = flags;
                    if let Some(base) = if need_pcr { pcr_base_90k } else { None } {
                        pkt[6..12].copy_from_slice(&encode_pcr(base, 0));
                    }
                }
                4 + af_total
            } else {
                pkt[3] = 0x10 | (*cc & 0x0F); // payload only
                4
            };

            let mut dst = payload_start;
            let mut to_copy = payload_bytes;
            while to_copy > 0 {
                let slice = if cursor < pes_header.len() {
                    let src_byte_end = (cursor + to_copy).min(pes_header.len());
                    &pes_header[cursor..src_byte_end]
                } else {
                    let p_cur = cursor - pes_header.len();
                    &payload[p_cur..p_cur + to_copy]
                };
                let n = slice.len();
                pkt[dst..dst + n].copy_from_slice(slice);
                dst += n;
                cursor += n;
                to_copy -= n;
            }

            *cc = (*cc + 1) & 0x0F;
            out.extend_from_slice(&pkt);
            first = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract_pcr_base(ts_pkt: &[u8]) -> Option<u64> {
        let afc = (ts_pkt[3] >> 4) & 0x03;
        if afc != 2 && afc != 3 {
            return None;
        }
        let af_len = ts_pkt[4] as usize;
        if af_len < 7 {
            return None;
        }
        let flags = ts_pkt[5];
        if (flags & 0x10) == 0 {
            return None;
        }
        let b0 = ts_pkt[6] as u64;
        let b1 = ts_pkt[7] as u64;
        let b2 = ts_pkt[8] as u64;
        let b3 = ts_pkt[9] as u64;
        let b4 = ts_pkt[10] as u64;
        Some((b0 << 25) | (b1 << 17) | (b2 << 9) | (b3 << 1) | ((b4 >> 7) & 0x01))
    }

    fn verify_psi_crc(ts_pkt: &[u8]) {
        assert_eq!(ts_pkt.len(), TS_PACKET_SIZE);
        assert_eq!(ts_pkt[0], TS_SYNC_BYTE);
        let pointer = ts_pkt[4] as usize;
        let section_start = 5 + pointer;
        let section_len =
            (((ts_pkt[section_start + 1] & 0x0F) as usize) << 8) | ts_pkt[section_start + 2] as usize;
        let total = 3 + section_len;
        let computed = crc32_mpeg2(&ts_pkt[section_start..section_start + total]);
        assert_eq!(computed, 0, "CRC-32/MPEG-2 over section+CRC must be 0");
    }

    #[test]
    fn pat_and_pmt_are_188_bytes_with_valid_crc32() {
        let pat = build_pat_packet(0);
        verify_psi_crc(&pat);
        assert_eq!(pat[1] & 0x1F, 0x00);
        assert_eq!(pat[2], 0x00);
        // PMT PID inside PAT
        let pmt_pid = (((pat[15] & 0x1F) as u16) << 8) | pat[16] as u16;
        assert_eq!(pmt_pid, PID_PMT);

        for codec in [
            None,
            Some(MkvAudioCodec::AacLc),
            Some(MkvAudioCodec::Mp3),
            Some(MkvAudioCodec::Ac3),
            Some(MkvAudioCodec::Eac3),
        ] {
            let pmt = build_pmt_packet(codec, 3);
            verify_psi_crc(&pmt);
            let pid = (((pmt[1] & 0x1F) as u16) << 8) | pmt[2] as u16;
            assert_eq!(pid, PID_PMT);
            assert_eq!(pmt[3] & 0x0F, 3);
            // Video stream_type == 0x1B at offset 17 (5 header + 12 pmt header)
            assert_eq!(pmt[17], STREAM_TYPE_H264);
        }
    }

    #[test]
    fn pmt_audio_stream_types_and_descriptors_match_spec() {
        let pmt_aac = build_pmt_packet(Some(MkvAudioCodec::AacLc), 0);
        assert_eq!(pmt_aac[22], STREAM_TYPE_AAC_ADTS);

        let pmt_mp3_1 = build_pmt_packet_ext(Some(MkvAudioCodec::Mp3), false, 0);
        assert_eq!(pmt_mp3_1[22], STREAM_TYPE_MP3_MPEG1);

        let pmt_mp3_2 = build_pmt_packet_ext(Some(MkvAudioCodec::Mp3), true, 0);
        assert_eq!(pmt_mp3_2[22], STREAM_TYPE_MP3_MPEG2);

        let pmt_ac3 = build_pmt_packet(Some(MkvAudioCodec::Ac3), 0);
        assert_eq!(pmt_ac3[22], STREAM_TYPE_AC3);
        let ac3_es_len = (((pmt_ac3[25] & 0x0F) as usize) << 8) | pmt_ac3[26] as usize;
        let ac3_desc = &pmt_ac3[27..27 + ac3_es_len];
        assert!(ac3_desc.starts_with(&[0x05, 0x04, b'A', b'C', b'-', b'3']));
        assert!(ac3_desc.windows(2).any(|w| w == [0x6A, 0x01]));

        let pmt_eac3 = build_pmt_packet(Some(MkvAudioCodec::Eac3), 0);
        assert_eq!(pmt_eac3[22], STREAM_TYPE_EAC3);
        let eac3_es_len = (((pmt_eac3[25] & 0x0F) as usize) << 8) | pmt_eac3[26] as usize;
        let eac3_desc = &pmt_eac3[27..27 + eac3_es_len];
        assert_eq!(eac3_desc, &[0x7A, 0x01, 0x00]);
        verify_psi_crc(&pmt_eac3);
    }

    #[test]
    fn adts_header_sets_aac_lc_profile_1_and_rejects_oversized_frame() {
        let hdr = build_adts_header(200, 3, 2).expect("valid ADTS header");
        assert_eq!(hdr.len(), 7);
        assert_eq!(hdr[0], 0xFF);
        assert_eq!(hdr[1], 0xF1);
        let profile = (hdr[2] >> 6) & 0x03;
        let freq_idx = (hdr[2] >> 2) & 0x0F;
        let chan_cfg = ((hdr[2] & 0x01) << 2) | ((hdr[3] >> 6) & 0x03);
        let frame_len = (((hdr[3] & 0x03) as usize) << 11)
            | ((hdr[4] as usize) << 3)
            | (((hdr[5] >> 5) & 0x07) as usize);
        assert_eq!(profile, 1, "AAC-LC ADTS profile must be 1 (AOT - 1)");
        assert_eq!(freq_idx, 3); // 48 kHz
        assert_eq!(chan_cfg, 2); // stereo
        assert_eq!(frame_len, 207);

        // Max allowed payload: 8191 - 7 = 8184
        assert!(build_adts_header(8184, 4, 2).is_ok());
        assert_eq!(
            build_adts_header(8185, 4, 2),
            Err(ErrorCode::ErrMediaMkvParseFailed)
        );
    }

    #[test]
    fn avcc_to_annex_b_supports_length_sizes_1_2_4_and_rejects_3() {
        let sps = vec![0x67, 0x42, 0x00, 0x1F];
        let pps = vec![0x68, 0xCE, 0x3C, 0x80];
        let idr = vec![0x65, 0x88, 0x84, 0x21];

        // lengthSizeMinusOne = 0 (1 byte)
        let mut avcc1 = vec![idr.len() as u8];
        avcc1.extend_from_slice(&idr);
        let out1 = avcc_to_annex_b(&avcc1, 0, &[sps.clone()], &[pps.clone()]).unwrap();
        assert!(out1.starts_with(&H264_AUD_NALU));
        let expected_after_aud = [
            &ANNEX_B_START_CODE[..],
            &sps[..],
            &ANNEX_B_START_CODE[..],
            &pps[..],
            &ANNEX_B_START_CODE[..],
            &idr[..],
        ]
        .concat();
        assert_eq!(&out1[H264_AUD_NALU.len()..], &expected_after_aud[..]);

        // lengthSizeMinusOne = 1 (2 bytes)
        let mut avcc2 = (idr.len() as u16).to_be_bytes().to_vec();
        avcc2.extend_from_slice(&idr);
        let out2 = avcc_to_annex_b(&avcc2, 1, &[sps.clone()], &[pps.clone()]).unwrap();
        assert_eq!(out2, out1);

        // lengthSizeMinusOne = 3 (4 bytes)
        let mut avcc4 = (idr.len() as u32).to_be_bytes().to_vec();
        avcc4.extend_from_slice(&idr);
        let out4 = avcc_to_annex_b(&avcc4, 3, &[sps], &[pps]).unwrap();
        assert_eq!(out4, out1);

        // lengthSizeMinusOne = 2 (3 bytes) MUST be rejected
        assert_eq!(
            avcc_to_annex_b(&[0x00, 0x00, 0x01, 0x65], 2, &[], &[]),
            Err(ErrorCode::ErrMediaMkvParseFailed)
        );

        // Truncated payload MUST be rejected
        assert_eq!(
            avcc_to_annex_b(&[0x00, 0x00, 0x00, 0x10, 0x65], 3, &[], &[]),
            Err(ErrorCode::ErrMediaMkvParseFailed)
        );
    }

    #[test]
    fn non_idr_frame_inserts_aud_without_sps_pps() {
        let sps = vec![0x67, 0x42, 0x00, 0x1F];
        let pps = vec![0x68, 0xCE, 0x3C, 0x80];
        let non_idr = vec![0x41, 0x9A, 0x01, 0x02];
        let mut avcc = (non_idr.len() as u32).to_be_bytes().to_vec();
        avcc.extend_from_slice(&non_idr);
        let out = avcc_to_annex_b(&avcc, 3, &[sps], &[pps]).unwrap();
        let expected = [&H264_AUD_NALU[..], &ANNEX_B_START_CODE[..], &non_idr[..]].concat();
        assert_eq!(out, expected);
    }

    #[test]
    fn compute_monotonic_dts_handles_no_b_frames_and_b_frames() {
        // Sin B-frames: DTS == PTS
        let pts_linear = vec![0, 3000, 6000, 9000, 12000];
        let dts_linear = compute_monotonic_dts(&pts_linear, Some(0), 3000);
        assert_eq!(dts_linear, pts_linear);

        // Con B-frames: I0, P3, B1, B2, P6, B4, B5
        let pts_b = vec![0, 9000, 3000, 6000, 18000, 12000, 15000];
        let dts_b = compute_monotonic_dts(&pts_b, Some(1), 3000);
        assert_eq!(dts_b.len(), pts_b.len());
        for i in 0..pts_b.len() {
            assert!(
                dts_b[i] <= pts_b[i],
                "DTS[{}]={} must be <= PTS[{}]={}",
                i,
                dts_b[i],
                i,
                pts_b[i]
            );
            if i > 0 {
                assert!(
                    dts_b[i] > dts_b[i - 1],
                    "DTS must be strictly increasing: {:?}",
                    dts_b
                );
            }
        }

        // Con B-frames y offset inicial > 0 (segmento intermedio)
        let pts_mid: Vec<u64> = pts_b.iter().map(|p| p + 360_000).collect();
        let dts_mid = compute_monotonic_dts(&pts_mid, Some(1), 3000);
        for i in 0..pts_mid.len() {
            assert!(dts_mid[i] <= pts_mid[i]);
            if i > 0 {
                assert!(dts_mid[i] > dts_mid[i - 1]);
            }
        }
    }

    #[test]
    fn muxer_emits_pat_pmt_pcr_and_wraps_continuity_counters() {
        let mut mux = MpegTsMuxer::new(Some(MkvAudioCodec::AacLc));
        let mut out = Vec::new();
        let video_au = vec![0x00u8; 500];
        mux.write_video_pes(&video_au, 9_000, 6_000, true, &mut out);

        let adts = build_adts_header(64, 3, 2).unwrap();
        let audio_frame = vec![0xABu8; 64];
        mux.write_audio_pes(MkvAudioCodec::AacLc, &audio_frame, 6_000, Some(adts), &mut out)
            .unwrap();

        assert_eq!(out.len() % TS_PACKET_SIZE, 0);
        let chunks: Vec<&[u8]> = out.chunks_exact(TS_PACKET_SIZE).collect();
        assert!(chunks.len() >= 5);
        for chunk in &chunks {
            assert_eq!(chunk[0], TS_SYNC_BYTE);
        }

        // Segmento arranca con PAT + PMT
        assert_eq!((((chunks[0][1] & 0x1F) as u16) << 8) | chunks[0][2] as u16, PID_PAT);
        assert_eq!((((chunks[1][1] & 0x1F) as u16) << 8) | chunks[1][2] as u16, PID_PMT);
        verify_psi_crc(chunks[0]);
        verify_psi_crc(chunks[1]);

        // Primer paquete de video contiene PCR == dts_90k (6_000)
        assert_eq!((((chunks[2][1] & 0x1F) as u16) << 8) | chunks[2][2] as u16, PID_VIDEO);
        assert_eq!(extract_pcr_base(chunks[2]), Some(6_000));

        // Reset y verificación de wrap CC en 0..=15
        mux.reset_for_segment();
        assert_eq!(mux.continuity_counters(), (0, 0, 0, 0));
        let mut many = Vec::new();
        for i in 0..20 {
            mux.write_video_pes(&[0x01, 0x02], i * 3000, i * 3000, false, &mut many);
        }
        let (_, _, cc_v, _) = mux.continuity_counters();
        assert_eq!(cc_v, 20 % 16);
    }
}

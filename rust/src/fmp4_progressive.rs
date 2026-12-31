use std::io;
use std::sync::Arc;

use bytes::Bytes;
use tokio::sync::{mpsc, OwnedSemaphorePermit};

use crate::mkv_demux::{self, MkvPacket};
use crate::mpegts_mux;
use crate::types::{
    ErrorCode, ErrorDto, MkvAudioCodec, MkvAudioTrackInfo, MkvCuePoint, MkvMetadata, MkvSession,
};

/// Escala de tiempo estándar de la pista de video en fMP4 (90 kHz).
pub const VIDEO_TIMESCALE: u32 = 90_000;
const TRACK_ID_VIDEO: u32 = 1;
const TRACK_ID_AUDIO: u32 = 2;
const DEFAULT_VIDEO_DUR_90K: u32 = 3_000;
const MAX_FRAGMENT_VIDEO_SAMPLES: usize = 30;
const STREAM_CHANNEL_CAPACITY: usize = 4;

/// Muestra individual de video o audio para un fragmento `moof`/`mdat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fmp4Sample {
    pub data: Vec<u8>,
    pub duration: u32,
    pub is_sync: bool,
    pub composition_time_offset: i32,
}

/// Resuelve el punto de seek IDR y el offset real en milisegundos para `stream.mp4?t=<sec>`.
/// Si el MKV no posee `Cues`, ignora cualquier `t > 0` y retorna `(None, 0)`.
pub fn resolve_seek_offset(
    metadata: &MkvMetadata,
    requested_sec: f64,
) -> (Option<MkvCuePoint>, u64) {
    if metadata.cues.is_empty() {
        return (None, 0);
    }

    let target_ns = if !requested_sec.is_finite() || requested_sec <= 0.0 {
        0u64
    } else {
        let ns_f64 = requested_sec * 1_000_000_000.0;
        if ns_f64 >= (u64::MAX as f64) {
            u64::MAX
        } else {
            ns_f64.floor() as u64
        }
    };

    match mkv_demux::find_cue_for_time_ns(&metadata.cues, target_ns) {
        Some(cue) => (Some(cue.clone()), cue.time_ns / 1_000_000),
        None => (None, 0),
    }
}

/// Construye el segmento de inicialización fMP4 (`ftyp` + `moov` con `mvhd`, `trak` de video
/// `avc1`/`avcC`, `trak` de audio opcional y `mvex`/`trex`). Todo ocurre en RAM (`DEC-08`).
pub fn build_init_segment(metadata: &MkvMetadata) -> Result<Vec<u8>, ErrorDto> {
    if metadata.video.avcc_raw.is_empty() {
        return Err(ErrorDto::new(
            ErrorCode::ErrMediaMkvParseFailed,
            "missing AVCC CodecPrivate required for fMP4 init segment",
        ));
    }

    let ftyp = build_ftyp_box();
    let mvhd = build_mvhd_box(VIDEO_TIMESCALE, metadata.audio.is_some());
    let video_trak = build_video_trak(metadata);
    let audio_trak = metadata.audio.as_ref().map(build_audio_trak);
    let mvex = build_mvex_box(metadata.audio.is_some());

    let mut moov_children = Vec::with_capacity(
        mvhd.len()
            + video_trak.len()
            + audio_trak.as_ref().map_or(0, Vec::len)
            + mvex.len(),
    );
    moov_children.extend_from_slice(&mvhd);
    moov_children.extend_from_slice(&video_trak);
    if let Some(ref atrak) = audio_trak {
        moov_children.extend_from_slice(atrak);
    }
    moov_children.extend_from_slice(&mvex);
    let moov = make_box(b"moov", &moov_children);

    let mut out = Vec::with_capacity(ftyp.len() + moov.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    Ok(out)
}

/// Construye un fragmento fMP4 (`moof` + `mdat`) con `mfhd`, `traf` (`tfhd`, `tfdt` v1, `trun`)
/// y `data_offset` exacto relativo al inicio de `moof` (`default-base-is-moof`).
pub fn build_media_fragment(
    seq_number: u32,
    base_decode_time_video: u64,
    base_decode_time_audio: Option<u64>,
    video_samples: &[Fmp4Sample],
    audio_samples: &[Fmp4Sample],
) -> Vec<u8> {
    let mfhd = build_mfhd_box(seq_number);

    let include_video = !video_samples.is_empty();
    let include_audio = !audio_samples.is_empty() && base_decode_time_audio.is_some();

    let (video_traf_opt, video_trun_data_offset_rel) = if include_video {
        let (traf, trun_off) = build_video_traf(base_decode_time_video, video_samples);
        (Some(traf), Some(trun_off))
    } else {
        (None, None)
    };

    let (audio_traf_opt, audio_trun_data_offset_rel) = if include_audio {
        let base_dt = base_decode_time_audio.unwrap_or(0);
        let (traf, trun_off) = build_audio_traf(base_dt, audio_samples);
        (Some(traf), Some(trun_off))
    } else {
        (None, None)
    };

    let video_payload_len: usize = video_samples.iter().map(|s| s.data.len()).sum();
    let audio_payload_len: usize = audio_samples.iter().map(|s| s.data.len()).sum();

    let mut moof_body = Vec::with_capacity(
        mfhd.len()
            + video_traf_opt.as_ref().map_or(0, Vec::len)
            + audio_traf_opt.as_ref().map_or(0, Vec::len),
    );
    moof_body.extend_from_slice(&mfhd);

    let video_patch_pos = if let (Some(vtraf), Some(rel)) = (video_traf_opt, video_trun_data_offset_rel)
    {
        let pos = 8 + moof_body.len() + rel;
        moof_body.extend_from_slice(&vtraf);
        Some(pos)
    } else {
        None
    };

    let audio_patch_pos = if let (Some(atraf), Some(rel)) = (audio_traf_opt, audio_trun_data_offset_rel)
    {
        let pos = 8 + moof_body.len() + rel;
        moof_body.extend_from_slice(&atraf);
        Some(pos)
    } else {
        None
    };

    let mut moof = make_box(b"moof", &moof_body);
    let moof_len = moof.len();

    // Con `default-base-is-moof` (0x020000), `data_offset` se mide desde el byte 0 de `moof`.
    let video_data_offset = (moof_len + 8) as i32;
    let audio_data_offset = (moof_len + 8 + video_payload_len) as i32;

    if let Some(pos) = video_patch_pos {
        moof[pos..pos + 4].copy_from_slice(&video_data_offset.to_be_bytes());
    }
    if let Some(pos) = audio_patch_pos {
        moof[pos..pos + 4].copy_from_slice(&audio_data_offset.to_be_bytes());
    }

    let mdat_len = 8usize + video_payload_len + audio_payload_len;
    let mut out = Vec::with_capacity(moof_len + mdat_len);
    out.extend_from_slice(&moof);
    out.extend_from_slice(&(mdat_len as u32).to_be_bytes());
    out.extend_from_slice(b"mdat");
    for s in video_samples {
        out.extend_from_slice(&s.data);
    }
    for s in audio_samples {
        out.extend_from_slice(&s.data);
    }
    out
}

/// Inicia el streaming incremental fMP4 progresivo en RAM desde el FD SAF vía `pread64`.
/// - Retiene `remux_permit` y `media_permit` dentro de la tarea de streaming para liberación RAII
///   inmediata al completar, fallar o desconectarse el cliente (`EPIPE`/`ECONNRESET`/drop).
/// - No utiliza `cache_mp4` ni archivos temporales en disco (`DEC-08`).
pub fn stream_fmp4_progressive(
    session: Arc<MkvSession>,
    requested_sec: f64,
    remux_permit: OwnedSemaphorePermit,
    media_permit: OwnedSemaphorePermit,
) -> Result<(u64, mpsc::Receiver<Result<Bytes, io::Error>>), ErrorDto> {
    let (cue, base_offset_ms) = resolve_seek_offset(&session.metadata, requested_sec);
    let init_segment = build_init_segment(&session.metadata)?;

    let (tx, rx) = mpsc::channel::<Result<Bytes, io::Error>>(STREAM_CHANNEL_CAPACITY);

    tokio::task::spawn_blocking(move || {
        // Mantenemos ambos permisos vivos durante toda la vida útil del streaming.
        let _remux_guard = remux_permit;
        let _media_guard = media_permit;

        if tx.blocking_send(Ok(Bytes::from(init_segment))).is_err() {
            return;
        }

        let video_default_dur = session
            .metadata
            .video
            .default_duration_ns
            .map(mpegts_mux::ns_to_90k)
            .filter(|&d| d > 0)
            .unwrap_or(DEFAULT_VIDEO_DUR_90K as u64) as u32;

        let audio_meta = session.metadata.audio.as_ref();
        let audio_timescale = audio_meta.map(|a| a.sample_rate.max(1)).unwrap_or(48_000);
        let audio_default_dur = audio_meta
            .map(|a| default_audio_frame_duration(a.codec))
            .unwrap_or(1024);

        let mut seq_number: u32 = 1;
        let mut video_samples: Vec<Fmp4Sample> = Vec::new();
        let mut audio_samples: Vec<Fmp4Sample> = Vec::new();
        let mut base_dt_video: Option<u64> = None;
        let mut base_dt_audio: Option<u64> = None;
        let mut next_dt_video: u64 = 0;
        let mut next_dt_audio: u64 = 0;
        let mut aborted = false;

        let result = mkv_demux::for_each_packet_from_cue(
            Arc::clone(&session.file),
            session.file_size,
            &session.metadata,
            cue.as_ref(),
            |pkt: MkvPacket| {
                if tx.is_closed() {
                    aborted = true;
                    return Ok(false);
                }

                if pkt.is_video {
                    if pkt.is_keyframe && !video_samples.is_empty()
                        || video_samples.len() >= MAX_FRAGMENT_VIDEO_SAMPLES
                    {
                        let frag = build_media_fragment(
                            seq_number,
                            base_dt_video.unwrap_or(0),
                            base_dt_audio,
                            &video_samples,
                            &audio_samples,
                        );
                        seq_number = seq_number.saturating_add(1);
                        video_samples.clear();
                        audio_samples.clear();
                        base_dt_video = None;
                        base_dt_audio = None;

                        if tx.blocking_send(Ok(Bytes::from(frag))).is_err() {
                            aborted = true;
                            return Ok(false);
                        }
                    }

                    if base_dt_video.is_none() {
                        base_dt_video = Some(pkt.pts_90k);
                        next_dt_video = pkt.pts_90k;
                    }
                    let dur = pkt
                        .duration_ns
                        .map(|d| ns_to_timescale(d, VIDEO_TIMESCALE).max(1) as u32)
                        .unwrap_or(video_default_dur);
                    let cts_offset = (pkt.pts_90k as i128 - next_dt_video as i128)
                        .clamp(i32::MIN as i128, i32::MAX as i128)
                        as i32;
                    next_dt_video = next_dt_video.saturating_add(dur as u64);

                    video_samples.push(Fmp4Sample {
                        data: pkt.data,
                        duration: dur,
                        is_sync: pkt.is_keyframe,
                        composition_time_offset: cts_offset,
                    });
                } else if audio_meta.is_some() {
                    let ts = ns_to_timescale(pkt.timestamp_ns, audio_timescale);
                    if base_dt_audio.is_none() {
                        base_dt_audio = Some(ts);
                        next_dt_audio = ts;
                    }
                    let dur = pkt
                        .duration_ns
                        .map(|d| ns_to_timescale(d, audio_timescale).max(1) as u32)
                        .unwrap_or(audio_default_dur);
                    next_dt_audio = next_dt_audio.saturating_add(dur as u64);

                    audio_samples.push(Fmp4Sample {
                        data: pkt.data,
                        duration: dur,
                        is_sync: true,
                        composition_time_offset: 0,
                    });
                }

                Ok(true)
            },
        );

        if aborted {
            return;
        }

        match result {
            Ok(()) => {
                if !video_samples.is_empty() || !audio_samples.is_empty() {
                    let frag = build_media_fragment(
                        seq_number,
                        base_dt_video.unwrap_or(next_dt_video),
                        base_dt_audio.or(if audio_samples.is_empty() {
                            None
                        } else {
                            Some(next_dt_audio)
                        }),
                        &video_samples,
                        &audio_samples,
                    );
                    let _ = tx.blocking_send(Ok(Bytes::from(frag)));
                }
            }
            Err(err) => {
                let _ = tx.blocking_send(Err(io::Error::new(io::ErrorKind::InvalidData, err.detail)));
            }
        }
    });

    Ok((base_offset_ms, rx))
}

#[inline]
fn ns_to_timescale(ns: u64, timescale: u32) -> u64 {
    ((ns as u128).saturating_mul(timescale as u128) / 1_000_000_000) as u64
}

#[inline]
fn default_audio_frame_duration(codec: MkvAudioCodec) -> u32 {
    match codec {
        MkvAudioCodec::AacLc => 1024,
        MkvAudioCodec::Mp3 => 1152,
        MkvAudioCodec::Ac3 | MkvAudioCodec::Eac3 => 1536,
    }
}

fn make_box(box_type: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total_len = 8usize + payload.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&(total_len as u32).to_be_bytes());
    out.extend_from_slice(box_type);
    out.extend_from_slice(payload);
    out
}

fn make_full_box(box_type: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let total_len = 12usize + payload.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&(total_len as u32).to_be_bytes());
    out.extend_from_slice(box_type);
    let vf = ((version as u32) << 24) | (flags & 0x00FF_FFFF);
    out.extend_from_slice(&vf.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn build_ftyp_box() -> Vec<u8> {
    let mut payload = Vec::with_capacity(24);
    payload.extend_from_slice(b"isom");
    payload.extend_from_slice(&0x0000_0200u32.to_be_bytes());
    payload.extend_from_slice(b"isom");
    payload.extend_from_slice(b"iso6");
    payload.extend_from_slice(b"avc1");
    payload.extend_from_slice(b"mp41");
    make_box(b"ftyp", &payload)
}

fn build_mvhd_box(timescale: u32, has_audio: bool) -> Vec<u8> {
    let mut p = Vec::with_capacity(96);
    p.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes()); // duration (fragmented)
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    p.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    p.extend_from_slice(&[0u8; 10]); // reserved
    // Unity matrix
    let matrix: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];
    for v in matrix {
        p.extend_from_slice(&v.to_be_bytes());
    }
    p.extend_from_slice(&[0u8; 24]); // pre_defined
    let next_track_id: u32 = if has_audio { 3 } else { 2 };
    p.extend_from_slice(&next_track_id.to_be_bytes());
    make_full_box(b"mvhd", 0, 0, &p)
}

fn build_tkhd_box(track_id: u32, is_audio: bool, width: u32, height: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(80);
    p.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    p.extend_from_slice(&track_id.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes()); // reserved
    p.extend_from_slice(&0u32.to_be_bytes()); // duration
    p.extend_from_slice(&[0u8; 8]); // reserved
    p.extend_from_slice(&0u16.to_be_bytes()); // layer
    p.extend_from_slice(&(if is_audio { 1u16 } else { 0u16 }).to_be_bytes()); // alternate_group
    p.extend_from_slice(&(if is_audio { 0x0100u16 } else { 0u16 }).to_be_bytes()); // volume
    p.extend_from_slice(&0u16.to_be_bytes()); // reserved
    let matrix: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];
    for v in matrix {
        p.extend_from_slice(&v.to_be_bytes());
    }
    p.extend_from_slice(&(width << 16).to_be_bytes());
    p.extend_from_slice(&(height << 16).to_be_bytes());
    make_full_box(b"tkhd", 0, 0x0000_0003, &p)
}

fn build_mdhd_box(timescale: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(20);
    p.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes()); // duration
    p.extend_from_slice(&0x55C4u16.to_be_bytes()); // language = "und"
    p.extend_from_slice(&0u16.to_be_bytes()); // pre_defined
    make_full_box(b"mdhd", 0, 0, &p)
}

fn build_hdlr_box(handler_type: &[u8; 4], name: &str) -> Vec<u8> {
    let mut p = Vec::with_capacity(21 + name.len());
    p.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
    p.extend_from_slice(handler_type);
    p.extend_from_slice(&[0u8; 12]); // reserved
    p.extend_from_slice(name.as_bytes());
    p.push(0); // null terminator
    make_full_box(b"hdlr", 0, 0, &p)
}

fn build_dinf_box() -> Vec<u8> {
    let url = make_full_box(b"url ", 0, 0x0000_0001, &[]);
    let mut dref_p = Vec::with_capacity(4 + url.len());
    dref_p.extend_from_slice(&1u32.to_be_bytes());
    dref_p.extend_from_slice(&url);
    let dref = make_full_box(b"dref", 0, 0, &dref_p);
    make_box(b"dinf", &dref)
}

fn build_empty_stbl_tail() -> Vec<u8> {
    let stts = make_full_box(b"stts", 0, 0, &0u32.to_be_bytes());
    let stsc = make_full_box(b"stsc", 0, 0, &0u32.to_be_bytes());
    let stsz = make_full_box(b"stsz", 0, 0, &[0u8; 8]);
    let stco = make_full_box(b"stco", 0, 0, &0u32.to_be_bytes());
    let mut out = Vec::with_capacity(stts.len() + stsc.len() + stsz.len() + stco.len());
    out.extend_from_slice(&stts);
    out.extend_from_slice(&stsc);
    out.extend_from_slice(&stsz);
    out.extend_from_slice(&stco);
    out
}

fn build_video_trak(metadata: &MkvMetadata) -> Vec<u8> {
    let tkhd = build_tkhd_box(
        TRACK_ID_VIDEO,
        false,
        metadata.video.width,
        metadata.video.height,
    );
    let mdhd = build_mdhd_box(VIDEO_TIMESCALE);
    let hdlr = build_hdlr_box(b"vide", "VideoHandler");

    let vmhd = make_full_box(b"vmhd", 0, 0x0000_0001, &[0u8; 8]);
    let dinf = build_dinf_box();

    let avcc = make_box(b"avcC", &metadata.video.avcc_raw);
    let mut avc1_p = Vec::with_capacity(78 + avcc.len());
    avc1_p.extend_from_slice(&[0u8; 6]); // reserved
    avc1_p.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    avc1_p.extend_from_slice(&[0u8; 16]); // pre_defined + reserved
    avc1_p.extend_from_slice(&(metadata.video.width as u16).to_be_bytes());
    avc1_p.extend_from_slice(&(metadata.video.height as u16).to_be_bytes());
    avc1_p.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // horizresolution 72 dpi
    avc1_p.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // vertresolution 72 dpi
    avc1_p.extend_from_slice(&0u32.to_be_bytes()); // reserved
    avc1_p.extend_from_slice(&1u16.to_be_bytes()); // frame_count
    avc1_p.extend_from_slice(&[0u8; 32]); // compressorname
    avc1_p.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
    avc1_p.extend_from_slice(&(-1i16).to_be_bytes()); // pre_defined
    avc1_p.extend_from_slice(&avcc);
    let avc1 = make_box(b"avc1", &avc1_p);

    let mut stsd_p = Vec::with_capacity(4 + avc1.len());
    stsd_p.extend_from_slice(&1u32.to_be_bytes());
    stsd_p.extend_from_slice(&avc1);
    let stsd = make_full_box(b"stsd", 0, 0, &stsd_p);

    let mut stbl_p = stsd;
    stbl_p.extend_from_slice(&build_empty_stbl_tail());
    let stbl = make_box(b"stbl", &stbl_p);

    let mut minf_p = vmhd;
    minf_p.extend_from_slice(&dinf);
    minf_p.extend_from_slice(&stbl);
    let minf = make_box(b"minf", &minf_p);

    let mut mdia_p = mdhd;
    mdia_p.extend_from_slice(&hdlr);
    mdia_p.extend_from_slice(&minf);
    let mdia = make_box(b"mdia", &mdia_p);

    let mut trak_p = tkhd;
    trak_p.extend_from_slice(&mdia);
    make_box(b"trak", &trak_p)
}

fn build_esds_box(object_type_indication: u8, asc: &[u8]) -> Vec<u8> {
    let dec_spec_len = if asc.is_empty() { 0 } else { 2 + asc.len() };
    let dec_config_payload_len = 13 + dec_spec_len;
    let dec_config_len = 2 + dec_config_payload_len;
    let es_desc_payload_len = 3 + dec_config_len + 3; // SLConfigDescriptor (3 B)

    let mut p = Vec::with_capacity(2 + es_desc_payload_len);
    // ES_Descriptor (tag 0x03)
    p.push(0x03);
    p.push(es_desc_payload_len as u8);
    p.extend_from_slice(&TRACK_ID_AUDIO.to_be_bytes()[2..4]); // ES_ID
    p.push(0x00); // flags

    // DecoderConfigDescriptor (tag 0x04)
    p.push(0x04);
    p.push(dec_config_payload_len as u8);
    p.push(object_type_indication); // 0x40 AAC, 0x6B MP3
    p.push(0x15); // streamType = audio (0x05 << 2) | 1
    p.extend_from_slice(&[0u8; 3]); // bufferSizeDB
    p.extend_from_slice(&128_000u32.to_be_bytes()); // maxBitrate
    p.extend_from_slice(&128_000u32.to_be_bytes()); // avgBitrate

    if !asc.is_empty() {
        // DecoderSpecificInfo (tag 0x05)
        p.push(0x05);
        p.push(asc.len() as u8);
        p.extend_from_slice(asc);
    }

    // SLConfigDescriptor (tag 0x06)
    p.push(0x06);
    p.push(0x01);
    p.push(0x02);

    make_full_box(b"esds", 0, 0, &p)
}

fn build_audio_trak(audio: &MkvAudioTrackInfo) -> Vec<u8> {
    let timescale = audio.sample_rate.max(1);
    let tkhd = build_tkhd_box(TRACK_ID_AUDIO, true, 0, 0);
    let mdhd = build_mdhd_box(timescale);
    let hdlr = build_hdlr_box(b"soun", "SoundHandler");

    let smhd = make_full_box(b"smhd", 0, 0, &[0u8; 4]);
    let dinf = build_dinf_box();

    let (sample_entry_type, codec_box): (&[u8; 4], Vec<u8>) = match audio.codec {
        MkvAudioCodec::AacLc => {
            let asc = if !audio.audio_specific_config.is_empty() {
                audio.audio_specific_config.clone()
            } else {
                let freq_idx = audio
                    .sampling_frequency_index
                    .or_else(|| mpegts_mux::sample_rate_to_adts_index(audio.sample_rate))
                    .unwrap_or(3);
                let ch = audio.channels.clamp(1, 7);
                vec![(2u8 << 3) | (freq_idx >> 1), ((freq_idx & 1) << 7) | (ch << 3)]
            };
            (b"mp4a", build_esds_box(0x40, &asc))
        }
        MkvAudioCodec::Mp3 => (b"mp4a", build_esds_box(0x6B, &[])),
        MkvAudioCodec::Ac3 => (b"ac-3", make_box(b"dac3", &[0x00, 0x00, 0x00])),
        MkvAudioCodec::Eac3 => (b"ec-3", make_box(b"dec3", &[0x00, 0x00, 0x00])),
    };

    let mut entry_p = Vec::with_capacity(28 + codec_box.len());
    entry_p.extend_from_slice(&[0u8; 6]); // reserved
    entry_p.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    entry_p.extend_from_slice(&[0u8; 8]); // reserved
    entry_p.extend_from_slice(&(audio.channels.max(1) as u16).to_be_bytes());
    entry_p.extend_from_slice(&16u16.to_be_bytes()); // samplesize
    entry_p.extend_from_slice(&[0u8; 4]); // pre_defined + reserved
    entry_p.extend_from_slice(&(timescale << 16).to_be_bytes());
    entry_p.extend_from_slice(&codec_box);
    let sample_entry = make_box(sample_entry_type, &entry_p);

    let mut stsd_p = Vec::with_capacity(4 + sample_entry.len());
    stsd_p.extend_from_slice(&1u32.to_be_bytes());
    stsd_p.extend_from_slice(&sample_entry);
    let stsd = make_full_box(b"stsd", 0, 0, &stsd_p);

    let mut stbl_p = stsd;
    stbl_p.extend_from_slice(&build_empty_stbl_tail());
    let stbl = make_box(b"stbl", &stbl_p);

    let mut minf_p = smhd;
    minf_p.extend_from_slice(&dinf);
    minf_p.extend_from_slice(&stbl);
    let minf = make_box(b"minf", &minf_p);

    let mut mdia_p = mdhd;
    mdia_p.extend_from_slice(&hdlr);
    mdia_p.extend_from_slice(&minf);
    let mdia = make_box(b"mdia", &mdia_p);

    let mut trak_p = tkhd;
    trak_p.extend_from_slice(&mdia);
    make_box(b"trak", &trak_p)
}

fn build_trex_box(track_id: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(20);
    p.extend_from_slice(&track_id.to_be_bytes());
    p.extend_from_slice(&1u32.to_be_bytes()); // default_sample_description_index
    p.extend_from_slice(&0u32.to_be_bytes()); // default_sample_duration
    p.extend_from_slice(&0u32.to_be_bytes()); // default_sample_size
    p.extend_from_slice(&0u32.to_be_bytes()); // default_sample_flags
    make_full_box(b"trex", 0, 0, &p)
}

fn build_mvex_box(has_audio: bool) -> Vec<u8> {
    let mut p = build_trex_box(TRACK_ID_VIDEO);
    if has_audio {
        p.extend_from_slice(&build_trex_box(TRACK_ID_AUDIO));
    }
    make_box(b"mvex", &p)
}

fn build_mfhd_box(seq_number: u32) -> Vec<u8> {
    make_full_box(b"mfhd", 0, 0, &seq_number.to_be_bytes())
}

fn build_tfhd_box(track_id: u32) -> Vec<u8> {
    // flags 0x020000 = default-base-is-moof
    make_full_box(b"tfhd", 0, 0x0002_0000, &track_id.to_be_bytes())
}

fn build_tfdt_box(base_decode_time: u64) -> Vec<u8> {
    make_full_box(b"tfdt", 1, 0, &base_decode_time.to_be_bytes())
}

/// Construye `traf` de video y devuelve también el offset relativo del campo `data_offset` dentro del `trun`.
fn build_video_traf(base_decode_time: u64, samples: &[Fmp4Sample]) -> (Vec<u8>, usize) {
    let tfhd = build_tfhd_box(TRACK_ID_VIDEO);
    let tfdt = build_tfdt_box(base_decode_time);

    // version 1 (composition_time_offset con signo), flags:
    // data-offset (0x001) | duration (0x100) | size (0x200) | flags (0x400) | cts-offset (0x800)
    let flags = 0x0000_0F01u32;
    let mut trun_p = Vec::with_capacity(8 + samples.len() * 16);
    trun_p.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    trun_p.extend_from_slice(&0i32.to_be_bytes()); // placeholder para data_offset
    for s in samples {
        let sample_flags: u32 = if s.is_sync { 0x0200_0000 } else { 0x0101_0000 };
        trun_p.extend_from_slice(&s.duration.to_be_bytes());
        trun_p.extend_from_slice(&(s.data.len() as u32).to_be_bytes());
        trun_p.extend_from_slice(&sample_flags.to_be_bytes());
        trun_p.extend_from_slice(&s.composition_time_offset.to_be_bytes());
    }
    let trun = make_full_box(b"trun", 1, flags, &trun_p);

    let data_offset_rel_in_traf = 8 + tfhd.len() + tfdt.len() + 12 + 4;
    let mut traf_p = Vec::with_capacity(tfhd.len() + tfdt.len() + trun.len());
    traf_p.extend_from_slice(&tfhd);
    traf_p.extend_from_slice(&tfdt);
    traf_p.extend_from_slice(&trun);

    (make_box(b"traf", &traf_p), data_offset_rel_in_traf)
}

/// Construye `traf` de audio y devuelve también el offset relativo del campo `data_offset` dentro del `trun`.
fn build_audio_traf(base_decode_time: u64, samples: &[Fmp4Sample]) -> (Vec<u8>, usize) {
    let tfhd = build_tfhd_box(TRACK_ID_AUDIO);
    let tfdt = build_tfdt_box(base_decode_time);

    // version 0, flags: data-offset (0x001) | duration (0x100) | size (0x200)
    let flags = 0x0000_0301u32;
    let mut trun_p = Vec::with_capacity(8 + samples.len() * 8);
    trun_p.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    trun_p.extend_from_slice(&0i32.to_be_bytes()); // placeholder para data_offset
    for s in samples {
        trun_p.extend_from_slice(&s.duration.to_be_bytes());
        trun_p.extend_from_slice(&(s.data.len() as u32).to_be_bytes());
    }
    let trun = make_full_box(b"trun", 0, flags, &trun_p);

    let data_offset_rel_in_traf = 8 + tfhd.len() + tfdt.len() + 12 + 4;
    let mut traf_p = Vec::with_capacity(tfhd.len() + tfdt.len() + trun.len());
    traf_p.extend_from_slice(&tfhd);
    traf_p.extend_from_slice(&tfdt);
    traf_p.extend_from_slice(&trun);

    (make_box(b"traf", &traf_p), data_offset_rel_in_traf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MkvVideoTrackInfo;

    fn sample_meta(with_audio: bool, cues: Vec<MkvCuePoint>) -> MkvMetadata {
        MkvMetadata {
            timestamp_scale_ns: 1_000_000,
            duration_ms: Some(60_000),
            video: MkvVideoTrackInfo {
                track_number: 1,
                codec_id: "V_MPEG4/ISO/AVC".to_string(),
                width: 1920,
                height: 1080,
                profile_idc: 100,
                level_idc: 40,
                nal_length_size: 4,
                sps_list: vec![vec![0x67, 0x64, 0x00, 0x28]],
                pps_list: vec![vec![0x68, 0xEE, 0x3C, 0x80]],
                max_num_reorder_frames: Some(2),
                avcc_raw: vec![
                    0x01, 0x64, 0x00, 0x28, 0xFF, 0xE1, 0x00, 0x04, 0x67, 0x64, 0x00, 0x28, 0x01,
                    0x00, 0x04, 0x68, 0xEE, 0x3C, 0x80,
                ],
                header_stripping: None,
                default_duration_ns: Some(33_333_333),
            },
            audio: if with_audio {
                Some(MkvAudioTrackInfo {
                    track_number: 2,
                    codec: MkvAudioCodec::AacLc,
                    codec_id: "A_AAC".to_string(),
                    language: Some("spa".to_string()),
                    sample_rate: 48_000,
                    channels: 2,
                    audio_specific_config: vec![0x11, 0x90],
                    sampling_frequency_index: Some(3),
                    header_stripping: None,
                })
            } else {
                None
            },
            cues,
            embedded_subtitle: None,
            warnings: Vec::new(),
            codec_summary: "MKV H.264 HP@L4.0 + AAC-LC".to_string(),
            needs_ac3_check: false,
            needs_eac3_check: false,
            needs_hevc_check: false,
            needs_vp9_check: false,
            pending_probe_reason: None,
        }
    }

    fn iter_boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
        let mut out = Vec::new();
        let mut off = 0usize;
        while off + 8 <= data.len() {
            let size = u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
                as usize;
            assert!(size >= 8 && off + size <= data.len(), "invalid box bounds");
            let ty: [u8; 4] = [data[off + 4], data[off + 5], data[off + 6], data[off + 7]];
            out.push((ty, &data[off + 8..off + size]));
            off += size;
        }
        assert_eq!(off, data.len(), "trailing unparsed box bytes");
        out
    }

    #[test]
    fn resolve_seek_offset_ignores_t_without_cues_and_snaps_with_cues() {
        let no_cues = sample_meta(true, Vec::new());
        assert_eq!(resolve_seek_offset(&no_cues, 30.0), (None, 0));
        assert_eq!(resolve_seek_offset(&no_cues, 0.0), (None, 0));

        let with_cues = sample_meta(
            true,
            vec![
                MkvCuePoint {
                    time_ns: 0,
                    cluster_pos: 100,
                    relative_pos: None,
                },
                MkvCuePoint {
                    time_ns: 12_500_000_000,
                    cluster_pos: 200,
                    relative_pos: None,
                },
                MkvCuePoint {
                    time_ns: 28_000_000_000,
                    cluster_pos: 300,
                    relative_pos: None,
                },
            ],
        );
        let (cue, offset_ms) = resolve_seek_offset(&with_cues, 30.0);
        assert_eq!(offset_ms, 28_000);
        assert_eq!(cue.expect("cue present").cluster_pos, 300);

        let (cue2, offset_ms2) = resolve_seek_offset(&with_cues, 15.0);
        assert_eq!(offset_ms2, 12_500);
        assert_eq!(cue2.expect("cue present").cluster_pos, 200);
    }

    #[test]
    fn build_init_segment_contains_ftyp_moov_mvex_trex() {
        let meta = sample_meta(true, Vec::new());
        let init = build_init_segment(&meta).expect("init segment");
        let top = iter_boxes(&init);
        assert_eq!(top.len(), 2);
        assert_eq!(&top[0].0, b"ftyp");
        assert_eq!(&top[1].0, b"moov");

        let moov_children = iter_boxes(top[1].1);
        let tags: Vec<&[u8; 4]> = moov_children.iter().map(|(t, _)| t).collect();
        assert_eq!(tags, vec![b"mvhd", b"trak", b"trak", b"mvex"]);

        let mvex_children = iter_boxes(moov_children[3].1);
        assert_eq!(mvex_children.len(), 2);
        assert_eq!(&mvex_children[0].0, b"trex");
        assert_eq!(&mvex_children[1].0, b"trex");
        assert_eq!(u32::from_be_bytes(mvex_children[0].1[4..8].try_into().unwrap()), 1);
        assert_eq!(u32::from_be_bytes(mvex_children[1].1[4..8].try_into().unwrap()), 2);
    }

    #[test]
    fn build_media_fragment_emits_moof_mdat_with_exact_data_offsets() {
        let v_samples = vec![
            Fmp4Sample {
                data: vec![0x11u8; 100],
                duration: 3_000,
                is_sync: true,
                composition_time_offset: 6_000,
            },
            Fmp4Sample {
                data: vec![0x22u8; 50],
                duration: 3_000,
                is_sync: false,
                composition_time_offset: -3_000,
            },
        ];
        let a_samples = vec![Fmp4Sample {
            data: vec![0xAAu8; 40],
            duration: 1_024,
            is_sync: true,
            composition_time_offset: 0,
        }];

        let frag = build_media_fragment(7, 90_000, Some(48_000), &v_samples, &a_samples);
        let top = iter_boxes(&frag);
        assert_eq!(top.len(), 2);
        assert_eq!(&top[0].0, b"moof");
        assert_eq!(&top[1].0, b"mdat");

        let moof_size = top[0].1.len() + 8;
        let mdat_payload_offset = moof_size + 8;
        assert_eq!(top[1].1.len(), 100 + 50 + 40);

        let moof_children = iter_boxes(top[0].1);
        assert_eq!(&moof_children[0].0, b"mfhd");
        assert_eq!(u32::from_be_bytes(moof_children[0].1[4..8].try_into().unwrap()), 7);

        // Video traf
        assert_eq!(&moof_children[1].0, b"traf");
        let v_traf = iter_boxes(moof_children[1].1);
        assert_eq!(&v_traf[0].0, b"tfhd");
        assert_eq!(&v_traf[1].0, b"tfdt");
        assert_eq!(u64::from_be_bytes(v_traf[1].1[4..12].try_into().unwrap()), 90_000);
        assert_eq!(&v_traf[2].0, b"trun");
        let v_data_offset = i32::from_be_bytes(v_traf[2].1[8..12].try_into().unwrap()) as usize;
        assert_eq!(v_data_offset, mdat_payload_offset);
        assert_eq!(&frag[v_data_offset..v_data_offset + 100], &[0x11u8; 100]);

        // Audio traf
        assert_eq!(&moof_children[2].0, b"traf");
        let a_traf = iter_boxes(moof_children[2].1);
        assert_eq!(&a_traf[0].0, b"tfhd");
        assert_eq!(&a_traf[1].0, b"tfdt");
        assert_eq!(u64::from_be_bytes(a_traf[1].1[4..12].try_into().unwrap()), 48_000);
        assert_eq!(&a_traf[2].0, b"trun");
        let a_data_offset = i32::from_be_bytes(a_traf[2].1[8..12].try_into().unwrap()) as usize;
        assert_eq!(a_data_offset, mdat_payload_offset + 150);
        assert_eq!(&frag[a_data_offset..a_data_offset + 40], &[0xAAu8; 40]);
    }
}

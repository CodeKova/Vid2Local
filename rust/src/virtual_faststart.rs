use std::collections::HashSet;
use std::fs::File;
use std::io::ErrorKind;
use std::os::unix::fs::FileExt;
use std::sync::Arc;

use bytes::Bytes;
use shiguredo_mp4::boxes::{Co64Box, MoovBox, StcoBox};
use shiguredo_mp4::{Decode, Either, Encode};

use crate::types::{ErrorCode, MediaInspection, MediaMode, VirtualFileLayout, MAX_MOOV_BYTES};

const U32_MAX_U64: u64 = u32::MAX as u64;
const MDAT_HEADER_32_LEN: usize = 8;
const MDAT_HEADER_64_LEN: usize = 16;

/// Builds a `VirtualFileLayout` using `direct_mp4` when `moov` precedes `mdat`
/// and no track stripping is required, or `virtual_faststart_mp4` otherwise.
pub fn build_layout(
    file: Arc<File>,
    inspection: &MediaInspection,
) -> Result<VirtualFileLayout, (ErrorCode, String)> {
    if inspection.moov_len > MAX_MOOV_BYTES {
        return Err((
            ErrorCode::ErrMediaMp4MoovTooLarge,
            format!(
                "moov atom size {} exceeds maximum {} bytes",
                inspection.moov_len, MAX_MOOV_BYTES
            ),
        ));
    }

    if inspection.moov_before_mdat && !inspection.force_faststart {
        return Ok(VirtualFileLayout {
            mode: MediaMode::DirectMp4,
            segment0: Bytes::new(),
            file,
            segment1_start: 0,
            segment1_end: inspection.file_size,
            virtual_len: inspection.file_size,
        });
    }

    build_virtual_layout_with_offset_bias(file, inspection, 0)
}

/// Constructs a `virtual_faststart_mp4` layout applying an optional synthetic
/// `offset_bias` (used in unit tests to verify `stco` -> `co64` promotion across
/// `u32::MAX` without allocating a 4 GiB fixture on disk).
pub(crate) fn build_virtual_layout_with_offset_bias(
    file: Arc<File>,
    inspection: &MediaInspection,
    offset_bias: u64,
) -> Result<VirtualFileLayout, (ErrorCode, String)> {
    let (layout, _iterations) =
        build_virtual_layout_internal(file, inspection, offset_bias)?;
    Ok(layout)
}

fn build_virtual_layout_internal(
    file: Arc<File>,
    inspection: &MediaInspection,
    offset_bias: u64,
) -> Result<(VirtualFileLayout, usize), (ErrorCode, String)> {
    validate_inspection_bounds(inspection)?;

    let ftyp_bytes = read_slice_at(&file, inspection.ftyp_start, inspection.ftyp_len, "ftyp")?;

    let raw_moov = read_slice_at(&file, inspection.moov_start, inspection.moov_len, "moov")?;
    let (mut moov, consumed) = MoovBox::decode(&raw_moov).map_err(|e| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("failed to decode moov box: {e}"),
        )
    })?;
    drop(raw_moov);

    if consumed != inspection.moov_len as usize {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!(
                "moov decoded length mismatch: expected {}, got {consumed}",
                inspection.moov_len
            ),
        ));
    }

    if !inspection.drop_track_ids.is_empty() {
        let drop_set: HashSet<u32> = inspection.drop_track_ids.iter().copied().collect();
        moov.trak_boxes
            .retain(|trak| !drop_set.contains(&trak.tkhd_box.track_id));
    }

    if moov.trak_boxes.is_empty() {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "no tracks remaining after pruning incompatible audio tracks".to_string(),
        ));
    }

    let mdat_payload_len = inspection
        .mdat_payload_end
        .checked_sub(inspection.mdat_payload_start)
        .ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "invalid mdat payload range".to_string(),
            )
        })?;
    let mdat_header = build_mdat_header(inspection.mdat_header_len, mdat_payload_len)?;
    let mdat_header_len = mdat_header.len() as u64;

    // Encode once after pruning to establish the exact base `moov` byte length
    // before entering the fixed-point offset loop. Every subsequent `stco` -> `co64`
    // promotion on track `i` adds strictly `4 * chunk_count[i]` bytes.
    let initial_moov_bytes = moov.encode_to_vec().map_err(|e| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("failed to encode pruned moov box: {e}"),
        )
    })?;
    let base_moov_len = initial_moov_bytes.len() as u64;
    drop(initial_moov_bytes);

    if base_moov_len > MAX_MOOV_BYTES {
        return Err((
            ErrorCode::ErrMediaMp4MoovTooLarge,
            format!(
                "pruned moov size {base_moov_len} exceeds maximum {} bytes",
                MAX_MOOV_BYTES
            ),
        ));
    }

    let track_count = moov.trak_boxes.len();
    let max_iters = track_count.saturating_add(1);

    let original_offsets: Vec<Vec<u64>> = moov
        .trak_boxes
        .iter()
        .map(|trak| match &trak.mdia_box.minf_box.stbl_box.stco_or_co64_box {
            Either::A(stco) => stco.chunk_offsets.iter().map(|&o| o as u64).collect(),
            Either::B(co64) => co64.chunk_offsets.clone(),
        })
        .collect();

    // Monotonic flags: a track that is `co64` initially or promoted in any
    // iteration is never demoted back to `stco`.
    let mut is_co64: Vec<bool> = moov
        .trak_boxes
        .iter()
        .map(|trak| {
            matches!(
                trak.mdia_box.minf_box.stbl_box.stco_or_co64_box,
                Either::B(_)
            )
        })
        .collect();

    let mut current_moov_len = base_moov_len;
    let mut converged_iters = 0usize;
    let mut converged = false;

    for iter in 1..=max_iters {
        let new_payload_start = (ftyp_bytes.len() as u64)
            .checked_add(current_moov_len)
            .and_then(|v| v.checked_add(mdat_header_len))
            .ok_or_else(|| {
                (
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "virtual mdat payload start overflow".to_string(),
                )
            })?;

        let shift: i128 = (new_payload_start as i128)
            .checked_sub(inspection.mdat_payload_start as i128)
            .and_then(|s| s.checked_add(offset_bias as i128))
            .ok_or_else(|| {
                (
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "chunk offset shift overflow".to_string(),
                )
            })?;

        let mut next_moov_len = current_moov_len;

        for (i, orig_track_offsets) in original_offsets.iter().enumerate() {
            let mut promoted_now = false;
            let mut needs_co64 = is_co64[i];

            if !needs_co64 {
                for &orig_off in orig_track_offsets {
                    let patched = apply_shift(orig_off, shift)?;
                    if patched > U32_MAX_U64 {
                        needs_co64 = true;
                        break;
                    }
                }
                if needs_co64 {
                    is_co64[i] = true;
                    promoted_now = true;
                }
            }

            if promoted_now {
                let extra = (orig_track_offsets.len() as u64)
                    .checked_mul(4)
                    .ok_or_else(|| {
                        (
                            ErrorCode::ErrMediaMp4MoovTooLarge,
                            "moov size overflow during co64 promotion".to_string(),
                        )
                    })?;
                next_moov_len = next_moov_len.checked_add(extra).ok_or_else(|| {
                    (
                        ErrorCode::ErrMediaMp4MoovTooLarge,
                        "moov size overflow during co64 promotion".to_string(),
                    )
                })?;
                if next_moov_len > MAX_MOOV_BYTES {
                    return Err((
                        ErrorCode::ErrMediaMp4MoovTooLarge,
                        format!(
                            "expanded moov size {next_moov_len} exceeds maximum {} bytes",
                            MAX_MOOV_BYTES
                        ),
                    ));
                }
            }
        }

        let delta: i128 = (next_moov_len as i128) - (current_moov_len as i128);
        current_moov_len = next_moov_len;

        if delta == 0 {
            // Apply the final converged shift to every retained track.
            for (i, trak) in moov.trak_boxes.iter_mut().enumerate() {
                let mut patched_offsets = Vec::with_capacity(original_offsets[i].len());
                for &orig_off in &original_offsets[i] {
                    patched_offsets.push(apply_shift(orig_off, shift)?);
                }

                if is_co64[i] {
                    trak.mdia_box.minf_box.stbl_box.stco_or_co64_box =
                        Either::B(Co64Box {
                            chunk_offsets: patched_offsets,
                        });
                } else {
                    let mut u32_offsets = Vec::with_capacity(patched_offsets.len());
                    for off in patched_offsets {
                        let narrowed = u32::try_from(off).map_err(|_| {
                            (
                                ErrorCode::ErrMediaMp4ParseFailed,
                                format!("unexpected offset {off} > u32::MAX in stco track"),
                            )
                        })?;
                        u32_offsets.push(narrowed);
                    }
                    trak.mdia_box.minf_box.stbl_box.stco_or_co64_box =
                        Either::A(StcoBox {
                            chunk_offsets: u32_offsets,
                        });
                }
            }
            converged_iters = iter;
            converged = true;
            break;
        }
    }

    if !converged {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!(
                "fixed-point stco/co64 loop did not converge within {max_iters} iterations"
            ),
        ));
    }

    if current_moov_len > MAX_MOOV_BYTES {
        return Err((
            ErrorCode::ErrMediaMp4MoovTooLarge,
            format!(
                "final moov size {current_moov_len} exceeds maximum {} bytes",
                MAX_MOOV_BYTES
            ),
        ));
    }

    let mut encoded_moov = vec![0u8; current_moov_len as usize];
    let written = moov.encode(&mut encoded_moov).map_err(|e| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("failed to encode patched moov box: {e}"),
        )
    })?;
    drop(moov);

    if written != current_moov_len as usize {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!(
                "patched moov encoded size mismatch: expected {current_moov_len}, got {written}"
            ),
        ));
    }

    let seg0_cap = ftyp_bytes
        .len()
        .checked_add(encoded_moov.len())
        .and_then(|v| v.checked_add(mdat_header.len()))
        .ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "segment0 size overflow".to_string(),
            )
        })?;
    let mut segment0_vec = Vec::with_capacity(seg0_cap);
    segment0_vec.extend_from_slice(&ftyp_bytes);
    segment0_vec.extend_from_slice(&encoded_moov);
    segment0_vec.extend_from_slice(&mdat_header);
    drop(ftyp_bytes);
    drop(encoded_moov);

    let segment0 = Bytes::from(segment0_vec);
    let virtual_len = (segment0.len() as u64)
        .checked_add(mdat_payload_len)
        .ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "virtual_len overflow".to_string(),
            )
        })?;

    Ok((
        VirtualFileLayout {
            mode: MediaMode::VirtualFaststartMp4,
            segment0,
            file,
            segment1_start: inspection.mdat_payload_start,
            segment1_end: inspection.mdat_payload_end,
            virtual_len,
        },
        converged_iters,
    ))
}

fn validate_inspection_bounds(inspection: &MediaInspection) -> Result<(), (ErrorCode, String)> {
    if inspection.moov_len > MAX_MOOV_BYTES {
        return Err((
            ErrorCode::ErrMediaMp4MoovTooLarge,
            format!(
                "moov atom size {} exceeds maximum {} bytes",
                inspection.moov_len, MAX_MOOV_BYTES
            ),
        ));
    }
    if inspection.ftyp_len < 8 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("invalid ftyp length: {}", inspection.ftyp_len),
        ));
    }
    if inspection.ftyp_len > MAX_MOOV_BYTES {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("ftyp length {} exceeds limit", inspection.ftyp_len),
        ));
    }
    let ftyp_end = inspection
        .ftyp_start
        .checked_add(inspection.ftyp_len)
        .ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "ftyp range overflow".to_string(),
            )
        })?;
    if ftyp_end > inspection.file_size {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "ftyp range exceeds file size".to_string(),
        ));
    }

    if inspection.moov_len < 8 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("invalid moov length: {}", inspection.moov_len),
        ));
    }
    let moov_end = inspection
        .moov_start
        .checked_add(inspection.moov_len)
        .ok_or_else(|| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "moov range overflow".to_string(),
            )
        })?;
    if moov_end > inspection.file_size {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            "moov range exceeds file size".to_string(),
        ));
    }

    if inspection.mdat_payload_start > inspection.mdat_payload_end
        || inspection.mdat_payload_end > inspection.file_size
    {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!(
                "invalid mdat payload bounds {}..{} for file_size {}",
                inspection.mdat_payload_start, inspection.mdat_payload_end, inspection.file_size
            ),
        ));
    }

    if inspection.mdat_header_len != MDAT_HEADER_32_LEN as u64
        && inspection.mdat_header_len != MDAT_HEADER_64_LEN as u64
    {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!(
                "unsupported mdat header length: {}",
                inspection.mdat_header_len
            ),
        ));
    }

    Ok(())
}

fn build_mdat_header(
    original_header_len: u64,
    payload_len: u64,
) -> Result<Vec<u8>, (ErrorCode, String)> {
    let use_64bit = original_header_len == MDAT_HEADER_64_LEN as u64
        || payload_len
            .checked_add(MDAT_HEADER_32_LEN as u64)
            .map(|total| total > U32_MAX_U64)
            .unwrap_or(true);

    if use_64bit {
        let total = (MDAT_HEADER_64_LEN as u64)
            .checked_add(payload_len)
            .ok_or_else(|| {
                (
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "64-bit mdat box size overflow".to_string(),
                )
            })?;
        let mut header = Vec::with_capacity(MDAT_HEADER_64_LEN);
        header.extend_from_slice(&1u32.to_be_bytes());
        header.extend_from_slice(b"mdat");
        header.extend_from_slice(&total.to_be_bytes());
        Ok(header)
    } else {
        let total = (MDAT_HEADER_32_LEN as u64)
            .checked_add(payload_len)
            .ok_or_else(|| {
                (
                    ErrorCode::ErrMediaMp4ParseFailed,
                    "32-bit mdat box size overflow".to_string(),
                )
            })?;
        let total_u32 = u32::try_from(total).map_err(|_| {
            (
                ErrorCode::ErrMediaMp4ParseFailed,
                "32-bit mdat box size exceeds u32::MAX".to_string(),
            )
        })?;
        let mut header = Vec::with_capacity(MDAT_HEADER_32_LEN);
        header.extend_from_slice(&total_u32.to_be_bytes());
        header.extend_from_slice(b"mdat");
        Ok(header)
    }
}

fn apply_shift(orig_offset: u64, shift: i128) -> Result<u64, (ErrorCode, String)> {
    let shifted = (orig_offset as i128).checked_add(shift).ok_or_else(|| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("chunk offset overflow applying shift {shift} to {orig_offset}"),
        )
    })?;
    if shifted < 0 {
        return Err((
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("chunk offset underflow applying shift {shift} to {orig_offset}"),
        ));
    }
    u64::try_from(shifted).map_err(|_| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("chunk offset {shifted} exceeds u64::MAX"),
        )
    })
}

fn read_slice_at(
    file: &File,
    offset: u64,
    len: u64,
    label: &str,
) -> Result<Vec<u8>, (ErrorCode, String)> {
    let len_usize = usize::try_from(len).map_err(|_| {
        (
            ErrorCode::ErrMediaMp4ParseFailed,
            format!("{label} box length {len} exceeds addressable memory"),
        )
    })?;
    let mut buf = vec![0u8; len_usize];
    read_exact_at(file, offset, &mut buf)?;
    Ok(buf)
}

fn read_exact_at(
    file: &File,
    mut offset: u64,
    mut buf: &mut [u8],
) -> Result<(), (ErrorCode, String)> {
    while !buf.is_empty() {
        match file.read_at(buf, offset) {
            Ok(0) => {
                return Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    format!("unexpected EOF while reading at offset {offset}"),
                ));
            }
            Ok(n) => {
                offset = offset.checked_add(n as u64).ok_or_else(|| {
                    (
                        ErrorCode::ErrMediaMp4ParseFailed,
                        "file offset overflow".to_string(),
                    )
                })?;
                buf = &mut buf[n..];
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err((
                    ErrorCode::ErrMediaMp4ParseFailed,
                    format!("pread64 failed at offset {offset}: {e}"),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    fn make_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let total = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    fn make_full_box(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
        let mut body = Vec::with_capacity(4 + payload.len());
        body.push(version);
        body.extend_from_slice(&flags.to_be_bytes()[1..4]);
        body.extend_from_slice(payload);
        make_box(fourcc, &body)
    }

    fn make_ftyp() -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(b"isom");
        p.extend_from_slice(&512u32.to_be_bytes());
        p.extend_from_slice(b"isom");
        p.extend_from_slice(b"mp42");
        make_box(b"ftyp", &p)
    }

    fn make_mvhd() -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes()); // creation_time
        p.extend_from_slice(&0u32.to_be_bytes()); // modification_time
        p.extend_from_slice(&1000u32.to_be_bytes()); // timescale
        p.extend_from_slice(&1000u32.to_be_bytes()); // duration
        p.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate
        p.extend_from_slice(&0x0100u16.to_be_bytes()); // volume
        p.extend_from_slice(&[0u8; 10]); // reserved
        // identity matrix
        for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            p.extend_from_slice(&v.to_be_bytes());
        }
        p.extend_from_slice(&[0u8; 24]); // pre_defined
        p.extend_from_slice(&99u32.to_be_bytes()); // next_track_id
        make_full_box(b"mvhd", 0, 0, &p)
    }

    fn make_stco(offsets: &[u32]) -> Vec<u8> {
        let mut p = Vec::with_capacity(4 + offsets.len() * 4);
        p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
        for &o in offsets {
            p.extend_from_slice(&o.to_be_bytes());
        }
        make_full_box(b"stco", 0, 0, &p)
    }

    fn make_co64(offsets: &[u64]) -> Vec<u8> {
        let mut p = Vec::with_capacity(4 + offsets.len() * 8);
        p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
        for &o in offsets {
            p.extend_from_slice(&o.to_be_bytes());
        }
        make_full_box(b"co64", 0, 0, &p)
    }

    fn make_sample_entry(fourcc: &[u8; 4]) -> Vec<u8> {
        match fourcc {
            b"avc1" => {
                let mut p = Vec::with_capacity(96);
                p.extend_from_slice(&[0u8; 6]); // reserved
                p.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
                p.extend_from_slice(&[0u8; 16]); // pre_defined + reserved
                p.extend_from_slice(&1920u16.to_be_bytes()); // width
                p.extend_from_slice(&1080u16.to_be_bytes()); // height
                p.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // horizres
                p.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // vertres
                p.extend_from_slice(&0u32.to_be_bytes()); // reserved
                p.extend_from_slice(&1u16.to_be_bytes()); // frame_count
                p.extend_from_slice(&[0u8; 32]); // compressorname
                p.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
                p.extend_from_slice(&0xFFFFu16.to_be_bytes()); // pre_defined (-1)
                let avcc = make_box(b"avcC", &[1, 66, 0, 31, 0xFF, 0xE0, 0x00]);
                p.extend_from_slice(&avcc);
                make_box(b"avc1", &p)
            }
            b"mp4a" => {
                let mut p = Vec::with_capacity(72);
                p.extend_from_slice(&[0u8; 6]); // reserved
                p.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
                p.extend_from_slice(&[0u8; 8]); // reserved
                p.extend_from_slice(&2u16.to_be_bytes()); // channelcount
                p.extend_from_slice(&16u16.to_be_bytes()); // samplesize
                p.extend_from_slice(&0u16.to_be_bytes()); // pre_defined
                p.extend_from_slice(&0u16.to_be_bytes()); // reserved
                p.extend_from_slice(&(48_000u32 << 16).to_be_bytes()); // samplerate 16.16
                let mut es = Vec::new();
                // ES_Descriptor (tag 0x03, len 25)
                es.extend_from_slice(&[0x03, 25, 0x00, 0x01, 0x00]);
                // DecoderConfigDescriptor (tag 0x04, len 17)
                es.extend_from_slice(&[0x04, 17, 0x40, 0x15, 0x00, 0x00, 0x00]);
                es.extend_from_slice(&128_000u32.to_be_bytes()); // max_bitrate
                es.extend_from_slice(&128_000u32.to_be_bytes()); // avg_bitrate
                // DecoderSpecificInfo (tag 0x05, len 2): AAC-LC 48kHz stereo
                es.extend_from_slice(&[0x05, 2, 0x12, 0x10]);
                // SLConfigDescriptor (tag 0x06, len 1)
                es.extend_from_slice(&[0x06, 1, 0x02]);
                let esds = make_full_box(b"esds", 0, 0, &es);
                p.extend_from_slice(&esds);
                make_box(b"mp4a", &p)
            }
            b"tx3g" => {
                let mut p = Vec::with_capacity(38);
                p.extend_from_slice(&[0u8; 6]); // reserved
                p.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index (NonZeroU16)
                p.extend_from_slice(&0u32.to_be_bytes()); // display_flags
                p.push(0); // horizontal_justification
                p.push(0); // vertical_justification
                p.extend_from_slice(&[0u8; 4]); // background_color_rgba
                p.extend_from_slice(&[0u8; 8]); // default_text_box (BoxRecord)
                p.extend_from_slice(&[0u8; 12]); // default_style (StyleRecord)
                let ftab = make_box(b"ftab", &0u16.to_be_bytes());
                p.extend_from_slice(&ftab);
                make_box(b"tx3g", &p)
            }
            _ => make_box(fourcc, &[0u8; 16]),
        }
    }

    fn make_trak(
        track_id: u32,
        handler: &[u8; 4],
        sample_entry_fourcc: &[u8; 4],
        offset_box: Vec<u8>,
    ) -> Vec<u8> {
        // tkhd v0
        let mut tkhd_p = Vec::new();
        tkhd_p.extend_from_slice(&0u32.to_be_bytes()); // creation
        tkhd_p.extend_from_slice(&0u32.to_be_bytes()); // mod
        tkhd_p.extend_from_slice(&track_id.to_be_bytes());
        tkhd_p.extend_from_slice(&0u32.to_be_bytes()); // reserved
        tkhd_p.extend_from_slice(&1000u32.to_be_bytes()); // duration
        tkhd_p.extend_from_slice(&[0u8; 8]); // reserved
        tkhd_p.extend_from_slice(&0i16.to_be_bytes()); // layer
        tkhd_p.extend_from_slice(&0i16.to_be_bytes()); // alternate_group
        tkhd_p.extend_from_slice(&0x0100u16.to_be_bytes()); // volume
        tkhd_p.extend_from_slice(&0u16.to_be_bytes()); // reserved
        for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
            tkhd_p.extend_from_slice(&v.to_be_bytes());
        }
        tkhd_p.extend_from_slice(&0u32.to_be_bytes()); // width
        tkhd_p.extend_from_slice(&0u32.to_be_bytes()); // height
        let tkhd = make_full_box(b"tkhd", 0, 3, &tkhd_p);

        // mdhd v0
        let mut mdhd_p = Vec::new();
        mdhd_p.extend_from_slice(&0u32.to_be_bytes());
        mdhd_p.extend_from_slice(&0u32.to_be_bytes());
        mdhd_p.extend_from_slice(&1000u32.to_be_bytes());
        mdhd_p.extend_from_slice(&1000u32.to_be_bytes());
        mdhd_p.extend_from_slice(&0x55C4u16.to_be_bytes()); // und
        mdhd_p.extend_from_slice(&0u16.to_be_bytes());
        let mdhd = make_full_box(b"mdhd", 0, 0, &mdhd_p);

        // hdlr
        let mut hdlr_p = Vec::new();
        hdlr_p.extend_from_slice(&0u32.to_be_bytes());
        hdlr_p.extend_from_slice(handler);
        hdlr_p.extend_from_slice(&[0u8; 12]);
        hdlr_p.push(0); // empty name
        let hdlr = make_full_box(b"hdlr", 0, 0, &hdlr_p);

        // dinf/dref/url
        let url = make_full_box(b"url ", 0, 1, &[]);
        let mut dref_p = Vec::new();
        dref_p.extend_from_slice(&1u32.to_be_bytes());
        dref_p.extend_from_slice(&url);
        let dref = make_full_box(b"dref", 0, 0, &dref_p);
        let dinf = make_box(b"dinf", &dref);

        // stsd with one valid sample entry (avc1+avcC, mp4a+esds, or unknown like ac-3/tx3g)
        let entry = make_sample_entry(sample_entry_fourcc);
        let mut stsd_p = Vec::new();
        stsd_p.extend_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&entry);
        let stsd = make_full_box(b"stsd", 0, 0, &stsd_p);

        // stts
        let mut stts_p = Vec::new();
        stts_p.extend_from_slice(&1u32.to_be_bytes());
        stts_p.extend_from_slice(&1u32.to_be_bytes());
        stts_p.extend_from_slice(&1000u32.to_be_bytes());
        let stts = make_full_box(b"stts", 0, 0, &stts_p);

        // stsc
        let mut stsc_p = Vec::new();
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        stsc_p.extend_from_slice(&1u32.to_be_bytes());
        let stsc = make_full_box(b"stsc", 0, 0, &stsc_p);

        // stsz
        let mut stsz_p = Vec::new();
        stsz_p.extend_from_slice(&4u32.to_be_bytes()); // constant sample size
        stsz_p.extend_from_slice(&1u32.to_be_bytes()); // sample count
        let stsz = make_full_box(b"stsz", 0, 0, &stsz_p);

        let mut stbl_p = Vec::new();
        stbl_p.extend_from_slice(&stsd);
        stbl_p.extend_from_slice(&stts);
        stbl_p.extend_from_slice(&stsc);
        stbl_p.extend_from_slice(&stsz);
        stbl_p.extend_from_slice(&offset_box);
        let stbl = make_box(b"stbl", &stbl_p);

        let mut minf_p = Vec::new();
        minf_p.extend_from_slice(&dinf);
        minf_p.extend_from_slice(&stbl);
        let minf = make_box(b"minf", &minf_p);

        let mut mdia_p = Vec::new();
        mdia_p.extend_from_slice(&mdhd);
        mdia_p.extend_from_slice(&hdlr);
        mdia_p.extend_from_slice(&minf);
        let mdia = make_box(b"mdia", &mdia_p);

        let mut trak_p = Vec::new();
        trak_p.extend_from_slice(&tkhd);
        trak_p.extend_from_slice(&mdia);
        make_box(b"trak", &trak_p)
    }

    fn make_moov(traks: Vec<Vec<u8>>, trailing_unknown: Option<Vec<u8>>) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&make_mvhd());
        for t in traks {
            p.extend_from_slice(&t);
        }
        if let Some(u) = trailing_unknown {
            p.extend_from_slice(&u);
        }
        make_box(b"moov", &p)
    }

    fn materialize_virtual_stream(layout: &VirtualFileLayout) -> Vec<u8> {
        let mut out = Vec::with_capacity(layout.virtual_len as usize);
        out.extend_from_slice(&layout.segment0);
        let seg1_len = (layout.segment1_end - layout.segment1_start) as usize;
        if seg1_len > 0 {
            let mut seg1 = vec![0u8; seg1_len];
            read_exact_at(&layout.file, layout.segment1_start, &mut seg1).unwrap();
            out.extend_from_slice(&seg1);
        }
        out
    }

    fn write_temp_file(bytes: &[u8]) -> (NamedTempFile, Arc<File>) {
        let mut tmp = NamedTempFile::new().unwrap();
        tmp.write_all(bytes).unwrap();
        tmp.flush().unwrap();
        let file = Arc::new(tmp.reopen().unwrap());
        (tmp, file)
    }

    fn base_inspection(
        file_size: u64,
        ftyp_start: u64,
        ftyp_len: u64,
        moov_start: u64,
        moov_len: u64,
        mdat_start: u64,
        mdat_header_len: u64,
        mdat_payload_start: u64,
        mdat_payload_end: u64,
        moov_before_mdat: bool,
    ) -> MediaInspection {
        MediaInspection {
            file_size,
            ftyp_start,
            ftyp_len,
            moov_start,
            moov_len,
            mdat_start,
            mdat_header_len,
            mdat_payload_start,
            mdat_payload_end,
            moov_before_mdat,
            force_faststart: false,
            selected_audio_track_id: None,
            drop_track_ids: Vec::new(),
            codec_summary: "h264/aac".to_string(),
            warnings: Vec::new(),
            needs_ac3_check: false,
            needs_eac3_check: false,
            needs_hevc_check: false,
            needs_vp9_check: false,
            pending_probe_reason: None,
            nominal_fps_milli: None,
            is_vfr: false,
            tx3g_tracks: Vec::new(),
        }
    }

    #[test]
    fn direct_mp4_mode_returns_empty_segment0_and_full_file_range() {
        let ftyp = make_ftyp();
        let moov = make_moov(
            vec![make_trak(1, b"vide", b"avc1", make_stco(&[100]))],
            None,
        );
        let payload = b"VIDEO_DATA_1234";
        let mdat = make_box(b"mdat", payload);

        let mut file_bytes = Vec::new();
        file_bytes.extend_from_slice(&ftyp);
        file_bytes.extend_from_slice(&moov);
        file_bytes.extend_from_slice(&mdat);
        let (_tmp, file) = write_temp_file(&file_bytes);

        let insp = base_inspection(
            file_bytes.len() as u64,
            0,
            ftyp.len() as u64,
            ftyp.len() as u64,
            moov.len() as u64,
            (ftyp.len() + moov.len()) as u64,
            8,
            (ftyp.len() + moov.len() + 8) as u64,
            file_bytes.len() as u64,
            true,
        );

        let layout = build_layout(file, &insp).unwrap();
        assert_eq!(layout.mode, MediaMode::DirectMp4);
        assert!(layout.segment0.is_empty());
        assert_eq!(layout.segment1_start, 0);
        assert_eq!(layout.segment1_end, file_bytes.len() as u64);
        assert_eq!(layout.virtual_len, file_bytes.len() as u64);
    }

    #[test]
    fn virtual_faststart_moov_after_mdat_has_no_moov_leak_and_omits_top_level_free() {
        let ftyp = make_ftyp();
        let free_top = make_box(b"free", b"TOP_FREE_SKIP_ME");
        let payload = b"PAY0PAY1PAY2PAY3";
        let mdat = make_box(b"mdat", payload);
        let mdat_payload_start = (ftyp.len() + free_top.len() + 8) as u64;
        let mdat_payload_end = mdat_payload_start + payload.len() as u64;

        let sentinel = b"MOOV_SENTINEL_DO_NOT_LEAK";
        let moov = make_moov(
            vec![make_trak(
                1,
                b"vide",
                b"avc1",
                make_stco(&[mdat_payload_start as u32, (mdat_payload_start + 8) as u32]),
            )],
            None,
        );

        let mut file_bytes = Vec::new();
        file_bytes.extend_from_slice(&ftyp);
        file_bytes.extend_from_slice(&free_top);
        file_bytes.extend_from_slice(&mdat);
        let moov_start = file_bytes.len() as u64;
        file_bytes.extend_from_slice(&moov);
        file_bytes.extend_from_slice(sentinel);

        let (_tmp, file) = write_temp_file(&file_bytes);

        let insp = base_inspection(
            file_bytes.len() as u64,
            0,
            ftyp.len() as u64,
            moov_start,
            moov.len() as u64,
            (ftyp.len() + free_top.len()) as u64,
            8,
            mdat_payload_start,
            mdat_payload_end,
            false,
        );

        let layout = build_layout(file, &insp).unwrap();
        assert_eq!(layout.mode, MediaMode::VirtualFaststartMp4);
        assert_eq!(layout.segment1_start, mdat_payload_start);
        assert_eq!(layout.segment1_end, mdat_payload_end);

        let virtual_stream = materialize_virtual_stream(&layout);
        assert_eq!(virtual_stream.len() as u64, layout.virtual_len);
        assert!(!virtual_stream
            .windows(sentinel.len())
            .any(|w| w == sentinel));
        assert!(!virtual_stream
            .windows(b"TOP_FREE_SKIP_ME".len())
            .any(|w| w == b"TOP_FREE_SKIP_ME"));

        // Verify Segment 0 ends with an exact 8-byte `mdat` header.
        let seg0 = &layout.segment0;
        let mdat_hdr = &seg0[seg0.len() - 8..];
        assert_eq!(&mdat_hdr[4..8], b"mdat");
        assert_eq!(
            u32::from_be_bytes(mdat_hdr[0..4].try_into().unwrap()),
            (8 + payload.len()) as u32
        );

        // Verify patched `stco` offsets resolve to exact payload bytes.
        let (decoded_moov, _) = MoovBox::decode(&seg0[ftyp.len()..seg0.len() - 8]).unwrap();
        match &decoded_moov.trak_boxes[0]
            .mdia_box
            .minf_box
            .stbl_box
            .stco_or_co64_box
        {
            Either::A(stco) => {
                assert_eq!(stco.chunk_offsets.len(), 2);
                let o0 = stco.chunk_offsets[0] as usize;
                let o1 = stco.chunk_offsets[1] as usize;
                assert_eq!(&virtual_stream[o0..o0 + 4], b"PAY0");
                assert_eq!(&virtual_stream[o1..o1 + 4], b"PAY2");
            }
            Either::B(_) => panic!("expected stco for small file"),
        }
    }

    #[test]
    fn virtual_faststart_multitrack_cascade_promotes_stco_to_co64_over_u32_max() {
        let ftyp = make_ftyp();
        let payload = b"ABCDEFGHIJKLMNOP";
        let mdat = make_box(b"mdat", payload);
        let mdat_payload_start = (ftyp.len() + 8) as u64;
        let mdat_payload_end = mdat_payload_start + payload.len() as u64;

        // With `offset_bias` set so that after the initial `shift` (which equals
        // `moov.len()`), track 1 immediately crosses `u32::MAX` while track 2 is
        // just under `u32::MAX` until track 1's `stco` -> `co64` expansion (+24 bytes)
        // pushes track 2 across `u32::MAX`, and track 3 (non-AV metadata) stays `stco`
        // or promotes cleanly while having its offsets updated on the final shift.
        let t1_offsets = vec![u32::MAX - 10; 6]; // +24 bytes when promoted
        let t2_offsets = vec![u32::MAX - 30; 6]; // crosses u32::MAX after t1 promotes
        let t3_offsets = vec![u32::MAX - 100; 2]; // non-AV retained track

        let moov = make_moov(
            vec![
                make_trak(1, b"vide", b"avc1", make_stco(&t1_offsets)),
                make_trak(2, b"soun", b"mp4a", make_stco(&t2_offsets)),
                make_trak(3, b"meta", b"tx3g", make_stco(&t3_offsets)),
            ],
            None,
        );

        let mut file_bytes = Vec::new();
        file_bytes.extend_from_slice(&ftyp);
        file_bytes.extend_from_slice(&mdat);
        let moov_start = file_bytes.len() as u64;
        file_bytes.extend_from_slice(&moov);
        let (_tmp, file) = write_temp_file(&file_bytes);

        let insp = base_inspection(
            file_bytes.len() as u64,
            0,
            ftyp.len() as u64,
            moov_start,
            moov.len() as u64,
            ftyp.len() as u64,
            8,
            mdat_payload_start,
            mdat_payload_end,
            false,
        );

        // First shift before promotion = (ftyp + moov + 8) - (ftyp + 8) = moov.len().
        // Subtracting moov.len() - 16 makes initial shift = +16:
        //   t1: u32::MAX - 10 + 16 = u32::MAX + 6  (promotes in iter 1, +24 bytes)
        //   t2: u32::MAX - 30 + 16 = u32::MAX - 14 (still stco in iter 1)
        // Iter 2 shift = +40:
        //   t2: u32::MAX - 30 + 40 = u32::MAX + 10 (promotes in iter 2, +24 bytes)
        // Iter 3 shift = +64:
        //   t3: u32::MAX - 100 + 64 = u32::MAX - 36 (delta == 0, converges in 3 <= T+1=4!)
        // Wait: to keep offset_bias non-negative we place offsets near u32::MAX by
        // keeping moov_len subtracted via track offsets directly:
        let bias = 16u64;
        let moov_len_est = moov.len() as u32;
        let t1_adj: Vec<u32> = vec![u32::MAX - moov_len_est - 10; 6];
        let t2_adj: Vec<u32> = vec![u32::MAX - moov_len_est - 30; 6];
        let t3_adj: Vec<u32> = vec![u32::MAX - moov_len_est - 100; 2];

        let moov2 = make_moov(
            vec![
                make_trak(1, b"vide", b"avc1", make_stco(&t1_adj)),
                make_trak(2, b"soun", b"mp4a", make_stco(&t2_adj)),
                make_trak(3, b"meta", b"tx3g", make_stco(&t3_adj)),
            ],
            None,
        );
        assert_eq!(moov2.len(), moov.len());

        let mut file_bytes2 = Vec::new();
        file_bytes2.extend_from_slice(&ftyp);
        file_bytes2.extend_from_slice(&mdat);
        let moov_start2 = file_bytes2.len() as u64;
        file_bytes2.extend_from_slice(&moov2);
        let (_tmp2, file2) = write_temp_file(&file_bytes2);
        drop(file);
        drop(insp);

        let insp2 = base_inspection(
            file_bytes2.len() as u64,
            0,
            ftyp.len() as u64,
            moov_start2,
            moov2.len() as u64,
            ftyp.len() as u64,
            8,
            mdat_payload_start,
            mdat_payload_end,
            false,
        );

        let (layout, iters) = build_virtual_layout_internal(file2, &insp2, bias).unwrap();
        assert_eq!(layout.mode, MediaMode::VirtualFaststartMp4);
        assert_eq!(iters, 3);
        assert!(iters <= 3 + 1);

        let seg0 = &layout.segment0;
        let final_moov_bytes = &seg0[ftyp.len()..seg0.len() - 8];
        let final_moov_len = final_moov_bytes.len() as u64;
        assert_eq!(final_moov_len, moov2.len() as u64 + 24 + 24);

        let final_shift = final_moov_len + bias;
        let (decoded, _) = MoovBox::decode(final_moov_bytes).unwrap();
        assert_eq!(decoded.trak_boxes.len(), 3);

        // Track 1 promoted to co64
        match &decoded.trak_boxes[0]
            .mdia_box
            .minf_box
            .stbl_box
            .stco_or_co64_box
        {
            Either::B(co64) => {
                assert_eq!(co64.chunk_offsets[0], t1_adj[0] as u64 + final_shift);
                assert!(co64.chunk_offsets[0] > u32::MAX as u64);
            }
            Either::A(_) => panic!("track 1 must be promoted to co64"),
        }
        // Track 2 cascaded and promoted to co64
        match &decoded.trak_boxes[1]
            .mdia_box
            .minf_box
            .stbl_box
            .stco_or_co64_box
        {
            Either::B(co64) => {
                assert_eq!(co64.chunk_offsets[0], t2_adj[0] as u64 + final_shift);
                assert!(co64.chunk_offsets[0] > u32::MAX as u64);
            }
            Either::A(_) => panic!("track 2 must be promoted to co64"),
        }
        // Track 3 (non-AV) stayed stco with exact final shift
        match &decoded.trak_boxes[2]
            .mdia_box
            .minf_box
            .stbl_box
            .stco_or_co64_box
        {
            Either::A(stco) => {
                assert_eq!(
                    stco.chunk_offsets[0] as u64,
                    t3_adj[0] as u64 + final_shift
                );
            }
            Either::B(_) => panic!("track 3 should remain stco"),
        }
    }

    #[test]
    fn virtual_faststart_64bit_mdat_header_is_exact_16_bytes() {
        let ftyp = make_ftyp();
        let payload = b"LARGESIZE_MDAT_DATA";
        let total_mdat = (16 + payload.len()) as u64;
        let mut mdat = Vec::with_capacity(total_mdat as usize);
        mdat.extend_from_slice(&1u32.to_be_bytes());
        mdat.extend_from_slice(b"mdat");
        mdat.extend_from_slice(&total_mdat.to_be_bytes());
        mdat.extend_from_slice(payload);

        let mdat_payload_start = (ftyp.len() + 16) as u64;
        let mdat_payload_end = mdat_payload_start + payload.len() as u64;

        let moov = make_moov(
            vec![make_trak(
                1,
                b"vide",
                b"avc1",
                make_co64(&[mdat_payload_start]),
            )],
            None,
        );

        let mut file_bytes = Vec::new();
        file_bytes.extend_from_slice(&ftyp);
        file_bytes.extend_from_slice(&mdat);
        let moov_start = file_bytes.len() as u64;
        file_bytes.extend_from_slice(&moov);
        let (_tmp, file) = write_temp_file(&file_bytes);

        let insp = base_inspection(
            file_bytes.len() as u64,
            0,
            ftyp.len() as u64,
            moov_start,
            moov.len() as u64,
            ftyp.len() as u64,
            16,
            mdat_payload_start,
            mdat_payload_end,
            false,
        );

        let layout = build_layout(file, &insp).unwrap();
        assert_eq!(layout.mode, MediaMode::VirtualFaststartMp4);
        let seg0 = &layout.segment0;
        let hdr = &seg0[seg0.len() - 16..];
        assert_eq!(u32::from_be_bytes(hdr[0..4].try_into().unwrap()), 1);
        assert_eq!(&hdr[4..8], b"mdat");
        assert_eq!(
            u64::from_be_bytes(hdr[8..16].try_into().unwrap()),
            total_mdat
        );

        let vs = materialize_virtual_stream(&layout);
        let (decoded, _) = MoovBox::decode(&seg0[ftyp.len()..seg0.len() - 16]).unwrap();
        match &decoded.trak_boxes[0]
            .mdia_box
            .minf_box
            .stbl_box
            .stco_or_co64_box
        {
            Either::B(co64) => {
                let off = co64.chunk_offsets[0] as usize;
                assert_eq!(&vs[off..off + payload.len()], payload);
            }
            Either::A(_) => panic!("existing co64 must never be demoted to stco"),
        }
    }

    #[test]
    fn virtual_faststart_drops_incompatible_ac3_and_keeps_aac_track() {
        let ftyp = make_ftyp();
        let payload = b"VID0AAC1";
        let mdat = make_box(b"mdat", payload);

        let moov = make_moov(
            vec![
                make_trak(1, b"vide", b"avc1", make_stco(&[0])), // placeholder patched below
                make_trak(2, b"soun", b"ac-3", make_stco(&[0])),
                make_trak(3, b"soun", b"mp4a", make_stco(&[0])),
            ],
            None,
        );
        let mdat_payload_start = (ftyp.len() + moov.len() + 8) as u64;
        let mdat_payload_end = mdat_payload_start + payload.len() as u64;
        let moov = make_moov(
            vec![
                make_trak(
                    1,
                    b"vide",
                    b"avc1",
                    make_stco(&[mdat_payload_start as u32]),
                ),
                make_trak(
                    2,
                    b"soun",
                    b"ac-3",
                    make_stco(&[mdat_payload_start as u32]),
                ),
                make_trak(
                    3,
                    b"soun",
                    b"mp4a",
                    make_stco(&[(mdat_payload_start + 4) as u32]),
                ),
            ],
            None,
        );

        let mut file_bytes = Vec::new();
        file_bytes.extend_from_slice(&ftyp);
        file_bytes.extend_from_slice(&moov);
        file_bytes.extend_from_slice(&mdat);
        let (_tmp, file) = write_temp_file(&file_bytes);

        let mut insp = base_inspection(
            file_bytes.len() as u64,
            0,
            ftyp.len() as u64,
            ftyp.len() as u64,
            moov.len() as u64,
            (ftyp.len() + moov.len()) as u64,
            8,
            mdat_payload_start,
            mdat_payload_end,
            true,
        );
        insp.force_faststart = true;
        insp.selected_audio_track_id = Some(3);
        insp.drop_track_ids = vec![2];

        let layout = build_layout(file, &insp).unwrap();
        assert_eq!(layout.mode, MediaMode::VirtualFaststartMp4);

        let vs = materialize_virtual_stream(&layout);
        let seg0 = &layout.segment0;
        let (decoded, _) = MoovBox::decode(&seg0[ftyp.len()..seg0.len() - 8]).unwrap();
        assert_eq!(decoded.trak_boxes.len(), 2);
        assert_eq!(decoded.trak_boxes[0].tkhd_box.track_id, 1);
        assert_eq!(decoded.trak_boxes[1].tkhd_box.track_id, 3);

        // Verify audio offset shifts negatively cleanly (moov shrank when ac-3 was dropped).
        match &decoded.trak_boxes[1]
            .mdia_box
            .minf_box
            .stbl_box
            .stco_or_co64_box
        {
            Either::A(stco) => {
                let off = stco.chunk_offsets[0] as usize;
                assert_eq!(&vs[off..off + 4], b"AAC1");
            }
            Either::B(_) => panic!("expected stco"),
        }
    }

    #[test]
    fn rejects_moov_larger_than_32mb() {
        let (_tmp, file) = write_temp_file(b"ftyp....");
        let mut insp = base_inspection(8, 0, 8, 8, MAX_MOOV_BYTES + 1, 8, 8, 8, 8, false);
        let err = build_layout(file.clone(), &insp).unwrap_err();
        assert_eq!(err.0, ErrorCode::ErrMediaMp4MoovTooLarge);

        insp.moov_before_mdat = true;
        let err2 = build_layout(file, &insp).unwrap_err();
        assert_eq!(err2.0, ErrorCode::ErrMediaMp4MoovTooLarge);
    }
}

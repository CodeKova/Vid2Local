use std::io::Read;

use chardetng::EncodingDetector;
use encoding_rs::{UTF_16BE, UTF_16LE};

use crate::types::{
    ErrorCode, ErrorDto, SubtitleCue, SubtitleDocument, WarnCode, WarningDto, MAX_SUBTITLE_BYTES,
};

const MICRODVD_FALLBACK_FPS: f64 = 23.976;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleNormalizeResult {
    pub document: SubtitleDocument,
    pub warnings: Vec<WarningDto>,
}

/// Reads subtitle bytes with an explicit upper bound (`MAX_SUBTITLE_BYTES + 1`)
/// before accepting the payload, returning `ERR_SUB_TOO_LARGE` when exceeded.
pub fn read_bounded_subtitle(reader: impl Read) -> Result<Vec<u8>, ErrorDto> {
    let limit = (MAX_SUBTITLE_BYTES as u64).saturating_add(1);
    let mut buf = Vec::new();
    reader
        .take(limit)
        .read_to_end(&mut buf)
        .map_err(|err| ErrorDto::new(ErrorCode::ErrInternal, format!("subtitle read failed: {err}")))?;
    if buf.len() > MAX_SUBTITLE_BYTES {
        return Err(ErrorDto::new(
            ErrorCode::ErrSubTooLarge,
            format!("subtitle exceeds maximum allowed size of {MAX_SUBTITLE_BYTES} bytes"),
        ));
    }
    Ok(buf)
}

/// Detects format by magic bytes/content, normalizes encoding to UTF-8 without BOM,
/// parses cues into a sorted `SubtitleDocument` with pre-cached JSON bytes, and returns
/// non-fatal diagnostics as warnings.
pub fn normalize_subtitle_bytes(
    raw: &[u8],
    _file_name: Option<&str>,
    nominal_fps_milli: Option<u32>,
    is_vfr: bool,
) -> Result<SubtitleNormalizeResult, ErrorDto> {
    if raw.len() > MAX_SUBTITLE_BYTES {
        return Err(ErrorDto::new(
            ErrorCode::ErrSubTooLarge,
            format!("subtitle exceeds maximum allowed size of {MAX_SUBTITLE_BYTES} bytes"),
        ));
    }

    if is_image_subtitle_magic(raw) {
        return Err(ErrorDto::new(
            ErrorCode::ErrSubImageFormatUnsupported,
            "bitmap subtitle format (VobSub/PGS) is not supported",
        ));
    }

    let (decoded, mut warnings) = decode_to_utf8_without_bom(raw);
    let normalized = normalize_line_endings(decoded.strip_prefix('\u{FEFF}').unwrap_or(&decoded));

    let mut cues = if is_webvtt(&normalized) {
        parse_webvtt(&normalized)
    } else if is_ass_or_ssa(&normalized) {
        parse_ass(&normalized)
    } else if is_microdvd(&normalized) {
        parse_microdvd(&normalized, nominal_fps_milli, is_vfr, &mut warnings)
    } else {
        parse_srt(&normalized)
    };

    cues.sort_by_key(|cue| (cue.start_ms, cue.end_ms));

    if cues.is_empty() {
        return Err(ErrorDto::new(
            ErrorCode::ErrSubParseEmpty,
            "subtitle produced zero valid cues",
        ));
    }

    Ok(SubtitleNormalizeResult {
        document: SubtitleDocument::new(cues),
        warnings,
    })
}

/// Extracts text payload from an MP4 `tx3g` sample (2-byte BE length prefix + UTF-8/UTF-16).
/// Any trailing style boxes after `2 + text_len` are ignored.
pub fn parse_tx3g_sample_text(sample: &[u8]) -> Option<String> {
    if sample.len() < 2 {
        return None;
    }
    let text_len = u16::from_be_bytes([sample[0], sample[1]]) as usize;
    if text_len == 0 {
        return None;
    }
    let end = 2usize.checked_add(text_len)?;
    if end > sample.len() {
        return None;
    }
    let payload = &sample[2..end];
    let text = if payload.starts_with(&[0xFE, 0xFF]) {
        let (decoded, _) = UTF_16BE.decode_without_bom_handling(&payload[2..]);
        decoded.into_owned()
    } else if payload.starts_with(&[0xFF, 0xFE]) {
        let (decoded, _) = UTF_16LE.decode_without_bom_handling(&payload[2..]);
        decoded.into_owned()
    } else if payload.starts_with(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(&payload[3..]).into_owned()
    } else {
        String::from_utf8_lossy(payload).into_owned()
    };
    let cleaned = normalize_line_endings(text.strip_prefix('\u{FEFF}').unwrap_or(&text));
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn is_image_subtitle_magic(raw: &[u8]) -> bool {
    // VobSub MPEG-PS pack header (00 00 01 BA) or private stream 1 (00 00 01 BD)
    if raw.len() >= 4 && raw[0] == 0x00 && raw[1] == 0x00 && raw[2] == 0x01 {
        if raw[3] == 0xBA || raw[3] == 0xBD {
            return true;
        }
    }

    // VobSub index header
    let trimmed_head = raw
        .iter()
        .take(64)
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .collect::<Vec<u8>>();
    if trimmed_head.len() >= 19
        && trimmed_head[..19].eq_ignore_ascii_case(b"# VobSub index file")
    {
        return true;
    }

    // PGS (Presentation Graphic Stream) starts with "PG" (0x50 0x47)
    if raw.len() >= 2 && raw[0] == 0x50 && raw[1] == 0x47 {
        // Standard PGS segment header: "PG" + PTS(4) + DTS(4) + seg_type(1) + seg_size(2)
        if raw.len() >= 13 && matches!(raw[10], 0x14 | 0x15 | 0x16 | 0x17 | 0x80) {
            return true;
        }
        // Synthetic or truncated binary PGS payload containing control bytes near header
        if raw.len() >= 4
            && raw[2..raw.len().min(16)]
                .iter()
                .any(|&b| b < 0x09 || (b > 0x0D && b < 0x20))
        {
            return true;
        }
    }

    false
}

fn decode_to_utf8_without_bom(raw: &[u8]) -> (String, Vec<WarningDto>) {
    let mut warnings = Vec::new();

    // 1. UTF-8 BOM
    if let Some(rest) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return match std::str::from_utf8(rest) {
            Ok(s) => (s.to_owned(), warnings),
            Err(_) => {
                warnings.push(encoding_fallback_warning(
                    "invalid UTF-8 sequence after BOM replaced with U+FFFD",
                ));
                (String::from_utf8_lossy(rest).into_owned(), warnings)
            }
        };
    }

    // 2. UTF-32 LE BOM (MUST precede UTF-16 LE BOM check)
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE, 0x00, 0x00]) {
        let (decoded, had_errors) = decode_utf32_manual(rest, true);
        if had_errors {
            warnings.push(encoding_fallback_warning(
                "invalid UTF-32LE code unit replaced with U+FFFD",
            ));
        }
        return (decoded, warnings);
    }

    // 3. UTF-32 BE BOM
    if let Some(rest) = raw.strip_prefix(&[0x00, 0x00, 0xFE, 0xFF]) {
        let (decoded, had_errors) = decode_utf32_manual(rest, false);
        if had_errors {
            warnings.push(encoding_fallback_warning(
                "invalid UTF-32BE code unit replaced with U+FFFD",
            ));
        }
        return (decoded, warnings);
    }

    // 4. UTF-16 LE BOM
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE]) {
        let (decoded, had_errors) = UTF_16LE.decode_without_bom_handling(rest);
        if had_errors {
            warnings.push(encoding_fallback_warning(
                "invalid UTF-16LE sequence replaced with U+FFFD",
            ));
        }
        return (decoded.into_owned(), warnings);
    }

    // 5. UTF-16 BE BOM
    if let Some(rest) = raw.strip_prefix(&[0xFE, 0xFF]) {
        let (decoded, had_errors) = UTF_16BE.decode_without_bom_handling(rest);
        if had_errors {
            warnings.push(encoding_fallback_warning(
                "invalid UTF-16BE sequence replaced with U+FFFD",
            ));
        }
        return (decoded.into_owned(), warnings);
    }

    // 6. No BOM: strict UTF-8 first
    if let Ok(s) = std::str::from_utf8(raw) {
        return (s.to_owned(), warnings);
    }

    // 7. Fallback via chardetng + encoding_rs
    let mut detector = EncodingDetector::new();
    detector.feed(raw, true);
    let encoding = detector.guess(None, true);
    let (decoded, _) = encoding.decode_without_bom_handling(raw);
    warnings.push(encoding_fallback_warning(&format!(
        "decoded non-UTF-8 subtitle using fallback encoding {}",
        encoding.name()
    )));
    (decoded.into_owned(), warnings)
}

fn decode_utf32_manual(bytes: &[u8], little_endian: bool) -> (String, bool) {
    let mut out = String::with_capacity(bytes.len() / 4);
    let mut had_errors = false;
    let mut chunks = bytes.chunks_exact(4);
    for chunk in &mut chunks {
        let raw_cp = if little_endian {
            u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        } else {
            u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])
        };
        match char::from_u32(raw_cp) {
            Some(ch) => out.push(ch),
            None => {
                out.push('\u{FFFD}');
                had_errors = true;
            }
        }
    }
    if !chunks.remainder().is_empty() {
        out.push('\u{FFFD}');
        had_errors = true;
    }
    (out, had_errors)
}

fn encoding_fallback_warning(detail: &str) -> WarningDto {
    WarningDto {
        code: ErrorCode::ErrSubEncodingFallback.as_str().to_string(),
        detail: detail.to_string(),
    }
}

fn normalize_line_endings(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if matches!(chars.peek(), Some('\n')) {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

fn first_non_empty_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

fn is_webvtt(text: &str) -> bool {
    let Some(first) = first_non_empty_line(text) else {
        return false;
    };
    if let Some(rest) = first.strip_prefix("WEBVTT") {
        rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')
    } else {
        false
    }
}

fn is_ass_or_ssa(text: &str) -> bool {
    for line in text.lines().take(64) {
        let t = line.trim();
        if t.eq_ignore_ascii_case("[Script Info]")
            || t.eq_ignore_ascii_case("[Events]")
            || t.eq_ignore_ascii_case("[V4+ Styles]")
            || t.eq_ignore_ascii_case("[V4 Styles]")
            || (t.len() >= 9 && t[..9].eq_ignore_ascii_case("Dialogue:"))
        {
            return true;
        }
    }
    false
}

fn is_microdvd(text: &str) -> bool {
    first_non_empty_line(text)
        .and_then(parse_microdvd_line_raw)
        .is_some()
}

fn parse_webvtt(text: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut header_seen = false;

    for block in text.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(|l| l.trim_end_matches(&[' ', '\t'][..]))
            .filter(|l| !l.trim().is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let first = lines[0].trim();
        if !header_seen {
            if let Some(rest) = first.strip_prefix("WEBVTT") {
                if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
                    header_seen = true;
                    // In case a malformed block has cue lines directly without blank line
                    if let Some((start_ms, end_ms, text_idx)) = find_timing_line(&lines[1..]) {
                        let cue_text = lines[1 + text_idx..].join("\n");
                        if !cue_text.trim().is_empty() {
                            cues.push(SubtitleCue {
                                start_ms,
                                end_ms: end_ms.max(start_ms),
                                text: cue_text,
                            });
                        }
                    }
                    continue;
                }
            }
            header_seen = true;
        }
        if first.starts_with("NOTE")
            || first.eq_ignore_ascii_case("STYLE")
            || first.eq_ignore_ascii_case("REGION")
        {
            continue;
        }

        if let Some((start_ms, end_ms, text_idx)) = find_timing_line(&lines) {
            let cue_text = lines[text_idx..].join("\n");
            if !cue_text.trim().is_empty() {
                cues.push(SubtitleCue {
                    start_ms,
                    end_ms: end_ms.max(start_ms),
                    text: cue_text,
                });
            }
        }
    }

    cues
}

fn parse_srt(text: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    for block in text.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .filter(|l| !l.trim().is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        if let Some((start_ms, end_ms, text_idx)) = find_timing_line(&lines) {
            let cue_text = lines[text_idx..].join("\n");
            if !cue_text.trim().is_empty() {
                cues.push(SubtitleCue {
                    start_ms,
                    end_ms: end_ms.max(start_ms),
                    text: cue_text,
                });
            }
        }
    }
    cues
}

fn find_timing_line(lines: &[&str]) -> Option<(u64, u64, usize)> {
    for (idx, line) in lines.iter().enumerate() {
        if let Some((start_ms, end_ms)) = parse_arrow_timing_line(line) {
            return Some((start_ms, end_ms, idx + 1));
        }
    }
    None
}

fn parse_arrow_timing_line(line: &str) -> Option<(u64, u64)> {
    let (left, right) = line.split_once("-->")?;
    let start_tok = left.trim().split_whitespace().next()?;
    let end_tok = right.trim().split_whitespace().next()?;
    let start_ms = parse_srt_or_vtt_timestamp(start_tok)?;
    let end_ms = parse_srt_or_vtt_timestamp(end_tok)?;
    Some((start_ms, end_ms))
}

fn parse_srt_or_vtt_timestamp(tok: &str) -> Option<u64> {
    let (hms, frac) = if let Some(pair) = tok.split_once(',') {
        pair
    } else if let Some(pair) = tok.split_once('.') {
        pair
    } else {
        (tok, "0")
    };

    let parts: Vec<&str> = hms.split(':').collect();
    let (hours, mins, secs) = match parts.len() {
        3 => (
            parts[0].parse::<u64>().ok()?,
            parts[1].parse::<u64>().ok()?,
            parts[2].parse::<u64>().ok()?,
        ),
        2 => (
            0u64,
            parts[0].parse::<u64>().ok()?,
            parts[1].parse::<u64>().ok()?,
        ),
        _ => return None,
    };

    if mins >= 60 || secs >= 60 {
        return None;
    }

    let ms: u64 = match frac.len() {
        0 => 0,
        1 => frac.parse::<u64>().ok()? * 100,
        2 => frac.parse::<u64>().ok()? * 10,
        3 => frac.parse::<u64>().ok()?,
        _ => frac[..3].parse::<u64>().ok()?,
    };

    Some(hours * 3_600_000 + mins * 60_000 + secs * 1_000 + ms)
}

fn parse_ass(text: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut in_events = false;
    let mut saw_events_section = false;
    let mut start_idx = 1usize;
    let mut end_idx = 2usize;
    let mut text_idx = 9usize;
    let mut field_count = 10usize;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_events = trimmed.eq_ignore_ascii_case("[Events]");
            if in_events {
                saw_events_section = true;
            }
            continue;
        }

        if in_events {
            if let Some(rest) = strip_prefix_ascii_case(trimmed, "Format:") {
                let cols: Vec<&str> = rest.split(',').map(str::trim).collect();
                if cols.len() >= 3 {
                    field_count = cols.len();
                    for (idx, col) in cols.iter().enumerate() {
                        if col.eq_ignore_ascii_case("Start") {
                            start_idx = idx;
                        } else if col.eq_ignore_ascii_case("End") {
                            end_idx = idx;
                        } else if col.eq_ignore_ascii_case("Text") {
                            text_idx = idx;
                        }
                    }
                }
                continue;
            }
        }

        if in_events || !saw_events_section {
            if let Some(rest) = strip_prefix_ascii_case(trimmed, "Dialogue:") {
                let fields: Vec<&str> = rest.trim_start().splitn(field_count, ',').collect();
                if fields.len() <= start_idx || fields.len() <= end_idx || fields.len() <= text_idx {
                    continue;
                }
                let Some(start_ms) = parse_ass_timestamp(fields[start_idx].trim()) else {
                    continue;
                };
                let Some(end_ms) = parse_ass_timestamp(fields[end_idx].trim()) else {
                    continue;
                };
                let cleaned = clean_ass_text(fields[text_idx]);
                if !cleaned.trim().is_empty() {
                    cues.push(SubtitleCue {
                        start_ms,
                        end_ms: end_ms.max(start_ms),
                        text: cleaned,
                    });
                }
            }
        }
    }

    cues
}

fn strip_prefix_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn parse_ass_timestamp(tok: &str) -> Option<u64> {
    let (hms, frac) = tok.split_once('.')?;
    let mut parts = hms.split(':');
    let hours = parts.next()?.parse::<u64>().ok()?;
    let mins = parts.next()?.parse::<u64>().ok()?;
    let secs = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() || mins >= 60 || secs >= 60 {
        return None;
    }
    let ms = match frac.len() {
        1 => frac.parse::<u64>().ok()? * 100,
        2 => frac.parse::<u64>().ok()? * 10,
        3 => frac.parse::<u64>().ok()?,
        _ if frac.len() > 3 => frac[..3].parse::<u64>().ok()?,
        _ => 0,
    };
    Some(hours * 3_600_000 + mins * 60_000 + secs * 1_000 + ms)
}

fn clean_ass_text(input: &str) -> String {
    let mut no_tags = String::with_capacity(input.len());
    let mut brace_depth = 0usize;
    for ch in input.chars() {
        match ch {
            '{' => brace_depth += 1,
            '}' => {
                brace_depth = brace_depth.saturating_sub(1);
            }
            _ if brace_depth == 0 => no_tags.push(ch),
            _ => {}
        }
    }

    let mut out = String::with_capacity(no_tags.len());
    let mut chars = no_tags.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('N') | Some('n') => {
                    chars.next();
                    out.push('\n');
                }
                Some('h') => {
                    chars.next();
                    out.push(' ');
                }
                _ => out.push(ch),
            }
        } else {
            out.push(ch);
        }
    }
    out.trim().to_string()
}

fn parse_microdvd(
    text: &str,
    nominal_fps_milli: Option<u32>,
    is_vfr: bool,
    warnings: &mut Vec<WarningDto>,
) -> Vec<SubtitleCue> {
    let mut raw_entries: Vec<(u64, u64, &str)> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(entry) = parse_microdvd_line_raw(trimmed) {
            raw_entries.push(entry);
        }
    }
    if raw_entries.is_empty() {
        return Vec::new();
    }

    // Precedence: header {1}{1}<fps> > CBR nominal_fps_milli > fallback 23.976 + warning
    let mut start_slice = 0usize;
    let fps = if let Some((1, 1, body)) = raw_entries.first().copied() {
        if let Ok(header_fps) = body.trim().replace(',', ".").parse::<f64>() {
            if header_fps.is_finite() && header_fps > 0.0 {
                start_slice = 1;
                header_fps
            } else {
                resolve_microdvd_video_fps(nominal_fps_milli, is_vfr, warnings)
            }
        } else {
            resolve_microdvd_video_fps(nominal_fps_milli, is_vfr, warnings)
        }
    } else {
        resolve_microdvd_video_fps(nominal_fps_milli, is_vfr, warnings)
    };

    let mut cues = Vec::new();
    for (start_frame, end_frame, body) in &raw_entries[start_slice..] {
        let start_ms = frame_to_ms(*start_frame, fps);
        let end_ms = frame_to_ms(*end_frame, fps).max(start_ms);
        let cleaned = clean_microdvd_text(body);
        if !cleaned.trim().is_empty() {
            cues.push(SubtitleCue {
                start_ms,
                end_ms,
                text: cleaned,
            });
        }
    }
    cues
}

fn resolve_microdvd_video_fps(
    nominal_fps_milli: Option<u32>,
    is_vfr: bool,
    warnings: &mut Vec<WarningDto>,
) -> f64 {
    if !is_vfr {
        if let Some(milli) = nominal_fps_milli {
            if milli > 0 {
                return (milli as f64) / 1000.0;
            }
        }
    }
    warnings.push(WarningDto::new(
        WarnCode::WarnSubMicrodvdFpsFallback,
        "MicroDVD FPS missing or video is VFR; falling back to 23.976 fps",
    ));
    MICRODVD_FALLBACK_FPS
}

fn parse_microdvd_line_raw(line: &str) -> Option<(u64, u64, &str)> {
    let rest = line.strip_prefix('{')?;
    let (start_str, rest) = rest.split_once('}')?;
    let start_frame = start_str.parse::<u64>().ok()?;
    let rest = rest.strip_prefix('{')?;
    let (end_str, body) = rest.split_once('}')?;
    let end_frame = end_str.parse::<u64>().ok()?;
    Some((start_frame, end_frame, body))
}

fn frame_to_ms(frame: u64, fps: f64) -> u64 {
    ((frame as f64) * 1000.0 / fps).round().max(0.0) as u64
}

fn clean_microdvd_text(input: &str) -> String {
    let mut no_tags = String::with_capacity(input.len());
    let mut in_brace = false;
    for ch in input.chars() {
        match ch {
            '{' => in_brace = true,
            '}' => in_brace = false,
            '|' if !in_brace => no_tags.push('\n'),
            _ if !in_brace => no_tags.push(ch),
            _ => {}
        }
    }
    no_tags.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_utf16(s: &str, le: bool) -> Vec<u8> {
        let mut out = if le {
            vec![0xFF, 0xFE]
        } else {
            vec![0xFE, 0xFF]
        };
        for unit in s.encode_utf16() {
            let bytes = if le {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            };
            out.extend_from_slice(&bytes);
        }
        out
    }

    fn encode_utf32(s: &str, le: bool) -> Vec<u8> {
        let mut out = if le {
            vec![0xFF, 0xFE, 0x00, 0x00]
        } else {
            vec![0x00, 0x00, 0xFE, 0xFF]
        };
        for ch in s.chars() {
            let cp = ch as u32;
            let bytes = if le {
                cp.to_le_bytes()
            } else {
                cp.to_be_bytes()
            };
            out.extend_from_slice(&bytes);
        }
        out
    }

    #[test]
    fn normalizes_all_boms_and_utf32_manual_without_utf8_bom() {
        let sample = "1\n00:00:01,000 --> 00:00:03,500\nHola acción 😀\n";

        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(sample.as_bytes());
        let cases = [
            ("UTF-8-BOM", utf8_bom),
            ("UTF-16LE-BOM", encode_utf16(sample, true)),
            ("UTF-16BE-BOM", encode_utf16(sample, false)),
            ("UTF-32LE-BOM", encode_utf32(sample, true)),
            ("UTF-32BE-BOM", encode_utf32(sample, false)),
        ];

        for (label, bytes) in cases {
            let res = normalize_subtitle_bytes(&bytes, Some("movie.srt"), None, false)
                .unwrap_or_else(|e| panic!("{label} failed: {e:?}"));
            assert!(res.warnings.is_empty(), "{label} unexpected warnings: {:?}", res.warnings);
            assert_eq!(res.document.cues.len(), 1, "{label}");
            assert_eq!(res.document.cues[0].start_ms, 1000, "{label}");
            assert_eq!(res.document.cues[0].end_ms, 3500, "{label}");
            assert_eq!(res.document.cues[0].text, "Hola acción 😀", "{label}");

            let json = res.document.to_json_bytes();
            assert!(!json.starts_with(&[0xEF, 0xBB, 0xBF]), "{label} json has BOM");

            let vtt = res.document.to_vtt_bytes(0);
            assert!(!vtt.starts_with(&[0xEF, 0xBB, 0xBF]), "{label} vtt has BOM");
            assert!(vtt.starts_with(b"WEBVTT\n\n"), "{label} vtt missing header");
        }
    }

    #[test]
    fn windows_1252_without_bom_emits_encoding_fallback_warning() {
        // "Canción" in Windows-1252: 0xF3 = ó, "mañana" 0xF1 = ñ
        let mut raw = b"1\r\n00:00:00,500 --> 00:00:02,000\r\nCanci".to_vec();
        raw.push(0xF3);
        raw.extend_from_slice(b"n de ma");
        raw.push(0xF1);
        raw.extend_from_slice(b"ana\r\n");

        let res = normalize_subtitle_bytes(&raw, None, None, false).expect("should decode");
        assert!(
            res.warnings
                .iter()
                .any(|w| w.code == ErrorCode::ErrSubEncodingFallback.as_str()),
            "expected ERR_SUB_ENCODING_FALLBACK, got {:?}",
            res.warnings
        );
        assert_eq!(res.document.cues.len(), 1);
        assert!(res.document.cues[0].text.contains("Canción"));
        assert!(!res.document.to_json_bytes().starts_with(&[0xEF, 0xBB, 0xBF]));
    }

    #[test]
    fn ass_strips_style_tags_and_converts_line_breaks() {
        let ass = "\
[Script Info]
Title: Test

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.25,0:00:04.50,Default,,0,0,0,,{\\an8\\b1}Primera línea\\NSegunda, con coma\\nTercera
";
        let res = normalize_subtitle_bytes(ass.as_bytes(), Some("test.ass"), None, false)
            .expect("ass should parse");
        assert_eq!(res.document.cues.len(), 1);
        let cue = &res.document.cues[0];
        assert_eq!(cue.start_ms, 1250);
        assert_eq!(cue.end_ms, 4500);
        assert!(!cue.text.contains('{') && !cue.text.contains('}'));
        assert_eq!(cue.text, "Primera línea\nSegunda, con coma\nTercera");
    }

    #[test]
    fn microdvd_fps_precedence_header_cbr_and_vfr_fallback() {
        // Header 25 fps overrides CBR 29.970
        let with_header = b"{1}{1}25\n{25}{100}Linea uno|Linea dos\n";
        let res = normalize_subtitle_bytes(with_header, None, Some(29_970), false).unwrap();
        assert_eq!(res.document.cues.len(), 1);
        assert_eq!(res.document.cues[0].start_ms, 1000);
        assert_eq!(res.document.cues[0].end_ms, 4000);
        assert_eq!(res.document.cues[0].text, "Linea uno\nLinea dos");
        assert!(res.warnings.is_empty());

        // No header + CBR 29.970
        let no_header = b"{30}{60}Hola CBR\n";
        let res_cbr = normalize_subtitle_bytes(no_header, None, Some(29_970), false).unwrap();
        assert_eq!(res_cbr.document.cues[0].start_ms, 1001);
        assert_eq!(res_cbr.document.cues[0].end_ms, 2002);
        assert!(res_cbr.warnings.is_empty());

        // No header + VFR -> fallback 23.976 + WARN_SUB_MICRODVD_FPS_FALLBACK
        let res_vfr = normalize_subtitle_bytes(no_header, None, Some(29_970), true).unwrap();
        assert_eq!(res_vfr.document.cues[0].start_ms, 1251);
        assert_eq!(res_vfr.document.cues[0].end_ms, 2503);
        assert!(res_vfr
            .warnings
            .iter()
            .any(|w| w.code == WarnCode::WarnSubMicrodvdFpsFallback.as_str()));
    }

    #[test]
    fn magic_bytes_distinguish_microdvd_from_vobsub_and_pgs() {
        let microdvd = b"{1}{1}25\n{25}{50}Texto real\n";
        assert!(normalize_subtitle_bytes(microdvd, Some("fake.sub"), None, false).is_ok());

        let vobsub_pack = [0x00u8, 0x00, 0x01, 0xBA, 0x44, 0x00, 0x04, 0x00];
        let err = normalize_subtitle_bytes(&vobsub_pack, Some("trick.srt"), None, false).unwrap_err();
        assert_eq!(err.code, ErrorCode::ErrSubImageFormatUnsupported.as_str());

        let pgs = [
            0x50u8, 0x47, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x16, 0x00, 0x10,
        ];
        let err = normalize_subtitle_bytes(&pgs, Some("trick.vtt"), None, false).unwrap_err();
        assert_eq!(err.code, ErrorCode::ErrSubImageFormatUnsupported.as_str());

        let vobsub_idx = b"# VobSub index file, v7 (do not modify this line!)\n";
        let err = normalize_subtitle_bytes(vobsub_idx, Some("trick.idx"), None, false).unwrap_err();
        assert_eq!(err.code, ErrorCode::ErrSubImageFormatUnsupported.as_str());
    }

    #[test]
    fn enforces_size_limit_and_empty_parse() {
        let oversized = vec![b'a'; MAX_SUBTITLE_BYTES + 1];
        let err = normalize_subtitle_bytes(&oversized, None, None, false).unwrap_err();
        assert_eq!(err.code, ErrorCode::ErrSubTooLarge.as_str());

        let err_read = read_bounded_subtitle(std::io::Cursor::new(oversized)).unwrap_err();
        assert_eq!(err_read.code, ErrorCode::ErrSubTooLarge.as_str());

        let empty = b"   \n\nno cues here\n";
        let err_empty = normalize_subtitle_bytes(empty, None, None, false).unwrap_err();
        assert_eq!(err_empty.code, ErrorCode::ErrSubParseEmpty.as_str());
    }

    #[test]
    fn vtt_offset_saturates_at_zero_and_sorts_cues() {
        let srt = "\
2
00:00:05,000 --> 00:00:07,000
Segundo

1
00:00:00,400 --> 00:00:02,000
Primero
";
        let res = normalize_subtitle_bytes(srt.as_bytes(), None, None, false).unwrap();
        assert_eq!(res.document.cues[0].text, "Primero");
        assert_eq!(res.document.cues[1].text, "Segundo");

        let vtt_pos = String::from_utf8(res.document.to_vtt_bytes(500)).unwrap();
        assert!(vtt_pos.starts_with("WEBVTT\n\n"));
        assert!(vtt_pos.contains("00:00:00.900 --> 00:00:02.500"));

        let vtt_neg = String::from_utf8(res.document.to_vtt_bytes(-1000)).unwrap();
        assert!(vtt_neg.contains("00:00:00.000 --> 00:00:01.000"));
        assert!(vtt_neg.contains("00:00:04.000 --> 00:00:06.000"));
    }

    #[test]
    fn tx3g_sample_text_strips_length_prefix_and_style_boxes() {
        let text = b"Hola mundo";
        let mut sample = Vec::new();
        sample.extend_from_slice(&(text.len() as u16).to_be_bytes());
        sample.extend_from_slice(text);
        sample.extend_from_slice(&[0x00, 0x00, 0x00, 0x10, b's', b't', b'y', b'l']);
        assert_eq!(parse_tx3g_sample_text(&sample).as_deref(), Some("Hola mundo"));
        assert_eq!(parse_tx3g_sample_text(&[0x00, 0x00]), None);
    }
}

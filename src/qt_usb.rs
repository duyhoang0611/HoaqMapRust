use crate::ffmpeg::{FfmpegLibs, VideoDecoder};
use crate::ios::{IosEvent, LatestFrameSlot};
use crossbeam_channel::{bounded, Sender};
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MI00_FALLBACK_GUID: &str = "{FEF5CE84-9047-4908-B803-BABEA8F73503}";
pub const MI02_FALLBACK_GUID: &str = "{2721D8CE-8BA9-44C9-832E-D28EBE0F9A96}";

const ANNEXB_SC: &[u8] = &[0, 0, 0, 1];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mi00DriverStatus {
    Ready,
    NeedsWinUsb(String),
    NotConnected,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QtDisplayMode {
    pub width: f64,
    pub height: f64,
    pub label: &'static str,
}

impl QtDisplayMode {
    pub const RETINA: Self = Self {
        width: 2880.0,
        height: 1620.0,
        label: "Retina 2880×1620",
    };
    #[allow(dead_code)]
    pub const FULL_HD: Self = Self {
        width: 1920.0,
        height: 1080.0,
        label: "1080p 1920×1080",
    };
}

// ---------------------------------------------------------------------------
// Public protocol & framing helpers (unit-tested cross-platform)
// ---------------------------------------------------------------------------

fn wrap_chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let total = (8 + body.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
    out
}

fn dict_entry(key: &str, value_chunk: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(8 + key.len() + value_chunk.len());
    body.extend_from_slice(&wrap_chunk(b"krts", key.as_bytes()));
    body.extend_from_slice(value_chunk);
    wrap_chunk(b"vyek", &body)
}

fn str_val(s: &str) -> Vec<u8> {
    wrap_chunk(b"vrts", s.as_bytes())
}

fn f64_val(v: f64) -> Vec<u8> {
    let mut b = Vec::with_capacity(9);
    b.push(0x06);
    b.extend_from_slice(&v.to_le_bytes());
    wrap_chunk(b"vbmn", &b)
}

fn u32_val(v: u32) -> Vec<u8> {
    let mut b = Vec::with_capacity(5);
    b.push(0x03);
    b.extend_from_slice(&v.to_le_bytes());
    wrap_chunk(b"vbmn", &b)
}

fn bool_val(v: bool) -> Vec<u8> {
    wrap_chunk(b"lobb", &[if v { 1 } else { 0 }])
}

fn dict_chunk(entries: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    for e in entries {
        body.extend_from_slice(e);
    }
    wrap_chunk(b"tcid", &body)
}

/// Build `asyn` `hpd1` (`1dph`) display descriptor tuned for maximum fidelity / bitrate ceiling.
pub fn build_hpd1_packet(_clock_ref: u64, width: f64, height: f64) -> Vec<u8> {
    let size_dict = dict_chunk(&[
        dict_entry("Height", &f64_val(height)),
        dict_entry("Width", &f64_val(width)),
    ]);
    let root_dict = dict_chunk(&[
        dict_entry("Valeria", &bool_val(true)),
        dict_entry("HEVCDecoderSupports444", &bool_val(true)),
        dict_entry("H264DecoderSupports444", &bool_val(true)),
        dict_entry("DisplaySize", &size_dict),
    ]);
    let total = (20 + root_dict.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(b"nysa");
    out.extend_from_slice(&1u64.to_le_bytes());
    out.extend_from_slice(b"1dph");
    out.extend_from_slice(&root_dict);
    out
}

/// Build `asyn` `hpa1` (`1aph`) audio descriptor matching CastKeyDesktop.exe (`0x1425020f4`).
/// Uses `dev_clk` from `cwpa` (`0x141d7ac1e`) so iOS routes device audio into Valeria `eat!`.
pub fn build_hpa1_packet(clock_ref: u64) -> Vec<u8> {
    let mut asbd = Vec::with_capacity(56);
    asbd.extend_from_slice(&48_000.0f64.to_le_bytes()); // mSampleRate
    asbd.extend_from_slice(b"mcpl"); // 'lpcm' LE
    asbd.extend_from_slice(&0x0Cu32.to_le_bytes()); // mFormatFlags (signed int packed)
    asbd.extend_from_slice(&4u32.to_le_bytes()); // mBytesPerPacket
    asbd.extend_from_slice(&1u32.to_le_bytes()); // mFramesPerPacket
    asbd.extend_from_slice(&4u32.to_le_bytes()); // mBytesPerFrame
    asbd.extend_from_slice(&2u32.to_le_bytes()); // mChannelsPerFrame
    asbd.extend_from_slice(&16u32.to_le_bytes()); // mBitsPerChannel
    asbd.extend_from_slice(&0u32.to_le_bytes()); // mReserved
    asbd.extend_from_slice(&48_000.0f64.to_le_bytes()); // minSampleRate
    asbd.extend_from_slice(&48_000.0f64.to_le_bytes()); // maxSampleRate
    let root_dict = dict_chunk(&[
        dict_entry("BufferAheadInterval", &f64_val(0.073)),
        dict_entry("deviceUID", &str_val("Valeria")),
        dict_entry("ScreenLatency", &f64_val(0.040)),
        dict_entry("formats", &wrap_chunk(b"vtad", &asbd)),
        dict_entry("EDIDAC3Support", &u32_val(0)),
        dict_entry("deviceName", &str_val("Valeria")),
    ]);
    let total = (20 + root_dict.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(b"nysa");
    out.extend_from_slice(&clock_ref.to_le_bytes());
    out.extend_from_slice(b"1aph");
    out.extend_from_slice(&root_dict);
    out
}

/// Exact 42-byte `{ "Error": 0 }` reply dict required for `sync` `afmt` (`tmfa`, @0x142502598).
pub fn build_afmt_reply(corr_tag: u64) -> Vec<u8> {
    let ok_dict = dict_chunk(&[dict_entry("Error", &u32_val(0))]);
    build_rply(corr_tag, 0, &ok_dict)
}

/// Exact 24-byte (`0x18`) reply required for `sync` `go!` (` !og`) and `stop` (`pots`),
/// verified against CastKeyDesktop.exe (`0x141d7b4e9`).
pub fn build_go_reply(corr_tag: u64) -> Vec<u8> {
    build_rply(corr_tag, 0, &0u32.to_le_bytes())
}

/// Scan a raw `afmt` (`tmfa`) payload for CoreAudio `'lpcm'` ASBD (exact port of `0x141d75880`).
pub fn parse_afmt_payload(body: &[u8]) -> Option<AudioFormatInfo> {
    if body.len() < 40 {
        return None;
    }
    let mut i = 12usize;
    while i + 28 <= body.len() {
        let fmt_id = &body[i - 4..i];
        if fmt_id == b"mcpl" || fmt_id == b"lpcm" {
            let sr = f64::from_le_bytes(body[i - 12..i - 4].try_into().ok()?);
            let flags = u32::from_le_bytes(body[i..i + 4].try_into().ok()?);
            let ch = u32::from_le_bytes(body[i + 16..i + 20].try_into().ok()?);
            let bits = u32::from_le_bytes(body[i + 20..i + 24].try_into().ok()?);
            let bpp = u32::from_le_bytes(body[i + 4..i + 8].try_into().ok()?);
            let fpp = u32::from_le_bytes(body[i + 8..i + 12].try_into().ok()?);
            let bpf = u32::from_le_bytes(body[i + 12..i + 16].try_into().ok()?);
            if (8_000.0..=384_000.0).contains(&sr)
                && (1..=8).contains(&ch)
                && (bits == 16 || bits == 24 || bits == 32)
                && fpp >= 1
                && bpf > 0
                && bpp > 0
            {
                return Some(AudioFormatInfo {
                    sample_rate: sr.round() as u32,
                    channels: ch,
                    bits_per_channel: bits,
                    is_float: (flags & 0x01) != 0,
                    is_big_endian: (flags & 0x02) != 0,
                });
            }
        }
        i += 1;
    }
    None
}

/// CoreAudio ASBD parameters extracted from QuickTime USB `eat!` -> `csdf` audio format chunk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioFormatInfo {
    pub sample_rate: u32,
    pub channels: u32,
    pub bits_per_channel: u32,
    pub is_float: bool,
    pub is_big_endian: bool,
}

impl Default for AudioFormatInfo {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            bits_per_channel: 16,
            is_float: false,
            is_big_endian: false,
        }
    }
}

/// Parse an `asbd` (`dbsa`) inside a QuickTime `eat!` `csdf` format description payload.
pub fn parse_audio_fdsc(cbody: &[u8]) -> Option<AudioFormatInfo> {
    let mut pos = 0usize;
    while pos + 8 <= cbody.len() {
        let ln = u32::from_le_bytes([
            cbody[pos],
            cbody[pos + 1],
            cbody[pos + 2],
            cbody[pos + 3],
        ]) as usize;
        if ln < 8 || pos + ln > cbody.len() {
            break;
        }
        let tag = &cbody[pos + 4..pos + 8];
        let body = &cbody[pos + 8..pos + ln];
        if (tag == b"dbsa" || tag == b"vtad") && body.len() >= 36 {
            let sr = f64::from_le_bytes(body[0..8].try_into().ok()?);
            let flags = u32::from_le_bytes(body[12..16].try_into().ok()?);
            let ch = u32::from_le_bytes(body[28..32].try_into().ok()?);
            let bits = u32::from_le_bytes(body[32..36].try_into().ok()?);
            if sr >= 8_000.0 && sr <= 384_000.0 && (1..=8).contains(&ch) && (8..=32).contains(&bits) {
                return Some(AudioFormatInfo {
                    sample_rate: sr.round() as u32,
                    channels: ch,
                    bits_per_channel: bits,
                    is_float: (flags & 0x01) != 0,
                    is_big_endian: (flags & 0x02) != 0,
                });
            }
        }
        pos += ln;
    }
    // Fallback raw scan if `dbsa` is nested deeper
    if let Some(idx) = find_subslice(cbody, b"dbsa") {
        let start = idx + 4;
        if start + 36 <= cbody.len() {
            let body = &cbody[start..start + 36];
            let sr = f64::from_le_bytes(body[0..8].try_into().ok()?);
            let flags = u32::from_le_bytes(body[12..16].try_into().ok()?);
            let ch = u32::from_le_bytes(body[28..32].try_into().ok()?);
            let bits = u32::from_le_bytes(body[32..36].try_into().ok()?);
            if sr >= 8_000.0 && sr <= 384_000.0 && (1..=8).contains(&ch) && (8..=32).contains(&bits) {
                return Some(AudioFormatInfo {
                    sample_rate: sr.round() as u32,
                    channels: ch,
                    bits_per_channel: bits,
                    is_float: (flags & 0x01) != 0,
                    is_big_endian: (flags & 0x02) != 0,
                });
            }
        }
    }
    None
}

/// Convert raw interleaved LPCM bytes from QuickTime USB `eat!` -> `tads` to stereo `f32`.
pub fn decode_lpcm_to_stereo_f32(raw: &[u8], fmt: AudioFormatInfo) -> Vec<f32> {
    let ch = fmt.channels.max(1) as usize;
    let bps = (fmt.bits_per_channel / 8).max(1) as usize;
    let frame_bytes = ch * bps;
    if raw.len() < frame_bytes {
        return Vec::new();
    }
    let frames = raw.len() / frame_bytes;
    let mut out = Vec::with_capacity(frames * 2);

    let read_sample = |slice: &[u8]| -> f32 {
        match (fmt.is_float, bps, fmt.is_big_endian) {
            (true, 4, false) => f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]),
            (true, 4, true) => f32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]),
            (false, 2, false) => i16::from_le_bytes([slice[0], slice[1]]) as f32 / 32768.0,
            (false, 2, true) => i16::from_be_bytes([slice[0], slice[1]]) as f32 / 32768.0,
            (false, 4, false) => {
                i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) as f32 / 2_147_483_648.0
            }
            (false, 4, true) => {
                i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]) as f32 / 2_147_483_648.0
            }
            (false, 3, false) => {
                let v = ((slice[0] as i32) << 8 | (slice[1] as i32) << 16 | (slice[2] as i32) << 24) >> 8;
                v as f32 / 8_388_608.0
            }
            _ => 0.0,
        }
    };

    for f in 0..frames {
        let base = f * frame_bytes;
        let l = read_sample(&raw[base..base + bps]);
        let r = if ch >= 2 {
            read_sample(&raw[base + bps..base + 2 * bps])
        } else {
            l
        };
        out.push(l.clamp(-1.0, 1.0));
        out.push(r.clamp(-1.0, 1.0));
    }
    out
}

/// Exact 16-byte `ping` packet verified against CastKeyDesktop.exe (`0x1d706a0`).
pub fn build_ping_packet() -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(b"gnip");
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out
}

pub fn build_need_packet(clock_ref: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    out.extend_from_slice(&20u32.to_le_bytes());
    out.extend_from_slice(b"nysa");
    out.extend_from_slice(&clock_ref.to_le_bytes());
    out.extend_from_slice(b"deen");
    out
}

/// Unwrap an outer `sbuf` (`fubs`) wrapper inside `asyn` `feed` (`deef`) payloads if present.
pub fn unwrap_sbuf_body(body: &[u8]) -> &[u8] {
    if body.len() >= 8 && &body[4..8] == b"fubs" {
        let ln = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
        if ln >= 8 && ln <= body.len() {
            return &body[8..ln];
        }
    }
    body
}

fn build_rply(corr_tag: u64, status: u32, extra: &[u8]) -> Vec<u8> {
    let total = (20 + extra.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(b"ylpr");
    out.extend_from_slice(&corr_tag.to_le_bytes());
    out.extend_from_slice(&status.to_le_bytes());
    out.extend_from_slice(extra);
    out
}

/// Extract `(sps_list, pps_list)` from an ISO 14496-15 `avcC` decoder configuration record.
pub fn parse_avcc_sps_pps(avcc: &[u8]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut sps = Vec::new();
    let mut pps = Vec::new();
    if avcc.len() < 7 {
        return (sps, pps);
    }
    let mut pos = 5usize;
    let num_sps = (avcc[pos] & 0x1F) as usize;
    pos += 1;
    for _ in 0..num_sps {
        if pos + 2 > avcc.len() {
            return (sps, pps);
        }
        let ln = u16::from_be_bytes([avcc[pos], avcc[pos + 1]]) as usize;
        pos += 2;
        if pos + ln > avcc.len() {
            return (sps, pps);
        }
        sps.push(avcc[pos..pos + ln].to_vec());
        pos += ln;
    }
    if pos >= avcc.len() {
        return (sps, pps);
    }
    let num_pps = avcc[pos] as usize;
    pos += 1;
    for _ in 0..num_pps {
        if pos + 2 > avcc.len() {
            return (sps, pps);
        }
        let ln = u16::from_be_bytes([avcc[pos], avcc[pos + 1]]) as usize;
        pos += 2;
        if pos + ln > avcc.len() {
            return (sps, pps);
        }
        pps.push(avcc[pos..pos + ln].to_vec());
        pos += ln;
    }
    (sps, pps)
}

/// Extract parameter-set NAL units (VPS/SPS/PPS) from an ISO 14496-15 `hvcC` record.
pub fn parse_hvcc_ps(hvcc: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if hvcc.len() < 23 {
        return out;
    }
    let num_arrays = hvcc[22] as usize;
    let mut pos = 23usize;
    for _ in 0..num_arrays {
        if pos + 3 > hvcc.len() {
            break;
        }
        let _hdr = hvcc[pos];
        let num_nalus = u16::from_be_bytes([hvcc[pos + 1], hvcc[pos + 2]]) as usize;
        pos += 3;
        for _ in 0..num_nalus {
            if pos + 2 > hvcc.len() {
                return out;
            }
            let ln = u16::from_be_bytes([hvcc[pos], hvcc[pos + 1]]) as usize;
            pos += 2;
            if pos + ln > hvcc.len() {
                return out;
            }
            out.push(hvcc[pos..pos + ln].to_vec());
            pos += ln;
        }
    }
    out
}

/// Convert 4-byte-BE length-prefixed NALUs into Annex-B (`00 00 00 01`), optionally prepending PS.
pub fn length_prefixed_to_annexb(
    data: &[u8],
    is_hevc: bool,
    param_sets: &[Vec<u8>],
    force_prepend_ps: bool,
) -> (Vec<u8>, bool) {
    let mut nals: Vec<&[u8]> = Vec::new();
    let mut pos = 0usize;
    let mut has_key = false;
    while pos + 4 <= data.len() {
        let ln =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if ln == 0 || pos + ln > data.len() {
            break;
        }
        let nal = &data[pos..pos + ln];
        if !nal.is_empty() {
            if is_hevc {
                let nt = (nal[0] >> 1) & 0x3F;
                if (16..=21).contains(&nt) {
                    has_key = true;
                }
            } else {
                let nt = nal[0] & 0x1F;
                if nt == 5 {
                    has_key = true;
                }
            }
            nals.push(nal);
        }
        pos += ln;
    }

    let mut out = Vec::with_capacity(data.len() + param_sets.len() * 64 + 32);
    if (has_key || force_prepend_ps) && !param_sets.is_empty() {
        for ps in param_sets {
            out.extend_from_slice(ANNEXB_SC);
            out.extend_from_slice(ps);
        }
    }
    for nal in nals {
        out.extend_from_slice(ANNEXB_SC);
        out.extend_from_slice(nal);
    }
    (out, has_key)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Split a UTF-16LE `REG_MULTI_SZ` buffer into non-empty strings.
pub fn parse_multi_sz_guids(words: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for &w in words {
        if w == 0 {
            if !cur.is_empty() {
                let s = String::from_utf16_lossy(&cur).trim().to_string();
                if s.starts_with('{') && s.ends_with('}') && s.len() >= 38 {
                    out.push(s);
                }
                cur.clear();
            }
        } else {
            cur.push(w);
        }
    }
    if !cur.is_empty() {
        let s = String::from_utf16_lossy(&cur).trim().to_string();
        if s.starts_with('{') && s.ends_with('}') && s.len() >= 38 {
            out.push(s);
        }
    }
    out
}

/// Parse CMIO `fdsc` (`csdf`) format description payload for codec (`"h264"`/`"hevc"`) and PS NALs.
fn parse_fdsc(body: &[u8]) -> Option<(&'static str, Vec<Vec<u8>>)> {
    let is_hevc = find_subslice(body, b"1cvh").is_some() || find_subslice(body, b"hvc1").is_some();
    let is_avc = find_subslice(body, b"1cva").is_some() || find_subslice(body, b"avc1").is_some();

    if !is_hevc && !is_avc {
        return None;
    }

    let mut ps_nals = Vec::new();
    let mut scan_slices: Vec<&[u8]> = vec![body];
    if let Some(pos) = find_subslice(body, b"ntxe") {
        if pos >= 4 {
            let ln = u32::from_le_bytes([
                body[pos - 4],
                body[pos - 3],
                body[pos - 2],
                body[pos - 1],
            ]) as usize;
            let end = (pos - 4 + ln).min(body.len());
            if pos + 4 < end {
                scan_slices.push(&body[pos + 4..end]);
            }
        }
    }

    for slice in scan_slices {
        if is_hevc {
            for tag in [b"hvcC", b"Ccvh"] {
                if let Some(p) = find_subslice(slice, tag) {
                    if p + 4 < slice.len() {
                        let parsed = parse_hvcc_ps(&slice[p + 4..]);
                        if !parsed.is_empty() {
                            ps_nals = parsed;
                            break;
                        }
                    }
                }
            }
        } else {
            for tag in [b"avcC", b"Ccva"] {
                if let Some(p) = find_subslice(slice, tag) {
                    if p + 4 < slice.len() {
                        let (sps, pps) = parse_avcc_sps_pps(&slice[p + 4..]);
                        if !sps.is_empty() && !pps.is_empty() {
                            ps_nals.extend(sps);
                            ps_nals.extend(pps);
                            break;
                        }
                    }
                }
            }
        }
        if !ps_nals.is_empty() {
            break;
        }
    }

    if ps_nals.is_empty() && !is_hevc {
        if let Some(p) = find_subslice(body, b"avcC") {
            let (sps, pps) = parse_avcc_sps_pps(&body[p + 4..]);
            if !sps.is_empty() {
                ps_nals.extend(sps);
                ps_nals.extend(pps);
            }
        }
    }

    if ps_nals.is_empty() {
        let mut cur = 0usize;
        while cur + 8 <= body.len() {
            let ln = u32::from_le_bytes([
                body[cur],
                body[cur + 1],
                body[cur + 2],
                body[cur + 3],
            ]) as usize;
            if ln < 8 || cur + ln > body.len() {
                break;
            }
            let tag = &body[cur + 4..cur + 8];
            let cbody = &body[cur + 8..cur + ln];
            if tag == b"ntxe" {
                let mut inner = 0usize;
                while inner + 8 <= cbody.len() {
                    let iln = u32::from_le_bytes([
                        cbody[inner],
                        cbody[inner + 1],
                        cbody[inner + 2],
                        cbody[inner + 3],
                    ]) as usize;
                    if iln < 8 || inner + iln > cbody.len() {
                        break;
                    }
                    let itag = &cbody[inner + 4..inner + 8];
                    let ibody = &cbody[inner + 8..inner + iln];
                    if itag == b"vyek" || itag == b"tcid" {
                        if let Some(ap) = find_subslice(ibody, b"vtad") {
                            if ap >= 4 {
                                let dln = u32::from_le_bytes([
                                    ibody[ap - 4],
                                    ibody[ap - 3],
                                    ibody[ap - 2],
                                    ibody[ap - 1],
                                ]) as usize;
                                let dend = (ap - 4 + dln).min(ibody.len());
                                if ap + 4 < dend {
                                    let data = &ibody[ap + 4..dend];
                                    if is_hevc {
                                        let p = parse_hvcc_ps(data);
                                        if !p.is_empty() {
                                            ps_nals = p;
                                        }
                                    } else {
                                        let (s, pp) = parse_avcc_sps_pps(data);
                                        if !s.is_empty() {
                                            ps_nals.extend(s);
                                            ps_nals.extend(pp);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    inner += iln;
                }
            }
            cur += ln;
        }
    }

    Some((if is_hevc { "hevc" } else { "h264" }, ps_nals))
}

enum DecodeJob {
    ResetCodec {
        codec: &'static str,
        ps: Vec<Vec<u8>>,
    },
    Au {
        annexb: Vec<u8>,
    },
}

// ---------------------------------------------------------------------------
// Windows WinUSB QuickTime (`Valeria`) runtime
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use libloading::Library;
    use std::ffi::OsStr;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::ptr;
    use std::thread;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct SpDeviceInterfaceData {
        cb_size: u32,
        interface_class_guid: Guid,
        flags: u32,
        reserved: usize,
    }

    #[repr(C)]
    struct UsbInterfaceDescriptor {
        b_length: u8,
        b_descriptor_type: u8,
        b_interface_number: u8,
        b_alternate_setting: u8,
        b_num_endpoints: u8,
        b_interface_class: u8,
        b_interface_sub_class: u8,
        b_interface_protocol: u8,
        i_interface: u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WinUsbPipeInformation {
        pipe_type: u32,
        pipe_id: u8,
        maximum_packet_size: u16,
        interval: u8,
    }

    #[repr(C, packed)]
    struct WinUsbSetupPacket {
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
    }

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: *mut c_void,
    }

    const HKEY_LOCAL_MACHINE: *mut c_void = 0x8000_0002usize as *mut c_void;
    const KEY_READ: u32 = 0x0002_0019;

    const DIGCF_PRESENT: u32 = 0x0000_0002;
    const DIGCF_DEVICEINTERFACE: u32 = 0x0000_0010;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const INVALID_HANDLE_VALUE: *mut c_void = (-1isize) as *mut c_void;

    const ERROR_GEN_FAILURE: u32 = 31;
    const ERROR_SEM_TIMEOUT: u32 = 121;
    const ERROR_NO_SUCH_DEVICE: u32 = 433;
    const ERROR_IO_PENDING: u32 = 997;
    const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

    const SHORT_PACKET_TERMINATE: u32 = 0x01;
    const AUTO_CLEAR_STALL: u32 = 0x02;
    const PIPE_TRANSFER_TIMEOUT: u32 = 0x03;
    const IGNORE_SHORT_PACKETS: u32 = 0x04;
    const ALLOW_PARTIAL_READS: u32 = 0x05;
    const AUTO_SUSPEND: u32 = 0x81;
    const USBD_PIPE_TYPE_BULK: u32 = 2;

    fn is_usb_reenum_error(err: u32) -> bool {
        matches!(
            err,
            ERROR_NO_SUCH_DEVICE
                | ERROR_DEVICE_NOT_CONNECTED
                | ERROR_GEN_FAILURE
                | ERROR_SEM_TIMEOUT
        )
    }

    fn parse_guid(s: &str) -> Option<Guid> {
        let clean = s.trim().trim_start_matches('{').trim_end_matches('}');
        let parts: Vec<&str> = clean.split('-').collect();
        if parts.len() != 5 {
            return None;
        }
        let d1 = u32::from_str_radix(parts[0], 16).ok()?;
        let d2 = u16::from_str_radix(parts[1], 16).ok()?;
        let d3 = u16::from_str_radix(parts[2], 16).ok()?;
        let b4_0 = u8::from_str_radix(&parts[3][0..2], 16).ok()?;
        let b4_1 = u8::from_str_radix(&parts[3][2..4], 16).ok()?;
        let mut data4 = [0u8; 8];
        data4[0] = b4_0;
        data4[1] = b4_1;
        for i in 0..6 {
            data4[2 + i] = u8::from_str_radix(&parts[4][i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Guid {
            data1: d1,
            data2: d2,
            data3: d3,
            data4,
        })
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    struct WinApi {
        _kernel32: Library,
        _advapi32: Library,
        _setupapi: Library,
        _winusb: Library,

        create_file_w: unsafe extern "system" fn(
            *const u16,
            u32,
            u32,
            *mut c_void,
            u32,
            u32,
            *mut c_void,
        ) -> *mut c_void,
        close_handle: unsafe extern "system" fn(*mut c_void) -> i32,
        create_event_w: unsafe extern "system" fn(*mut c_void, i32, i32, *const u16) -> *mut c_void,
        reset_event: unsafe extern "system" fn(*mut c_void) -> i32,
        get_last_error: unsafe extern "system" fn() -> u32,

        reg_open_key_ex_w: unsafe extern "system" fn(
            *mut c_void,
            *const u16,
            u32,
            u32,
            *mut *mut c_void,
        ) -> i32,
        reg_enum_key_ex_w: unsafe extern "system" fn(
            *mut c_void,
            u32,
            *mut u16,
            *mut u32,
            *mut u32,
            *mut u16,
            *mut u32,
            *mut c_void,
        ) -> i32,
        reg_query_value_ex_w: unsafe extern "system" fn(
            *mut c_void,
            *const u16,
            *mut u32,
            *mut u32,
            *mut u8,
            *mut u32,
        ) -> i32,
        reg_close_key: unsafe extern "system" fn(*mut c_void) -> i32,

        setup_di_get_class_devs_w:
            unsafe extern "system" fn(*const Guid, *const u16, *mut c_void, u32) -> *mut c_void,
        setup_di_enum_device_interfaces: unsafe extern "system" fn(
            *mut c_void,
            *mut c_void,
            *const Guid,
            u32,
            *mut SpDeviceInterfaceData,
        ) -> i32,
        setup_di_get_device_interface_detail_w: unsafe extern "system" fn(
            *mut c_void,
            *mut SpDeviceInterfaceData,
            *mut u8,
            u32,
            *mut u32,
            *mut c_void,
        ) -> i32,
        setup_di_destroy_device_info_list: unsafe extern "system" fn(*mut c_void) -> i32,

        winusb_initialize: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
        winusb_free: unsafe extern "system" fn(*mut c_void) -> i32,
        winusb_set_current_alternate_setting:
            unsafe extern "system" fn(*mut c_void, u8) -> i32,
        winusb_query_interface_settings:
            unsafe extern "system" fn(*mut c_void, u8, *mut UsbInterfaceDescriptor) -> i32,
        winusb_query_pipe:
            unsafe extern "system" fn(*mut c_void, u8, u8, *mut WinUsbPipeInformation) -> i32,
        winusb_set_pipe_policy:
            unsafe extern "system" fn(*mut c_void, u8, u32, u32, *const c_void) -> i32,
        winusb_set_power_policy:
            unsafe extern "system" fn(*mut c_void, u32, u32, *const c_void) -> i32,
        winusb_reset_pipe: unsafe extern "system" fn(*mut c_void, u8) -> i32,
        winusb_control_transfer: unsafe extern "system" fn(
            *mut c_void,
            WinUsbSetupPacket,
            *mut u8,
            u32,
            *mut u32,
            *mut Overlapped,
        ) -> i32,
        winusb_read_pipe: unsafe extern "system" fn(
            *mut c_void,
            u8,
            *mut u8,
            u32,
            *mut u32,
            *mut Overlapped,
        ) -> i32,
        winusb_write_pipe: unsafe extern "system" fn(
            *mut c_void,
            u8,
            *const u8,
            u32,
            *mut u32,
            *mut Overlapped,
        ) -> i32,
        winusb_get_overlapped_result:
            unsafe extern "system" fn(*mut c_void, *mut Overlapped, *mut u32, i32) -> i32,
    }

    impl WinApi {
        fn load() -> Result<Self, String> {
            unsafe {
                let kernel32 =
                    Library::new("kernel32.dll").map_err(|e| format!("kernel32.dll: {e}"))?;
                let advapi32 =
                    Library::new("advapi32.dll").map_err(|e| format!("advapi32.dll: {e}"))?;
                let setupapi =
                    Library::new("setupapi.dll").map_err(|e| format!("setupapi.dll: {e}"))?;
                let winusb = Library::new("winusb.dll").map_err(|e| format!("winusb.dll: {e}"))?;

                Ok(Self {
                    create_file_w: *kernel32.get(b"CreateFileW\0").map_err(|e| e.to_string())?,
                    close_handle: *kernel32.get(b"CloseHandle\0").map_err(|e| e.to_string())?,
                    create_event_w: *kernel32.get(b"CreateEventW\0").map_err(|e| e.to_string())?,
                    reset_event: *kernel32.get(b"ResetEvent\0").map_err(|e| e.to_string())?,
                    get_last_error: *kernel32.get(b"GetLastError\0").map_err(|e| e.to_string())?,

                    reg_open_key_ex_w: *advapi32
                        .get(b"RegOpenKeyExW\0")
                        .map_err(|e| e.to_string())?,
                    reg_enum_key_ex_w: *advapi32
                        .get(b"RegEnumKeyExW\0")
                        .map_err(|e| e.to_string())?,
                    reg_query_value_ex_w: *advapi32
                        .get(b"RegQueryValueExW\0")
                        .map_err(|e| e.to_string())?,
                    reg_close_key: *advapi32.get(b"RegCloseKey\0").map_err(|e| e.to_string())?,

                    setup_di_get_class_devs_w: *setupapi
                        .get(b"SetupDiGetClassDevsW\0")
                        .map_err(|e| e.to_string())?,
                    setup_di_enum_device_interfaces: *setupapi
                        .get(b"SetupDiEnumDeviceInterfaces\0")
                        .map_err(|e| e.to_string())?,
                    setup_di_get_device_interface_detail_w: *setupapi
                        .get(b"SetupDiGetDeviceInterfaceDetailW\0")
                        .map_err(|e| e.to_string())?,
                    setup_di_destroy_device_info_list: *setupapi
                        .get(b"SetupDiDestroyDeviceInfoList\0")
                        .map_err(|e| e.to_string())?,

                    winusb_initialize: *winusb
                        .get(b"WinUsb_Initialize\0")
                        .map_err(|e| e.to_string())?,
                    winusb_free: *winusb.get(b"WinUsb_Free\0").map_err(|e| e.to_string())?,
                    winusb_set_current_alternate_setting: *winusb
                        .get(b"WinUsb_SetCurrentAlternateSetting\0")
                        .map_err(|e| e.to_string())?,
                    winusb_query_interface_settings: *winusb
                        .get(b"WinUsb_QueryInterfaceSettings\0")
                        .map_err(|e| e.to_string())?,
                    winusb_query_pipe: *winusb
                        .get(b"WinUsb_QueryPipe\0")
                        .map_err(|e| e.to_string())?,
                    winusb_set_pipe_policy: *winusb
                        .get(b"WinUsb_SetPipePolicy\0")
                        .map_err(|e| e.to_string())?,
                    winusb_set_power_policy: *winusb
                        .get(b"WinUsb_SetPowerPolicy\0")
                        .map_err(|e| e.to_string())?,
                    winusb_reset_pipe: *winusb
                        .get(b"WinUsb_ResetPipe\0")
                        .map_err(|e| e.to_string())?,
                    winusb_control_transfer: *winusb
                        .get(b"WinUsb_ControlTransfer\0")
                        .map_err(|e| e.to_string())?,
                    winusb_read_pipe: *winusb
                        .get(b"WinUsb_ReadPipe\0")
                        .map_err(|e| e.to_string())?,
                    winusb_write_pipe: *winusb
                        .get(b"WinUsb_WritePipe\0")
                        .map_err(|e| e.to_string())?,
                    winusb_get_overlapped_result: *winusb
                        .get(b"WinUsb_GetOverlappedResult\0")
                        .map_err(|e| e.to_string())?,

                    _kernel32: kernel32,
                    _advapi32: advapi32,
                    _setupapi: setupapi,
                    _winusb: winusb,
                })
            }
        }

        fn reg_enum_subkeys(&self, path: &str) -> Vec<String> {
            let mut out = Vec::new();
            let wide = to_wide(path);
            let mut hkey: *mut c_void = ptr::null_mut();
            if unsafe {
                (self.reg_open_key_ex_w)(HKEY_LOCAL_MACHINE, wide.as_ptr(), 0, KEY_READ, &mut hkey)
            } != 0
                || hkey.is_null()
            {
                return out;
            }
            let mut idx = 0u32;
            loop {
                let mut name = [0u16; 260];
                let mut len = name.len() as u32;
                let rc = unsafe {
                    (self.reg_enum_key_ex_w)(
                        hkey,
                        idx,
                        name.as_mut_ptr(),
                        &mut len,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                };
                if rc != 0 {
                    break;
                }
                idx += 1;
                out.push(String::from_utf16_lossy(&name[..len as usize]));
            }
            unsafe {
                let _ = (self.reg_close_key)(hkey);
            }
            out
        }

        fn reg_query_bytes(&self, subkey: &str, value_name: &str) -> Option<(u32, Vec<u8>)> {
            let sk = to_wide(subkey);
            let vn = to_wide(value_name);
            let mut hkey: *mut c_void = ptr::null_mut();
            if unsafe {
                (self.reg_open_key_ex_w)(HKEY_LOCAL_MACHINE, sk.as_ptr(), 0, KEY_READ, &mut hkey)
            } != 0
                || hkey.is_null()
            {
                return None;
            }
            let mut typ = 0u32;
            let mut len = 0u32;
            let _ = unsafe {
                (self.reg_query_value_ex_w)(
                    hkey,
                    vn.as_ptr(),
                    ptr::null_mut(),
                    &mut typ,
                    ptr::null_mut(),
                    &mut len,
                )
            };
            let res = if len > 0 && len < 8192 {
                let mut buf = vec![0u8; len as usize];
                let rc = unsafe {
                    (self.reg_query_value_ex_w)(
                        hkey,
                        vn.as_ptr(),
                        ptr::null_mut(),
                        &mut typ,
                        buf.as_mut_ptr(),
                        &mut len,
                    )
                };
                if rc == 0 {
                    buf.truncate(len as usize);
                    Some((typ, buf))
                } else {
                    None
                }
            } else {
                None
            };
            unsafe {
                let _ = (self.reg_close_key)(hkey);
            }
            res
        }

        /// Dynamically collect every `DeviceInterfaceGUIDs` / `DeviceInterfaceGUID` registered
        /// for `VID_05AC&PID_*&MI_XX`, falling back to `fallback_guid`.
        fn discover_interface_guids(&self, mi_suffix: &str, fallback_guid: &str) -> Vec<String> {
            let mut guids = Vec::new();
            let target = mi_suffix.to_ascii_uppercase();
            for key in self.reg_enum_subkeys(r"SYSTEM\CurrentControlSet\Enum\USB") {
                let ku = key.to_ascii_uppercase();
                if !ku.starts_with("VID_05AC&") || !ku.ends_with(&target) {
                    continue;
                }
                let parent = format!(r"SYSTEM\CurrentControlSet\Enum\USB\{key}");
                for inst in self.reg_enum_subkeys(&parent) {
                    let dp = format!(r"{parent}\{inst}\Device Parameters");
                    if let Some((typ, bytes)) = self.reg_query_bytes(&dp, "DeviceInterfaceGUIDs") {
                        if typ == 7 || typ == 1 {
                            let words: Vec<u16> = bytes
                                .chunks_exact(2)
                                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                                .collect();
                            for g in parse_multi_sz_guids(&words) {
                                if !guids.iter().any(|x: &String| x.eq_ignore_ascii_case(&g)) {
                                    guids.push(g);
                                }
                            }
                        }
                    }
                    if let Some((typ, bytes)) = self.reg_query_bytes(&dp, "DeviceInterfaceGUID") {
                        if typ == 1 {
                            let words: Vec<u16> = bytes
                                .chunks_exact(2)
                                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                                .collect();
                            for g in parse_multi_sz_guids(&words) {
                                if !guids.iter().any(|x: &String| x.eq_ignore_ascii_case(&g)) {
                                    guids.push(g);
                                }
                            }
                        }
                    }
                }
            }
            if !guids
                .iter()
                .any(|x| x.eq_ignore_ascii_case(fallback_guid))
            {
                guids.push(fallback_guid.to_string());
            }
            guids
        }

        fn find_device_path_by_guid(&self, guid_str: &str, mi_filter: &str) -> Option<String> {
            let guid = parse_guid(guid_str)?;
            let mi_lower = mi_filter.to_ascii_lowercase();
            unsafe {
                let hdev = (self.setup_di_get_class_devs_w)(
                    &guid,
                    ptr::null(),
                    ptr::null_mut(),
                    DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
                );
                if hdev.is_null() || hdev == INVALID_HANDLE_VALUE {
                    return None;
                }
                let mut found = None;
                let mut idx = 0u32;
                loop {
                    let mut ifdata = SpDeviceInterfaceData {
                        cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
                        interface_class_guid: guid,
                        flags: 0,
                        reserved: 0,
                    };
                    if (self.setup_di_enum_device_interfaces)(
                        hdev,
                        ptr::null_mut(),
                        &guid,
                        idx,
                        &mut ifdata,
                    ) == 0
                    {
                        break;
                    }
                    idx += 1;
                    let mut req_len = 0u32;
                    let _ = (self.setup_di_get_device_interface_detail_w)(
                        hdev,
                        &mut ifdata,
                        ptr::null_mut(),
                        0,
                        &mut req_len,
                        ptr::null_mut(),
                    );
                    if req_len < 8 {
                        continue;
                    }
                    let mut buf = vec![0u8; req_len as usize];
                    let cb_size: u32 = if cfg!(target_pointer_width = "64") {
                        8
                    } else {
                        6
                    };
                    buf[0..4].copy_from_slice(&cb_size.to_le_bytes());
                    if (self.setup_di_get_device_interface_detail_w)(
                        hdev,
                        &mut ifdata,
                        buf.as_mut_ptr(),
                        req_len,
                        ptr::null_mut(),
                        ptr::null_mut(),
                    ) != 0
                    {
                        let u16_slice = std::slice::from_raw_parts(
                            buf.as_ptr().add(4) as *const u16,
                            (buf.len() - 4) / 2,
                        );
                        let end = u16_slice
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(u16_slice.len());
                        let path = std::ffi::OsString::from_wide(&u16_slice[..end])
                            .to_string_lossy()
                            .to_string();
                        let lower = path.to_ascii_lowercase();
                        if lower.contains("vid_05ac") && lower.contains(&mi_lower) {
                            found = Some(path);
                            break;
                        }
                    }
                }
                let _ = (self.setup_di_destroy_device_info_list)(hdev);
                found
            }
        }

        fn find_mi_path(&self, mi_suffix: &str, fallback_guid: &str) -> Option<String> {
            let guids = self.discover_interface_guids(mi_suffix, fallback_guid);
            for g in guids {
                if let Some(p) = self.find_device_path_by_guid(&g, mi_suffix) {
                    return Some(p);
                }
            }
            None
        }

        fn check_mi00_service_status(&self) -> Mi00DriverStatus {
            if self.find_mi_path("&mi_02", MI02_FALLBACK_GUID).is_some() {
                return Mi00DriverStatus::Ready;
            }
            if self.find_mi_path("&mi_00", MI00_FALLBACK_GUID).is_some() {
                return Mi00DriverStatus::Ready;
            }
            let mut non_winusb = None;
            for key in self.reg_enum_subkeys(r"SYSTEM\CurrentControlSet\Enum\USB") {
                let ku = key.to_ascii_uppercase();
                if !ku.starts_with("VID_05AC&") || !ku.ends_with("&MI_00") {
                    continue;
                }
                let parent = format!(r"SYSTEM\CurrentControlSet\Enum\USB\{key}");
                for inst in self.reg_enum_subkeys(&parent) {
                    let ip = format!(r"{parent}\{inst}");
                    if let Some((1, bytes)) = self.reg_query_bytes(&ip, "Service") {
                        let words: Vec<u16> = bytes
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect();
                        let end = words.iter().position(|&c| c == 0).unwrap_or(words.len());
                        let svc = String::from_utf16_lossy(&words[..end]).trim().to_string();
                        if !svc.is_empty() && !svc.eq_ignore_ascii_case("winusb") {
                            non_winusb = Some(svc);
                        }
                    }
                }
            }
            match non_winusb {
                Some(s) => Mi00DriverStatus::NeedsWinUsb(s),
                None => Mi00DriverStatus::NotConnected,
            }
        }

        fn open_winusb(&self, path: &str) -> Result<(*mut c_void, *mut c_void), String> {
            let wide = to_wide(path);
            unsafe {
                let hfile = (self.create_file_w)(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null_mut(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    ptr::null_mut(),
                );
                if hfile.is_null() || hfile == INVALID_HANDLE_VALUE {
                    let err = (self.get_last_error)();
                    return Err(format!("CreateFileW({path}) failed: win32={err}"));
                }
                let mut hwinusb: *mut c_void = ptr::null_mut();
                if (self.winusb_initialize)(hfile, &mut hwinusb) == 0 {
                    let err = (self.get_last_error)();
                    let _ = (self.close_handle)(hfile);
                    return Err(format!("WinUsb_Initialize({path}) failed: win32={err}"));
                }
                Ok((hfile, hwinusb))
            }
        }

        fn send_0x52(&self, w_index: u16) -> Result<Option<u32>, String> {
            let Some(mi00) = self.find_mi_path("&mi_00", MI00_FALLBACK_GUID) else {
                return Err(match self.check_mi00_service_status() {
                    Mi00DriverStatus::NeedsWinUsb(svc) => format!(
                        "MI_00 của iPhone đang dùng driver '{svc}' thay vì WinUSB — bấm 'Cài driver WinUSB (QuickTime)' rồi bấm Chiếu lại. (need_winusb)"
                    ),
                    _ => "Không tìm thấy interface PTP (MI_00) WinUSB của iPhone (qt_0x52_failed)"
                        .to_string(),
                });
            };
            let (hfile, hwinusb) = self.open_winusb(&mi00)?;
            unsafe {
                let zero: u8 = 0;
                let _ = (self.winusb_set_power_policy)(
                    hwinusb,
                    AUTO_SUSPEND,
                    1,
                    &zero as *const u8 as *const c_void,
                );
            }
            let pkt = WinUsbSetupPacket {
                request_type: 0x40,
                request: 0x52,
                value: 0x0000,
                index: w_index,
                length: 0,
            };
            let mut xfer = 0u32;
            let ok = unsafe {
                (self.winusb_control_transfer)(
                    hwinusb,
                    pkt,
                    ptr::null_mut(),
                    0,
                    &mut xfer,
                    ptr::null_mut(),
                )
            };
            let err = unsafe { (self.get_last_error)() };
            unsafe {
                let _ = (self.winusb_free)(hwinusb);
                let _ = (self.close_handle)(hfile);
            }
            if ok == 0 {
                if is_usb_reenum_error(err) {
                    eprintln!("[qt_usb] 0x52(idx={w_index}) on {mi00} re-enum win32={err}");
                    return Ok(Some(err));
                }
                return Err(format!(
                    "iPhone từ chối lệnh 0x52 (idx={w_index}): win32={err} (qt_0x52_failed)"
                ));
            }
            eprintln!("[qt_usb] Sent 0x52(idx={w_index}) on {mi00}");
            Ok(None)
        }

        fn find_bulk_pipes(&self, hwinusb: *mut c_void) -> Result<(u8, u8), String> {
            let mut desc = UsbInterfaceDescriptor {
                b_length: 0,
                b_descriptor_type: 0,
                b_interface_number: 0,
                b_alternate_setting: 0,
                b_num_endpoints: 0,
                b_interface_class: 0,
                b_interface_sub_class: 0,
                b_interface_protocol: 0,
                i_interface: 0,
            };
            if unsafe { (self.winusb_query_interface_settings)(hwinusb, 0, &mut desc) } == 0 {
                let err = unsafe { (self.get_last_error)() };
                return Err(format!("WinUsb_QueryInterfaceSettings failed: win32={err}"));
            }
            let mut pipe_in = 0u8;
            let mut pipe_out = 0u8;
            for i in 0..desc.b_num_endpoints {
                let mut info = WinUsbPipeInformation {
                    pipe_type: 0,
                    pipe_id: 0,
                    maximum_packet_size: 0,
                    interval: 0,
                };
                if unsafe { (self.winusb_query_pipe)(hwinusb, 0, i, &mut info) } != 0
                    && info.pipe_type == USBD_PIPE_TYPE_BULK
                {
                    if (info.pipe_id & 0x80) != 0 {
                        pipe_in = info.pipe_id;
                    } else {
                        pipe_out = info.pipe_id;
                    }
                }
            }
            if pipe_in == 0 || pipe_out == 0 {
                return Err(format!(
                    "Không tìm thấy bulk pipes Valeria (in=0x{pipe_in:02x}, out=0x{pipe_out:02x})"
                ));
            }
            Ok((pipe_in, pipe_out))
        }

        fn write_bulk(
            &self,
            hwinusb: *mut c_void,
            pipe_out: u8,
            event: *mut c_void,
            data: &[u8],
        ) -> Result<(), u32> {
            unsafe {
                let _ = (self.reset_event)(event);
                let mut ov = Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: event,
                };
                let mut written = 0u32;
                let ok = (self.winusb_write_pipe)(
                    hwinusb,
                    pipe_out,
                    data.as_ptr(),
                    data.len() as u32,
                    &mut written,
                    &mut ov,
                );
                if ok == 0 {
                    let err = (self.get_last_error)();
                    if err == ERROR_IO_PENDING {
                        if (self.winusb_get_overlapped_result)(hwinusb, &mut ov, &mut written, 1)
                            == 0
                        {
                            return Err((self.get_last_error)());
                        }
                    } else {
                        return Err(err);
                    }
                }
                Ok(())
            }
        }

        fn read_bulk(
            &self,
            hwinusb: *mut c_void,
            pipe_in: u8,
            event: *mut c_void,
            buf: &mut [u8],
        ) -> Result<usize, u32> {
            unsafe {
                let _ = (self.reset_event)(event);
                let mut ov = Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: 0,
                    offset_high: 0,
                    h_event: event,
                };
                let mut read = 0u32;
                let ok = (self.winusb_read_pipe)(
                    hwinusb,
                    pipe_in,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    &mut ov,
                );
                if ok == 0 {
                    let err = (self.get_last_error)();
                    if err == ERROR_IO_PENDING {
                        if (self.winusb_get_overlapped_result)(hwinusb, &mut ov, &mut read, 1) == 0
                        {
                            return Err((self.get_last_error)());
                        }
                    } else {
                        return Err(err);
                    }
                }
                Ok(read as usize)
            }
        }

        fn wait_for_mi02(&self, timeout: Duration, stop: &AtomicBool) -> Option<String> {
            let t0 = Instant::now();
            while t0.elapsed() < timeout && !stop.load(Ordering::Relaxed) {
                if let Some(p) = self.find_mi_path("&mi_02", MI02_FALLBACK_GUID) {
                    thread::sleep(Duration::from_millis(200));
                    return Some(p);
                }
                thread::sleep(Duration::from_millis(200));
            }
            None
        }
    }

    pub fn probe_status() -> Mi00DriverStatus {
        let Ok(api) = WinApi::load() else {
            return Mi00DriverStatus::NotConnected;
        };
        api.check_mi00_service_status()
    }

    pub fn launch_driver_installer(app_dir: &Path) -> Result<(), String> {
        let exe = app_dir.join("CastKeyUsbDriver.exe");
        if !exe.exists() {
            return Err(format!("Không tìm thấy {}", exe.display()));
        }
        unsafe {
            let shell32 =
                Library::new("shell32.dll").map_err(|e| format!("shell32.dll: {e}"))?;
            let shell_execute_w: unsafe extern "system" fn(
                *mut c_void,
                *const u16,
                *const u16,
                *const u16,
                *const u16,
                i32,
            ) -> usize = *shell32
                .get(b"ShellExecuteW\0")
                .map_err(|e| e.to_string())?;
            let verb = to_wide("runas");
            let file = to_wide(&exe.display().to_string());
            let args = to_wide("--bind-ios-video");
            let dir = to_wide(&app_dir.display().to_string());
            let rc = shell_execute_w(
                ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                args.as_ptr(),
                dir.as_ptr(),
                1, // SW_SHOWNORMAL
            );
            if rc <= 32 {
                return Err(format!("Không mở được CastKeyUsbDriver.exe (rc={rc})"));
            }
        }
        Ok(())
    }

    fn emit_status(event_tx: &Sender<IosEvent>, state: &str, detail: &str, mbps: Option<f32>) {
        let _ = event_tx.try_send(IosEvent::Status {
            state: state.to_string(),
            detail: detail.to_string(),
            orientation: None,
            screen_w: None,
            screen_h: None,
            mbps,
            qt_usb: Some(true),
        });
    }

    enum SessionOutcome {
        Stopped,
        RetryNeeded(String),
        Fatal(String),
    }

    fn run_single_mi02_session(
        api: &WinApi,
        path: &str,
        decode_tx: &Sender<DecodeJob>,
        audio_push: &Arc<dyn Fn(u32, &[f32]) + Send + Sync>,
        stop: &AtomicBool,
        event_tx: &Sender<IosEvent>,
        mode: QtDisplayMode,
        pipe_reset: bool,
        on_cwpa: &mut Option<Box<dyn FnOnce() + Send>>,
        dec_ms_x10: &AtomicU32,
        dropped_aus: &AtomicU32,
    ) -> SessionOutcome {
        let (hfile, hwinusb) = {
            let mut opened = None;
            let mut last_err = String::new();
            for _ in 0..5 {
                match api.open_winusb(path) {
                    Ok(pair) => {
                        opened = Some(pair);
                        break;
                    }
                    Err(e) => {
                        last_err = e;
                        thread::sleep(Duration::from_millis(200));
                    }
                }
            }
            match opened {
                Some(pair) => pair,
                None => return SessionOutcome::RetryNeeded(last_err),
            }
        };

        let outcome = (|| -> SessionOutcome {
            unsafe {
                let zero: u8 = 0;
                let _ = (api.winusb_set_power_policy)(
                    hwinusb,
                    AUTO_SUSPEND,
                    1,
                    &zero as *const u8 as *const c_void,
                );
                let set_if = (api.winusb_set_current_alternate_setting)(hwinusb, 0);
                eprintln!(
                    "[qt_usb] power_policy auto_suspend_off=1 set_if={} pipe_reset={}",
                    if set_if != 0 { 1 } else { 0 },
                    if pipe_reset { 1 } else { 0 }
                );
            }

            let (pipe_in, pipe_out) = match api.find_bulk_pipes(hwinusb) {
                Ok(p) => p,
                Err(e) => return SessionOutcome::Fatal(e),
            };
            eprintln!("[qt_usb] Bulk pipes: IN=0x{pipe_in:02x} OUT=0x{pipe_out:02x}");

            unsafe {
                // Fast probe timeouts during handshake so a wedged Valeria fails in ~1.5s
                // instead of stalling startup for 19s; raised to 2000ms once `cwpa` arrives.
                let in_tmo_ms: u32 = 500;
                let out_tmo_ms: u32 = 500;
                let one: u8 = 1;
                let zero: u8 = 0;
                let _ = (api.winusb_set_pipe_policy)(
                    hwinusb,
                    pipe_in,
                    PIPE_TRANSFER_TIMEOUT,
                    4,
                    &in_tmo_ms as *const u32 as *const c_void,
                );
                let _ = (api.winusb_set_pipe_policy)(
                    hwinusb,
                    pipe_out,
                    PIPE_TRANSFER_TIMEOUT,
                    4,
                    &out_tmo_ms as *const u32 as *const c_void,
                );
                let _ = (api.winusb_set_pipe_policy)(
                    hwinusb,
                    pipe_in,
                    AUTO_CLEAR_STALL,
                    1,
                    &one as *const u8 as *const c_void,
                );
                let _ = (api.winusb_set_pipe_policy)(
                    hwinusb,
                    pipe_out,
                    AUTO_CLEAR_STALL,
                    1,
                    &one as *const u8 as *const c_void,
                );
                let _ = (api.winusb_set_pipe_policy)(
                    hwinusb,
                    pipe_in,
                    ALLOW_PARTIAL_READS,
                    1,
                    &one as *const u8 as *const c_void,
                );
                let _ = (api.winusb_set_pipe_policy)(
                    hwinusb,
                    pipe_in,
                    IGNORE_SHORT_PACKETS,
                    1,
                    &zero as *const u8 as *const c_void,
                );
                let _ = (api.winusb_set_pipe_policy)(
                    hwinusb,
                    pipe_out,
                    SHORT_PACKET_TERMINATE,
                    1,
                    &one as *const u8 as *const c_void,
                );
                if pipe_reset {
                    let _ = (api.winusb_reset_pipe)(hwinusb, pipe_in);
                    let _ = (api.winusb_reset_pipe)(hwinusb, pipe_out);
                }
            }

            let ev_r = unsafe { (api.create_event_w)(ptr::null_mut(), 1, 0, ptr::null()) };
            let ev_w = unsafe { (api.create_event_w)(ptr::null_mut(), 1, 0, ptr::null()) };
            if ev_r.is_null() || ev_w.is_null() {
                unsafe {
                    if !ev_r.is_null() {
                        let _ = (api.close_handle)(ev_r);
                    }
                    if !ev_w.is_null() {
                        let _ = (api.close_handle)(ev_w);
                    }
                }
                return SessionOutcome::Fatal("CreateEventW failed".to_string());
            }

            let ping = build_ping_packet();
            let mut ep_out_timeouts = 0u32;
            let mut cwpa_seen = false;
            let mut first_rx_logged = false;
            let mut first_sbuf_logged = false;
            let mut first_audio_logged = false;
            let mut audio_fmt = AudioFormatInfo::default();
            let mut active_codec = "";
            let mut cached_ps: Vec<Vec<u8>> = Vec::new();
            let mut need_ps_prepend = true;
            let mut dev_video_clk: u64 = 0;
            const HOST_VIDEO_CLK: u64 = 0x4455_6677_8899_0001;
            const HOST_AUDIO_CLK: u64 = 0x4455_6677_8899_0002;

            let inner = (|| -> SessionOutcome {
                if let Err(err) = api.write_bulk(hwinusb, pipe_out, ev_w, &ping) {
                    eprintln!("[qt_usb] ep_out_err win32={err} want=16 wrote=0");
                    if err == ERROR_SEM_TIMEOUT {
                        ep_out_timeouts += 1;
                    } else if is_usb_reenum_error(err) {
                        return SessionOutcome::RetryNeeded(format!(
                            "QuickTime USB đang khởi tạo lại (win32={err})"
                        ));
                    }
                }

                emit_status(
                    event_tx,
                    "connecting",
                    "Đang bắt tay QuickTime USB (Valeria cwpa/hpd1)...",
                    None,
                );

                // Large 512 KB read chunk + 2 MB stream buffer keeps USB High-Speed saturated
                let mut read_buf = vec![0u8; 512 * 1024];
                let mut stream_buf = Vec::<u8>::with_capacity(2 * 1024 * 1024);

                let start_t = Instant::now();
                let mut last_rx_t = Instant::now();
                let mut rate_t = Instant::now();
                let mut stats_t = Instant::now();
                let mut rate_bytes: u64 = 0;
                let mut stats_bytes: u64 = 0;
                let mut video_aus: u32 = 0;
                let mut audio_pkts: u32 = 0;
                let mut dev_base_clk: u64 = 1;
                let mut last_ping_t = Instant::now();

                while !stop.load(Ordering::Relaxed) {
                    if !cwpa_seen
                        && (ep_out_timeouts >= 2
                            || (pipe_reset && ep_out_timeouts >= 1 && stream_buf.is_empty())
                            || start_t.elapsed() > Duration::from_millis(2200))
                    {
                        return SessionOutcome::RetryNeeded(format!(
                            "cwpa_timeout (ep_out_to={ep_out_timeouts}, rx_buf={}B)",
                            stream_buf.len()
                        ));
                    }
                    if cwpa_seen && last_rx_t.elapsed() > Duration::from_secs(6) {
                        return SessionOutcome::RetryNeeded("Mất tín hiệu QuickTime USB quá 6s".to_string());
                    }
                    if !cwpa_seen && last_ping_t.elapsed() > Duration::from_millis(550) {
                        if let Err(err) = api.write_bulk(hwinusb, pipe_out, ev_w, &ping) {
                            eprintln!("[qt_usb] ep_out_err win32={err} want=16 wrote=0");
                            if err == ERROR_SEM_TIMEOUT {
                                ep_out_timeouts += 1;
                            } else if is_usb_reenum_error(err) {
                                return SessionOutcome::RetryNeeded(format!(
                                    "QuickTime USB đang khởi tạo lại (win32={err})"
                                ));
                            }
                        }
                        last_ping_t = Instant::now();
                    }

                    match api.read_bulk(hwinusb, pipe_in, ev_r, &mut read_buf) {
                        Ok(0) => continue,
                        Ok(n) => {
                            if !first_rx_logged {
                                first_rx_logged = true;
                                eprintln!("[qt_usb] first_rx bytes={n}");
                            }
                            last_rx_t = Instant::now();
                            rate_bytes += n as u64;
                            stats_bytes += n as u64;
                            stream_buf.extend_from_slice(&read_buf[..n]);
                        }
                        Err(ERROR_SEM_TIMEOUT) => continue,
                        Err(e) => {
                            return SessionOutcome::RetryNeeded(format!(
                                "Mất luồng QuickTime USB (win32={e})"
                            ));
                        }
                    }

                    if rate_t.elapsed() >= Duration::from_millis(500) {
                        let dt = rate_t.elapsed().as_secs_f32().max(0.001);
                        let mbps = (rate_bytes as f32 * 8.0) / (dt * 1_000_000.0);
                        rate_bytes = 0;
                        rate_t = Instant::now();
                        if cwpa_seen {
                            emit_status(event_tx, "bitrate", "", Some(mbps));
                        }
                    }
                    if cwpa_seen && stats_t.elapsed() >= Duration::from_secs(2) {
                        let dt = stats_t.elapsed().as_secs_f32().max(0.001);
                        let mbps = (stats_bytes as f32 * 8.0) / (dt * 1_000_000.0);
                        let dec_ms = dec_ms_x10.load(Ordering::Relaxed) as f32 / 10.0;
                        let drops = dropped_aus.swap(0, Ordering::Relaxed);
                        eprintln!(
                            "[qt_usb] stats mbps={mbps:.2} v_aus={:.1}/s dec_ms={dec_ms:.1} drops={drops} a_pkts={:.1}/s fmt={}Hz/{}ch/{}bit",
                            video_aus as f32 / dt,
                            audio_pkts as f32 / dt,
                            audio_fmt.sample_rate,
                            audio_fmt.channels,
                            audio_fmt.bits_per_channel
                        );
                        stats_bytes = 0;
                        video_aus = 0;
                        audio_pkts = 0;
                        stats_t = Instant::now();
                    }

                    let mut consumed = 0usize;
                    while consumed + 8 <= stream_buf.len() {
                        let pkt_len = u32::from_le_bytes([
                            stream_buf[consumed],
                            stream_buf[consumed + 1],
                            stream_buf[consumed + 2],
                            stream_buf[consumed + 3],
                        ]) as usize;
                        if pkt_len < 8 || pkt_len > 32 * 1024 * 1024 {
                            eprintln!(
                                "[qt_usb] Invalid packet len={pkt_len} magic={:02x?}; clearing buffer",
                                &stream_buf[consumed + 4..consumed + 8]
                            );
                            stream_buf.clear();
                            consumed = 0;
                            break;
                        }
                        if consumed + pkt_len > stream_buf.len() {
                            break;
                        }
                        let pkt = &stream_buf[consumed..consumed + pkt_len];
                        consumed += pkt_len;
                        let magic = &pkt[4..8];

                        if magic == b"gnip" {
                            let _ = api.write_bulk(hwinusb, pipe_out, ev_w, pkt);
                        } else if magic == b"cnys" && pkt.len() >= 28 {
                            let _clk = u64::from_le_bytes(pkt[8..16].try_into().unwrap());
                            let subtype = &pkt[16..20];
                            let corr = u64::from_le_bytes(pkt[20..28].try_into().unwrap());
                            let body = &pkt[28..];

                            if subtype == b"apwc" {
                                if !cwpa_seen {
                                    unsafe {
                                        let stream_tmo_ms: u32 = 2000;
                                        let _ = (api.winusb_set_pipe_policy)(
                                            hwinusb,
                                            pipe_in,
                                            PIPE_TRANSFER_TIMEOUT,
                                            4,
                                            &stream_tmo_ms as *const u32 as *const c_void,
                                        );
                                        let _ = (api.winusb_set_pipe_policy)(
                                            hwinusb,
                                            pipe_out,
                                            PIPE_TRANSFER_TIMEOUT,
                                            4,
                                            &stream_tmo_ms as *const u32 as *const c_void,
                                        );
                                    }
                                    if let Some(cb) = on_cwpa.take() {
                                        cb();
                                    }
                                }
                                cwpa_seen = true;
                                let dev_clk = if body.len() >= 8 {
                                    u64::from_le_bytes(body[0..8].try_into().unwrap())
                                } else {
                                    0
                                };
                                dev_base_clk = if dev_clk != 0 { dev_clk } else { 1 };
                                eprintln!(
                                    "[qt_usb] Received cwpa dev_clk=0x{dev_clk:x} mode={}x{}",
                                    mode.width, mode.height
                                );
                                let rply = build_rply(
                                    corr,
                                    0,
                                    &dev_clk.wrapping_add(0x1000).to_le_bytes(),
                                );
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);

                                let hpd1 = build_hpd1_packet(dev_base_clk, mode.width, mode.height);
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &hpd1);
                                let hpa1 = build_hpa1_packet(dev_base_clk);
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &hpa1);
                                emit_status(
                                    event_tx,
                                    "ok",
                                    &format!("QuickTime USB ({}) — chất lượng gốc", mode.label),
                                    None,
                                );
                            } else if subtype == b"prvc" {
                                if !cwpa_seen {
                                    unsafe {
                                        let stream_tmo_ms: u32 = 2000;
                                        let _ = (api.winusb_set_pipe_policy)(
                                            hwinusb,
                                            pipe_in,
                                            PIPE_TRANSFER_TIMEOUT,
                                            4,
                                            &stream_tmo_ms as *const u32 as *const c_void,
                                        );
                                        let _ = (api.winusb_set_pipe_policy)(
                                            hwinusb,
                                            pipe_out,
                                            PIPE_TRANSFER_TIMEOUT,
                                            4,
                                            &stream_tmo_ms as *const u32 as *const c_void,
                                        );
                                    }
                                    if let Some(cb) = on_cwpa.take() {
                                        cb();
                                    }
                                    cwpa_seen = true;
                                }
                                if body.len() >= 8 {
                                    dev_video_clk =
                                        u64::from_le_bytes(body[0..8].try_into().unwrap());
                                }
                                eprintln!(
                                    "[qt_usb] Received cvrp dev_video_clk=0x{dev_video_clk:x}"
                                );
                                let rply =
                                    build_rply(corr, 0, &HOST_VIDEO_CLK.to_le_bytes());
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);
                                if dev_video_clk != 0 {
                                    // 4-deep `need` pipeline keeps USB High-Speed fully saturated
                                    let need_pkt = build_need_packet(dev_video_clk);
                                    for _ in 0..4 {
                                        let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &need_pkt);
                                    }
                                }
                            } else if subtype == b"kolc" {
                                eprintln!("[qt_usb] sync clok (kolc) -> HOST_AUDIO_CLK=0x{HOST_AUDIO_CLK:x}");
                                let rply =
                                    build_rply(corr, 0, &HOST_AUDIO_CLK.to_le_bytes());
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);
                            } else if subtype == b"tmfa" {
                                if let Some(parsed) = parse_afmt_payload(body) {
                                    audio_fmt = parsed;
                                    eprintln!(
                                        "[qt_usb] sync afmt (tmfa): {}Hz {}ch {}bit float={} -> rply Error=0",
                                        audio_fmt.sample_rate,
                                        audio_fmt.channels,
                                        audio_fmt.bits_per_channel,
                                        audio_fmt.is_float
                                    );
                                } else {
                                    eprintln!(
                                        "[qt_usb] sync afmt (tmfa) len={} -> rply Error=0",
                                        body.len()
                                    );
                                }
                                let rply = build_afmt_reply(corr);
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);
                            } else if subtype == b" !og" {
                                eprintln!("[qt_usb] sync go! (len={}) -> rply 24B", body.len());
                                let rply = build_go_reply(corr);
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);
                            } else if subtype == b"emit" {
                                // Monotonic session-elapsed ns matching CastKeyDesktop.exe (0x141d7b07d..0x141d7b0b6)
                                let elapsed_ns = start_t.elapsed().as_nanos() as i64;
                                let mut extra = Vec::with_capacity(24);
                                extra.extend_from_slice(&elapsed_ns.to_le_bytes());
                                extra.extend_from_slice(&1_000_000_000i32.to_le_bytes());
                                extra.extend_from_slice(&1u32.to_le_bytes());
                                extra.extend_from_slice(&0i64.to_le_bytes());
                                let rply = build_rply(corr, 0, &extra);
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);
                            } else if subtype == b"weks" {
                                let rply = build_rply(corr, 0, &48_000.0f64.to_le_bytes());
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);
                            } else if subtype == b"pots" {
                                eprintln!("[qt_usb] Received stop (pots); re-sending hpd1+hpa1");
                                let rply = build_go_reply(corr);
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);
                                let _ = api.write_bulk(
                                    hwinusb,
                                    pipe_out,
                                    ev_w,
                                    &build_hpd1_packet(dev_base_clk, mode.width, mode.height),
                                );
                                let _ = api.write_bulk(
                                    hwinusb,
                                    pipe_out,
                                    ev_w,
                                    &build_hpa1_packet(dev_base_clk),
                                );
                            } else {
                                eprintln!(
                                    "[qt_usb] sync subtype={:?} len={}",
                                    String::from_utf8_lossy(subtype),
                                    body.len()
                                );
                                let rply = build_rply(corr, 0, &[]);
                                let _ = api.write_bulk(hwinusb, pipe_out, ev_w, &rply);
                            }
                        } else if magic == b"nysa" && pkt.len() >= 20 {
                            let _clk = u64::from_le_bytes(pkt[8..16].try_into().unwrap());
                            let subtype = &pkt[16..20];
                            let body = &pkt[20..];

                            if subtype == b"deef" || subtype == b"fubs" {
                                // Send 1 `need` IMMEDIATELY per received buffer to maintain the 2-deep pipeline
                                if dev_video_clk != 0 {
                                    let _ = api.write_bulk(
                                        hwinusb,
                                        pipe_out,
                                        ev_w,
                                        &build_need_packet(dev_video_clk),
                                    );
                                }

                                let sbuf_body = unwrap_sbuf_body(body);
                                // Pass 1: parse `fdsc` (`csdf`) first so the very first keyframe's
                                // `sdat` (`tads`) in the same `sbuf` decodes immediately.
                                let mut tags_dbg = Vec::new();
                                let mut cpos = 0usize;
                                while cpos + 8 <= sbuf_body.len() {
                                    let clen = u32::from_le_bytes([
                                        sbuf_body[cpos],
                                        sbuf_body[cpos + 1],
                                        sbuf_body[cpos + 2],
                                        sbuf_body[cpos + 3],
                                    ]) as usize;
                                    if clen < 8 || cpos + clen > sbuf_body.len() {
                                        break;
                                    }
                                    let ctag = &sbuf_body[cpos + 4..cpos + 8];
                                    let cbody = &sbuf_body[cpos + 8..cpos + clen];
                                    if !first_sbuf_logged {
                                        tags_dbg.push(String::from_utf8_lossy(ctag).to_string());
                                    }
                                    if ctag == b"csdf" {
                                        if let Some((codec_name, ps)) = parse_fdsc(cbody) {
                                            if !ps.is_empty() {
                                                cached_ps = ps;
                                                need_ps_prepend = true;
                                            }
                                            if active_codec != codec_name || need_ps_prepend {
                                                active_codec = codec_name;
                                                let _ = decode_tx.send_timeout(
                                                    DecodeJob::ResetCodec {
                                                        codec: codec_name,
                                                        ps: cached_ps.clone(),
                                                    },
                                                    Duration::from_millis(20),
                                                );
                                            }
                                        }
                                    }
                                    cpos += clen;
                                }
                                // Pass 2: feed `sdat` (`tads`) access units to the decoder.
                                cpos = 0;
                                while cpos + 8 <= sbuf_body.len() {
                                    let clen = u32::from_le_bytes([
                                        sbuf_body[cpos],
                                        sbuf_body[cpos + 1],
                                        sbuf_body[cpos + 2],
                                        sbuf_body[cpos + 3],
                                    ]) as usize;
                                    if clen < 8 || cpos + clen > sbuf_body.len() {
                                        break;
                                    }
                                    let ctag = &sbuf_body[cpos + 4..cpos + 8];
                                    let cbody = &sbuf_body[cpos + 8..cpos + clen];
                                    if ctag == b"tads" && !active_codec.is_empty() {
                                        let is_hevc = active_codec == "hevc";
                                        let (annexb, is_key) = length_prefixed_to_annexb(
                                            cbody,
                                            is_hevc,
                                            &cached_ps,
                                            need_ps_prepend,
                                        );
                                        if is_key || need_ps_prepend {
                                            need_ps_prepend = false;
                                        }
                                        if !annexb.is_empty() {
                                            video_aus += 1;
                                            let job = DecodeJob::Au { annexb };
                                            if decode_tx
                                                .send_timeout(job, Duration::from_millis(150))
                                                .is_err()
                                            {
                                                dropped_aus.fetch_add(1, Ordering::Relaxed);
                                            }
                                        }
                                    }
                                    cpos += clen;
                                }
                                if !first_sbuf_logged {
                                    first_sbuf_logged = true;
                                    eprintln!(
                                        "[qt_usb] first sbuf len={} child_tags={tags_dbg:?}",
                                        body.len()
                                    );
                                }
                            } else if subtype == b"!tae" {
                                // Decode QuickTime USB LPCM audio straight to PC speaker (< 10 ms!)
                                let abody = unwrap_sbuf_body(body);
                                let mut ap = 0usize;
                                while ap + 8 <= abody.len() {
                                    let alen = u32::from_le_bytes([
                                        abody[ap],
                                        abody[ap + 1],
                                        abody[ap + 2],
                                        abody[ap + 3],
                                    ]) as usize;
                                    if alen < 8 || ap + alen > abody.len() {
                                        break;
                                    }
                                    let atag = &abody[ap + 4..ap + 8];
                                    let acbody = &abody[ap + 8..ap + alen];
                                    if atag == b"csdf" {
                                        if let Some(parsed) = parse_audio_fdsc(acbody) {
                                            audio_fmt = parsed;
                                            eprintln!(
                                                "[qt_usb] audio format: {}Hz {}ch {}bit float={}",
                                                audio_fmt.sample_rate,
                                                audio_fmt.channels,
                                                audio_fmt.bits_per_channel,
                                                audio_fmt.is_float
                                            );
                                        }
                                    } else if atag == b"tads" {
                                        audio_pkts += 1;
                                        if !first_audio_logged {
                                            first_audio_logged = true;
                                            eprintln!(
                                                "[qt_usb] first audio sdat={}B fmt={}Hz/{}ch/{}bit",
                                                acbody.len(),
                                                audio_fmt.sample_rate,
                                                audio_fmt.channels,
                                                audio_fmt.bits_per_channel
                                            );
                                        }
                                        let pcm = decode_lpcm_to_stereo_f32(acbody, audio_fmt);
                                        if !pcm.is_empty() {
                                            audio_push(audio_fmt.sample_rate, &pcm);
                                        }
                                    }
                                    ap += alen;
                                }
                            } else if subtype == b"sler" {
                                // Clock release (`rels`) silently consumed at wire speed
                            } else {
                                eprintln!(
                                    "[qt_usb] asyn subtype={:?} len={}",
                                    String::from_utf8_lossy(subtype),
                                    pkt.len()
                                );
                            }
                        }
                    }
                    if consumed > 0 {
                        stream_buf.drain(0..consumed);
                    }
                }
                SessionOutcome::Stopped
            })();

            unsafe {
                let _ = (api.close_handle)(ev_r);
                let _ = (api.close_handle)(ev_w);
            }
            inner
        })();

        unsafe {
            let _ = (api.winusb_free)(hwinusb);
            let _ = (api.close_handle)(hfile);
        }
        outcome
    }

    pub fn run(
        libs: Arc<FfmpegLibs>,
        stop: Arc<AtomicBool>,
        event_tx: Sender<IosEvent>,
        latest_frame: LatestFrameSlot,
        mode: QtDisplayMode,
        audio_push: Arc<dyn Fn(u32, &[f32]) + Send + Sync>,
        repaint_cb: Arc<dyn Fn() + Send + Sync>,
        on_cwpa_ready: impl FnOnce() + Send + 'static,
    ) -> Result<(), String> {
        let api = WinApi::load()?;

        // Check MI_00 / MI_02 driver readiness before entering handshake
        let mut mi02_path = api.find_mi_path("&mi_02", MI02_FALLBACK_GUID);
        let mut on_cwpa_opt: Option<Box<dyn FnOnce() + Send>> = Some(Box::new(on_cwpa_ready));

        if mi02_path.is_none() {
            match api.check_mi00_service_status() {
                Mi00DriverStatus::NeedsWinUsb(svc) => {
                    return Err(format!(
                        "MI_00 của iPhone đang dùng driver '{svc}' (chưa cài WinUSB) — hãy bấm nút 'Cài driver WinUSB (QuickTime)' rồi bấm Chiếu lại. (need_winusb)"
                    ));
                }
                Mi00DriverStatus::NotConnected => {
                    return Err("Chưa phát hiện iPhone qua USB (qt_0x52_failed)".to_string());
                }
                Mi00DriverStatus::Ready => {}
            }

            emit_status(
                &event_tx,
                "connecting",
                "Đang kích hoạt luồng QuickTime USB (0x52) trên iPhone...",
                None,
            );
            api.send_0x52(2)?;
            mi02_path = api.wait_for_mi02(Duration::from_secs(5), &stop);
        }

        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Some(cur_path) = mi02_path else {
            return Err(
                "Không thấy interface Valeria (MI_02) sau khi gửi 0x52 — có thể driver WinUSB chưa gắn cho MI_02. (qt_0x52_failed)"
                    .to_string(),
            );
        };

        // Dedicated video decoder thread (24-slot zero-drop DPB queue + catch-up skip_rgba + zero-copy Color32)
        let (decode_tx, decode_rx) = bounded::<DecodeJob>(24);
        let dec_ms_x10 = Arc::new(AtomicU32::new(0));
        let dropped_aus = Arc::new(AtomicU32::new(0));
        let dec_ms_t = Arc::clone(&dec_ms_x10);
        let dec_stop = Arc::clone(&stop);
        let dec_handle = thread::Builder::new()
            .name("ios-qt-decode".to_string())
            .spawn(move || {
                #[cfg(target_os = "windows")]
                unsafe {
                    use windows_sys::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
                    };
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                }
                let mut decoder: Option<VideoDecoder> = None;
                let mut active_codec = "";
                while !dec_stop.load(Ordering::Relaxed) {
                    let job = match decode_rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(j) => j,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => continue,
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    };
                    match job {
                        DecodeJob::ResetCodec { codec, ps } => {
                            if decoder.is_none() || active_codec != codec {
                                match VideoDecoder::new(Arc::clone(&libs), codec) {
                                    Ok(d) => {
                                        decoder = Some(d);
                                        active_codec = codec;
                                        eprintln!(
                                            "[qt_usb] Opened pipelined decoder={codec} ps_count={}",
                                            ps.len()
                                        );
                                    }
                                    Err(e) => {
                                        eprintln!("[qt_usb] VideoDecoder({codec}) err: {e}");
                                    }
                                }
                            }
                        }
                        DecodeJob::Au { annexb } => {
                            if let Some(ref mut dec) = decoder {
                                let skip_rgba = !decode_rx.is_empty();
                                if let Ok(frames) = dec.decode_annexb(&annexb, skip_rgba) {
                                    if let Some(newest) = frames.into_iter().last() {
                                        let cur_x10 =
                                            (newest.decode_ms * 10.0).round().max(0.0) as u32;
                                        let prev = dec_ms_t.load(Ordering::Relaxed);
                                        let avg = if prev == 0 {
                                            cur_x10
                                        } else {
                                            (prev * 3 + cur_x10) / 4
                                        };
                                        dec_ms_t.store(avg, Ordering::Relaxed);
                                        latest_frame.store(newest);
                                        repaint_cb();
                                    }
                                }
                            }
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn qt decode thread failed: {e}"))?;

        let mut final_res: Result<(), String> = Ok(());
        // Attempt 0: direct connect (no pipe reset)
        // Attempt 1: reopen with WinUsb_ResetPipe
        // NOTE: Do NOT send 0x40/0x52(0,0) automatically on Windows — on usbccgp it leaves
        // MI_00/MI_02 in ERROR_NO_SUCH_DEVICE (433) and closes usbmuxd (MI_01), breaking
        // CoreDevice fallback until the USB cable is physically replugged.
        for attempt in 0..2 {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            eprintln!("[qt_usb] Opening Valeria MI_02 (attempt {attempt}): {cur_path}");
            match run_single_mi02_session(
                &api,
                &cur_path,
                &decode_tx,
                &audio_push,
                &stop,
                &event_tx,
                mode,
                attempt >= 1,
                &mut on_cwpa_opt,
                &dec_ms_x10,
                &dropped_aus,
            ) {
                SessionOutcome::Stopped => break,
                SessionOutcome::Fatal(e) => {
                    final_res = Err(e);
                    break;
                }
                SessionOutcome::RetryNeeded(why) => {
                    eprintln!("[qt_usb] attempt {attempt} failed: {why}");
                    if why.contains("win32=5") {
                        final_res = Err(
                            "Cổng QuickTime USB (MI_02) đang bị ứng dụng khác (ví dụ CastKeyDesktop) chiếm giữ (win32=5) — hãy đóng ứng dụng đó rồi bấm Chiếu lại.".to_string(),
                        );
                        break;
                    }
                    if why.contains("win32=433") {
                        final_res = Err(
                            "Kết nối USB iPhone bị mất (win32=433) — hãy rút cáp USB ra và cắm lại rồi bấm Chiếu lại. (usb_replug)".to_string(),
                        );
                        break;
                    }
                    if attempt == 1 {
                        final_res = Err(
                            "QuickTime USB (Valeria) trên iPhone không phản hồi (cwpa_timeout) — hãy mở khóa iPhone, rút cáp USB cắm lại rồi bấm Chiếu lại.".to_string(),
                        );
                    } else {
                        thread::sleep(Duration::from_millis(350));
                    }
                }
            }
        }

        drop(decode_tx);
        let _ = dec_handle.join();
        final_res
    }
}

pub fn probe_mi00_status() -> Mi00DriverStatus {
    #[cfg(target_os = "windows")]
    {
        win::probe_status()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Mi00DriverStatus::NotConnected
    }
}

pub fn launch_winusb_driver_installer(app_dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        win::launch_driver_installer(app_dir)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app_dir;
        Err("Chỉ hỗ trợ Windows".to_string())
    }
}

pub fn run_qt_usb_video(
    libs: Arc<FfmpegLibs>,
    stop: Arc<AtomicBool>,
    event_tx: Sender<IosEvent>,
    latest_frame: LatestFrameSlot,
    mode: QtDisplayMode,
    audio_push: Arc<dyn Fn(u32, &[f32]) + Send + Sync>,
    repaint_cb: Arc<dyn Fn() + Send + Sync>,
    on_cwpa_ready: impl FnOnce() + Send + 'static,
) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        win::run(libs, stop, event_tx, latest_frame, mode, audio_push, repaint_cb, on_cwpa_ready)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (libs, stop, event_tx, latest_frame, mode, audio_push, repaint_cb, on_cwpa_ready);
        Err("QuickTime USB WinUSB chỉ hỗ trợ Windows".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_ping_packet() {
        let p = build_ping_packet();
        assert_eq!(p.len(), 16);
        assert_eq!(
            p,
            [16, 0, 0, 0, b'g', b'n', b'i', b'p', 0, 0, 0, 0, 1, 0, 0, 0]
        );
    }

    #[test]
    fn test_build_hpd1_packet() {
        let pkt = build_hpd1_packet(0x1122_3344_5566_7788, 2880.0, 1620.0);
        let len = u32::from_le_bytes(pkt[0..4].try_into().unwrap()) as usize;
        assert_eq!(len, pkt.len());
        assert_eq!(&pkt[4..8], b"nysa");
        assert_eq!(&pkt[16..20], b"1dph");
        assert!(find_subslice(&pkt, b"DisplaySize").is_some());
        assert!(find_subslice(&pkt, b"Valeria").is_some());
        assert!(find_subslice(&pkt, b"tcid").is_some());
        assert!(find_subslice(&pkt, b"vyek").is_some());
        assert!(find_subslice(&pkt, b"krts").is_some());
        assert!(find_subslice(&pkt, b"vbmn").is_some());
    }

    #[test]
    fn test_parse_multi_sz_guids() {
        let s = "{FEF5CE84-9047-4908-B803-BABEA8F73503}\0{2721D8CE-8BA9-44C9-832E-D28EBE0F9A96}\0\0";
        let words: Vec<u16> = s.encode_utf16().collect();
        let got = parse_multi_sz_guids(&words);
        assert_eq!(
            got,
            vec![
                "{FEF5CE84-9047-4908-B803-BABEA8F73503}".to_string(),
                "{2721D8CE-8BA9-44C9-832E-D28EBE0F9A96}".to_string(),
            ]
        );
    }

    #[test]
    fn test_parse_avcc_sps_pps() {
        let sps = vec![0x67, 0x64, 0x00, 0x29];
        let pps = vec![0x68, 0xEE, 0x3C, 0x80];
        let mut avcc = vec![1, 0x64, 0x00, 0x29, 0xFF, 0xE1];
        avcc.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(&sps);
        avcc.push(1);
        avcc.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(&pps);

        let (got_sps, got_pps) = parse_avcc_sps_pps(&avcc);
        assert_eq!(got_sps, vec![sps]);
        assert_eq!(got_pps, vec![pps]);
    }

    #[test]
    fn test_unwrap_feed_sbuf() {
        let fdsc = wrap_chunk(b"csdf", b"test_fdsc");
        let sdat = wrap_chunk(b"tads", b"test_sdat");
        let mut inner = Vec::new();
        inner.extend_from_slice(&fdsc);
        inner.extend_from_slice(&sdat);
        let wrapped = wrap_chunk(b"fubs", &inner);
        assert_eq!(unwrap_sbuf_body(&wrapped), inner.as_slice());
        assert_eq!(unwrap_sbuf_body(&inner), inner.as_slice());
    }

    #[test]
    fn test_length_prefixed_to_annexb() {
        let sps = vec![0x67, 0x64];
        let pps = vec![0x68, 0xEE];
        let idr = vec![0x65, 0x88, 0x84];
        let mut lp = Vec::new();
        lp.extend_from_slice(&(idr.len() as u32).to_be_bytes());
        lp.extend_from_slice(&idr);

        let (ab, is_key) = length_prefixed_to_annexb(&lp, false, &[sps.clone(), pps.clone()], false);
        assert!(is_key);
        let expected = [
            0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68, 0xEE, 0, 0, 0, 1, 0x65, 0x88, 0x84,
        ];
        assert_eq!(ab, expected);
    }

    #[test]
    fn test_decode_lpcm_audio_s16_and_f32() {
        let fmt_s16 = AudioFormatInfo {
            sample_rate: 48_000,
            channels: 2,
            bits_per_channel: 16,
            is_float: false,
            is_big_endian: false,
        };
        let mut raw = Vec::new();
        raw.extend_from_slice(&16384i16.to_le_bytes()); // +0.5 L
        raw.extend_from_slice(&(-16384i16).to_le_bytes()); // -0.5 R
        let pcm = decode_lpcm_to_stereo_f32(&raw, fmt_s16);
        assert_eq!(pcm.len(), 2);
        assert!((pcm[0] - 0.5).abs() < 0.001);
        assert!((pcm[1] + 0.5).abs() < 0.001);

        let fmt_f32 = AudioFormatInfo {
            sample_rate: 48_000,
            channels: 1,
            bits_per_channel: 32,
            is_float: true,
            is_big_endian: false,
        };
        let raw_f = 0.25f32.to_le_bytes();
        let pcm_f = decode_lpcm_to_stereo_f32(&raw_f, fmt_f32);
        assert_eq!(pcm_f, vec![0.25, 0.25]);
    }
}

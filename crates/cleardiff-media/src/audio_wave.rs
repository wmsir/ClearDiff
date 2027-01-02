//! Zero-dependency WAV (`RIFF`/`WAVE`) & AIFF (`FORM`/`AIFF`) decoder, optional bounded
//! `ffmpeg` fallback for compressed audio containers, and waveform/loudness comparison engine.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};

pub const DEFAULT_WAVEFORM_BINS: usize = 160;
pub const MIN_WAVEFORM_BINS: usize = 32;
pub const MAX_WAVEFORM_BINS: usize = 512;
pub const SILENCE_DBFS: f64 = -120.0;
pub const MAX_AUDIO_FILE_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_DECODED_MONO_SAMPLES: usize = 32_000_000;
pub const FFMPEG_TIMEOUT_SECS: u64 = 10;
pub const FFMPEG_MAX_STDOUT_BYTES: usize = 32 * 1024 * 1024;

const DIFF_SCORE_THRESHOLD: f64 = 0.01;
const FFMPEG_TARGET_SAMPLE_RATE: u32 = 16_000;
const MAX_CHUNKS_WALK: usize = 4096;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioWaveformMeta {
    pub path: String,
    pub format: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub duration_secs: f64,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
    pub total_samples: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioWaveformBin {
    pub index: usize,
    pub start_sec: f64,
    pub end_sec: f64,
    pub left_peak: f64,
    pub right_peak: f64,
    pub left_rms: f64,
    pub right_rms: f64,
    pub diff_score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDiffRegion {
    pub start_sec: f64,
    pub end_sec: f64,
    pub peak_delta: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioWaveformCompareResult {
    pub left: AudioWaveformMeta,
    pub right: AudioWaveformMeta,
    pub correlation: f64,
    pub rms_delta_db: f64,
    pub identical: bool,
    pub bins: Vec<AudioWaveformBin>,
    pub diff_regions: Vec<AudioDiffRegion>,
}

/// Decoded mono normalized audio PCM stream (`[-1.0, 1.0]`).
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub format: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
    pub samples: Vec<f32>,
}

#[inline]
fn round2(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let r = (v * 100.0).round() / 100.0;
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

#[inline]
fn round4(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let r = (v * 10_000.0).round() / 10_000.0;
    if r == 0.0 {
        0.0
    } else {
        r
    }
}

#[inline]
fn amplitude_to_dbfs(amp: f64) -> f64 {
    if !amp.is_finite() || amp <= 1e-6 {
        SILENCE_DBFS
    } else {
        (20.0 * amp.log10()).clamp(SILENCE_DBFS, 0.0)
    }
}

#[inline]
fn read_u16_le(raw: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = raw.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(b))
}

#[inline]
fn read_u32_le(raw: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = raw.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

#[inline]
fn read_u16_be(raw: &[u8], off: usize) -> Option<u16> {
    let b: [u8; 2] = raw.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(b))
}

#[inline]
fn read_u32_be(raw: &[u8], off: usize) -> Option<u32> {
    let b: [u8; 4] = raw.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(b))
}

/// Decodes an 80-bit IEEE 754 extended-precision big-endian float (used by AIFF `COMM` sample rate).
pub fn decode_ieee_extended_80(bytes: &[u8; 10]) -> f64 {
    let sign = (bytes[0] & 0x80) != 0;
    let exp = ((u16::from(bytes[0] & 0x7F)) << 8) | u16::from(bytes[1]);
    let mantissa = u64::from_be_bytes([
        bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8], bytes[9],
    ]);
    if exp == 0 && mantissa == 0 {
        return 0.0;
    }
    if exp == 0x7FFF {
        return 0.0;
    }
    let val = (mantissa as f64) * 2.0_f64.powi(i32::from(exp) - 16_383 - 63);
    if sign {
        -val
    } else {
        val
    }
}

const KSDATAFORMAT_SUBTYPE_PCM: [u8; 16] = [
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: [u8; 16] = [
    0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

/// Decodes an uncompressed `RIFF`/`WAVE` audio byte stream (PCM 8/16/24/32-bit and IEEE 32/64-bit
/// float, including `WAVE_FORMAT_EXTENSIBLE`) into normalized mono `f32` samples.
pub fn decode_wav_bytes(raw: &[u8], display: &str) -> CoreResult<DecodedAudio> {
    if raw.len() < 12 || &raw[0..4] != b"RIFF" || &raw[8..12] != b"WAVE" {
        return Err(CoreError::ParseError(format!(
            "不是有效的 WAV 文件头 ({display})"
        )));
    }

    let mut fmt_tag: Option<u16> = None;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    let mut pos = 12usize;
    let mut chunks = 0usize;
    while pos.saturating_add(8) <= raw.len() && chunks < MAX_CHUNKS_WALK {
        chunks += 1;
        let id = &raw[pos..pos + 4];
        let size = read_u32_le(raw, pos + 4).unwrap_or(0) as usize;
        pos += 8;
        let end = pos.saturating_add(size).min(raw.len());
        let payload = &raw[pos..end];

        if id == b"fmt " {
            if payload.len() < 16 {
                return Err(CoreError::ParseError(format!(
                    "WAV fmt 块过短 ({display})"
                )));
            }
            let raw_tag = read_u16_le(payload, 0).unwrap_or(0);
            channels = read_u16_le(payload, 2).unwrap_or(0);
            sample_rate = read_u32_le(payload, 4).unwrap_or(0);
            bits_per_sample = read_u16_le(payload, 14).unwrap_or(0);

            if raw_tag == 0xFFFE && payload.len() >= 40 {
                let sub = &payload[24..40];
                if sub == KSDATAFORMAT_SUBTYPE_PCM {
                    fmt_tag = Some(1);
                } else if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                    fmt_tag = Some(3);
                } else {
                    fmt_tag = Some(raw_tag);
                }
            } else {
                fmt_tag = Some(raw_tag);
            }
        } else if id == b"data" {
            data_slice = Some(payload);
        }

        let pad = size & 1;
        pos = match end.checked_add(pad) {
            Some(next) if next > pos || size == 0 => next,
            _ => break,
        };
    }

    let tag = fmt_tag.ok_or_else(|| {
        CoreError::ParseError(format!("WAV 文件缺少 fmt 块 ({display})"))
    })?;
    let data = data_slice.ok_or_else(|| {
        CoreError::ParseError(format!("WAV 文件缺少 data 块 ({display})"))
    })?;
    if channels == 0 || channels > 64 {
        return Err(CoreError::ParseError(format!(
            "WAV 声道数无效 ({channels}, {display})"
        )));
    }
    if sample_rate == 0 || sample_rate > 768_000 {
        return Err(CoreError::ParseError(format!(
            "WAV 采样率无效 ({sample_rate}, {display})"
        )));
    }

    let bytes_per_sample = match (tag, bits_per_sample) {
        (1, 8) => 1usize,
        (1, 16) => 2usize,
        (1, 24) => 3usize,
        (1, 32) => 4usize,
        (3, 32) => 4usize,
        (3, 64) => 8usize,
        _ => {
            return Err(CoreError::Unsupported(format!(
                "WAV 暂不支持格式码 0x{tag:04X} / {bits_per_sample}-bit ({display})"
            )));
        }
    };

    let ch_usize = usize::from(channels);
    let frame_stride = bytes_per_sample.saturating_mul(ch_usize);
    if frame_stride == 0 {
        return Err(CoreError::ParseError(format!(
            "WAV 帧步长无效 ({display})"
        )));
    }

    let total_frames = (data.len() / frame_stride).min(MAX_DECODED_MONO_SAMPLES);
    let mut samples = Vec::with_capacity(total_frames);
    let inv_ch = 1.0_f32 / (ch_usize as f32);

    for frame_idx in 0..total_frames {
        let base = frame_idx * frame_stride;
        let mut sum = 0.0_f32;
        for ch in 0..ch_usize {
            let off = base + ch * bytes_per_sample;
            let s = match (tag, bits_per_sample) {
                // Standard WAV 8-bit PCM is unsigned [0..=255] centered at 128.
                (1, 8) => (f32::from(data[off]) - 128.0) / 128.0,
                (1, 16) => {
                    let v = i16::from_le_bytes([data[off], data[off + 1]]);
                    f32::from(v) / 32_768.0
                }
                (1, 24) => {
                    let v = i32::from_le_bytes([0, data[off], data[off + 1], data[off + 2]]) >> 8;
                    (v as f32) / 8_388_608.0
                }
                (1, 32) => {
                    let v = i32::from_le_bytes([
                        data[off],
                        data[off + 1],
                        data[off + 2],
                        data[off + 3],
                    ]);
                    ((v as f64) / 2_147_483_648.0) as f32
                }
                (3, 32) => {
                    let v = f32::from_le_bytes([
                        data[off],
                        data[off + 1],
                        data[off + 2],
                        data[off + 3],
                    ]);
                    if v.is_finite() {
                        v.clamp(-1.0, 1.0)
                    } else {
                        0.0
                    }
                }
                (3, 64) => {
                    let v = f64::from_le_bytes([
                        data[off],
                        data[off + 1],
                        data[off + 2],
                        data[off + 3],
                        data[off + 4],
                        data[off + 5],
                        data[off + 6],
                        data[off + 7],
                    ]);
                    if v.is_finite() {
                        (v.clamp(-1.0, 1.0)) as f32
                    } else {
                        0.0
                    }
                }
                _ => 0.0,
            };
            sum += s;
        }
        samples.push((sum * inv_ch).clamp(-1.0, 1.0));
    }

    Ok(DecodedAudio {
        format: "WAV".to_string(),
        sample_rate,
        channels,
        bits_per_sample,
        samples,
    })
}

/// Decodes an uncompressed `FORM`/`AIFF` (and uncompressed `FORM`/`AIFC` `NONE`) big-endian PCM
/// audio byte stream (8/16/24/32-bit signed) into normalized mono `f32` samples.
pub fn decode_aiff_bytes(raw: &[u8], display: &str) -> CoreResult<DecodedAudio> {
    if raw.len() < 12 || &raw[0..4] != b"FORM" {
        return Err(CoreError::ParseError(format!(
            "不是有效的 AIFF 文件头 ({display})"
        )));
    }
    let form_type = &raw[8..12];
    let is_aifc = if form_type == b"AIFF" {
        false
    } else if form_type == b"AIFC" {
        true
    } else {
        return Err(CoreError::ParseError(format!(
            "不支持的 FORM 容器类型 ({display})"
        )));
    };

    let mut channels: Option<u16> = None;
    let mut num_sample_frames: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut little_endian_pcm = false;
    let mut ssnd_slice: Option<&[u8]> = None;

    let mut pos = 12usize;
    let mut chunks = 0usize;
    while pos.saturating_add(8) <= raw.len() && chunks < MAX_CHUNKS_WALK {
        chunks += 1;
        let id = &raw[pos..pos + 4];
        let size = read_u32_be(raw, pos + 4).unwrap_or(0) as usize;
        pos += 8;
        let end = pos.saturating_add(size).min(raw.len());
        let payload = &raw[pos..end];

        if id == b"COMM" {
            if payload.len() < 18 {
                return Err(CoreError::ParseError(format!(
                    "AIFF COMM 块过短 ({display})"
                )));
            }
            channels = Some(read_u16_be(payload, 0).unwrap_or(0));
            num_sample_frames = read_u32_be(payload, 2).unwrap_or(0);
            bits_per_sample = read_u16_be(payload, 6).unwrap_or(0);
            let sr_bytes: [u8; 10] = payload[8..18].try_into().map_err(|_| {
                CoreError::ParseError(format!("AIFF 采样率字段无效 ({display})"))
            })?;
            let sr_f = decode_ieee_extended_80(&sr_bytes);
            if !sr_f.is_finite() || sr_f < 1.0 || sr_f > 768_000.0 {
                return Err(CoreError::ParseError(format!(
                    "AIFF 采样率无效 ({sr_f}, {display})"
                )));
            }
            sample_rate = sr_f.round() as u32;

            if is_aifc && payload.len() >= 22 {
                let comp = &payload[18..22];
                if comp == b"NONE" || comp == b"twos" {
                    little_endian_pcm = false;
                } else if comp == b"sowt" {
                    little_endian_pcm = true;
                } else {
                    return Err(CoreError::Unsupported(format!(
                        "AIFC 暂不支持压缩编码 ({display})"
                    )));
                }
            }
        } else if id == b"SSND" {
            if payload.len() < 8 {
                return Err(CoreError::ParseError(format!(
                    "AIFF SSND 块过短 ({display})"
                )));
            }
            let ssnd_offset = read_u32_be(payload, 0).unwrap_or(0) as usize;
            let data_start = 8usize.saturating_add(ssnd_offset);
            if data_start > payload.len() {
                return Err(CoreError::ParseError(format!(
                    "AIFF SSND 偏移越界 ({display})"
                )));
            }
            ssnd_slice = Some(&payload[data_start..]);
        }

        let pad = size & 1;
        pos = match end.checked_add(pad) {
            Some(next) if next > pos || size == 0 => next,
            _ => break,
        };
    }

    let ch = channels.ok_or_else(|| {
        CoreError::ParseError(format!("AIFF 文件缺少 COMM 块 ({display})"))
    })?;
    if ch == 0 || ch > 64 {
        return Err(CoreError::ParseError(format!(
            "AIFF 声道数无效 ({ch}, {display})"
        )));
    }
    let bytes_per_sample = match bits_per_sample {
        8 => 1usize,
        16 => 2usize,
        24 => 3usize,
        32 => 4usize,
        _ => {
            return Err(CoreError::Unsupported(format!(
                "AIFF 暂不支持 {bits_per_sample}-bit PCM ({display})"
            )));
        }
    };

    let data = ssnd_slice.unwrap_or(&[]);
    let ch_usize = usize::from(ch);
    let frame_stride = bytes_per_sample.saturating_mul(ch_usize);
    let avail_frames = data.len().checked_div(frame_stride).unwrap_or(0);
    let declared_frames = if num_sample_frames > 0 {
        (num_sample_frames as usize).min(avail_frames)
    } else {
        avail_frames
    };
    let total_frames = declared_frames.min(MAX_DECODED_MONO_SAMPLES);
    let mut samples = Vec::with_capacity(total_frames);
    let inv_ch = 1.0_f32 / (ch_usize as f32);

    for frame_idx in 0..total_frames {
        let base = frame_idx * frame_stride;
        let mut sum = 0.0_f32;
        for c in 0..ch_usize {
            let off = base + c * bytes_per_sample;
            let s = match bits_per_sample {
                // Standard AIFF 8-bit PCM is signed two's complement [-128..=127].
                8 => f32::from(data[off] as i8) / 128.0,
                16 => {
                    let v = if little_endian_pcm {
                        i16::from_le_bytes([data[off], data[off + 1]])
                    } else {
                        i16::from_be_bytes([data[off], data[off + 1]])
                    };
                    f32::from(v) / 32_768.0
                }
                24 => {
                    let v = if little_endian_pcm {
                        i32::from_le_bytes([0, data[off], data[off + 1], data[off + 2]]) >> 8
                    } else {
                        i32::from_be_bytes([data[off], data[off + 1], data[off + 2], 0]) >> 8
                    };
                    (v as f32) / 8_388_608.0
                }
                32 => {
                    let v = if little_endian_pcm {
                        i32::from_le_bytes([
                            data[off],
                            data[off + 1],
                            data[off + 2],
                            data[off + 3],
                        ])
                    } else {
                        i32::from_be_bytes([
                            data[off],
                            data[off + 1],
                            data[off + 2],
                            data[off + 3],
                        ])
                    };
                    ((v as f64) / 2_147_483_648.0) as f32
                }
                _ => 0.0,
            };
            sum += s;
        }
        samples.push((sum * inv_ch).clamp(-1.0, 1.0));
    }

    Ok(DecodedAudio {
        format: if is_aifc { "AIFC" } else { "AIFF" }.to_string(),
        sample_rate,
        channels: ch,
        bits_per_sample,
        samples,
    })
}

fn is_ffmpeg_audio_ext(ext_lower: &str) -> bool {
    matches!(ext_lower, "mp3" | "flac" | "m4a" | "ogg" | "aac" | "opus")
}

fn sanitize_path_arg(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.starts_with('-') {
        PathBuf::from(".").join(path)
    } else {
        path.to_path_buf()
    }
}

fn decode_via_ffmpeg_fallback(path: &Path, format_label: &str, display: &str) -> CoreResult<DecodedAudio> {
    let safe_path = sanitize_path_arg(path);
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(&safe_path)
        .args(["-f", "f32le", "-ac", "1", "-ar", "16000", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(CoreError::Unsupported(format!(
                "当前系统未检测到 ffmpeg，压缩音频格式 ({format_label}) 波形解码需要安装 ffmpeg ({display})"
            )));
        }
        Err(e) => {
            return Err(CoreError::ParseError(format!(
                "启动音频解码器失败 ({display}): {e}"
            )));
        }
    };

    let mut stdout = child.stdout.take().ok_or_else(|| {
        let _ = child.kill();
        let _ = child.wait();
        CoreError::Internal(format!("无法捕获音频解码输出流 ({display})"))
    })?;

    let cap_reached = Arc::new(AtomicBool::new(false));
    let cap_flag = Arc::clone(&cap_reached);
    let reader_handle = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut buf = Vec::with_capacity(64 * 1024);
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = stdout.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            let remaining = FFMPEG_MAX_STDOUT_BYTES.saturating_sub(buf.len());
            if n <= remaining {
                buf.extend_from_slice(&chunk[..n]);
            } else {
                if remaining > 0 {
                    buf.extend_from_slice(&chunk[..remaining]);
                }
                cap_flag.store(true, Ordering::Release);
                break;
            }
        }
        Ok(buf)
    });

    let deadline = Instant::now() + Duration::from_secs(FFMPEG_TIMEOUT_SECS);
    let mut sleep_ms = 5u64;
    let mut timed_out = false;
    let mut exit_success = false;

    loop {
        if cap_reached.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            exit_success = true;
            break;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_success = status.success();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                std::thread::sleep(Duration::from_millis(sleep_ms));
                sleep_ms = (sleep_ms + 5).min(40);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }

    let raw_bytes = reader_handle
        .join()
        .map_err(|_| CoreError::Internal(format!("音频解码读取线程异常 ({display})")))?
        .map_err(CoreError::Io)?;

    if timed_out {
        return Err(CoreError::ParseError(format!(
            "音频波形解码超时 (> {FFMPEG_TIMEOUT_SECS}s) ({display})"
        )));
    }
    if !exit_success && !cap_reached.load(Ordering::Acquire) {
        return Err(CoreError::ParseError(format!(
            "无法解码音频文件 ({format_label}, {display})"
        )));
    }

    let usable = raw_bytes.len() & !3usize;
    let sample_count = usable / 4;
    let mut samples = Vec::with_capacity(sample_count);
    for &frame in raw_bytes[..usable].as_chunks::<4>().0 {
        let v = f32::from_le_bytes(frame);
        samples.push(if v.is_finite() {
            v.clamp(-1.0, 1.0)
        } else {
            0.0
        });
    }

    Ok(DecodedAudio {
        format: format_label.to_string(),
        sample_rate: FFMPEG_TARGET_SAMPLE_RATE,
        channels: 1,
        bits_per_sample: 32,
        samples,
    })
}

fn read_audio_file_bounded(path: &Path) -> CoreResult<Vec<u8>> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_AUDIO_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过音频波形对比大小上限 128 MB",
            path.display()
        )));
    }
    let file = std::fs::File::open(path)?;
    let mut raw = Vec::with_capacity((meta.len() as usize).min(4 * 1024 * 1024));
    file.take(MAX_AUDIO_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_AUDIO_FILE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "{} 超过音频波形对比大小上限 128 MB",
            path.display()
        )));
    }
    Ok(raw)
}

fn decode_audio_path(path: &Path) -> CoreResult<DecodedAudio> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let display = clean_display_path(path);
    let ext_lower = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    // Fast path for compressed formats routed directly to optional bounded ffmpeg fallback.
    if is_ffmpeg_audio_ext(&ext_lower) {
        let meta = std::fs::metadata(path)?;
        if meta.len() > MAX_AUDIO_FILE_BYTES {
            return Err(CoreError::FileTooLarge(format!(
                "{display} 超过音频波形对比大小上限 128 MB"
            )));
        }
        return decode_via_ffmpeg_fallback(path, &ext_lower.to_ascii_uppercase(), &display);
    }

    let raw = read_audio_file_bounded(path)?;
    if raw.len() >= 12 && &raw[0..4] == b"RIFF" && &raw[8..12] == b"WAVE" {
        match decode_wav_bytes(&raw, &display) {
            Ok(decoded) => return Ok(decoded),
            Err(CoreError::Unsupported(_)) => {
                // Compressed WAV (e.g. ADPCM / mu-law) falls back to ffmpeg if available.
                return decode_via_ffmpeg_fallback(path, "WAV", &display);
            }
            Err(e) => return Err(e),
        }
    }
    if raw.len() >= 12 && &raw[0..4] == b"FORM" && (&raw[8..12] == b"AIFF" || &raw[8..12] == b"AIFC")
    {
        match decode_aiff_bytes(&raw, &display) {
            Ok(decoded) => return Ok(decoded),
            Err(CoreError::Unsupported(_)) => {
                return decode_via_ffmpeg_fallback(path, "AIFF", &display);
            }
            Err(e) => return Err(e),
        }
    }

    // Header sniff for extensionless / misnamed compressed audio streams.
    if raw.len() >= 4 && &raw[0..4] == b"fLaC" {
        return decode_via_ffmpeg_fallback(path, "FLAC", &display);
    }
    if raw.len() >= 4 && &raw[0..4] == b"OggS" {
        return decode_via_ffmpeg_fallback(path, "OGG", &display);
    }
    if raw.len() >= 12 && &raw[4..8] == b"ftyp" {
        return decode_via_ffmpeg_fallback(path, "M4A", &display);
    }
    if raw.len() >= 3 && (&raw[0..3] == b"ID3" || (raw[0] == 0xFF && (raw[1] & 0xE0) == 0xE0)) {
        return decode_via_ffmpeg_fallback(path, "MP3", &display);
    }

    Err(CoreError::Unsupported(format!(
        "不支持的音频文件格式 ({display})，内置支持 WAV / AIFF，安装 ffmpeg 后支持 MP3 / FLAC / M4A / OGG / AAC / OPUS"
    )))
}

fn build_waveform_meta(path_display: String, audio: &DecodedAudio) -> AudioWaveformMeta {
    let total_samples = audio.samples.len() as u64;
    let duration_secs = if audio.sample_rate > 0 {
        round4(total_samples as f64 / f64::from(audio.sample_rate))
    } else {
        0.0
    };
    let mut peak = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    for &s in &audio.samples {
        let v = f64::from(s);
        let a = v.abs();
        if a > peak {
            peak = a;
        }
        sum_sq += v * v;
    }
    let rms = if audio.samples.is_empty() {
        0.0
    } else {
        (sum_sq / (audio.samples.len() as f64)).sqrt()
    };

    AudioWaveformMeta {
        path: path_display,
        format: audio.format.clone(),
        sample_rate: audio.sample_rate,
        channels: audio.channels,
        bits_per_sample: audio.bits_per_sample,
        duration_secs,
        peak_dbfs: round2(amplitude_to_dbfs(peak)),
        rms_dbfs: round2(amplitude_to_dbfs(rms)),
        total_samples,
    }
}

#[inline]
fn sample_at_time(samples: &[f32], sample_rate: u32, t: f64) -> f64 {
    if samples.is_empty() || sample_rate == 0 || t < 0.0 {
        return 0.0;
    }
    let pos = t * f64::from(sample_rate);
    let idx = pos.floor() as usize;
    if idx >= samples.len() {
        return 0.0;
    }
    let s0 = f64::from(samples[idx]);
    if idx + 1 < samples.len() {
        let frac = pos - (idx as f64);
        let s1 = f64::from(samples[idx + 1]);
        s0 + (s1 - s0) * frac
    } else {
        s0
    }
}

fn bin_envelope(samples: &[f32], sr: u32, start_sec: f64, end_sec: f64, is_last: bool) -> (f64, f64) {
    if samples.is_empty() || sr == 0 || end_sec <= start_sec {
        return (0.0, 0.0);
    }
    let sr_f = f64::from(sr);
    let s0 = ((start_sec * sr_f).floor() as usize).min(samples.len());
    let mut s1 = ((end_sec * sr_f).ceil() as usize).min(samples.len());
    if is_last && end_sec * sr_f >= (samples.len() as f64) - 0.5 {
        s1 = samples.len();
    }
    if s0 >= s1 {
        return (0.0, 0.0);
    }
    let mut peak = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    for &s in &samples[s0..s1] {
        let v = f64::from(s);
        let a = v.abs();
        if a > peak {
            peak = a;
        }
        sum_sq += v * v;
    }
    let rms = (sum_sq / ((s1 - s0) as f64)).sqrt();
    (peak, rms)
}

fn pearson_non_negative(xs: &[f64], ys: &[f64]) -> Option<f64> {
    let n = xs.len().min(ys.len());
    if n < 2 {
        return None;
    }
    let n_f = n as f64;
    let mean_x = xs[..n].iter().sum::<f64>() / n_f;
    let mean_y = ys[..n].iter().sum::<f64>() / n_f;
    let mut cov = 0.0_f64;
    let mut var_x = 0.0_f64;
    let mut var_y = 0.0_f64;
    for i in 0..n {
        let dx = xs[i] - mean_x;
        let dy = ys[i] - mean_y;
        cov += dx * dy;
        var_x += dx * dx;
        var_y += dy * dy;
    }
    if var_x <= 1e-12 || var_y <= 1e-12 {
        return None;
    }
    let denom = (var_x * var_y).sqrt();
    if denom <= 1e-12 {
        return None;
    }
    Some((cov / denom).clamp(0.0, 1.0))
}

/// Core waveform comparison operating directly on two already-decoded audio streams.
pub fn compare_decoded_audio(
    left_path_display: String,
    left: &DecodedAudio,
    right_path_display: String,
    right: &DecodedAudio,
    num_bins: usize,
) -> AudioWaveformCompareResult {
    let bins_count = if num_bins == 0 {
        DEFAULT_WAVEFORM_BINS
    } else {
        num_bins.clamp(MIN_WAVEFORM_BINS, MAX_WAVEFORM_BINS)
    };

    let left_meta = build_waveform_meta(left_path_display, left);
    let right_meta = build_waveform_meta(right_path_display, right);

    let left_dur = if left.sample_rate > 0 {
        left.samples.len() as f64 / f64::from(left.sample_rate)
    } else {
        0.0
    };
    let right_dur = if right.sample_rate > 0 {
        right.samples.len() as f64 / f64::from(right.sample_rate)
    } else {
        0.0
    };
    let total_duration = left_dur.max(right_dur);

    let same_sr = left.sample_rate > 0 && left.sample_rate == right.sample_rate;
    let ref_sr = left.sample_rate.max(right.sample_rate).max(1);
    let total_ref_samples = if same_sr {
        left.samples.len().max(right.samples.len())
    } else {
        ((total_duration * f64::from(ref_sr)).ceil() as usize).min(MAX_DECODED_MONO_SAMPLES)
    };
    // Stride keeps sample-level evaluation fast even on multi-minute high-rate audio.
    let eval_stride = (total_ref_samples / 2_000_000).max(1);

    let mut bins = Vec::with_capacity(bins_count);
    let mut left_rms_env = Vec::with_capacity(bins_count);
    let mut right_rms_env = Vec::with_capacity(bins_count);

    // Accumulators for global time-aligned sample Pearson correlation.
    let mut sum_l = 0.0_f64;
    let mut sum_r = 0.0_f64;
    let mut sum_ll = 0.0_f64;
    let mut sum_rr = 0.0_f64;
    let mut sum_lr = 0.0_f64;
    let mut corr_n = 0u64;

    for i in 0..bins_count {
        let start_sec = total_duration * (i as f64) / (bins_count as f64);
        let end_sec = total_duration * ((i + 1) as f64) / (bins_count as f64);
        let is_last = i + 1 == bins_count;

        let (left_peak, left_rms) =
            bin_envelope(&left.samples, left.sample_rate, start_sec, end_sec, is_last);
        let (right_peak, right_rms) =
            bin_envelope(&right.samples, right.sample_rate, start_sec, end_sec, is_last);

        let env_delta = (left_peak - right_peak)
            .abs()
            .max((left_rms - right_rms).abs());

        // Compute time-aligned waveform RMS diff & accumulate sample correlation inside this bin.
        let mut bin_diff_sq = 0.0_f64;
        let mut bin_eval_n = 0u64;
        if total_ref_samples > 0 && end_sec > start_sec {
            let k0 = ((start_sec * f64::from(ref_sr)).floor() as usize).min(total_ref_samples);
            let mut k1 = ((end_sec * f64::from(ref_sr)).ceil() as usize).min(total_ref_samples);
            if is_last {
                k1 = total_ref_samples;
            }
            let mut k = k0;
            while k < k1 {
                let (lv, rv) = if same_sr {
                    (
                        left.samples.get(k).copied().map(f64::from).unwrap_or(0.0),
                        right.samples.get(k).copied().map(f64::from).unwrap_or(0.0),
                    )
                } else {
                    let t = (k as f64) / f64::from(ref_sr);
                    (
                        sample_at_time(&left.samples, left.sample_rate, t),
                        sample_at_time(&right.samples, right.sample_rate, t),
                    )
                };
                let d = lv - rv;
                bin_diff_sq += d * d;
                bin_eval_n += 1;

                sum_l += lv;
                sum_r += rv;
                sum_ll += lv * lv;
                sum_rr += rv * rv;
                sum_lr += lv * rv;
                corr_n += 1;

                k += eval_stride;
            }
        }

        let wave_rms_diff = if bin_eval_n > 0 {
            (bin_diff_sq / (bin_eval_n as f64)).sqrt()
        } else {
            0.0
        };
        let wave_delta = (wave_rms_diff / std::f64::consts::SQRT_2).clamp(0.0, 1.0);
        let diff_score = round4(env_delta.max(wave_delta).clamp(0.0, 1.0));

        left_rms_env.push(left_rms);
        right_rms_env.push(right_rms);
        bins.push(AudioWaveformBin {
            index: i,
            start_sec: round4(start_sec),
            end_sec: round4(end_sec),
            left_peak: round4(left_peak),
            right_peak: round4(right_peak),
            left_rms: round4(left_rms),
            right_rms: round4(right_rms),
            diff_score,
        });
    }

    // Waveform sample Pearson correlation in [0.0, 1.0].
    let wave_corr = if corr_n == 0 {
        1.0
    } else {
        let nf = corr_n as f64;
        let mean_l = sum_l / nf;
        let mean_r = sum_r / nf;
        let var_l = (sum_ll / nf - mean_l * mean_l).max(0.0);
        let var_r = (sum_rr / nf - mean_r * mean_r).max(0.0);
        if var_l <= 1e-12 && var_r <= 1e-12 {
            if (mean_l - mean_r).abs() <= 1e-5 {
                1.0
            } else {
                0.0
            }
        } else if var_l <= 1e-12 || var_r <= 1e-12 {
            0.0
        } else {
            let cov = sum_lr / nf - mean_l * mean_r;
            let denom = (var_l * var_r).sqrt();
            if denom > 1e-12 {
                (cov / denom).clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
    };

    // Combine with envelope Pearson correlation when both envelopes carry real variation.
    let correlation = round4(match pearson_non_negative(&left_rms_env, &right_rms_env) {
        Some(env_corr) => wave_corr.min(env_corr).clamp(0.0, 1.0),
        None => wave_corr.clamp(0.0, 1.0),
    });

    let rms_delta_db = round2(right_meta.rms_dbfs - left_meta.rms_dbfs);

    // Merge contiguous bins whose `diff_score > DIFF_SCORE_THRESHOLD` into time regions.
    let mut diff_regions: Vec<AudioDiffRegion> = Vec::new();
    let mut open_region: Option<AudioDiffRegion> = None;
    let mut max_bin_diff = 0.0_f64;

    for bin in &bins {
        if bin.diff_score > max_bin_diff {
            max_bin_diff = bin.diff_score;
        }
        if bin.diff_score > DIFF_SCORE_THRESHOLD {
            match open_region.as_mut() {
                Some(reg) => {
                    reg.end_sec = bin.end_sec;
                    if bin.diff_score > reg.peak_delta {
                        reg.peak_delta = bin.diff_score;
                    }
                }
                None => {
                    open_region = Some(AudioDiffRegion {
                        start_sec: bin.start_sec,
                        end_sec: bin.end_sec,
                        peak_delta: bin.diff_score,
                    });
                }
            }
        } else if let Some(reg) = open_region.take() {
            diff_regions.push(reg);
        }
    }
    if let Some(reg) = open_region.take() {
        diff_regions.push(reg);
    }

    let duration_match = (left_dur - right_dur).abs() <= 1e-3;
    let identical = duration_match
        && diff_regions.is_empty()
        && max_bin_diff <= DIFF_SCORE_THRESHOLD
        && rms_delta_db.abs() < 0.05
        && correlation >= 0.995;

    AudioWaveformCompareResult {
        left: left_meta,
        right: right_meta,
        correlation,
        rms_delta_db,
        identical,
        bins,
        diff_regions,
    }
}

/// Compares two audio files' waveforms and loudness envelopes across `num_bins` time buckets
/// (`num_bins == 0` uses [`DEFAULT_WAVEFORM_BINS`] = 160; otherwise clamped to `32..=512`).
pub fn compare_audio_waveforms(
    left_path: &str,
    right_path: &str,
    num_bins: usize,
) -> CoreResult<AudioWaveformCompareResult> {
    let lp = Path::new(left_path);
    let rp = Path::new(right_path);
    validate_path(lp)?;
    validate_path(rp)?;

    let (left_res, right_res) = rayon::join(|| decode_audio_path(lp), || decode_audio_path(rp));
    let left = left_res?;
    let right = right_res?;

    Ok(compare_decoded_audio(
        clean_display_path(lp),
        &left,
        clean_display_path(rp),
        &right,
        num_bins,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cleardiff_audio_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn encode_ieee_extended_80(sample_rate: u32) -> [u8; 10] {
        if sample_rate == 0 {
            return [0u8; 10];
        }
        let leading_zeros = sample_rate.leading_zeros();
        let highest_bit = 31 - leading_zeros;
        let exp: u16 = 16_383 + (highest_bit as u16);
        let shift = 63 - highest_bit;
        let mantissa: u64 = u64::from(sample_rate) << shift;
        let mb = mantissa.to_be_bytes();
        [
            (exp >> 8) as u8,
            (exp & 0xFF) as u8,
            mb[0],
            mb[1],
            mb[2],
            mb[3],
            mb[4],
            mb[5],
            mb[6],
            mb[7],
        ]
    }

    fn generate_sine(
        sample_rate: u32,
        duration_secs: f64,
        freq_hz: f64,
        amplitude: f64,
        phase_rad: f64,
    ) -> Vec<f32> {
        let count = (f64::from(sample_rate) * duration_secs).round() as usize;
        (0..count)
            .map(|i| {
                let t = (i as f64) / f64::from(sample_rate);
                (amplitude * (2.0 * PI * freq_hz * t + phase_rad).sin()) as f32
            })
            .collect()
    }

    fn build_wav(
        sample_rate: u32,
        channels: u16,
        fmt_tag: u16,
        bits_per_sample: u16,
        mono_samples: &[f32],
    ) -> Vec<u8> {
        let bytes_per_sample = usize::from(bits_per_sample / 8);
        let mut data = Vec::with_capacity(mono_samples.len() * usize::from(channels) * bytes_per_sample);
        for &s in mono_samples {
            let clamped = s.clamp(-1.0, 1.0);
            for _ in 0..channels {
                match (fmt_tag, bits_per_sample) {
                    (1, 8) => {
                        let u = ((clamped * 127.0).round() as i32 + 128).clamp(0, 255) as u8;
                        data.push(u);
                    }
                    (1, 16) => {
                        let v = (clamped * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16;
                        data.extend_from_slice(&v.to_le_bytes());
                    }
                    (1, 24) => {
                        let v =
                            (f64::from(clamped) * 8_388_607.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
                        let b = v.to_le_bytes();
                        data.extend_from_slice(&b[0..3]);
                    }
                    (1, 32) => {
                        let v = (f64::from(clamped) * 2_147_483_647.0)
                            .round()
                            .clamp(-2_147_483_648.0, 2_147_483_647.0)
                            as i32;
                        data.extend_from_slice(&v.to_le_bytes());
                    }
                    (3, 32) => {
                        data.extend_from_slice(&clamped.to_le_bytes());
                    }
                    _ => unreachable!(),
                }
            }
        }
        let block_align = channels * (bits_per_sample / 8);
        let byte_rate = sample_rate * u32::from(block_align);
        let riff_size = (4 + 8 + 16 + 8 + data.len() + (data.len() & 1)) as u32;

        let mut out = Vec::with_capacity(44 + data.len() + 1);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&fmt_tag.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits_per_sample.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        if data.len() & 1 == 1 {
            out.push(0);
        }
        out
    }

    fn build_aiff(
        sample_rate: u32,
        channels: u16,
        bits_per_sample: u16,
        mono_samples: &[f32],
        ssnd_prefix_bytes: usize,
    ) -> Vec<u8> {
        let bytes_per_sample = usize::from(bits_per_sample / 8);
        let mut pcm = vec![0u8; ssnd_prefix_bytes];
        pcm.reserve(mono_samples.len() * usize::from(channels) * bytes_per_sample);
        for &s in mono_samples {
            let clamped = s.clamp(-1.0, 1.0);
            for _ in 0..channels {
                match bits_per_sample {
                    8 => {
                        let v = (clamped * 127.0).round().clamp(-128.0, 127.0) as i8;
                        pcm.push(v as u8);
                    }
                    16 => {
                        let v = (clamped * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16;
                        pcm.extend_from_slice(&v.to_be_bytes());
                    }
                    24 => {
                        let v =
                            (f64::from(clamped) * 8_388_607.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32;
                        let b = v.to_be_bytes();
                        pcm.extend_from_slice(&b[1..4]);
                    }
                    _ => unreachable!(),
                }
            }
        }
        let ssnd_size = (8 + pcm.len()) as u32;
        let form_size = (4 + 8 + 18 + 8 + ssnd_size as usize + (pcm.len() & 1)) as u32;

        let mut out = Vec::with_capacity(54 + pcm.len() + 1);
        out.extend_from_slice(b"FORM");
        out.extend_from_slice(&form_size.to_be_bytes());
        out.extend_from_slice(b"AIFF");
        out.extend_from_slice(b"COMM");
        out.extend_from_slice(&18u32.to_be_bytes());
        out.extend_from_slice(&channels.to_be_bytes());
        out.extend_from_slice(&(mono_samples.len() as u32).to_be_bytes());
        out.extend_from_slice(&bits_per_sample.to_be_bytes());
        out.extend_from_slice(&encode_ieee_extended_80(sample_rate));
        out.extend_from_slice(b"SSND");
        out.extend_from_slice(&ssnd_size.to_be_bytes());
        out.extend_from_slice(&(ssnd_prefix_bytes as u32).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&pcm);
        if pcm.len() & 1 == 1 {
            out.push(0);
        }
        out
    }

    #[test]
    fn decodes_wav_pcm_8_16_24_32_and_ieee_float_accurately() {
        let sine = generate_sine(16_000, 0.25, 440.0, 0.8, 0.0);
        let cases = [
            (1u16, 8u16, 1u16, 0.02_f32),
            (1u16, 16u16, 1u16, 0.001_f32),
            (1u16, 24u16, 2u16, 0.0002_f32),
            (1u16, 32u16, 1u16, 0.0001_f32),
            (3u16, 32u16, 2u16, 0.0001_f32),
        ];

        for (tag, bps, ch, tol) in cases {
            let raw = build_wav(16_000, ch, tag, bps, &sine);
            let decoded = decode_wav_bytes(&raw, "test.wav").unwrap();
            assert_eq!(decoded.format, "WAV");
            assert_eq!(decoded.sample_rate, 16_000);
            assert_eq!(decoded.channels, ch);
            assert_eq!(decoded.bits_per_sample, bps);
            assert_eq!(decoded.samples.len(), sine.len());
            let max_err = decoded
                .samples
                .iter()
                .zip(&sine)
                .fold(0.0_f32, |m, (&a, &b)| m.max((a - b).abs()));
            assert!(
                max_err <= tol,
                "WAV fmt={tag} {bps}-bit {ch}ch max_err={max_err} exceeded tol={tol}"
            );
        }
    }

    #[test]
    fn decodes_aiff_pcm_8_16_24_and_extended_sample_rates() {
        for &rate in &[8_000u32, 16_000, 22_050, 44_100, 48_000, 96_000] {
            let enc = encode_ieee_extended_80(rate);
            let dec = decode_ieee_extended_80(&enc);
            assert!(
                (dec - f64::from(rate)).abs() < 0.01,
                "extended80 roundtrip failed for {rate}: got {dec}"
            );
        }

        let sine = generate_sine(16_000, 0.25, 440.0, 0.75, 0.0);
        for &(bps, ch, ssnd_off, tol) in &[
            (8u16, 1u16, 0usize, 0.02_f32),
            (16u16, 2u16, 0usize, 0.001_f32),
            (24u16, 1u16, 4usize, 0.0002_f32),
        ] {
            let raw = build_aiff(16_000, ch, bps, &sine, ssnd_off);
            let decoded = decode_aiff_bytes(&raw, "test.aiff").unwrap();
            assert_eq!(decoded.format, "AIFF");
            assert_eq!(decoded.sample_rate, 16_000);
            assert_eq!(decoded.channels, ch);
            assert_eq!(decoded.bits_per_sample, bps);
            assert_eq!(decoded.samples.len(), sine.len());
            let max_err = decoded
                .samples
                .iter()
                .zip(&sine)
                .fold(0.0_f32, |m, (&a, &b)| m.max((a - b).abs()));
            assert!(
                max_err <= tol,
                "AIFF {bps}-bit {ch}ch max_err={max_err} exceeded tol={tol}"
            );
        }
    }

    #[test]
    fn compares_synthetic_sine_wav_and_aiff_identical_amplitude_phase_and_frequency() {
        let tmp = tmp_dir("sine_cmp");
        let sr = 16_000u32;
        let base = generate_sine(sr, 1.0, 440.0, 0.8, 0.0);
        let quieter = generate_sine(sr, 1.0, 440.0, 0.4, 0.0); // -6.02 dB
        let phase_shifted = generate_sine(sr, 1.0, 440.0, 0.8, PI); // 180° inverted
        let freq_altered = generate_sine(sr, 1.0, 880.0, 0.8, 0.0); // 1 octave higher

        let p_base_wav = tmp.join("base.wav");
        let p_base_aiff = tmp.join("base.aiff");
        let p_quiet_wav = tmp.join("quiet.wav");
        let p_phase_wav = tmp.join("phase.wav");
        let p_freq_aiff = tmp.join("freq.aiff");

        std::fs::write(&p_base_wav, build_wav(sr, 1, 1, 16, &base)).unwrap();
        std::fs::write(&p_base_aiff, build_aiff(sr, 1, 24, &base, 0)).unwrap();
        std::fs::write(&p_quiet_wav, build_wav(sr, 1, 1, 16, &quieter)).unwrap();
        std::fs::write(&p_phase_wav, build_wav(sr, 1, 3, 32, &phase_shifted)).unwrap();
        std::fs::write(&p_freq_aiff, build_aiff(sr, 2, 16, &freq_altered, 0)).unwrap();

        // 1. Identical WAV vs WAV (also tests num_bins = 0 -> default 160)
        let same = compare_audio_waveforms(
            p_base_wav.to_str().unwrap(),
            p_base_wav.to_str().unwrap(),
            0,
        )
        .unwrap();
        assert!(same.identical);
        assert_eq!(same.bins.len(), DEFAULT_WAVEFORM_BINS);
        assert!(same.diff_regions.is_empty());
        assert_eq!(same.rms_delta_db, 0.0);
        assert!(same.correlation >= 0.9999);
        assert_eq!(same.left.sample_rate, sr);
        assert_eq!(same.left.duration_secs, 1.0);
        assert_eq!(same.left.total_samples, 16_000);
        // 0.8 peak -> -1.94 dBFS, 0.8/sqrt(2) RMS -> -4.95 dBFS
        assert!((same.left.peak_dbfs - (-1.94)).abs() < 0.05);
        assert!((same.left.rms_dbfs - (-4.95)).abs() < 0.05);

        // 2. Identical cross-format WAV (16-bit) vs AIFF (24-bit)
        let cross_fmt = compare_audio_waveforms(
            p_base_wav.to_str().unwrap(),
            p_base_aiff.to_str().unwrap(),
            128,
        )
        .unwrap();
        assert_eq!(cross_fmt.left.format, "WAV");
        assert_eq!(cross_fmt.right.format, "AIFF");
        assert_eq!(cross_fmt.bins.len(), 128);
        assert!(cross_fmt.identical);
        assert!(cross_fmt.correlation >= 0.9999);
        assert!(cross_fmt.diff_regions.is_empty());

        // 3. Amplitude-altered (-6.02 dB): not identical, ~ -6.02 dB RMS delta, full diff region
        let amp_diff = compare_audio_waveforms(
            p_base_wav.to_str().unwrap(),
            p_quiet_wav.to_str().unwrap(),
            64,
        )
        .unwrap();
        assert!(!amp_diff.identical);
        assert!(
            (amp_diff.rms_delta_db - (-6.02)).abs() < 0.1,
            "expected ~ -6.02 dB delta, got {}",
            amp_diff.rms_delta_db
        );
        assert_eq!(amp_diff.diff_regions.len(), 1);
        assert!(amp_diff.diff_regions[0].peak_delta > 0.35);

        // 4. Phase-altered (180° inverted): same loudness (0 dB delta), yet low correlation & non-identical!
        let phase_diff = compare_audio_waveforms(
            p_base_wav.to_str().unwrap(),
            p_phase_wav.to_str().unwrap(),
            64,
        )
        .unwrap();
        assert!(!phase_diff.identical);
        assert!(phase_diff.rms_delta_db.abs() < 0.05);
        assert!(
            phase_diff.correlation < 0.05,
            "expected near-zero correlation for inverted phase, got {}",
            phase_diff.correlation
        );
        assert!(!phase_diff.diff_regions.is_empty());
        assert!(phase_diff.diff_regions[0].peak_delta > 0.7);

        // 5. Frequency-altered (440 Hz WAV vs 880 Hz AIFF): low correlation & non-identical!
        let freq_diff = compare_audio_waveforms(
            p_base_wav.to_str().unwrap(),
            p_freq_aiff.to_str().unwrap(),
            64,
        )
        .unwrap();
        assert!(!freq_diff.identical);
        assert!(freq_diff.rms_delta_db.abs() < 0.05);
        assert!(
            freq_diff.correlation < 0.05,
            "expected near-zero correlation for 440Hz vs 880Hz, got {}",
            freq_diff.correlation
        );
        assert!(!freq_diff.diff_regions.is_empty());

        // 6. Verify camelCase JSON round-trip succeeds with all finite values
        let json = serde_json::to_string(&amp_diff).unwrap();
        assert!(json.contains("\"sampleRate\""));
        assert!(json.contains("\"rmsDeltaDb\""));
        assert!(json.contains("\"diffRegions\""));
        assert!(json.contains("\"peakDbfs\""));
        let parsed: AudioWaveformCompareResult = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, amp_diff);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn localized_audio_edit_isolates_diff_region_and_clamps_num_bins() {
        let tmp = tmp_dir("localized");
        let sr = 16_000u32;
        let base = generate_sine(sr, 1.0, 440.0, 0.5, 0.0);
        let mut edited = base.clone();
        // Amplify only the middle quarter [0.25s..0.50s]
        for s in &mut edited[4_000..8_000] {
            *s = (*s * 1.8).clamp(-1.0, 1.0);
        }

        let p_a = tmp.join("a.wav");
        let p_b = tmp.join("b.wav");
        std::fs::write(&p_a, build_wav(sr, 1, 1, 16, &base)).unwrap();
        std::fs::write(&p_b, build_wav(sr, 1, 1, 16, &edited)).unwrap();

        let res = compare_audio_waveforms(p_a.to_str().unwrap(), p_b.to_str().unwrap(), 80).unwrap();
        assert!(!res.identical);
        assert_eq!(res.bins.len(), 80);
        assert_eq!(res.diff_regions.len(), 1);
        let reg = &res.diff_regions[0];
        assert!(
            (reg.start_sec - 0.25).abs() <= 0.025,
            "expected diff region start ~0.25s, got {}",
            reg.start_sec
        );
        assert!(
            (reg.end_sec - 0.50).abs() <= 0.025,
            "expected diff region end ~0.50s, got {}",
            reg.end_sec
        );
        assert!(reg.peak_delta > 0.3);

        // Verify num_bins clamping: <32 -> 32, >512 -> 512
        let low = compare_audio_waveforms(p_a.to_str().unwrap(), p_a.to_str().unwrap(), 5).unwrap();
        assert_eq!(low.bins.len(), MIN_WAVEFORM_BINS);
        let high =
            compare_audio_waveforms(p_a.to_str().unwrap(), p_a.to_str().unwrap(), 5_000).unwrap();
        assert_eq!(high.bins.len(), MAX_WAVEFORM_BINS);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn silence_and_malformed_audio_are_handled_cleanly() {
        let tmp = tmp_dir("edge");
        let silent = vec![0.0_f32; 4_000];
        let tone = generate_sine(8_000, 0.5, 440.0, 0.5, 0.0);
        let p_sil = tmp.join("silence.wav");
        let p_tone = tmp.join("tone.wav");
        std::fs::write(&p_sil, build_wav(8_000, 1, 1, 16, &silent)).unwrap();
        std::fs::write(&p_tone, build_wav(8_000, 1, 1, 16, &tone)).unwrap();

        let sil_same =
            compare_audio_waveforms(p_sil.to_str().unwrap(), p_sil.to_str().unwrap(), 32).unwrap();
        assert!(sil_same.identical);
        assert_eq!(sil_same.left.peak_dbfs, SILENCE_DBFS);
        assert_eq!(sil_same.left.rms_dbfs, SILENCE_DBFS);
        assert_eq!(sil_same.rms_delta_db, 0.0);
        assert_eq!(sil_same.correlation, 1.0);
        let json = serde_json::to_string(&sil_same).unwrap();
        let _: AudioWaveformCompareResult = serde_json::from_str(&json).unwrap();

        let sil_vs_tone =
            compare_audio_waveforms(p_sil.to_str().unwrap(), p_tone.to_str().unwrap(), 32).unwrap();
        assert!(!sil_vs_tone.identical);
        assert_eq!(sil_vs_tone.correlation, 0.0);
        assert!(!sil_vs_tone.diff_regions.is_empty());

        // Malformed headers rejected cleanly without panicking
        assert!(decode_wav_bytes(b"NOT_A_WAV", "bad.wav").is_err());
        assert!(decode_wav_bytes(b"RIFF\x00\x00\x00\x00WAVE", "empty.wav").is_err());
        assert!(decode_aiff_bytes(b"NOT_AIFF", "bad.aiff").is_err());
        assert!(decode_aiff_bytes(b"FORM\x00\x00\x00\x04AIFF", "empty.aiff").is_err());
        assert!(compare_audio_waveforms("../escape.wav", p_sil.to_str().unwrap(), 64).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn handles_cross_sample_rate_alignment_and_quadrature_phase_shift() {
        let tmp = tmp_dir("cross_sr");
        let sine_44k = generate_sine(44_100, 0.5, 440.0, 0.7, 0.0);
        let sine_48k = generate_sine(48_000, 0.5, 440.0, 0.7, 0.0);
        let sine_48k_90deg = generate_sine(48_000, 0.5, 440.0, 0.7, PI / 2.0);

        let p_44k = tmp.join("tone_44k.wav");
        let p_48k = tmp.join("tone_48k.aiff");
        let p_90 = tmp.join("tone_48k_90deg.wav");

        std::fs::write(&p_44k, build_wav(44_100, 1, 1, 16, &sine_44k)).unwrap();
        std::fs::write(&p_48k, build_aiff(48_000, 1, 16, &sine_48k, 0)).unwrap();
        std::fs::write(&p_90, build_wav(48_000, 1, 1, 16, &sine_48k_90deg)).unwrap();

        let aligned =
            compare_audio_waveforms(p_44k.to_str().unwrap(), p_48k.to_str().unwrap(), 64).unwrap();
        assert_eq!(aligned.left.sample_rate, 44_100);
        assert_eq!(aligned.right.sample_rate, 48_000);
        assert!(
            aligned.correlation > 0.995,
            "expected high cross-sample-rate correlation, got {}",
            aligned.correlation
        );
        assert!(aligned.rms_delta_db.abs() < 0.05);
        assert!(aligned.identical);

        let quad =
            compare_audio_waveforms(p_44k.to_str().unwrap(), p_90.to_str().unwrap(), 64).unwrap();
        assert!(!quad.identical);
        assert!(
            quad.correlation < 0.05,
            "expected near-zero correlation for 90-degree phase shift, got {}",
            quad.correlation
        );
        assert!(!quad.diff_regions.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

//! Checksum manifest generator & verifier supporting SHA-256, MD5, and CRC32
//! (`.sha256`, `.md5`, `SHA256SUMS.txt`, `.sfv`-style hex manifests).
//!
//! All verification paths are strictly confined beneath the target root directory using
//! component validation, symlink/junction rejection, and canonical prefix checks so malicious
//! manifests can never probe or read files outside the chosen directory.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use cleardiff_core::{clean_display_path, resolve_user_path, CoreError, CoreResult};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::ops::{is_symlink_or_reparse, resolve_confined_child_with_canon, validate_rel_path};

/// Default file cap when `max_files == 0` is passed to [`generate_checksum_manifest`].
pub const DEFAULT_MANIFEST_MAX_FILES: usize = 50_000;

/// Hard upper bound for files included in a single manifest generation pass.
pub const HARD_MANIFEST_MAX_FILES: usize = 500_000;

/// Hard upper bound for manifest lines parsed during verification.
const MAX_VERIFY_MANIFEST_LINES: usize = 500_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChecksumAlgorithm {
    Sha256,
    Md5,
    Crc32,
}

impl ChecksumAlgorithm {
    fn parse(raw: &str) -> CoreResult<Self> {
        let normalized: String = raw
            .trim()
            .chars()
            .filter(|c| *c != '-' && *c != '_')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        match normalized.as_str() {
            "sha256" => Ok(Self::Sha256),
            "md5" => Ok(Self::Md5),
            "crc32" => Ok(Self::Crc32),
            _ => Err(CoreError::InvalidInput(format!(
                "不支持的校验算法（支持 sha256、md5、crc32）/ Unsupported checksum algorithm (supported: sha256, md5, crc32): {raw}"
            ))),
        }
    }

    fn detect_from_hex(hex: &str) -> Option<Self> {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        match hex.len() {
            64 => Some(Self::Sha256),
            32 => Some(Self::Md5),
            8 => Some(Self::Crc32),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::Md5 => "md5",
            Self::Crc32 => "crc32",
        }
    }
}

/// Self-contained streaming RFC 1321 MD5 implementation (zero external crate dependency).
struct Md5Hasher {
    state: [u32; 4],
    block: [u8; 64],
    block_len: usize,
    total_len: u64,
}

impl Md5Hasher {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, //
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, //
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, //
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];

    const K: [u32; 64] = [
        0xd76a_a478, 0xe8c7_b756, 0x2420_70db, 0xc1bd_ceee, //
        0xf57c_0faf, 0x4787_c62a, 0xa830_4613, 0xfd46_9501, //
        0x6980_98d8, 0x8b44_f7af, 0xffff_5bb1, 0x895c_d7be, //
        0x6b90_1122, 0xfd98_7193, 0xa679_438e, 0x49b4_0821, //
        0xf61e_2562, 0xc040_b340, 0x265e_5a51, 0xe9b6_c7aa, //
        0xd62f_105d, 0x0244_1453, 0xd8a1_e681, 0xe7d3_fbc8, //
        0x21e1_cde6, 0xc337_07d6, 0xf4d5_0d87, 0x455a_14ed, //
        0xa9e3_e905, 0xfcef_a3f8, 0x676f_02d9, 0x8d2a_4c8a, //
        0xfffa_3942, 0x8771_f681, 0x6d9d_6122, 0xfde5_380c, //
        0xa4be_ea44, 0x4bde_cfa9, 0xf6bb_4b60, 0xbebf_bc70, //
        0x289b_7ec6, 0xeaa1_27fa, 0xd4ef_3085, 0x0488_1d05, //
        0xd9d4_d039, 0xe6db_99e5, 0x1fa2_7cf8, 0xc4ac_5665, //
        0xf429_2244, 0x432a_ff97, 0xab94_23a7, 0xfc93_a039, //
        0x655b_59c3, 0x8f0c_cc92, 0xffef_f47d, 0x8584_5dd1, //
        0x6fa8_7e4f, 0xfe2c_e6e0, 0xa301_4314, 0x4e08_11a1, //
        0xf753_7e82, 0xbd3a_f235, 0x2ad7_d2bb, 0xeb86_d391,
    ];

    fn new() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            block: [0u8; 64],
            block_len: 0,
            total_len: 0,
        }
    }

    fn compress(state: &mut [u32; 4], block: &[u8; 64]) {
        let mut m = [0u32; 16];
        for (i, slot) in m.iter_mut().enumerate() {
            let off = i * 4;
            *slot = u32::from_le_bytes([
                block[off],
                block[off + 1],
                block[off + 2],
                block[off + 3],
            ]);
        }
        let [mut a, mut b, mut c, mut d] = *state;
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            let sum = a
                .wrapping_add(f)
                .wrapping_add(Self::K[i])
                .wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(Self::SHIFTS[i]));
            a = tmp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.block_len > 0 {
            let need = 64 - self.block_len;
            if data.len() < need {
                self.block[self.block_len..self.block_len + data.len()].copy_from_slice(data);
                self.block_len += data.len();
                return;
            }
            self.block[self.block_len..64].copy_from_slice(&data[..need]);
            Self::compress(&mut self.state, &self.block);
            self.block_len = 0;
            data = &data[need..];
        }
        while data.len() >= 64 {
            let chunk: &[u8; 64] = data[..64].try_into().expect("64-byte chunk");
            Self::compress(&mut self.state, chunk);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.block[..data.len()].copy_from_slice(data);
            self.block_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 16] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.block[self.block_len] = 0x80;
        self.block_len += 1;
        if self.block_len > 56 {
            self.block[self.block_len..64].fill(0);
            Self::compress(&mut self.state, &self.block);
            self.block_len = 0;
        }
        self.block[self.block_len..56].fill(0);
        self.block[56..64].copy_from_slice(&bit_len.to_le_bytes());
        Self::compress(&mut self.state, &self.block);

        let mut out = [0u8; 16];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn hash_file_streaming(path: &Path, algo: ChecksumAlgorithm) -> std::io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    match algo {
        ChecksumAlgorithm::Sha256 => {
            let mut hasher = Sha256::new();
            loop {
                let n = match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                hasher.update(&buf[..n]);
                total = total.saturating_add(n as u64);
            }
            let digest = hasher.finalize();
            Ok((hex_lower(&digest), total))
        }
        ChecksumAlgorithm::Md5 => {
            let mut hasher = Md5Hasher::new();
            loop {
                let n = match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                hasher.update(&buf[..n]);
                total = total.saturating_add(n as u64);
            }
            let digest = hasher.finalize();
            Ok((hex_lower(&digest), total))
        }
        ChecksumAlgorithm::Crc32 => {
            let mut hasher = crc32fast::Hasher::new();
            loop {
                let n = match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                hasher.update(&buf[..n]);
                total = total.saturating_add(n as u64);
            }
            Ok((format!("{:08x}", hasher.finalize()), total))
        }
    }
}

/// Single hashed file entry produced by [`generate_checksum_manifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChecksumManifestEntry {
    pub rel_path: String,
    pub hash: String,
    pub size: u64,
}

/// Result returned by [`generate_checksum_manifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChecksumManifestResult {
    pub root: String,
    pub algorithm: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub truncated: bool,
    pub manifest_text: String,
    pub entries: Vec<ChecksumManifestEntry>,
}

/// Per-line verification result inside [`ChecksumVerifyReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChecksumVerifyItem {
    pub rel_path: String,
    pub expected: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    /// One of `"ok"`, `"mismatch"`, `"missing"`, or `"error"`.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Summary report returned by [`verify_checksum_manifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChecksumVerifyReport {
    pub root: String,
    pub total: usize,
    pub ok_count: usize,
    pub mismatch_count: usize,
    pub missing_count: usize,
    pub error_count: usize,
    pub items: Vec<ChecksumVerifyItem>,
}

/// Walks regular non-symlink files inside `root`, computes streaming checksums using `algorithm`
/// (`"sha256"`, `"md5"`, or `"crc32"`), and formats standard `HEX  rel/path` manifest lines.
pub fn generate_checksum_manifest(
    root: &str,
    algorithm: &str,
    max_files: usize,
) -> CoreResult<ChecksumManifestResult> {
    let algo = ChecksumAlgorithm::parse(algorithm)?;
    let root_path = resolve_user_path(root)?;
    if !root_path.exists() {
        return Err(CoreError::NotFound(clean_display_path(&root_path)));
    }
    if !root_path.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "路径不是文件夹 / Path is not a directory: {}",
            clean_display_path(&root_path)
        )));
    }

    let limit = if max_files == 0 {
        DEFAULT_MANIFEST_MAX_FILES
    } else {
        max_files.min(HARD_MANIFEST_MAX_FILES)
    };

    let mut targets: Vec<(String, PathBuf)> = Vec::new();
    let mut truncated = false;

    for entry in WalkDir::new(&root_path)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .flatten()
    {
        if entry.depth() == 0 {
            continue;
        }
        let ft = entry.file_type();
        if ft.is_symlink() || !ft.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if is_symlink_or_reparse(&meta) || !meta.is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&root_path) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if rel_str.is_empty() {
            continue;
        }
        if targets.len() >= limit {
            truncated = true;
            break;
        }
        targets.push((rel_str, entry.path().to_path_buf()));
    }

    let mut entries: Vec<ChecksumManifestEntry> = targets
        .into_par_iter()
        .map(|(rel_path, full_path)| -> CoreResult<ChecksumManifestEntry> {
            let (hash, size) = hash_file_streaming(&full_path, algo)?;
            Ok(ChecksumManifestEntry {
                rel_path,
                hash,
                size,
            })
        })
        .collect::<CoreResult<Vec<_>>>()?;

    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    let mut manifest_text = String::with_capacity(entries.len() * 96);
    let mut total_bytes = 0u64;
    for entry in &entries {
        total_bytes = total_bytes.saturating_add(entry.size);
        let _ = writeln!(&mut manifest_text, "{}  {}", entry.hash, entry.rel_path);
    }

    Ok(ChecksumManifestResult {
        root: clean_display_path(&root_path),
        algorithm: algo.as_str().to_string(),
        file_count: entries.len(),
        total_bytes,
        truncated,
        manifest_text,
        entries,
    })
}

enum ParsedManifestLine {
    Entry {
        expected: String,
        raw_rel: String,
        declared_algo: Option<ChecksumAlgorithm>,
    },
    Malformed(String),
}

fn parse_manifest_line(line: &str) -> Option<ParsedManifestLine> {
    let trimmed_end = line.trim_end_matches(['\r', '\n']);
    let trimmed = trimmed_end.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
        return None;
    }

    // BSD-style: `SHA256 (rel/path) = <HEX>` / `MD5 (rel/path) = <HEX>` / `CRC32 (rel/path) = <HEX>`
    if let Some((prefix, rhs)) = trimmed.split_once(") = ") {
        if let Some((alg_raw, path_raw)) = prefix.split_once(" (") {
            if let Ok(alg) = ChecksumAlgorithm::parse(alg_raw) {
                let expected = rhs.trim().to_ascii_lowercase();
                if !path_raw.is_empty() && !expected.is_empty() {
                    return Some(ParsedManifestLine::Entry {
                        expected,
                        raw_rel: path_raw.to_string(),
                        declared_algo: Some(alg),
                    });
                }
            }
        }
    }

    // Standard format: `<HEX>  <rel/path>`, `<HEX> *<rel/path>`, `<HEX> <rel/path>`, `<HEX>\t<rel/path>`
    let split_pos = trimmed.find([' ', '\t']);
    let Some(idx) = split_pos else {
        return Some(ParsedManifestLine::Malformed(trimmed.to_string()));
    };
    let hash_part = &trimmed[..idx];
    let rest = &trimmed[idx..];
    let path_after_sep = if let Some(after_two_spaces) = rest.strip_prefix("  ") {
        after_two_spaces
    } else if let Some(after_bin) = rest.strip_prefix(" *") {
        after_bin
    } else if let Some(after_tab) = rest.strip_prefix('\t') {
        after_tab
    } else {
        rest.trim_start_matches([' ', '\t'])
    };
    let path_part = path_after_sep.strip_prefix('*').unwrap_or(path_after_sep);
    if hash_part.is_empty() || path_part.is_empty() {
        return Some(ParsedManifestLine::Malformed(trimmed.to_string()));
    }

    Some(ParsedManifestLine::Entry {
        expected: hash_part.to_ascii_lowercase(),
        raw_rel: path_part.to_string(),
        declared_algo: None,
    })
}

fn strip_safe_dot_slash(raw: &str) -> &str {
    let mut cur = raw;
    while let Some(rest) = cur
        .strip_prefix("./")
        .or_else(|| cur.strip_prefix(".\\"))
    {
        cur = rest;
    }
    cur
}

/// Verifies every entry in `manifest_text` against files confined within `root`.
///
/// Auto-detects SHA-256 (64 hex), MD5 (32 hex), and CRC32 (8 hex) digests per line and enforces
/// strict path confinement (rejecting `..`, absolute paths, Windows drive letters, NUL bytes,
/// and symlinks/junctions escaping `root` as `"error"` without opening external files).
pub fn verify_checksum_manifest(root: &str, manifest_text: &str) -> CoreResult<ChecksumVerifyReport> {
    let root_path = resolve_user_path(root)?;
    if !root_path.exists() {
        return Err(CoreError::NotFound(clean_display_path(&root_path)));
    }
    if !root_path.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "路径不是文件夹 / Path is not a directory: {}",
            clean_display_path(&root_path)
        )));
    }
    let canon_root = std::fs::canonicalize(&root_path).unwrap_or_else(|_| root_path.clone());

    let mut parsed_lines: Vec<ParsedManifestLine> = Vec::new();
    for line in manifest_text.lines() {
        if let Some(parsed) = parse_manifest_line(line) {
            if parsed_lines.len() >= MAX_VERIFY_MANIFEST_LINES {
                return Err(CoreError::InvalidInput(format!(
                    "校验清单行数超出安全上限 ({MAX_VERIFY_MANIFEST_LINES}) / Checksum manifest exceeds safety line limit"
                )));
            }
            parsed_lines.push(parsed);
        }
    }

    let items: Vec<ChecksumVerifyItem> = parsed_lines
        .into_par_iter()
        .map(|entry| match entry {
            ParsedManifestLine::Malformed(raw) => ChecksumVerifyItem {
                rel_path: raw,
                expected: String::new(),
                actual: None,
                status: "error".into(),
                message: Some("无法解析校验行格式 / Malformed checksum line".into()),
            },
            ParsedManifestLine::Entry {
                expected,
                raw_rel,
                declared_algo,
            } => {
                let detected_algo = ChecksumAlgorithm::detect_from_hex(&expected);
                let algo = match (declared_algo, detected_algo) {
                    (Some(dec), Some(det)) if dec == det => dec,
                    (None, Some(det)) => det,
                    _ => {
                        return ChecksumVerifyItem {
                            rel_path: raw_rel,
                            expected,
                            actual: None,
                            status: "error".into(),
                            message: Some(
                                "无法识别的摘要长度或非十六进制格式 / Unrecognized or invalid hex digest"
                                    .into(),
                            ),
                        };
                    }
                };

                let candidate_rel = strip_safe_dot_slash(&raw_rel);
                let safe_rel = match validate_rel_path(candidate_rel) {
                    Ok(p) => p,
                    Err(e) => {
                        return ChecksumVerifyItem {
                            rel_path: raw_rel,
                            expected,
                            actual: None,
                            status: "error".into(),
                            message: Some(e.to_string()),
                        };
                    }
                };

                let target_path =
                    match resolve_confined_child_with_canon(&root_path, &canon_root, &safe_rel) {
                        Ok(p) => p,
                        Err(e) => {
                            return ChecksumVerifyItem {
                                rel_path: raw_rel,
                                expected,
                                actual: None,
                                status: "error".into(),
                                message: Some(e.to_string()),
                            };
                        }
                    };

                let meta = match std::fs::symlink_metadata(&target_path) {
                    Ok(m) => m,
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        return ChecksumVerifyItem {
                            rel_path: raw_rel,
                            expected,
                            actual: None,
                            status: "missing".into(),
                            message: None,
                        };
                    }
                    Err(e) => {
                        return ChecksumVerifyItem {
                            rel_path: raw_rel,
                            expected,
                            actual: None,
                            status: "error".into(),
                            message: Some(e.to_string()),
                        };
                    }
                };

                if is_symlink_or_reparse(&meta) {
                    return ChecksumVerifyItem {
                        rel_path: raw_rel,
                        expected,
                        actual: None,
                        status: "error".into(),
                        message: Some(
                            "拒绝通过符号链接读取外部文件 / Refusing to hash symlink target".into(),
                        ),
                    };
                }
                if !meta.is_file() {
                    return ChecksumVerifyItem {
                        rel_path: raw_rel,
                        expected,
                        actual: None,
                        status: "error".into(),
                        message: Some("目标不是普通文件 / Target is not a regular file".into()),
                    };
                }

                match hash_file_streaming(&target_path, algo) {
                    Ok((actual, _)) => {
                        let ok = actual.eq_ignore_ascii_case(&expected);
                        ChecksumVerifyItem {
                            rel_path: raw_rel,
                            expected,
                            actual: Some(actual),
                            status: if ok { "ok" } else { "mismatch" }.into(),
                            message: None,
                        }
                    }
                    Err(e) => ChecksumVerifyItem {
                        rel_path: raw_rel,
                        expected,
                        actual: None,
                        status: "error".into(),
                        message: Some(e.to_string()),
                    },
                }
            }
        })
        .collect();

    let mut ok_count = 0usize;
    let mut mismatch_count = 0usize;
    let mut missing_count = 0usize;
    let mut error_count = 0usize;
    for item in &items {
        match item.status.as_str() {
            "ok" => ok_count += 1,
            "mismatch" => mismatch_count += 1,
            "missing" => missing_count += 1,
            _ => error_count += 1,
        }
    }

    Ok(ChecksumVerifyReport {
        root: clean_display_path(&root_path),
        total: items.len(),
        ok_count,
        mismatch_count,
        missing_count,
        error_count,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_manifest_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn md5_matches_all_rfc1321_reference_vectors() {
        let vectors = [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ];
        for (input, expected) in vectors {
            let mut h = Md5Hasher::new();
            // Feed in odd-sized chunks to test streaming buffer boundary handling
            for chunk in input.as_bytes().chunks(7) {
                h.update(chunk);
            }
            assert_eq!(hex_lower(&h.finalize()), expected, "failed for {input:?}");
        }
    }

    #[test]
    fn generate_and_verify_sha256_md5_crc32_ok_mismatch_missing_and_traversal() {
        let tmp = make_temp_dir("full");
        let root = tmp.join("pkg");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let outside = tmp.join("secret.txt");
        std::fs::write(&outside, b"TOP_SECRET_OUTSIDE").unwrap();

        std::fs::write(root.join("a.txt"), b"hello world").unwrap();
        std::fs::write(root.join("sub/b.bin"), b"\x00\x01\x02\xffpayload").unwrap();

        let root_str = root.to_string_lossy().into_owned();

        // 1. SHA-256 manifest generation & clean verification
        let sha_res = generate_checksum_manifest(&root_str, "sha256", 0).unwrap();
        assert_eq!(sha_res.algorithm, "sha256");
        assert_eq!(sha_res.file_count, 2);
        assert!(!sha_res.truncated);
        assert!(sha_res.manifest_text.contains(
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9  a.txt\n"
        ));
        let sha_ok = verify_checksum_manifest(&root_str, &sha_res.manifest_text).unwrap();
        assert_eq!(sha_ok.total, 2);
        assert_eq!(sha_ok.ok_count, 2);
        assert_eq!(sha_ok.mismatch_count, 0);
        assert_eq!(sha_ok.missing_count, 0);
        assert_eq!(sha_ok.error_count, 0);

        // 2. MD5 and CRC32 generation & verification
        let md5_res = generate_checksum_manifest(&root_str, "MD5", 100).unwrap();
        assert_eq!(md5_res.algorithm, "md5");
        assert!(md5_res
            .manifest_text
            .contains("5eb63bbbe01eeed093cb22bb8f5acdc3  a.txt\n"));
        assert_eq!(
            verify_checksum_manifest(&root_str, &md5_res.manifest_text)
                .unwrap()
                .ok_count,
            2
        );

        let crc_res = generate_checksum_manifest(&root_str, "crc-32", 100).unwrap();
        assert_eq!(crc_res.algorithm, "crc32");
        assert!(crc_res.manifest_text.contains("0d4a1185  a.txt\n"));
        assert_eq!(
            verify_checksum_manifest(&root_str, &crc_res.manifest_text)
                .unwrap()
                .ok_count,
            2
        );

        // 3. Mutate a.txt, delete sub/b.bin, and test ok/mismatch/missing + path-traversal rejection
        std::fs::write(root.join("a.txt"), b"tampered!").unwrap();
        std::fs::remove_file(root.join("sub/b.bin")).unwrap();
        std::fs::write(root.join("good.txt"), b"abc").unwrap();

        let outside_abs = outside.to_string_lossy().replace('\\', "/");
        let mixed_manifest = format!(
            "# comment line\n\
             900150983cd24fb0d6963f7d28e17f72  ./good.txt\n\
             SHA256 (a.txt) = b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9\n\
             0d4a1185 *sub/b.bin\n\
             b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9  ../secret.txt\n\
             b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9  {outside_abs}\n"
        );
        let rep = verify_checksum_manifest(&root_str, &mixed_manifest).unwrap();
        assert_eq!(rep.total, 5);
        assert_eq!(rep.ok_count, 1);
        assert_eq!(rep.mismatch_count, 1);
        assert_eq!(rep.missing_count, 1);
        assert_eq!(rep.error_count, 2);
        assert_eq!(rep.items[0].status, "ok");
        assert_eq!(rep.items[1].status, "mismatch");
        assert!(rep.items[1].actual.is_some());
        assert_eq!(rep.items[2].status, "missing");
        assert!(rep.items[2].actual.is_none());
        // Both path-traversal and absolute escape attempts are rejected with status "error" and never hashed
        assert_eq!(rep.items[3].status, "error");
        assert!(rep.items[3].actual.is_none());
        assert_eq!(rep.items[4].status, "error");
        assert!(rep.items[4].actual.is_none());

        // 4. max_files truncation
        let trunc = generate_checksum_manifest(&root_str, "sha256", 1).unwrap();
        assert_eq!(trunc.file_count, 1);
        assert!(trunc.truncated);

        // 5. Unsupported algorithm rejected
        assert!(generate_checksum_manifest(&root_str, "sha1", 10).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

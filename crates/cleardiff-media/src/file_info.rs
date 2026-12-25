//! Pure-Rust executable version metadata (PE / DLL / ELF / Mach-O) and audio tag
//! metadata (MP3 ID3v1 & ID3v2, FLAC, OGG Vorbis/Opus, WAV RIFF/INFO, M4A/MP4) parser
//! and left/right comparator. Zero native C dependencies and zero `unsafe` blocks.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;

use cleardiff_core::{sha256_hex, validate_path, CoreError, CoreResult};
use serde::{Deserialize, Serialize};

use crate::MetadataRow;

/// Bounded read cap for header/resource/tag parsing (64 MB).
const MAX_INFO_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Bounded prefix/suffix read cap for huge audio/binary files when computing fast tags.
const MAX_SCAN_BUFFER: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfoSummary {
    pub path: String,
    pub category: String,
    pub format: String,
    pub file_size: u64,
    pub sha256: String,
    pub fields: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfoCompare {
    pub left: FileInfoSummary,
    pub right: FileInfoSummary,
    pub rows: Vec<MetadataRow>,
    pub differing_rows: u32,
}

/// Returns true when the file extension typically carries executable version info or audio tags.
pub fn is_version_or_audio_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "exe"
            | "dll"
            | "sys"
            | "ocx"
            | "scr"
            | "cpl"
            | "mui"
            | "so"
            | "dylib"
            | "mp3"
            | "flac"
            | "ogg"
            | "opus"
            | "wav"
            | "m4a"
            | "aac"
            | "mp4"
    )
}

fn read_bounded(path: &Path) -> CoreResult<(Vec<u8>, u64, String)> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let meta = std::fs::metadata(path)?;
    let file_size = meta.len();
    if file_size > MAX_INFO_FILE_BYTES {
        // For files > 64 MB, read first 8 MB completely for headers/tags and continue
        // streaming SHA-256 on the same file handle without re-reading the prefix.
        use sha2::{Digest, Sha256};
        let mut f = std::fs::File::open(path)?;
        let mut prefix = Vec::with_capacity(MAX_SCAN_BUFFER);
        f.by_ref()
            .take(MAX_SCAN_BUFFER as u64)
            .read_to_end(&mut prefix)?;
        let mut hasher = Sha256::new();
        hasher.update(&prefix);
        let mut chunk = vec![0u8; 256 * 1024];
        loop {
            let n = f.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            hasher.update(&chunk[..n]);
        }
        let digest = hasher.finalize();
        let sha: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        return Ok((prefix, file_size, sha));
    }
    let f = std::fs::File::open(path)?;
    let mut raw = Vec::with_capacity((file_size as usize).min(4 * 1024 * 1024));
    f.take(MAX_INFO_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut raw)?;
    let sha = sha256_hex(&raw);
    Ok((raw, file_size, sha))
}

fn read_u16_le(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}
fn read_u32_le(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn read_u16_be(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off + 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}
fn read_u32_be(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn clean_value(s: &str) -> String {
    let t = s
        .trim_matches(|c: char| c == '\0' || c.is_whitespace())
        .replace('\0', "");
    if t.chars().count() > 240 {
        let mut out: String = t.chars().take(240).collect();
        out.push('…');
        out
    } else {
        t
    }
}

/// Inspects a single binary / executable / audio file and extracts structured metadata fields.
pub fn inspect_file_info_bytes(
    path_label: &str,
    data: &[u8],
    file_size: u64,
    sha256: String,
) -> FileInfoSummary {
    let mut fields: Vec<(String, String)> = Vec::new();
    let (category, format) = if data.len() >= 64 && &data[0..2] == b"MZ" && is_pe_header(data) {
        parse_pe_info(data, &mut fields);
        ("executable".to_string(), "Windows PE".to_string())
    } else if data.len() >= 52 && &data[0..4] == b"\x7fELF" {
        parse_elf_info(data, &mut fields);
        ("executable".to_string(), "ELF Binary".to_string())
    } else if is_macho_magic(data) {
        parse_macho_info(data, &mut fields);
        ("executable".to_string(), "Mach-O Binary".to_string())
    } else if data.len() >= 4 && &data[0..4] == b"fLaC" {
        parse_flac_info(data, &mut fields);
        ("audio".to_string(), "FLAC Audio".to_string())
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WAVE" {
        parse_wav_info(data, &mut fields);
        ("audio".to_string(), "WAV Audio".to_string())
    } else if data.len() >= 4 && &data[0..4] == b"OggS" {
        parse_ogg_info(data, &mut fields);
        ("audio".to_string(), "OGG Audio".to_string())
    } else if data.len() >= 12 && &data[4..8] == b"ftyp" {
        parse_mp4_audio_info(data, &mut fields);
        ("audio".to_string(), "MP4 / M4A Media".to_string())
    } else if is_mp3_bytes(data) {
        parse_mp3_info(data, &mut fields);
        ("audio".to_string(), "MP3 Audio".to_string())
    } else {
        let raw_ext = Path::new(path_label)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        let clean_ext: String = raw_ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(12)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let ext = if clean_ext.is_empty() {
            "BIN".to_string()
        } else {
            clean_ext
        };
        ("binary".to_string(), format!("{ext} File"))
    };

    FileInfoSummary {
        path: path_label.to_string(),
        category,
        format,
        file_size,
        sha256,
        fields,
    }
}

pub fn inspect_file_info(path: &Path) -> CoreResult<FileInfoSummary> {
    let (data, file_size, sha) = read_bounded(path)?;
    Ok(inspect_file_info_bytes(
        &path.display().to_string(),
        &data,
        file_size,
        sha,
    ))
}

/// Compares version / binary header / audio tag metadata of two files side-by-side.
pub fn compare_file_info(left_path: &Path, right_path: &Path) -> CoreResult<FileInfoCompare> {
    let (left_res, right_res) = rayon::join(
        || inspect_file_info(left_path),
        || inspect_file_info(right_path),
    );
    Ok(build_file_info_compare(left_res?, right_res?))
}

pub fn build_file_info_compare(left: FileInfoSummary, right: FileInfoSummary) -> FileInfoCompare {
    let mut rows: Vec<MetadataRow> = Vec::new();
    let mut push_basic = |key: &str, label: &str, l: String, r: String| {
        let differs = l != r;
        rows.push(MetadataRow {
            key: key.to_string(),
            group: "basic".to_string(),
            label: label.to_string(),
            left: Some(l),
            right: Some(r),
            differs,
        });
    };

    push_basic("format", "Format", left.format.clone(), right.format.clone());
    push_basic(
        "fileSize",
        "File Size",
        format!("{} B", left.file_size),
        format!("{} B", right.file_size),
    );
    push_basic("sha256", "SHA-256", left.sha256.clone(), right.sha256.clone());

    let mut ordered_keys: Vec<String> = Vec::new();
    let mut left_map: BTreeMap<String, String> = BTreeMap::new();
    let mut right_map: BTreeMap<String, String> = BTreeMap::new();

    for (k, v) in &left.fields {
        if !left_map.contains_key(k) {
            ordered_keys.push(k.clone());
            left_map.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in &right.fields {
        if !right_map.contains_key(k) {
            if !left_map.contains_key(k) {
                ordered_keys.push(k.clone());
            }
            right_map.insert(k.clone(), v.clone());
        }
    }

    let group_name = if left.category == "audio" || right.category == "audio" {
        "audio"
    } else if left.category == "executable" || right.category == "executable" {
        "version"
    } else {
        "meta"
    };

    for key in ordered_keys {
        let l = left_map.get(&key).cloned();
        let r = right_map.get(&key).cloned();
        let differs = l != r;
        rows.push(MetadataRow {
            key: format!("{group_name}.{key}"),
            group: group_name.to_string(),
            label: key,
            left: l,
            right: r,
            differs,
        });
    }

    let differing_rows = rows.iter().filter(|r| r.differs).count() as u32;
    FileInfoCompare {
        left,
        right,
        rows,
        differing_rows,
    }
}

// ---------------------------------------------------------------------------
// Windows PE / DLL / SYS parser (COFF + Optional Header + RT_VERSION)
// ---------------------------------------------------------------------------
fn is_pe_header(data: &[u8]) -> bool {
    let Some(pe_off) = read_u32_le(data, 0x3C).map(|v| v as usize) else {
        return false;
    };
    data.get(pe_off..pe_off + 4) == Some(b"PE\0\0")
}

fn parse_pe_info(data: &[u8], fields: &mut Vec<(String, String)>) {
    let Some(pe_off) = read_u32_le(data, 0x3C).map(|v| v as usize) else {
        return;
    };
    let coff = pe_off + 4;
    let Some(machine) = read_u16_le(data, coff) else {
        return;
    };
    let sections = read_u16_le(data, coff + 2).unwrap_or(0);
    let timestamp = read_u32_le(data, coff + 4).unwrap_or(0);
    let opt_size = read_u16_le(data, coff + 16).unwrap_or(0) as usize;
    let chars = read_u16_le(data, coff + 18).unwrap_or(0);

    let arch = match machine {
        0x014c => "x86 (32-bit)",
        0x8664 => "x64 (AMD64)",
        0xAA64 => "ARM64",
        0x01c4 => "ARM Thumb-2",
        0x6264 => "LoongArch64",
        other => {
            fields.push(("Machine".into(), format!("0x{other:04X}")));
            ""
        }
    };
    if !arch.is_empty() {
        fields.push(("Architecture".into(), arch.to_string()));
    }
    let kind = if chars & 0x2000 != 0 {
        "DLL / Shared Library"
    } else {
        "Executable (EXE)"
    };
    fields.push(("Image Type".into(), kind.to_string()));
    fields.push(("Sections".into(), sections.to_string()));
    if timestamp > 0 {
        fields.push(("COFF Timestamp".into(), format!("0x{timestamp:08X} ({timestamp})")));
    }

    let opt = coff + 20;
    let mut rsrc_rva = 0u32;
    let mut rsrc_size = 0u32;
    if opt_size >= 24 && opt + opt_size <= data.len() {
        let magic = read_u16_le(data, opt).unwrap_or(0);
        let pe_type = match magic {
            0x10b => "PE32",
            0x20b => "PE32+ (64-bit)",
            _ => "PE",
        };
        fields.push(("PE Format".into(), pe_type.to_string()));
        let linker_maj = data.get(opt + 2).copied().unwrap_or(0);
        let linker_min = data.get(opt + 3).copied().unwrap_or(0);
        fields.push(("Linker Version".into(), format!("{linker_maj}.{linker_min}")));

        let subsys_off = opt + 68;
        if let Some(subsys) = read_u16_le(data, subsys_off) {
            let subsys_name = match subsys {
                1 => "Native / Driver",
                2 => "Windows GUI",
                3 => "Windows Console (CUI)",
                10 => "EFI Application",
                other => {
                    fields.push(("Subsystem".into(), format!("0x{other:04X}")));
                    ""
                }
            };
            if !subsys_name.is_empty() {
                fields.push(("Subsystem".into(), subsys_name.to_string()));
            }
        }

        let dd_off = if magic == 0x20b { opt + 112 } else { opt + 96 };
        let num_rva = if magic == 0x20b {
            read_u32_le(data, opt + 108).unwrap_or(0)
        } else {
            read_u32_le(data, opt + 92).unwrap_or(0)
        };
        if num_rva > 2 {
            rsrc_rva = read_u32_le(data, dd_off + 2 * 8).unwrap_or(0);
            rsrc_size = read_u32_le(data, dd_off + 2 * 8 + 4).unwrap_or(0);
        }
        if num_rva > 4 {
            let sig_off = read_u32_le(data, dd_off + 4 * 8).unwrap_or(0);
            let sig_sz = read_u32_le(data, dd_off + 4 * 8 + 4).unwrap_or(0);
            fields.push((
                "Authenticode Signature".into(),
                if sig_off > 0 && sig_sz > 0 {
                    format!("Present ({sig_sz} B)")
                } else {
                    "None".into()
                },
            ));
        }
    }

    // Parse section table to locate `.rsrc` or map `rsrc_rva` to raw file offset.
    let sec_table = opt + opt_size;
    let mut section_rows: Vec<(u32, u32, u32, u32)> = Vec::new();
    for s in 0..(sections as usize).min(96) {
        let off = sec_table + s * 40;
        if off + 40 > data.len() {
            break;
        }
        let virt_size = read_u32_le(data, off + 8).unwrap_or(0);
        let virt_addr = read_u32_le(data, off + 12).unwrap_or(0);
        let raw_size = read_u32_le(data, off + 16).unwrap_or(0);
        let raw_ptr = read_u32_le(data, off + 20).unwrap_or(0);
        section_rows.push((virt_addr, virt_size.max(raw_size), raw_ptr, raw_size));
    }

    let rva_to_off = |rva: u32| -> Option<usize> {
        for &(va, vsz, rptr, rsz) in &section_rows {
            if rva >= va && rva < va.saturating_add(vsz) {
                let delta = rva - va;
                if delta < rsz {
                    return rptr.checked_add(delta).map(|v| v as usize);
                }
            }
        }
        None
    };

    if rsrc_rva > 0 && rsrc_size > 0 {
        if let Some(rsrc_off) = rva_to_off(rsrc_rva) {
            if let Some(ver_blob) = extract_pe_version_resource(data, rsrc_off, &rva_to_off) {
                parse_vs_version_info(ver_blob, fields);
            }
        }
    }
}

fn extract_pe_version_resource<'a, F>(
    data: &'a [u8],
    rsrc_base: usize,
    rva_to_off: &F,
) -> Option<&'a [u8]>
where
    F: Fn(u32) -> Option<usize>,
{
    // Level 1: find resource type ID == 16 (RT_VERSION)
    let type_sub = find_rsrc_entry(data, rsrc_base, rsrc_base, Some(16))?;
    // Level 2: first version resource ID
    let name_sub = find_rsrc_entry(data, rsrc_base, type_sub, None)?;
    // Level 3: first language leaf
    let data_entry_off = find_rsrc_leaf(data, rsrc_base, name_sub)?;
    let data_rva = read_u32_le(data, data_entry_off)?;
    let data_size = read_u32_le(data, data_entry_off + 4)? as usize;
    if data_size == 0 || data_size > 512 * 1024 {
        return None;
    }
    let file_off = rva_to_off(data_rva)?;
    data.get(file_off..file_off + data_size)
}

fn find_rsrc_entry(
    data: &[u8],
    rsrc_base: usize,
    dir_off: usize,
    wanted_id: Option<u32>,
) -> Option<usize> {
    let named = read_u16_le(data, dir_off + 12)? as usize;
    let id_count = read_u16_le(data, dir_off + 14)? as usize;
    let total = named.saturating_add(id_count).min(256);
    for idx in 0..total {
        let e = dir_off + 16 + idx * 8;
        let name_or_id = read_u32_le(data, e)?;
        let off_val = read_u32_le(data, e + 4)?;
        if let Some(w) = wanted_id {
            if name_or_id != w {
                continue;
            }
        }
        if off_val & 0x8000_0000 != 0 {
            let sub = rsrc_base.checked_add((off_val & 0x7FFF_FFFF) as usize)?;
            if sub + 16 <= data.len() {
                return Some(sub);
            }
        }
    }
    None
}

fn find_rsrc_leaf(data: &[u8], rsrc_base: usize, dir_off: usize) -> Option<usize> {
    let named = read_u16_le(data, dir_off + 12)? as usize;
    let id_count = read_u16_le(data, dir_off + 14)? as usize;
    let total = named.saturating_add(id_count).min(64);
    for idx in 0..total {
        let e = dir_off + 16 + idx * 8;
        let off_val = read_u32_le(data, e + 4)?;
        if off_val & 0x8000_0000 == 0 {
            let leaf = rsrc_base.checked_add(off_val as usize)?;
            if leaf + 16 <= data.len() {
                return Some(leaf);
            }
        }
    }
    None
}

fn parse_vs_version_info(blob: &[u8], fields: &mut Vec<(String, String)>) {
    // 1. Locate VS_FIXEDFILEINFO signature 0xFEEF04BD (little-endian: BD 04 EF FE).
    if let Some(pos) = blob.windows(4).position(|w| w == [0xBD, 0x04, 0xEF, 0xFE]) {
        if pos + 52 <= blob.len() {
            let fv_ms = read_u32_le(blob, pos + 8).unwrap_or(0);
            let fv_ls = read_u32_le(blob, pos + 12).unwrap_or(0);
            let pv_ms = read_u32_le(blob, pos + 16).unwrap_or(0);
            let pv_ls = read_u32_le(blob, pos + 20).unwrap_or(0);
            fields.push((
                "Fixed File Version".into(),
                format!(
                    "{}.{}.{}.{}",
                    fv_ms >> 16,
                    fv_ms & 0xFFFF,
                    fv_ls >> 16,
                    fv_ls & 0xFFFF
                ),
            ));
            fields.push((
                "Fixed Product Version".into(),
                format!(
                    "{}.{}.{}.{}",
                    pv_ms >> 16,
                    pv_ms & 0xFFFF,
                    pv_ls >> 16,
                    pv_ls & 0xFFFF
                ),
            ));
        }
    }

    // 2. Extract standard UTF-16LE StringFileInfo key/value entries safely.
    const KNOWN_KEYS: &[&str] = &[
        "FileDescription",
        "FileVersion",
        "ProductName",
        "ProductVersion",
        "CompanyName",
        "LegalCopyright",
        "OriginalFilename",
        "InternalName",
        "Comments",
    ];
    for &key in KNOWN_KEYS {
        if let Some(val) = find_utf16le_version_string(blob, key) {
            let cleaned = clean_value(&val);
            if !cleaned.is_empty() {
                fields.push((key.to_string(), cleaned));
            }
        }
    }
}

fn find_utf16le_version_string(blob: &[u8], key: &str) -> Option<String> {
    let mut needle: Vec<u8> = Vec::with_capacity((key.len() + 1) * 2);
    for u in key.encode_utf16() {
        needle.extend_from_slice(&u.to_le_bytes());
    }
    needle.extend_from_slice(&[0, 0]);
    let pos = blob.windows(needle.len()).position(|w| w == needle.as_slice())?;
    // Advance to 4-byte aligned value offset after NUL-terminated UTF-16LE key.
    let mut val_off = pos + needle.len();
    val_off = (val_off + 3) & !3;
    if val_off + 2 > blob.len() {
        return None;
    }
    let mut units: Vec<u16> = Vec::new();
    let mut cur = val_off;
    while cur + 1 < blob.len() && units.len() < 256 {
        let u = u16::from_le_bytes([blob[cur], blob[cur + 1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        cur += 2;
    }
    if units.is_empty() {
        return None;
    }
    String::from_utf16(&units).ok()
}

// ---------------------------------------------------------------------------
// ELF binary parser (Linux / BSD /信创)
// ---------------------------------------------------------------------------
fn parse_elf_info(data: &[u8], fields: &mut Vec<(String, String)>) {
    let class = data.get(4).copied().unwrap_or(0);
    let endian = data.get(5).copied().unwrap_or(0);
    let osabi = data.get(7).copied().unwrap_or(0);
    let is_le = endian != 2;
    let u16_at = |off: usize| -> u16 {
        if is_le {
            read_u16_le(data, off).unwrap_or(0)
        } else {
            read_u16_be(data, off).unwrap_or(0)
        }
    };
    fields.push((
        "Class".into(),
        match class {
            1 => "ELF32",
            2 => "ELF64",
            _ => "Unknown",
        }
        .into(),
    ));
    fields.push((
        "Endianness".into(),
        if is_le {
            "Little Endian".into()
        } else {
            "Big Endian".into()
        },
    ));
    let etype = u16_at(16);
    fields.push((
        "ELF Type".into(),
        match etype {
            1 => "Relocatable (ET_REL)",
            2 => "Executable (ET_EXEC)",
            3 => "Shared Object / PIE (ET_DYN)",
            4 => "Core Dump (ET_CORE)",
            _ => "Other",
        }
        .into(),
    ));
    let machine = u16_at(18);
    let arch = match machine {
        0x03 => "x86 (32-bit)",
        0x3E => "x86_64",
        0x28 => "ARM",
        0xB7 => "AArch64 (ARM64)",
        0xF3 => "RISC-V",
        0x102 => "LoongArch",
        _ => "",
    };
    fields.push((
        "Architecture".into(),
        if arch.is_empty() {
            format!("0x{machine:04X}")
        } else {
            arch.into()
        },
    ));
    let osabi_label = match osabi {
        0 => "System V".to_string(),
        3 => "Linux".to_string(),
        9 => "FreeBSD".to_string(),
        other => format!("Other ({other})"),
    };
    fields.push(("OS/ABI".into(), osabi_label));
    let shnum = if class == 2 { u16_at(60) } else { u16_at(48) };
    fields.push(("Sections".into(), shnum.to_string()));
}

// ---------------------------------------------------------------------------
// Mach-O parser (macOS / Universal Fat)
// ---------------------------------------------------------------------------
fn is_macho_magic(data: &[u8]) -> bool {
    if data.len() < 28 {
        return false;
    }
    let m = read_u32_be(data, 0).unwrap_or(0);
    matches!(
        m,
        0xFEED_FACE | 0xCEFA_EDFE | 0xFEED_FACF | 0xCFFA_EDFE | 0xCAFE_BABE
    )
}

fn macho_cpu_name(cpu: u32) -> &'static str {
    match cpu {
        0x0100_0007 => "x86_64",
        0x0100_000C => "arm64",
        0x0000_0007 => "i386",
        0x0000_000C => "arm",
        _ => "Other",
    }
}

fn parse_macho_info(data: &[u8], fields: &mut Vec<(String, String)>) {
    let magic = read_u32_be(data, 0).unwrap_or(0);
    if magic == 0xCAFE_BABE {
        let nfat = read_u32_be(data, 4).unwrap_or(0).min(16);
        fields.push(("Mach-O Container".into(), format!("Universal Fat ({nfat} slices)")));
        let mut archs = Vec::new();
        for i in 0..nfat as usize {
            let off = 8 + i * 20;
            if let Some(cpu) = read_u32_be(data, off) {
                archs.push(macho_cpu_name(cpu));
            }
        }
        if !archs.is_empty() {
            fields.push(("Architectures".into(), archs.join(", ")));
        }
        return;
    }
    let is_le = matches!(magic, 0xCEFA_EDFE | 0xCFFA_EDFE);
    let is_64 = matches!(magic, 0xFEED_FACF | 0xCFFA_EDFE);
    let u32_at = |off: usize| -> u32 {
        if is_le {
            read_u32_le(data, off).unwrap_or(0)
        } else {
            read_u32_be(data, off).unwrap_or(0)
        }
    };
    let cpu = u32_at(4);
    let filetype = u32_at(12);
    let ncmds = u32_at(16);
    fields.push(("Mach-O Class".into(), if is_64 { "64-bit" } else { "32-bit" }.into()));
    fields.push(("Architecture".into(), macho_cpu_name(cpu).into()));
    fields.push((
        "File Type".into(),
        match filetype {
            1 => "Object (MH_OBJECT)",
            2 => "Executable (MH_EXECUTE)",
            6 => "Dynamic Library (MH_DYLIB)",
            8 => "Bundle (MH_BUNDLE)",
            _ => "Other",
        }
        .into(),
    ));
    fields.push(("Load Commands".into(), ncmds.to_string()));
}

// ---------------------------------------------------------------------------
// MP3 parser (ID3v2.3 / ID3v2.4 / ID3v1 + MPEG frame header)
// ---------------------------------------------------------------------------
fn is_mp3_bytes(data: &[u8]) -> bool {
    if data.len() >= 3 && &data[0..3] == b"ID3" {
        return true;
    }
    if data.len() >= 2 && data[0] == 0xFF && (data[1] & 0xE0) == 0xE0 {
        return true;
    }
    if data.len() >= 128 && &data[data.len() - 128..data.len() - 125] == b"TAG" {
        return true;
    }
    false
}

fn parse_mp3_info(data: &[u8], fields: &mut Vec<(String, String)>) {
    let mut audio_start = 0usize;
    let mut seen_tags: BTreeMap<String, String> = BTreeMap::new();

    // 1. Parse ID3v2 header
    if data.len() >= 10 && &data[0..3] == b"ID3" {
        let ver_maj = data[3];
        let ver_rev = data[4];
        let tag_size = ((data[6] as usize & 0x7F) << 21)
            | ((data[7] as usize & 0x7F) << 14)
            | ((data[8] as usize & 0x7F) << 7)
            | (data[9] as usize & 0x7F);
        fields.push(("ID3 Version".into(), format!("ID3v2.{ver_maj}.{ver_rev}")));
        let tag_end = (10 + tag_size).min(data.len());
        audio_start = tag_end;

        if ver_maj == 3 || ver_maj == 4 {
            let mut pos = 10usize;
            let mut frames = 0usize;
            while pos.saturating_add(10) <= tag_end && frames < 4096 {
                frames += 1;
                let id = &data[pos..pos + 4];
                if id == [0, 0, 0, 0] {
                    break;
                }
                let frame_sz = if ver_maj == 4 {
                    ((data[pos + 4] as usize & 0x7F) << 21)
                        | ((data[pos + 5] as usize & 0x7F) << 14)
                        | ((data[pos + 6] as usize & 0x7F) << 7)
                        | (data[pos + 7] as usize & 0x7F)
                } else {
                    read_u32_be(data, pos + 4).unwrap_or(0) as usize
                };
                let Some(next_pos) = pos.checked_add(10).and_then(|p| p.checked_add(frame_sz))
                else {
                    break;
                };
                if frame_sz == 0 || next_pos > tag_end {
                    break;
                }
                let payload = &data[pos + 10..next_pos];
                let id_str = std::str::from_utf8(id).unwrap_or("");
                if let Some(label) = id3_frame_label(id_str) {
                    let text = if id_str == "COMM" {
                        decode_id3_comment(payload)
                    } else {
                        decode_id3_text(payload)
                    };
                    let cleaned = clean_value(&text);
                    if !cleaned.is_empty() {
                        seen_tags.insert(label.to_string(), cleaned);
                    }
                }
                pos = next_pos;
            }
        }
    }

    // 2. Fallback to ID3v1 tail (128 bytes)
    if data.len() >= 128 && &data[data.len() - 128..data.len() - 125] == b"TAG" {
        let t = &data[data.len() - 128..];
        let mut insert_v1 = |k: &str, slice: &[u8]| {
            if !seen_tags.contains_key(k) {
                let s = clean_value(&String::from_utf8_lossy(slice));
                if !s.is_empty() {
                    seen_tags.insert(k.to_string(), s);
                }
            }
        };
        insert_v1("Title", &t[3..33]);
        insert_v1("Artist", &t[33..63]);
        insert_v1("Album", &t[63..93]);
        insert_v1("Year", &t[93..97]);
        insert_v1("Comment", &t[97..125]);
        if t[125] == 0 && t[126] > 0 && !seen_tags.contains_key("Track") {
            seen_tags.insert("Track".into(), t[126].to_string());
        }
    }

    // 3. Scan first valid MPEG frame header for Bitrate & Sample Rate
    let scan_end = (audio_start + 8192).min(data.len().saturating_sub(4));
    for i in audio_start..scan_end {
        if data[i] == 0xFF && (data[i + 1] & 0xE0) == 0xE0 {
            let ver_bits = (data[i + 1] >> 3) & 0x03;
            let layer_bits = (data[i + 1] >> 1) & 0x03;
            let br_idx = ((data[i + 2] >> 4) & 0x0F) as usize;
            let sr_idx = ((data[i + 2] >> 2) & 0x03) as usize;
            let ch_mode = (data[i + 3] >> 6) & 0x03;
            if ver_bits == 3 && layer_bits == 1 && (1..15).contains(&br_idx) && sr_idx < 3 {
                const BITRATES: [u32; 15] = [
                    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
                ];
                const SAMPLERATES: [u32; 3] = [44100, 48000, 32000];
                fields.push(("MPEG Profile".into(), "MPEG-1 Layer III".into()));
                fields.push(("Bitrate".into(), format!("{} kbps", BITRATES[br_idx])));
                fields.push(("Sample Rate".into(), format!("{} Hz", SAMPLERATES[sr_idx])));
                fields.push((
                    "Channels".into(),
                    match ch_mode {
                        0 => "Stereo",
                        1 => "Joint Stereo",
                        2 => "Dual Channel",
                        _ => "Mono",
                    }
                    .into(),
                ));
                break;
            }
        }
    }

    for (k, v) in seen_tags {
        fields.push((k, v));
    }
}

fn id3_frame_label(id: &str) -> Option<&'static str> {
    match id {
        "TIT2" => Some("Title"),
        "TPE1" => Some("Artist"),
        "TALB" => Some("Album"),
        "TPE2" => Some("Album Artist"),
        "TYER" | "TDRC" => Some("Year"),
        "TRCK" => Some("Track"),
        "TCON" => Some("Genre"),
        "COMM" => Some("Comment"),
        "TENC" | "TSSE" => Some("Encoder"),
        _ => None,
    }
}

fn decode_id3_text(payload: &[u8]) -> String {
    if payload.is_empty() {
        return String::new();
    }
    let enc = payload[0];
    let body = &payload[1..];
    decode_id3_encoded(enc, body)
}

fn decode_id3_comment(payload: &[u8]) -> String {
    if payload.len() <= 4 {
        return String::new();
    }
    let enc = payload[0];
    let rest = &payload[4..]; // skip 3-byte language code
    // Skip short description terminated by 0x00 (or 0x00 0x00 for UTF-16)
    if enc == 1 || enc == 2 {
        let mut i = 0usize;
        while i + 1 < rest.len() {
            if rest[i] == 0 && rest[i + 1] == 0 {
                return decode_id3_encoded(enc, &rest[i + 2..]);
            }
            i += 2;
        }
    } else if let Some(pos) = rest.iter().position(|&b| b == 0) {
        return decode_id3_encoded(enc, &rest[pos + 1..]);
    }
    decode_id3_encoded(enc, rest)
}

fn decode_id3_encoded(enc: u8, body: &[u8]) -> String {
    // Cap decoded slice before allocation; `clean_value` truncates displayed tags to 240 chars.
    let body = &body[..body.len().min(4096)];
    match enc {
        0 => body.iter().map(|&b| b as char).collect(),
        3 => String::from_utf8_lossy(body).to_string(),
        1 => {
            // UTF-16 with BOM
            if body.len() >= 2 && body[0] == 0xFE && body[1] == 0xFF {
                let units: Vec<u16> = body[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes(*c))
                    .collect();
                String::from_utf16_lossy(&units)
            } else {
                let start = if body.len() >= 2 && body[0] == 0xFF && body[1] == 0xFE {
                    2
                } else {
                    0
                };
                let units: Vec<u16> = body[start..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect();
                String::from_utf16_lossy(&units)
            }
        }
        2 => {
            let units: Vec<u16> = body
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(body).to_string(),
    }
}

// ---------------------------------------------------------------------------
// FLAC parser (STREAMINFO + VORBIS_COMMENT)
// ---------------------------------------------------------------------------
fn parse_flac_info(data: &[u8], fields: &mut Vec<(String, String)>) {
    let mut pos = 4usize;
    let mut blocks = 0usize;
    while pos.saturating_add(4) <= data.len() && blocks < 4096 && fields.len() < 256 {
        blocks += 1;
        let header = data[pos];
        let is_last = (header & 0x80) != 0;
        let block_type = header & 0x7F;
        let len = ((data[pos + 1] as usize) << 16)
            | ((data[pos + 2] as usize) << 8)
            | (data[pos + 3] as usize);
        pos += 4;
        let Some(end) = pos.checked_add(len) else {
            break;
        };
        if end > data.len() {
            break;
        }
        let block = &data[pos..end];
        if block_type == 0 && block.len() >= 18 {
            // STREAMINFO
            let sr = ((block[10] as u32) << 12)
                | ((block[11] as u32) << 4)
                | ((block[12] as u32) >> 4);
            let ch = ((block[12] >> 1) & 0x07) + 1;
            let bps = ((((block[12] & 0x01) as u16) << 4) | (((block[13] >> 4) & 0x0F) as u16)) + 1;
            let total_samples = (((block[13] & 0x0F) as u64) << 32)
                | ((block[14] as u64) << 24)
                | ((block[15] as u64) << 16)
                | ((block[16] as u64) << 8)
                | (block[17] as u64);
            fields.push(("Sample Rate".into(), format!("{sr} Hz")));
            fields.push(("Channels".into(), ch.to_string()));
            fields.push(("Bits Per Sample".into(), format!("{bps}-bit")));
            if sr > 0 && total_samples > 0 {
                fields.push((
                    "Duration".into(),
                    format!("{:.2} s", total_samples as f64 / sr as f64),
                ));
            }
        } else if block_type == 4 {
            parse_vorbis_comment_block(block, fields);
        }
        pos += len;
        if is_last {
            break;
        }
    }
}

fn parse_vorbis_comment_block(block: &[u8], fields: &mut Vec<(String, String)>) {
    let Some(vendor_len) = read_u32_le(block, 0).map(|v| v as usize) else {
        return;
    };
    let mut pos = 4usize;
    if pos + vendor_len > block.len() {
        return;
    }
    let vendor = clean_value(&String::from_utf8_lossy(&block[pos..pos + vendor_len]));
    if !vendor.is_empty() {
        fields.push(("Encoder".into(), vendor));
    }
    pos += vendor_len;
    let Some(count) = read_u32_le(block, pos).map(|v| (v as usize).min(128)) else {
        return;
    };
    pos += 4;
    for _ in 0..count {
        let Some(clen) = read_u32_le(block, pos).map(|v| v as usize) else {
            break;
        };
        pos += 4;
        if pos + clen > block.len() {
            break;
        }
        let s = String::from_utf8_lossy(&block[pos..pos + clen]);
        if let Some((k, v)) = s.split_once('=') {
            let key = normalize_audio_tag_name(k);
            let val = clean_value(v);
            if !val.is_empty() {
                fields.push((key, val));
            }
        }
        pos += clen;
    }
}

fn normalize_audio_tag_name(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "TITLE" => "Title".into(),
        "ARTIST" => "Artist".into(),
        "ALBUM" => "Album".into(),
        "ALBUMARTIST" => "Album Artist".into(),
        "DATE" | "YEAR" => "Year".into(),
        "TRACKNUMBER" => "Track".into(),
        "GENRE" => "Genre".into(),
        "COMMENT" | "DESCRIPTION" => "Comment".into(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// WAV RIFF parser (`fmt ` + `LIST/INFO`)
// ---------------------------------------------------------------------------
fn parse_wav_info(data: &[u8], fields: &mut Vec<(String, String)>) {
    let mut pos = 12usize;
    let mut byte_rate = 0u32;
    let mut data_bytes = 0u32;
    let mut chunks = 0usize;
    while pos.saturating_add(8) <= data.len() && chunks < 4096 && fields.len() < 256 {
        chunks += 1;
        let id = &data[pos..pos + 4];
        let sz = read_u32_le(data, pos + 4).unwrap_or(0) as usize;
        pos += 8;
        let end = pos.saturating_add(sz).min(data.len());
        let chunk = &data[pos..end];
        if id == b"fmt " && chunk.len() >= 16 {
            let fmt_tag = read_u16_le(chunk, 0).unwrap_or(0);
            let ch = read_u16_le(chunk, 2).unwrap_or(0);
            let sr = read_u32_le(chunk, 4).unwrap_or(0);
            byte_rate = read_u32_le(chunk, 8).unwrap_or(0);
            let bps = read_u16_le(chunk, 14).unwrap_or(0);
            let codec_label = match fmt_tag {
                1 => "PCM".to_string(),
                3 => "IEEE Float".to_string(),
                other => format!("Compressed WAV (0x{other:04X})"),
            };
            fields.push(("Codec".into(), codec_label));
            fields.push(("Sample Rate".into(), format!("{sr} Hz")));
            fields.push(("Channels".into(), ch.to_string()));
            fields.push(("Bits Per Sample".into(), format!("{bps}-bit")));
        } else if id == b"data" {
            data_bytes = sz as u32;
        } else if id == b"LIST" && chunk.len() >= 4 && &chunk[0..4] == b"INFO" {
            let mut p2 = 4usize;
            let mut sub = 0usize;
            while p2.saturating_add(8) <= chunk.len() && sub < 256 && fields.len() < 256 {
                sub += 1;
                let tid = &chunk[p2..p2 + 4];
                let tsz = read_u32_le(chunk, p2 + 4).unwrap_or(0) as usize;
                p2 += 8;
                let tend = p2.saturating_add(tsz).min(chunk.len());
                let val = clean_value(&String::from_utf8_lossy(&chunk[p2..tend]));
                if !val.is_empty() {
                    let label = match tid {
                        b"INAM" => "Title",
                        b"IART" => "Artist",
                        b"IPRD" => "Album",
                        b"ICRD" => "Year",
                        b"IGNR" => "Genre",
                        b"ICMT" => "Comment",
                        b"ISFT" => "Encoder",
                        _ => "",
                    };
                    if !label.is_empty() {
                        fields.push((label.into(), val));
                    }
                }
                p2 = tend + (tsz % 2);
            }
        }
        pos = end + (sz % 2);
    }
    if byte_rate > 0 && data_bytes > 0 {
        fields.push((
            "Duration".into(),
            format!("{:.2} s", data_bytes as f64 / byte_rate as f64),
        ));
    }
}

// ---------------------------------------------------------------------------
// OGG Vorbis / Opus parser
// ---------------------------------------------------------------------------
fn parse_ogg_info(data: &[u8], fields: &mut Vec<(String, String)>) {
    let hdr_window = &data[..data.len().min(256 * 1024)];
    if let Some(pos) = hdr_window.windows(7).position(|w| w == b"\x01vorbis") {
        if pos + 28 <= data.len() {
            let ch = data[pos + 11];
            let sr = read_u32_le(data, pos + 12).unwrap_or(0);
            let br_nom = read_u32_le(data, pos + 20).unwrap_or(0);
            fields.push(("Codec".into(), "Ogg Vorbis".into()));
            fields.push(("Sample Rate".into(), format!("{sr} Hz")));
            fields.push(("Channels".into(), ch.to_string()));
            if br_nom > 0 {
                fields.push(("Bitrate".into(), format!("{} kbps", br_nom / 1000)));
            }
        }
        if let Some(cpos) = data[..data.len().min(256 * 1024)]
            .windows(7)
            .position(|w| w == b"\x03vorbis")
        {
            if cpos + 7 < data.len() {
                parse_vorbis_comment_block(&data[cpos + 7..], fields);
            }
        }
    } else if let Some(pos) = data[..data.len().min(256 * 1024)]
        .windows(8)
        .position(|w| w == b"OpusHead")
    {
        if pos + 16 <= data.len() {
            let ch = data[pos + 9];
            let sr = read_u32_le(data, pos + 12).unwrap_or(0);
            fields.push(("Codec".into(), "Ogg Opus".into()));
            fields.push(("Channels".into(), ch.to_string()));
            if sr > 0 {
                fields.push(("Input Sample Rate".into(), format!("{sr} Hz")));
            }
        }
        if let Some(cpos) = data[..data.len().min(256 * 1024)]
            .windows(8)
            .position(|w| w == b"OpusTags")
        {
            if cpos + 8 < data.len() {
                parse_vorbis_comment_block(&data[cpos + 8..], fields);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// MP4 / M4A `ftyp` + `ilst` box-header walker (skips `mdat` in O(1))
// ---------------------------------------------------------------------------
fn mp4_atom_label(fourcc: &[u8]) -> Option<&'static str> {
    match fourcc {
        b"\xA9nam" => Some("Title"),
        b"\xA9ART" => Some("Artist"),
        b"\xA9alb" => Some("Album"),
        b"aART" => Some("Album Artist"),
        b"\xA9day" => Some("Year"),
        b"\xA9gen" => Some("Genre"),
        b"\xA9cmt" => Some("Comment"),
        b"\xA9too" => Some("Encoder"),
        _ => None,
    }
}

fn walk_mp4_boxes(slice: &[u8], depth: usize, fields: &mut Vec<(String, String)>) {
    if depth > 8 {
        return;
    }
    let mut off = 0usize;
    while off + 8 <= slice.len() {
        let size32 = read_u32_be(slice, off).unwrap_or(0) as usize;
        let fourcc = &slice[off + 4..off + 8];
        let (hdr_len, box_size) = if size32 == 1 {
            if off + 16 > slice.len() {
                break;
            }
            let hi = read_u32_be(slice, off + 8).unwrap_or(0) as u64;
            let lo = read_u32_be(slice, off + 12).unwrap_or(0) as u64;
            let sz64 = (hi << 32) | lo;
            (16usize, sz64.min((slice.len() - off) as u64) as usize)
        } else if size32 == 0 {
            (8usize, slice.len() - off)
        } else {
            (8usize, size32)
        };
        if box_size < hdr_len || off.saturating_add(box_size) > slice.len() {
            break;
        }
        let body = &slice[off + hdr_len..off + box_size];
        match fourcc {
            b"moov" | b"udta" | b"ilst" => {
                walk_mp4_boxes(body, depth + 1, fields);
            }
            b"meta" => {
                // ISO BMFF `meta` is a FullBox with 4 bytes of version/flags before child boxes.
                if body.len() > 4 {
                    walk_mp4_boxes(&body[4..], depth + 1, fields);
                }
            }
            other => {
                if let Some(label) = mp4_atom_label(other) {
                    // Find child `data` box directly inside this iTunes metadata item atom
                    let mut child_off = 0usize;
                    while child_off + 16 <= body.len() {
                        let csz = read_u32_be(body, child_off).unwrap_or(0) as usize;
                        if csz < 8 || child_off.saturating_add(csz) > body.len() {
                            break;
                        }
                        if &body[child_off + 4..child_off + 8] == b"data" && csz > 16 {
                            let val_bytes = &body[child_off + 16..child_off + csz];
                            let val = clean_value(&String::from_utf8_lossy(val_bytes));
                            if !val.is_empty() && !fields.iter().any(|(k, _)| k == label) {
                                fields.push((label.into(), val));
                            }
                            break;
                        }
                        child_off += csz;
                    }
                }
            }
        }
        off += box_size;
    }
}

fn parse_mp4_audio_info(data: &[u8], fields: &mut Vec<(String, String)>) {
    if data.len() >= 12 {
        let brand = clean_value(&String::from_utf8_lossy(&data[8..12]));
        if !brand.is_empty() {
            fields.push(("Major Brand".into(), brand));
        }
    }
    walk_mp4_boxes(data, 0, fields);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_mp3_id3v2_and_compares_tags() {
        let make_mp3 = |title: &str, artist: &str| {
            let mut frames = Vec::new();
            let push_frame = |buf: &mut Vec<u8>, id: &[u8; 4], val: &str| {
                let mut payload = vec![3u8]; // UTF-8
                payload.extend_from_slice(val.as_bytes());
                buf.extend_from_slice(id);
                buf.extend_from_slice(&(payload.len() as u32).to_be_bytes());
                buf.extend_from_slice(&[0, 0]);
                buf.extend_from_slice(&payload);
            };
            push_frame(&mut frames, b"TIT2", title);
            push_frame(&mut frames, b"TPE1", artist);
            let sz = frames.len();
            let mut out = Vec::new();
            out.extend_from_slice(b"ID3");
            out.extend_from_slice(&[3, 0, 0]); // ID3v2.3.0
            out.push(((sz >> 21) & 0x7F) as u8);
            out.push(((sz >> 14) & 0x7F) as u8);
            out.push(((sz >> 7) & 0x7F) as u8);
            out.push((sz & 0x7F) as u8);
            out.extend_from_slice(&frames);
            // Append one MPEG-1 Layer III 128kbps 44.1kHz Stereo frame header
            out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00, 0, 0, 0, 0]);
            out
        };

        let left_bytes = make_mp3("Sunrise", "ClearDiff Band");
        let right_bytes = make_mp3("Sunset", "ClearDiff Band");
        let l = inspect_file_info_bytes("a.mp3", &left_bytes, left_bytes.len() as u64, "h1".into());
        let r =
            inspect_file_info_bytes("b.mp3", &right_bytes, right_bytes.len() as u64, "h2".into());
        assert_eq!(l.format, "MP3 Audio");
        let cmp = build_file_info_compare(l, r);
        assert!(cmp.rows.iter().any(|row| row.label == "Title" && row.differs));
        assert!(cmp.rows.iter().any(|row| row.label == "Artist" && !row.differs));
        assert!(cmp.rows.iter().any(|row| row.label == "Bitrate" && row.left.as_deref() == Some("128 kbps")));
    }

    #[test]
    fn parses_synthetic_elf_and_wav_metadata() {
        let mut elf = vec![0u8; 64];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2; // 64-bit
        elf[5] = 1; // little endian
        elf[7] = 3; // Linux
        elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
        elf[18..20].copy_from_slice(&0x3Eu16.to_le_bytes()); // x86_64
        elf[60..62].copy_from_slice(&24u16.to_le_bytes()); // 24 sections
        let info = inspect_file_info_bytes("libapp.so", &elf, 64, "abc".into());
        assert_eq!(info.format, "ELF Binary");
        assert!(info.fields.iter().any(|(k, v)| k == "Architecture" && v == "x86_64"));
        assert!(info.fields.iter().any(|(k, v)| k == "Sections" && v == "24"));

        // Synthetic WAV
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&36u32.to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
        wav.extend_from_slice(&48000u32.to_le_bytes()); // 48kHz
        wav.extend_from_slice(&192000u32.to_le_bytes()); // byte rate
        wav.extend_from_slice(&4u16.to_le_bytes()); // block align
        wav.extend_from_slice(&16u16.to_le_bytes()); // 16-bit
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&192000u32.to_le_bytes());
        let winfo = inspect_file_info_bytes("clip.wav", &wav, wav.len() as u64, "def".into());
        assert_eq!(winfo.format, "WAV Audio");
        assert!(winfo.fields.iter().any(|(k, v)| k == "Sample Rate" && v == "48000 Hz"));
        assert!(winfo.fields.iter().any(|(k, v)| k == "Duration" && v == "1.00 s"));
    }
}

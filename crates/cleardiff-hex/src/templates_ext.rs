//! Extended built-in binary structure parsers and declarative user JSON struct templates.
//!
//! Built-in parsers wired into [`crate::inspect_binary_structure_bytes`]:
//! - SQLite 3 (`SQLite format 3\0`)
//! - WASM (`\0asm`)
//! - PCAP (`0xd4c3b2a1` / `0xa1b2c3d4` and nanosecond variants)
//! - JPEG (`FF D8 FF`)
//! - MP4 / ISOBMFF (`ftyp` container box tree)
//! - Android DEX (`dex\n035\0`..`041\0`)
//! - X.509 / ASN.1 DER (`0x30 ...` TLV sequence)
//!
//! Custom declarative JSON struct templates via [`parse_binary_with_custom_template`].

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::Path;

use cleardiff_core::{clean_display_path, validate_path, CoreError, CoreResult};

use crate::{
    field_node, format_hex_preview, read_u16_be, read_u16_endian, read_u32_be, read_u32_endian,
    read_u32_le, read_u64_be, read_up_to, BinaryFieldNode, BinaryStructureReport,
};

pub const MAX_CUSTOM_TEMPLATE_FIELDS: usize = 512;
const MAX_CUSTOM_TEMPLATE_JSON_BYTES: usize = 512 * 1024;
const MAX_CUSTOM_TEMPLATE_FIELD_LEN: usize = 1024 * 1024;

// ---------------------------------------------------------------------------
// Extended Built-In Binary Structure Parsers
// ---------------------------------------------------------------------------

/// Attempts all extended built-in binary structure parsers in deterministic priority order.
pub(crate) fn inspect_extended_binary_structure(
    data: &[u8],
) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    parse_sqlite3_structure(data)
        .or_else(|| parse_wasm_structure(data))
        .or_else(|| parse_pcap_structure(data))
        .or_else(|| parse_jpeg_structure(data))
        .or_else(|| parse_mp4_isobmff_structure(data))
        .or_else(|| parse_dex_structure(data))
        .or_else(|| parse_x509_der_structure(data))
}

fn parse_sqlite3_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    const MAGIC: &[u8; 16] = b"SQLite format 3\0";
    if data.len() < 100 || &data[0..16] != MAGIC {
        return None;
    }

    let raw_page_size = read_u16_be(data, 16)?;
    let page_size: u32 = if raw_page_size == 1 {
        65536
    } else {
        u32::from(raw_page_size)
    };
    let write_ver = data[18];
    let read_ver = data[19];
    let reserved_space = data[20];
    let change_counter = read_u32_be(data, 24)?;
    let db_pages = read_u32_be(data, 28)?;
    let freelist_trunk = read_u32_be(data, 32)?;
    let freelist_count = read_u32_be(data, 36)?;
    let schema_cookie = read_u32_be(data, 40)?;
    let schema_format = read_u32_be(data, 44)?;
    let text_encoding = read_u32_be(data, 56)?;
    let user_version = read_u32_be(data, 60)?;
    let app_id = read_u32_be(data, 68)?;
    let valid_for = read_u32_be(data, 92)?;
    let sqlite_ver = read_u32_be(data, 96)?;

    let encoding_name = match text_encoding {
        1 => "UTF-8",
        2 => "UTF-16le",
        3 => "UTF-16be",
        _ => "Unknown",
    };
    let journal_mode = |v: u8| match v {
        1 => "Legacy (Rollback Journal)",
        2 => "WAL",
        _ => "Unknown",
    };
    let ver_major = sqlite_ver / 1_000_000;
    let ver_minor = (sqlite_ver / 1_000) % 1_000;
    let ver_patch = sqlite_ver % 1_000;

    let header_children = vec![
        field_node("Header String", 0, 16, "SQLite format 3\\0", "ascii", Vec::new()),
        field_node("Page Size", 16, 2, format!("{page_size} B"), "u16", Vec::new()),
        field_node(
            "Write Version",
            18,
            1,
            format!("{} ({write_ver})", journal_mode(write_ver)),
            "u8",
            Vec::new(),
        ),
        field_node(
            "Read Version",
            19,
            1,
            format!("{} ({read_ver})", journal_mode(read_ver)),
            "u8",
            Vec::new(),
        ),
        field_node("Reserved Space", 20, 1, format!("{reserved_space} B"), "u8", Vec::new()),
        field_node("File Change Counter", 24, 4, change_counter.to_string(), "u32", Vec::new()),
        field_node("Database Size (Pages)", 28, 4, format!("{db_pages} page(s)"), "u32", Vec::new()),
        field_node("First Freelist Trunk", 32, 4, freelist_trunk.to_string(), "u32", Vec::new()),
        field_node("Total Freelist Pages", 36, 4, freelist_count.to_string(), "u32", Vec::new()),
        field_node("Schema Cookie", 40, 4, schema_cookie.to_string(), "u32", Vec::new()),
        field_node("Schema Format", 44, 4, schema_format.to_string(), "u32", Vec::new()),
        field_node(
            "Text Encoding",
            56,
            4,
            format!("{encoding_name} ({text_encoding})"),
            "u32",
            Vec::new(),
        ),
        field_node("User Version", 60, 4, user_version.to_string(), "u32", Vec::new()),
        field_node("Application ID", 68, 4, format!("0x{app_id:08X}"), "u32", Vec::new()),
        field_node("Version-Valid-For", 92, 4, valid_for.to_string(), "u32", Vec::new()),
        field_node(
            "SQLite Version",
            96,
            4,
            format!("{ver_major}.{ver_minor}.{ver_patch} ({sqlite_ver})"),
            "u32",
            Vec::new(),
        ),
    ];

    let mut nodes = vec![field_node(
        "SQLite Database Header",
        0,
        100,
        format!(
            "PageSize={page_size} B, {db_pages} page(s), {encoding_name}, v{ver_major}.{ver_minor}.{ver_patch}"
        ),
        "struct",
        header_children,
    )];

    // Inspect Page 1 B-tree header immediately following the 100-byte database header if present.
    if data.len() >= 108 {
        let ptype = data[100];
        let ptype_name = match ptype {
            0x02 => "Index Interior B-tree",
            0x05 => "Table Interior B-tree",
            0x0A => "Index Leaf B-tree",
            0x0D => "Table Leaf B-tree",
            _ => "Unknown Page Type",
        };
        let btree_hdr_len: u64 = if matches!(ptype, 0x02 | 0x05) { 12 } else { 8 };
        if 100 + btree_hdr_len as usize <= data.len() {
            let cell_count = read_u16_be(data, 103).unwrap_or(0);
            let cell_content = read_u16_be(data, 105).unwrap_or(0);
            nodes.push(field_node(
                "Page 1 B-Tree Header",
                100,
                btree_hdr_len,
                format!("{ptype_name}, {cell_count} cell(s)"),
                "struct",
                vec![
                    field_node(
                        "PageType",
                        100,
                        1,
                        format!("{ptype_name} (0x{ptype:02X})"),
                        "u8",
                        Vec::new(),
                    ),
                    field_node("CellCount", 103, 2, cell_count.to_string(), "u16", Vec::new()),
                    field_node(
                        "CellContentStart",
                        105,
                        2,
                        format!("0x{cell_content:04X}"),
                        "u16",
                        Vec::new(),
                    ),
                ],
            ));
        }
    }

    Some(("SQLite 3 Database", nodes))
}

fn read_uleb128_u32(data: &[u8], pos: &mut usize) -> Option<u32> {
    let mut val = 0u32;
    let mut shift = 0u32;
    for _ in 0..5 {
        let &b = data.get(*pos)?;
        *pos += 1;
        val |= u32::from(b & 0x7F).checked_shl(shift)?;
        if (b & 0x80) == 0 {
            return Some(val);
        }
        shift += 7;
    }
    None
}

fn parse_wasm_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 8 || &data[0..4] != b"\0asm" {
        return None;
    }
    let version = read_u32_le(data, 4)?;
    let header_node = field_node(
        "WASM Header",
        0,
        8,
        format!("\\0asm, version {version}"),
        "struct",
        vec![
            field_node("Magic", 0, 4, "00 61 73 6D (\\0asm)", "bytes[4]", Vec::new()),
            field_node("Version", 4, 4, version.to_string(), "u32", Vec::new()),
        ],
    );

    let mut sections = Vec::new();
    let mut pos = 8usize;
    while pos < data.len() && sections.len() < 64 {
        let sec_start = pos;
        let sec_id = data[pos];
        pos += 1;
        let Some(sec_size_u32) = read_uleb128_u32(data, &mut pos) else {
            break;
        };
        let sec_size = sec_size_u32 as usize;
        let payload_start = pos;
        let Some(sec_end) = payload_start.checked_add(sec_size) else {
            break;
        };
        let sec_name = match sec_id {
            0 => "Custom",
            1 => "Type",
            2 => "Import",
            3 => "Function",
            4 => "Table",
            5 => "Memory",
            6 => "Global",
            7 => "Export",
            8 => "Start",
            9 => "Element",
            10 => "Code",
            11 => "Data",
            12 => "DataCount",
            _ => "Unknown",
        };

        let mut detail = format!("{sec_size} B");
        let mut children = vec![
            field_node(
                "SectionId",
                sec_start as u64,
                1,
                format!("{sec_name} ({sec_id})"),
                "u8",
                Vec::new(),
            ),
            field_node(
                "PayloadSize",
                (sec_start + 1) as u64,
                (payload_start - sec_start - 1) as u64,
                format!("{sec_size} B"),
                "uleb128",
                Vec::new(),
            ),
        ];

        if sec_end <= data.len() {
            if sec_id == 0 {
                let mut np = payload_start;
                if let Some(name_len) = read_uleb128_u32(data, &mut np) {
                    let nlen = name_len as usize;
                    if let Some(name_end) = np.checked_add(nlen).filter(|&e| e <= sec_end) {
                        let custom_name = String::from_utf8_lossy(&data[np..name_end]).into_owned();
                        detail = format!("\"{custom_name}\" ({sec_size} B)");
                        children.push(field_node(
                            "Name",
                            np as u64,
                            nlen as u64,
                            custom_name,
                            "utf8",
                            Vec::new(),
                        ));
                    }
                }
            } else if matches!(sec_id, 1..=7 | 9..=11) {
                let mut cp = payload_start;
                if let Some(item_count) = read_uleb128_u32(data, &mut cp) {
                    detail = format!("{item_count} item(s), {sec_size} B");
                    children.push(field_node(
                        "EntryCount",
                        payload_start as u64,
                        (cp - payload_start) as u64,
                        item_count.to_string(),
                        "uleb128",
                        Vec::new(),
                    ));
                }
            }
        } else {
            detail = format!("{sec_size} B (truncated)");
        }

        let total_len = (payload_start - sec_start) as u64 + sec_size as u64;
        sections.push(field_node(
            format!("Section #{id_idx} {sec_name}", id_idx = sections.len()),
            sec_start as u64,
            total_len,
            detail,
            "section",
            children,
        ));
        if sec_end > data.len() {
            break;
        }
        pos = sec_end;
    }

    let mut nodes = vec![header_node];
    if !sections.is_empty() {
        let disp = format!("{} section(s)", sections.len());
        nodes.push(field_node(
            "WASM Sections",
            8,
            data.len().saturating_sub(8) as u64,
            disp,
            "array",
            sections,
        ));
    }

    Some(("WASM Module", nodes))
}

fn parse_pcap_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 24 {
        return None;
    }
    let magic_be = read_u32_be(data, 0)?;
    let (big_endian, precision) = match magic_be {
        0xD4C3_B2A1 => (false, "microseconds"),
        0xA1B2_C3D4 => (true, "microseconds"),
        0x4D3C_B2A1 => (false, "nanoseconds"),
        0xA1B2_3C4D => (true, "nanoseconds"),
        _ => return None,
    };

    let ver_major = read_u16_endian(data, 4, big_endian)?;
    let ver_minor = read_u16_endian(data, 6, big_endian)?;
    let thiszone = read_u32_endian(data, 8, big_endian)? as i32;
    let sigfigs = read_u32_endian(data, 12, big_endian)?;
    let snaplen = read_u32_endian(data, 16, big_endian)?;
    let network = read_u32_endian(data, 20, big_endian)?;

    let link_name = match network {
        0 => "BSD Loopback",
        1 => "Ethernet",
        101 => "Raw IP",
        105 => "IEEE 802.11",
        113 => "Linux SLL",
        228 => "IPv4",
        229 => "IPv6",
        _ => "Other",
    };

    let endian_label = if big_endian { "Big-Endian" } else { "Little-Endian" };
    let global_hdr = field_node(
        "PCAP Global Header",
        0,
        24,
        format!("v{ver_major}.{ver_minor}, {endian_label}, {link_name}, snaplen={snaplen}"),
        "struct",
        vec![
            field_node(
                "MagicNumber",
                0,
                4,
                format!("0x{magic_be:08X} ({endian_label}, {precision})"),
                "u32",
                Vec::new(),
            ),
            field_node("VersionMajor", 4, 2, ver_major.to_string(), "u16", Vec::new()),
            field_node("VersionMinor", 6, 2, ver_minor.to_string(), "u16", Vec::new()),
            field_node("ThisZone", 8, 4, thiszone.to_string(), "i32", Vec::new()),
            field_node("SigFigs", 12, 4, sigfigs.to_string(), "u32", Vec::new()),
            field_node("SnapLen", 16, 4, format!("{snaplen} B"), "u32", Vec::new()),
            field_node(
                "Network",
                20,
                4,
                format!("{link_name} ({network})"),
                "u32",
                Vec::new(),
            ),
        ],
    );

    let mut packets = Vec::new();
    let mut pos = 24usize;
    while pos + 16 <= data.len() && packets.len() < 64 {
        let ts_sec = read_u32_endian(data, pos, big_endian).unwrap_or(0);
        let ts_sub = read_u32_endian(data, pos + 4, big_endian).unwrap_or(0);
        let incl_len = read_u32_endian(data, pos + 8, big_endian).unwrap_or(0) as usize;
        let orig_len = read_u32_endian(data, pos + 12, big_endian).unwrap_or(0);
        let Some(next) = (pos + 16).checked_add(incl_len) else {
            break;
        };
        let truncated = next > data.len();
        packets.push(field_node(
            format!("Packet #{}", packets.len()),
            pos as u64,
            16 + incl_len as u64,
            format!(
                "ts={ts_sec}.{ts_sub:06}, cap={incl_len} B, orig={orig_len} B{}",
                if truncated { " (truncated)" } else { "" }
            ),
            "packet",
            vec![
                field_node("ts_sec", pos as u64, 4, ts_sec.to_string(), "u32", Vec::new()),
                field_node("ts_subsec", (pos + 4) as u64, 4, ts_sub.to_string(), "u32", Vec::new()),
                field_node("incl_len", (pos + 8) as u64, 4, format!("{incl_len} B"), "u32", Vec::new()),
                field_node("orig_len", (pos + 12) as u64, 4, format!("{orig_len} B"), "u32", Vec::new()),
            ],
        ));
        if truncated {
            break;
        }
        pos = next;
    }

    let mut nodes = vec![global_hdr];
    if !packets.is_empty() {
        let disp = format!("{} packet(s)", packets.len());
        nodes.push(field_node(
            "Packet Records",
            24,
            data.len().saturating_sub(24) as u64,
            disp,
            "array",
            packets,
        ));
    }

    Some(("PCAP Packet Capture", nodes))
}

fn parse_jpeg_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 || data[2] != 0xFF {
        return None;
    }

    let mut segments = vec![field_node(
        "SOI (Start of Image)",
        0,
        2,
        "FF D8",
        "marker",
        Vec::new(),
    )];

    let mut pos = 2usize;
    while pos + 2 <= data.len() && segments.len() < 128 {
        if data[pos] != 0xFF {
            break;
        }
        let marker_start = pos;
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;

        if marker == 0x00 {
            continue;
        }
        // Standalone markers without a 2-byte length field
        if marker == 0xD9 {
            segments.push(field_node(
                "EOI (End of Image)",
                marker_start as u64,
                (pos - marker_start) as u64,
                "FF D9",
                "marker",
                Vec::new(),
            ));
            break;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            segments.push(field_node(
                format!("Marker 0xFF{marker:02X}"),
                marker_start as u64,
                (pos - marker_start) as u64,
                format!("FF {marker:02X}"),
                "marker",
                Vec::new(),
            ));
            continue;
        }

        let Some(seg_len) = read_u16_be(data, pos).map(usize::from) else {
            break;
        };
        if seg_len < 2 {
            break;
        }
        let payload_start = pos + 2;
        let Some(seg_end) = pos.checked_add(seg_len) else {
            break;
        };
        let payload_end = seg_end.min(data.len());
        let payload = if payload_start <= payload_end {
            &data[payload_start..payload_end]
        } else {
            &[]
        };

        let marker_name = match marker {
            0xC0 => "SOF0 (Baseline DCT)",
            0xC1 => "SOF1 (Extended Sequential)",
            0xC2 => "SOF2 (Progressive DCT)",
            0xC4 => "DHT (Huffman Table)",
            0xDA => "SOS (Start of Scan)",
            0xDB => "DQT (Quantization Table)",
            0xDD => "DRI (Restart Interval)",
            0xE0 => "APP0 (JFIF)",
            0xE1 => "APP1 (EXIF/XMP)",
            0xE2..=0xEF => "APPn",
            0xFE => "COM (Comment)",
            _ => "Segment",
        };

        let mut children = vec![
            field_node(
                "Marker",
                marker_start as u64,
                (pos - marker_start) as u64,
                format!("FF {marker:02X}"),
                "u16",
                Vec::new(),
            ),
            field_node("Length", pos as u64, 2, format!("{seg_len} B"), "u16", Vec::new()),
        ];

        let mut summary = format!("{seg_len} B");
        if matches!(marker, 0xC0..=0xC3) && payload.len() >= 6 {
            let precision = payload[0];
            let height = read_u16_be(payload, 1).unwrap_or(0);
            let width = read_u16_be(payload, 3).unwrap_or(0);
            let comps = payload[5];
            summary = format!("{width}x{height} px, {precision}-bit, {comps} ch");
            children.push(field_node("Precision", payload_start as u64, 1, format!("{precision}-bit"), "u8", Vec::new()));
            children.push(field_node("Height", (payload_start + 1) as u64, 2, format!("{height} px"), "u16", Vec::new()));
            children.push(field_node("Width", (payload_start + 3) as u64, 2, format!("{width} px"), "u16", Vec::new()));
            children.push(field_node("Components", (payload_start + 5) as u64, 1, comps.to_string(), "u8", Vec::new()));
        } else if marker == 0xE0 && payload.len() >= 7 && &payload[0..5] == b"JFIF\0" {
            let maj = payload[5];
            let min = payload[6];
            summary = format!("JFIF v{maj}.{min:02}, {seg_len} B");
            children.push(field_node("Identifier", payload_start as u64, 5, "JFIF\\0", "ascii", Vec::new()));
            children.push(field_node("Version", (payload_start + 5) as u64, 2, format!("{maj}.{min:02}"), "u16", Vec::new()));
        } else if marker == 0xE1 && !payload.is_empty() {
            let nul = payload.iter().position(|&b| b == 0).unwrap_or(payload.len().min(32));
            let tag = String::from_utf8_lossy(&payload[..nul]).into_owned();
            if !tag.is_empty() {
                summary = format!("{tag} ({seg_len} B)");
            }
        } else if marker == 0xFE && !payload.is_empty() {
            let text = String::from_utf8_lossy(&payload[..payload.len().min(48)]).into_owned();
            summary = format!("\"{text}\" ({seg_len} B)");
        }

        segments.push(field_node(
            format!("{marker_name} (0xFF{marker:02X})"),
            marker_start as u64,
            (pos - marker_start + seg_len) as u64,
            summary,
            "segment",
            children,
        ));

        if marker == 0xDA || seg_end > data.len() {
            // Entropy-coded scan stream follows SOS; record trailing EOI if visible at end of buffer.
            if data.len() >= 2 && data[data.len() - 2] == 0xFF && data[data.len() - 1] == 0xD9 {
                segments.push(field_node(
                    "EOI (End of Image)",
                    (data.len() - 2) as u64,
                    2,
                    "FF D9",
                    "marker",
                    Vec::new(),
                ));
            }
            break;
        }
        pos = seg_end;
    }

    Some(("JPEG Image", segments))
}

fn is_mp4_container_box(fourcc: &[u8; 4]) -> bool {
    matches!(
        fourcc,
        b"moov"
            | b"trak"
            | b"mdia"
            | b"minf"
            | b"stbl"
            | b"edts"
            | b"dinf"
            | b"udta"
            | b"mvex"
            | b"moof"
            | b"traf"
    )
}

fn parse_mp4_boxes(
    data: &[u8],
    start: usize,
    end: usize,
    depth: usize,
    budget: &mut usize,
) -> Vec<BinaryFieldNode> {
    let mut nodes = Vec::new();
    if depth > 5 || *budget == 0 {
        return nodes;
    }
    let mut pos = start;
    while pos + 8 <= end && *budget > 0 {
        let size32 = match read_u32_be(data, pos) {
            Some(v) => v,
            None => break,
        };
        let fourcc_bytes: [u8; 4] = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        if !fourcc_bytes
            .iter()
            .all(|&b| (0x20..=0x7E).contains(&b) || b == 0xA9)
        {
            break;
        }
        let fourcc = String::from_utf8_lossy(&fourcc_bytes).into_owned();

        let (box_size, hdr_len) = if size32 == 1 {
            let Some(ext) = read_u64_be(data, pos + 8) else {
                break;
            };
            let Ok(sz) = usize::try_from(ext) else {
                break;
            };
            (sz, 16usize)
        } else if size32 == 0 {
            (end - pos, 8usize)
        } else {
            (size32 as usize, 8usize)
        };

        if box_size < hdr_len {
            break;
        }
        let Some(box_end_raw) = pos.checked_add(box_size) else {
            break;
        };
        let truncated = box_end_raw > end;
        let box_end = box_end_raw.min(end);
        let payload_start = pos + hdr_len;
        let payload = &data[payload_start..box_end];

        *budget -= 1;

        let mut summary = format!("{box_size} B{}", if truncated { " (truncated)" } else { "" });
        let mut children = Vec::new();

        if &fourcc_bytes == b"ftyp" && payload.len() >= 8 {
            let major = String::from_utf8_lossy(&payload[0..4]).into_owned();
            let minor = read_u32_be(payload, 4).unwrap_or(0);
            let mut compat = Vec::new();
            let mut cp = 8usize;
            while cp + 4 <= payload.len() && compat.len() < 16 {
                compat.push(String::from_utf8_lossy(&payload[cp..cp + 4]).into_owned());
                cp += 4;
            }
            summary = format!("brand='{major}', minor={minor}, compat=[{}]", compat.join(", "));
            children.push(field_node("MajorBrand", payload_start as u64, 4, major, "char[4]", Vec::new()));
            children.push(field_node("MinorVersion", (payload_start + 4) as u64, 4, minor.to_string(), "u32", Vec::new()));
            if !compat.is_empty() {
                children.push(field_node(
                    "CompatibleBrands",
                    (payload_start + 8) as u64,
                    (compat.len() * 4) as u64,
                    compat.join(", "),
                    "char[4][]",
                    Vec::new(),
                ));
            }
        } else if &fourcc_bytes == b"mvhd" && payload.len() >= 20 {
            let version = payload[0];
            if version == 0 && payload.len() >= 20 {
                let timescale = read_u32_be(payload, 12).unwrap_or(0);
                let duration = read_u32_be(payload, 16).unwrap_or(0);
                summary = format!("v0, timescale={timescale}, duration={duration}");
                children.push(field_node("Version", payload_start as u64, 1, "0", "u8", Vec::new()));
                children.push(field_node("Timescale", (payload_start + 12) as u64, 4, timescale.to_string(), "u32", Vec::new()));
                children.push(field_node("Duration", (payload_start + 16) as u64, 4, duration.to_string(), "u32", Vec::new()));
            } else if version == 1 && payload.len() >= 32 {
                let timescale = read_u32_be(payload, 20).unwrap_or(0);
                let duration = read_u64_be(payload, 24).unwrap_or(0);
                summary = format!("v1, timescale={timescale}, duration={duration}");
                children.push(field_node("Version", payload_start as u64, 1, "1", "u8", Vec::new()));
                children.push(field_node("Timescale", (payload_start + 20) as u64, 4, timescale.to_string(), "u32", Vec::new()));
                children.push(field_node("Duration", (payload_start + 24) as u64, 8, duration.to_string(), "u64", Vec::new()));
            }
        } else if is_mp4_container_box(&fourcc_bytes) && !truncated {
            children = parse_mp4_boxes(data, payload_start, box_end, depth + 1, budget);
            if !children.is_empty() {
                summary = format!("{} child box(es), {box_size} B", children.len());
            }
        }

        nodes.push(field_node(
            format!("Box '{fourcc}'"),
            pos as u64,
            box_size as u64,
            summary,
            "isobmff_box",
            children,
        ));

        if truncated {
            break;
        }
        pos = box_end;
    }
    nodes
}

fn parse_mp4_isobmff_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 12 || &data[4..8] != b"ftyp" {
        return None;
    }
    let first_size = read_u32_be(data, 0)? as usize;
    if first_size != 0 && first_size != 1 && (first_size < 12 || first_size > data.len()) {
        return None;
    }
    let mut budget = 128usize;
    let boxes = parse_mp4_boxes(data, 0, data.len(), 0, &mut budget);
    if boxes.is_empty() {
        return None;
    }
    Some(("MP4 / ISOBMFF Container", boxes))
}

fn parse_dex_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 112 || &data[0..4] != b"dex\n" || data[7] != 0 {
        return None;
    }
    if !data[4..7].iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let ver_str = std::str::from_utf8(&data[4..7]).ok()?;
    let ver_num: u32 = ver_str.parse().ok()?;
    if !(35..=41).contains(&ver_num) {
        return None;
    }

    let endian_raw_le = read_u32_le(data, 40)?;
    let big_endian = match endian_raw_le {
        0x1234_5678 => false,
        0x7856_3412 => true,
        _ => false,
    };

    let checksum = read_u32_endian(data, 8, big_endian)?;
    let file_size = read_u32_endian(data, 32, big_endian)?;
    let header_size = read_u32_endian(data, 36, big_endian)?;
    let map_off = read_u32_endian(data, 52, big_endian)?;
    let string_ids_size = read_u32_endian(data, 56, big_endian)?;
    let string_ids_off = read_u32_endian(data, 60, big_endian)?;
    let type_ids_size = read_u32_endian(data, 64, big_endian)?;
    let type_ids_off = read_u32_endian(data, 68, big_endian)?;
    let proto_ids_size = read_u32_endian(data, 72, big_endian)?;
    let proto_ids_off = read_u32_endian(data, 76, big_endian)?;
    let field_ids_size = read_u32_endian(data, 80, big_endian)?;
    let field_ids_off = read_u32_endian(data, 84, big_endian)?;
    let method_ids_size = read_u32_endian(data, 88, big_endian)?;
    let method_ids_off = read_u32_endian(data, 92, big_endian)?;
    let class_defs_size = read_u32_endian(data, 96, big_endian)?;
    let class_defs_off = read_u32_endian(data, 100, big_endian)?;
    let data_size = read_u32_endian(data, 104, big_endian)?;
    let data_off = read_u32_endian(data, 108, big_endian)?;

    let header_children = vec![
        field_node("Magic", 0, 8, format!("dex\\n{ver_str}\\0"), "ascii", Vec::new()),
        field_node("Checksum (Adler-32)", 8, 4, format!("0x{checksum:08X}"), "u32", Vec::new()),
        field_node(
            "SHA-1 Signature",
            12,
            20,
            format_hex_preview(&data[12..32], 20),
            "bytes[20]",
            Vec::new(),
        ),
        field_node("FileSize", 32, 4, format!("{file_size} B"), "u32", Vec::new()),
        field_node("HeaderSize", 36, 4, format!("{header_size} B"), "u32", Vec::new()),
        field_node(
            "EndianTag",
            40,
            4,
            format!(
                "0x{endian_raw_le:08X} ({})",
                if big_endian { "Big-Endian" } else { "Little-Endian" }
            ),
            "u32",
            Vec::new(),
        ),
        field_node("MapOffset", 52, 4, format!("0x{map_off:08X}"), "u32", Vec::new()),
        field_node(
            "StringIDs",
            56,
            8,
            format!("{string_ids_size} items @ 0x{string_ids_off:X}"),
            "section_ref",
            Vec::new(),
        ),
        field_node(
            "TypeIDs",
            64,
            8,
            format!("{type_ids_size} items @ 0x{type_ids_off:X}"),
            "section_ref",
            Vec::new(),
        ),
        field_node(
            "ProtoIDs",
            72,
            8,
            format!("{proto_ids_size} items @ 0x{proto_ids_off:X}"),
            "section_ref",
            Vec::new(),
        ),
        field_node(
            "FieldIDs",
            80,
            8,
            format!("{field_ids_size} items @ 0x{field_ids_off:X}"),
            "section_ref",
            Vec::new(),
        ),
        field_node(
            "MethodIDs",
            88,
            8,
            format!("{method_ids_size} items @ 0x{method_ids_off:X}"),
            "section_ref",
            Vec::new(),
        ),
        field_node(
            "ClassDefs",
            96,
            8,
            format!("{class_defs_size} class(es) @ 0x{class_defs_off:X}"),
            "section_ref",
            Vec::new(),
        ),
        field_node(
            "DataSection",
            104,
            8,
            format!("{data_size} B @ 0x{data_off:X}"),
            "section_ref",
            Vec::new(),
        ),
    ];

    let nodes = vec![field_node(
        "DEX File Header",
        0,
        112,
        format!(
            "DEX v{ver_str}, {class_defs_size} class(es), {method_ids_size} method(s), {string_ids_size} string(s)"
        ),
        "struct",
        header_children,
    )];

    Some(("Android DEX Executable", nodes))
}

fn decode_der_oid(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let first = bytes[0];
    let mut arcs = vec![u64::from(first / 40), u64::from(first % 40)];
    let mut idx = 1usize;
    while idx < bytes.len() {
        let mut val = 0u64;
        let mut count = 0usize;
        loop {
            let &b = bytes.get(idx)?;
            idx += 1;
            count += 1;
            if count > 9 {
                return None;
            }
            val = (val << 7) | u64::from(b & 0x7F);
            if (b & 0x80) == 0 {
                break;
            }
        }
        arcs.push(val);
    }
    let dotted = arcs
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".");
    let friendly = match dotted.as_str() {
        "1.2.840.113549.1.1.1" => Some("rsaEncryption"),
        "1.2.840.113549.1.1.5" => Some("sha1WithRSAEncryption"),
        "1.2.840.113549.1.1.11" => Some("sha256WithRSAEncryption"),
        "1.2.840.113549.1.1.12" => Some("sha384WithRSAEncryption"),
        "1.2.840.113549.1.1.13" => Some("sha512WithRSAEncryption"),
        "1.2.840.10045.2.1" => Some("ecPublicKey"),
        "1.2.840.10045.4.3.2" => Some("ecdsa-with-SHA256"),
        "2.5.4.3" => Some("commonName (CN)"),
        "2.5.4.6" => Some("countryName (C)"),
        "2.5.4.10" => Some("organizationName (O)"),
        "2.5.4.11" => Some("organizationalUnitName (OU)"),
        "2.5.29.17" => Some("subjectAltName"),
        "2.5.29.19" => Some("basicConstraints"),
        _ => None,
    };
    Some(match friendly {
        Some(name) => format!("{dotted} ({name})"),
        None => dotted,
    })
}

fn parse_der_length(data: &[u8], pos: usize) -> Option<(usize, usize)> {
    let &first = data.get(pos)?;
    if first < 0x80 {
        return Some((usize::from(first), 1));
    }
    if first == 0x80 {
        return None; // Indefinite length is BER, not strict DER
    }
    let num_bytes = usize::from(first & 0x7F);
    if num_bytes == 0 || num_bytes > 4 {
        return None;
    }
    let slice = data.get(pos + 1..pos + 1 + num_bytes)?;
    // Strict DER forbids leading zero length bytes and non-minimal encodings
    if slice[0] == 0 {
        return None;
    }
    let mut len = 0usize;
    for &b in slice {
        len = (len << 8) | usize::from(b);
    }
    if len < 0x80 {
        return None;
    }
    Some((len, 1 + num_bytes))
}

fn parse_der_tlv(
    data: &[u8],
    offset: usize,
    end: usize,
    depth: usize,
    budget: &mut usize,
) -> Option<(BinaryFieldNode, usize)> {
    if offset >= end || depth > 8 || *budget == 0 {
        return None;
    }
    let tag = data[offset];
    if (tag & 0x1F) == 0x1F {
        return None; // High-tag-number form not expected in standard X.509 DER
    }
    let (content_len, len_bytes) = parse_der_length(data, offset + 1)?;
    let content_start = offset + 1 + len_bytes;
    let tlv_end = content_start.checked_add(content_len)?;
    if tlv_end > end {
        return None;
    }
    *budget -= 1;

    let content = &data[content_start..tlv_end];
    let is_constructed = (tag & 0x20) != 0;
    let tag_class = tag >> 6;
    let tag_num = tag & 0x1F;

    let tag_name = match (tag_class, tag) {
        (0, 0x01) => "BOOLEAN".to_string(),
        (0, 0x02) => "INTEGER".to_string(),
        (0, 0x03) => "BIT STRING".to_string(),
        (0, 0x04) => "OCTET STRING".to_string(),
        (0, 0x05) => "NULL".to_string(),
        (0, 0x06) => "OBJECT IDENTIFIER".to_string(),
        (0, 0x0C) => "UTF8String".to_string(),
        (0, 0x13) => "PrintableString".to_string(),
        (0, 0x16) => "IA5String".to_string(),
        (0, 0x17) => "UTCTime".to_string(),
        (0, 0x18) => "GeneralizedTime".to_string(),
        (0, 0x30) => "SEQUENCE".to_string(),
        (0, 0x31) => "SET".to_string(),
        (2, _) => format!("[{tag_num}]"),
        _ => format!("TAG 0x{tag:02X}"),
    };

    if is_constructed {
        let mut children = Vec::new();
        let mut child_pos = content_start;
        while child_pos < tlv_end && *budget > 0 {
            let (child, next_pos) = parse_der_tlv(data, child_pos, tlv_end, depth + 1, budget)?;
            children.push(child);
            child_pos = next_pos;
        }
        // Strict DER check: children must consume the constructed payload cleanly (unless node budget hit)
        if child_pos != tlv_end && *budget > 0 {
            return None;
        }
        let disp = format!("{} child(ren), {content_len} B", children.len());
        let node = field_node(
            tag_name,
            offset as u64,
            (tlv_end - offset) as u64,
            disp,
            "asn1_constructed",
            children,
        );
        return Some((node, tlv_end));
    }

    let value_display = match tag {
        0x01 if content.len() == 1 => {
            if content[0] == 0 {
                "false".to_string()
            } else {
                "true".to_string()
            }
        }
        0x02 => {
            if content.len() <= 8 {
                let mut v = if content.first().is_some_and(|&b| (b & 0x80) != 0) {
                    -1i64
                } else {
                    0i64
                };
                for &b in content {
                    v = (v << 8) | i64::from(b);
                }
                format!("{v} ({})", format_hex_preview(content, 8))
            } else {
                format!("{} B [{}]", content.len(), format_hex_preview(content, 12))
            }
        }
        0x03 if !content.is_empty() => {
            let unused = content[0];
            format!(
                "{} B (unused={unused}b) [{}]",
                content.len().saturating_sub(1),
                format_hex_preview(&content[1..], 12)
            )
        }
        0x05 => "NULL".to_string(),
        0x06 => decode_der_oid(content).unwrap_or_else(|| format_hex_preview(content, 16)),
        0x0C | 0x13 | 0x16 | 0x17 | 0x18 => {
            let s = std::str::from_utf8(content).ok()?;
            format!("\"{s}\"")
        }
        _ => format!("{} B [{}]", content.len(), format_hex_preview(content, 12)),
    };

    let node = field_node(
        tag_name,
        offset as u64,
        (tlv_end - offset) as u64,
        value_display,
        "asn1_primitive",
        Vec::new(),
    );
    Some((node, tlv_end))
}

fn parse_x509_der_structure(data: &[u8]) -> Option<(&'static str, Vec<BinaryFieldNode>)> {
    if data.len() < 6 || data[0] != 0x30 {
        return None;
    }
    // Require definite long-form length (0x81 / 0x82 / 0x83) OR exact X.509 3-child certificate shape
    // so short random binary/protobuf payloads do not false-positive.
    let long_form = matches!(data[1], 0x81..=0x83);
    let mut budget = 256usize;
    let (mut root, end_pos) = parse_der_tlv(data, 0, data.len(), 0, &mut budget)?;
    if end_pos != data.len() || root.children.is_empty() {
        return None;
    }

    let is_x509_cert_shape = root.children.len() == 3
        && root.children[0].name == "SEQUENCE"
        && root.children[1].name == "SEQUENCE"
        && root.children[2].name == "BIT STRING";

    if !long_form && !is_x509_cert_shape {
        return None;
    }

    if is_x509_cert_shape {
        root.name = "X.509 Certificate (SEQUENCE)".to_string();
        root.children[0].name = "TBSCertificate (SEQUENCE)".to_string();
        root.children[1].name = "SignatureAlgorithm (SEQUENCE)".to_string();
        root.children[2].name = "SignatureValue (BIT STRING)".to_string();
    } else {
        root.name = "DER Outer SEQUENCE".to_string();
    }

    Some(("X.509 DER (ASN.1)", vec![root]))
}

// ---------------------------------------------------------------------------
// Zero-dependency strict RFC 8259 JSON parser for Custom Struct Templates
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum JsonVal {
    Null,
    Bool,
    Int(i64),
    Float,
    Str(String),
    Array(Vec<JsonVal>),
    Object(BTreeMap<String, JsonVal>),
}

struct JsonParser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            src: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.src.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn parse_root(mut self) -> CoreResult<JsonVal> {
        self.skip_ws();
        let val = self.parse_value(0)?;
        self.skip_ws();
        if self.pos != self.src.len() {
            return Err(CoreError::InvalidInput(format!(
                "JSON 模板末尾存在多余字符 (pos={}) / Trailing characters in JSON template",
                self.pos
            )));
        }
        Ok(val)
    }

    fn parse_value(&mut self, depth: usize) -> CoreResult<JsonVal> {
        if depth > 32 {
            return Err(CoreError::InvalidInput(
                "JSON 模板嵌套深度超过上限 / JSON template nesting depth exceeded".into(),
            ));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(depth + 1),
            Some(b'[') => self.parse_array(depth + 1),
            Some(b'"') => self.parse_string().map(JsonVal::Str),
            Some(b't') => self.expect_literal(b"true", JsonVal::Bool),
            Some(b'f') => self.expect_literal(b"false", JsonVal::Bool),
            Some(b'n') => self.expect_literal(b"null", JsonVal::Null),
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            _ => Err(CoreError::InvalidInput(format!(
                "JSON 语法错误 (pos={}) / Unexpected token in JSON template",
                self.pos
            ))),
        }
    }

    fn expect_literal(&mut self, lit: &[u8], val: JsonVal) -> CoreResult<JsonVal> {
        if self.src.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(CoreError::InvalidInput(format!(
                "JSON 字面量无效 (pos={}) / Invalid JSON literal",
                self.pos
            )))
        }
    }

    fn parse_object(&mut self, depth: usize) -> CoreResult<JsonVal> {
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(CoreError::InvalidInput(format!(
                    "JSON 对象键必须为字符串 (pos={}) / Expected string key in JSON object",
                    self.pos
                )));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(CoreError::InvalidInput(format!(
                    "JSON 对象缺少 ':' (pos={}) / Expected ':' in JSON object",
                    self.pos
                )));
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(map));
                }
                _ => {
                    return Err(CoreError::InvalidInput(format!(
                        "JSON 对象缺少 ',' 或 '}}' (pos={}) / Expected ',' or '}}' in JSON object",
                        self.pos
                    )));
                }
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> CoreResult<JsonVal> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(items));
        }
        loop {
            let val = self.parse_value(depth)?;
            items.push(val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(items));
                }
                _ => {
                    return Err(CoreError::InvalidInput(format!(
                        "JSON 数组缺少 ',' 或 ']' (pos={}) / Expected ',' or ']' in JSON array",
                        self.pos
                    )));
                }
            }
        }
    }

    fn parse_hex4(&mut self) -> CoreResult<u16> {
        let slice = self.src.get(self.pos..self.pos + 4).ok_or_else(|| {
            CoreError::InvalidInput("JSON \\u 转义截断 / Truncated \\u escape".into())
        })?;
        self.pos += 4;
        let s = std::str::from_utf8(slice).map_err(|_| {
            CoreError::InvalidInput("JSON \\u 转义无效 / Invalid \\u escape".into())
        })?;
        u16::from_str_radix(s, 16).map_err(|_| {
            CoreError::InvalidInput(format!("JSON \\u{s} 十六进制转义无效 / Invalid \\u escape"))
        })
    }

    fn parse_string(&mut self) -> CoreResult<String> {
        self.pos += 1; // opening '"'
        let mut out = String::new();
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let &esc = self.src.get(self.pos).ok_or_else(|| {
                        CoreError::InvalidInput("JSON 字符串转义截断 / Truncated string escape".into())
                    })?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.src.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                    return Err(CoreError::InvalidInput(
                                        "JSON 代理对缺少低代理项 / Missing low surrogate".into(),
                                    ));
                                }
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(CoreError::InvalidInput(
                                        "JSON 低代理项无效 / Invalid low surrogate".into(),
                                    ));
                                }
                                let cp = 0x10000
                                    + (((u32::from(code) - 0xD800) << 10)
                                        | (u32::from(low) - 0xDC00));
                                let ch = char::from_u32(cp).ok_or_else(|| {
                                    CoreError::InvalidInput("JSON Unicode 码点无效".into())
                                })?;
                                out.push(ch);
                            } else {
                                let ch = char::from_u32(u32::from(code)).ok_or_else(|| {
                                    CoreError::InvalidInput("JSON Unicode 码点无效".into())
                                })?;
                                out.push(ch);
                            }
                        }
                        _ => {
                            return Err(CoreError::InvalidInput(format!(
                                "JSON 无效转义字符 \\{} / Invalid escape",
                                esc as char
                            )));
                        }
                    }
                }
                0x00..=0x1F => {
                    return Err(CoreError::InvalidInput(
                        "JSON 字符串包含未转义控制字符 / Unescaped control char in JSON string"
                            .into(),
                    ));
                }
                _ => {
                    // Copy full UTF-8 character safely
                    let rest = std::str::from_utf8(&self.src[self.pos..]).map_err(|_| {
                        CoreError::InvalidInput("JSON 包含无效 UTF-8 / Invalid UTF-8".into())
                    })?;
                    let ch = rest.chars().next().ok_or_else(|| {
                        CoreError::InvalidInput("JSON 字符串意外结束".into())
                    })?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        Err(CoreError::InvalidInput(
            "JSON 字符串缺少闭合引号 / Unterminated JSON string".into(),
        ))
    }

    fn parse_number(&mut self) -> CoreResult<JsonVal> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let int_start = self.pos;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
        if self.pos == int_start {
            return Err(CoreError::InvalidInput(format!(
                "JSON 数字格式无效 (pos={start}) / Invalid JSON number"
            )));
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            let frac_start = self.pos;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err(CoreError::InvalidInput(
                    "JSON 小数部分不能为空 / Invalid JSON fraction".into(),
                ));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err(CoreError::InvalidInput(
                    "JSON 指数部分不能为空 / Invalid JSON exponent".into(),
                ));
            }
        }
        let raw = std::str::from_utf8(&self.src[start..self.pos])
            .map_err(|_| CoreError::InvalidInput("JSON 数字编码错误".into()))?;
        if is_float {
            let _: f64 = raw.parse().map_err(|_| {
                CoreError::InvalidInput(format!("JSON 浮点数解析失败: {raw}"))
            })?;
            Ok(JsonVal::Float)
        } else {
            let v: i64 = raw.parse().map_err(|_| {
                CoreError::InvalidInput(format!("JSON 整数解析失败或溢出: {raw}"))
            })?;
            Ok(JsonVal::Int(v))
        }
    }
}

// ---------------------------------------------------------------------------
// Custom User JSON Struct Template Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplateFieldKind {
    U8,
    U16,
    U32,
    U64,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Ascii,
    Utf8,
    Bytes,
}

impl TemplateFieldKind {
    fn parse(raw: &str) -> CoreResult<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "u8" => Ok(Self::U8),
            "u16" => Ok(Self::U16),
            "u32" => Ok(Self::U32),
            "u64" => Ok(Self::U64),
            "i8" => Ok(Self::I8),
            "i16" => Ok(Self::I16),
            "i32" => Ok(Self::I32),
            "i64" => Ok(Self::I64),
            "f32" => Ok(Self::F32),
            "f64" => Ok(Self::F64),
            "ascii" => Ok(Self::Ascii),
            "utf8" => Ok(Self::Utf8),
            "bytes" => Ok(Self::Bytes),
            other => Err(CoreError::InvalidInput(format!(
                "不支持的自定义模板字段类型 '{other}' / Unsupported custom template field type '{other}'"
            ))),
        }
    }

    fn fixed_size(self) -> Option<usize> {
        match self {
            Self::U8 | Self::I8 => Some(1),
            Self::U16 | Self::I16 => Some(2),
            Self::U32 | Self::I32 | Self::F32 => Some(4),
            Self::U64 | Self::I64 | Self::F64 => Some(8),
            Self::Ascii | Self::Utf8 | Self::Bytes => None,
        }
    }

    fn type_label(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Ascii => "ascii",
            Self::Utf8 => "utf8",
            Self::Bytes => "bytes",
        }
    }
}

struct ParsedTemplateField {
    name: String,
    kind: TemplateFieldKind,
    offset: Option<u64>,
    length: usize,
    big_endian: bool,
}

struct ParsedTemplate {
    name: String,
    fields: Vec<ParsedTemplateField>,
}

fn parse_endian_str(raw: &str) -> CoreResult<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "le" => Ok(false),
        "be" => Ok(true),
        other => Err(CoreError::InvalidInput(format!(
            "无效的字节序 '{other}'，仅支持 le 或 be / Invalid endian '{other}'"
        ))),
    }
}

fn parse_custom_template_json(template_json: &str) -> CoreResult<ParsedTemplate> {
    if template_json.len() > MAX_CUSTOM_TEMPLATE_JSON_BYTES {
        return Err(CoreError::InvalidInput(
            "自定义模板 JSON 体积超过 512 KB 上限 / Custom template JSON exceeds 512 KB limit"
                .into(),
        ));
    }
    let root = JsonParser::new(template_json).parse_root()?;
    let JsonVal::Object(obj) = root else {
        return Err(CoreError::InvalidInput(
            "自定义模板根节点必须为 JSON 对象 / Custom template root must be a JSON object".into(),
        ));
    };

    let name = match obj.get("name") {
        None | Some(JsonVal::Null) => "Custom Struct Template".to_string(),
        Some(JsonVal::Str(s)) if !s.trim().is_empty() => s.trim().to_string(),
        Some(JsonVal::Str(_)) => "Custom Struct Template".to_string(),
        _ => {
            return Err(CoreError::InvalidInput(
                "模板字段 'name' 必须为字符串 / Template 'name' must be a string".into(),
            ));
        }
    };

    let default_be = match obj.get("endian") {
        None | Some(JsonVal::Null) => false,
        Some(JsonVal::Str(s)) => parse_endian_str(s)?,
        _ => {
            return Err(CoreError::InvalidInput(
                "模板字段 'endian' 必须为 'le' 或 'be' / Template 'endian' must be 'le' or 'be'"
                    .into(),
            ));
        }
    };

    let Some(JsonVal::Array(raw_fields)) = obj.get("fields") else {
        return Err(CoreError::InvalidInput(
            "模板必须包含 'fields' 数组 / Template must contain a 'fields' array".into(),
        ));
    };

    if raw_fields.len() > MAX_CUSTOM_TEMPLATE_FIELDS {
        return Err(CoreError::InvalidInput(format!(
            "自定义模板字段数量 {} 超过上限 {MAX_CUSTOM_TEMPLATE_FIELDS} / Too many template fields",
            raw_fields.len()
        )));
    }

    let mut fields = Vec::with_capacity(raw_fields.len());
    for (idx, item) in raw_fields.iter().enumerate() {
        let JsonVal::Object(fobj) = item else {
            return Err(CoreError::InvalidInput(format!(
                "fields[{idx}] 必须为 JSON 对象 / fields[{idx}] must be an object"
            )));
        };

        let fname = match fobj.get("name") {
            Some(JsonVal::Str(s)) if !s.trim().is_empty() => s.trim().to_string(),
            _ => {
                return Err(CoreError::InvalidInput(format!(
                    "fields[{idx}] 缺少非空字符串 'name' / Missing field name"
                )));
            }
        };

        let kind = match fobj.get("type") {
            Some(JsonVal::Str(s)) => TemplateFieldKind::parse(s)?,
            _ => {
                return Err(CoreError::InvalidInput(format!(
                    "字段 '{fname}' 缺少字符串 'type' / Missing field type"
                )));
            }
        };

        let field_be = match fobj.get("endian") {
            None | Some(JsonVal::Null) => default_be,
            Some(JsonVal::Str(s)) => parse_endian_str(s)?,
            _ => {
                return Err(CoreError::InvalidInput(format!(
                    "字段 '{fname}' 的 'endian' 必须为 'le' 或 'be'"
                )));
            }
        };

        let offset = match fobj.get("offset") {
            None | Some(JsonVal::Null) => None,
            Some(JsonVal::Int(n)) if *n >= 0 => Some(*n as u64),
            _ => {
                return Err(CoreError::InvalidInput(format!(
                    "字段 '{fname}' 的 'offset' 必须为非负整数 / Field offset must be a non-negative integer"
                )));
            }
        };

        let explicit_len = match fobj.get("length") {
            None | Some(JsonVal::Null) => None,
            Some(JsonVal::Int(n)) if *n >= 0 => {
                let len = usize::try_from(*n).map_err(|_| {
                    CoreError::InvalidInput(format!("字段 '{fname}' 长度溢出 / Field length overflow"))
                })?;
                if len > MAX_CUSTOM_TEMPLATE_FIELD_LEN {
                    return Err(CoreError::InvalidInput(format!(
                        "字段 '{fname}' 长度 {len} 超过上限 {MAX_CUSTOM_TEMPLATE_FIELD_LEN} 字节"
                    )));
                }
                Some(len)
            }
            _ => {
                return Err(CoreError::InvalidInput(format!(
                    "字段 '{fname}' 的 'length' 必须为非负整数 / Field length must be a non-negative integer"
                )));
            }
        };

        let length = match kind.fixed_size() {
            Some(fixed) => {
                if let Some(el) = explicit_len {
                    if el != fixed {
                        return Err(CoreError::InvalidInput(format!(
                            "定长类型 '{}' 的 length ({el}) 必须等于 {fixed} / Fixed-width type length mismatch",
                            kind.type_label()
                        )));
                    }
                }
                fixed
            }
            None => explicit_len.ok_or_else(|| {
                CoreError::InvalidInput(format!(
                    "变长字段 '{fname}' ({}) 必须显式指定 'length' / Variable-length field requires 'length'",
                    kind.type_label()
                ))
            })?,
        };

        fields.push(ParsedTemplateField {
            name: fname,
            kind,
            offset,
            length,
            big_endian: field_be,
        });
    }

    Ok(ParsedTemplate { name, fields })
}

fn format_template_field_value(kind: TemplateFieldKind, bytes: &[u8], be: bool) -> String {
    match kind {
        TemplateFieldKind::U8 => {
            let v = bytes[0];
            format!("{v} (0x{v:02X})")
        }
        TemplateFieldKind::I8 => (bytes[0] as i8).to_string(),
        TemplateFieldKind::U16 => {
            let b: [u8; 2] = [bytes[0], bytes[1]];
            let v = if be {
                u16::from_be_bytes(b)
            } else {
                u16::from_le_bytes(b)
            };
            format!("{v} (0x{v:04X})")
        }
        TemplateFieldKind::I16 => {
            let b: [u8; 2] = [bytes[0], bytes[1]];
            let v = if be {
                i16::from_be_bytes(b)
            } else {
                i16::from_le_bytes(b)
            };
            v.to_string()
        }
        TemplateFieldKind::U32 => {
            let b: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
            let v = if be {
                u32::from_be_bytes(b)
            } else {
                u32::from_le_bytes(b)
            };
            format!("{v} (0x{v:08X})")
        }
        TemplateFieldKind::I32 => {
            let b: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
            let v = if be {
                i32::from_be_bytes(b)
            } else {
                i32::from_le_bytes(b)
            };
            v.to_string()
        }
        TemplateFieldKind::U64 => {
            let b: [u8; 8] = bytes.try_into().unwrap_or([0u8; 8]);
            let v = if be {
                u64::from_be_bytes(b)
            } else {
                u64::from_le_bytes(b)
            };
            format!("{v} (0x{v:016X})")
        }
        TemplateFieldKind::I64 => {
            let b: [u8; 8] = bytes.try_into().unwrap_or([0u8; 8]);
            let v = if be {
                i64::from_be_bytes(b)
            } else {
                i64::from_le_bytes(b)
            };
            v.to_string()
        }
        TemplateFieldKind::F32 => {
            let b: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
            let v = if be {
                f32::from_be_bytes(b)
            } else {
                f32::from_le_bytes(b)
            };
            format!("{v}")
        }
        TemplateFieldKind::F64 => {
            let b: [u8; 8] = bytes.try_into().unwrap_or([0u8; 8]);
            let v = if be {
                f64::from_be_bytes(b)
            } else {
                f64::from_le_bytes(b)
            };
            format!("{v}")
        }
        TemplateFieldKind::Ascii => {
            let trimmed_end = bytes
                .iter()
                .rposition(|&b| b != 0)
                .map_or(0, |idx| idx + 1);
            let mut out = String::with_capacity(trimmed_end);
            for &b in &bytes[..trimmed_end] {
                if (0x20..=0x7E).contains(&b) {
                    out.push(b as char);
                } else {
                    out.push('.');
                }
            }
            format!("\"{out}\"")
        }
        TemplateFieldKind::Utf8 => {
            let trimmed_end = bytes
                .iter()
                .rposition(|&b| b != 0)
                .map_or(0, |idx| idx + 1);
            let text = String::from_utf8_lossy(&bytes[..trimmed_end]);
            format!("\"{text}\"")
        }
        TemplateFieldKind::Bytes => format_hex_preview(bytes, 32),
    }
}

/// Parses a binary file on disk using a user-supplied declarative JSON struct template.
///
/// Template schema:
/// `{ "name": "...", "endian": "le"|"be", "fields": [{ "name": "...", "type": "u8"|"u16"|"u32"|"u64"|"i8"|"i16"|"i32"|"i64"|"f32"|"f64"|"ascii"|"utf8"|"bytes", "offset": optional_u64, "length": optional_usize }] }`
///
/// Enforces at most 512 fields and strict bounds checking against the file size.
pub fn parse_binary_with_custom_template(
    path: &str,
    template_json: &str,
) -> CoreResult<BinaryStructureReport> {
    let file_path = Path::new(path);
    validate_path(file_path)?;
    if !file_path.is_file() {
        return Err(CoreError::NotFound(clean_display_path(file_path)));
    }

    let tpl = parse_custom_template_json(template_json)?;
    let mut file = File::open(file_path)?;
    let file_size = file.metadata()?.len();

    let mut nodes = Vec::with_capacity(tpl.fields.len());
    let mut cursor = 0u64;

    for field in &tpl.fields {
        if let Some(explicit_off) = field.offset {
            cursor = explicit_off;
        }
        let end = cursor.checked_add(field.length as u64).ok_or_else(|| {
            CoreError::InvalidInput(format!(
                "字段 '{}' 偏移计算溢出 / Field '{}' offset overflow",
                field.name, field.name
            ))
        })?;
        if end > file_size {
            return Err(CoreError::InvalidInput(format!(
                "字段 '{}' 范围 [0x{cursor:X}..0x{end:X}) 超出文件大小 {file_size} 字节 / Field '{}' out of bounds",
                field.name, field.name
            )));
        }

        let mut buf = vec![0u8; field.length];
        if field.length > 0 {
            file.seek(SeekFrom::Start(cursor))?;
            let got = read_up_to(&mut file, &mut buf)?;
            if got != field.length {
                return Err(CoreError::InvalidInput(format!(
                    "读取字段 '{}' 时遇到意外 EOF / Unexpected EOF reading field '{}'",
                    field.name, field.name
                )));
            }
        }

        let value_display = format_template_field_value(field.kind, &buf, field.big_endian);
        nodes.push(field_node(
            field.name.clone(),
            cursor,
            field.length as u64,
            value_display,
            field.kind.type_label(),
            Vec::new(),
        ));
        cursor = end;
    }

    Ok(BinaryStructureReport {
        format_name: tpl.name,
        file_size,
        nodes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspect_binary_structure_bytes;

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_hex_tpl_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn der_tlv(tag: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        let len = payload.len();
        if len < 0x80 {
            out.push(len as u8);
        } else if len <= 0xFF {
            out.push(0x81);
            out.push(len as u8);
        } else {
            out.push(0x82);
            out.push(((len >> 8) & 0xFF) as u8);
            out.push((len & 0xFF) as u8);
        }
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn inspects_all_seven_extended_binary_formats() {
        // 1. SQLite 3
        let mut sqlite = vec![0u8; 108];
        sqlite[0..16].copy_from_slice(b"SQLite format 3\0");
        sqlite[16..18].copy_from_slice(&4096u16.to_be_bytes());
        sqlite[18] = 2; // WAL
        sqlite[19] = 2;
        sqlite[28..32].copy_from_slice(&12u32.to_be_bytes());
        sqlite[56..60].copy_from_slice(&1u32.to_be_bytes()); // UTF-8
        sqlite[96..100].copy_from_slice(&3_045_001u32.to_be_bytes()); // 3.45.1
        sqlite[100] = 0x0D; // Table Leaf
        sqlite[103..105].copy_from_slice(&5u16.to_be_bytes());
        let rep_sql = inspect_binary_structure_bytes(&sqlite, sqlite.len() as u64);
        assert_eq!(rep_sql.format_name, "SQLite 3 Database");
        assert!(rep_sql.nodes[0].value_display.contains("4096 B"));
        assert!(rep_sql.nodes[0].value_display.contains("3.45.1"));
        assert!(rep_sql.nodes.iter().any(|n| n.name == "Page 1 B-Tree Header"));

        // 2. WASM
        let mut wasm = Vec::new();
        wasm.extend_from_slice(b"\0asm");
        wasm.extend_from_slice(&1u32.to_le_bytes());
        // Type section (id=1, size=4, count=1, func ()->())
        wasm.extend_from_slice(&[1, 4, 1, 0x60, 0, 0]);
        // Custom section (id=0, size=6, name="demo", 1 payload byte)
        wasm.extend_from_slice(&[0, 6, 4, b'd', b'e', b'm', b'o', 0xFF]);
        let rep_wasm = inspect_binary_structure_bytes(&wasm, wasm.len() as u64);
        assert_eq!(rep_wasm.format_name, "WASM Module");
        let secs = rep_wasm.nodes.iter().find(|n| n.name == "WASM Sections").unwrap();
        assert_eq!(secs.children.len(), 2);
        assert!(secs.children[1].value_display.contains("\"demo\""));

        // 3. PCAP (little-endian microsecond + 1 packet)
        let mut pcap = Vec::new();
        pcap.extend_from_slice(&[0xD4, 0xC3, 0xB2, 0xA1]);
        pcap.extend_from_slice(&2u16.to_le_bytes());
        pcap.extend_from_slice(&4u16.to_le_bytes());
        pcap.extend_from_slice(&0i32.to_le_bytes());
        pcap.extend_from_slice(&0u32.to_le_bytes());
        pcap.extend_from_slice(&65535u32.to_le_bytes());
        pcap.extend_from_slice(&1u32.to_le_bytes()); // Ethernet
        // Packet #0 (16B header + 4B payload)
        pcap.extend_from_slice(&1_700_000_000u32.to_le_bytes());
        pcap.extend_from_slice(&123_456u32.to_le_bytes());
        pcap.extend_from_slice(&4u32.to_le_bytes());
        pcap.extend_from_slice(&4u32.to_le_bytes());
        pcap.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        let rep_pcap = inspect_binary_structure_bytes(&pcap, pcap.len() as u64);
        assert_eq!(rep_pcap.format_name, "PCAP Packet Capture");
        assert!(rep_pcap.nodes[0].value_display.contains("Ethernet"));
        assert!(rep_pcap.nodes.iter().any(|n| n.name == "Packet Records"));

        // 4. JPEG (SOI + APP0 JFIF + SOF0 1920x1080 + EOI)
        let mut jpeg = Vec::new();
        jpeg.extend_from_slice(&[0xFF, 0xD8]);
        jpeg.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        jpeg.extend_from_slice(b"JFIF\0");
        jpeg.extend_from_slice(&[1, 1, 0, 0, 1, 0, 1, 0, 0]);
        jpeg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 8]);
        jpeg.extend_from_slice(&1080u16.to_be_bytes());
        jpeg.extend_from_slice(&1920u16.to_be_bytes());
        jpeg.extend_from_slice(&[3, 1, 0x11, 0]);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        let rep_jpg = inspect_binary_structure_bytes(&jpeg, jpeg.len() as u64);
        assert_eq!(rep_jpg.format_name, "JPEG Image");
        assert!(rep_jpg
            .nodes
            .iter()
            .any(|n| n.name.contains("SOF0") && n.value_display.contains("1920x1080")));

        // 5. MP4 / ISOBMFF (ftyp + moov -> mvhd)
        let mut mp4 = Vec::new();
        mp4.extend_from_slice(&20u32.to_be_bytes());
        mp4.extend_from_slice(b"ftypisom");
        mp4.extend_from_slice(&512u32.to_be_bytes());
        mp4.extend_from_slice(b"mp41");
        let mut mvhd = Vec::new();
        mvhd.extend_from_slice(&32u32.to_be_bytes());
        mvhd.extend_from_slice(b"mvhd");
        mvhd.extend_from_slice(&[0u8; 12]); // ver/flags/ctime/mtime
        mvhd.extend_from_slice(&1000u32.to_be_bytes()); // timescale
        mvhd.extend_from_slice(&5000u32.to_be_bytes()); // duration
        mvhd.extend_from_slice(&[0u8; 4]);
        mp4.extend_from_slice(&((8 + mvhd.len()) as u32).to_be_bytes());
        mp4.extend_from_slice(b"moov");
        mp4.extend_from_slice(&mvhd);
        let rep_mp4 = inspect_binary_structure_bytes(&mp4, mp4.len() as u64);
        assert_eq!(rep_mp4.format_name, "MP4 / ISOBMFF Container");
        assert!(rep_mp4.nodes[0].value_display.contains("isom"));
        let moov = rep_mp4.nodes.iter().find(|n| n.name == "Box 'moov'").unwrap();
        assert_eq!(moov.children.len(), 1);
        assert!(moov.children[0].value_display.contains("timescale=1000"));

        // 6. Android DEX
        let mut dex = vec![0u8; 112];
        dex[0..8].copy_from_slice(b"dex\n039\0");
        dex[32..36].copy_from_slice(&112u32.to_le_bytes());
        dex[36..40].copy_from_slice(&112u32.to_le_bytes());
        dex[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        dex[88..92].copy_from_slice(&42u32.to_le_bytes()); // 42 methods
        dex[96..100].copy_from_slice(&3u32.to_le_bytes()); // 3 classes
        let rep_dex = inspect_binary_structure_bytes(&dex, dex.len() as u64);
        assert_eq!(rep_dex.format_name, "Android DEX Executable");
        assert!(rep_dex.nodes[0].value_display.contains("DEX v039"));
        assert!(rep_dex.nodes[0].value_display.contains("3 class(es)"));

        // 7. X.509 DER ASN.1 (`0x30 0x82 ...` outer sequence)
        let mut tbs_body = Vec::new();
        tbs_body.extend_from_slice(&der_tlv(0x02, &[0x01])); // serial = 1
        // CN = "example.com"
        tbs_body.extend_from_slice(&der_tlv(0x13, b"example.com"));
        // Pad with an OCTET STRING so total outer sequence length >= 256 -> `0x30 0x82`
        tbs_body.extend_from_slice(&der_tlv(0x04, &[0xAB; 240]));
        let tbs = der_tlv(0x30, &tbs_body);
        // sha256WithRSAEncryption OID: 1.2.840.113549.1.1.11
        let oid = der_tlv(0x06, &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B]);
        let mut alg_body = oid;
        alg_body.extend_from_slice(&der_tlv(0x05, &[]));
        let sig_alg = der_tlv(0x30, &alg_body);
        let sig_val = der_tlv(0x03, &[0x00, 0xDE, 0xAD, 0xBE, 0xEF]);
        let mut cert_body = Vec::new();
        cert_body.extend_from_slice(&tbs);
        cert_body.extend_from_slice(&sig_alg);
        cert_body.extend_from_slice(&sig_val);
        let cert = der_tlv(0x30, &cert_body);
        assert_eq!(&cert[0..2], &[0x30, 0x82]);
        let rep_der = inspect_binary_structure_bytes(&cert, cert.len() as u64);
        assert_eq!(rep_der.format_name, "X.509 DER (ASN.1)");
        assert_eq!(rep_der.nodes[0].name, "X.509 Certificate (SEQUENCE)");
        assert_eq!(rep_der.nodes[0].children.len(), 3);
        assert!(rep_der.nodes[0].children[1].children[0]
            .value_display
            .contains("sha256WithRSAEncryption"));
    }

    #[test]
    fn parses_custom_json_struct_template_and_enforces_limits() {
        let dir = tmp_dir("custom_tpl");
        let bin_p = dir.join("record.bin");

        let mut raw = Vec::new();
        raw.extend_from_slice(b"HDR!"); // 0..4 ascii
        raw.extend_from_slice(&42u16.to_le_bytes()); // 4..6 u16
        raw.extend_from_slice(&(-12345i32).to_le_bytes()); // 6..10 i32
        raw.extend_from_slice(&3.5f32.to_le_bytes()); // 10..14 f32
        raw.extend_from_slice(&0x1122_3344_5566_7788u64.to_be_bytes()); // 14..22 u64 BE
        raw.extend_from_slice("你好".as_bytes()); // 22..28 utf8 (6 bytes)
        raw.extend_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE]); // 28..32 bytes
        std::fs::write(&bin_p, &raw).unwrap();

        let tpl = r#"{
            "name": "Custom Packet Header",
            "endian": "le",
            "fields": [
                { "name": "magic", "type": "ascii", "length": 4 },
                { "name": "version", "type": "u16" },
                { "name": "delta", "type": "i32" },
                { "name": "ratio", "type": "f32" },
                { "name": "session_id", "type": "u64", "endian": "be" },
                { "name": "label", "type": "utf8", "length": 6 },
                { "name": "tail", "type": "bytes", "offset": 28, "length": 4 }
            ]
        }"#;

        let rep = parse_binary_with_custom_template(bin_p.to_str().unwrap(), tpl).unwrap();
        assert_eq!(rep.format_name, "Custom Packet Header");
        assert_eq!(rep.file_size, 32);
        assert_eq!(rep.nodes.len(), 7);
        assert_eq!(rep.nodes[0].value_display, "\"HDR!\"");
        assert_eq!(rep.nodes[1].value_display, "42 (0x002A)");
        assert_eq!(rep.nodes[2].value_display, "-12345");
        assert_eq!(rep.nodes[3].value_display, "3.5");
        assert!(rep.nodes[4].value_display.contains("0x1122334455667788"));
        assert_eq!(rep.nodes[5].value_display, "\"你好\"");
        assert_eq!(rep.nodes[6].offset, 28);
        assert_eq!(rep.nodes[6].value_display, "CA FE BA BE");

        // Bounds violation rejected
        let oob_tpl = r#"{ "name": "OOB", "endian": "le", "fields": [{ "name": "x", "type": "u64", "offset": 30 }] }"#;
        assert!(parse_binary_with_custom_template(bin_p.to_str().unwrap(), oob_tpl).is_err());

        // > 512 fields rejected
        let mut many_fields = String::from(r#"{"name":"TooMany","endian":"le","fields":["#);
        for i in 0..513 {
            if i > 0 {
                many_fields.push(',');
            }
            many_fields.push_str(&format!(r#"{{"name":"f{i}","type":"u8","offset":0}}"#));
        }
        many_fields.push_str("]}");
        assert!(parse_binary_with_custom_template(bin_p.to_str().unwrap(), &many_fields).is_err());

        // Variable-length field missing length, wrong fixed length, invalid endian, invalid JSON rejected
        assert!(parse_binary_with_custom_template(
            bin_p.to_str().unwrap(),
            r#"{"name":"Bad","fields":[{"name":"s","type":"ascii"}]}"#,
        )
        .is_err());
        assert!(parse_binary_with_custom_template(
            bin_p.to_str().unwrap(),
            r#"{"name":"Bad","fields":[{"name":"v","type":"u16","length":4}]}"#,
        )
        .is_err());
        assert!(parse_binary_with_custom_template(
            bin_p.to_str().unwrap(),
            r#"{"name":"Bad","endian":"middle","fields":[]}"#,
        )
        .is_err());
        assert!(parse_binary_with_custom_template(bin_p.to_str().unwrap(), "{not-json").is_err());

        // Test remaining primitive types (i8, i16, i64, f64, u8, u32) in big-endian mode
        let all_p = dir.join("all_types.bin");
        let mut raw2 = Vec::new();
        raw2.push(0xFF); // u8=255
        raw2.push((-7i8) as u8); // i8=-7
        raw2.extend_from_slice(&(-321i16).to_be_bytes()); // i16=-321
        raw2.extend_from_slice(&0x0102_0304u32.to_be_bytes()); // u32
        raw2.extend_from_slice(&(-9_000_000_000i64).to_be_bytes()); // i64
        raw2.extend_from_slice(&6.25f64.to_be_bytes()); // f64
        std::fs::write(&all_p, &raw2).unwrap();
        let tpl2 = r#"{
            "name": "BE Primitives",
            "endian": "be",
            "fields": [
                {"name":"a_u8","type":"u8"},
                {"name":"b_i8","type":"i8"},
                {"name":"c_i16","type":"i16"},
                {"name":"d_u32","type":"u32"},
                {"name":"e_i64","type":"i64"},
                {"name":"f_f64","type":"f64"}
            ]
        }"#;
        let rep2 = parse_binary_with_custom_template(all_p.to_str().unwrap(), tpl2).unwrap();
        assert_eq!(rep2.nodes[0].value_display, "255 (0xFF)");
        assert_eq!(rep2.nodes[1].value_display, "-7");
        assert_eq!(rep2.nodes[2].value_display, "-321");
        assert!(rep2.nodes[3].value_display.contains("0x01020304"));
        assert_eq!(rep2.nodes[4].value_display, "-9000000000");
        assert_eq!(rep2.nodes[5].value_display, "6.25");

        // Big-endian PCAP detection check
        let mut pcap_be = vec![0xA1, 0xB2, 0xC3, 0xD4];
        pcap_be.extend_from_slice(&2u16.to_be_bytes());
        pcap_be.extend_from_slice(&4u16.to_be_bytes());
        pcap_be.extend_from_slice(&[0u8; 8]);
        pcap_be.extend_from_slice(&65535u32.to_be_bytes());
        pcap_be.extend_from_slice(&101u32.to_be_bytes()); // Raw IP
        let rep_be = inspect_binary_structure_bytes(&pcap_be, pcap_be.len() as u64);
        assert_eq!(rep_be.format_name, "PCAP Packet Capture");
        assert!(rep_be.nodes[0].value_display.contains("Big-Endian"));
        assert!(rep_be.nodes[0].value_display.contains("Raw IP"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

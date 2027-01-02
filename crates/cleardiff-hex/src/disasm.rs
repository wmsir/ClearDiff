//! Lightweight multi-architecture binary disassembler (`x86_64`, `wasm`, `arm64`).
//!
//! Decodes common executable instructions directly from raw byte slices with zero external
//! dependencies and emits clean `.byte` / `.word` fallbacks on unmapped or truncated encodings.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

/// One decoded instruction emitted by [`disassemble_hex_slice`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisasmInstruction {
    pub offset: u64,
    pub bytes_hex: String,
    pub mnemonic: String,
    pub operands: String,
}

fn format_bytes_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

/// Disassembles a raw byte slice for `arch` (`"x86_64"` | `"wasm"` | `"arm64"`) starting at
/// `base_offset`, returning at most `max_insns` decoded instructions.
pub fn disassemble_hex_slice(
    bytes: &[u8],
    arch: &str,
    base_offset: u64,
    max_insns: usize,
) -> Vec<DisasmInstruction> {
    if bytes.is_empty() || max_insns == 0 {
        return Vec::new();
    }
    match arch.trim().to_ascii_lowercase().as_str() {
        "wasm" | "wasm32" => disasm_wasm(bytes, base_offset, max_insns),
        "x86_64" | "x64" | "amd64" => disasm_x86_64(bytes, base_offset, max_insns),
        "arm64" | "aarch64" => disasm_arm64(bytes, base_offset, max_insns),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// WASM Disassembler
// ---------------------------------------------------------------------------

fn read_uleb128(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut res = 0u64;
    let mut shift = 0u32;
    for _ in 0..10 {
        let &b = bytes.get(*pos)?;
        *pos += 1;
        res |= u64::from(b & 0x7F).checked_shl(shift)?;
        if (b & 0x80) == 0 {
            return Some(res);
        }
        shift += 7;
    }
    None
}

fn read_sleb128(bytes: &[u8], pos: &mut usize, bits: u32) -> Option<i64> {
    let mut res = 0i64;
    let mut shift = 0u32;
    let max_bytes = bits.div_ceil(7) as usize;
    for _ in 0..max_bytes {
        let &b = bytes.get(*pos)?;
        *pos += 1;
        res |= i64::from(b & 0x7F).wrapping_shl(shift);
        shift += 7;
        if (b & 0x80) == 0 {
            if shift < 64 && (b & 0x40) != 0 {
                res |= (!0i64).wrapping_shl(shift);
            }
            return Some(res);
        }
    }
    None
}

fn decode_wasm_blocktype(bytes: &[u8], pos: &mut usize) -> Option<String> {
    let &b = bytes.get(*pos)?;
    match b {
        0x40 => {
            *pos += 1;
            Some(String::new())
        }
        0x7F => {
            *pos += 1;
            Some("(result i32)".into())
        }
        0x7E => {
            *pos += 1;
            Some("(result i64)".into())
        }
        0x7D => {
            *pos += 1;
            Some("(result f32)".into())
        }
        0x7C => {
            *pos += 1;
            Some("(result f64)".into())
        }
        _ => {
            let idx = read_sleb128(bytes, pos, 33)?;
            Some(format!("(type {idx})"))
        }
    }
}

fn decode_wasm_memarg(bytes: &[u8], pos: &mut usize) -> Option<String> {
    let align = read_uleb128(bytes, pos)?;
    let offset = read_uleb128(bytes, pos)?;
    if offset == 0 && align == 0 {
        Some(String::new())
    } else if offset == 0 {
        Some(format!("align={align}"))
    } else {
        Some(format!("offset={offset} align={align}"))
    }
}

fn wasm_zero_arg_mnemonic(op: u8) -> Option<&'static str> {
    match op {
        0x00 => Some("unreachable"),
        0x01 => Some("nop"),
        0x05 => Some("else"),
        0x0B => Some("end"),
        0x0F => Some("return"),
        0x1A => Some("drop"),
        0x1B => Some("select"),
        // i32 comparisons
        0x45 => Some("i32.eqz"),
        0x46 => Some("i32.eq"),
        0x47 => Some("i32.ne"),
        0x48 => Some("i32.lt_s"),
        0x49 => Some("i32.lt_u"),
        0x4A => Some("i32.gt_s"),
        0x4B => Some("i32.gt_u"),
        0x4C => Some("i32.le_s"),
        0x4D => Some("i32.le_u"),
        0x4E => Some("i32.ge_s"),
        0x4F => Some("i32.ge_u"),
        // i64 comparisons
        0x50 => Some("i64.eqz"),
        0x51 => Some("i64.eq"),
        0x52 => Some("i64.ne"),
        0x53 => Some("i64.lt_s"),
        0x54 => Some("i64.lt_u"),
        0x55 => Some("i64.gt_s"),
        0x56 => Some("i64.gt_u"),
        0x57 => Some("i64.le_s"),
        0x58 => Some("i64.le_u"),
        0x59 => Some("i64.ge_s"),
        0x5A => Some("i64.ge_u"),
        // f32 comparisons
        0x5B => Some("f32.eq"),
        0x5C => Some("f32.ne"),
        0x5D => Some("f32.lt"),
        0x5E => Some("f32.gt"),
        0x5F => Some("f32.le"),
        0x60 => Some("f32.ge"),
        // f64 comparisons
        0x61 => Some("f64.eq"),
        0x62 => Some("f64.ne"),
        0x63 => Some("f64.lt"),
        0x64 => Some("f64.gt"),
        0x65 => Some("f64.le"),
        0x66 => Some("f64.ge"),
        // i32 arith
        0x67 => Some("i32.clz"),
        0x68 => Some("i32.ctz"),
        0x69 => Some("i32.popcnt"),
        0x6A => Some("i32.add"),
        0x6B => Some("i32.sub"),
        0x6C => Some("i32.mul"),
        0x6D => Some("i32.div_s"),
        0x6E => Some("i32.div_u"),
        0x6F => Some("i32.rem_s"),
        0x70 => Some("i32.rem_u"),
        0x71 => Some("i32.and"),
        0x72 => Some("i32.or"),
        0x73 => Some("i32.xor"),
        0x74 => Some("i32.shl"),
        0x75 => Some("i32.shr_s"),
        0x76 => Some("i32.shr_u"),
        0x77 => Some("i32.rotl"),
        0x78 => Some("i32.rotr"),
        // i64 arith
        0x79 => Some("i64.clz"),
        0x7A => Some("i64.ctz"),
        0x7B => Some("i64.popcnt"),
        0x7C => Some("i64.add"),
        0x7D => Some("i64.sub"),
        0x7E => Some("i64.mul"),
        0x7F => Some("i64.div_s"),
        0x80 => Some("i64.div_u"),
        0x81 => Some("i64.rem_s"),
        0x82 => Some("i64.rem_u"),
        0x83 => Some("i64.and"),
        0x84 => Some("i64.or"),
        0x85 => Some("i64.xor"),
        0x86 => Some("i64.shl"),
        0x87 => Some("i64.shr_s"),
        0x88 => Some("i64.shr_u"),
        0x89 => Some("i64.rotl"),
        0x8A => Some("i64.rotr"),
        // f32 arith
        0x8B => Some("f32.abs"),
        0x8C => Some("f32.neg"),
        0x8D => Some("f32.ceil"),
        0x8E => Some("f32.floor"),
        0x8F => Some("f32.trunc"),
        0x90 => Some("f32.nearest"),
        0x91 => Some("f32.sqrt"),
        0x92 => Some("f32.add"),
        0x93 => Some("f32.sub"),
        0x94 => Some("f32.mul"),
        0x95 => Some("f32.div"),
        0x96 => Some("f32.min"),
        0x97 => Some("f32.max"),
        0x98 => Some("f32.copysign"),
        // f64 arith
        0x99 => Some("f64.abs"),
        0x9A => Some("f64.neg"),
        0x9B => Some("f64.ceil"),
        0x9C => Some("f64.floor"),
        0x9D => Some("f64.trunc"),
        0x9E => Some("f64.nearest"),
        0x9F => Some("f64.sqrt"),
        0xA0 => Some("f64.add"),
        0xA1 => Some("f64.sub"),
        0xA2 => Some("f64.mul"),
        0xA3 => Some("f64.div"),
        0xA4 => Some("f64.min"),
        0xA5 => Some("f64.max"),
        0xA6 => Some("f64.copysign"),
        // conversions
        0xA7 => Some("i32.wrap_i64"),
        0xA8 => Some("i32.trunc_f32_s"),
        0xA9 => Some("i32.trunc_f32_u"),
        0xAA => Some("i32.trunc_f64_s"),
        0xAB => Some("i32.trunc_f64_u"),
        0xAC => Some("i64.extend_i32_s"),
        0xAD => Some("i64.extend_i32_u"),
        0xAE => Some("i64.trunc_f32_s"),
        0xAF => Some("i64.trunc_f32_u"),
        0xB0 => Some("i64.trunc_f64_s"),
        0xB1 => Some("i64.trunc_f64_u"),
        0xB2 => Some("f32.convert_i32_s"),
        0xB3 => Some("f32.convert_i32_u"),
        0xB4 => Some("f32.convert_i64_s"),
        0xB5 => Some("f32.convert_i64_u"),
        0xB6 => Some("f32.demote_f64"),
        0xB7 => Some("f64.convert_i32_s"),
        0xB8 => Some("f64.convert_i32_u"),
        0xB9 => Some("f64.convert_i64_s"),
        0xBA => Some("f64.convert_i64_u"),
        0xBB => Some("f64.promote_f32"),
        0xBC => Some("i32.reinterpret_f32"),
        0xBD => Some("i64.reinterpret_f64"),
        0xBE => Some("f32.reinterpret_i32"),
        0xBF => Some("f64.reinterpret_i64"),
        0xC0 => Some("i32.extend8_s"),
        0xC1 => Some("i32.extend16_s"),
        0xC2 => Some("i64.extend8_s"),
        0xC3 => Some("i64.extend16_s"),
        0xC4 => Some("i64.extend32_s"),
        _ => None,
    }
}

fn wasm_mem_mnemonic(op: u8) -> Option<&'static str> {
    match op {
        0x28 => Some("i32.load"),
        0x29 => Some("i64.load"),
        0x2A => Some("f32.load"),
        0x2B => Some("f64.load"),
        0x2C => Some("i32.load8_s"),
        0x2D => Some("i32.load8_u"),
        0x2E => Some("i32.load16_s"),
        0x2F => Some("i32.load16_u"),
        0x30 => Some("i64.load8_s"),
        0x31 => Some("i64.load8_u"),
        0x32 => Some("i64.load16_s"),
        0x33 => Some("i64.load16_u"),
        0x34 => Some("i64.load32_s"),
        0x35 => Some("i64.load32_u"),
        0x36 => Some("i32.store"),
        0x37 => Some("i64.store"),
        0x38 => Some("f32.store"),
        0x39 => Some("f64.store"),
        0x3A => Some("i32.store8"),
        0x3B => Some("i32.store16"),
        0x3C => Some("i64.store8"),
        0x3D => Some("i64.store16"),
        0x3E => Some("i64.store32"),
        _ => None,
    }
}

fn decode_one_wasm(bytes: &[u8], start: usize) -> Option<(usize, &'static str, String)> {
    let op = *bytes.get(start)?;
    let mut pos = start + 1;

    if let Some(m) = wasm_zero_arg_mnemonic(op) {
        return Some((pos, m, String::new()));
    }
    if let Some(m) = wasm_mem_mnemonic(op) {
        let arg = decode_wasm_memarg(bytes, &mut pos)?;
        return Some((pos, m, arg));
    }

    match op {
        0x02 => {
            let bt = decode_wasm_blocktype(bytes, &mut pos)?;
            Some((pos, "block", bt))
        }
        0x03 => {
            let bt = decode_wasm_blocktype(bytes, &mut pos)?;
            Some((pos, "loop", bt))
        }
        0x04 => {
            let bt = decode_wasm_blocktype(bytes, &mut pos)?;
            Some((pos, "if", bt))
        }
        0x0C => {
            let idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "br", idx.to_string()))
        }
        0x0D => {
            let idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "br_if", idx.to_string()))
        }
        0x0E => {
            let count = read_uleb128(bytes, &mut pos)?;
            if count > 256 {
                return None;
            }
            let mut targets = Vec::with_capacity(count as usize + 1);
            for _ in 0..count {
                targets.push(read_uleb128(bytes, &mut pos)?.to_string());
            }
            let default_lbl = read_uleb128(bytes, &mut pos)?;
            targets.push(format!("default={default_lbl}"));
            Some((pos, "br_table", targets.join(" ")))
        }
        0x10 => {
            let idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "call", idx.to_string()))
        }
        0x11 => {
            let type_idx = read_uleb128(bytes, &mut pos)?;
            let table_idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "call_indirect", format!("(type {type_idx}) table={table_idx}")))
        }
        0x20 => {
            let idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "local.get", idx.to_string()))
        }
        0x21 => {
            let idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "local.set", idx.to_string()))
        }
        0x22 => {
            let idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "local.tee", idx.to_string()))
        }
        0x23 => {
            let idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "global.get", idx.to_string()))
        }
        0x24 => {
            let idx = read_uleb128(bytes, &mut pos)?;
            Some((pos, "global.set", idx.to_string()))
        }
        0x3F => {
            let mem = read_uleb128(bytes, &mut pos)?;
            Some((pos, "memory.size", mem.to_string()))
        }
        0x40 => {
            let mem = read_uleb128(bytes, &mut pos)?;
            Some((pos, "memory.grow", mem.to_string()))
        }
        0x41 => {
            let val = read_sleb128(bytes, &mut pos, 32)? as i32;
            Some((pos, "i32.const", val.to_string()))
        }
        0x42 => {
            let val = read_sleb128(bytes, &mut pos, 64)?;
            Some((pos, "i64.const", val.to_string()))
        }
        0x43 => {
            let raw: [u8; 4] = bytes.get(pos..pos + 4)?.try_into().ok()?;
            pos += 4;
            Some((pos, "f32.const", format!("{}", f32::from_le_bytes(raw))))
        }
        0x44 => {
            let raw: [u8; 8] = bytes.get(pos..pos + 8)?.try_into().ok()?;
            pos += 8;
            Some((pos, "f64.const", format!("{}", f64::from_le_bytes(raw))))
        }
        _ => None,
    }
}

fn disasm_wasm(bytes: &[u8], base_offset: u64, max_insns: usize) -> Vec<DisasmInstruction> {
    let mut out = Vec::with_capacity(max_insns.min(bytes.len()));
    let mut pos = 0usize;
    while pos < bytes.len() && out.len() < max_insns {
        if let Some((next, mnemonic, operands)) = decode_one_wasm(bytes, pos) {
            out.push(DisasmInstruction {
                offset: base_offset.saturating_add(pos as u64),
                bytes_hex: format_bytes_hex(&bytes[pos..next]),
                mnemonic: mnemonic.to_string(),
                operands,
            });
            pos = next;
        } else {
            let b = bytes[pos];
            out.push(DisasmInstruction {
                offset: base_offset.saturating_add(pos as u64),
                bytes_hex: format!("{b:02X}"),
                mnemonic: ".byte".to_string(),
                operands: format!("0x{b:02x}"),
            });
            pos += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// x86_64 Disassembler
// ---------------------------------------------------------------------------

const REG64: [&str; 16] = [
    "rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15",
];

const REG32: [&str; 16] = [
    "eax", "ecx", "edx", "ebx", "esp", "ebp", "esi", "edi", "r8d", "r9d", "r10d", "r11d", "r12d",
    "r13d", "r14d", "r15d",
];

const REG16: [&str; 16] = [
    "ax", "cx", "dx", "bx", "sp", "bp", "si", "di", "r8w", "r9w", "r10w", "r11w", "r12w", "r13w",
    "r14w", "r15w",
];

const JCC_NAMES: [&str; 16] = [
    "jo", "jno", "jb", "jae", "je", "jne", "jbe", "ja", "js", "jns", "jp", "jnp", "jl", "jge",
    "jle", "jg",
];

const GRP1_NAMES: [&str; 8] = ["add", "or", "adc", "sbb", "and", "sub", "xor", "cmp"];

#[derive(Clone, Copy, Default)]
struct X86Prefix {
    has_rex: bool,
    rex_w: bool,
    rex_r: bool,
    rex_x: bool,
    rex_b: bool,
    op_size_16: bool,
}

impl X86Prefix {
    fn reg_name(&self, idx: u8) -> &'static str {
        let i = (idx & 0x0F) as usize;
        if self.rex_w {
            REG64[i]
        } else if self.op_size_16 {
            REG16[i]
        } else {
            REG32[i]
        }
    }

    fn reg8_name(&self, idx: u8) -> &'static str {
        const LEGACY8: [&str; 8] = ["al", "cl", "dl", "bl", "ah", "ch", "dh", "bh"];
        const REX8: [&str; 16] = [
            "al", "cl", "dl", "bl", "spl", "bpl", "sil", "dil", "r8b", "r9b", "r10b", "r11b",
            "r12b", "r13b", "r14b", "r15b",
        ];
        if self.has_rex {
            REX8[(idx & 0x0F) as usize]
        } else {
            LEGACY8[(idx & 0x07) as usize]
        }
    }
}

fn format_signed_hex_disp(disp: i64) -> String {
    if disp < 0 {
        format!("- 0x{:x}", disp.unsigned_abs())
    } else {
        format!("+ 0x{disp:x}")
    }
}

fn decode_modrm(
    bytes: &[u8],
    pos: &mut usize,
    pfx: X86Prefix,
    rm_is_8bit: bool,
) -> Option<(u8, String)> {
    let modrm = *bytes.get(*pos)?;
    *pos += 1;
    let md = modrm >> 6;
    let reg = ((modrm >> 3) & 7) | if pfx.rex_r { 8 } else { 0 };
    let rm_low = modrm & 7;
    let rm = rm_low | if pfx.rex_b { 8 } else { 0 };

    if md == 3 {
        let name = if rm_is_8bit {
            pfx.reg8_name(rm)
        } else {
            pfx.reg_name(rm)
        };
        return Some((reg, name.to_string()));
    }

    // Memory operand
    let mut base_expr = String::new();
    let mut force_disp32 = false;

    if rm_low == 4 {
        // SIB byte present
        let sib = *bytes.get(*pos)?;
        *pos += 1;
        let scale = 1u8 << (sib >> 6);
        let idx_low = (sib >> 3) & 7;
        let idx_full = idx_low | if pfx.rex_x { 8 } else { 0 };
        let base_low = sib & 7;
        let base_full = base_low | if pfx.rex_b { 8 } else { 0 };

        if md == 0 && base_low == 5 {
            force_disp32 = true;
        } else {
            base_expr.push_str(REG64[base_full as usize]);
        }

        if idx_full != 4 {
            if !base_expr.is_empty() {
                base_expr.push_str(" + ");
            }
            base_expr.push_str(REG64[idx_full as usize]);
            if scale > 1 {
                let _ = write!(&mut base_expr, "*{scale}");
            }
        }
    } else if md == 0 && rm_low == 5 {
        // RIP-relative disp32
        let raw: [u8; 4] = bytes.get(*pos..*pos + 4)?.try_into().ok()?;
        *pos += 4;
        let disp = i32::from_le_bytes(raw) as i64;
        return Some((reg, format!("[rip {}]", format_signed_hex_disp(disp))));
    } else {
        base_expr.push_str(REG64[rm as usize]);
    }

    let disp_opt: Option<i64> = if md == 1 {
        let d = *bytes.get(*pos)? as i8;
        *pos += 1;
        Some(i64::from(d))
    } else if md == 2 || force_disp32 {
        let raw: [u8; 4] = bytes.get(*pos..*pos + 4)?.try_into().ok()?;
        *pos += 4;
        Some(i64::from(i32::from_le_bytes(raw)))
    } else {
        None
    };

    let mem = match (base_expr.is_empty(), disp_opt) {
        (true, Some(d)) => format!("[0x{:x}]", d as u64),
        (true, None) => "[0x0]".to_string(),
        (false, Some(0)) | (false, None) => format!("[{base_expr}]"),
        (false, Some(d)) => format!("[{base_expr} {}]", format_signed_hex_disp(d)),
    };

    Some((reg, mem))
}

fn read_i32_le_at(bytes: &[u8], pos: &mut usize) -> Option<i32> {
    let raw: [u8; 4] = bytes.get(*pos..*pos + 4)?.try_into().ok()?;
    *pos += 4;
    Some(i32::from_le_bytes(raw))
}

fn read_u64_le_at(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let raw: [u8; 8] = bytes.get(*pos..*pos + 8)?.try_into().ok()?;
    *pos += 8;
    Some(u64::from_le_bytes(raw))
}

fn decode_one_x86_64(
    bytes: &[u8],
    start: usize,
    base_offset: u64,
) -> Option<(usize, String, String)> {
    // Recognize exact multi-byte sequences first (`endbr64`, `pause`, `repz ret`).
    if bytes.get(start..start + 4) == Some(&[0xF3, 0x0F, 0x1E, 0xFA]) {
        return Some((start + 4, "endbr64".into(), String::new()));
    }
    if bytes.get(start..start + 2) == Some(&[0xF3, 0x90]) {
        return Some((start + 2, "pause".into(), String::new()));
    }
    if bytes.get(start..start + 2) == Some(&[0xF3, 0xC3]) {
        return Some((start + 2, "ret".into(), String::new()));
    }

    let mut pos = start;
    let mut pfx = X86Prefix::default();

    // Legacy operand-size prefix
    if bytes.get(pos) == Some(&0x66) {
        pfx.op_size_16 = true;
        pos += 1;
    }

    // Optional REX prefix (`0x40..=0x4F`)
    if let Some(&b) = bytes.get(pos) {
        if (0x40..=0x4F).contains(&b) {
            pfx.has_rex = true;
            pfx.rex_w = (b & 0x08) != 0;
            pfx.rex_r = (b & 0x04) != 0;
            pfx.rex_x = (b & 0x02) != 0;
            pfx.rex_b = (b & 0x01) != 0;
            pos += 1;
        }
    }

    let op = *bytes.get(pos)?;
    pos += 1;

    match op {
        0x90 => Some((pos, "nop".into(), String::new())),
        0xC3 => Some((pos, "ret".into(), String::new())),
        0xC9 => Some((pos, "leave".into(), String::new())),
        0xCC => Some((pos, "int3".into(), String::new())),
        0xCD => {
            let imm = *bytes.get(pos)?;
            pos += 1;
            Some((pos, "int".into(), format!("0x{imm:02x}")))
        }
        0xC2 => {
            let raw: [u8; 2] = bytes.get(pos..pos + 2)?.try_into().ok()?;
            pos += 2;
            Some((pos, "ret".into(), format!("0x{:x}", u16::from_le_bytes(raw))))
        }
        0x50..=0x57 => {
            let r = (op - 0x50) | if pfx.rex_b { 8 } else { 0 };
            Some((pos, "push".into(), REG64[r as usize].into()))
        }
        0x58..=0x5F => {
            let r = (op - 0x58) | if pfx.rex_b { 8 } else { 0 };
            Some((pos, "pop".into(), REG64[r as usize].into()))
        }
        0x68 => {
            let imm = read_i32_le_at(bytes, &mut pos)?;
            Some((pos, "push".into(), format!("0x{:x}", imm as u32)))
        }
        0x6A => {
            let imm = *bytes.get(pos)? as i8;
            pos += 1;
            Some((pos, "push".into(), format!("0x{:x}", imm as u8)))
        }
        // mov reg, imm32 / movabs reg64, imm64
        0xB8..=0xBF => {
            let r = (op - 0xB8) | if pfx.rex_b { 8 } else { 0 };
            if pfx.rex_w {
                let imm = read_u64_le_at(bytes, &mut pos)?;
                Some((pos, "mov".into(), format!("{}, 0x{imm:x}", REG64[r as usize])))
            } else {
                let imm = read_i32_le_at(bytes, &mut pos)? as u32;
                Some((pos, "mov".into(), format!("{}, 0x{imm:x}", pfx.reg_name(r))))
            }
        }
        // mov r/m, r
        0x89 => {
            let (reg, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
            Some((pos, "mov".into(), format!("{rm}, {}", pfx.reg_name(reg))))
        }
        // mov r, r/m
        0x8B => {
            let (reg, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
            Some((pos, "mov".into(), format!("{}, {rm}", pfx.reg_name(reg))))
        }
        // lea r, m
        0x8D => {
            let (reg, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
            Some((pos, "lea".into(), format!("{}, {rm}", pfx.reg_name(reg))))
        }
        // mov r/m, imm32 (/0)
        0xC7 => {
            let (ext, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
            if (ext & 7) != 0 {
                return None;
            }
            let imm = read_i32_le_at(bytes, &mut pos)? as u32;
            Some((pos, "mov".into(), format!("{rm}, 0x{imm:x}")))
        }
        // ALU r/m, r
        0x01 | 0x09 | 0x21 | 0x29 | 0x31 | 0x39 | 0x85 => {
            let mnem = match op {
                0x01 => "add",
                0x09 => "or",
                0x21 => "and",
                0x29 => "sub",
                0x31 => "xor",
                0x39 => "cmp",
                0x85 => "test",
                _ => unreachable!(),
            };
            let (reg, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
            Some((pos, mnem.into(), format!("{rm}, {}", pfx.reg_name(reg))))
        }
        // ALU r, r/m
        0x03 | 0x0B | 0x23 | 0x2B | 0x33 | 0x3B => {
            let mnem = match op {
                0x03 => "add",
                0x0B => "or",
                0x23 => "and",
                0x2B => "sub",
                0x33 => "xor",
                0x3B => "cmp",
                _ => unreachable!(),
            };
            let (reg, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
            Some((pos, mnem.into(), format!("{}, {rm}", pfx.reg_name(reg))))
        }
        // ALU rAX, imm32
        0x05 | 0x0D | 0x25 | 0x2D | 0x35 | 0x3D => {
            let mnem = match op {
                0x05 => "add",
                0x0D => "or",
                0x25 => "and",
                0x2D => "sub",
                0x35 => "xor",
                0x3D => "cmp",
                _ => unreachable!(),
            };
            let imm = read_i32_le_at(bytes, &mut pos)? as u32;
            Some((pos, mnem.into(), format!("{}, 0x{imm:x}", pfx.reg_name(0))))
        }
        // Group 1: r/m, imm32 (0x81) or sign-extended imm8 (0x83)
        0x81 => {
            let (ext, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
            let imm = read_i32_le_at(bytes, &mut pos)? as u32;
            let mnem = GRP1_NAMES[(ext & 7) as usize];
            Some((pos, mnem.into(), format!("{rm}, 0x{imm:x}")))
        }
        0x83 => {
            let (ext, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
            let imm = *bytes.get(pos)? as i8;
            pos += 1;
            let mnem = GRP1_NAMES[(ext & 7) as usize];
            let imm_str = if imm < 0 {
                format!("-0x{:x}", imm.unsigned_abs())
            } else {
                format!("0x{:x}", imm as u8)
            };
            Some((pos, mnem.into(), format!("{rm}, {imm_str}")))
        }
        // call rel32 / jmp rel32 / jmp rel8
        0xE8 => {
            let rel = read_i32_le_at(bytes, &mut pos)?;
            let target = base_offset.wrapping_add(pos as u64).wrapping_add_signed(i64::from(rel));
            Some((pos, "call".into(), format!("0x{target:x}")))
        }
        0xE9 => {
            let rel = read_i32_le_at(bytes, &mut pos)?;
            let target = base_offset.wrapping_add(pos as u64).wrapping_add_signed(i64::from(rel));
            Some((pos, "jmp".into(), format!("0x{target:x}")))
        }
        0xEB => {
            let rel = *bytes.get(pos)? as i8;
            pos += 1;
            let target = base_offset.wrapping_add(pos as u64).wrapping_add_signed(i64::from(rel));
            Some((pos, "jmp".into(), format!("0x{target:x}")))
        }
        // jcc rel8
        0x70..=0x7F => {
            let rel = *bytes.get(pos)? as i8;
            pos += 1;
            let target = base_offset.wrapping_add(pos as u64).wrapping_add_signed(i64::from(rel));
            Some((pos, JCC_NAMES[(op - 0x70) as usize].into(), format!("0x{target:x}")))
        }
        // FF /2 call r/m64, /4 jmp r/m64, /6 push r/m64
        0xFF => {
            let mut pfx64 = pfx;
            pfx64.rex_w = true;
            let (ext, rm) = decode_modrm(bytes, &mut pos, pfx64, false)?;
            let mnem = match ext & 7 {
                2 => "call",
                4 => "jmp",
                6 => "push",
                _ => return None,
            };
            Some((pos, mnem.into(), rm))
        }
        // Two-byte 0x0F escape
        0x0F => {
            let op2 = *bytes.get(pos)?;
            pos += 1;
            match op2 {
                0x05 => Some((pos, "syscall".into(), String::new())),
                0x0B => Some((pos, "ud2".into(), String::new())),
                0x1F => {
                    let (_ext, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
                    Some((pos, "nop".into(), rm))
                }
                0x80..=0x8F => {
                    let rel = read_i32_le_at(bytes, &mut pos)?;
                    let target =
                        base_offset.wrapping_add(pos as u64).wrapping_add_signed(i64::from(rel));
                    Some((pos, JCC_NAMES[(op2 - 0x80) as usize].into(), format!("0x{target:x}")))
                }
                0xAF => {
                    let (reg, rm) = decode_modrm(bytes, &mut pos, pfx, false)?;
                    Some((pos, "imul".into(), format!("{}, {rm}", pfx.reg_name(reg))))
                }
                0xB6 => {
                    let (reg, rm) = decode_modrm(bytes, &mut pos, pfx, true)?;
                    Some((pos, "movzx".into(), format!("{}, {rm}", pfx.reg_name(reg))))
                }
                0xBE => {
                    let (reg, rm) = decode_modrm(bytes, &mut pos, pfx, true)?;
                    Some((pos, "movsx".into(), format!("{}, {rm}", pfx.reg_name(reg))))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn disasm_x86_64(bytes: &[u8], base_offset: u64, max_insns: usize) -> Vec<DisasmInstruction> {
    let mut out = Vec::with_capacity(max_insns.min(bytes.len()));
    let mut pos = 0usize;
    while pos < bytes.len() && out.len() < max_insns {
        if let Some((next, mnemonic, operands)) = decode_one_x86_64(bytes, pos, base_offset) {
            out.push(DisasmInstruction {
                offset: base_offset.saturating_add(pos as u64),
                bytes_hex: format_bytes_hex(&bytes[pos..next]),
                mnemonic,
                operands,
            });
            pos = next;
        } else {
            let b = bytes[pos];
            out.push(DisasmInstruction {
                offset: base_offset.saturating_add(pos as u64),
                bytes_hex: format!("{b:02X}"),
                mnemonic: ".byte".to_string(),
                operands: format!("0x{b:02x}"),
            });
            pos += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// ARM64 (AArch64) Disassembler
// ---------------------------------------------------------------------------

const ARM64_CONDS: [&str; 16] = [
    "eq", "ne", "cs", "cc", "mi", "pl", "vs", "vc", "hi", "ls", "ge", "lt", "gt", "le", "al", "nv",
];

fn arm64_reg(reg: u32, is_64: bool, sp_for_31: bool) -> String {
    if reg == 31 {
        return match (is_64, sp_for_31) {
            (true, true) => "sp".into(),
            (true, false) => "xzr".into(),
            (false, true) => "wsp".into(),
            (false, false) => "wzr".into(),
        };
    }
    if is_64 {
        format!("x{reg}")
    } else {
        format!("w{reg}")
    }
}

#[inline]
fn sign_extend(val: u32, bits: u32) -> i64 {
    let shift = 64 - bits;
    ((i64::from(val)) << shift) >> shift
}

fn format_arm64_signed_imm(imm: i64) -> String {
    if imm < 0 {
        format!("#-0x{:x}", imm.unsigned_abs())
    } else {
        format!("#0x{imm:x}")
    }
}

fn decode_one_arm64(word: u32, pc: u64) -> (String, String) {
    // NOP
    if word == 0xD503_201F {
        return ("nop".into(), String::new());
    }
    // RET / BR / BLR
    if (word & 0xFFFF_FC1F) == 0xD65F_0000 {
        let rn = (word >> 5) & 0x1F;
        if rn == 30 {
            return ("ret".into(), String::new());
        }
        return ("ret".into(), arm64_reg(rn, true, false));
    }
    if (word & 0xFFFF_FC1F) == 0xD61F_0000 {
        let rn = (word >> 5) & 0x1F;
        return ("br".into(), arm64_reg(rn, true, false));
    }
    if (word & 0xFFFF_FC1F) == 0xD63F_0000 {
        let rn = (word >> 5) & 0x1F;
        return ("blr".into(), arm64_reg(rn, true, false));
    }
    // SVC / BRK
    if (word & 0xFFE0_001F) == 0xD400_0001 {
        let imm16 = (word >> 5) & 0xFFFF;
        return ("svc".into(), format!("#0x{imm16:x}"));
    }
    if (word & 0xFFE0_001F) == 0xD420_0000 {
        let imm16 = (word >> 5) & 0xFFFF;
        return ("brk".into(), format!("#0x{imm16:x}"));
    }
    // B / BL (unconditional branch)
    if (word & 0x7C00_0000) == 0x1400_0000 {
        let is_link = (word & 0x8000_0000) != 0;
        let imm26 = sign_extend(word & 0x03FF_FFFF, 26) << 2;
        let target = pc.wrapping_add_signed(imm26);
        return (
            if is_link { "bl" } else { "b" }.into(),
            format!("0x{target:x}"),
        );
    }
    // B.cond
    if (word & 0xFF00_0010) == 0x5400_0000 {
        let cond = ARM64_CONDS[(word & 0x0F) as usize];
        let imm19 = sign_extend((word >> 5) & 0x7FFFF, 19) << 2;
        let target = pc.wrapping_add_signed(imm19);
        return (format!("b.{cond}"), format!("0x{target:x}"));
    }
    // CBZ / CBNZ
    if (word & 0x7E00_0000) == 0x3400_0000 {
        let is_64 = (word & 0x8000_0000) != 0;
        let is_nz = (word & 0x0100_0000) != 0;
        let rt = word & 0x1F;
        let imm19 = sign_extend((word >> 5) & 0x7FFFF, 19) << 2;
        let target = pc.wrapping_add_signed(imm19);
        return (
            if is_nz { "cbnz" } else { "cbz" }.into(),
            format!("{}, 0x{target:x}", arm64_reg(rt, is_64, false)),
        );
    }
    // ADRP / ADR
    if (word & 0x1F00_0000) == 0x1000_0000 {
        let is_page = (word & 0x8000_0000) != 0;
        let immlo = (word >> 29) & 0x3;
        let immhi = (word >> 5) & 0x7FFFF;
        let imm21 = sign_extend((immhi << 2) | immlo, 21);
        let rd = word & 0x1F;
        let target = if is_page {
            (pc & !0xFFF).wrapping_add_signed(imm21 << 12)
        } else {
            pc.wrapping_add_signed(imm21)
        };
        return (
            if is_page { "adrp" } else { "adr" }.into(),
            format!("{}, 0x{target:x}", arm64_reg(rd, true, false)),
        );
    }
    // MOVZ / MOVN / MOVK
    if (word & 0x1F80_0000) == 0x1280_0000 {
        let is_64 = (word & 0x8000_0000) != 0;
        let opc = (word >> 29) & 0x3;
        let hw = (word >> 21) & 0x3;
        let imm16 = (word >> 5) & 0xFFFF;
        let rd = word & 0x1F;
        if (is_64 || hw < 2) && matches!(opc, 0 | 2 | 3) {
            let mnem = match opc {
                0 => "movn",
                2 => "movz",
                3 => "movk",
                _ => unreachable!(),
            };
            let shift = hw * 16;
            let ops = if shift == 0 {
                format!("{}, #0x{imm16:x}", arm64_reg(rd, is_64, false))
            } else {
                format!(
                    "{}, #0x{imm16:x}, lsl #{shift}",
                    arm64_reg(rd, is_64, false)
                )
            };
            return (mnem.into(), ops);
        }
    }
    // ADD / ADDS / SUB / SUBS (immediate)
    if (word & 0x1F00_0000) == 0x1100_0000 {
        let is_64 = (word & 0x8000_0000) != 0;
        let is_sub = (word & 0x4000_0000) != 0;
        let set_flags = (word & 0x2000_0000) != 0;
        let sh = (word >> 22) & 0x3;
        if sh <= 1 {
            let imm12 = (word >> 10) & 0xFFF;
            let rn = (word >> 5) & 0x1F;
            let rd = word & 0x1F;
            let mnem = match (is_sub, set_flags) {
                (false, false) => "add",
                (false, true) => "adds",
                (true, false) => "sub",
                (true, true) => "subs",
            };
            let rd_str = arm64_reg(rd, is_64, !set_flags);
            let rn_str = arm64_reg(rn, is_64, true);
            let ops = if sh == 1 {
                format!("{rd_str}, {rn_str}, #0x{imm12:x}, lsl #12")
            } else {
                format!("{rd_str}, {rn_str}, #0x{imm12:x}")
            };
            return (mnem.into(), ops);
        }
    }
    // MOV register alias (`ORR Rd, XZR, Rm`)
    if (word & 0x7FE0_FFE0) == 0x2A00_03E0 {
        let is_64 = (word & 0x8000_0000) != 0;
        let rm = (word >> 16) & 0x1F;
        let rd = word & 0x1F;
        return (
            "mov".into(),
            format!(
                "{}, {}",
                arm64_reg(rd, is_64, false),
                arm64_reg(rm, is_64, false)
            ),
        );
    }
    // LDR / STR (unsigned immediate offset)
    if (word & 0x3F00_0000) == 0x3900_0000 {
        let size = (word >> 30) & 0x3;
        let opc = (word >> 22) & 0x3;
        if opc <= 1 {
            let is_load = opc == 1;
            let is_64 = size == 3;
            let scale = 1u64 << size;
            let imm = u64::from((word >> 10) & 0xFFF) * scale;
            let rn = (word >> 5) & 0x1F;
            let rt = word & 0x1F;
            let mnem = match (is_load, size) {
                (true, 0) => "ldrb",
                (true, 1) => "ldrh",
                (true, 2 | 3) => "ldr",
                (false, 0) => "strb",
                (false, 1) => "strh",
                (false, 2 | 3) => "str",
                _ => unreachable!(),
            };
            let rt_str = arm64_reg(rt, is_64, false);
            let rn_str = arm64_reg(rn, true, true);
            let addr = if imm == 0 {
                format!("[{rn_str}]")
            } else {
                format!("[{rn_str}, #0x{imm:x}]")
            };
            return (mnem.into(), format!("{rt_str}, {addr}"));
        }
    }
    // STP / LDP (GPR signed offset / pre-index / post-index)
    if (word & 0x3C00_0000) == 0x2800_0000 {
        let opc = (word >> 30) & 0x3;
        let mode = (word >> 23) & 0x7;
        let is_load = (word & 0x0040_0000) != 0;
        if matches!(opc, 0 | 2) && matches!(mode, 1..=3) {
            let is_64 = opc == 2;
            let scale = if is_64 { 8i64 } else { 4i64 };
            let imm = sign_extend((word >> 15) & 0x7F, 7) * scale;
            let rt2 = (word >> 10) & 0x1F;
            let rn = (word >> 5) & 0x1F;
            let rt = word & 0x1F;
            let mnem = if is_load { "ldp" } else { "stp" };
            let rt_s = arm64_reg(rt, is_64, false);
            let rt2_s = arm64_reg(rt2, is_64, false);
            let rn_s = arm64_reg(rn, true, true);
            let addr = match mode {
                1 => format!("[{rn_s}], {}", format_arm64_signed_imm(imm)),
                2 => {
                    if imm == 0 {
                        format!("[{rn_s}]")
                    } else {
                        format!("[{rn_s}, {}]", format_arm64_signed_imm(imm))
                    }
                }
                3 => format!("[{rn_s}, {}]!", format_arm64_signed_imm(imm)),
                _ => unreachable!(),
            };
            return (mnem.into(), format!("{rt_s}, {rt2_s}, {addr}"));
        }
    }

    (".word".into(), format!("0x{word:08x}"))
}

fn disasm_arm64(bytes: &[u8], base_offset: u64, max_insns: usize) -> Vec<DisasmInstruction> {
    let mut out = Vec::with_capacity(max_insns.min(bytes.len().div_ceil(4)));
    let mut pos = 0usize;
    while pos < bytes.len() && out.len() < max_insns {
        if pos + 4 <= bytes.len() {
            let raw: [u8; 4] = [bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]];
            let word = u32::from_le_bytes(raw);
            let pc = base_offset.saturating_add(pos as u64);
            let (mnemonic, operands) = decode_one_arm64(word, pc);
            out.push(DisasmInstruction {
                offset: pc,
                bytes_hex: format_bytes_hex(&raw),
                mnemonic,
                operands,
            });
            pos += 4;
        } else {
            let b = bytes[pos];
            out.push(DisasmInstruction {
                offset: base_offset.saturating_add(pos as u64),
                bytes_hex: format!("{b:02X}"),
                mnemonic: ".byte".to_string(),
                operands: format!("0x{b:02x}"),
            });
            pos += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disassembles_wasm_control_locals_memory_and_arith() {
        // block (result i32); local.get 0; i32.const 42; i32.add; i32.load align=2 offset=4; call 1; end; return
        let code = [
            0x02, 0x7F, // block (result i32)
            0x20, 0x00, // local.get 0
            0x41, 0x2A, // i32.const 42
            0x6A, // i32.add
            0x28, 0x02, 0x04, // i32.load offset=4 align=2
            0x10, 0x01, // call 1
            0x0B, // end
            0x0F, // return
        ];
        let insns = disassemble_hex_slice(&code, "wasm", 0x100, 32);
        assert_eq!(insns.len(), 8);
        assert_eq!(insns[0].offset, 0x100);
        assert_eq!(insns[0].mnemonic, "block");
        assert_eq!(insns[0].operands, "(result i32)");
        assert_eq!(insns[1].mnemonic, "local.get");
        assert_eq!(insns[1].operands, "0");
        assert_eq!(insns[2].mnemonic, "i32.const");
        assert_eq!(insns[2].operands, "42");
        assert_eq!(insns[3].mnemonic, "i32.add");
        assert_eq!(insns[4].mnemonic, "i32.load");
        assert_eq!(insns[4].operands, "offset=4 align=2");
        assert_eq!(insns[5].mnemonic, "call");
        assert_eq!(insns[5].operands, "1");
        assert_eq!(insns[6].mnemonic, "end");
        assert_eq!(insns[7].mnemonic, "return");
    }

    #[test]
    fn disassembles_x86_64_prologue_calls_jumps_syscall_and_fallback() {
        let code: Vec<u8> = vec![
            0x55, // push rbp
            0x48, 0x89, 0xE5, // mov rbp, rsp
            0x48, 0x83, 0xEC, 0x20, // sub rsp, 0x20
            0x48, 0x8D, 0x05, 0x10, 0x00, 0x00, 0x00, // lea rax, [rip + 0x10]
            0x31, 0xC0, // xor eax, eax
            0xE8, 0x05, 0x00, 0x00, 0x00, // call rel32 (+5)
            0x74, 0x02, // je +2
            0x0F, 0x05, // syscall
            0xCC, // int3
            0x90, // nop
            0x5D, // pop rbp
            0xC3, // ret
            0xFE, // unknown -> .byte 0xfe
        ];
        let insns = disassemble_hex_slice(&code, "x86_64", 0x1000, 64);
        assert_eq!(insns[0].mnemonic, "push");
        assert_eq!(insns[0].operands, "rbp");
        assert_eq!(insns[1].mnemonic, "mov");
        assert_eq!(insns[1].operands, "rbp, rsp");
        assert_eq!(insns[2].mnemonic, "sub");
        assert_eq!(insns[2].operands, "rsp, 0x20");
        assert_eq!(insns[3].mnemonic, "lea");
        assert_eq!(insns[3].operands, "rax, [rip + 0x10]");
        assert_eq!(insns[4].mnemonic, "xor");
        assert_eq!(insns[4].operands, "eax, eax");
        assert_eq!(insns[5].mnemonic, "call");
        assert_eq!(insns[5].operands, "0x101b");
        assert_eq!(insns[6].mnemonic, "je");
        assert_eq!(insns[7].mnemonic, "syscall");
        assert_eq!(insns[8].mnemonic, "int3");
        assert_eq!(insns[9].mnemonic, "nop");
        assert_eq!(insns[10].mnemonic, "pop");
        assert_eq!(insns[10].operands, "rbp");
        assert_eq!(insns[11].mnemonic, "ret");
        assert_eq!(insns[12].mnemonic, ".byte");
        assert_eq!(insns[12].operands, "0xfe");
    }

    #[test]
    fn disassembles_arm64_common_instructions_and_word_fallback() {
        let words: [u32; 12] = [
            0xA9BF_7BFD, // stp x29, x30, [sp, #-0x10]!
            0xD100_83FF, // sub sp, sp, #0x20
            0xB000_0000, // adrp x0, 0x5000 (immlo=1, pc=0x4008 -> page 0x4000 + 0x1000)
            0x9000_0020, // adrp x0, 0x8000 (immhi=1 => +4 pages from 0x4000)
            0xD282_4681, // movz x1, #0x1234
            0xF900_0BE1, // str x1, [sp, #0x10]
            0xF940_0BE0, // ldr x0, [sp, #0x10]
            0x9400_0004, // bl +0x10
            0xD400_0001, // svc #0x0
            0xD503_201F, // nop
            0xA8C1_7BFD, // ldp x29, x30, [sp], #0x10
            0xD65F_03C0, // ret
        ];
        let mut bytes = Vec::new();
        for w in words {
            bytes.extend_from_slice(&w.to_le_bytes());
        }
        bytes.extend_from_slice(&0x0000_0000u32.to_le_bytes()); // unmapped -> .word
        bytes.extend_from_slice(&[0xAB, 0xCD]); // trailing <4 bytes -> .byte fallback

        let insns = disassemble_hex_slice(&bytes, "arm64", 0x4000, 32);
        assert_eq!(insns.len(), 15);
        assert_eq!(insns[0].mnemonic, "stp");
        assert_eq!(insns[0].operands, "x29, x30, [sp, #-0x10]!");
        assert_eq!(insns[1].mnemonic, "sub");
        assert_eq!(insns[1].operands, "sp, sp, #0x20");
        assert_eq!(insns[2].mnemonic, "adrp");
        assert_eq!(insns[2].operands, "x0, 0x5000");
        assert_eq!(insns[3].mnemonic, "adrp");
        assert_eq!(insns[3].operands, "x0, 0x8000");
        assert_eq!(insns[4].mnemonic, "movz");
        assert_eq!(insns[4].operands, "x1, #0x1234");
        assert_eq!(insns[5].mnemonic, "str");
        assert_eq!(insns[5].operands, "x1, [sp, #0x10]");
        assert_eq!(insns[6].mnemonic, "ldr");
        assert_eq!(insns[6].operands, "x0, [sp, #0x10]");
        assert_eq!(insns[7].mnemonic, "bl");
        assert_eq!(insns[8].mnemonic, "svc");
        assert_eq!(insns[8].operands, "#0x0");
        assert_eq!(insns[9].mnemonic, "nop");
        assert_eq!(insns[10].mnemonic, "ldp");
        assert_eq!(insns[10].operands, "x29, x30, [sp], #0x10");
        assert_eq!(insns[11].mnemonic, "ret");
        assert_eq!(insns[12].mnemonic, ".word");
        assert_eq!(insns[12].operands, "0x00000000");
        assert_eq!(insns[13].mnemonic, ".byte");
        assert_eq!(insns[13].operands, "0xab");
        assert_eq!(insns[14].mnemonic, ".byte");
        assert_eq!(insns[14].operands, "0xcd");
    }

    #[test]
    fn disassembler_handles_sleb128_rex_extended_sib_max_insns_and_unknown_arch() {
        // WASM negative SLEB128 i32.const -1 (0x7F) + f32.const 1.5 + br_table
        let mut wasm = vec![0x41, 0x7F, 0x43];
        wasm.extend_from_slice(&1.5f32.to_le_bytes());
        wasm.extend_from_slice(&[0x0E, 0x02, 0x00, 0x01, 0x02]);
        let w_insns = disassemble_hex_slice(&wasm, "wasm", 0, 10);
        assert_eq!(w_insns.len(), 3);
        assert_eq!(w_insns[0].mnemonic, "i32.const");
        assert_eq!(w_insns[0].operands, "-1");
        assert_eq!(w_insns[1].mnemonic, "f32.const");
        assert_eq!(w_insns[1].operands, "1.5");
        assert_eq!(w_insns[2].mnemonic, "br_table");
        assert_eq!(w_insns[2].operands, "0 1 default=2");

        // x86_64: endbr64, push r12 (41 54), mov rax, [rbp + rcx*4 + 0x10], je rel32, max_insns cap
        let x64 = [
            0xF3, 0x0F, 0x1E, 0xFA, // endbr64
            0x41, 0x54, // push r12
            0x48, 0x8B, 0x44, 0x8D, 0x10, // mov rax, [rbp + rcx*4 + 0x10]
            0x0F, 0x84, 0x10, 0x00, 0x00, 0x00, // je +0x10
        ];
        let x_insns = disassemble_hex_slice(&x64, "x86_64", 0x2000, 16);
        assert_eq!(x_insns.len(), 4);
        assert_eq!(x_insns[0].mnemonic, "endbr64");
        assert_eq!(x_insns[1].mnemonic, "push");
        assert_eq!(x_insns[1].operands, "r12");
        assert_eq!(x_insns[2].mnemonic, "mov");
        assert_eq!(x_insns[2].operands, "rax, [rbp + rcx*4 + 0x10]");
        assert_eq!(x_insns[3].mnemonic, "je");

        // max_insns truncation & unknown arch
        assert_eq!(disassemble_hex_slice(&x64, "x86_64", 0, 2).len(), 2);
        assert!(disassemble_hex_slice(&x64, "unknown-arch", 0, 16).is_empty());
        assert!(disassemble_hex_slice(&[], "x86_64", 0, 16).is_empty());
    }
}

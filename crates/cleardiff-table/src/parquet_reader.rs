use std::collections::HashMap;
use std::io::{Cursor, Read as _};
use std::path::Path;

use cleardiff_core::{validate_path, CoreError, CoreResult};
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};

use crate::{
    read_table_file_bounded, LoadedTable, MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_FILE_BYTES,
    MAX_TABLE_ROWS,
};

const PARQUET_MAGIC: &[u8; 4] = b"PAR1";
const MAX_PARQUET_FOOTER_BYTES: usize = 32 * 1024 * 1024;
const MAX_PARQUET_PAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_PARQUET_TOTAL_UNCOMPRESSED_BYTES: usize = 256 * 1024 * 1024;
const MAX_PARQUET_PAGES_PER_CHUNK: usize = 100_000;
const MAX_THRIFT_DEPTH: usize = 32;
const MAX_THRIFT_COLLECTION_LEN: usize = 1_000_000;
const BINARY_HEX_PREVIEW_MAX_BYTES: usize = 64;

pub(crate) fn is_parquet_ext(ext: &str) -> bool {
    matches!(ext, "parquet" | "parq")
}

/// Returns `true` when `bytes` begins and ends with the 4-byte Apache Parquet `"PAR1"` magic.
pub fn is_parquet_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 12
        && &bytes[..4] == PARQUET_MAGIC
        && &bytes[bytes.len() - 4..] == PARQUET_MAGIC
}

/// Physical storage type defined by the Apache Parquet specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParquetPhysicalType {
    Boolean,
    Int32,
    Int64,
    Int96,
    Float,
    Double,
    ByteArray,
    FixedLenByteArray,
}

impl ParquetPhysicalType {
    fn from_thrift(v: i32) -> CoreResult<Self> {
        match v {
            0 => Ok(Self::Boolean),
            1 => Ok(Self::Int32),
            2 => Ok(Self::Int64),
            3 => Ok(Self::Int96),
            4 => Ok(Self::Float),
            5 => Ok(Self::Double),
            6 => Ok(Self::ByteArray),
            7 => Ok(Self::FixedLenByteArray),
            other => Err(CoreError::ParseError(format!(
                "不支持的 Parquet 物理类型编号: {other} / Unsupported Parquet physical type: {other}"
            ))),
        }
    }
}

/// Compression codec defined by the Apache Parquet specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParquetCompression {
    Uncompressed,
    Snappy,
    Gzip,
    Lzo,
    Brotli,
    Lz4,
    Zstd,
    Lz4Raw,
}

impl ParquetCompression {
    fn from_thrift(v: i32) -> CoreResult<Self> {
        match v {
            0 => Ok(Self::Uncompressed),
            1 => Ok(Self::Snappy),
            2 => Ok(Self::Gzip),
            3 => Ok(Self::Lzo),
            4 => Ok(Self::Brotli),
            5 => Ok(Self::Lz4),
            6 => Ok(Self::Zstd),
            7 => Ok(Self::Lz4Raw),
            other => Err(CoreError::ParseError(format!(
                "不支持的 Parquet 压缩算法编号: {other} / Unsupported Parquet compression codec: {other}"
            ))),
        }
    }
}

/// Leaf column summary extracted from a Parquet file footer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParquetColumnInfo {
    pub name: String,
    pub physical_type: ParquetPhysicalType,
    pub nullable: bool,
    pub logical_type: Option<String>,
}

/// High-level metadata parsed from a Parquet `FileMetaData` footer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParquetFileMetaInfo {
    pub version: i32,
    pub num_rows: u64,
    pub num_row_groups: usize,
    pub created_by: Option<String>,
    pub columns: Vec<ParquetColumnInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepetitionType {
    Required,
    Optional,
    Repeated,
}

impl RepetitionType {
    fn from_thrift(v: i32) -> CoreResult<Self> {
        match v {
            0 => Ok(Self::Required),
            1 => Ok(Self::Optional),
            2 => Ok(Self::Repeated),
            other => Err(CoreError::ParseError(format!(
                "无效的 Parquet 重复类型: {other} / Invalid Parquet repetition type: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageEncoding {
    Plain,
    PlainDictionary,
    Rle,
    BitPacked,
    DeltaBinaryPacked,
    DeltaLengthByteArray,
    DeltaByteArray,
    RleDictionary,
    ByteStreamSplit,
}

impl PageEncoding {
    fn from_thrift(v: i32) -> CoreResult<Self> {
        match v {
            0 => Ok(Self::Plain),
            2 => Ok(Self::PlainDictionary),
            3 => Ok(Self::Rle),
            4 => Ok(Self::BitPacked),
            5 => Ok(Self::DeltaBinaryPacked),
            6 => Ok(Self::DeltaLengthByteArray),
            7 => Ok(Self::DeltaByteArray),
            8 => Ok(Self::RleDictionary),
            9 => Ok(Self::ByteStreamSplit),
            other => Err(CoreError::Unsupported(format!(
                "不支持的 Parquet 编码格式编号: {other} / Unsupported Parquet encoding: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageType {
    DataPage,
    IndexPage,
    DictionaryPage,
    DataPageV2,
}

impl PageType {
    fn from_thrift(v: i32) -> CoreResult<Self> {
        match v {
            0 => Ok(Self::DataPage),
            1 => Ok(Self::IndexPage),
            2 => Ok(Self::DictionaryPage),
            3 => Ok(Self::DataPageV2),
            other => Err(CoreError::ParseError(format!(
                "未知的 Parquet 页面类型: {other} / Unknown Parquet page type: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeUnit {
    Millis,
    Micros,
    Nanos,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LogicalHint {
    Utf8,
    Json,
    Uuid,
    Date,
    Timestamp(TimeUnit),
    Decimal { scale: i32, precision: i32 },
    UnsignedInt,
}

impl LogicalHint {
    fn label(&self) -> String {
        match self {
            Self::Utf8 => "STRING".to_string(),
            Self::Json => "JSON".to_string(),
            Self::Uuid => "UUID".to_string(),
            Self::Date => "DATE".to_string(),
            Self::Timestamp(TimeUnit::Millis) => "TIMESTAMP_MILLIS".to_string(),
            Self::Timestamp(TimeUnit::Micros) => "TIMESTAMP_MICROS".to_string(),
            Self::Timestamp(TimeUnit::Nanos) => "TIMESTAMP_NANOS".to_string(),
            Self::Decimal { scale, precision } => format!("DECIMAL({precision},{scale})"),
            Self::UnsignedInt => "UINT".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct SchemaElement {
    physical_type: Option<ParquetPhysicalType>,
    type_length: Option<i32>,
    repetition_type: Option<RepetitionType>,
    name: String,
    num_children: Option<i32>,
    converted_type: Option<i32>,
    scale: Option<i32>,
    precision: Option<i32>,
    logical_hint: Option<LogicalHint>,
}

#[derive(Debug, Clone)]
struct LeafColumnSchema {
    name: String,
    path: Vec<String>,
    physical_type: ParquetPhysicalType,
    type_length: Option<usize>,
    max_def_level: u32,
    max_rep_level: u32,
    logical_hint: Option<LogicalHint>,
}

#[derive(Debug, Clone)]
struct ColumnMetaData {
    physical_type: ParquetPhysicalType,
    path_in_schema: Vec<String>,
    codec: ParquetCompression,
    num_values: i64,
    total_compressed_size: i64,
    data_page_offset: i64,
    dictionary_page_offset: Option<i64>,
}

#[derive(Debug, Clone)]
struct ColumnChunk {
    file_path: Option<String>,
    meta_data: Option<ColumnMetaData>,
    encrypted: bool,
}

#[derive(Debug, Clone)]
struct RowGroup {
    columns: Vec<ColumnChunk>,
    num_rows: i64,
}

#[derive(Debug, Clone)]
struct FileMetaData {
    version: i32,
    schema: Vec<SchemaElement>,
    num_rows: i64,
    row_groups: Vec<RowGroup>,
    created_by: Option<String>,
    encrypted: bool,
}

#[derive(Debug, Clone)]
struct DataPageHeader {
    num_values: i32,
    encoding: PageEncoding,
    definition_level_encoding: PageEncoding,
    repetition_level_encoding: PageEncoding,
}

#[derive(Debug, Clone)]
struct DictionaryPageHeader {
    num_values: i32,
    encoding: PageEncoding,
}

#[derive(Debug, Clone)]
struct DataPageHeaderV2 {
    num_values: i32,
    encoding: PageEncoding,
    definition_levels_byte_length: i32,
    repetition_levels_byte_length: i32,
    is_compressed: bool,
}

#[derive(Debug, Clone)]
struct PageHeader {
    page_type: PageType,
    uncompressed_page_size: i32,
    compressed_page_size: i32,
    data_page_header: Option<DataPageHeader>,
    dictionary_page_header: Option<DictionaryPageHeader>,
    data_page_header_v2: Option<DataPageHeaderV2>,
}

// ---------------------------------------------------------------------------
// Thrift Compact Protocol Reader (TCompactProtocol)
// ---------------------------------------------------------------------------

struct CompactReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> CompactReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn position(&self) -> usize {
        self.pos
    }

    fn read_u8(&mut self) -> CoreResult<u8> {
        if self.pos >= self.data.len() {
            return Err(CoreError::ParseError(
                "Parquet 元数据意外截断 / Unexpected EOF while decoding Parquet metadata".into(),
            ));
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_bytes(&mut self, len: usize) -> CoreResult<&'a [u8]> {
        let end = self.pos.checked_add(len).ok_or_else(|| {
            CoreError::ParseError("Parquet 字节长度溢出 / Parquet byte length overflow".into())
        })?;
        if end > self.data.len() {
            return Err(CoreError::ParseError(
                "Parquet 元数据长度越界 / Parquet metadata slice out of bounds".into(),
            ));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn skip_bytes(&mut self, len: usize) -> CoreResult<()> {
        let _ = self.read_bytes(len)?;
        Ok(())
    }

    fn read_varint_u64(&mut self) -> CoreResult<u64> {
        let mut result = 0u64;
        let mut shift = 0u32;
        for _ in 0..10 {
            let b = self.read_u8()?;
            if shift == 63 && (b & 0x7E) != 0 {
                return Err(CoreError::ParseError(
                    "Parquet Varint 整数溢出 / Parquet varint overflow".into(),
                ));
            }
            result |= u64::from(b & 0x7F) << shift;
            if (b & 0x80) == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(CoreError::ParseError(
            "Parquet Varint 编码过长 / Parquet varint exceeds 10 bytes".into(),
        ))
    }

    fn read_varint_usize(&mut self) -> CoreResult<usize> {
        let v = self.read_varint_u64()?;
        usize::try_from(v).map_err(|_| {
            CoreError::ParseError("Parquet 长度字段溢出 / Parquet length field overflow".into())
        })
    }

    fn read_i16(&mut self) -> CoreResult<i16> {
        let raw = self.read_varint_u64()?;
        let n = u16::try_from(raw).map_err(|_| {
            CoreError::ParseError("Parquet i16 字段溢出 / Parquet i16 field overflow".into())
        })?;
        Ok(((n >> 1) as i16) ^ -((n & 1) as i16))
    }

    fn read_i32(&mut self) -> CoreResult<i32> {
        let raw = self.read_varint_u64()?;
        let n = u32::try_from(raw).map_err(|_| {
            CoreError::ParseError("Parquet i32 字段溢出 / Parquet i32 field overflow".into())
        })?;
        Ok(((n >> 1) as i32) ^ -((n & 1) as i32))
    }

    fn read_i64(&mut self) -> CoreResult<i64> {
        let raw = self.read_varint_u64()?;
        Ok(((raw >> 1) as i64) ^ -((raw & 1) as i64))
    }

    fn read_string(&mut self) -> CoreResult<String> {
        let len = self.read_varint_usize()?;
        let bytes = self.read_bytes(len)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_field_header(&mut self, last_field_id: &mut i16) -> CoreResult<Option<(i16, u8)>> {
        let b = self.read_u8()?;
        if b == 0 {
            return Ok(None);
        }
        let type_id = b & 0x0F;
        let delta = i16::from(b >> 4);
        let field_id = if delta == 0 {
            self.read_i16()?
        } else {
            last_field_id.checked_add(delta).ok_or_else(|| {
                CoreError::ParseError("Parquet 字段编号溢出 / Parquet field id overflow".into())
            })?
        };
        *last_field_id = field_id;
        Ok(Some((field_id, type_id)))
    }

    fn read_list_header(&mut self) -> CoreResult<(u8, usize)> {
        let b = self.read_u8()?;
        let elem_type = b & 0x0F;
        let size_tag = usize::from(b >> 4);
        let len = if size_tag == 0x0F {
            self.read_varint_usize()?
        } else {
            size_tag
        };
        if len > MAX_THRIFT_COLLECTION_LEN {
            return Err(CoreError::FileTooLarge(format!(
                "Parquet 元数据集合长度 ({len}) 超出安全上限 / Parquet metadata list exceeds safety limit"
            )));
        }
        Ok((elem_type, len))
    }

    fn skip_field(&mut self, type_id: u8, depth: usize) -> CoreResult<()> {
        if depth > MAX_THRIFT_DEPTH {
            return Err(CoreError::ParseError(
                "Parquet 元数据嵌套过深 / Parquet metadata nesting depth exceeded".into(),
            ));
        }
        match type_id {
            1 | 2 => Ok(()), // Inline bool in struct field
            3 => {
                let _ = self.read_u8()?;
                Ok(())
            }
            4..=6 => {
                let _ = self.read_varint_u64()?;
                Ok(())
            }
            7 => self.skip_bytes(8),
            8 => {
                let len = self.read_varint_usize()?;
                self.skip_bytes(len)
            }
            9 | 10 => {
                let (et, len) = self.read_list_header()?;
                for _ in 0..len {
                    self.skip_collection_elem(et, depth + 1)?;
                }
                Ok(())
            }
            11 => {
                let len = self.read_varint_usize()?;
                if len > MAX_THRIFT_COLLECTION_LEN {
                    return Err(CoreError::FileTooLarge(
                        "Parquet 元数据映射长度超出安全上限 / Parquet metadata map exceeds safety limit"
                            .into(),
                    ));
                }
                if len > 0 {
                    let kv = self.read_u8()?;
                    let kt = kv >> 4;
                    let vt = kv & 0x0F;
                    for _ in 0..len {
                        self.skip_collection_elem(kt, depth + 1)?;
                        self.skip_collection_elem(vt, depth + 1)?;
                    }
                }
                Ok(())
            }
            12 => {
                let mut last_id = 0i16;
                while let Some((_, tid)) = self.read_field_header(&mut last_id)? {
                    self.skip_field(tid, depth + 1)?;
                }
                Ok(())
            }
            13 => self.skip_bytes(16),
            other => Err(CoreError::ParseError(format!(
                "无效的 Parquet 元数据字段类型: {other} / Invalid Thrift compact type: {other}"
            ))),
        }
    }

    fn skip_collection_elem(&mut self, elem_type: u8, depth: usize) -> CoreResult<()> {
        if elem_type == 1 || elem_type == 2 {
            let _ = self.read_u8()?;
            return Ok(());
        }
        self.skip_field(elem_type, depth)
    }

    fn read_empty_struct(&mut self, depth: usize) -> CoreResult<()> {
        self.skip_field(12, depth)
    }

    fn read_time_unit_struct(&mut self, depth: usize) -> CoreResult<Option<TimeUnit>> {
        let mut last_id = 0i16;
        let mut unit = None;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 12) => {
                    self.read_empty_struct(depth + 1)?;
                    unit = Some(TimeUnit::Millis);
                }
                (2, 12) => {
                    self.read_empty_struct(depth + 1)?;
                    unit = Some(TimeUnit::Micros);
                }
                (3, 12) => {
                    self.read_empty_struct(depth + 1)?;
                    unit = Some(TimeUnit::Nanos);
                }
                _ => self.skip_field(tid, depth + 1)?,
            }
        }
        Ok(unit)
    }

    fn read_logical_type(&mut self, depth: usize) -> CoreResult<Option<LogicalHint>> {
        let mut last_id = 0i16;
        let mut hint = None;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 12) => {
                    self.read_empty_struct(depth + 1)?;
                    hint = Some(LogicalHint::Utf8);
                }
                (5, 12) => {
                    let mut dec_last = 0i16;
                    let mut scale = 0i32;
                    let mut precision = 0i32;
                    while let Some((df, dt)) = self.read_field_header(&mut dec_last)? {
                        match (df, dt) {
                            (1, 5) => scale = self.read_i32()?,
                            (2, 5) => precision = self.read_i32()?,
                            _ => self.skip_field(dt, depth + 2)?,
                        }
                    }
                    hint = Some(LogicalHint::Decimal { scale, precision });
                }
                (6, 12) => {
                    self.read_empty_struct(depth + 1)?;
                    hint = Some(LogicalHint::Date);
                }
                (8, 12) => {
                    let mut ts_last = 0i16;
                    let mut unit = TimeUnit::Millis;
                    while let Some((tf, tt)) = self.read_field_header(&mut ts_last)? {
                        match (tf, tt) {
                            (2, 12) => {
                                if let Some(u) = self.read_time_unit_struct(depth + 2)? {
                                    unit = u;
                                }
                            }
                            _ => self.skip_field(tt, depth + 2)?,
                        }
                    }
                    hint = Some(LogicalHint::Timestamp(unit));
                }
                (10, 12) => {
                    let mut int_last = 0i16;
                    let mut is_signed = true;
                    while let Some((inf, intt)) = self.read_field_header(&mut int_last)? {
                        match (inf, intt) {
                            (2, 1) => is_signed = true,
                            (2, 2) => is_signed = false,
                            _ => self.skip_field(intt, depth + 2)?,
                        }
                    }
                    if !is_signed {
                        hint = Some(LogicalHint::UnsignedInt);
                    }
                }
                (12, 12) => {
                    self.read_empty_struct(depth + 1)?;
                    hint = Some(LogicalHint::Json);
                }
                (14, 12) => {
                    self.read_empty_struct(depth + 1)?;
                    hint = Some(LogicalHint::Uuid);
                }
                _ => self.skip_field(tid, depth + 1)?,
            }
        }
        Ok(hint)
    }

    fn read_schema_element(&mut self) -> CoreResult<SchemaElement> {
        let mut elem = SchemaElement::default();
        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 5) => elem.physical_type = Some(ParquetPhysicalType::from_thrift(self.read_i32()?)?),
                (2, 5) => elem.type_length = Some(self.read_i32()?),
                (3, 5) => elem.repetition_type = Some(RepetitionType::from_thrift(self.read_i32()?)?),
                (4, 8) => elem.name = self.read_string()?,
                (5, 5) => elem.num_children = Some(self.read_i32()?),
                (6, 5) => elem.converted_type = Some(self.read_i32()?),
                (7, 5) => elem.scale = Some(self.read_i32()?),
                (8, 5) => elem.precision = Some(self.read_i32()?),
                (10, 12) => elem.logical_hint = self.read_logical_type(1)?,
                _ => self.skip_field(tid, 1)?,
            }
        }
        Ok(elem)
    }

    fn read_column_metadata(&mut self) -> CoreResult<ColumnMetaData> {
        let mut physical_type = None;
        let mut path_in_schema = Vec::new();
        let mut codec = ParquetCompression::Uncompressed;
        let mut num_values = 0i64;
        let mut total_compressed_size = 0i64;
        let mut data_page_offset = 0i64;
        let mut dictionary_page_offset = None;

        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 5) => physical_type = Some(ParquetPhysicalType::from_thrift(self.read_i32()?)?),
                (3, 9) => {
                    let (et, len) = self.read_list_header()?;
                    if et != 8 {
                        return Err(CoreError::ParseError(
                            "Parquet path_in_schema 元素类型无效 / Invalid path_in_schema element type"
                                .into(),
                        ));
                    }
                    path_in_schema.reserve(len.min(32));
                    for _ in 0..len {
                        path_in_schema.push(self.read_string()?);
                    }
                }
                (4, 5) => codec = ParquetCompression::from_thrift(self.read_i32()?)?,
                (5, 6) => num_values = self.read_i64()?,
                (7, 6) => total_compressed_size = self.read_i64()?,
                (9, 6) => data_page_offset = self.read_i64()?,
                (11, 6) => dictionary_page_offset = Some(self.read_i64()?),
                _ => self.skip_field(tid, 1)?,
            }
        }

        let physical_type = physical_type.ok_or_else(|| {
            CoreError::ParseError(
                "Parquet ColumnMetaData 缺少物理类型 / Missing physical type in ColumnMetaData"
                    .into(),
            )
        })?;
        Ok(ColumnMetaData {
            physical_type,
            path_in_schema,
            codec,
            num_values,
            total_compressed_size,
            data_page_offset,
            dictionary_page_offset,
        })
    }

    fn read_column_chunk(&mut self) -> CoreResult<ColumnChunk> {
        let mut file_path = None;
        let mut meta_data = None;
        let mut encrypted = false;
        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 8) => file_path = Some(self.read_string()?),
                (3, 12) => meta_data = Some(self.read_column_metadata()?),
                (9, 8) => {
                    encrypted = true;
                    self.skip_field(tid, 1)?;
                }
                _ => self.skip_field(tid, 1)?,
            }
        }
        Ok(ColumnChunk {
            file_path,
            meta_data,
            encrypted,
        })
    }

    fn read_row_group(&mut self) -> CoreResult<RowGroup> {
        let mut columns = Vec::new();
        let mut num_rows = 0i64;
        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 9) => {
                    let (et, len) = self.read_list_header()?;
                    if et != 12 {
                        return Err(CoreError::ParseError(
                            "Parquet RowGroup.columns 元素类型无效 / Invalid RowGroup.columns type"
                                .into(),
                        ));
                    }
                    if len > MAX_TABLE_COLS {
                        return Err(CoreError::FileTooLarge(format!(
                            "Parquet 列数 ({len}) 超过上限 {MAX_TABLE_COLS} 列 / Parquet exceeds {MAX_TABLE_COLS} columns"
                        )));
                    }
                    columns.reserve(len);
                    for _ in 0..len {
                        columns.push(self.read_column_chunk()?);
                    }
                }
                (3, 6) => num_rows = self.read_i64()?,
                _ => self.skip_field(tid, 1)?,
            }
        }
        Ok(RowGroup { columns, num_rows })
    }

    fn read_file_metadata(&mut self) -> CoreResult<FileMetaData> {
        let mut version = 1i32;
        let mut schema = Vec::new();
        let mut num_rows = 0i64;
        let mut row_groups = Vec::new();
        let mut created_by = None;
        let mut encrypted = false;

        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 5) => version = self.read_i32()?,
                (2, 9) => {
                    let (et, len) = self.read_list_header()?;
                    if et != 12 {
                        return Err(CoreError::ParseError(
                            "Parquet schema 元素类型无效 / Invalid Parquet schema list type".into(),
                        ));
                    }
                    if len > MAX_TABLE_COLS * 4 {
                        return Err(CoreError::FileTooLarge(format!(
                            "Parquet Schema 节点数 ({len}) 超出安全上限 / Parquet schema exceeds safety limit"
                        )));
                    }
                    schema.reserve(len);
                    for _ in 0..len {
                        schema.push(self.read_schema_element()?);
                    }
                }
                (3, 6) => num_rows = self.read_i64()?,
                (4, 9) => {
                    let (et, len) = self.read_list_header()?;
                    if et != 12 {
                        return Err(CoreError::ParseError(
                            "Parquet row_groups 元素类型无效 / Invalid row_groups list type".into(),
                        ));
                    }
                    row_groups.reserve(len.min(1024));
                    for _ in 0..len {
                        row_groups.push(self.read_row_group()?);
                    }
                }
                (6, 8) => created_by = Some(self.read_string()?),
                (8, _) => {
                    encrypted = true;
                    self.skip_field(tid, 1)?;
                }
                _ => self.skip_field(tid, 1)?,
            }
        }
        Ok(FileMetaData {
            version,
            schema,
            num_rows,
            row_groups,
            created_by,
            encrypted,
        })
    }

    fn read_data_page_header(&mut self) -> CoreResult<DataPageHeader> {
        let mut num_values = 0i32;
        let mut encoding = PageEncoding::Plain;
        let mut definition_level_encoding = PageEncoding::Rle;
        let mut repetition_level_encoding = PageEncoding::Rle;
        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 5) => num_values = self.read_i32()?,
                (2, 5) => encoding = PageEncoding::from_thrift(self.read_i32()?)?,
                (3, 5) => definition_level_encoding = PageEncoding::from_thrift(self.read_i32()?)?,
                (4, 5) => repetition_level_encoding = PageEncoding::from_thrift(self.read_i32()?)?,
                _ => self.skip_field(tid, 1)?,
            }
        }
        Ok(DataPageHeader {
            num_values,
            encoding,
            definition_level_encoding,
            repetition_level_encoding,
        })
    }

    fn read_dictionary_page_header(&mut self) -> CoreResult<DictionaryPageHeader> {
        let mut num_values = 0i32;
        let mut encoding = PageEncoding::Plain;
        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 5) => num_values = self.read_i32()?,
                (2, 5) => encoding = PageEncoding::from_thrift(self.read_i32()?)?,
                _ => self.skip_field(tid, 1)?,
            }
        }
        Ok(DictionaryPageHeader {
            num_values,
            encoding,
        })
    }

    fn read_data_page_header_v2(&mut self) -> CoreResult<DataPageHeaderV2> {
        let mut num_values = 0i32;
        let mut encoding = PageEncoding::Plain;
        let mut definition_levels_byte_length = 0i32;
        let mut repetition_levels_byte_length = 0i32;
        let mut is_compressed = true; // Parquet spec default for DataPageHeaderV2::is_compressed
        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 5) => num_values = self.read_i32()?,
                (4, 5) => encoding = PageEncoding::from_thrift(self.read_i32()?)?,
                (5, 5) => definition_levels_byte_length = self.read_i32()?,
                (6, 5) => repetition_levels_byte_length = self.read_i32()?,
                (7, 1) => is_compressed = true,
                (7, 2) => is_compressed = false,
                _ => self.skip_field(tid, 1)?,
            }
        }
        Ok(DataPageHeaderV2 {
            num_values,
            encoding,
            definition_levels_byte_length,
            repetition_levels_byte_length,
            is_compressed,
        })
    }

    fn read_page_header(&mut self) -> CoreResult<PageHeader> {
        let mut page_type = None;
        let mut uncompressed_page_size = 0i32;
        let mut compressed_page_size = 0i32;
        let mut data_page_header = None;
        let mut dictionary_page_header = None;
        let mut data_page_header_v2 = None;

        let mut last_id = 0i16;
        while let Some((fid, tid)) = self.read_field_header(&mut last_id)? {
            match (fid, tid) {
                (1, 5) => page_type = Some(PageType::from_thrift(self.read_i32()?)?),
                (2, 5) => uncompressed_page_size = self.read_i32()?,
                (3, 5) => compressed_page_size = self.read_i32()?,
                (5, 12) => data_page_header = Some(self.read_data_page_header()?),
                (7, 12) => dictionary_page_header = Some(self.read_dictionary_page_header()?),
                (8, 12) => data_page_header_v2 = Some(self.read_data_page_header_v2()?),
                _ => self.skip_field(tid, 1)?,
            }
        }

        let page_type = page_type.ok_or_else(|| {
            CoreError::ParseError(
                "Parquet PageHeader 缺少页面类型 / Missing page_type in PageHeader".into(),
            )
        })?;
        Ok(PageHeader {
            page_type,
            uncompressed_page_size,
            compressed_page_size,
            data_page_header,
            dictionary_page_header,
            data_page_header_v2,
        })
    }
}

// ---------------------------------------------------------------------------
// Schema Tree Flattening
// ---------------------------------------------------------------------------

fn resolve_logical_hint(elem: &SchemaElement) -> Option<LogicalHint> {
    if let Some(hint) = &elem.logical_hint {
        return Some(hint.clone());
    }
    match elem.converted_type {
        Some(0 | 4) => Some(LogicalHint::Utf8),
        Some(5) => Some(LogicalHint::Decimal {
            scale: elem.scale.unwrap_or(0),
            precision: elem.precision.unwrap_or(0),
        }),
        Some(6) => Some(LogicalHint::Date),
        Some(9) => Some(LogicalHint::Timestamp(TimeUnit::Millis)),
        Some(10) => Some(LogicalHint::Timestamp(TimeUnit::Micros)),
        Some(11..=14) => Some(LogicalHint::UnsignedInt),
        Some(19) => Some(LogicalHint::Json),
        _ => None,
    }
}

fn flatten_schema(elements: &[SchemaElement]) -> CoreResult<Vec<LeafColumnSchema>> {
    if elements.is_empty() {
        return Err(CoreError::ParseError(
            "Parquet 文件缺少 Schema 定义 / Parquet file has an empty schema".into(),
        ));
    }
    let root = &elements[0];
    let root_children = usize::try_from(root.num_children.unwrap_or(0)).map_err(|_| {
        CoreError::ParseError("Parquet 根 Schema 子节点数量无效 / Invalid root num_children".into())
    })?;

    let mut leaves = Vec::new();
    let mut cursor = 1usize;
    let mut path_stack: Vec<String> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn walk_children(
        elements: &[SchemaElement],
        cursor: &mut usize,
        count: usize,
        def_level: u32,
        rep_level: u32,
        path_stack: &mut Vec<String>,
        leaves: &mut Vec<LeafColumnSchema>,
        depth: usize,
    ) -> CoreResult<()> {
        if depth > MAX_THRIFT_DEPTH {
            return Err(CoreError::ParseError(
                "Parquet Schema 嵌套层级过深 / Parquet schema nesting exceeds limit".into(),
            ));
        }
        for _ in 0..count {
            let elem = elements.get(*cursor).ok_or_else(|| {
                CoreError::ParseError(
                    "Parquet Schema 节点数量与声明不匹配 / Truncated Parquet schema elements"
                        .into(),
                )
            })?;
            *cursor += 1;

            let rep = elem.repetition_type.unwrap_or(RepetitionType::Optional);
            let next_def = def_level + u32::from(rep != RepetitionType::Required);
            let next_rep = rep_level + u32::from(rep == RepetitionType::Repeated);

            path_stack.push(elem.name.clone());
            let children = elem.num_children.unwrap_or(0);
            if children > 0 && elem.physical_type.is_none() {
                walk_children(
                    elements,
                    cursor,
                    children as usize,
                    next_def,
                    next_rep,
                    path_stack,
                    leaves,
                    depth + 1,
                )?;
            } else if let Some(physical_type) = elem.physical_type {
                if leaves.len() >= MAX_TABLE_COLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "Parquet 列数超过上限 {MAX_TABLE_COLS} 列 / Parquet exceeds {MAX_TABLE_COLS} columns"
                    )));
                }
                let type_length = match elem.type_length {
                    Some(len) if len > 0 => Some(len as usize),
                    _ => None,
                };
                leaves.push(LeafColumnSchema {
                    name: path_stack.join("."),
                    path: path_stack.clone(),
                    physical_type,
                    type_length,
                    max_def_level: next_def,
                    max_rep_level: next_rep,
                    logical_hint: resolve_logical_hint(elem),
                });
            }
            path_stack.pop();
        }
        Ok(())
    }

    walk_children(
        elements,
        &mut cursor,
        root_children,
        0,
        0,
        &mut path_stack,
        &mut leaves,
        0,
    )?;
    Ok(leaves)
}

// ---------------------------------------------------------------------------
// Compression Decompressors (UNCOMPRESSED / GZIP / ZSTD / SNAPPY)
// ---------------------------------------------------------------------------

fn decompress_snappy_raw(input: &[u8], max_out: usize) -> CoreResult<Vec<u8>> {
    let mut pos = 0usize;
    let mut expected_len = 0u64;
    let mut shift = 0u32;
    loop {
        if pos >= input.len() || shift >= 64 {
            return Err(CoreError::ParseError(
                "Parquet Snappy 头部截断或溢出 / Invalid Snappy length varint".into(),
            ));
        }
        let b = input[pos];
        pos += 1;
        expected_len |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            break;
        }
        shift += 7;
    }
    let expected_len = usize::try_from(expected_len).map_err(|_| {
        CoreError::FileTooLarge("Parquet Snappy 解压长度溢出 / Snappy uncompressed length overflow".into())
    })?;
    if expected_len > max_out {
        return Err(CoreError::FileTooLarge(format!(
            "Parquet Snappy 解压大小 ({expected_len}) 超过上限 ({max_out}) / Snappy page exceeds limit"
        )));
    }

    let mut out = Vec::with_capacity(expected_len.min(1024 * 1024));
    while pos < input.len() {
        let tag = input[pos];
        pos += 1;
        let kind = tag & 0x03;
        if kind == 0 {
            // Literal
            let mut len = usize::from(tag >> 2) + 1;
            if len > 60 {
                let extra = len - 60;
                if pos + extra > input.len() {
                    return Err(CoreError::ParseError(
                        "Parquet Snappy 字面量长度截断 / Truncated Snappy literal length".into(),
                    ));
                }
                let mut v = 0usize;
                for i in 0..extra {
                    v |= usize::from(input[pos + i]) << (i * 8);
                }
                pos += extra;
                len = v.checked_add(1).ok_or_else(|| {
                    CoreError::ParseError("Parquet Snappy 字面量长度溢出 / Snappy literal overflow".into())
                })?;
            }
            if pos + len > input.len() || out.len().saturating_add(len) > expected_len {
                return Err(CoreError::ParseError(
                    "Parquet Snappy 字面量越界 / Snappy literal out of bounds".into(),
                ));
            }
            out.extend_from_slice(&input[pos..pos + len]);
            pos += len;
        } else {
            let (copy_len, offset) = match kind {
                1 => {
                    if pos >= input.len() {
                        return Err(CoreError::ParseError(
                            "Parquet Snappy 拷贝偏移截断 / Truncated Snappy copy-1".into(),
                        ));
                    }
                    let len = usize::from((tag >> 2) & 0x07) + 4;
                    let off = (usize::from(tag & 0xE0) << 3) | usize::from(input[pos]);
                    pos += 1;
                    (len, off)
                }
                2 => {
                    if pos + 2 > input.len() {
                        return Err(CoreError::ParseError(
                            "Parquet Snappy 拷贝偏移截断 / Truncated Snappy copy-2".into(),
                        ));
                    }
                    let len = usize::from(tag >> 2) + 1;
                    let off = usize::from(u16::from_le_bytes([input[pos], input[pos + 1]]));
                    pos += 2;
                    (len, off)
                }
                _ => {
                    if pos + 4 > input.len() {
                        return Err(CoreError::ParseError(
                            "Parquet Snappy 拷贝偏移截断 / Truncated Snappy copy-4".into(),
                        ));
                    }
                    let len = usize::from(tag >> 2) + 1;
                    let off = u32::from_le_bytes([
                        input[pos],
                        input[pos + 1],
                        input[pos + 2],
                        input[pos + 3],
                    ]) as usize;
                    pos += 4;
                    (len, off)
                }
            };
            if offset == 0 || offset > out.len() || out.len().saturating_add(copy_len) > expected_len
            {
                return Err(CoreError::ParseError(
                    "Parquet Snappy 回溯偏移无效 / Invalid Snappy copy offset".into(),
                ));
            }
            for _ in 0..copy_len {
                let b = out[out.len() - offset];
                out.push(b);
            }
        }
    }
    if out.len() != expected_len {
        return Err(CoreError::ParseError(format!(
            "Parquet Snappy 解压长度不匹配 (期望 {expected_len}, 实际 {}) / Snappy length mismatch",
            out.len()
        )));
    }
    Ok(out)
}

fn decompress_page_payload(
    codec: ParquetCompression,
    compressed: &[u8],
    expected_uncompressed_len: usize,
    total_decompressed: &mut usize,
) -> CoreResult<Vec<u8>> {
    if expected_uncompressed_len > MAX_PARQUET_PAGE_BYTES {
        return Err(CoreError::FileTooLarge(format!(
            "Parquet 数据页解压体积 ({expected_uncompressed_len} B) 超过单页安全上限 / Parquet page exceeds uncompressed budget"
        )));
    }
    if total_decompressed
        .checked_add(expected_uncompressed_len)
        .is_none_or(|sum| sum > MAX_PARQUET_TOTAL_UNCOMPRESSED_BYTES)
    {
        return Err(CoreError::FileTooLarge(
            "Parquet 累计解压体积超过安全上限 (256 MB) / Parquet total uncompressed size exceeds safety cap"
                .into(),
        ));
    }

    let out = match codec {
        ParquetCompression::Uncompressed => {
            if compressed.len() != expected_uncompressed_len {
                return Err(CoreError::ParseError(format!(
                    "Parquet 未压缩页长度不匹配 (声明 {expected_uncompressed_len}, 实际 {}) / Uncompressed page size mismatch",
                    compressed.len()
                )));
            }
            compressed.to_vec()
        }
        ParquetCompression::Gzip => {
            let mut decoder = GzDecoder::new(compressed);
            let mut buf = Vec::with_capacity(expected_uncompressed_len.min(1024 * 1024));
            decoder
                .by_ref()
                .take((expected_uncompressed_len as u64).saturating_add(1))
                .read_to_end(&mut buf)
                .map_err(|e| {
                    CoreError::ParseError(format!("Parquet GZIP 解压失败: {e}"))
                })?;
            if buf.len() > expected_uncompressed_len {
                return Err(CoreError::FileTooLarge(
                    "Parquet GZIP 数据页解压结果超过页头声明大小，疑似压缩炸弹 / Parquet GZIP page exceeded declared uncompressed size"
                        .into(),
                ));
            }
            buf
        }
        ParquetCompression::Zstd => {
            let mut decoder = ruzstd::decoding::StreamingDecoder::new(Cursor::new(compressed))
                .map_err(|e| CoreError::ParseError(format!("Parquet ZSTD 初始化失败: {e}")))?;
            let mut buf = Vec::with_capacity(expected_uncompressed_len.min(1024 * 1024));
            decoder
                .by_ref()
                .take((expected_uncompressed_len as u64).saturating_add(1))
                .read_to_end(&mut buf)
                .map_err(|e| CoreError::ParseError(format!("Parquet ZSTD 解压失败: {e}")))?;
            if buf.len() > expected_uncompressed_len {
                return Err(CoreError::FileTooLarge(
                    "Parquet ZSTD 数据页解压结果超过页头声明大小，疑似压缩炸弹 / Parquet ZSTD page exceeded declared uncompressed size"
                        .into(),
                ));
            }
            buf
        }
        ParquetCompression::Snappy => decompress_snappy_raw(compressed, expected_uncompressed_len)?,
        other => {
            return Err(CoreError::Unsupported(format!(
                "暂不支持 Parquet 压缩格式 {other:?}（当前支持 UNCOMPRESSED / GZIP / ZSTD / SNAPPY）"
            )));
        }
    };

    *total_decompressed = total_decompressed.saturating_add(out.len());
    Ok(out)
}

// ---------------------------------------------------------------------------
// RLE / Bit-Packed Hybrid & Legacy Bit-Packed Decoders
// ---------------------------------------------------------------------------

fn bit_width_for_max(max_val: u32) -> u8 {
    if max_val == 0 {
        0
    } else {
        (32 - max_val.leading_zeros()) as u8
    }
}

fn read_unsigned_varint(buf: &[u8], pos: &mut usize) -> CoreResult<u64> {
    let mut res = 0u64;
    let mut shift = 0u32;
    for _ in 0..10 {
        if *pos >= buf.len() {
            return Err(CoreError::ParseError(
                "Parquet RLE 头部意外截断 / Truncated RLE run header".into(),
            ));
        }
        let b = buf[*pos];
        *pos += 1;
        if shift == 63 && (b & 0x7E) != 0 {
            return Err(CoreError::ParseError(
                "Parquet RLE 头部溢出 / RLE header varint overflow".into(),
            ));
        }
        res |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(res);
        }
        shift += 7;
    }
    Err(CoreError::ParseError(
        "Parquet RLE 头部 varint 超过 10 字节 / RLE header varint too long".into(),
    ))
}

fn decode_rle_bitpacked_hybrid(
    buf: &[u8],
    bit_width: u8,
    expected_count: usize,
) -> CoreResult<(Vec<u32>, usize)> {
    if expected_count == 0 {
        return Ok((Vec::new(), 0));
    }
    if bit_width == 0 {
        return Ok((vec![0u32; expected_count], 0));
    }
    if bit_width > 32 {
        return Err(CoreError::ParseError(format!(
            "无效的 RLE 位宽: {bit_width} / Invalid RLE bit width: {bit_width}"
        )));
    }

    let mut out = Vec::with_capacity(expected_count.min(65_536));
    let mut pos = 0usize;
    let byte_width = usize::from(bit_width).div_ceil(8);
    let mask: u64 = if bit_width == 32 {
        u64::from(u32::MAX)
    } else {
        (1u64 << bit_width) - 1
    };

    while out.len() < expected_count {
        let header = read_unsigned_varint(buf, &mut pos)?;
        if (header & 1) == 0 {
            // RLE run
            let run_len = usize::try_from(header >> 1).map_err(|_| {
                CoreError::ParseError("Parquet RLE 长度溢出 / RLE run length overflow".into())
            })?;
            if pos + byte_width > buf.len() {
                return Err(CoreError::ParseError(
                    "Parquet RLE 数据值被截断 / Truncated RLE run value".into(),
                ));
            }
            let mut val = 0u32;
            for i in 0..byte_width {
                val |= u32::from(buf[pos + i]) << (i * 8);
            }
            pos += byte_width;
            let take = run_len.min(expected_count - out.len());
            out.resize(out.len() + take, val);
        } else {
            // Bit-packed run (groups of 8 values)
            let num_groups = usize::try_from(header >> 1).map_err(|_| {
                CoreError::ParseError("Parquet 位打包组数溢出 / Bit-packed group overflow".into())
            })?;
            let total_packed = num_groups.checked_mul(8).ok_or_else(|| {
                CoreError::ParseError("Parquet 位打包数量溢出 / Bit-packed count overflow".into())
            })?;
            let bytes_needed = num_groups.checked_mul(usize::from(bit_width)).ok_or_else(|| {
                CoreError::ParseError("Parquet 位打包字节数溢出 / Bit-packed bytes overflow".into())
            })?;
            if pos + bytes_needed > buf.len() {
                return Err(CoreError::ParseError(
                    "Parquet 位打包数据截断 / Truncated bit-packed run".into(),
                ));
            }
            let packed = &buf[pos..pos + bytes_needed];
            pos += bytes_needed;

            let mut bit_buf = 0u64;
            let mut bits_in_buf = 0u32;
            let mut b_idx = 0usize;
            for _ in 0..total_packed {
                while bits_in_buf < u32::from(bit_width) {
                    bit_buf |= u64::from(packed[b_idx]) << bits_in_buf;
                    b_idx += 1;
                    bits_in_buf += 8;
                }
                let val = (bit_buf & mask) as u32;
                bit_buf >>= bit_width;
                bits_in_buf -= u32::from(bit_width);
                if out.len() < expected_count {
                    out.push(val);
                }
            }
        }
    }

    Ok((out, pos))
}

fn decode_legacy_bit_packed_levels(
    buf: &[u8],
    bit_width: u8,
    expected_count: usize,
) -> CoreResult<(Vec<u32>, usize)> {
    if expected_count == 0 || bit_width == 0 {
        return Ok((vec![0u32; expected_count], 0));
    }
    let total_bits = expected_count.checked_mul(usize::from(bit_width)).ok_or_else(|| {
        CoreError::ParseError("Parquet BIT_PACKED 位数溢出 / BIT_PACKED bit count overflow".into())
    })?;
    let total_bytes = total_bits.div_ceil(8);
    if total_bytes > buf.len() {
        return Err(CoreError::ParseError(
            "Parquet BIT_PACKED 级别流截断 / Truncated BIT_PACKED level stream".into(),
        ));
    }
    let mut out = Vec::with_capacity(expected_count.min(65_536));
    let mut bit_pos = 0usize;
    for _ in 0..expected_count {
        let mut val = 0u32;
        for _ in 0..bit_width {
            let byte = buf[bit_pos / 8];
            let bit = (byte >> (7 - (bit_pos % 8))) & 1;
            val = (val << 1) | u32::from(bit);
            bit_pos += 1;
        }
        out.push(val);
    }
    Ok((out, total_bytes))
}

fn decode_v1_levels(
    buf: &[u8],
    max_level: u32,
    encoding: PageEncoding,
    num_values: usize,
) -> CoreResult<(Vec<u32>, usize)> {
    if max_level == 0 {
        return Ok((vec![0u32; num_values], 0));
    }
    let bit_width = bit_width_for_max(max_level);
    match encoding {
        PageEncoding::Rle => {
            if buf.len() < 4 {
                return Err(CoreError::ParseError(
                    "Parquet 数据页缺少 RLE 长度前缀 / Missing 4-byte RLE level length prefix"
                        .into(),
                ));
            }
            let byte_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            let end = 4usize.checked_add(byte_len).ok_or_else(|| {
                CoreError::ParseError("Parquet RLE 级别长度溢出 / RLE level length overflow".into())
            })?;
            if end > buf.len() {
                return Err(CoreError::ParseError(
                    "Parquet RLE 级别流越界 / RLE level stream exceeds page buffer".into(),
                ));
            }
            let (levels, _) = decode_rle_bitpacked_hybrid(&buf[4..end], bit_width, num_values)?;
            Ok((levels, end))
        }
        PageEncoding::BitPacked => decode_legacy_bit_packed_levels(buf, bit_width, num_values),
        other => Err(CoreError::Unsupported(format!(
            "不支持的 Parquet 级别编码: {other:?} / Unsupported Parquet level encoding: {other:?}"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Value Formatting (Physical + Logical Types)
// ---------------------------------------------------------------------------

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    // Howard Hinnant's proleptic Gregorian calendar algorithm
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

fn format_utc_timestamp(secs: i64, subsec_nanos: u32) -> String {
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    let hour = sod / 3600;
    let min = (sod % 3600) / 60;
    let sec = sod % 60;
    if subsec_nanos == 0 {
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}")
    } else {
        let frac = format!("{subsec_nanos:09}");
        let trimmed = frac.trim_end_matches('0');
        format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}.{trimmed}")
    }
}

fn format_scaled_i128(value: i128, scale: i32) -> String {
    if scale <= 0 {
        return value.to_string();
    }
    let neg = value < 0;
    let abs = value.unsigned_abs();
    let s = abs.to_string();
    let scale_u = scale as usize;
    let formatted = if s.len() <= scale_u {
        let zeros = "0".repeat(scale_u - s.len());
        format!("0.{zeros}{s}")
    } else {
        let split = s.len() - scale_u;
        format!("{}.{}", &s[..split], &s[split..])
    };
    if neg {
        format!("-{formatted}")
    } else {
        formatted
    }
}

fn decode_be_signed_i128(bytes: &[u8]) -> Option<i128> {
    if bytes.is_empty() || bytes.len() > 16 {
        return None;
    }
    let fill = if (bytes[0] & 0x80) != 0 { 0xFF } else { 0x00 };
    let mut padded = [fill; 16];
    padded[16 - bytes.len()..].copy_from_slice(bytes);
    Some(i128::from_be_bytes(padded))
}

fn format_hex_preview(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let shown = bytes.len().min(BINARY_HEX_PREVIEW_MAX_BYTES);
    let mut out = String::with_capacity(2 + shown * 2 + 3);
    out.push_str("0x");
    for &b in &bytes[..shown] {
        let _ = write!(out, "{b:02x}");
    }
    if bytes.len() > BINARY_HEX_PREVIEW_MAX_BYTES {
        out.push_str("...");
    }
    out
}

fn format_byte_slice(bytes: &[u8], hint: Option<&LogicalHint>) -> String {
    match hint {
        Some(LogicalHint::Utf8 | LogicalHint::Json) => {
            String::from_utf8_lossy(bytes).into_owned()
        }
        Some(LogicalHint::Uuid) if bytes.len() == 16 => format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3],
            bytes[4], bytes[5],
            bytes[6], bytes[7],
            bytes[8], bytes[9],
            bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
        ),
        Some(LogicalHint::Decimal { scale, .. }) => {
            if let Some(v) = decode_be_signed_i128(bytes) {
                format_scaled_i128(v, *scale)
            } else {
                format_hex_preview(bytes)
            }
        }
        _ => {
            if let Ok(s) = std::str::from_utf8(bytes) {
                let printable = !s
                    .bytes()
                    .any(|b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'));
                if printable {
                    return s.to_string();
                }
            }
            format_hex_preview(bytes)
        }
    }
}

fn format_int32(v: i32, hint: Option<&LogicalHint>) -> String {
    match hint {
        Some(LogicalHint::Date) => {
            let (y, m, d) = civil_from_days(i64::from(v));
            format!("{y:04}-{m:02}-{d:02}")
        }
        Some(LogicalHint::Decimal { scale, .. }) => format_scaled_i128(i128::from(v), *scale),
        Some(LogicalHint::UnsignedInt) => (v as u32).to_string(),
        _ => v.to_string(),
    }
}

fn format_int64(v: i64, hint: Option<&LogicalHint>) -> String {
    match hint {
        Some(LogicalHint::Timestamp(TimeUnit::Millis)) => {
            let secs = v.div_euclid(1_000);
            let nanos = (v.rem_euclid(1_000) as u32) * 1_000_000;
            format_utc_timestamp(secs, nanos)
        }
        Some(LogicalHint::Timestamp(TimeUnit::Micros)) => {
            let secs = v.div_euclid(1_000_000);
            let nanos = (v.rem_euclid(1_000_000) as u32) * 1_000;
            format_utc_timestamp(secs, nanos)
        }
        Some(LogicalHint::Timestamp(TimeUnit::Nanos)) => {
            let secs = v.div_euclid(1_000_000_000);
            let nanos = v.rem_euclid(1_000_000_000) as u32;
            format_utc_timestamp(secs, nanos)
        }
        Some(LogicalHint::Decimal { scale, .. }) => format_scaled_i128(i128::from(v), *scale),
        Some(LogicalHint::UnsignedInt) => (v as u64).to_string(),
        _ => v.to_string(),
    }
}

fn format_float(v: f32) -> String {
    if v.is_nan() {
        return "NaN".to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    v.to_string()
}

fn format_double(v: f64) -> String {
    if v.is_nan() {
        return "NaN".to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        v.to_string()
    }
}

fn decode_plain_values(
    buf: &[u8],
    count: usize,
    physical_type: ParquetPhysicalType,
    type_length: Option<usize>,
    hint: Option<&LogicalHint>,
) -> CoreResult<Vec<String>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(count.min(65_536));
    match physical_type {
        ParquetPhysicalType::Boolean => {
            let needed = count.div_ceil(8);
            if buf.len() < needed {
                return Err(CoreError::ParseError(
                    "Parquet BOOLEAN 数据截断 / Truncated Parquet BOOLEAN plain page".into(),
                ));
            }
            for i in 0..count {
                let b = (buf[i / 8] >> (i % 8)) & 1 != 0;
                out.push(if b { "true" } else { "false" }.to_string());
            }
        }
        ParquetPhysicalType::Int32 => {
            let needed = count.checked_mul(4).ok_or_else(|| {
                CoreError::ParseError("Parquet INT32 字节长度溢出 / INT32 size overflow".into())
            })?;
            if buf.len() < needed {
                return Err(CoreError::ParseError(
                    "Parquet INT32 数据截断 / Truncated Parquet INT32 plain page".into(),
                ));
            }
            for chunk in buf[..needed].as_chunks::<4>().0 {
                let v = i32::from_le_bytes(*chunk);
                out.push(format_int32(v, hint));
            }
        }
        ParquetPhysicalType::Int64 => {
            let needed = count.checked_mul(8).ok_or_else(|| {
                CoreError::ParseError("Parquet INT64 字节长度溢出 / INT64 size overflow".into())
            })?;
            if buf.len() < needed {
                return Err(CoreError::ParseError(
                    "Parquet INT64 数据截断 / Truncated Parquet INT64 plain page".into(),
                ));
            }
            for chunk in buf[..needed].as_chunks::<8>().0 {
                let v = i64::from_le_bytes(*chunk);
                out.push(format_int64(v, hint));
            }
        }
        ParquetPhysicalType::Int96 => {
            let needed = count.checked_mul(12).ok_or_else(|| {
                CoreError::ParseError("Parquet INT96 字节长度溢出 / INT96 size overflow".into())
            })?;
            if buf.len() < needed {
                return Err(CoreError::ParseError(
                    "Parquet INT96 数据截断 / Truncated Parquet INT96 plain page".into(),
                ));
            }
            for chunk in buf[..needed].as_chunks::<12>().0 {
                let nanos_of_day = u64::from_le_bytes([
                    chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
                ]);
                let julian_day = u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
                // Unix epoch (1970-01-01) is Julian day 2440588.
                if (2_400_000..=2_600_000).contains(&julian_day)
                    && nanos_of_day < 86_400_000_000_000
                {
                    let days = i64::from(julian_day) - 2_440_588;
                    let secs = days * 86_400 + (nanos_of_day / 1_000_000_000) as i64;
                    let sub_nanos = (nanos_of_day % 1_000_000_000) as u32;
                    out.push(format_utc_timestamp(secs, sub_nanos));
                } else {
                    out.push(format_hex_preview(chunk));
                }
            }
        }
        ParquetPhysicalType::Float => {
            let needed = count.checked_mul(4).ok_or_else(|| {
                CoreError::ParseError("Parquet FLOAT 字节长度溢出 / FLOAT size overflow".into())
            })?;
            if buf.len() < needed {
                return Err(CoreError::ParseError(
                    "Parquet FLOAT 数据截断 / Truncated Parquet FLOAT plain page".into(),
                ));
            }
            for chunk in buf[..needed].as_chunks::<4>().0 {
                let v = f32::from_le_bytes(*chunk);
                out.push(format_float(v));
            }
        }
        ParquetPhysicalType::Double => {
            let needed = count.checked_mul(8).ok_or_else(|| {
                CoreError::ParseError("Parquet DOUBLE 字节长度溢出 / DOUBLE size overflow".into())
            })?;
            if buf.len() < needed {
                return Err(CoreError::ParseError(
                    "Parquet DOUBLE 数据截断 / Truncated Parquet DOUBLE plain page".into(),
                ));
            }
            for chunk in buf[..needed].as_chunks::<8>().0 {
                let v = f64::from_le_bytes(*chunk);
                out.push(format_double(v));
            }
        }
        ParquetPhysicalType::ByteArray => {
            let mut pos = 0usize;
            for _ in 0..count {
                if pos + 4 > buf.len() {
                    return Err(CoreError::ParseError(
                        "Parquet BYTE_ARRAY 长度字段截断 / Truncated BYTE_ARRAY length".into(),
                    ));
                }
                let len =
                    u32::from_le_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]])
                        as usize;
                pos += 4;
                let end = pos.checked_add(len).ok_or_else(|| {
                    CoreError::ParseError(
                        "Parquet BYTE_ARRAY 长度溢出 / BYTE_ARRAY length overflow".into(),
                    )
                })?;
                if end > buf.len() {
                    return Err(CoreError::ParseError(
                        "Parquet BYTE_ARRAY 内容越界 / Truncated BYTE_ARRAY payload".into(),
                    ));
                }
                out.push(format_byte_slice(&buf[pos..end], hint));
                pos = end;
            }
        }
        ParquetPhysicalType::FixedLenByteArray => {
            let item_len = type_length.filter(|&l| l > 0).ok_or_else(|| {
                CoreError::ParseError(
                    "Parquet FIXED_LEN_BYTE_ARRAY 缺少有效的 type_length / Missing type_length"
                        .into(),
                )
            })?;
            let needed = count.checked_mul(item_len).ok_or_else(|| {
                CoreError::ParseError(
                    "Parquet FIXED_LEN_BYTE_ARRAY 长度溢出 / FIXED_LEN_BYTE_ARRAY size overflow"
                        .into(),
                )
            })?;
            if buf.len() < needed {
                return Err(CoreError::ParseError(
                    "Parquet FIXED_LEN_BYTE_ARRAY 数据截断 / Truncated FIXED_LEN_BYTE_ARRAY page"
                        .into(),
                ));
            }
            for chunk in buf[..needed].chunks_exact(item_len) {
                out.push(format_byte_slice(chunk, hint));
            }
        }
    }
    Ok(out)
}

fn decode_dictionary_indices(
    buf: &[u8],
    count: usize,
    dict: &[String],
) -> CoreResult<Vec<String>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if buf.is_empty() {
        return Err(CoreError::ParseError(
            "Parquet 字典索引流缺少位宽字节 / Missing bit_width byte for dictionary indices".into(),
        ));
    }
    let bit_width = buf[0];
    let (indices, _) = decode_rle_bitpacked_hybrid(&buf[1..], bit_width, count)?;
    let mut out = Vec::with_capacity(count.min(65_536));
    for idx in indices {
        let val = dict.get(idx as usize).ok_or_else(|| {
            CoreError::ParseError(format!(
                "Parquet 字典索引越界 ({idx} >= {}) / Dictionary index out of bounds",
                dict.len()
            ))
        })?;
        out.push(val.clone());
    }
    Ok(out)
}

fn decode_page_values(
    value_bytes: &[u8],
    non_null_count: usize,
    encoding: PageEncoding,
    is_v2: bool,
    schema: &LeafColumnSchema,
    dict: Option<&[String]>,
) -> CoreResult<Vec<String>> {
    if non_null_count == 0 {
        return Ok(Vec::new());
    }
    match encoding {
        PageEncoding::Plain => decode_plain_values(
            value_bytes,
            non_null_count,
            schema.physical_type,
            schema.type_length,
            schema.logical_hint.as_ref(),
        ),
        PageEncoding::PlainDictionary | PageEncoding::RleDictionary => {
            let dict = dict.ok_or_else(|| {
                CoreError::ParseError(
                    "Parquet 数据页引用了字典编码，但未找到字典页 / Missing dictionary page for dictionary-encoded data page"
                        .into(),
                )
            })?;
            decode_dictionary_indices(value_bytes, non_null_count, dict)
        }
        PageEncoding::Rle if schema.physical_type == ParquetPhysicalType::Boolean => {
            let rle_slice = if is_v2 {
                value_bytes
            } else {
                if value_bytes.len() < 4 {
                    return Err(CoreError::ParseError(
                        "Parquet BOOLEAN RLE 页缺少长度前缀 / Missing RLE boolean length prefix"
                            .into(),
                    ));
                }
                let len = u32::from_le_bytes([
                    value_bytes[0],
                    value_bytes[1],
                    value_bytes[2],
                    value_bytes[3],
                ]) as usize;
                let end = 4usize.checked_add(len).ok_or_else(|| {
                    CoreError::ParseError("Parquet BOOLEAN RLE 长度溢出 / RLE boolean overflow".into())
                })?;
                if end > value_bytes.len() {
                    return Err(CoreError::ParseError(
                        "Parquet BOOLEAN RLE 数据越界 / RLE boolean payload exceeds page".into(),
                    ));
                }
                &value_bytes[4..end]
            };
            let (bits, _) = decode_rle_bitpacked_hybrid(rle_slice, 1, non_null_count)?;
            Ok(bits
                .into_iter()
                .map(|b| if b != 0 { "true" } else { "false" }.to_string())
                .collect())
        }
        other => Err(CoreError::Unsupported(format!(
            "暂不支持 Parquet 列「{}」的数据编码 {other:?}（当前支持 PLAIN / RLE_DICTIONARY / PLAIN_DICTIONARY）",
            schema.name
        ))),
    }
}

// ---------------------------------------------------------------------------
// Column Chunk & File Parsing
// ---------------------------------------------------------------------------

fn parse_footer(bytes: &[u8]) -> CoreResult<(FileMetaData, usize)> {
    if bytes.len() < 12 || !is_parquet_magic(bytes) {
        return Err(CoreError::ParseError(
            "不是有效的 Apache Parquet 文件（缺少 PAR1 魔数）/ Invalid Apache Parquet file header or trailer"
                .into(),
        ));
    }
    let footer_len = u32::from_le_bytes([
        bytes[bytes.len() - 8],
        bytes[bytes.len() - 7],
        bytes[bytes.len() - 6],
        bytes[bytes.len() - 5],
    ]) as usize;
    if footer_len == 0 || footer_len > MAX_PARQUET_FOOTER_BYTES {
        return Err(CoreError::ParseError(format!(
            "Parquet 页脚长度无效 ({footer_len} 字节) / Invalid Parquet footer length: {footer_len}"
        )));
    }
    let footer_end = bytes.len() - 8;
    let footer_start = footer_end.checked_sub(footer_len).ok_or_else(|| {
        CoreError::ParseError(
            "Parquet 页脚长度超出文件大小 / Parquet footer length exceeds file size".into(),
        )
    })?;
    if footer_start < 4 {
        return Err(CoreError::ParseError(
            "Parquet 页脚与文件头重叠 / Parquet footer overlaps PAR1 header".into(),
        ));
    }
    let mut reader = CompactReader::new(&bytes[footer_start..footer_end]);
    let meta = reader.read_file_metadata()?;
    if meta.encrypted {
        return Err(CoreError::Unsupported(
            "暂不支持加密的 Parquet 文件 / Encrypted Parquet files are not supported".into(),
        ));
    }
    Ok((meta, footer_start))
}

fn decode_dictionary_page_at(
    bytes: &[u8],
    offset: usize,
    footer_start: usize,
    codec: ParquetCompression,
    schema: &LeafColumnSchema,
    total_decompressed: &mut usize,
) -> CoreResult<(Vec<String>, usize)> {
    if offset < 4 || offset >= footer_start {
        return Err(CoreError::ParseError(
            "Parquet 字典页偏移越界 / Parquet dictionary page offset out of bounds".into(),
        ));
    }
    let mut hdr_reader = CompactReader::new(&bytes[offset..footer_start]);
    let hdr = hdr_reader.read_page_header()?;
    let hdr_len = hdr_reader.position();
    if hdr.page_type != PageType::DictionaryPage {
        return Err(CoreError::ParseError(
            "Parquet 字典页偏移处不是 DICTIONARY_PAGE / Expected DICTIONARY_PAGE at dictionary_page_offset"
                .into(),
        ));
    }
    let dict_hdr = hdr.dictionary_page_header.ok_or_else(|| {
        CoreError::ParseError(
            "Parquet DICTIONARY_PAGE 缺少 dictionary_page_header / Missing dictionary_page_header"
                .into(),
        )
    })?;
    let comp_len = usize::try_from(hdr.compressed_page_size).map_err(|_| {
        CoreError::ParseError("Parquet 字典页压缩长度无效 / Invalid compressed dictionary size".into())
    })?;
    let uncomp_len = usize::try_from(hdr.uncompressed_page_size).map_err(|_| {
        CoreError::ParseError(
            "Parquet 字典页解压长度无效 / Invalid uncompressed dictionary size".into(),
        )
    })?;
    let num_values = usize::try_from(dict_hdr.num_values).map_err(|_| {
        CoreError::ParseError("Parquet 字典条目数无效 / Invalid dictionary num_values".into())
    })?;
    if num_values > MAX_TABLE_ROWS * 4 {
        return Err(CoreError::FileTooLarge(format!(
            "Parquet 字典条目数 ({num_values}) 超出安全上限 / Parquet dictionary exceeds safety cap"
        )));
    }
    let payload_start = offset.checked_add(hdr_len).ok_or_else(|| {
        CoreError::ParseError("Parquet 字典页偏移溢出 / Dictionary payload offset overflow".into())
    })?;
    let payload_end = payload_start.checked_add(comp_len).ok_or_else(|| {
        CoreError::ParseError("Parquet 字典页结束偏移溢出 / Dictionary payload end overflow".into())
    })?;
    if payload_end > footer_start {
        return Err(CoreError::ParseError(
            "Parquet 字典页内容越界 / Dictionary page payload exceeds file data area".into(),
        ));
    }
    if !matches!(
        dict_hdr.encoding,
        PageEncoding::Plain | PageEncoding::PlainDictionary
    ) {
        return Err(CoreError::Unsupported(format!(
            "不支持的 Parquet 字典页编码: {:?} / Unsupported dictionary encoding",
            dict_hdr.encoding
        )));
    }
    let raw = decompress_page_payload(
        codec,
        &bytes[payload_start..payload_end],
        uncomp_len,
        total_decompressed,
    )?;
    let dict_vals = decode_plain_values(
        &raw,
        num_values,
        schema.physical_type,
        schema.type_length,
        schema.logical_hint.as_ref(),
    )?;
    Ok((dict_vals, payload_end))
}

fn decode_column_chunk(
    bytes: &[u8],
    footer_start: usize,
    chunk: &ColumnChunk,
    schema: &LeafColumnSchema,
    expected_rows: usize,
    total_decompressed: &mut usize,
) -> CoreResult<Vec<String>> {
    if chunk.encrypted {
        return Err(CoreError::Unsupported(
            "暂不支持加密的 Parquet 列块 / Encrypted Parquet column chunks are not supported"
                .into(),
        ));
    }
    if let Some(fp) = &chunk.file_path {
        if !fp.is_empty() {
            return Err(CoreError::Unsupported(format!(
                "暂不支持引用外部文件的 Parquet 列块 ({fp}) / External column chunks are not supported"
            )));
        }
    }
    let meta = chunk.meta_data.as_ref().ok_or_else(|| {
        CoreError::ParseError(format!(
            "Parquet 列「{}」缺少 ColumnMetaData / Missing ColumnMetaData",
            schema.name
        ))
    })?;
    if meta.physical_type != schema.physical_type {
        return Err(CoreError::ParseError(format!(
            "Parquet 列「{}」物理类型与 Schema 不一致 / Column physical type mismatch",
            schema.name
        )));
    }
    let target_values = usize::try_from(meta.num_values).map_err(|_| {
        CoreError::ParseError("Parquet 列值数量无效 / Invalid column num_values".into())
    })?;
    if target_values > MAX_TABLE_CELLS {
        return Err(CoreError::FileTooLarge(format!(
            "Parquet 列「{}」值数量 ({target_values}) 超过安全上限 / Column values exceed cap",
            schema.name
        )));
    }
    if expected_rows == 0 || target_values == 0 {
        return Ok(vec![String::new(); expected_rows]);
    }

    let data_offset = usize::try_from(meta.data_page_offset).map_err(|_| {
        CoreError::ParseError("Parquet data_page_offset 无效 / Invalid data_page_offset".into())
    })?;
    if data_offset < 4 || data_offset >= footer_start {
        return Err(CoreError::ParseError(
            "Parquet data_page_offset 越界 / Parquet data_page_offset out of bounds".into(),
        ));
    }

    let mut dictionary: Option<Vec<String>> = None;
    let mut pos = data_offset;
    if let Some(dict_off_i64) = meta.dictionary_page_offset {
        if dict_off_i64 > 0 {
            let dict_off = usize::try_from(dict_off_i64).map_err(|_| {
                CoreError::ParseError(
                    "Parquet dictionary_page_offset 无效 / Invalid dictionary_page_offset".into(),
                )
            })?;
            let (dict_vals, after_dict) = decode_dictionary_page_at(
                bytes,
                dict_off,
                footer_start,
                meta.codec,
                schema,
                total_decompressed,
            )?;
            dictionary = Some(dict_vals);
            if dict_off == data_offset {
                pos = after_dict;
            }
        }
    }

    let chunk_limit = if meta.total_compressed_size > 0 {
        let base = meta
            .dictionary_page_offset
            .filter(|&d| d > 0 && d < meta.data_page_offset)
            .map(|d| d as usize)
            .unwrap_or(data_offset);
        base.saturating_add(meta.total_compressed_size as usize)
            .min(footer_start)
    } else {
        footer_start
    };

    let mut raw_entries: Vec<(u32, Option<String>)> = Vec::with_capacity(target_values.min(65_536));
    let mut pages_seen = 0usize;

    while raw_entries.len() < target_values && pos < chunk_limit {
        pages_seen += 1;
        if pages_seen > MAX_PARQUET_PAGES_PER_CHUNK {
            return Err(CoreError::FileTooLarge(
                "Parquet 列块数据页数量超过安全上限 / Too many pages in Parquet column chunk"
                    .into(),
            ));
        }

        let mut hdr_reader = CompactReader::new(&bytes[pos..footer_start]);
        let hdr = hdr_reader.read_page_header()?;
        let hdr_len = hdr_reader.position();
        let comp_len = usize::try_from(hdr.compressed_page_size).map_err(|_| {
            CoreError::ParseError(
                "Parquet 数据页压缩长度无效 / Invalid compressed_page_size".into(),
            )
        })?;
        let uncomp_len = usize::try_from(hdr.uncompressed_page_size).map_err(|_| {
            CoreError::ParseError(
                "Parquet 数据页解压长度无效 / Invalid uncompressed_page_size".into(),
            )
        })?;
        let payload_start = pos.checked_add(hdr_len).ok_or_else(|| {
            CoreError::ParseError("Parquet 页面偏移溢出 / Page payload start overflow".into())
        })?;
        let payload_end = payload_start.checked_add(comp_len).ok_or_else(|| {
            CoreError::ParseError("Parquet 页面结束偏移溢出 / Page payload end overflow".into())
        })?;
        if payload_end > footer_start || payload_end <= pos {
            return Err(CoreError::ParseError(
                "Parquet 数据页内容越界 / Parquet page payload out of bounds".into(),
            ));
        }
        let payload = &bytes[payload_start..payload_end];
        pos = payload_end;

        match hdr.page_type {
            PageType::IndexPage => continue,
            PageType::DictionaryPage => {
                let dict_hdr = hdr.dictionary_page_header.ok_or_else(|| {
                    CoreError::ParseError("缺少 dictionary_page_header".into())
                })?;
                let num_vals = usize::try_from(dict_hdr.num_values).map_err(|_| {
                    CoreError::ParseError("字典条目数无效 / Invalid dictionary num_values".into())
                })?;
                if num_vals > MAX_TABLE_ROWS * 4 {
                    return Err(CoreError::FileTooLarge(
                        "Parquet 字典条目数超出安全上限 / Dictionary exceeds cap".into(),
                    ));
                }
                let raw = decompress_page_payload(meta.codec, payload, uncomp_len, total_decompressed)?;
                dictionary = Some(decode_plain_values(
                    &raw,
                    num_vals,
                    schema.physical_type,
                    schema.type_length,
                    schema.logical_hint.as_ref(),
                )?);
            }
            PageType::DataPage => {
                let dp = hdr.data_page_header.ok_or_else(|| {
                    CoreError::ParseError(
                        "Parquet DATA_PAGE 缺少 data_page_header / Missing data_page_header".into(),
                    )
                })?;
                let page_vals = usize::try_from(dp.num_values).map_err(|_| {
                    CoreError::ParseError("Parquet 数据页 num_values 无效 / Invalid num_values".into())
                })?;
                if raw_entries.len().saturating_add(page_vals) > MAX_TABLE_CELLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "Parquet 单元格总数超过上限 {MAX_TABLE_CELLS}"
                    )));
                }
                let raw = decompress_page_payload(meta.codec, payload, uncomp_len, total_decompressed)?;
                let mut cursor = 0usize;
                let rep_levels = if schema.max_rep_level > 0 {
                    let (levels, used) = decode_v1_levels(
                        &raw[cursor..],
                        schema.max_rep_level,
                        dp.repetition_level_encoding,
                        page_vals,
                    )?;
                    cursor += used;
                    levels
                } else {
                    vec![0u32; page_vals]
                };
                let def_levels = if schema.max_def_level > 0 {
                    let (levels, used) = decode_v1_levels(
                        &raw[cursor..],
                        schema.max_def_level,
                        dp.definition_level_encoding,
                        page_vals,
                    )?;
                    cursor += used;
                    levels
                } else {
                    vec![0u32; page_vals]
                };

                let non_null_count = if schema.max_def_level == 0 {
                    page_vals
                } else {
                    def_levels
                        .iter()
                        .filter(|&&d| d == schema.max_def_level)
                        .count()
                };
                let decoded_vals = decode_page_values(
                    &raw[cursor..],
                    non_null_count,
                    dp.encoding,
                    false,
                    schema,
                    dictionary.as_deref(),
                )?;
                let mut val_iter = decoded_vals.into_iter();
                for i in 0..page_vals {
                    let entry = if schema.max_def_level == 0 || def_levels[i] == schema.max_def_level
                    {
                        val_iter.next()
                    } else {
                        None
                    };
                    raw_entries.push((rep_levels[i], entry));
                }
            }
            PageType::DataPageV2 => {
                let dp2 = hdr.data_page_header_v2.ok_or_else(|| {
                    CoreError::ParseError(
                        "Parquet DATA_PAGE_V2 缺少 data_page_header_v2 / Missing data_page_header_v2"
                            .into(),
                    )
                })?;
                let page_vals = usize::try_from(dp2.num_values).map_err(|_| {
                    CoreError::ParseError(
                        "Parquet V2 数据页 num_values 无效 / Invalid V2 num_values".into(),
                    )
                })?;
                if raw_entries.len().saturating_add(page_vals) > MAX_TABLE_CELLS {
                    return Err(CoreError::FileTooLarge(format!(
                        "Parquet 单元格总数超过上限 {MAX_TABLE_CELLS}"
                    )));
                }
                let rep_len = usize::try_from(dp2.repetition_levels_byte_length).map_err(|_| {
                    CoreError::ParseError(
                        "Parquet V2 重复级别长度无效 / Invalid V2 repetition_levels_byte_length"
                            .into(),
                    )
                })?;
                let def_len = usize::try_from(dp2.definition_levels_byte_length).map_err(|_| {
                    CoreError::ParseError(
                        "Parquet V2 定义级别长度无效 / Invalid V2 definition_levels_byte_length"
                            .into(),
                    )
                })?;
                let levels_total = rep_len.checked_add(def_len).ok_or_else(|| {
                    CoreError::ParseError("Parquet V2 级别长度溢出 / V2 level length overflow".into())
                })?;
                if levels_total > payload.len() || levels_total > uncomp_len {
                    return Err(CoreError::ParseError(
                        "Parquet V2 级别区越界 / V2 levels exceed page length".into(),
                    ));
                }
                let rep_slice = &payload[..rep_len];
                let def_slice = &payload[rep_len..levels_total];
                let comp_values = &payload[levels_total..];
                let uncomp_values_len = uncomp_len - levels_total;

                let rep_levels = if schema.max_rep_level > 0 {
                    let bw = bit_width_for_max(schema.max_rep_level);
                    decode_rle_bitpacked_hybrid(rep_slice, bw, page_vals)?.0
                } else {
                    vec![0u32; page_vals]
                };
                let def_levels = if schema.max_def_level > 0 {
                    let bw = bit_width_for_max(schema.max_def_level);
                    decode_rle_bitpacked_hybrid(def_slice, bw, page_vals)?.0
                } else {
                    vec![0u32; page_vals]
                };

                let effective_codec = if dp2.is_compressed {
                    meta.codec
                } else {
                    ParquetCompression::Uncompressed
                };
                let value_bytes = decompress_page_payload(
                    effective_codec,
                    comp_values,
                    uncomp_values_len,
                    total_decompressed,
                )?;
                let non_null_count = if schema.max_def_level == 0 {
                    page_vals
                } else {
                    def_levels
                        .iter()
                        .filter(|&&d| d == schema.max_def_level)
                        .count()
                };
                let decoded_vals = decode_page_values(
                    &value_bytes,
                    non_null_count,
                    dp2.encoding,
                    true,
                    schema,
                    dictionary.as_deref(),
                )?;
                let mut val_iter = decoded_vals.into_iter();
                for i in 0..page_vals {
                    let entry = if schema.max_def_level == 0 || def_levels[i] == schema.max_def_level
                    {
                        val_iter.next()
                    } else {
                        None
                    };
                    raw_entries.push((rep_levels[i], entry));
                }
            }
        }
    }

    if schema.max_rep_level == 0 {
        let mut cells: Vec<String> = raw_entries
            .into_iter()
            .take(expected_rows)
            .map(|(_, v)| v.unwrap_or_default())
            .collect();
        if cells.len() < expected_rows {
            cells.resize(expected_rows, String::new());
        }
        Ok(cells)
    } else {
        // Group repeated entries into one formatted list string per top-level row
        let mut rows_out: Vec<String> = Vec::with_capacity(expected_rows);
        let mut current: Option<Vec<String>> = None;
        for (rep, val) in raw_entries {
            if rep == 0 {
                if let Some(items) = current.take() {
                    rows_out.push(format_repeated_list(&items));
                }
                let mut next_items = Vec::new();
                if let Some(v) = val {
                    next_items.push(v);
                }
                current = Some(next_items);
            } else if let Some(items) = current.as_mut() {
                if let Some(v) = val {
                    items.push(v);
                }
            }
        }
        if let Some(items) = current {
            rows_out.push(format_repeated_list(&items));
        }
        rows_out.truncate(expected_rows);
        if rows_out.len() < expected_rows {
            rows_out.resize(expected_rows, String::new());
        }
        Ok(rows_out)
    }
}

fn format_repeated_list(items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    serde_json::to_string(items).unwrap_or_else(|_| format!("[{}]", items.join(", ")))
}

/// Inspects an Apache Parquet binary payload and returns schema & row-group metadata without
/// decompressing data pages.
pub fn inspect_parquet_metadata(bytes: &[u8]) -> CoreResult<ParquetFileMetaInfo> {
    if bytes.len() as u64 > MAX_TABLE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "Parquet 文件超过大小上限 128 MB / Parquet file exceeds 128 MB limit".into(),
        ));
    }
    let (meta, _) = parse_footer(bytes)?;
    let leaves = flatten_schema(&meta.schema)?;
    let num_rows = u64::try_from(meta.num_rows.max(0)).unwrap_or(0);
    let columns = leaves
        .into_iter()
        .map(|leaf| ParquetColumnInfo {
            name: leaf.name,
            physical_type: leaf.physical_type,
            nullable: leaf.max_def_level > 0,
            logical_type: leaf.logical_hint.map(|h| h.label()),
        })
        .collect();
    Ok(ParquetFileMetaInfo {
        version: meta.version,
        num_rows,
        num_row_groups: meta.row_groups.len(),
        created_by: meta.created_by,
        columns,
    })
}

/// Parses an Apache Parquet file payload into a [`LoadedTable`] with strict row, cell, and
/// decompression safety caps.
pub fn load_parquet_table_from_bytes(bytes: &[u8]) -> CoreResult<LoadedTable> {
    if bytes.len() as u64 > MAX_TABLE_FILE_BYTES {
        return Err(CoreError::FileTooLarge(
            "Parquet 文件超过大小上限 128 MB / Parquet file exceeds 128 MB limit".into(),
        ));
    }
    let (meta, footer_start) = parse_footer(bytes)?;
    let leaves = flatten_schema(&meta.schema)?;
    let num_cols = leaves.len();
    if num_cols > MAX_TABLE_COLS {
        return Err(CoreError::FileTooLarge(format!(
            "Parquet 列数 ({num_cols}) 超过上限 {MAX_TABLE_COLS} 列 / Parquet exceeds {MAX_TABLE_COLS} columns"
        )));
    }
    let declared_rows = usize::try_from(meta.num_rows).map_err(|_| {
        CoreError::ParseError("Parquet num_rows 为负数或溢出 / Invalid Parquet num_rows".into())
    })?;
    if declared_rows > MAX_TABLE_ROWS {
        return Err(CoreError::FileTooLarge(format!(
            "Parquet 行数 ({declared_rows}) 超过上限 {MAX_TABLE_ROWS} 行 / Parquet exceeds {MAX_TABLE_ROWS} rows"
        )));
    }
    if declared_rows.saturating_mul(num_cols) > MAX_TABLE_CELLS {
        return Err(CoreError::FileTooLarge(format!(
            "Parquet 单元格总数超过上限 {MAX_TABLE_CELLS} / Parquet exceeds {MAX_TABLE_CELLS} cells"
        )));
    }

    let headers: Vec<String> = leaves.iter().map(|c| c.name.clone()).collect();
    if num_cols == 0 || meta.row_groups.is_empty() {
        return Ok(LoadedTable {
            headers,
            rows: Vec::new(),
            sheets: Vec::new(),
            active_sheet: None,
        });
    }

    let mut path_to_col_idx: HashMap<Vec<String>, usize> = HashMap::with_capacity(num_cols);
    for (idx, leaf) in leaves.iter().enumerate() {
        path_to_col_idx.insert(leaf.path.clone(), idx);
    }

    let mut rows: Vec<Vec<String>> = Vec::with_capacity(declared_rows.min(65_536));
    let mut total_decompressed = 0usize;

    for rg in &meta.row_groups {
        let rg_rows = usize::try_from(rg.num_rows).map_err(|_| {
            CoreError::ParseError(
                "Parquet RowGroup.num_rows 无效 / Invalid RowGroup.num_rows".into(),
            )
        })?;
        if rg_rows == 0 {
            continue;
        }
        let next_total_rows = rows.len().saturating_add(rg_rows);
        if next_total_rows > MAX_TABLE_ROWS {
            return Err(CoreError::FileTooLarge(format!(
                "Parquet 行数 ({next_total_rows}) 超过上限 {MAX_TABLE_ROWS} 行 / Parquet exceeds {MAX_TABLE_ROWS} rows"
            )));
        }
        if next_total_rows.saturating_mul(num_cols) > MAX_TABLE_CELLS {
            return Err(CoreError::FileTooLarge(format!(
                "Parquet 单元格总数超过上限 {MAX_TABLE_CELLS} / Parquet exceeds {MAX_TABLE_CELLS} cells"
            )));
        }

        let mut col_data: Vec<Option<Vec<String>>> = vec![None; num_cols];
        for (chunk_idx, chunk) in rg.columns.iter().enumerate() {
            let target_col = chunk
                .meta_data
                .as_ref()
                .and_then(|m| path_to_col_idx.get(&m.path_in_schema).copied())
                .or_else(|| (chunk_idx < num_cols).then_some(chunk_idx));
            let Some(col_idx) = target_col else {
                continue;
            };
            let decoded = decode_column_chunk(
                bytes,
                footer_start,
                chunk,
                &leaves[col_idx],
                rg_rows,
                &mut total_decompressed,
            )?;
            col_data[col_idx] = Some(decoded);
        }

        let mut cols_final: Vec<Vec<String>> = col_data
            .into_iter()
            .map(|opt| opt.unwrap_or_else(|| vec![String::new(); rg_rows]))
            .collect();

        let base_row = rows.len();
        rows.resize_with(base_row + rg_rows, || vec![String::new(); num_cols]);
        for (col_idx, col_vals) in cols_final.iter_mut().enumerate() {
            for (r_offset, cell) in col_vals.drain(..).enumerate().take(rg_rows) {
                rows[base_row + r_offset][col_idx] = cell;
            }
        }
    }

    Ok(LoadedTable {
        headers,
        rows,
        sheets: Vec::new(),
        active_sheet: None,
    })
}

/// Loads an Apache Parquet file from disk into a [`LoadedTable`].
pub fn load_parquet_table_file(path: &Path) -> CoreResult<LoadedTable> {
    validate_path(path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    let raw = read_table_file_bounded(path, "Parquet")?;
    load_parquet_table_from_bytes(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compare_table_files, load_table_file_with_compare_options, TableCompareOptions, TableRowStatus};
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write as _;

    // -----------------------------------------------------------------------
    // Synthetic Apache Parquet Binary Writer (Spec-Compliant Test Fixture)
    // -----------------------------------------------------------------------

    struct CompactWriter {
        buf: Vec<u8>,
    }

    impl CompactWriter {
        fn new() -> Self {
            Self { buf: Vec::new() }
        }

        fn into_bytes(self) -> Vec<u8> {
            self.buf
        }

        fn write_varint_u64(&mut self, mut v: u64) {
            loop {
                let mut byte = (v & 0x7F) as u8;
                v >>= 7;
                if v != 0 {
                    byte |= 0x80;
                }
                self.buf.push(byte);
                if v == 0 {
                    break;
                }
            }
        }

        fn write_zigzag_i32(&mut self, v: i32) {
            let zz = ((v << 1) ^ (v >> 31)) as u32;
            self.write_varint_u64(u64::from(zz));
        }

        fn write_zigzag_i64(&mut self, v: i64) {
            let zz = ((v << 1) ^ (v >> 63)) as u64;
            self.write_varint_u64(zz);
        }

        fn write_field_header(&mut self, last_id: &mut i16, field_id: i16, type_id: u8) {
            let delta = field_id - *last_id;
            if delta > 0 && delta <= 15 {
                self.buf.push(((delta as u8) << 4) | (type_id & 0x0F));
            } else {
                self.buf.push(type_id & 0x0F);
                let zz = ((field_id << 1) ^ (field_id >> 15)) as u16;
                self.write_varint_u64(u64::from(zz));
            }
            *last_id = field_id;
        }

        fn write_stop(&mut self) {
            self.buf.push(0);
        }

        fn write_string(&mut self, s: &str) {
            self.write_varint_u64(s.len() as u64);
            self.buf.extend_from_slice(s.as_bytes());
        }

        fn write_list_header(&mut self, elem_type: u8, len: usize) {
            if len < 15 {
                self.buf.push(((len as u8) << 4) | (elem_type & 0x0F));
            } else {
                self.buf.push(0xF0 | (elem_type & 0x0F));
                self.write_varint_u64(len as u64);
            }
        }
    }

    fn compress_for_test(codec: ParquetCompression, raw: &[u8]) -> Vec<u8> {
        match codec {
            ParquetCompression::Uncompressed => raw.to_vec(),
            ParquetCompression::Gzip => {
                let mut enc = GzEncoder::new(Vec::new(), Compression::default());
                enc.write_all(raw).unwrap();
                enc.finish().unwrap()
            }
            ParquetCompression::Zstd => {
                // Valid RFC 8878 ZSTD frame containing a single Raw_Block
                assert!(raw.len() < (1 << 20));
                let mut out = Vec::with_capacity(12 + raw.len());
                out.extend_from_slice(&0xFD2F_B528u32.to_le_bytes()); // ZSTD magic
                out.push(0x00); // Frame_Header_Descriptor: no FCS, no dict, no checksum
                out.push(0x00); // Window_Descriptor (min window 1 KiB)
                let block_hdr = ((raw.len() as u32) << 3) | 1; // Last_Block=1, Block_Type=0 (Raw)
                out.push((block_hdr & 0xFF) as u8);
                out.push(((block_hdr >> 8) & 0xFF) as u8);
                out.push(((block_hdr >> 16) & 0xFF) as u8);
                out.extend_from_slice(raw);
                out
            }
            ParquetCompression::Snappy => {
                // Valid raw Snappy block using literal emission
                let mut out = Vec::new();
                let mut n = raw.len() as u64;
                loop {
                    let mut b = (n & 0x7F) as u8;
                    n >>= 7;
                    if n != 0 {
                        b |= 0x80;
                    }
                    out.push(b);
                    if n == 0 {
                        break;
                    }
                }
                if !raw.is_empty() {
                    let len_minus_1 = raw.len() - 1;
                    if len_minus_1 < 60 {
                        out.push((len_minus_1 as u8) << 2);
                    } else if len_minus_1 <= 0xFF {
                        out.push(60 << 2);
                        out.push(len_minus_1 as u8);
                    } else {
                        out.push(61 << 2);
                        out.extend_from_slice(&(len_minus_1 as u16).to_le_bytes());
                    }
                    out.extend_from_slice(raw);
                }
                out
            }
            _ => unreachable!(),
        }
    }

    fn encode_rle_values_for_test(vals: &[u32], bit_width: u8) -> Vec<u8> {
        let mut out = Vec::new();
        if vals.is_empty() || bit_width == 0 {
            return out;
        }
        let byte_width = usize::from(bit_width).div_ceil(8);
        let mut i = 0usize;
        while i < vals.len() {
            let v = vals[i];
            let mut run = 1usize;
            while i + run < vals.len() && vals[i + run] == v {
                run += 1;
            }
            // Write RLE run header: (run << 1)
            let mut hdr = (run as u64) << 1;
            loop {
                let mut b = (hdr & 0x7F) as u8;
                hdr >>= 7;
                if hdr != 0 {
                    b |= 0x80;
                }
                out.push(b);
                if hdr == 0 {
                    break;
                }
            }
            for k in 0..byte_width {
                out.push(((v >> (k * 8)) & 0xFF) as u8);
            }
            i += run;
        }
        out
    }

    struct TestColSpec {
        name: String,
        physical_type: ParquetPhysicalType,
        type_length: Option<i32>,
        optional: bool,
        converted_type: Option<i32>,
        scale: Option<i32>,
        precision: Option<i32>,
        codec: ParquetCompression,
        use_v2: bool,
        dictionary_payload: Option<(usize, Vec<u8>)>,
        def_levels: Vec<u32>,
        values_payload: Vec<u8>,
        encoding: PageEncoding,
        num_values: usize,
    }

    fn write_parquet_file_bytes(row_groups_specs: &[Vec<TestColSpec>], row_counts: &[usize]) -> Vec<u8> {
        assert!(!row_groups_specs.is_empty());
        let first_rg = &row_groups_specs[0];
        let mut file = Vec::new();
        file.extend_from_slice(PARQUET_MAGIC);

        struct BuiltChunk {
            physical_type: ParquetPhysicalType,
            name: String,
            codec: ParquetCompression,
            num_values: i64,
            data_page_offset: i64,
            dict_page_offset: Option<i64>,
            total_compressed_size: i64,
        }

        let mut built_rgs: Vec<(usize, Vec<BuiltChunk>)> = Vec::new();

        for (rg_idx, cols) in row_groups_specs.iter().enumerate() {
            let mut built_chunks = Vec::new();
            for col in cols {
                let chunk_start = file.len();
                let mut dict_offset = None;

                if let Some((dict_count, dict_raw)) = &col.dictionary_payload {
                    dict_offset = Some(file.len() as i64);
                    let comp = compress_for_test(col.codec, dict_raw);
                    let mut pw = CompactWriter::new();
                    let mut lid = 0i16;
                    pw.write_field_header(&mut lid, 1, 5);
                    pw.write_zigzag_i32(2); // DICTIONARY_PAGE
                    pw.write_field_header(&mut lid, 2, 5);
                    pw.write_zigzag_i32(dict_raw.len() as i32);
                    pw.write_field_header(&mut lid, 3, 5);
                    pw.write_zigzag_i32(comp.len() as i32);
                    pw.write_field_header(&mut lid, 7, 12);
                    {
                        let mut dl = 0i16;
                        pw.write_field_header(&mut dl, 1, 5);
                        pw.write_zigzag_i32(*dict_count as i32);
                        pw.write_field_header(&mut dl, 2, 5);
                        pw.write_zigzag_i32(0); // PLAIN
                        pw.write_stop();
                    }
                    pw.write_stop();
                    file.extend_from_slice(&pw.into_bytes());
                    file.extend_from_slice(&comp);
                }

                let data_page_offset = file.len() as i64;
                let enc_id = match col.encoding {
                    PageEncoding::Plain => 0,
                    PageEncoding::PlainDictionary => 2,
                    PageEncoding::Rle => 3,
                    PageEncoding::RleDictionary => 8,
                    _ => 0,
                };

                if col.use_v2 {
                    let def_bytes = if col.optional {
                        encode_rle_values_for_test(&col.def_levels, 1)
                    } else {
                        Vec::new()
                    };
                    let comp_vals = compress_for_test(col.codec, &col.values_payload);
                    let uncomp_total = def_bytes.len() + col.values_payload.len();
                    let comp_total = def_bytes.len() + comp_vals.len();
                    let num_nulls = if col.optional {
                        col.def_levels.iter().filter(|&&d| d == 0).count() as i32
                    } else {
                        0
                    };
                    let mut pw = CompactWriter::new();
                    let mut lid = 0i16;
                    pw.write_field_header(&mut lid, 1, 5);
                    pw.write_zigzag_i32(3); // DATA_PAGE_V2
                    pw.write_field_header(&mut lid, 2, 5);
                    pw.write_zigzag_i32(uncomp_total as i32);
                    pw.write_field_header(&mut lid, 3, 5);
                    pw.write_zigzag_i32(comp_total as i32);
                    pw.write_field_header(&mut lid, 8, 12);
                    {
                        let mut d2 = 0i16;
                        pw.write_field_header(&mut d2, 1, 5);
                        pw.write_zigzag_i32(col.num_values as i32);
                        pw.write_field_header(&mut d2, 2, 5);
                        pw.write_zigzag_i32(num_nulls);
                        pw.write_field_header(&mut d2, 3, 5);
                        pw.write_zigzag_i32(row_counts[rg_idx] as i32);
                        pw.write_field_header(&mut d2, 4, 5);
                        pw.write_zigzag_i32(enc_id);
                        pw.write_field_header(&mut d2, 5, 5);
                        pw.write_zigzag_i32(def_bytes.len() as i32);
                        pw.write_field_header(&mut d2, 6, 5);
                        pw.write_zigzag_i32(0); // rep_levels_byte_length
                        pw.write_field_header(&mut d2, 7, 1); // is_compressed = true
                        pw.write_stop();
                    }
                    pw.write_stop();
                    file.extend_from_slice(&pw.into_bytes());
                    file.extend_from_slice(&def_bytes);
                    file.extend_from_slice(&comp_vals);
                } else {
                    let mut page_raw = Vec::new();
                    if col.optional {
                        let def_rle = encode_rle_values_for_test(&col.def_levels, 1);
                        page_raw.extend_from_slice(&(def_rle.len() as u32).to_le_bytes());
                        page_raw.extend_from_slice(&def_rle);
                    }
                    page_raw.extend_from_slice(&col.values_payload);
                    let comp = compress_for_test(col.codec, &page_raw);

                    let mut pw = CompactWriter::new();
                    let mut lid = 0i16;
                    pw.write_field_header(&mut lid, 1, 5);
                    pw.write_zigzag_i32(0); // DATA_PAGE
                    pw.write_field_header(&mut lid, 2, 5);
                    pw.write_zigzag_i32(page_raw.len() as i32);
                    pw.write_field_header(&mut lid, 3, 5);
                    pw.write_zigzag_i32(comp.len() as i32);
                    pw.write_field_header(&mut lid, 5, 12);
                    {
                        let mut d1 = 0i16;
                        pw.write_field_header(&mut d1, 1, 5);
                        pw.write_zigzag_i32(col.num_values as i32);
                        pw.write_field_header(&mut d1, 2, 5);
                        pw.write_zigzag_i32(enc_id);
                        pw.write_field_header(&mut d1, 3, 5);
                        pw.write_zigzag_i32(3); // RLE
                        pw.write_field_header(&mut d1, 4, 5);
                        pw.write_zigzag_i32(3); // RLE
                        pw.write_stop();
                    }
                    pw.write_stop();
                    file.extend_from_slice(&pw.into_bytes());
                    file.extend_from_slice(&comp);
                }

                let total_compressed_size = (file.len() - chunk_start) as i64;
                built_chunks.push(BuiltChunk {
                    physical_type: col.physical_type,
                    name: col.name.clone(),
                    codec: col.codec,
                    num_values: col.num_values as i64,
                    data_page_offset,
                    dict_page_offset: dict_offset,
                    total_compressed_size,
                });
            }
            built_rgs.push((row_counts[rg_idx], built_chunks));
        }

        // Write FileMetaData footer
        let mut fw = CompactWriter::new();
        let mut fl = 0i16;
        fw.write_field_header(&mut fl, 1, 5);
        fw.write_zigzag_i32(2); // version

        // Field 2: schema
        fw.write_field_header(&mut fl, 2, 9);
        fw.write_list_header(12, 1 + first_rg.len());
        // Root element
        {
            let mut sl = 0i16;
            fw.write_field_header(&mut sl, 4, 8);
            fw.write_string("schema");
            fw.write_field_header(&mut sl, 5, 5);
            fw.write_zigzag_i32(first_rg.len() as i32);
            fw.write_stop();
        }
        // Leaf schema elements
        for col in first_rg {
            let mut sl = 0i16;
            let type_id = match col.physical_type {
                ParquetPhysicalType::Boolean => 0,
                ParquetPhysicalType::Int32 => 1,
                ParquetPhysicalType::Int64 => 2,
                ParquetPhysicalType::Int96 => 3,
                ParquetPhysicalType::Float => 4,
                ParquetPhysicalType::Double => 5,
                ParquetPhysicalType::ByteArray => 6,
                ParquetPhysicalType::FixedLenByteArray => 7,
            };
            fw.write_field_header(&mut sl, 1, 5);
            fw.write_zigzag_i32(type_id);
            if let Some(tlen) = col.type_length {
                fw.write_field_header(&mut sl, 2, 5);
                fw.write_zigzag_i32(tlen);
            }
            fw.write_field_header(&mut sl, 3, 5);
            fw.write_zigzag_i32(if col.optional { 1 } else { 0 });
            fw.write_field_header(&mut sl, 4, 8);
            fw.write_string(&col.name);
            if let Some(ct) = col.converted_type {
                fw.write_field_header(&mut sl, 6, 5);
                fw.write_zigzag_i32(ct);
            }
            if let Some(sc) = col.scale {
                fw.write_field_header(&mut sl, 7, 5);
                fw.write_zigzag_i32(sc);
            }
            if let Some(pr) = col.precision {
                fw.write_field_header(&mut sl, 8, 5);
                fw.write_zigzag_i32(pr);
            }
            fw.write_stop();
        }

        // Field 3: num_rows
        let total_rows: usize = row_counts.iter().sum();
        fw.write_field_header(&mut fl, 3, 6);
        fw.write_zigzag_i64(total_rows as i64);

        // Field 4: row_groups
        fw.write_field_header(&mut fl, 4, 9);
        fw.write_list_header(12, built_rgs.len());
        for (rg_rows, chunks) in &built_rgs {
            let mut rl = 0i16;
            fw.write_field_header(&mut rl, 1, 9);
            fw.write_list_header(12, chunks.len());
            for ch in chunks {
                let mut cl = 0i16;
                fw.write_field_header(&mut cl, 2, 6);
                fw.write_zigzag_i64(ch.data_page_offset);
                fw.write_field_header(&mut cl, 3, 12);
                {
                    let mut ml = 0i16;
                    let tid = match ch.physical_type {
                        ParquetPhysicalType::Boolean => 0,
                        ParquetPhysicalType::Int32 => 1,
                        ParquetPhysicalType::Int64 => 2,
                        ParquetPhysicalType::Int96 => 3,
                        ParquetPhysicalType::Float => 4,
                        ParquetPhysicalType::Double => 5,
                        ParquetPhysicalType::ByteArray => 6,
                        ParquetPhysicalType::FixedLenByteArray => 7,
                    };
                    let cid = match ch.codec {
                        ParquetCompression::Uncompressed => 0,
                        ParquetCompression::Snappy => 1,
                        ParquetCompression::Gzip => 2,
                        ParquetCompression::Zstd => 6,
                        _ => 0,
                    };
                    fw.write_field_header(&mut ml, 1, 5);
                    fw.write_zigzag_i32(tid);
                    fw.write_field_header(&mut ml, 2, 9);
                    fw.write_list_header(5, 1);
                    fw.write_zigzag_i32(0);
                    fw.write_field_header(&mut ml, 3, 9);
                    fw.write_list_header(8, 1);
                    fw.write_string(&ch.name);
                    fw.write_field_header(&mut ml, 4, 5);
                    fw.write_zigzag_i32(cid);
                    fw.write_field_header(&mut ml, 5, 6);
                    fw.write_zigzag_i64(ch.num_values);
                    fw.write_field_header(&mut ml, 6, 6);
                    fw.write_zigzag_i64(ch.total_compressed_size);
                    fw.write_field_header(&mut ml, 7, 6);
                    fw.write_zigzag_i64(ch.total_compressed_size);
                    fw.write_field_header(&mut ml, 9, 6);
                    fw.write_zigzag_i64(ch.data_page_offset);
                    if let Some(doff) = ch.dict_page_offset {
                        fw.write_field_header(&mut ml, 11, 6);
                        fw.write_zigzag_i64(doff);
                    }
                    fw.write_stop();
                }
                fw.write_stop();
            }
            fw.write_field_header(&mut rl, 2, 6);
            fw.write_zigzag_i64(0);
            fw.write_field_header(&mut rl, 3, 6);
            fw.write_zigzag_i64(*rg_rows as i64);
            fw.write_stop();
        }

        fw.write_field_header(&mut fl, 6, 8);
        fw.write_string("ClearDiff Test Fixture");
        fw.write_stop();

        let footer_bytes = fw.into_bytes();
        file.extend_from_slice(&footer_bytes);
        file.extend_from_slice(&(footer_bytes.len() as u32).to_le_bytes());
        file.extend_from_slice(PARQUET_MAGIC);
        file
    }

    fn encode_plain_byte_arrays(items: &[&[u8]]) -> Vec<u8> {
        let mut buf = Vec::new();
        for item in items {
            buf.extend_from_slice(&(item.len() as u32).to_le_bytes());
            buf.extend_from_slice(item);
        }
        buf
    }

    fn build_rich_sample_parquet(price_override: f64, codec: ParquetCompression) -> Vec<u8> {
        // 4 rows across 1 row group covering all 7 physical types + NULLs + dictionary + DATE/DECIMAL
        let mut id_bytes = Vec::new();
        for v in [1i32, 2, 3, 4] {
            id_bytes.extend_from_slice(&v.to_le_bytes());
        }

        // Optional INT64 with row 2 = NULL
        let mut big_bytes = Vec::new();
        for v in [10_000_000_000i64, -42, 999_999] {
            big_bytes.extend_from_slice(&v.to_le_bytes());
        }

        // BOOLEAN: [true, false, true, true] -> 0b0000_1101 = 0x0D
        let bool_bytes = vec![0b0000_1101u8];

        // FLOAT: [1.5, -2.25, 0.0, 3.5]
        let mut flt_bytes = Vec::new();
        for v in [1.5f32, -2.25, 0.0, 3.5] {
            flt_bytes.extend_from_slice(&v.to_le_bytes());
        }

        // DOUBLE: [19.95, price_override, 100.0, 0.5]
        let mut dbl_bytes = Vec::new();
        for v in [19.95f64, price_override, 100.0, 0.5] {
            dbl_bytes.extend_from_slice(&v.to_le_bytes());
        }

        // Dictionary-encoded UTF8 BYTE_ARRAY with row 3 = NULL:
        // dict = ["alpha", "beta"], indices for 3 non-null rows = [0, 1, 0]
        let dict_raw = encode_plain_byte_arrays(&[b"alpha", b"beta"]);
        let mut dict_indices_payload = vec![1u8]; // bit_width = 1
        dict_indices_payload.extend_from_slice(&encode_rle_values_for_test(&[0, 1, 0], 1));

        // FIXED_LEN_BYTE_ARRAY (len = 4): binary bytes formatted as 0x...
        let mut fixed_bytes = Vec::new();
        fixed_bytes.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        fixed_bytes.extend_from_slice(&[0x00, 0x01, 0x02, 0x03]);
        fixed_bytes.extend_from_slice(&[0xCA, 0xFE, 0xBA, 0xBE]);
        fixed_bytes.extend_from_slice(&[0xFF, 0xEE, 0xDD, 0xCC]);

        // DATE (INT32 days since 1970-01-01): 2026-01-02 = 20455
        let mut date_bytes = Vec::new();
        for d in [0i32, 20_455, 20_456, 20_457] {
            date_bytes.extend_from_slice(&d.to_le_bytes());
        }

        let cols = vec![
            TestColSpec {
                name: "id".into(),
                physical_type: ParquetPhysicalType::Int32,
                type_length: None,
                optional: false,
                converted_type: None,
                scale: None,
                precision: None,
                codec,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: id_bytes,
                encoding: PageEncoding::Plain,
                num_values: 4,
            },
            TestColSpec {
                name: "big_num".into(),
                physical_type: ParquetPhysicalType::Int64,
                type_length: None,
                optional: true,
                converted_type: None,
                scale: None,
                precision: None,
                codec,
                use_v2: true,
                dictionary_payload: None,
                def_levels: vec![1, 1, 0, 1],
                values_payload: big_bytes,
                encoding: PageEncoding::Plain,
                num_values: 4,
            },
            TestColSpec {
                name: "active".into(),
                physical_type: ParquetPhysicalType::Boolean,
                type_length: None,
                optional: false,
                converted_type: None,
                scale: None,
                precision: None,
                codec,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: bool_bytes,
                encoding: PageEncoding::Plain,
                num_values: 4,
            },
            TestColSpec {
                name: "ratio".into(),
                physical_type: ParquetPhysicalType::Float,
                type_length: None,
                optional: false,
                converted_type: None,
                scale: None,
                precision: None,
                codec,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: flt_bytes,
                encoding: PageEncoding::Plain,
                num_values: 4,
            },
            TestColSpec {
                name: "price".into(),
                physical_type: ParquetPhysicalType::Double,
                type_length: None,
                optional: false,
                converted_type: None,
                scale: None,
                precision: None,
                codec,
                use_v2: true,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: dbl_bytes,
                encoding: PageEncoding::Plain,
                num_values: 4,
            },
            TestColSpec {
                name: "tag".into(),
                physical_type: ParquetPhysicalType::ByteArray,
                type_length: None,
                optional: true,
                converted_type: Some(0), // UTF8
                scale: None,
                precision: None,
                codec,
                use_v2: false,
                dictionary_payload: Some((2, dict_raw)),
                def_levels: vec![1, 1, 1, 0],
                values_payload: dict_indices_payload,
                encoding: PageEncoding::RleDictionary,
                num_values: 4,
            },
            TestColSpec {
                name: "digest".into(),
                physical_type: ParquetPhysicalType::FixedLenByteArray,
                type_length: Some(4),
                optional: false,
                converted_type: None,
                scale: None,
                precision: None,
                codec,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: fixed_bytes,
                encoding: PageEncoding::Plain,
                num_values: 4,
            },
            TestColSpec {
                name: "created_date".into(),
                physical_type: ParquetPhysicalType::Int32,
                type_length: None,
                optional: false,
                converted_type: Some(6), // DATE
                scale: None,
                precision: None,
                codec,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: date_bytes,
                encoding: PageEncoding::Plain,
                num_values: 4,
            },
        ];

        write_parquet_file_bytes(&[cols], &[4])
    }

    #[test]
    fn parquet_loads_all_codecs_types_nulls_dictionary_and_v2_pages() {
        for codec in [
            ParquetCompression::Uncompressed,
            ParquetCompression::Gzip,
            ParquetCompression::Zstd,
            ParquetCompression::Snappy,
        ] {
            let bytes = build_rich_sample_parquet(42.5, codec);
            assert!(is_parquet_magic(&bytes));

            let meta = inspect_parquet_metadata(&bytes).expect("inspect metadata");
            assert_eq!(meta.version, 2);
            assert_eq!(meta.num_rows, 4);
            assert_eq!(meta.num_row_groups, 1);
            assert_eq!(meta.created_by.as_deref(), Some("ClearDiff Test Fixture"));
            assert_eq!(meta.columns.len(), 8);
            assert!(meta.columns[1].nullable);
            assert!(!meta.columns[0].nullable);

            let table = load_parquet_table_from_bytes(&bytes).expect("load parquet");
            assert_eq!(
                table.headers,
                vec![
                    "id",
                    "big_num",
                    "active",
                    "ratio",
                    "price",
                    "tag",
                    "digest",
                    "created_date"
                ]
            );
            assert_eq!(table.rows.len(), 4);
            assert_eq!(
                table.rows[0],
                vec![
                    "1",
                    "10000000000",
                    "true",
                    "1.5",
                    "19.95",
                    "alpha",
                    "0xdeadbeef",
                    "1970-01-01"
                ]
            );
            assert_eq!(
                table.rows[1],
                vec![
                    "2",
                    "-42",
                    "false",
                    "-2.25",
                    "42.5",
                    "beta",
                    "0x00010203",
                    "2026-01-02"
                ]
            );
            assert_eq!(
                table.rows[2],
                vec![
                    "3",
                    "",
                    "true",
                    "0",
                    "100",
                    "alpha",
                    "0xcafebabe",
                    "2026-01-03"
                ]
            );
            assert_eq!(
                table.rows[3],
                vec![
                    "4",
                    "999999",
                    "true",
                    "3.5",
                    "0.5",
                    "",
                    "0xffeeddcc",
                    "2026-01-04"
                ]
            );
        }
    }

    #[test]
    fn parquet_multiple_row_groups_and_decimal_timestamp() {
        let rg1 = vec![
            TestColSpec {
                name: "amount".into(),
                physical_type: ParquetPhysicalType::Int32,
                type_length: None,
                optional: false,
                converted_type: Some(5), // DECIMAL
                scale: Some(2),
                precision: Some(9),
                codec: ParquetCompression::Gzip,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: [12345i32, -50i32]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect(),
                encoding: PageEncoding::Plain,
                num_values: 2,
            },
            TestColSpec {
                name: "ts".into(),
                physical_type: ParquetPhysicalType::Int64,
                type_length: None,
                optional: false,
                converted_type: Some(9), // TIMESTAMP_MILLIS
                scale: None,
                precision: None,
                codec: ParquetCompression::Uncompressed,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: [0i64, 1_767_312_000_500i64]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect(),
                encoding: PageEncoding::Plain,
                num_values: 2,
            },
        ];
        let rg2 = vec![
            TestColSpec {
                name: "amount".into(),
                physical_type: ParquetPhysicalType::Int32,
                type_length: None,
                optional: false,
                converted_type: Some(5),
                scale: Some(2),
                precision: Some(9),
                codec: ParquetCompression::Gzip,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: [5i32].iter().flat_map(|v| v.to_le_bytes()).collect(),
                encoding: PageEncoding::Plain,
                num_values: 1,
            },
            TestColSpec {
                name: "ts".into(),
                physical_type: ParquetPhysicalType::Int64,
                type_length: None,
                optional: false,
                converted_type: Some(9),
                scale: None,
                precision: None,
                codec: ParquetCompression::Uncompressed,
                use_v2: false,
                dictionary_payload: None,
                def_levels: vec![],
                values_payload: [86_400_000i64]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect(),
                encoding: PageEncoding::Plain,
                num_values: 1,
            },
        ];

        let bytes = write_parquet_file_bytes(&[rg1, rg2], &[2, 1]);
        let table = load_parquet_table_from_bytes(&bytes).expect("load multi row group");
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.rows[0], vec!["123.45", "1970-01-01 00:00:00"]);
        assert_eq!(table.rows[1], vec!["-0.50", "2026-01-02 00:00:00.5"]);
        assert_eq!(table.rows[2], vec!["0.05", "1970-01-02 00:00:00"]);
    }

    #[test]
    fn parquet_end_to_end_compare_table_files_and_options() {
        let dir = std::env::temp_dir().join(format!(
            "cleardiff_parquet_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let left_path = dir.join("left.parquet");
        let right_path = dir.join("right.parquet");

        std::fs::write(
            &left_path,
            build_rich_sample_parquet(42.5, ParquetCompression::Gzip),
        )
        .unwrap();
        std::fs::write(
            &right_path,
            build_rich_sample_parquet(49.99, ParquetCompression::Uncompressed),
        )
        .unwrap();

        let opts = TableCompareOptions {
            key_columns: vec![0],
            fixed_widths: vec![4, 8], // Must be ignored for binary Parquet files
            ..Default::default()
        };
        let loaded = load_table_file_with_compare_options(&left_path, None, &opts)
            .expect("load via compare options");
        assert_eq!(loaded.rows.len(), 4);

        let cmp = compare_table_files(&left_path, &right_path, &opts).expect("compare parquet");
        assert_eq!(cmp.stats.total_rows, 4);
        assert_eq!(cmp.stats.same_rows, 3);
        assert_eq!(cmp.stats.diff_rows, 1);
        assert_eq!(cmp.stats.diff_cells, 1);
        assert_eq!(cmp.rows[1].status, TableRowStatus::Diff);
        assert_eq!(cmp.rows[1].cells[4].left.as_deref(), Some("42.5"));
        assert_eq!(cmp.rows[1].cells[4].right.as_deref(), Some("49.99"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parquet_rejects_corrupt_magic_and_gzip_bomb() {
        assert!(!is_parquet_magic(b"NOT_PARQUET_DATA"));
        assert!(load_parquet_table_from_bytes(b"NOT_PARQUET_DATA").is_err());

        // Craft a GZIP page whose decompressed output exceeds its declared uncompressed_page_size
        let big_payload = vec![b'A'; 4096];
        let gz = compress_for_test(ParquetCompression::Gzip, &big_payload);
        let mut total = 0usize;
        let err = decompress_page_payload(ParquetCompression::Gzip, &gz, 64, &mut total)
            .expect_err("must reject gzip expansion beyond declared uncompressed size");
        assert!(matches!(err, CoreError::FileTooLarge(_)));
    }

    #[test]
    fn parquet_enforces_row_and_cell_caps() {
        // Build a synthetic footer declaring MAX_TABLE_ROWS + 1 rows
        let mut fw = CompactWriter::new();
        let mut fl = 0i16;
        fw.write_field_header(&mut fl, 1, 5);
        fw.write_zigzag_i32(2);
        fw.write_field_header(&mut fl, 2, 9);
        fw.write_list_header(12, 2);
        {
            let mut sl = 0i16;
            fw.write_field_header(&mut sl, 4, 8);
            fw.write_string("schema");
            fw.write_field_header(&mut sl, 5, 5);
            fw.write_zigzag_i32(1);
            fw.write_stop();
        }
        {
            let mut sl = 0i16;
            fw.write_field_header(&mut sl, 1, 5);
            fw.write_zigzag_i32(1); // INT32
            fw.write_field_header(&mut sl, 3, 5);
            fw.write_zigzag_i32(0); // REQUIRED
            fw.write_field_header(&mut sl, 4, 8);
            fw.write_string("c1");
            fw.write_stop();
        }
        fw.write_field_header(&mut fl, 3, 6);
        fw.write_zigzag_i64((MAX_TABLE_ROWS + 1) as i64);
        fw.write_stop();

        let footer = fw.into_bytes();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(PARQUET_MAGIC);
        bytes.extend_from_slice(&footer);
        bytes.extend_from_slice(&(footer.len() as u32).to_le_bytes());
        bytes.extend_from_slice(PARQUET_MAGIC);

        let err = load_parquet_table_from_bytes(&bytes).expect_err("must enforce MAX_TABLE_ROWS");
        assert!(matches!(err, CoreError::FileTooLarge(_)));
    }

    #[test]
    fn parquet_decodes_bitpacked_dictionary_indices_and_uuid_bytes() {
        // Test 10 bit-packed 2-bit dictionary indices across 2 groups of 8 (bit-packed header = (2<<1)|1 = 5)
        // Values: [0, 1, 2, 3, 2, 1, 0, 3,  1, 2, 0, 0, 0, 0, 0, 0]
        // Group 0 (8 × 2 bits = 2 bytes LSB-first):
        //   byte0: (0) | (1<<2) | (2<<4) | (3<<6) = 0xE4
        //   byte1: (2) | (1<<2) | (0<<4) | (3<<6) = 0xC6
        // Group 1:
        //   byte2: (1) | (2<<2) = 0x09
        //   byte3: 0x00
        let dict_raw = encode_plain_byte_arrays(&[b"red", b"green", b"blue", b"gold"]);
        let idx_payload = vec![
            2u8,  // bit_width = 2
            5u8,  // bit-packed run of 2 groups (16 slots)
            0xE4, 0xC6, 0x09, 0x00,
        ];
        let cols = vec![TestColSpec {
            name: "color".into(),
            physical_type: ParquetPhysicalType::ByteArray,
            type_length: None,
            optional: false,
            converted_type: Some(0),
            scale: None,
            precision: None,
            codec: ParquetCompression::Uncompressed,
            use_v2: false,
            dictionary_payload: Some((4, dict_raw)),
            def_levels: vec![],
            values_payload: idx_payload,
            encoding: PageEncoding::PlainDictionary,
            num_values: 10,
        }];
        let bytes = write_parquet_file_bytes(&[cols], &[10]);
        let tbl = load_parquet_table_from_bytes(&bytes).expect("load bit-packed dictionary");
        let got: Vec<&str> = tbl.rows.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(
            got,
            vec!["red", "green", "blue", "gold", "blue", "green", "red", "gold", "green", "blue"]
        );

        // Verify UUID formatting helper on 16-byte FIXED_LEN_BYTE_ARRAY
        let uuid_bytes: [u8; 16] = [
            0x55, 0x0e, 0x84, 0x00, 0xe2, 0x9b, 0x41, 0xd4, 0xa7, 0x16, 0x44, 0x66, 0x55, 0x44,
            0x00, 0x00,
        ];
        assert_eq!(
            format_byte_slice(&uuid_bytes, Some(&LogicalHint::Uuid)),
            "550e8400-e29b-41d4-a716-446655440000"
        );
    }
}

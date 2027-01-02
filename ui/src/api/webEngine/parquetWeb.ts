/**
 * Pure-TypeScript Apache Parquet (`.parquet`) reader for HarmonyOS PC & Web parity.
 *
 * Parses the `"PAR1"` header/footer, Thrift `TCompactProtocol` `FileMetaData` / `SchemaElement` /
 * `RowGroup` / `ColumnChunk` / `ColumnMetaData` / `PageHeader`, supports `UNCOMPRESSED`, `GZIP`
 * (via bounded stream decompression), and `SNAPPY`, `PLAIN` + `RLE_DICTIONARY` /
 * `PLAIN_DICTIONARY` + boolean `RLE`, `DATA_PAGE` v1 + `DATA_PAGE_V2` + `DICTIONARY_PAGE`,
 * `BOOLEAN` / `INT32` / `INT64` / `INT96` / `FLOAT` / `DOUBLE` / `BYTE_ARRAY` /
 * `FIXED_LEN_BYTE_ARRAY`, NULL definition levels, and repeated lists.
 */

import { gunzipBounded } from './archiveXlsx';
import { decUtf8 } from './bridgeDemo';

const MAX_PARQUET_FILE_BYTES = 128 * 1024 * 1024;
const MAX_PARQUET_FOOTER_BYTES = 32 * 1024 * 1024;
const MAX_PARQUET_PAGE_BYTES = 64 * 1024 * 1024;
const MAX_PARQUET_TOTAL_UNCOMPRESSED_BYTES = 256 * 1024 * 1024;
const MAX_PARQUET_PAGES_PER_CHUNK = 100_000;
const MAX_THRIFT_DEPTH = 32;
const MAX_THRIFT_COLLECTION_LEN = 1_000_000;
const MAX_TABLE_ROWS = 100_000;
const MAX_TABLE_COLS = 512;
const MAX_TABLE_CELLS = 5_000_000;
const BINARY_HEX_PREVIEW_MAX_BYTES = 64;

export type ParquetPhysicalTypeWeb =
  | 'boolean'
  | 'int32'
  | 'int64'
  | 'int96'
  | 'float'
  | 'double'
  | 'byteArray'
  | 'fixedLenByteArray';

export type ParquetCompressionWeb =
  | 'uncompressed'
  | 'snappy'
  | 'gzip'
  | 'lzo'
  | 'brotli'
  | 'lz4'
  | 'zstd'
  | 'lz4Raw';

export interface ParquetColumnInfoWeb {
  name: string;
  physicalType: ParquetPhysicalTypeWeb;
  nullable: boolean;
  logicalType: string | null;
}

export interface ParquetFileMetaInfoWeb {
  version: number;
  numRows: number;
  numRowGroups: number;
  createdBy: string | null;
  columns: ParquetColumnInfoWeb[];
}

export interface LoadedParquetTableWeb {
  headers: string[];
  rows: string[][];
  meta: ParquetFileMetaInfoWeb;
}

export function isParquetPathWeb(path: string): boolean {
  const clean = path.trim();
  if (!clean || clean.includes('!/')) return false;
  return /\.(?:parquet|parq)$/i.test(clean);
}

/**
 * Returns `true` when `bytes` begins and ends with the 4-byte Apache Parquet `"PAR1"` magic.
 */
export function isParquetBytesWeb(bytes: Uint8Array): boolean {
  const n = bytes.byteLength;
  return (
    n >= 12 &&
    bytes[0] === 0x50 &&
    bytes[1] === 0x41 &&
    bytes[2] === 0x52 &&
    bytes[3] === 0x31 &&
    bytes[n - 4] === 0x50 &&
    bytes[n - 3] === 0x41 &&
    bytes[n - 2] === 0x52 &&
    bytes[n - 1] === 0x31
  );
}

type RepetitionType = 'required' | 'optional' | 'repeated';
type PageEncoding =
  | 'plain'
  | 'plainDictionary'
  | 'rle'
  | 'bitPacked'
  | 'deltaBinaryPacked'
  | 'deltaLengthByteArray'
  | 'deltaByteArray'
  | 'rleDictionary'
  | 'byteStreamSplit';
type PageType = 'dataPage' | 'indexPage' | 'dictionaryPage' | 'dataPageV2';
type TimeUnit = 'millis' | 'micros' | 'nanos';

type LogicalHint =
  | { kind: 'utf8' }
  | { kind: 'json' }
  | { kind: 'uuid' }
  | { kind: 'date' }
  | { kind: 'timestamp'; unit: TimeUnit }
  | { kind: 'decimal'; scale: number; precision: number }
  | { kind: 'uint' };

function logicalHintLabel(hint: LogicalHint): string {
  switch (hint.kind) {
    case 'utf8':
      return 'STRING';
    case 'json':
      return 'JSON';
    case 'uuid':
      return 'UUID';
    case 'date':
      return 'DATE';
    case 'timestamp':
      return hint.unit === 'millis'
        ? 'TIMESTAMP_MILLIS'
        : hint.unit === 'micros'
          ? 'TIMESTAMP_MICROS'
          : 'TIMESTAMP_NANOS';
    case 'decimal':
      return `DECIMAL(${hint.precision},${hint.scale})`;
    case 'uint':
      return 'UINT';
  }
}

function physicalTypeFromThrift(v: number): ParquetPhysicalTypeWeb {
  switch (v) {
    case 0:
      return 'boolean';
    case 1:
      return 'int32';
    case 2:
      return 'int64';
    case 3:
      return 'int96';
    case 4:
      return 'float';
    case 5:
      return 'double';
    case 6:
      return 'byteArray';
    case 7:
      return 'fixedLenByteArray';
    default:
      throw new Error(`Unsupported Parquet physical type: ${v}`);
  }
}

function compressionFromThrift(v: number): ParquetCompressionWeb {
  switch (v) {
    case 0:
      return 'uncompressed';
    case 1:
      return 'snappy';
    case 2:
      return 'gzip';
    case 3:
      return 'lzo';
    case 4:
      return 'brotli';
    case 5:
      return 'lz4';
    case 6:
      return 'zstd';
    case 7:
      return 'lz4Raw';
    default:
      throw new Error(`Unsupported Parquet compression codec: ${v}`);
  }
}

function repetitionFromThrift(v: number): RepetitionType {
  if (v === 0) return 'required';
  if (v === 1) return 'optional';
  if (v === 2) return 'repeated';
  throw new Error(`Invalid Parquet repetition type: ${v}`);
}

function encodingFromThrift(v: number): PageEncoding {
  switch (v) {
    case 0:
      return 'plain';
    case 2:
      return 'plainDictionary';
    case 3:
      return 'rle';
    case 4:
      return 'bitPacked';
    case 5:
      return 'deltaBinaryPacked';
    case 6:
      return 'deltaLengthByteArray';
    case 7:
      return 'deltaByteArray';
    case 8:
      return 'rleDictionary';
    case 9:
      return 'byteStreamSplit';
    default:
      throw new Error(`Unsupported Parquet encoding: ${v}`);
  }
}

function pageTypeFromThrift(v: number): PageType {
  if (v === 0) return 'dataPage';
  if (v === 1) return 'indexPage';
  if (v === 2) return 'dictionaryPage';
  if (v === 3) return 'dataPageV2';
  throw new Error(`Unknown Parquet page type: ${v}`);
}

interface SchemaElement {
  physicalType: ParquetPhysicalTypeWeb | null;
  typeLength: number | null;
  repetitionType: RepetitionType | null;
  name: string;
  numChildren: number | null;
  convertedType: number | null;
  scale: number | null;
  precision: number | null;
  logicalHint: LogicalHint | null;
}

interface LeafColumnSchema {
  name: string;
  path: string[];
  physicalType: ParquetPhysicalTypeWeb;
  typeLength: number | null;
  maxDefLevel: number;
  maxRepLevel: number;
  logicalHint: LogicalHint | null;
}

interface ColumnMetaData {
  physicalType: ParquetPhysicalTypeWeb;
  pathInSchema: string[];
  codec: ParquetCompressionWeb;
  numValues: number;
  totalCompressedSize: number;
  dataPageOffset: number;
  dictionaryPageOffset: number | null;
}

interface ColumnChunk {
  filePath: string | null;
  metaData: ColumnMetaData | null;
  encrypted: boolean;
}

interface RowGroup {
  columns: ColumnChunk[];
  numRows: number;
}

interface FileMetaData {
  version: number;
  schema: SchemaElement[];
  numRows: number;
  rowGroups: RowGroup[];
  createdBy: string | null;
  encrypted: boolean;
}

interface DataPageHeader {
  numValues: number;
  encoding: PageEncoding;
  definitionLevelEncoding: PageEncoding;
  repetitionLevelEncoding: PageEncoding;
}

interface DictionaryPageHeader {
  numValues: number;
  encoding: PageEncoding;
}

interface DataPageHeaderV2 {
  numValues: number;
  encoding: PageEncoding;
  definitionLevelsByteLength: number;
  repetitionLevelsByteLength: number;
  isCompressed: boolean;
}

interface PageHeader {
  pageType: PageType;
  uncompressedPageSize: number;
  compressedPageSize: number;
  dataPageHeader: DataPageHeader | null;
  dictionaryPageHeader: DictionaryPageHeader | null;
  dataPageHeaderV2: DataPageHeaderV2 | null;
}

// ============================================================================
// Thrift Compact Protocol Reader (TCompactProtocol)
// ============================================================================

class CompactReader {
  private readonly data: Uint8Array;
  private pos = 0;

  constructor(data: Uint8Array) {
    this.data = data;
  }

  get position(): number {
    return this.pos;
  }

  private readU8(): number {
    if (this.pos >= this.data.length) {
      throw new Error('Unexpected EOF while decoding Parquet metadata');
    }
    return this.data[this.pos++];
  }

  private readBytes(len: number): Uint8Array {
    if (len < 0 || this.pos + len > this.data.length) {
      throw new Error('Parquet metadata slice out of bounds');
    }
    const slice = this.data.subarray(this.pos, this.pos + len);
    this.pos += len;
    return slice;
  }

  private readVarintBigInt(): bigint {
    let result = 0n;
    let shift = 0n;
    for (let i = 0; i < 10; i++) {
      const b = this.readU8();
      if (shift === 63n && (b & 0x7e) !== 0) {
        throw new Error('Parquet varint overflow');
      }
      result |= BigInt(b & 0x7f) << shift;
      if ((b & 0x80) === 0) return result;
      shift += 7n;
    }
    throw new Error('Parquet varint exceeds 10 bytes');
  }

  private readVarintSize(): number {
    const v = this.readVarintBigInt();
    if (v > BigInt(Number.MAX_SAFE_INTEGER)) {
      throw new Error('Parquet length field overflow');
    }
    return Number(v);
  }

  private readI16(): number {
    const raw = this.readVarintBigInt();
    if (raw > 0xffffn) throw new Error('Parquet i16 field overflow');
    const n = Number(raw);
    return (n >>> 1) ^ -(n & 1);
  }

  private readI32(): number {
    const raw = this.readVarintBigInt();
    if (raw > 0xffffffffn) throw new Error('Parquet i32 field overflow');
    const n = Number(raw) >>> 0;
    return (n >>> 1) ^ -(n & 1);
  }

  private readI64AsNumber(): number {
    const raw = this.readVarintBigInt();
    const signed = (raw >> 1n) ^ -(raw & 1n);
    if (signed > BigInt(Number.MAX_SAFE_INTEGER) || signed < BigInt(Number.MIN_SAFE_INTEGER)) {
      throw new Error('Parquet i64 value exceeds safe range');
    }
    return Number(signed);
  }

  private readString(): string {
    const len = this.readVarintSize();
    return decUtf8(this.readBytes(len));
  }

  private readFieldHeader(state: { lastFieldId: number }): { fieldId: number; typeId: number } | null {
    const b = this.readU8();
    if (b === 0) return null;
    const typeId = b & 0x0f;
    const delta = b >>> 4;
    const fieldId = delta === 0 ? this.readI16() : state.lastFieldId + delta;
    state.lastFieldId = fieldId;
    return { fieldId, typeId };
  }

  private readListHeader(): { elemType: number; len: number } {
    const b = this.readU8();
    const elemType = b & 0x0f;
    const sizeTag = b >>> 4;
    const len = sizeTag === 0x0f ? this.readVarintSize() : sizeTag;
    if (len > MAX_THRIFT_COLLECTION_LEN) {
      throw new Error(`Parquet metadata list length (${len}) exceeds safety limit`);
    }
    return { elemType, len };
  }

  private skipField(typeId: number, depth: number): void {
    if (depth > MAX_THRIFT_DEPTH) {
      throw new Error('Parquet metadata nesting depth exceeded');
    }
    switch (typeId) {
      case 1:
      case 2:
        return;
      case 3:
        this.readU8();
        return;
      case 4:
      case 5:
      case 6:
        this.readVarintBigInt();
        return;
      case 7:
        this.readBytes(8);
        return;
      case 8: {
        const len = this.readVarintSize();
        this.readBytes(len);
        return;
      }
      case 9:
      case 10: {
        const { elemType, len } = this.readListHeader();
        for (let i = 0; i < len; i++) {
          this.skipCollectionElem(elemType, depth + 1);
        }
        return;
      }
      case 11: {
        const len = this.readVarintSize();
        if (len > MAX_THRIFT_COLLECTION_LEN) {
          throw new Error('Parquet metadata map exceeds safety limit');
        }
        if (len > 0) {
          const kv = this.readU8();
          const kt = kv >>> 4;
          const vt = kv & 0x0f;
          for (let i = 0; i < len; i++) {
            this.skipCollectionElem(kt, depth + 1);
            this.skipCollectionElem(vt, depth + 1);
          }
        }
        return;
      }
      case 12: {
        const st = { lastFieldId: 0 };
        let hdr = this.readFieldHeader(st);
        while (hdr) {
          this.skipField(hdr.typeId, depth + 1);
          hdr = this.readFieldHeader(st);
        }
        return;
      }
      case 13:
        this.readBytes(16);
        return;
      default:
        throw new Error(`Invalid Thrift compact type: ${typeId}`);
    }
  }

  private skipCollectionElem(elemType: number, depth: number): void {
    if (elemType === 1 || elemType === 2) {
      this.readU8();
      return;
    }
    this.skipField(elemType, depth);
  }

  private readTimeUnitStruct(depth: number): TimeUnit | null {
    const st = { lastFieldId: 0 };
    let unit: TimeUnit | null = null;
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 12) {
        this.skipField(12, depth + 1);
        unit = 'millis';
      } else if (hdr.fieldId === 2 && hdr.typeId === 12) {
        this.skipField(12, depth + 1);
        unit = 'micros';
      } else if (hdr.fieldId === 3 && hdr.typeId === 12) {
        this.skipField(12, depth + 1);
        unit = 'nanos';
      } else {
        this.skipField(hdr.typeId, depth + 1);
      }
      hdr = this.readFieldHeader(st);
    }
    return unit;
  }

  private readLogicalType(depth: number): LogicalHint | null {
    const st = { lastFieldId: 0 };
    let hint: LogicalHint | null = null;
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 12) {
        this.skipField(12, depth + 1);
        hint = { kind: 'utf8' };
      } else if (hdr.fieldId === 5 && hdr.typeId === 12) {
        const decSt = { lastFieldId: 0 };
        let scale = 0;
        let precision = 0;
        let dh = this.readFieldHeader(decSt);
        while (dh) {
          if (dh.fieldId === 1 && dh.typeId === 5) scale = this.readI32();
          else if (dh.fieldId === 2 && dh.typeId === 5) precision = this.readI32();
          else this.skipField(dh.typeId, depth + 2);
          dh = this.readFieldHeader(decSt);
        }
        hint = { kind: 'decimal', scale, precision };
      } else if (hdr.fieldId === 6 && hdr.typeId === 12) {
        this.skipField(12, depth + 1);
        hint = { kind: 'date' };
      } else if (hdr.fieldId === 8 && hdr.typeId === 12) {
        const tsSt = { lastFieldId: 0 };
        let unit: TimeUnit = 'millis';
        let th = this.readFieldHeader(tsSt);
        while (th) {
          if (th.fieldId === 2 && th.typeId === 12) {
            const u = this.readTimeUnitStruct(depth + 2);
            if (u) unit = u;
          } else {
            this.skipField(th.typeId, depth + 2);
          }
          th = this.readFieldHeader(tsSt);
        }
        hint = { kind: 'timestamp', unit };
      } else if (hdr.fieldId === 10 && hdr.typeId === 12) {
        const intSt = { lastFieldId: 0 };
        let isSigned = true;
        let ih = this.readFieldHeader(intSt);
        while (ih) {
          if (ih.fieldId === 2 && ih.typeId === 1) isSigned = true;
          else if (ih.fieldId === 2 && ih.typeId === 2) isSigned = false;
          else this.skipField(ih.typeId, depth + 2);
          ih = this.readFieldHeader(intSt);
        }
        if (!isSigned) hint = { kind: 'uint' };
      } else if (hdr.fieldId === 12 && hdr.typeId === 12) {
        this.skipField(12, depth + 1);
        hint = { kind: 'json' };
      } else if (hdr.fieldId === 14 && hdr.typeId === 12) {
        this.skipField(12, depth + 1);
        hint = { kind: 'uuid' };
      } else {
        this.skipField(hdr.typeId, depth + 1);
      }
      hdr = this.readFieldHeader(st);
    }
    return hint;
  }

  private readSchemaElement(): SchemaElement {
    const elem: SchemaElement = {
      physicalType: null,
      typeLength: null,
      repetitionType: null,
      name: '',
      numChildren: null,
      convertedType: null,
      scale: null,
      precision: null,
      logicalHint: null,
    };
    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 5) elem.physicalType = physicalTypeFromThrift(this.readI32());
      else if (hdr.fieldId === 2 && hdr.typeId === 5) elem.typeLength = this.readI32();
      else if (hdr.fieldId === 3 && hdr.typeId === 5) elem.repetitionType = repetitionFromThrift(this.readI32());
      else if (hdr.fieldId === 4 && hdr.typeId === 8) elem.name = this.readString();
      else if (hdr.fieldId === 5 && hdr.typeId === 5) elem.numChildren = this.readI32();
      else if (hdr.fieldId === 6 && hdr.typeId === 5) elem.convertedType = this.readI32();
      else if (hdr.fieldId === 7 && hdr.typeId === 5) elem.scale = this.readI32();
      else if (hdr.fieldId === 8 && hdr.typeId === 5) elem.precision = this.readI32();
      else if (hdr.fieldId === 10 && hdr.typeId === 12) elem.logicalHint = this.readLogicalType(1);
      else this.skipField(hdr.typeId, 1);
      hdr = this.readFieldHeader(st);
    }
    return elem;
  }

  private readColumnMetadata(): ColumnMetaData {
    let physicalType: ParquetPhysicalTypeWeb | null = null;
    const pathInSchema: string[] = [];
    let codec: ParquetCompressionWeb = 'uncompressed';
    let numValues = 0;
    let totalCompressedSize = 0;
    let dataPageOffset = 0;
    let dictionaryPageOffset: number | null = null;

    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 5) {
        physicalType = physicalTypeFromThrift(this.readI32());
      } else if (hdr.fieldId === 3 && hdr.typeId === 9) {
        const { elemType, len } = this.readListHeader();
        if (elemType !== 8) throw new Error('Invalid path_in_schema element type');
        for (let i = 0; i < len; i++) pathInSchema.push(this.readString());
      } else if (hdr.fieldId === 4 && hdr.typeId === 5) {
        codec = compressionFromThrift(this.readI32());
      } else if (hdr.fieldId === 5 && hdr.typeId === 6) {
        numValues = this.readI64AsNumber();
      } else if (hdr.fieldId === 7 && hdr.typeId === 6) {
        totalCompressedSize = this.readI64AsNumber();
      } else if (hdr.fieldId === 9 && hdr.typeId === 6) {
        dataPageOffset = this.readI64AsNumber();
      } else if (hdr.fieldId === 11 && hdr.typeId === 6) {
        dictionaryPageOffset = this.readI64AsNumber();
      } else {
        this.skipField(hdr.typeId, 1);
      }
      hdr = this.readFieldHeader(st);
    }

    if (!physicalType) {
      throw new Error('Missing physical type in ColumnMetaData');
    }
    return {
      physicalType,
      pathInSchema,
      codec,
      numValues,
      totalCompressedSize,
      dataPageOffset,
      dictionaryPageOffset,
    };
  }

  private readColumnChunk(): ColumnChunk {
    let filePath: string | null = null;
    let metaData: ColumnMetaData | null = null;
    let encrypted = false;
    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 8) filePath = this.readString();
      else if (hdr.fieldId === 3 && hdr.typeId === 12) metaData = this.readColumnMetadata();
      else if (hdr.fieldId === 9 && hdr.typeId === 8) {
        encrypted = true;
        this.skipField(hdr.typeId, 1);
      } else {
        this.skipField(hdr.typeId, 1);
      }
      hdr = this.readFieldHeader(st);
    }
    return { filePath, metaData, encrypted };
  }

  private readRowGroup(): RowGroup {
    const columns: ColumnChunk[] = [];
    let numRows = 0;
    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 9) {
        const { elemType, len } = this.readListHeader();
        if (elemType !== 12) throw new Error('Invalid RowGroup.columns type');
        if (len > MAX_TABLE_COLS) {
          throw new Error(`Parquet exceeds ${MAX_TABLE_COLS} columns`);
        }
        for (let i = 0; i < len; i++) columns.push(this.readColumnChunk());
      } else if (hdr.fieldId === 3 && hdr.typeId === 6) {
        numRows = this.readI64AsNumber();
      } else {
        this.skipField(hdr.typeId, 1);
      }
      hdr = this.readFieldHeader(st);
    }
    return { columns, numRows };
  }

  readFileMetadata(): FileMetaData {
    let version = 1;
    const schema: SchemaElement[] = [];
    let numRows = 0;
    const rowGroups: RowGroup[] = [];
    let createdBy: string | null = null;
    let encrypted = false;

    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 5) {
        version = this.readI32();
      } else if (hdr.fieldId === 2 && hdr.typeId === 9) {
        const { elemType, len } = this.readListHeader();
        if (elemType !== 12) throw new Error('Invalid Parquet schema list type');
        if (len > MAX_TABLE_COLS * 4) {
          throw new Error('Parquet schema exceeds safety limit');
        }
        for (let i = 0; i < len; i++) schema.push(this.readSchemaElement());
      } else if (hdr.fieldId === 3 && hdr.typeId === 6) {
        numRows = this.readI64AsNumber();
      } else if (hdr.fieldId === 4 && hdr.typeId === 9) {
        const { elemType, len } = this.readListHeader();
        if (elemType !== 12) throw new Error('Invalid row_groups list type');
        for (let i = 0; i < len; i++) rowGroups.push(this.readRowGroup());
      } else if (hdr.fieldId === 6 && hdr.typeId === 8) {
        createdBy = this.readString();
      } else if (hdr.fieldId === 8) {
        encrypted = true;
        this.skipField(hdr.typeId, 1);
      } else {
        this.skipField(hdr.typeId, 1);
      }
      hdr = this.readFieldHeader(st);
    }
    return { version, schema, numRows, rowGroups, createdBy, encrypted };
  }

  private readDataPageHeader(): DataPageHeader {
    let numValues = 0;
    let encoding: PageEncoding = 'plain';
    let definitionLevelEncoding: PageEncoding = 'rle';
    let repetitionLevelEncoding: PageEncoding = 'rle';
    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 5) numValues = this.readI32();
      else if (hdr.fieldId === 2 && hdr.typeId === 5) encoding = encodingFromThrift(this.readI32());
      else if (hdr.fieldId === 3 && hdr.typeId === 5) {
        definitionLevelEncoding = encodingFromThrift(this.readI32());
      } else if (hdr.fieldId === 4 && hdr.typeId === 5) {
        repetitionLevelEncoding = encodingFromThrift(this.readI32());
      } else {
        this.skipField(hdr.typeId, 1);
      }
      hdr = this.readFieldHeader(st);
    }
    return { numValues, encoding, definitionLevelEncoding, repetitionLevelEncoding };
  }

  private readDictionaryPageHeader(): DictionaryPageHeader {
    let numValues = 0;
    let encoding: PageEncoding = 'plain';
    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 5) numValues = this.readI32();
      else if (hdr.fieldId === 2 && hdr.typeId === 5) encoding = encodingFromThrift(this.readI32());
      else this.skipField(hdr.typeId, 1);
      hdr = this.readFieldHeader(st);
    }
    return { numValues, encoding };
  }

  private readDataPageHeaderV2(): DataPageHeaderV2 {
    let numValues = 0;
    let encoding: PageEncoding = 'plain';
    let definitionLevelsByteLength = 0;
    let repetitionLevelsByteLength = 0;
    let isCompressed = true;
    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 5) numValues = this.readI32();
      else if (hdr.fieldId === 4 && hdr.typeId === 5) encoding = encodingFromThrift(this.readI32());
      else if (hdr.fieldId === 5 && hdr.typeId === 5) definitionLevelsByteLength = this.readI32();
      else if (hdr.fieldId === 6 && hdr.typeId === 5) repetitionLevelsByteLength = this.readI32();
      else if (hdr.fieldId === 7 && hdr.typeId === 1) isCompressed = true;
      else if (hdr.fieldId === 7 && hdr.typeId === 2) isCompressed = false;
      else this.skipField(hdr.typeId, 1);
      hdr = this.readFieldHeader(st);
    }
    return {
      numValues,
      encoding,
      definitionLevelsByteLength,
      repetitionLevelsByteLength,
      isCompressed,
    };
  }

  readPageHeader(): PageHeader {
    let pageType: PageType | null = null;
    let uncompressedPageSize = 0;
    let compressedPageSize = 0;
    let dataPageHeader: DataPageHeader | null = null;
    let dictionaryPageHeader: DictionaryPageHeader | null = null;
    let dataPageHeaderV2: DataPageHeaderV2 | null = null;

    const st = { lastFieldId: 0 };
    let hdr = this.readFieldHeader(st);
    while (hdr) {
      if (hdr.fieldId === 1 && hdr.typeId === 5) pageType = pageTypeFromThrift(this.readI32());
      else if (hdr.fieldId === 2 && hdr.typeId === 5) uncompressedPageSize = this.readI32();
      else if (hdr.fieldId === 3 && hdr.typeId === 5) compressedPageSize = this.readI32();
      else if (hdr.fieldId === 5 && hdr.typeId === 12) dataPageHeader = this.readDataPageHeader();
      else if (hdr.fieldId === 7 && hdr.typeId === 12) {
        dictionaryPageHeader = this.readDictionaryPageHeader();
      } else if (hdr.fieldId === 8 && hdr.typeId === 12) {
        dataPageHeaderV2 = this.readDataPageHeaderV2();
      } else {
        this.skipField(hdr.typeId, 1);
      }
      hdr = this.readFieldHeader(st);
    }
    if (!pageType) throw new Error('Missing page_type in PageHeader');
    return {
      pageType,
      uncompressedPageSize,
      compressedPageSize,
      dataPageHeader,
      dictionaryPageHeader,
      dataPageHeaderV2,
    };
  }
}

// ============================================================================
// Schema Flattening
// ============================================================================

function resolveLogicalHint(elem: SchemaElement): LogicalHint | null {
  if (elem.logicalHint) return elem.logicalHint;
  switch (elem.convertedType) {
    case 0:
    case 4:
      return { kind: 'utf8' };
    case 5:
      return { kind: 'decimal', scale: elem.scale ?? 0, precision: elem.precision ?? 0 };
    case 6:
      return { kind: 'date' };
    case 9:
      return { kind: 'timestamp', unit: 'millis' };
    case 10:
      return { kind: 'timestamp', unit: 'micros' };
    case 11:
    case 12:
    case 13:
    case 14:
      return { kind: 'uint' };
    case 19:
      return { kind: 'json' };
    default:
      return null;
  }
}

function flattenSchema(elements: SchemaElement[]): LeafColumnSchema[] {
  if (elements.length === 0) throw new Error('Parquet file has an empty schema');
  const rootChildren = elements[0].numChildren ?? 0;
  if (rootChildren < 0) throw new Error('Invalid root num_children');

  const leaves: LeafColumnSchema[] = [];
  const state = { cursor: 1 };
  const pathStack: string[] = [];

  const walk = (count: number, defLevel: number, repLevel: number, depth: number): void => {
    if (depth > MAX_THRIFT_DEPTH) {
      throw new Error('Parquet schema nesting exceeds limit');
    }
    for (let i = 0; i < count; i++) {
      if (state.cursor >= elements.length) {
        throw new Error('Truncated Parquet schema elements');
      }
      const elem = elements[state.cursor++];
      const rep = elem.repetitionType ?? 'optional';
      const nextDef = defLevel + (rep !== 'required' ? 1 : 0);
      const nextRep = repLevel + (rep === 'repeated' ? 1 : 0);

      pathStack.push(elem.name);
      const children = elem.numChildren ?? 0;
      if (children > 0 && elem.physicalType === null) {
        walk(children, nextDef, nextRep, depth + 1);
      } else if (elem.physicalType !== null) {
        if (leaves.length >= MAX_TABLE_COLS) {
          throw new Error(`Parquet exceeds ${MAX_TABLE_COLS} columns`);
        }
        leaves.push({
          name: pathStack.join('.'),
          path: pathStack.slice(),
          physicalType: elem.physicalType,
          typeLength: elem.typeLength && elem.typeLength > 0 ? elem.typeLength : null,
          maxDefLevel: nextDef,
          maxRepLevel: nextRep,
          logicalHint: resolveLogicalHint(elem),
        });
      }
      pathStack.pop();
    }
  };

  walk(rootChildren, 0, 0, 0);
  return leaves;
}

// ============================================================================
// Compression (UNCOMPRESSED / GZIP / SNAPPY)
// ============================================================================

function decompressSnappyRaw(input: Uint8Array, maxOut: number): Uint8Array {
  let pos = 0;
  let expectedLen = 0;
  let shift = 0;
  while (true) {
    if (pos >= input.length || shift >= 35) {
      throw new Error('Invalid Snappy length varint');
    }
    const b = input[pos++];
    expectedLen += (b & 0x7f) * 2 ** shift;
    if ((b & 0x80) === 0) break;
    shift += 7;
  }
  if (!Number.isSafeInteger(expectedLen) || expectedLen > maxOut) {
    throw new Error(`Snappy uncompressed length (${expectedLen}) exceeds limit (${maxOut})`);
  }

  const out = new Uint8Array(expectedLen);
  let outPos = 0;
  while (pos < input.length) {
    const tag = input[pos++];
    const kind = tag & 0x03;
    if (kind === 0) {
      let len = (tag >>> 2) + 1;
      if (len > 60) {
        const extra = len - 60;
        if (pos + extra > input.length) throw new Error('Truncated Snappy literal length');
        let v = 0;
        for (let i = 0; i < extra; i++) v += input[pos + i] * 2 ** (i * 8);
        pos += extra;
        len = v + 1;
      }
      if (pos + len > input.length || outPos + len > expectedLen) {
        throw new Error('Snappy literal out of bounds');
      }
      out.set(input.subarray(pos, pos + len), outPos);
      pos += len;
      outPos += len;
    } else {
      let copyLen = 0;
      let offset = 0;
      if (kind === 1) {
        if (pos >= input.length) throw new Error('Truncated Snappy copy-1');
        copyLen = ((tag >>> 2) & 0x07) + 4;
        offset = ((tag & 0xe0) << 3) | input[pos++];
      } else if (kind === 2) {
        if (pos + 2 > input.length) throw new Error('Truncated Snappy copy-2');
        copyLen = (tag >>> 2) + 1;
        offset = input[pos] | (input[pos + 1] << 8);
        pos += 2;
      } else {
        if (pos + 4 > input.length) throw new Error('Truncated Snappy copy-4');
        copyLen = (tag >>> 2) + 1;
        offset =
          (input[pos] |
            (input[pos + 1] << 8) |
            (input[pos + 2] << 16) |
            (input[pos + 3] << 24)) >>>
          0;
        pos += 4;
      }
      if (offset === 0 || offset > outPos || outPos + copyLen > expectedLen) {
        throw new Error('Invalid Snappy copy offset');
      }
      for (let i = 0; i < copyLen; i++) {
        out[outPos] = out[outPos - offset];
        outPos++;
      }
    }
  }
  if (outPos !== expectedLen) {
    throw new Error(`Snappy length mismatch (expected ${expectedLen}, got ${outPos})`);
  }
  return out;
}

async function decompressPagePayload(
  codec: ParquetCompressionWeb,
  compressed: Uint8Array,
  expectedUncompressedLen: number,
  budget: { totalDecompressed: number },
): Promise<Uint8Array> {
  if (expectedUncompressedLen < 0 || expectedUncompressedLen > MAX_PARQUET_PAGE_BYTES) {
    throw new Error('Parquet page exceeds uncompressed safety limit');
  }
  if (budget.totalDecompressed + expectedUncompressedLen > MAX_PARQUET_TOTAL_UNCOMPRESSED_BYTES) {
    throw new Error('Parquet total uncompressed size exceeds safety cap (256 MB)');
  }

  let out: Uint8Array;
  if (codec === 'uncompressed') {
    if (compressed.length !== expectedUncompressedLen) {
      throw new Error(
        `Uncompressed page size mismatch (declared ${expectedUncompressedLen}, actual ${compressed.length})`,
      );
    }
    out = compressed;
  } else if (codec === 'gzip') {
    out = await gunzipBounded(compressed, expectedUncompressedLen);
    if (out.length > expectedUncompressedLen) {
      throw new Error('Parquet GZIP page exceeded declared uncompressed size');
    }
  } else if (codec === 'snappy') {
    out = decompressSnappyRaw(compressed, expectedUncompressedLen);
  } else {
    throw new Error(
      `Unsupported Parquet compression codec '${codec}' in offline viewer (supported: uncompressed, gzip, snappy)`,
    );
  }
  budget.totalDecompressed += out.length;
  return out;
}

// ============================================================================
// RLE / Bit-Packed Hybrid & Legacy Bit-Packed Decoders
// ============================================================================

function bitWidthForMax(maxVal: number): number {
  if (maxVal <= 0) return 0;
  return 32 - Math.clz32(maxVal >>> 0);
}

function readUnsignedVarint(buf: Uint8Array, state: { pos: number }): number {
  let res = 0n;
  let shift = 0n;
  for (let i = 0; i < 10; i++) {
    if (state.pos >= buf.length) throw new Error('Truncated RLE run header');
    const b = buf[state.pos++];
    if (shift === 63n && (b & 0x7e) !== 0) throw new Error('RLE header varint overflow');
    res |= BigInt(b & 0x7f) << shift;
    if ((b & 0x80) === 0) {
      if (res > BigInt(Number.MAX_SAFE_INTEGER)) throw new Error('RLE header value overflow');
      return Number(res);
    }
    shift += 7n;
  }
  throw new Error('RLE header varint too long');
}

function decodeRleBitpackedHybrid(
  buf: Uint8Array,
  bitWidth: number,
  expectedCount: number,
): { values: number[]; used: number } {
  if (expectedCount === 0) return { values: [], used: 0 };
  if (bitWidth === 0) return { values: new Array<number>(expectedCount).fill(0), used: 0 };
  if (bitWidth < 0 || bitWidth > 32) {
    throw new Error(`Invalid RLE bit width: ${bitWidth}`);
  }

  const out: number[] = [];
  const state = { pos: 0 };
  const byteWidth = Math.ceil(bitWidth / 8);
  const maskBig = bitWidth === 32 ? 0xffffffffn : (1n << BigInt(bitWidth)) - 1n;
  const bwBig = BigInt(bitWidth);

  while (out.length < expectedCount) {
    const header = readUnsignedVarint(buf, state);
    if ((header & 1) === 0) {
      const runLen = Math.floor(header / 2);
      if (state.pos + byteWidth > buf.length) throw new Error('Truncated RLE run value');
      let val = 0;
      for (let i = 0; i < byteWidth; i++) {
        val |= buf[state.pos + i] << (i * 8);
      }
      val >>>= 0;
      state.pos += byteWidth;
      const take = Math.min(runLen, expectedCount - out.length);
      for (let i = 0; i < take; i++) out.push(val);
    } else {
      const numGroups = Math.floor(header / 2);
      const totalPacked = numGroups * 8;
      const bytesNeeded = numGroups * bitWidth;
      if (state.pos + bytesNeeded > buf.length) throw new Error('Truncated bit-packed run');
      const packed = buf.subarray(state.pos, state.pos + bytesNeeded);
      state.pos += bytesNeeded;

      let bitBuf = 0n;
      let bitsInBuf = 0;
      let bIdx = 0;
      for (let i = 0; i < totalPacked; i++) {
        while (bitsInBuf < bitWidth) {
          bitBuf |= BigInt(packed[bIdx++]) << BigInt(bitsInBuf);
          bitsInBuf += 8;
        }
        const val = Number(bitBuf & maskBig);
        bitBuf >>= bwBig;
        bitsInBuf -= bitWidth;
        if (out.length < expectedCount) out.push(val);
      }
    }
  }

  return { values: out, used: state.pos };
}

function decodeLegacyBitPackedLevels(
  buf: Uint8Array,
  bitWidth: number,
  expectedCount: number,
): { values: number[]; used: number } {
  if (expectedCount === 0 || bitWidth === 0) {
    return { values: new Array<number>(expectedCount).fill(0), used: 0 };
  }
  const totalBytes = Math.ceil((expectedCount * bitWidth) / 8);
  if (totalBytes > buf.length) throw new Error('Truncated BIT_PACKED level stream');
  const out: number[] = new Array(expectedCount);
  let bitPos = 0;
  for (let i = 0; i < expectedCount; i++) {
    let val = 0;
    for (let b = 0; b < bitWidth; b++) {
      const byte = buf[bitPos >> 3];
      const bit = (byte >>> (7 - (bitPos & 7))) & 1;
      val = (val << 1) | bit;
      bitPos++;
    }
    out[i] = val >>> 0;
  }
  return { values: out, used: totalBytes };
}

function decodeV1Levels(
  buf: Uint8Array,
  maxLevel: number,
  encoding: PageEncoding,
  numValues: number,
): { values: number[]; used: number } {
  if (maxLevel === 0) return { values: new Array<number>(numValues).fill(0), used: 0 };
  const bitWidth = bitWidthForMax(maxLevel);
  if (encoding === 'rle') {
    if (buf.length < 4) throw new Error('Missing 4-byte RLE level length prefix');
    const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
    const byteLen = view.getUint32(0, true);
    const end = 4 + byteLen;
    if (end > buf.length) throw new Error('RLE level stream exceeds page buffer');
    const { values } = decodeRleBitpackedHybrid(buf.subarray(4, end), bitWidth, numValues);
    return { values, used: end };
  }
  if (encoding === 'bitPacked') {
    return decodeLegacyBitPackedLevels(buf, bitWidth, numValues);
  }
  throw new Error(`Unsupported Parquet level encoding: ${encoding}`);
}

// ============================================================================
// Value Formatting (Physical + Logical Types)
// ============================================================================

function civilFromDaysBigInt(daysSinceEpoch: bigint): [bigint, number, number] {
  const z = daysSinceEpoch + 719468n;
  const era = (z >= 0n ? z : z - 146096n) / 146097n;
  const doe = z - era * 146097n;
  const yoe = (doe - doe / 1460n + doe / 36524n - doe / 146096n) / 365n;
  const y = yoe + era * 400n;
  const doy = doe - (365n * yoe + yoe / 4n - yoe / 100n);
  const mp = (5n * doy + 2n) / 153n;
  const d = Number(doy - (153n * mp + 2n) / 5n + 1n);
  const m = Number(mp < 10n ? mp + 3n : mp - 9n);
  const year = m <= 2 ? y + 1n : y;
  return [year, m, d];
}

function divEuclidBig(a: bigint, b: bigint): [bigint, bigint] {
  let q = a / b;
  let r = a % b;
  if (r < 0n) {
    r += b;
    q -= 1n;
  }
  return [q, r];
}

function formatUtcTimestamp(secs: bigint, subsecNanos: number): string {
  const [days, sodBig] = divEuclidBig(secs, 86400n);
  const sod = Number(sodBig);
  const [year, month, day] = civilFromDaysBigInt(days);
  const hour = Math.floor(sod / 3600);
  const min = Math.floor((sod % 3600) / 60);
  const sec = sod % 60;
  const yStr = year < 0n ? `-${(-year).toString().padStart(4, '0')}` : year.toString().padStart(4, '0');
  const base = `${yStr}-${String(month).padStart(2, '0')}-${String(day).padStart(2, '0')} ${String(hour).padStart(2, '0')}:${String(min).padStart(2, '0')}:${String(sec).padStart(2, '0')}`;
  if (subsecNanos === 0) return base;
  const frac = String(subsecNanos).padStart(9, '0').replace(/0+$/, '');
  return `${base}.${frac}`;
}

function formatScaledBigInt(value: bigint, scale: number): string {
  if (scale <= 0) return value.toString(10);
  const neg = value < 0n;
  const absStr = (neg ? -value : value).toString(10);
  let formatted: string;
  if (absStr.length <= scale) {
    formatted = `0.${'0'.repeat(scale - absStr.length)}${absStr}`;
  } else {
    const split = absStr.length - scale;
    formatted = `${absStr.slice(0, split)}.${absStr.slice(split)}`;
  }
  return neg ? `-${formatted}` : formatted;
}

function decodeBeSignedBigInt(bytes: Uint8Array): bigint | null {
  if (bytes.length === 0 || bytes.length > 16) return null;
  let val = 0n;
  for (let i = 0; i < bytes.length; i++) {
    val = (val << 8n) | BigInt(bytes[i]);
  }
  if ((bytes[0] & 0x80) !== 0) {
    val -= 1n << BigInt(bytes.length * 8);
  }
  return val;
}

function formatHexPreview(bytes: Uint8Array): string {
  const shown = Math.min(bytes.length, BINARY_HEX_PREVIEW_MAX_BYTES);
  let out = '0x';
  for (let i = 0; i < shown; i++) {
    out += bytes[i].toString(16).padStart(2, '0');
  }
  if (bytes.length > BINARY_HEX_PREVIEW_MAX_BYTES) out += '...';
  return out;
}

function formatByteSlice(bytes: Uint8Array, hint: LogicalHint | null): string {
  if (hint?.kind === 'utf8' || hint?.kind === 'json') {
    return decUtf8(bytes);
  }
  if (hint?.kind === 'uuid' && bytes.length === 16) {
    const h = (i: number) => bytes[i].toString(16).padStart(2, '0');
    return `${h(0)}${h(1)}${h(2)}${h(3)}-${h(4)}${h(5)}-${h(6)}${h(7)}-${h(8)}${h(9)}-${h(10)}${h(11)}${h(12)}${h(13)}${h(14)}${h(15)}`;
  }
  if (hint?.kind === 'decimal') {
    const v = decodeBeSignedBigInt(bytes);
    return v !== null ? formatScaledBigInt(v, hint.scale) : formatHexPreview(bytes);
  }
  try {
    const decoded = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    let printable = true;
    for (let i = 0; i < bytes.length; i++) {
      const b = bytes[i];
      if (b < 0x20 && b !== 9 && b !== 10 && b !== 13) {
        printable = false;
        break;
      }
    }
    if (printable) return decoded;
  } catch {
    // non-UTF8 binary payload
  }
  return formatHexPreview(bytes);
}

function formatInt32(v: number, hint: LogicalHint | null): string {
  if (hint?.kind === 'date') {
    const [y, m, d] = civilFromDaysBigInt(BigInt(v));
    const yStr = y < 0n ? `-${(-y).toString().padStart(4, '0')}` : y.toString().padStart(4, '0');
    return `${yStr}-${String(m).padStart(2, '0')}-${String(d).padStart(2, '0')}`;
  }
  if (hint?.kind === 'decimal') return formatScaledBigInt(BigInt(v), hint.scale);
  if (hint?.kind === 'uint') return String(v >>> 0);
  return String(v);
}

function formatInt64(v: bigint, hint: LogicalHint | null): string {
  if (hint?.kind === 'timestamp') {
    if (hint.unit === 'millis') {
      const [secs, rem] = divEuclidBig(v, 1000n);
      return formatUtcTimestamp(secs, Number(rem) * 1_000_000);
    }
    if (hint.unit === 'micros') {
      const [secs, rem] = divEuclidBig(v, 1_000_000n);
      return formatUtcTimestamp(secs, Number(rem) * 1000);
    }
    const [secs, rem] = divEuclidBig(v, 1_000_000_000n);
    return formatUtcTimestamp(secs, Number(rem));
  }
  if (hint?.kind === 'decimal') return formatScaledBigInt(v, hint.scale);
  if (hint?.kind === 'uint') {
    const u = v < 0n ? v + (1n << 64n) : v;
    return u.toString(10);
  }
  return v.toString(10);
}

function formatFloat(v: number): string {
  if (Number.isNaN(v)) return 'NaN';
  if (v === 0) return '0';
  return String(v);
}

function formatDouble(v: number): string {
  if (Number.isNaN(v)) return 'NaN';
  if (v === 0) return '0';
  return String(v);
}

function decodePlainValues(
  buf: Uint8Array,
  count: number,
  physicalType: ParquetPhysicalTypeWeb,
  typeLength: number | null,
  hint: LogicalHint | null,
): string[] {
  if (count === 0) return [];
  const out: string[] = new Array(count);
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);

  switch (physicalType) {
    case 'boolean': {
      const needed = Math.ceil(count / 8);
      if (buf.length < needed) throw new Error('Truncated Parquet BOOLEAN plain page');
      for (let i = 0; i < count; i++) {
        out[i] = ((buf[i >> 3] >>> (i & 7)) & 1) !== 0 ? 'true' : 'false';
      }
      return out;
    }
    case 'int32': {
      const needed = count * 4;
      if (buf.length < needed) throw new Error('Truncated Parquet INT32 plain page');
      for (let i = 0; i < count; i++) {
        out[i] = formatInt32(view.getInt32(i * 4, true), hint);
      }
      return out;
    }
    case 'int64': {
      const needed = count * 8;
      if (buf.length < needed) throw new Error('Truncated Parquet INT64 plain page');
      for (let i = 0; i < count; i++) {
        out[i] = formatInt64(view.getBigInt64(i * 8, true), hint);
      }
      return out;
    }
    case 'int96': {
      const needed = count * 12;
      if (buf.length < needed) throw new Error('Truncated Parquet INT96 plain page');
      for (let i = 0; i < count; i++) {
        const off = i * 12;
        const nanosOfDay = view.getBigUint64(off, true);
        const julianDay = view.getUint32(off + 8, true);
        if (
          julianDay >= 2_400_000 &&
          julianDay <= 2_600_000 &&
          nanosOfDay < 86_400_000_000_000n
        ) {
          const days = BigInt(julianDay) - 2_440_588n;
          const secs = days * 86400n + nanosOfDay / 1_000_000_000n;
          const subNanos = Number(nanosOfDay % 1_000_000_000n);
          out[i] = formatUtcTimestamp(secs, subNanos);
        } else {
          out[i] = formatHexPreview(buf.subarray(off, off + 12));
        }
      }
      return out;
    }
    case 'float': {
      const needed = count * 4;
      if (buf.length < needed) throw new Error('Truncated Parquet FLOAT plain page');
      for (let i = 0; i < count; i++) {
        out[i] = formatFloat(view.getFloat32(i * 4, true));
      }
      return out;
    }
    case 'double': {
      const needed = count * 8;
      if (buf.length < needed) throw new Error('Truncated Parquet DOUBLE plain page');
      for (let i = 0; i < count; i++) {
        out[i] = formatDouble(view.getFloat64(i * 8, true));
      }
      return out;
    }
    case 'byteArray': {
      let pos = 0;
      for (let i = 0; i < count; i++) {
        if (pos + 4 > buf.length) throw new Error('Truncated BYTE_ARRAY length');
        const len = view.getUint32(pos, true);
        pos += 4;
        if (pos + len > buf.length) throw new Error('Truncated BYTE_ARRAY payload');
        out[i] = formatByteSlice(buf.subarray(pos, pos + len), hint);
        pos += len;
      }
      return out;
    }
    case 'fixedLenByteArray': {
      if (!typeLength || typeLength <= 0) {
        throw new Error('Missing type_length for FIXED_LEN_BYTE_ARRAY');
      }
      const needed = count * typeLength;
      if (buf.length < needed) throw new Error('Truncated FIXED_LEN_BYTE_ARRAY page');
      for (let i = 0; i < count; i++) {
        out[i] = formatByteSlice(buf.subarray(i * typeLength, (i + 1) * typeLength), hint);
      }
      return out;
    }
  }
}

function decodeDictionaryIndices(buf: Uint8Array, count: number, dict: string[]): string[] {
  if (count === 0) return [];
  if (buf.length === 0) throw new Error('Missing bit_width byte for dictionary indices');
  const bitWidth = buf[0];
  const { values: indices } = decodeRleBitpackedHybrid(buf.subarray(1), bitWidth, count);
  const out: string[] = new Array(count);
  for (let i = 0; i < count; i++) {
    const idx = indices[i];
    if (idx >= dict.length) {
      throw new Error(`Dictionary index out of bounds (${idx} >= ${dict.length})`);
    }
    out[i] = dict[idx];
  }
  return out;
}

function decodePageValues(
  valueBytes: Uint8Array,
  nonNullCount: number,
  encoding: PageEncoding,
  isV2: boolean,
  schema: LeafColumnSchema,
  dict: string[] | null,
): string[] {
  if (nonNullCount === 0) return [];
  if (encoding === 'plain') {
    return decodePlainValues(
      valueBytes,
      nonNullCount,
      schema.physicalType,
      schema.typeLength,
      schema.logicalHint,
    );
  }
  if (encoding === 'plainDictionary' || encoding === 'rleDictionary') {
    if (!dict) throw new Error('Missing dictionary page for dictionary-encoded data page');
    return decodeDictionaryIndices(valueBytes, nonNullCount, dict);
  }
  if (encoding === 'rle' && schema.physicalType === 'boolean') {
    let rleSlice: Uint8Array;
    if (isV2) {
      rleSlice = valueBytes;
    } else {
      if (valueBytes.length < 4) throw new Error('Missing RLE boolean length prefix');
      const view = new DataView(valueBytes.buffer, valueBytes.byteOffset, valueBytes.byteLength);
      const len = view.getUint32(0, true);
      if (4 + len > valueBytes.length) throw new Error('RLE boolean payload exceeds page');
      rleSlice = valueBytes.subarray(4, 4 + len);
    }
    const { values } = decodeRleBitpackedHybrid(rleSlice, 1, nonNullCount);
    return values.map((b) => (b !== 0 ? 'true' : 'false'));
  }
  throw new Error(
    `Unsupported Parquet encoding '${encoding}' on column '${schema.name}' (supported: PLAIN, RLE_DICTIONARY, PLAIN_DICTIONARY)`,
  );
}

// ============================================================================
// Footer, Dictionary Page & Column Chunk Decoding
// ============================================================================

function parseFooter(bytes: Uint8Array): { meta: FileMetaData; footerStart: number } {
  if (bytes.byteLength > MAX_PARQUET_FILE_BYTES) {
    throw new Error('Parquet file exceeds 128 MB limit');
  }
  if (!isParquetBytesWeb(bytes)) {
    throw new Error('Invalid Apache Parquet file header or trailer (missing PAR1 magic)');
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const footerLen = view.getUint32(bytes.byteLength - 8, true);
  if (footerLen === 0 || footerLen > MAX_PARQUET_FOOTER_BYTES) {
    throw new Error(`Invalid Parquet footer length: ${footerLen}`);
  }
  const footerEnd = bytes.byteLength - 8;
  const footerStart = footerEnd - footerLen;
  if (footerStart < 4) {
    throw new Error('Parquet footer overlaps PAR1 header');
  }
  const reader = new CompactReader(bytes.subarray(footerStart, footerEnd));
  const meta = reader.readFileMetadata();
  if (meta.encrypted) {
    throw new Error('Encrypted Parquet files are not supported');
  }
  return { meta, footerStart };
}

async function decodeDictionaryPageAt(
  bytes: Uint8Array,
  offset: number,
  footerStart: number,
  codec: ParquetCompressionWeb,
  schema: LeafColumnSchema,
  budget: { totalDecompressed: number },
): Promise<{ dict: string[]; endPos: number }> {
  if (offset < 4 || offset >= footerStart) {
    throw new Error('Parquet dictionary page offset out of bounds');
  }
  const hdrReader = new CompactReader(bytes.subarray(offset, footerStart));
  const hdr = hdrReader.readPageHeader();
  if (hdr.pageType !== 'dictionaryPage') {
    throw new Error('Expected DICTIONARY_PAGE at dictionary_page_offset');
  }
  const dictHdr = hdr.dictionaryPageHeader;
  if (!dictHdr) throw new Error('Missing dictionary_page_header');
  if (hdr.compressedPageSize < 0 || hdr.uncompressedPageSize < 0 || dictHdr.numValues < 0) {
    throw new Error('Invalid dictionary page header sizes');
  }
  if (dictHdr.numValues > MAX_TABLE_ROWS * 4) {
    throw new Error('Parquet dictionary exceeds safety cap');
  }
  const payloadStart = offset + hdrReader.position;
  const payloadEnd = payloadStart + hdr.compressedPageSize;
  if (payloadEnd > footerStart) throw new Error('Dictionary page payload out of bounds');
  if (dictHdr.encoding !== 'plain' && dictHdr.encoding !== 'plainDictionary') {
    throw new Error(`Unsupported dictionary encoding: ${dictHdr.encoding}`);
  }
  const raw = await decompressPagePayload(
    codec,
    bytes.subarray(payloadStart, payloadEnd),
    hdr.uncompressedPageSize,
    budget,
  );
  const dict = decodePlainValues(
    raw,
    dictHdr.numValues,
    schema.physicalType,
    schema.typeLength,
    schema.logicalHint,
  );
  return { dict, endPos: payloadEnd };
}

async function decodeColumnChunk(
  bytes: Uint8Array,
  footerStart: number,
  chunk: ColumnChunk,
  schema: LeafColumnSchema,
  expectedRows: number,
  budget: { totalDecompressed: number },
): Promise<string[]> {
  if (chunk.encrypted) throw new Error('Encrypted Parquet column chunks are not supported');
  if (chunk.filePath) {
    throw new Error(`External column chunks are not supported (${chunk.filePath})`);
  }
  const meta = chunk.metaData;
  if (!meta) throw new Error(`Missing ColumnMetaData for column '${schema.name}'`);
  if (meta.physicalType !== schema.physicalType) {
    throw new Error(`Column physical type mismatch for '${schema.name}'`);
  }
  if (meta.numValues < 0 || meta.numValues > MAX_TABLE_CELLS) {
    throw new Error(`Invalid num_values for column '${schema.name}'`);
  }
  if (expectedRows === 0 || meta.numValues === 0) {
    return new Array<string>(expectedRows).fill('');
  }
  const dataOffset = meta.dataPageOffset;
  if (dataOffset < 4 || dataOffset >= footerStart) {
    throw new Error('Parquet data_page_offset out of bounds');
  }

  let dictionary: string[] | null = null;
  let pos = dataOffset;
  if (meta.dictionaryPageOffset !== null && meta.dictionaryPageOffset > 0) {
    const { dict, endPos } = await decodeDictionaryPageAt(
      bytes,
      meta.dictionaryPageOffset,
      footerStart,
      meta.codec,
      schema,
      budget,
    );
    dictionary = dict;
    if (meta.dictionaryPageOffset === dataOffset) {
      pos = endPos;
    }
  }

  const baseOffset =
    meta.dictionaryPageOffset !== null &&
    meta.dictionaryPageOffset > 0 &&
    meta.dictionaryPageOffset < dataOffset
      ? meta.dictionaryPageOffset
      : dataOffset;
  const chunkLimit =
    meta.totalCompressedSize > 0
      ? Math.min(footerStart, baseOffset + meta.totalCompressedSize)
      : footerStart;

  const rawEntries: Array<{ rep: number; val: string | null }> = [];
  let pagesSeen = 0;

  while (rawEntries.length < meta.numValues && pos < chunkLimit) {
    pagesSeen++;
    if (pagesSeen > MAX_PARQUET_PAGES_PER_CHUNK) {
      throw new Error('Too many pages in Parquet column chunk');
    }

    const hdrReader = new CompactReader(bytes.subarray(pos, footerStart));
    const hdr = hdrReader.readPageHeader();
    if (hdr.compressedPageSize < 0 || hdr.uncompressedPageSize < 0) {
      throw new Error('Invalid page header sizes');
    }
    const payloadStart = pos + hdrReader.position;
    const payloadEnd = payloadStart + hdr.compressedPageSize;
    if (payloadEnd > footerStart || payloadEnd <= pos) {
      throw new Error('Parquet page payload out of bounds');
    }
    const payload = bytes.subarray(payloadStart, payloadEnd);
    pos = payloadEnd;

    if (hdr.pageType === 'indexPage') continue;

    if (hdr.pageType === 'dictionaryPage') {
      const dictHdr = hdr.dictionaryPageHeader;
      if (!dictHdr || dictHdr.numValues < 0) throw new Error('Missing dictionary_page_header');
      if (dictHdr.numValues > MAX_TABLE_ROWS * 4) throw new Error('Dictionary exceeds cap');
      const raw = await decompressPagePayload(meta.codec, payload, hdr.uncompressedPageSize, budget);
      dictionary = decodePlainValues(
        raw,
        dictHdr.numValues,
        schema.physicalType,
        schema.typeLength,
        schema.logicalHint,
      );
      continue;
    }

    if (hdr.pageType === 'dataPage') {
      const dp = hdr.dataPageHeader;
      if (!dp || dp.numValues < 0) throw new Error('Missing data_page_header');
      const pageVals = dp.numValues;
      if (rawEntries.length + pageVals > MAX_TABLE_CELLS) {
        throw new Error(`Parquet cell count exceeds ${MAX_TABLE_CELLS}`);
      }
      const raw = await decompressPagePayload(meta.codec, payload, hdr.uncompressedPageSize, budget);
      let cursor = 0;
      let repLevels: number[];
      if (schema.maxRepLevel > 0) {
        const res = decodeV1Levels(
          raw.subarray(cursor),
          schema.maxRepLevel,
          dp.repetitionLevelEncoding,
          pageVals,
        );
        cursor += res.used;
        repLevels = res.values;
      } else {
        repLevels = new Array<number>(pageVals).fill(0);
      }

      let defLevels: number[];
      if (schema.maxDefLevel > 0) {
        const res = decodeV1Levels(
          raw.subarray(cursor),
          schema.maxDefLevel,
          dp.definitionLevelEncoding,
          pageVals,
        );
        cursor += res.used;
        defLevels = res.values;
      } else {
        defLevels = new Array<number>(pageVals).fill(0);
      }

      let nonNullCount = 0;
      if (schema.maxDefLevel === 0) {
        nonNullCount = pageVals;
      } else {
        for (let i = 0; i < pageVals; i++) {
          if (defLevels[i] === schema.maxDefLevel) nonNullCount++;
        }
      }

      const decodedVals = decodePageValues(
        raw.subarray(cursor),
        nonNullCount,
        dp.encoding,
        false,
        schema,
        dictionary,
      );
      let vIdx = 0;
      for (let i = 0; i < pageVals; i++) {
        const entry =
          schema.maxDefLevel === 0 || defLevels[i] === schema.maxDefLevel
            ? (decodedVals[vIdx++] ?? null)
            : null;
        rawEntries.push({ rep: repLevels[i], val: entry });
      }
      continue;
    }

    if (hdr.pageType === 'dataPageV2') {
      const dp2 = hdr.dataPageHeaderV2;
      if (!dp2 || dp2.numValues < 0) throw new Error('Missing data_page_header_v2');
      const pageVals = dp2.numValues;
      if (rawEntries.length + pageVals > MAX_TABLE_CELLS) {
        throw new Error(`Parquet cell count exceeds ${MAX_TABLE_CELLS}`);
      }
      const repLen = dp2.repetitionLevelsByteLength;
      const defLen = dp2.definitionLevelsByteLength;
      if (repLen < 0 || defLen < 0) throw new Error('Invalid V2 level lengths');
      const levelsTotal = repLen + defLen;
      if (levelsTotal > payload.length || levelsTotal > hdr.uncompressedPageSize) {
        throw new Error('V2 levels exceed page length');
      }

      const repLevels =
        schema.maxRepLevel > 0
          ? decodeRleBitpackedHybrid(
              payload.subarray(0, repLen),
              bitWidthForMax(schema.maxRepLevel),
              pageVals,
            ).values
          : new Array<number>(pageVals).fill(0);
      const defLevels =
        schema.maxDefLevel > 0
          ? decodeRleBitpackedHybrid(
              payload.subarray(repLen, levelsTotal),
              bitWidthForMax(schema.maxDefLevel),
              pageVals,
            ).values
          : new Array<number>(pageVals).fill(0);

      const effectiveCodec: ParquetCompressionWeb = dp2.isCompressed ? meta.codec : 'uncompressed';
      const valueBytes = await decompressPagePayload(
        effectiveCodec,
        payload.subarray(levelsTotal),
        hdr.uncompressedPageSize - levelsTotal,
        budget,
      );

      let nonNullCount = 0;
      if (schema.maxDefLevel === 0) {
        nonNullCount = pageVals;
      } else {
        for (let i = 0; i < pageVals; i++) {
          if (defLevels[i] === schema.maxDefLevel) nonNullCount++;
        }
      }

      const decodedVals = decodePageValues(
        valueBytes,
        nonNullCount,
        dp2.encoding,
        true,
        schema,
        dictionary,
      );
      let vIdx = 0;
      for (let i = 0; i < pageVals; i++) {
        const entry =
          schema.maxDefLevel === 0 || defLevels[i] === schema.maxDefLevel
            ? (decodedVals[vIdx++] ?? null)
            : null;
        rawEntries.push({ rep: repLevels[i], val: entry });
      }
    }
  }

  if (schema.maxRepLevel === 0) {
    const cells = new Array<string>(expectedRows).fill('');
    const lim = Math.min(expectedRows, rawEntries.length);
    for (let i = 0; i < lim; i++) {
      cells[i] = rawEntries[i].val ?? '';
    }
    return cells;
  }

  const rowsOut: string[] = [];
  let current: string[] | null = null;
  for (const { rep, val } of rawEntries) {
    if (rep === 0) {
      if (current !== null) {
        rowsOut.push(current.length === 0 ? '' : JSON.stringify(current));
      }
      current = val !== null ? [val] : [];
    } else if (current !== null && val !== null) {
      current.push(val);
    }
  }
  if (current !== null) {
    rowsOut.push(current.length === 0 ? '' : JSON.stringify(current));
  }
  while (rowsOut.length < expectedRows) rowsOut.push('');
  if (rowsOut.length > expectedRows) rowsOut.length = expectedRows;
  return rowsOut;
}

/**
 * Inspects an Apache Parquet binary buffer and returns schema & row-group metadata without
 * decompressing data pages.
 */
export function inspectParquetMetadataWeb(bytes: Uint8Array): ParquetFileMetaInfoWeb {
  const { meta } = parseFooter(bytes);
  const leaves = flattenSchema(meta.schema);
  return {
    version: meta.version,
    numRows: Math.max(0, meta.numRows),
    numRowGroups: meta.rowGroups.length,
    createdBy: meta.createdBy,
    columns: leaves.map((leaf) => ({
      name: leaf.name,
      physicalType: leaf.physicalType,
      nullable: leaf.maxDefLevel > 0,
      logicalType: leaf.logicalHint ? logicalHintLabel(leaf.logicalHint) : null,
    })),
  };
}

/**
 * Decodes an Apache Parquet binary payload into `{ headers, rows, meta }` matching
 * ClearDiff's tabular comparison matrix format.
 */
export async function loadParquetTableFromBytesWeb(
  bytes: Uint8Array,
): Promise<LoadedParquetTableWeb> {
  const { meta, footerStart } = parseFooter(bytes);
  const leaves = flattenSchema(meta.schema);
  const numCols = leaves.length;
  const headers = leaves.map((l) => l.name);
  const metaInfo: ParquetFileMetaInfoWeb = {
    version: meta.version,
    numRows: Math.max(0, meta.numRows),
    numRowGroups: meta.rowGroups.length,
    createdBy: meta.createdBy,
    columns: leaves.map((leaf) => ({
      name: leaf.name,
      physicalType: leaf.physicalType,
      nullable: leaf.maxDefLevel > 0,
      logicalType: leaf.logicalHint ? logicalHintLabel(leaf.logicalHint) : null,
    })),
  };

  if (numCols === 0) {
    return { headers: [], rows: [], meta: metaInfo };
  }

  const rows: string[][] = [];
  const budget = { totalDecompressed: 0 };

  // Build path-key lookup for matching RowGroup ColumnChunks to flattened schema leaves
  const leafIndexByPath = new Map<string, number>();
  for (let i = 0; i < leaves.length; i++) {
    leafIndexByPath.set(leaves[i].path.join('\u0000'), i);
  }

  for (const rg of meta.rowGroups) {
    const rgRows = Math.max(0, rg.numRows);
    if (rgRows === 0) continue;
    if (rows.length + rgRows > MAX_TABLE_ROWS) {
      throw new Error(`Parquet row count exceeds ${MAX_TABLE_ROWS} rows`);
    }
    if ((rows.length + rgRows) * numCols > MAX_TABLE_CELLS) {
      throw new Error(`Parquet cell count exceeds ${MAX_TABLE_CELLS} cells`);
    }

    const colCells: string[][] = Array.from({ length: numCols }, () =>
      new Array<string>(rgRows).fill(''),
    );

    for (let cIdx = 0; cIdx < rg.columns.length; cIdx++) {
      const chunk = rg.columns[cIdx];
      let targetIdx = cIdx;
      if (chunk.metaData && chunk.metaData.pathInSchema.length > 0) {
        const matched = leafIndexByPath.get(chunk.metaData.pathInSchema.join('\u0000'));
        if (matched !== undefined) targetIdx = matched;
      }
      if (targetIdx < 0 || targetIdx >= numCols) continue;
      colCells[targetIdx] = await decodeColumnChunk(
        bytes,
        footerStart,
        chunk,
        leaves[targetIdx],
        rgRows,
        budget,
      );
    }

    for (let r = 0; r < rgRows; r++) {
      const row = new Array<string>(numCols);
      for (let c = 0; c < numCols; c++) {
        row[c] = colCells[c][r] ?? '';
      }
      rows.push(row);
    }
  }

  return { headers, rows, meta: metaInfo };
}

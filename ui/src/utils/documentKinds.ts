/**
 * Lightweight, zero-dependency document path & format helpers shared by Desktop views.
 * Kept separate from `documentText.ts` so desktop (Tauri) view chunks never pull in ~118 KB
 * of Web/HarmonyOS Office/PDF/ZIP extraction parsers.
 */

export type DocumentFormatId =
  | 'docx'
  | 'doc'
  | 'odt'
  | 'pptx'
  | 'ppt'
  | 'odp'
  | 'rtf'
  | 'pdf'
  | 'ofd'
  | 'epub';
export type DocumentFormat = DocumentFormatId;

const DOCUMENT_EXT: Record<string, DocumentFormatId> = {
  docx: 'docx',
  docm: 'docx',
  dotx: 'docx',
  dotm: 'docx',
  doc: 'doc',
  dot: 'doc',
  odt: 'odt',
  ott: 'odt',
  pptx: 'pptx',
  pptm: 'pptx',
  potx: 'pptx',
  ppt: 'ppt',
  pps: 'ppt',
  pot: 'ppt',
  odp: 'odp',
  otp: 'odp',
  rtf: 'rtf',
  pdf: 'pdf',
  ofd: 'ofd',
  epub: 'epub',
};

export function documentKindFromPath(path: string): DocumentFormatId | null {
  const base = path.split(/[\\/]/).pop() || path;
  const dot = base.lastIndexOf('.');
  if (dot < 0) return null;
  return DOCUMENT_EXT[base.slice(dot + 1).toLowerCase()] ?? null;
}

export function isDocumentPath(path: string): boolean {
  return documentKindFromPath(path) != null;
}

export function plainExportName(path: string): string {
  const base = (path.split(/[\\/]/).pop() || 'document').replace(
    /\.(docx|docm|dotx|dotm|doc|dot|odt|ott|pptx|pptm|potx|ppt|pps|pot|odp|otp|rtf|pdf|ofd|epub)$/i,
    '',
  );
  return `${base || 'document'}.txt`;
}

export function documentExtractionNote(kind: DocumentFormat, isEn = false): string {
  switch (kind) {
    case 'docx':
      return isEn
        ? 'Word body text extracted read-only (revisions accepted; headers, footers, and images are not included)'
        : '已提取 Word 正文（只读，按接受全部修订处理，不含页眉页脚与图片）';
    case 'doc':
      return isEn
        ? 'Legacy Word (.doc) body text extracted read-only (headers, footers, and images are not included)'
        : '已提取旧版 Word (.doc) 正文（只读，不含页眉页脚与图片）';
    case 'pptx':
      return isEn
        ? 'PowerPoint slide text extracted read-only (pictures and layout are not included)'
        : '已提取演示文稿幻灯片正文（只读，不含图片与版式）';
    case 'ppt':
      return isEn
        ? 'Legacy PowerPoint (.ppt) slide text extracted read-only (pictures and layout are not included)'
        : '已提取旧版 PowerPoint (.ppt) 幻灯片正文（只读，不含图片与版式）';
    case 'odt':
      return isEn
        ? 'ODT body text extracted read-only (images are not included)'
        : '已提取 ODT 正文（只读，不含图片）';
    case 'odp':
      return isEn
        ? 'ODP slide text extracted read-only (images are not included)'
        : '已提取 ODP 幻灯片正文（只读，不含图片）';
    case 'rtf':
      return isEn
        ? 'RTF body text extracted read-only (images, headers, and footers are not included)'
        : '已提取 RTF 正文（只读，不含图片与页眉页脚）';
    case 'pdf':
      return isEn
        ? 'PDF text layer extracted read-only (images and layout are not included; scanned or encrypted files may not extract)'
        : '已提取 PDF 文本层（只读，不含图片与版式；扫描件或加密文件可能无法提取）';
    case 'ofd':
      return isEn
        ? 'OFD fixed-layout document text extracted read-only page by page (stamps and images are not included)'
        : '已按页提取 OFD 版式文档正文（只读，不含签章与图像）';
    case 'epub':
      return isEn
        ? 'EPUB e-book text extracted read-only in spine reading order (images are not included)'
        : '已按目录阅读顺序提取 EPUB 电子书正文（只读，不含图片）';
  }
}

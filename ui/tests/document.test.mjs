import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import zlib from 'node:zlib';
import esbuild from 'esbuild';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const UI_ROOT = path.resolve(__dirname, '..');

async function loadTsModule(relPath) {
  const entry = path.join(UI_ROOT, relPath);
  const built = esbuild.buildSync({
    entryPoints: [entry],
    bundle: true,
    format: 'esm',
    platform: 'neutral',
    target: 'es2022',
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const docs = await loadTsModule('src/utils/documentText.ts');

const WORD_XML = `<?xml version="1.0"?>
<w:document>
  <w:body>
    <w:p><w:r><w:t>Hello &amp; Co</w:t></w:r></w:p>
    <w:p><w:r><w:t>Keep</w:t></w:r><w:del><w:r><w:delText>Gone</w:delText></w:r></w:del><w:ins><w:r><w:t>New</w:t></w:r></w:ins></w:p>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
  </w:body>
</w:document>`;

test('document kind routes office files to text extraction and returns localized notes', () => {
  assert.equal(docs.documentKindFromPath('C:/contracts/A.DOCX'), 'docx');
  assert.equal(docs.documentKindFromPath('/tmp/scan.pdf'), 'pdf');
  assert.equal(docs.documentKindFromPath('notes.txt'), null);
  assert.equal(docs.isDocumentPath('deck.pptx'), true);
  assert.equal(docs.plainExportName('Contract.docx'), 'Contract.txt');

  const zhDocx = docs.documentExtractionNote('docx', false);
  const enDocx = docs.documentExtractionNote('docx', true);
  assert.match(zhDocx, /Word/);
  assert.match(zhDocx, /只读/);
  assert.match(enDocx, /read-only/i);

  const enPdf = docs.documentExtractionNote('pdf', true);
  assert.match(enPdf, /PDF text layer/i);
});

test('word xml keeps insertions, drops deletions, aligns cells, and skips <mc:Fallback>', () => {
  const text = docs.normalizeExtracted(docs.extractWordprocessingXml(WORD_XML));
  assert.match(text, /Hello & Co/);
  assert.match(text, /KeepNew/);
  assert.doesNotMatch(text, /Gone/);
  assert.match(text, /A1\tB1/);

  const withAltContent = `<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
  <w:body>
    <w:p><w:r><w:t>Before</w:t></w:r></w:p>
    <mc:AlternateContent>
      <mc:Choice Requires="wps">
        <w:p><w:r><w:t>SmartArt Unique Title</w:t></w:r></w:p>
      </mc:Choice>
      <mc:Fallback>
        <w:p><w:r><w:t>SmartArt Unique Title</w:t></w:r></w:p>
      </mc:Fallback>
    </mc:AlternateContent>
    <w:p><w:r><w:t>After</w:t></w:r></w:p>
  </w:body>
</w:document>`;
  const altText = docs.normalizeExtracted(docs.extractWordprocessingXml(withAltContent));
  assert.equal(altText.split('SmartArt Unique Title').length - 1, 1);
  assert.match(altText, /Before/);
  assert.match(altText, /After/);
});

test('odf preserves CDATA content and skips tracked deletions', () => {
  const odt = docs.normalizeExtracted(
    docs.extractOdfXml(
      '<office:body><text:p>Hello &amp; Co <![CDATA[x < y & z]]></text:p><text:p><text:deletion><![CDATA[Removed]]></text:deletion>Kept</text:p><text:h>Title</text:h></office:body>',
    ),
  );
  assert.match(odt, /Hello & Co x < y & z/);
  assert.match(odt, /Kept/);
  assert.doesNotMatch(odt, /Removed/);
  assert.match(odt, /Title/);
});

test('rtf handles Chinese \\uc2\\uN\\\'xx fallback, surrogate pairs, and preserves \\fldrslt inside \\field', () => {
  const basic = new TextEncoder().encode('{\\rtf1\\ansi\\ansicpg1252\\uc1 Hello \\u20320? world\\par Next \\{ok\\}}');
  const basicText = docs.normalizeExtracted(docs.extractRtf(basic));
  assert.match(basicText, /Hello/);
  assert.match(basicText, /你/);
  assert.match(basicText, /world/);
  assert.match(basicText, /Next/);
  assert.match(basicText, /\{ok\}/);

  // Chinese RTF with \uc2 and two \'xx hex bytes per character: \u20013 = 中, \u25991 = 文
  const cnRtf = new TextEncoder().encode(
    "{\\rtf1\\ansi\\ansicpg936\\uc2\\u20013\\'d6\\'d0\\u25991\\'ce\\'c4}",
  );
  const cnText = docs.normalizeExtracted(docs.extractRtf(cnRtf));
  assert.equal(cnText, '中文');

  // UTF-16 surrogate pair: U+1F600 😀 = 0xD83D (-10179) + 0xDE00 (-8704)
  const emojiRtf = new TextEncoder().encode(
    '{\\rtf1\\ansi\\uc1 Hi \\u-10179?\\u-8704? !}',
  );
  const emojiText = docs.normalizeExtracted(docs.extractRtf(emojiRtf));
  assert.equal(emojiText, 'Hi 😀 !');

  // Escaped symbol & control word fallback skipping + stop at '}'
  const fallbackRtf = new TextEncoder().encode(
    '{\\rtf1\\ansi\\uc1{\\u20013\\~}{\\u25991\\emdash }{\\u27979}}',
  );
  const fallbackText = docs.normalizeExtracted(docs.extractRtf(fallbackRtf));
  assert.equal(fallbackText, '中文测');

  // \field preserves visible \fldrslt while skipping \fldinst (both \* and plain)
  const fieldRtf = new TextEncoder().encode(
    '{\\rtf1\\ansi Before {\\field{\\*\\fldinst HYPERLINK "https://fwpt.cn"}{\\fldrslt Visible}} and {\\field{\\fldinst PAGE}{\\fldrslt 42}} After}',
  );
  const fieldText = docs.normalizeExtracted(docs.extractRtf(fieldRtf));
  assert.equal(fieldText, 'Before Visible and 42 After');
});

test('uncompressed pdf literal text and balanced TJ arrays with brackets/escaped parens', async () => {
  const pdf = new TextEncoder().encode(
    '%PDF-1.4\nBT (Hello PDF) Tj T* [(Bracket ] and \\(paren\\)) -250 (End)] TJ ET\n%%EOF\n',
  );
  const text = await docs.extractPdfText(pdf);
  assert.match(text, /Hello PDF/);
  assert.match(text, /Bracket \] and \(paren\) End/);
});

test('pdf extracts Chinese via /ToUnicode CMap across mixed uncompressed and FlateDecode streams', async () => {
  const cmapBody = `/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
2 beginbfchar
<0003> <4E2D>
<0004> <6587>
endbfchar
2 beginbfrange
<0010> <0012> <4E00>
<0020> <0021> [<6D4B> <8BD5>]
endbfrange
endcmap
end end`;
  const contentBody = 'BT /F1 12 Tf <00030004> Tj T* [<0020> -10 <0021> <00100011>] TJ ET';

  const cmapZlib = zlib.deflateSync(Buffer.from(cmapBody, 'latin1'));
  const contentZlib = zlib.deflateSync(Buffer.from(contentBody, 'latin1'));

  // Pad dictionary over 300 bytes before `stream` to test wide lookback & array filter syntax
  const widePad = '% ' + 'x'.repeat(320) + '\n';
  const parts = [
    Buffer.from('%PDF-1.7\nBT (Cover) Tj ET\n', 'latin1'),
    Buffer.from('1 0 obj << /Type /Page /Resources << /Font << /F1 2 0 R >> >> /Contents 4 0 R >> endobj\n', 'latin1'),
    Buffer.from('2 0 obj << /Type /Font /Subtype /Type0 /ToUnicode 3 0 R >> endobj\n', 'latin1'),
    Buffer.from(`3 0 obj << /Filter [/FlateDecode] /Length ${cmapZlib.length} >>\n${widePad}stream\r\n`, 'latin1'),
    cmapZlib,
    Buffer.from('\r\nendstream\nendobj\n', 'latin1'),
    Buffer.from(`4 0 obj << /Filter /FlateDecode /Length ${contentZlib.length} >>\nstream\n`, 'latin1'),
    contentZlib,
    Buffer.from('\r\nendstream\nendobj\n%%EOF\n', 'latin1'),
  ];
  const pdfBytes = new Uint8Array(Buffer.concat(parts));
  const text = docs.normalizeExtracted(await docs.extractPdfText(pdfBytes));

  // Must include BOTH uncompressed outside text AND FlateDecode Chinese text (no premature early return)
  assert.match(text, /Cover/);
  assert.match(text, /中文/);
  assert.match(text, /测试一丁/);
});

test('pdf rejects decompression bomb stream exceeding 16 MB limit', async () => {
  // 17 MB of zeros compresses to ~17 KB with zlib deflate
  const bombPayload = zlib.deflateSync(Buffer.alloc(17 * 1024 * 1024, 0x41));
  const pdf = new Uint8Array(
    Buffer.concat([
      Buffer.from(`%PDF-1.7\n1 0 obj << /Filter /FlateDecode /Length ${bombPayload.length} >>\nstream\n`, 'latin1'),
      bombPayload,
      Buffer.from('\nendstream\nendobj\n%%EOF\n', 'latin1'),
    ]),
  );
  await assert.rejects(() => docs.extractPdfText(pdf), /safety limit|安全上限/i);
});

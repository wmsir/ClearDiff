import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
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

test('document kind routes office files to text extraction', () => {
  assert.equal(docs.documentKindFromPath('C:/contracts/A.DOCX'), 'docx');
  assert.equal(docs.documentKindFromPath('/tmp/scan.pdf'), 'pdf');
  assert.equal(docs.documentKindFromPath('notes.txt'), null);
  assert.equal(docs.isDocumentPath('deck.pptx'), true);
  assert.equal(docs.plainExportName('Contract.docx'), 'Contract.txt');
});

test('word xml keeps insertions, drops deletions, and aligns cells', () => {
  const text = docs.normalizeExtracted(docs.extractWordprocessingXml(WORD_XML));
  assert.match(text, /Hello & Co/);
  assert.match(text, /KeepNew/);
  assert.doesNotMatch(text, /Gone/);
  assert.match(text, /A1\tB1/);
});

test('odf and rtf body text', () => {
  const odt = docs.normalizeExtracted(
    docs.extractOdfXml('<office:body><text:p>Hello &amp; Co</text:p><text:h>Title</text:h></office:body>'),
  );
  assert.match(odt, /Hello & Co/);
  assert.match(odt, /Title/);

  const rtf = new TextEncoder().encode('{\\rtf1\\ansi\\ansicpg1252\\uc1 Hello \\u20320? world\\par Next \\{ok\\}}');
  const text = docs.normalizeExtracted(docs.extractRtf(rtf));
  assert.match(text, /Hello/);
  assert.match(text, /你/);
  assert.match(text, /world/);
  assert.match(text, /Next/);
  assert.match(text, /\{ok\}/);
});

test('uncompressed pdf literal text', async () => {
  const pdf = new TextEncoder().encode('%PDF-1.4\nBT (Hello PDF) Tj ET\n%%EOF\n');
  const text = await docs.extractPdfText(pdf);
  assert.match(text, /Hello PDF/);
});

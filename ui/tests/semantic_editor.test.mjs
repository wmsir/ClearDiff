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
    platform: 'node',
    target: 'es2022',
    define: {
      __APP_VERSION__: '"1.6.3-test"',
    },
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const semantic = await loadTsModule('src/utils/semanticDiff.ts');
const bookmarksMod = await loadTsModule('src/composables/useTextBookmarks.ts');
const foldMod = await loadTsModule('src/composables/useCodeFoldSync.ts');
const macrosMod = await loadTsModule('src/composables/useEditorMacros.ts');
const multiCursorMod = await loadTsModule('src/composables/useMultiCursor.ts');
const webEngine = await loadTsModule('src/api/webEngine.ts');

function createMemoryStorage() {
  const store = new Map();
  return {
    getItem(k) {
      return store.has(k) ? store.get(k) : null;
    },
    setItem(k, v) {
      store.set(k, String(v));
    },
    removeItem(k) {
      store.delete(k);
    },
  };
}

// =========================================================================
// 1. Structural Semantic Code Diff Engine (Parity with Rust semantic.rs)
// =========================================================================

test('semantic: FNV-1a 64-bit hash matches canonical Rust byte vectors', () => {
  assert.equal(semantic.fnv1a64Hex(''), 'cbf29ce484222325');
  assert.equal(semantic.fnv1a64Hex('hello'), 'a430d84680aabd0b');
  assert.equal(semantic.fnv1a64Hex('你好').length, 16);
  assert.equal(semantic.normalizeSemanticLanguage('.TSX'), 'tsx');
  assert.equal(semantic.normalizeSemanticLanguage('rs'), 'rust');
  assert.equal(semantic.normalizeSemanticLanguage('py'), 'python');
  assert.equal(semantic.normalizeSemanticLanguage('golang'), 'go');
  assert.equal(semantic.normalizeSemanticLanguage('cs'), 'csharp');
  assert.equal(semantic.normalizeSemanticLanguage('hpp'), 'cpp');
  assert.equal(semantic.normalizeSemanticLanguage('scss'), 'css');
  assert.equal(semantic.normalizeSemanticLanguage('yml'), 'yaml');
});

test('semantic: TypeScript detects cosmeticOnly, renamed, modified, added, deleted & class methods', () => {
  const left = `
export interface Order {
    id: string;
    total: number;
}

export function calculateTax(amount: number): number {
    return amount * 0.08;
}

export function formatOrder(order: Order): string {
    return \`\${order.id}: \${order.total}\`;
}

export function legacyHelper(x: number): number {
    return x * 2;
}

export class PaymentService {
    charge(amount: number): boolean {
        return amount > 0;
    }
}
`;

  const right = `
export interface Order {
    // formatting and comment only
    id: string;
    total: number;
}

export function formatOrder(order: Order): string {
    return \`\${order.id}: \${order.total}\`;
}

export function computeTax(amount: number): number {
    return amount * 0.08;
}

export class PaymentService {
    charge(amount: number): boolean {
        return amount >= 1;
    }

    refund(id: string): boolean {
        return id.length > 0;
    }
}
`;

  const res = semantic.compareSemantic(left, right, 'typescript');
  assert.equal(res.language, 'typescript');

  const find = (name) => {
    const found = res.flatEntries.find((e) => e.name === name);
    assert.ok(found, `missing symbol ${name}`);
    return found;
  };

  assert.equal(find('Order').change, 'cosmeticOnly');
  assert.equal(find('formatOrder').change, 'unchanged');
  assert.equal(find('computeTax').change, 'renamed');
  assert.equal(find('computeTax').leftName, 'calculateTax');
  assert.equal(find('computeTax').rightName, 'computeTax');
  assert.equal(find('legacyHelper').change, 'deleted');
  assert.equal(find('PaymentService').change, 'modified');
  assert.equal(find('charge').change, 'modified');
  assert.equal(find('refund').change, 'added');

  // Verify summary accounting invariants
  const s = res.summary;
  assert.equal(
    s.unchanged +
      s.cosmeticOnly +
      s.modified +
      s.moved +
      s.movedAndModified +
      s.renamed +
      s.added +
      s.deleted,
    s.totalSymbols,
  );
  assert.equal(s.totalSymbols, res.flatEntries.length);
  assert.equal(s.cosmeticOnly, 1);
  assert.equal(s.renamed, 1);
  assert.equal(s.deleted, 1);
  assert.equal(s.added, 1);

  // Verify hideCosmeticOnly + hideUnchanged outline filtering
  const meaningfulOnly = semantic.filterSemanticEntries(res.entries, {
    hideUnchanged: true,
    hideCosmeticOnly: true,
  });
  assert.equal(meaningfulOnly.some((e) => e.name === 'Order'), false);
  assert.equal(meaningfulOnly.some((e) => e.name === 'formatOrder'), false);
  assert.equal(meaningfulOnly.some((e) => e.name === 'computeTax'), true);
});

test('semantic: JS/TS expression arrow without semicolon does not swallow next function', () => {
  const code = `const double = (x: number) => x * 2
export function triple(x: number): number {
  return x * 3;
}
`;
  const syms = semantic.extractSemanticSymbols(code, 'ts');
  assert.equal(syms.length, 2);
  assert.equal(syms[0].name, 'double');
  assert.equal(syms[0].startLine, 1);
  assert.equal(syms[0].endLine, 1);
  assert.equal(syms[1].name, 'triple');
  assert.equal(syms[1].startLine, 2);
  assert.equal(syms[1].endLine, 4);
});

test('semantic: Rust handles lifetimes, nested comments, impl children, moved & movedAndModified', () => {
  const left = `
pub struct Counter<'a> {
    label: &'a str,
    value: i32,
}

impl<'a> Counter<'a> {
    pub fn inc(&mut self) {
        self.value += 1;
    }

    pub fn value(&self) -> i32 {
        self.value
    }
}

pub fn alpha(x: i32) -> i32 {
    x + 1
}

pub fn beta(y: i32) -> i32 {
    y * 2
}

pub fn gamma(z: i32) -> i32 {
    z - 3
}
`;

  const right = `
pub struct Counter<'a> {
    label: &'a str,
    value: i32,
}

impl<'a> Counter<'a> {
    pub fn value(&self) -> i32 {
        self.value
    }

    pub fn inc(&mut self) {
        /* outer /* nested comment */ still comment */
        self.value += 1;
    }
}

pub fn beta(y: i32) -> i32 {
    y * 2
}

pub fn gamma(z: i32) -> i32 {
    z - 3
}

pub fn alpha(x: i32) -> i32 {
    x + 10
}
`;

  const res = semantic.compareSemantic(left, right, 'rust');
  const byName = (name) => {
    const found = res.flatEntries.find((e) => e.name === name);
    assert.ok(found, `missing Rust symbol ${name}`);
    return found;
  };
  assert.equal(byName('Counter').change, 'unchanged');
  assert.equal(byName('beta').change, 'unchanged');
  assert.equal(byName('gamma').change, 'unchanged');
  assert.equal(byName('alpha').change, 'movedAndModified');
  assert.equal(byName('inc').change, 'moved');
  assert.equal(byName('value').change, 'unchanged');
});

test('semantic: Python indent blocks detect cosmetic 2->4 reindent vs structural dedent', () => {
  const left =
    'def compute(items):\n  total = 0\n  for x in items:\n    total += x\n  return total\n\nclass Worker:\n  def run(self):\n    return 1\n';
  const right =
    'def compute(items):\n    # 4-space reindent only\n    total = 0\n    for x in items:\n        total += x\n    return total\n\nclass Worker:\n    def run(self):\n        return 2\n';

  const res = semantic.compareSemantic(left, right, 'python');
  const compute = res.flatEntries.find((e) => e.name === 'compute');
  const run = res.flatEntries.find((e) => e.name === 'run');
  assert.equal(compute?.change, 'cosmeticOnly');
  assert.equal(run?.change, 'modified');

  // Structural dedent bug MUST be classified as modified (NOT cosmeticOnly)
  const pyLogicLeft = 'def check(flag):\n    if flag:\n        a()\n        b()\n';
  const pyLogicRight = 'def check(flag):\n    if flag:\n        a()\n    b()\n';
  const pyLogic = semantic.compareSemantic(pyLogicLeft, pyLogicRight, 'python');
  assert.equal(pyLogic.flatEntries[0].change, 'modified');
});

test('semantic: Go, Java, C++, CSS, SQL, JSON, YAML, TOML, Vue', () => {
  // Go
  const goLeft = 'type Svc struct {\n    Port int\n}\nfunc (s *Svc) Run() int {\n    return s.Port\n}\n';
  const goRight = 'type Svc struct {\n    Port int\n}\nfunc (s *Svc) Serve() int {\n    return s.Port\n}\n';
  const goRes = semantic.compareSemantic(goLeft, goRight, 'go');
  assert.ok(
    goRes.flatEntries.some(
      (e) => e.kind === 'method' && e.name === 'Serve' && e.change === 'renamed',
    ),
  );

  // Java
  const javaL = 'public class Calc {\n  public int add(int a, int b) {\n    return a + b;\n  }\n}\n';
  const javaR = 'public class Calc {\n  public int sum(int a, int b) {\n    return a + b;\n  }\n}\n';
  const javaRes = semantic.compareSemantic(javaL, javaR, 'java');
  assert.ok(javaRes.flatEntries.some((e) => e.name === 'sum' && e.change === 'renamed'));

  // C++
  const cppL = 'namespace core {\nint clamp(int v) {\n  return v < 0 ? 0 : v;\n}\n}\n';
  const cppR = 'namespace core {\nint clamp(int v) {\n  return v < 1 ? 1 : v;\n}\n}\n';
  const cppRes = semantic.compareSemantic(cppL, cppR, 'cpp');
  assert.ok(cppRes.flatEntries.some((e) => e.name === 'clamp' && e.change === 'modified'));

  // CSS
  const cssL = '.btn {\n  color: red;\n  padding: 4px;\n}\n';
  const cssR = '.btn {\n  /* primary */\n  color:red;\n  padding:4px;\n}\n';
  const cssRes = semantic.compareSemantic(cssL, cssR, 'css');
  assert.equal(cssRes.flatEntries.length, 1);
  assert.equal(cssRes.flatEntries[0].change, 'cosmeticOnly');

  const cssRenamed = semantic.compareSemantic('.btn-old { color: red; }\n', '.btn-new { color: red; }\n', 'css');
  assert.equal(cssRenamed.flatEntries[0].change, 'renamed');

  // SQL
  const sqlL = 'CREATE TABLE users (\n  id INT PRIMARY KEY,\n  name TEXT\n);\nSELECT id FROM users;\n';
  const sqlR = 'CREATE TABLE users (\n  id INT PRIMARY KEY,\n  name TEXT,\n  email TEXT\n);\nSELECT id FROM users;\n';
  const sqlRes = semantic.compareSemantic(sqlL, sqlR, 'sql');
  assert.equal(sqlRes.flatEntries.length, 2);
  assert.equal(sqlRes.flatEntries[0].name, 'users');
  assert.equal(sqlRes.flatEntries[0].change, 'modified');
  assert.equal(sqlRes.flatEntries[1].change, 'unchanged');

  // JSON
  const jsonL = '{\n  "name": "app",\n  "scripts": {\n    "test": "node --test"\n  }\n}\n';
  const jsonR = '{\n  "name": "app",\n  "scripts": {\n    "test": "node --test",\n    "lint": "eslint"\n  }\n}\n';
  const jsonRes = semantic.compareSemantic(jsonL, jsonR, 'json');
  assert.ok(jsonRes.flatEntries.some((e) => e.name === 'lint' && e.change === 'added'));

  // YAML
  const yamlL = 'server:\n  host: 127.0.0.1\n  port: 8080\nlogging:\n  level: info\n';
  const yamlR = 'server:\n  host: 127.0.0.1\n  port: 9090\nlogging:\n  level: info\n';
  const yamlRes = semantic.compareSemantic(yamlL, yamlR, 'yaml');
  assert.ok(yamlRes.flatEntries.some((e) => e.name === 'port' && e.change === 'modified'));
  assert.ok(yamlRes.flatEntries.some((e) => e.name === 'logging' && e.change === 'unchanged'));

  // TOML
  const tomlL = '[package]\nname = "demo"\n\n[dependencies]\nserde = "1"\n';
  const tomlR = '[package]\nname = "demo"\n\n[dependencies]\nserde = "1"\nregex = "1"\n';
  const tomlRes = semantic.compareSemantic(tomlL, tomlR, 'toml');
  assert.ok(tomlRes.flatEntries.some((e) => e.name === 'package' && e.change === 'unchanged'));
  assert.ok(tomlRes.flatEntries.some((e) => e.name === 'dependencies' && e.change === 'modified'));

  // Vue SFC with nested script + style symbols
  const vueL =
    '<template>\n  <div>Hi</div>\n</template>\n<script setup lang="ts">\nfunction greet() {\n  return "hi";\n}\n</script>\n<style scoped>\n.box {\n  color: blue;\n}\n</style>\n';
  const vueR =
    '<template>\n  <div>Hi</div>\n</template>\n<script setup lang="ts">\nfunction greet() {\n  return "hello";\n}\n</script>\n<style scoped>\n.box {\n  color: blue;\n}\n</style>\n';
  const vueRes = semantic.compareSemantic(vueL, vueR, 'vue');
  assert.ok(vueRes.flatEntries.some((e) => e.name === 'greet' && e.change === 'modified'));
  assert.ok(vueRes.flatEntries.some((e) => e.name === '.box' && e.change === 'unchanged'));
});

// =========================================================================
// 2. Pro Editor Composables
// =========================================================================

test('useTextBookmarks: toggle, next/prev wrap, serialize/restore, edit shift & persistence', () => {
  const storage = createMemoryStorage();
  const bm = bookmarksMod.useTextBookmarks({
    sessionKey: 'left.ts|right.ts',
    storage,
  });

  assert.equal(bm.toggleBookmark('left', 25, 'Review tax logic'), true);
  assert.equal(bm.toggleBookmark('left', 5), true);
  assert.equal(bm.toggleBookmark('left', 12), true);
  assert.equal(bm.toggleBookmark('right', 18), true);

  assert.deepEqual(bm.leftBookmarks.value, [5, 12, 25]);
  assert.deepEqual(bm.rightBookmarks.value, [18]);
  assert.equal(bm.bookmarkCount.value, 4);
  assert.equal(bm.hasBookmark('left', 12), true);

  assert.equal(bm.nextBookmark('left', 1), 5);
  assert.equal(bm.nextBookmark('left', 12), 25);
  assert.equal(bm.nextBookmark('left', 25, true), 5);
  assert.equal(bm.nextBookmark('left', 25, false), null);
  assert.equal(bm.prevBookmark('left', 25), 12);
  assert.equal(bm.prevBookmark('left', 5, true), 25);
  assert.equal(bm.prevBookmark('left', 5, false), null);

  // Serialize & restore into a fresh instance
  const serialized = bm.serializeBookmarks();
  const bm2 = bookmarksMod.useTextBookmarks({ storage: null });
  assert.equal(bm2.restoreBookmarks(serialized), true);
  assert.deepEqual(bm2.leftBookmarks.value, [5, 12, 25]);
  assert.deepEqual(bm2.rightBookmarks.value, [18]);
  assert.equal(bm2.listBookmarks('left').find((x) => x.line === 25)?.label, 'Review tax logic');

  // Auto-loaded from shared storage when reopening same sessionKey
  const bmReopened = bookmarksMod.useTextBookmarks({
    sessionKey: 'left.ts|right.ts',
    storage,
  });
  assert.deepEqual(bmReopened.leftBookmarks.value, [5, 12, 25]);

  // Line shift on edit (+3 lines inserted at line 10 shifts 12 -> 15, 25 -> 28, keeps 5)
  bm.adjustBookmarksForEdit('left', 10, 3);
  assert.deepEqual(bm.leftBookmarks.value, [5, 15, 28]);

  // Toggle off & clear
  assert.equal(bm.toggleBookmark('left', 15), false);
  assert.deepEqual(bm.leftBookmarks.value, [5, 28]);
  bm.clearBookmarks('left');
  assert.deepEqual(bm.leftBookmarks.value, []);
  assert.deepEqual(bm.rightBookmarks.value, [18]);
  bm.clearBookmarks();
  assert.equal(bm.bookmarkCount.value, 0);
});

test('useCodeFoldSync: computeFoldRegions + synchronized left/right folding', () => {
  const leftLines = [
    'function init() {',
    '  const a = 1;',
    '  return a;',
    '}',
    '',
    'function process(x: number) {',
    '  if (x > 0) {',
    '    return x * 2;',
    '  }',
    '  return 0;',
    '}',
  ];
  // Right side has an extra header comment shifting line numbers by +2
  const rightLines = [
    '// Added file header',
    '',
    'function init() {',
    '  const a = 1;',
    '  return a;',
    '}',
    '',
    'function process(x: number) {',
    '  if (x > 0) {',
    '    return x * 3;',
    '  }',
    '  return 0;',
    '}',
  ];

  const regions = foldMod.computeFoldRegions(leftLines, 'typescript');
  assert.equal(regions.length, 3);
  assert.equal(regions[0].startLine, 1);
  assert.equal(regions[0].endLine, 4);
  assert.equal(regions[0].kind, 'function');

  const fold = foldMod.useCodeFoldSync({
    leftLines,
    rightLines,
    language: 'typescript',
    syncFold: true,
    lineLinks: [
      { leftLine: 1, rightLine: 3 },
      { leftLine: 6, rightLine: 8 },
    ],
  });

  // Folding line 1 on Left automatically folds matched line 3 on Right
  assert.equal(fold.toggleFold('left', 1), true);
  assert.equal(fold.isCollapsed('left', 1), true);
  assert.equal(fold.isCollapsed('right', 3), true);
  assert.equal(fold.isLineHidden('left', 1), false);
  assert.equal(fold.isLineHidden('left', 2), true);
  assert.equal(fold.isLineHidden('left', 4), true);
  assert.equal(fold.isLineHidden('right', 4), true);
  assert.equal(fold.isLineHidden('right', 6), true);
  assert.deepEqual(fold.getFoldedSummary('left', 1), { hiddenCount: 3, endLine: 4 });
  assert.equal(fold.visibleLines('left').includes(2), false);
  assert.equal(fold.visibleLines('right').includes(5), false);

  // Turning off syncFold allows independent folding
  fold.syncFold.value = false;
  fold.toggleFold('left', 6);
  assert.equal(fold.isCollapsed('left', 6), true);
  assert.equal(fold.isCollapsed('right', 8), false);

  // unfoldAll & foldAll
  fold.unfoldAll();
  assert.equal(fold.visibleLines('left').length, leftLines.length);
  assert.equal(fold.visibleLines('right').length, rightLines.length);

  fold.foldAll(undefined, 0);
  assert.equal(fold.isCollapsed('left', 1), true);
  assert.equal(fold.isCollapsed('left', 6), true);
  assert.equal(fold.isCollapsed('left', 7), false); // nested depth 1 skipped by maxDepth=0

  // Python indent folding
  const pyLines = [
    'def alpha():',
    '    x = 1',
    '    if x:',
    '        return x',
    '',
    'def beta():',
    '    return 2',
  ];
  const pyRegions = foldMod.computeFoldRegions(pyLines, 'python');
  assert.ok(pyRegions.some((r) => r.startLine === 1 && r.endLine === 4 && r.kind === 'function'));
  assert.ok(pyRegions.some((r) => r.startLine === 6 && r.endLine === 7 && r.kind === 'function'));
});

test('useEditorMacros: record, save/load, replay, early-stop & built-in text actions', async () => {
  const storage = createMemoryStorage();
  const macros = macrosMod.useEditorMacros({ storage });

  // Verify all 9 built-in action types exist
  assert.deepEqual([...macrosMod.BUILTIN_MACRO_ACTION_TYPES], [
    'nextDiff',
    'prevDiff',
    'copyLeftToRight',
    'copyRightToLeft',
    'toggleBookmark',
    'replaceRegex',
    'trimTrailing',
    'sortLines',
    'transformLine',
  ]);

  macros.startRecording();
  assert.equal(macros.isRecording.value, true);
  assert.equal(macros.recordStep({ type: 'nextDiff' }), true);
  assert.equal(macros.recordStep({ type: 'copyLeftToRight' }), true);
  assert.equal(macros.recordStep({ type: 'toggleBookmark', side: 'right', line: 10 }), true);
  assert.equal(macros.recordStep({ type: 'trimTrailing' }), true);

  const saved = macros.stopRecording('Sync & Bookmark');
  assert.ok(saved);
  assert.equal(saved.steps.length, 4);
  assert.equal(macros.isRecording.value, false);

  // Persistence round-trip into new instance
  const reloaded = macrosMod.useEditorMacros({ storage });
  assert.equal(reloaded.macros.value.length, 1);
  assert.equal(reloaded.getMacro('Sync & Bookmark')?.steps.length, 4);

  // Playback with repeat=2
  const trace = [];
  const res = await reloaded.playMacro(
    'Sync & Bookmark',
    (step) => {
      trace.push(step.type);
    },
    2,
  );
  assert.equal(res.executedSteps, 8);
  assert.equal(res.stoppedEarly, false);
  assert.equal(trace.length, 8);

  // Early stop when executor returns false
  const early = await reloaded.playMacro('Sync & Bookmark', (_step, idx) => idx < 1);
  assert.equal(early.executedSteps, 2);
  assert.equal(early.stoppedEarly, true);

  // Built-in pure text steps
  assert.equal(
    macrosMod.applyBuiltinTextMacroStep('foo   \nbar\t \n', { type: 'trimTrailing' }),
    'foo\nbar\n',
  );
  assert.equal(
    macrosMod.applyBuiltinTextMacroStep('c\na\nb\na', { type: 'sortLines', unique: true }),
    'a\nb\nc',
  );
  assert.equal(
    macrosMod.applyBuiltinTextMacroStep('v1 = 10\nv2 = 20', {
      type: 'replaceRegex',
      pattern: 'v(\\d+)',
      replacement: 'var_$1',
      flags: 'g',
    }),
    'var_1 = 10\nvar_2 = 20',
  );
  assert.equal(
    macrosMod.applyBuiltinTextMacroStep('hello\nworld', {
      type: 'transformLine',
      line: 2,
      transform: 'uppercase',
    }),
    'hello\nWORLD',
  );
  // Unsafe ReDoS pattern rejected
  assert.throws(() =>
    macrosMod.applyBuiltinTextMacroStep('aaaa', {
      type: 'replaceRegex',
      pattern: '(a+)+$',
      replacement: 'x',
    }),
  );

  assert.equal(reloaded.renameMacro('Sync & Bookmark', 'Sync Routine'), true);
  assert.equal(reloaded.deleteMacro('Sync Routine'), true);
  assert.equal(reloaded.macros.value.length, 0);
});

test('useMultiCursor: Ctrl+D selectNextOccurrence, Alt+Click addCursorAt, single-transaction edit/insert & undo/redo', () => {
  const sample = 'const foo = 1;\nconst bar = foo + 2;\nreturn foo;';

  // Collapsed caret inside first "foo" expands to full word first
  const step1 = multiCursorMod.selectNextOccurrence(sample, { start: 7, end: 7 });
  assert.deepEqual(step1, [{ start: 6, end: 9 }]);

  // Next Ctrl+D adds second "foo"
  const step2 = multiCursorMod.selectNextOccurrence(sample, step1);
  assert.equal(step2.length, 2);
  assert.equal(sample.slice(step2[1].start, step2[1].end), 'foo');

  // Next Ctrl+D adds third "foo"
  const step3 = multiCursorMod.selectNextOccurrence(sample, step2);
  assert.equal(step3.length, 3);

  // Fourth Ctrl+D is a no-op since all occurrences are selected
  const step4 = multiCursorMod.selectNextOccurrence(sample, step3);
  assert.deepEqual(step4, step3);

  // Deterministic edit across unsorted/overlapping ranges -> single transaction
  const edited = multiCursorMod.applyMultiCursorEdit(
    sample,
    [step3[2], step3[0], step3[1]],
    'total',
  );
  assert.equal(edited.text, 'const total = 1;\nconst bar = total + 2;\nreturn total;');
  assert.equal(edited.ranges.length, 3);
  for (const r of edited.ranges) {
    assert.equal(edited.text.slice(r.start, r.end), 'total');
  }

  // Alt+Click line/col placement & insert
  const linesText = 'alpha\nbeta\ngamma';
  let cursors = [{ start: 0, end: 0 }];
  cursors = multiCursorMod.addCursorAt(linesText, cursors, 2, 1);
  cursors = multiCursorMod.addCursorAt(linesText, cursors, 3, 1);
  assert.equal(cursors.length, 3);
  const inserted = multiCursorMod.applyMultiCursorInsert(linesText, cursors, '- ');
  assert.equal(inserted.text, '- alpha\n- beta\n- gamma');
  // Every cursor collapses right after its inserted "- "
  assert.deepEqual(inserted.ranges, [
    { start: 2, end: 2 },
    { start: 10, end: 10 },
    { start: 17, end: 17 },
  ]);

  // Composable undo/redo reverts multi-cursor edit atomically in one step
  const mc = multiCursorMod.useMultiCursor(sample);
  mc.setPrimarySelection(6, 9);
  mc.selectAllOccurrences();
  assert.equal(mc.cursorCount.value, 3);
  assert.equal(mc.isMultiCursor.value, true);
  mc.applyEdit('count');
  assert.equal(mc.text.value, 'const count = 1;\nconst bar = count + 2;\nreturn count;');
  assert.equal(mc.canUndo.value, true);

  mc.undo();
  assert.equal(mc.text.value, sample);
  assert.equal(mc.canRedo.value, true);

  mc.redo();
  assert.equal(mc.text.value, 'const count = 1;\nconst bar = count + 2;\nreturn count;');
});

// =========================================================================
// 3. Modularized webEngine.ts Barrel Backward-Compatibility Check
// =========================================================================

test('webEngine modular barrel preserves every public export', () => {
  const expectedExports = [
    'detectLanguage',
    'isHarmonyCancelError',
    'getHarmonyBridge',
    'getWebDemoPaths',
    'FOLDER_DETAIL_UNREADABLE',
    'readRawBytesWeb',
    'writeRawBytesWeb',
    'copyPathWeb',
    'deletePathWeb',
    'renamePathWeb',
    'createDirPathWeb',
    'touchPathWeb',
    'isProbablyBinary',
    'decodeTextWithEncoding',
    'readTextFileWeb',
    'saveTextFileWeb',
    'diffTextsWeb',
    'mergeThreeWayWeb',
    'compareFoldersWeb',
    'planFolderSyncWeb',
    'executeFolderSyncWeb',
    'compareFoldersThreeWayWeb',
    'executeFolderMergeWeb',
    'compareTableTextsWeb',
    'compareTableFilesWeb',
    'exportTableDiffHtmlWeb',
    'saveTableCellEditsWeb',
    'scanHexDiffWeb',
    'readHexPageWeb',
    'readHexSliceWeb',
    'findHexPatternWeb',
    'patchHexFileWeb',
    'compareImagesWeb',
    'compareImageMetadataWeb',
    'loadStoreWeb',
    'saveStoreWeb',
    'exportUnifiedPatchWeb',
    'exportTextHtmlWeb',
    'detectSessionKindWeb',
    'downloadOrSaveReportWeb',
    'formatStructuredTextWeb',
    'exportFolderDiffCsvWeb',
    'StreamingSha256',
    'findDuplicateFilesWeb',
    'inspectGitRepoWeb',
    'compareGitRefsWeb',
    'compareGitCommitWeb',
    'getGitFileHistoryWeb',
    'getGitFileBlameWeb',
    'readGitConflictStagesWeb',
    'readGitFileContentWeb',
    'checkoutGitFileWeb',
    'exportGitDiffPatchWeb',
    'exportGitDiffHtmlWeb',
    'configureGitExternalToolWeb',
    'findGitMergeBaseWeb',
    'compareGitRefsMergeBaseWeb',
    'searchGitCommitsWeb',
    'getGitStatusEntriesWeb',
    'stageGitFileWeb',
    'unstageGitFileWeb',
  ];

  for (const key of expectedExports) {
    assert.ok(key in webEngine, `Missing webEngine export: ${key}`);
  }
});

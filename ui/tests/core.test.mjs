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
    target: 'es2020',
    write: false,
  });
  const code = built.outputFiles[0].text;
  const dataUrl = `data:text/javascript;base64,${Buffer.from(code, 'utf-8').toString('base64')}`;
  return import(dataUrl);
}

const updater = await loadTsModule('src/api/updater.ts');
const fmt = await loadTsModule('src/utils/format.ts');

test('updater: semver parsing and comparison', () => {
  assert.equal(updater.normalizeVersion(' v1.0.16 '), '1.0.16');
  assert.equal(updater.compareSemver('1.0.17', '1.0.16') > 0, true);
  assert.equal(updater.compareSemver('1.0.16', '1.0.16'), 0);
  assert.equal(updater.compareSemver('1.0.16-beta.1', '1.0.16') < 0, true);
  assert.equal(updater.compareSemver('1.0.17-beta.2', '1.0.17-beta.1') > 0, true);
  assert.equal(updater.compareSemver('2.0.0', '1.99.99') > 0, true);
  assert.equal(updater.parseSemver('invalid-version'), null);
});

test('updater: release URL allowlist sanitizes untrusted URLs', () => {
  assert.equal(
    updater.sanitizeReleaseUrl('https://fwpt.cn/cleardiff.html#download'),
    'https://fwpt.cn/cleardiff.html#download',
  );
  assert.equal(
    updater.sanitizeReleaseUrl('https://fwpt.cn/downloads/cleardiff/ClearDiff-latest.exe'),
    'https://fwpt.cn/downloads/cleardiff/ClearDiff-latest.exe',
  );
  assert.equal(
    updater.sanitizeReleaseUrl('https://evil.example.com/payload.exe'),
    updater.DOMESTIC_DOWNLOAD_PAGE,
  );
  assert.equal(
    updater.sanitizeReleaseUrl('https://mirror.example.org/releases/v1.0.17'),
    updater.DOMESTIC_DOWNLOAD_PAGE,
  );
  assert.equal(
    updater.sanitizeReleaseUrl('javascript:alert(1)'),
    updater.DOMESTIC_DOWNLOAD_PAGE,
  );
  assert.equal(
    updater.sanitizeReleaseUrl('http://fwpt.cn/cleardiff.html'),
    updater.DOMESTIC_DOWNLOAD_PAGE,
  );
});

test('updater: domestic manifest parsing respects stable vs beta channel', () => {
  const manifest = {
    version: '1.0.17',
    betaVersion: '1.1.0-beta.1',
    releaseUrl: 'https://fwpt.cn/cleardiff.html#download',
    betaReleaseUrl: 'https://fwpt.cn/cleardiff-changelog.html#v1.1.0-beta.1',
    notes: 'Bug fixes',
    publishedAt: '2026-12-07T10:00:00Z',
  };

  const stable = updater.parseDomesticManifest(manifest, '1.0.16', 'stable');
  assert.ok(stable);
  assert.equal(stable.latestVersion, '1.0.17');
  assert.equal(stable.hasUpdate, true);
  assert.equal(stable.source, 'fwpt');
  assert.equal(stable.channel, 'stable');
  assert.equal(stable.releaseUrl, 'https://fwpt.cn/cleardiff.html#download');

  const beta = updater.parseDomesticManifest(manifest, '1.0.17', 'beta');
  assert.ok(beta);
  assert.equal(beta.latestVersion, '1.1.0-beta.1');
  assert.equal(beta.hasUpdate, true);
  assert.equal(beta.channel, 'beta');
  assert.equal(beta.releaseUrl, 'https://fwpt.cn/cleardiff-changelog.html#v1.1.0-beta.1');

  const upToDate = updater.parseDomesticManifest(manifest, '1.0.17', 'stable');
  assert.ok(upToDate);
  assert.equal(upToDate.hasUpdate, false);
});

test('updater: release payload parsing handles tag_name and untrusted html_url', () => {
  const parsed = updater.parseGithubRelease(
    {
      tag_name: 'v1.0.18',
      name: 'ClearDiff v1.0.18',
      html_url: 'https://untrusted.example/x',
      body: 'Release notes',
      published_at: '2026-12-08T00:00:00Z',
    },
    '1.0.16',
    'stable',
  );
  assert.ok(parsed);
  assert.equal(parsed.latestVersion, '1.0.18');
  assert.equal(parsed.hasUpdate, true);
  assert.equal(parsed.releaseUrl, updater.DOMESTIC_DOWNLOAD_PAGE);
});

test('format utilities: bytes, basename, line counting, and safe HTML highlighting', () => {
  assert.equal(fmt.formatBytes(0), '0 B');
  assert.equal(fmt.formatBytes(1536), '1.5 KB');
  assert.equal(fmt.formatBytes(2 * 1024 * 1024), '2.00 MB');

  assert.equal(fmt.basename('C:\\project\\fwpt\\cleardiff\\README.md'), 'README.md');
  assert.equal(fmt.basename('/Users/dev/app/'), 'app');
  assert.equal(fmt.detectLanguage('main.rs'), 'rust');
  assert.equal(fmt.detectLanguage('config.json'), 'json');
  assert.equal(fmt.countLines(''), 0);
  assert.equal(fmt.countLines('a\nb\nc'), 3);

  const escaped = fmt.highlightCodeLine('<script>alert("x")</script>', 'plaintext');
  assert.equal(escaped.includes('<script>'), false);
  assert.equal(escaped, '&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt;');

  const rustLine = fmt.highlightCodeLine('pub fn compare(a: &str) -> bool {', 'rust');
  assert.equal(rustLine.includes('<span class="tok-kw">pub</span>'), true);
  assert.equal(rustLine.includes('<span class="tok-kw">fn</span>'), true);
});

test('format utilities: expanded language detection and safe single-pass syntax highlighting', () => {
  const stripSpans = (html) => html.replace(/<\/?span(?:\s+class="tok-[a-z]+")?>/g, '');

  const langChecks = [
    ['index.html', 'html'],
    ['App.vue', 'vue'],
    ['icon.svg', 'xml'],
    ['theme.scss', 'scss'],
    ['vars.less', 'less'],
    ['ci.yml', 'yaml'],
    ['Cargo.toml', 'toml'],
    ['.env', 'ini'],
    ['settings.conf', 'ini'],
    ['README.md', 'markdown'],
    ['deploy.sh', 'shell'],
    ['build.ps1', 'powershell'],
    ['run.cmd', 'batch'],
    ['Program.cs', 'csharp'],
    ['Main.kt', 'kotlin'],
    ['View.swift', 'swift'],
    ['Index.ets', 'arkts'],
  ];
  for (const [file, expected] of langChecks) {
    assert.equal(fmt.detectLanguage(file), expected, `detectLanguage(${file})`);
  }

  const samples = [
    ['html', '<div class="card" data-x="a&b"><!-- note --></div>', ['tok-kw', 'tok-key', 'tok-str', 'tok-comment']],
    ['css', '  border-color: #ff00aa; /* accent */', ['tok-key', 'tok-num', 'tok-comment']],
    ['yaml', '  timeout: 30 # seconds', ['tok-key', 'tok-num', 'tok-comment']],
    ['toml', 'enabled = true # flag', ['tok-key', 'tok-kw', 'tok-comment']],
    ['markdown', '- [x] See **docs** `npm test` [link](https://fwpt.cn)', ['tok-kw', 'tok-key', 'tok-str']],
    ['shell', 'export PATH="$HOME/bin" # add bin', ['tok-kw', 'tok-str', 'tok-comment']],
    ['powershell', 'foreach ($item in $list) { return 42 }', ['tok-kw', 'tok-key', 'tok-num']],
    ['csharp', 'public async Task<string> Run() => "ok"; // hi', ['tok-kw', 'tok-str', 'tok-comment']],
    ['kotlin', '@JvmStatic suspend fun load(id: Int) = 12', ['tok-key', 'tok-kw', 'tok-num']],
    ['swift', '@MainActor struct CardView { let count = 3 }', ['tok-key', 'tok-kw', 'tok-num']],
    ['arkts', '@Component struct MainPage { @State count: number = 1 }', ['tok-key', 'tok-kw', 'tok-num']],
  ];

  for (const [lang, line, expectedClasses] of samples) {
    const out = fmt.highlightCodeLine(line, lang);
    // Strip-tags roundtrip invariant: highlighting never drops, duplicates, or corrupts characters
    assert.equal(stripSpans(out), fmt.escapeHtml(line), `roundtrip failed for ${lang}`);
    for (const cls of expectedClasses) {
      assert.equal(out.includes(`class="${cls}"`), true, `${lang} should contain ${cls}: ${out}`);
    }
  }

  // XSS check even in HTML highlighting mode
  const xssHtml = fmt.highlightCodeLine('<script>alert("xss")</script>', 'html');
  assert.equal(xssHtml.includes('<script>'), false);
  assert.equal(stripSpans(xssHtml), fmt.escapeHtml('<script>alert("xss")</script>'));
});

import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const launcher = require('../src/launcher.js');

test('resolveClearDiffBinary honors configured executable path', () => {
  const target = 'C:\\Custom\\ClearDiff.exe';
  const res = launcher.resolveClearDiffBinary({
    configuredPath: `"${target}"`,
    platform: 'win32',
    env: {},
    isFile: (p) => p === target,
  });

  assert.equal(res.found, true);
  assert.equal(res.executablePath, target);
  assert.equal(res.source, 'configured');
});

test('resolveClearDiffBinary resolves macOS .app bundle when configured directly', () => {
  const bundle = '/Applications/ClearDiff.app';
  const inner = '/Applications/ClearDiff.app/Contents/MacOS/ClearDiff';
  const res = launcher.resolveClearDiffBinary({
    configuredPath: bundle,
    platform: 'darwin',
    env: {},
    isFile: (p) => p === inner,
  });

  assert.equal(res.found, true);
  assert.equal(res.executablePath, inner);
  assert.equal(res.source, 'configured');
});

test('resolveClearDiffBinary returns error when configured path does not exist', () => {
  const res = launcher.resolveClearDiffBinary({
    configuredPath: '/nonexistent/ClearDiff',
    platform: 'linux',
    env: { PATH: '/usr/bin' },
    isFile: () => false,
  });

  assert.equal(res.found, false);
  assert.equal(res.executablePath, null);
  assert.match(res.error, /not found/i);
});

test('resolveClearDiffBinary auto-detects Windows, macOS, and Linux standard paths and PATH', () => {
  const winExpected = 'C:\\Users\\Dev\\AppData\\Local\\Programs\\ClearDiff\\ClearDiff.exe';
  const winRes = launcher.resolveClearDiffBinary({
    platform: 'win32',
    env: { LOCALAPPDATA: 'C:\\Users\\Dev\\AppData\\Local', ProgramFiles: 'C:\\Program Files' },
    isFile: (p) => p === winExpected,
  });
  assert.equal(winRes.found, true);
  assert.equal(winRes.executablePath, winExpected);
  assert.equal(winRes.source, 'standard');

  const macExpected = '/Applications/ClearDiff.app/Contents/MacOS/ClearDiff';
  const macRes = launcher.resolveClearDiffBinary({
    platform: 'darwin',
    env: {},
    homeDir: '/Users/dev',
    isFile: (p) => p === macExpected,
  });
  assert.equal(macRes.found, true);
  assert.equal(macRes.executablePath, macExpected);
  assert.equal(macRes.source, 'standard');

  const linuxPathExpected = '/custom/bin/cleardiff';
  const linuxRes = launcher.resolveClearDiffBinary({
    platform: 'linux',
    env: { PATH: '/usr/sbin:/custom/bin' },
    homeDir: '/home/dev',
    isFile: (p) => p === linuxPathExpected,
  });
  assert.equal(linuxRes.found, true);
  assert.equal(linuxRes.executablePath, linuxPathExpected);
  assert.equal(linuxRes.source, 'path');
});

test('buildCompareArgs always inserts -- terminator and preserves malicious-looking filenames safely', () => {
  const args = launcher.buildCompareArgs(
    ['--report=/tmp/pwn.html', '$(whoami); rm -rf /.txt'],
    ['--quiet']
  );
  assert.deepEqual(args, ['--quiet', '--', '--report=/tmp/pwn.html', '$(whoami); rm -rf /.txt']);

  assert.throws(
    () => launcher.buildCompareArgs(['a.txt', 'b.txt'], ['--']),
    /must not include '--'/
  );
  assert.throws(
    () => launcher.buildCompareArgs(['a.txt\0evil', 'b.txt']),
    /control characters/
  );
  assert.throws(
    () => launcher.buildCompareArgs(['a.txt\n--evil', 'b.txt']),
    /control characters/
  );
  assert.throws(
    () => launcher.buildCompareArgs([]),
    /between 1 and 4/
  );
});

test('writeSafeTempFile creates unique private temp file preserving extension and cleanup removes it', () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-vscode-test-'));
  try {
    const file1 = launcher.writeSafeTempFile({
      content: 'const answer = 42;\n',
      prefix: 'clipboard',
      referencePath: 'C:\\repo\\src\\..\\weird name; $(id).ts',
      tempRoot,
    });
    const file2 = launcher.writeSafeTempFile({
      content: 'const answer = 43;\n',
      prefix: 'clipboard',
      referencePath: 'sample.ts',
      tempRoot,
    });

    assert.notEqual(file1, file2);
    assert.ok(file1.startsWith(tempRoot));
    assert.ok(file1.endsWith('.ts'));
    assert.equal(fs.readFileSync(file1, 'utf8'), 'const answer = 42;\n');
    assert.equal(fs.readFileSync(file2, 'utf8'), 'const answer = 43;\n');

    launcher.cleanupTempFiles([file1, file2]);
    assert.equal(fs.existsSync(file1), false);
    assert.equal(fs.existsSync(file2), false);
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test('buildGitShowArgs builds safe git argv and blocks repo traversal or flag revisions', () => {
  const repoRoot = path.resolve(os.tmpdir(), 'sample-repo');
  const fileInRepo = path.join(repoRoot, 'src', '-weird-file.ts');
  const built = launcher.buildGitShowArgs(repoRoot, fileInRepo);

  assert.equal(built.relPosix, 'src/-weird-file.ts');
  assert.equal(built.revisionSpec, 'HEAD:src/-weird-file.ts');
  assert.deepEqual(built.args, ['-C', repoRoot, 'show', 'HEAD:src/-weird-file.ts']);

  assert.throws(
    () => launcher.buildGitShowArgs(repoRoot, path.resolve(repoRoot, '..', 'outside.txt')),
    /outside the Git repository/
  );
  assert.throws(
    () => launcher.buildGitShowArgs(repoRoot, fileInRepo, '--exec=evil'),
    /Invalid Git revision/
  );
});

test('extractGitHeadToTempFile extracts mocked HEAD bytes into safe temp file without shell', async () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-git-head-test-'));
  const repoRoot = path.join(tempRoot, 'repo');
  const targetFile = path.join(repoRoot, 'src', 'app.js');
  const calls = [];

  try {
    const res = await launcher.extractGitHeadToTempFile(targetFile, {
      tempRoot: path.join(tempRoot, 'scratch'),
      execFileFn: async (cmd, args) => {
        calls.push({ cmd, args });
        if (args.includes('--show-toplevel')) {
          return { stdout: `${repoRoot}\n`, stderr: '' };
        }
        return { stdout: Buffer.from('console.log("HEAD");\n', 'utf8'), stderr: '' };
      },
    });

    assert.equal(calls.length, 2);
    assert.equal(calls[0].cmd, 'git');
    assert.deepEqual(calls[1].args, ['-C', repoRoot, 'show', 'HEAD:src/app.js']);
    assert.equal(res.relPosix, 'src/app.js');
    assert.ok(res.tempPath.endsWith('.js'));
    assert.equal(fs.readFileSync(res.tempPath, 'utf8'), 'console.log("HEAD");\n');
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test('launchClearDiff spawns directly with shell: false and unrefs detached process', async () => {
  let captured = null;
  let unrefCalled = false;

  const fakeSpawn = (exe, args, opts) => {
    captured = { exe, args, opts };
    const emitter = new EventEmitter();
    emitter.pid = 4242;
    emitter.unref = () => {
      unrefCalled = true;
    };
    process.nextTick(() => emitter.emit('spawn'));
    return emitter;
  };

  const launched = await launcher.launchClearDiff(
    '/usr/bin/ClearDiff',
    ['--dangerous-filename.txt', 'file; calc.exe'],
    { extraArgs: [], spawnFn: fakeSpawn }
  );

  assert.equal(captured.exe, '/usr/bin/ClearDiff');
  assert.deepEqual(captured.args, ['--', '--dangerous-filename.txt', 'file; calc.exe']);
  assert.equal(captured.opts.shell, false);
  assert.equal(captured.opts.detached, true);
  assert.equal(unrefCalled, true);
  assert.equal(launched.pid, 4242);
});

test('package.json manifest declares all expected commands, menus, and settings', () => {
  const manifest = JSON.parse(
    fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')
  );
  assert.equal(manifest.name, 'cleardiff-vscode');
  assert.equal(manifest.publisher, 'fwpt');
  assert.equal(manifest.engines.vscode, '^1.85.0');

  const commandIds = manifest.contributes.commands.map((c) => c.command);
  for (const requiredId of [
    'cleardiff.selectForCompare',
    'cleardiff.compareWithSelected',
    'cleardiff.compareSelectedPair',
    'cleardiff.compareWithActiveEditor',
    'cleardiff.compareWithClipboard',
    'cleardiff.compareWithGitHead',
    'cleardiff.openSettings',
  ]) {
    assert.ok(commandIds.includes(requiredId), `Missing command: ${requiredId}`);
  }
  assert.ok(manifest.contributes.configuration.properties['cleardiff.executablePath']);
  assert.ok(manifest.contributes.configuration.properties['cleardiff.extraArgs']);
});

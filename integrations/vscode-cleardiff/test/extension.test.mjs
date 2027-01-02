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
    'cleardiff.mergeConflict3Way',
    'cleardiff.openSettings',
  ]) {
    assert.ok(commandIds.includes(requiredId), `Missing command: ${requiredId}`);
  }
  assert.ok(manifest.activationEvents.includes('onCommand:cleardiff.mergeConflict3Way'));
  assert.ok(manifest.contributes.configuration.properties['cleardiff.executablePath']);
  assert.ok(manifest.contributes.configuration.properties['cleardiff.extraArgs']);
});

test('buildGitStageShowArgs validates stage numbers and repo confinement', () => {
  const repoRoot = path.resolve(os.tmpdir(), 'conflict-repo');
  const conflictedFile = path.join(repoRoot, 'src', 'merge.ts');

  const s1 = launcher.buildGitStageShowArgs(repoRoot, conflictedFile, 1);
  const s2 = launcher.buildGitStageShowArgs(repoRoot, conflictedFile, 2);
  const s3 = launcher.buildGitStageShowArgs(repoRoot, conflictedFile, 3);
  assert.deepEqual(s1.args, ['-C', repoRoot, 'show', ':1:src/merge.ts']);
  assert.deepEqual(s2.args, ['-C', repoRoot, 'show', ':2:src/merge.ts']);
  assert.deepEqual(s3.args, ['-C', repoRoot, 'show', ':3:src/merge.ts']);

  assert.throws(
    () => launcher.buildGitStageShowArgs(repoRoot, conflictedFile, 0),
    /Invalid Git conflict stage/
  );
  assert.throws(
    () => launcher.buildGitStageShowArgs(repoRoot, conflictedFile, 4),
    /Invalid Git conflict stage/
  );
  assert.throws(
    () => launcher.buildGitStageShowArgs(repoRoot, path.resolve(repoRoot, '..', 'escape.ts'), 2),
    /outside the Git repository/
  );
});

test('extractGitConflictStagesToTempFiles extracts :1: Base, :2: Ours, :3: Theirs and builds 4-arg 3-way merge argv', async () => {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'cleardiff-merge3way-test-'));
  const repoRoot = path.join(tempRoot, 'repo');
  const targetFile = path.join(repoRoot, 'src', 'conflict.ts');
  const calls = [];

  try {
    const extracted = await launcher.extractGitConflictStagesToTempFiles(targetFile, {
      tempRoot: path.join(tempRoot, 'scratch'),
      execFileFn: async (cmd, args) => {
        calls.push({ cmd, args });
        if (args.includes('--show-toplevel')) {
          return { stdout: `${repoRoot}\n`, stderr: '' };
        }
        if (args.includes('ls-files')) {
          return {
            stdout: [
              '100644 1111111111111111111111111111111111111111 1\tsrc/conflict.ts',
              '100644 2222222222222222222222222222222222222222 2\tsrc/conflict.ts',
              '100644 3333333333333333333333333333333333333333 3\tsrc/conflict.ts',
            ].join('\n'),
            stderr: '',
          };
        }
        const spec = args[args.length - 1];
        if (spec === ':1:src/conflict.ts') {
          return { stdout: Buffer.from('base content\n', 'utf8'), stderr: '' };
        }
        if (spec === ':2:src/conflict.ts') {
          return { stdout: Buffer.from('ours content\n', 'utf8'), stderr: '' };
        }
        if (spec === ':3:src/conflict.ts') {
          return { stdout: Buffer.from('theirs content\n', 'utf8'), stderr: '' };
        }
        throw new Error(`unexpected git call: ${args.join(' ')}`);
      },
    });

    assert.equal(calls.length, 5);
    assert.ok(calls.every((c) => c.cmd === 'git'));
    assert.deepEqual(extracted.stagesPresent, [1, 2, 3]);
    assert.equal(extracted.outputPath, path.resolve(targetFile));
    assert.equal(fs.readFileSync(extracted.basePath, 'utf8'), 'base content\n');
    assert.equal(fs.readFileSync(extracted.oursPath, 'utf8'), 'ours content\n');
    assert.equal(fs.readFileSync(extracted.theirsPath, 'utf8'), 'theirs content\n');
    assert.ok(extracted.oursPath.endsWith('.ts'));

    const mergeArgs = launcher.buildThreeWayMergeArgs(
      extracted.oursPath,
      extracted.theirsPath,
      extracted.basePath,
      extracted.outputPath
    );
    assert.deepEqual(mergeArgs, [
      '--',
      extracted.oursPath,
      extracted.theirsPath,
      extracted.basePath,
      path.resolve(targetFile),
    ]);

    launcher.cleanupTempFiles(extracted.tempFiles);
    for (const p of extracted.tempFiles) {
      assert.equal(fs.existsSync(p), false);
    }

    // Add/add conflict (no :1: Base stage) succeeds cleanly with empty base temp file
    const addAdd = await launcher.extractGitConflictStagesToTempFiles(targetFile, {
      tempRoot: path.join(tempRoot, 'scratch'),
      execFileFn: async (_cmd, args) => {
        if (args.includes('--show-toplevel')) {
          return { stdout: `${repoRoot}\n`, stderr: '' };
        }
        if (args.includes('ls-files')) {
          return {
            stdout: [
              '100644 2222222222222222222222222222222222222222 2\tsrc/conflict.ts',
              '100644 3333333333333333333333333333333333333333 3\tsrc/conflict.ts',
            ].join('\n'),
            stderr: '',
          };
        }
        const spec = args[args.length - 1];
        if (spec === ':2:src/conflict.ts') {
          return { stdout: Buffer.from('ours added\n', 'utf8'), stderr: '' };
        }
        if (spec === ':3:src/conflict.ts') {
          return { stdout: Buffer.from('theirs added\n', 'utf8'), stderr: '' };
        }
        throw new Error(`unexpected stage call: ${spec}`);
      },
    });
    assert.deepEqual(addAdd.stagesPresent, [2, 3]);
    assert.equal(fs.readFileSync(addAdd.basePath, 'utf8'), '');
    assert.equal(fs.readFileSync(addAdd.oursPath, 'utf8'), 'ours added\n');
    assert.equal(fs.readFileSync(addAdd.theirsPath, 'utf8'), 'theirs added\n');

    // Non-conflicted file throws clear error
    await assert.rejects(
      () =>
        launcher.extractGitConflictStagesToTempFiles(targetFile, {
          tempRoot: path.join(tempRoot, 'scratch'),
          execFileFn: async (_cmd, args) => {
            if (args.includes('--show-toplevel')) {
              return { stdout: `${repoRoot}\n`, stderr: '' };
            }
            return { stdout: '', stderr: '' };
          },
        }),
      /no active Git merge conflict stages/i
    );
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

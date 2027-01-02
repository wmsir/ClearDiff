'use strict';

const cp = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const CONTROL_CHAR_RE = /[\u0000-\u001F\u007F]/;

/**
 * Validates that a filesystem path argument is a non-empty string without
 * NUL bytes or ASCII control characters.
 *
 * @param {unknown} rawPath
 * @param {string} [label]
 * @returns {string}
 */
function validatePathInput(rawPath, label = 'Path') {
  if (typeof rawPath !== 'string') {
    throw new TypeError(`${label} must be a string.`);
  }
  const trimmed = rawPath.trim();
  if (!trimmed) {
    throw new Error(`${label} cannot be empty.`);
  }
  if (CONTROL_CHAR_RE.test(trimmed)) {
    throw new Error(`${label} contains illegal control characters.`);
  }
  return trimmed;
}

/**
 * Expands a leading `~` or `~/` path segment against `homeDir`.
 *
 * @param {string} rawPath
 * @param {string} [homeDir]
 * @returns {string}
 */
function expandHomeDir(rawPath, homeDir = os.homedir()) {
  if (rawPath === '~') {
    return homeDir;
  }
  if (rawPath.startsWith('~/') || rawPath.startsWith('~\\')) {
    return path.join(homeDir, rawPath.slice(2));
  }
  return rawPath;
}

/**
 * Validates optional extra arguments passed before `--`.
 * Rejects control characters and the `--` option terminator itself so target
 * paths always stay isolated behind the extension-managed `--`.
 *
 * @param {unknown} extraArgs
 * @returns {string[]}
 */
function validateExtraArgs(extraArgs) {
  if (extraArgs === undefined || extraArgs === null) {
    return [];
  }
  if (!Array.isArray(extraArgs)) {
    throw new TypeError('cleardiff.extraArgs must be an array of strings.');
  }
  const out = [];
  for (const item of extraArgs) {
    if (typeof item !== 'string') {
      throw new TypeError('Every entry in cleardiff.extraArgs must be a string.');
    }
    const trimmed = item.trim();
    if (!trimmed) {
      continue;
    }
    if (CONTROL_CHAR_RE.test(trimmed)) {
      throw new Error('cleardiff.extraArgs contains illegal control characters.');
    }
    if (trimmed === '--') {
      throw new Error("cleardiff.extraArgs must not include '--'; it is added automatically.");
    }
    out.push(trimmed);
  }
  return out;
}

/**
 * Returns standard installation paths for ClearDiff on the given platform.
 *
 * @param {NodeJS.Platform} [platform]
 * @param {NodeJS.ProcessEnv} [env]
 * @param {string} [homeDir]
 * @returns {string[]}
 */
function getCandidateBinaryPaths(
  platform = process.platform,
  env = process.env,
  homeDir = os.homedir()
) {
  const pathApi = platform === 'win32' ? path.win32 : path.posix;

  if (platform === 'win32') {
    const candidates = [];
    const localAppData = env.LOCALAPPDATA || '';
    const programFiles = env.ProgramFiles || env.PROGRAMFILES || 'C:\\Program Files';
    const programFilesX86 = env['ProgramFiles(x86)'] || env.PROGRAMFILES_X86 || '';
    if (localAppData) {
      candidates.push(pathApi.join(localAppData, 'Programs', 'ClearDiff', 'ClearDiff.exe'));
      candidates.push(pathApi.join(localAppData, 'ClearDiff', 'ClearDiff.exe'));
    }
    candidates.push(pathApi.join(programFiles, 'ClearDiff', 'ClearDiff.exe'));
    if (programFilesX86) {
      candidates.push(pathApi.join(programFilesX86, 'ClearDiff', 'ClearDiff.exe'));
    }
    return candidates;
  }

  if (platform === 'darwin') {
    const candidates = [
      '/Applications/ClearDiff.app/Contents/MacOS/ClearDiff',
      '/usr/local/bin/cleardiff',
      '/opt/homebrew/bin/cleardiff',
    ];
    if (homeDir) {
      candidates.splice(
        1,
        0,
        pathApi.join(homeDir, 'Applications', 'ClearDiff.app', 'Contents', 'MacOS', 'ClearDiff')
      );
    }
    return candidates;
  }

  const candidates = [
    '/usr/bin/ClearDiff',
    '/usr/bin/cleardiff',
    '/usr/local/bin/ClearDiff',
    '/usr/local/bin/cleardiff',
    '/opt/apps/cn.fwpt.cleardiff/files/bin/ClearDiff',
  ];
  if (homeDir) {
    candidates.push(pathApi.join(homeDir, '.local', 'bin', 'ClearDiff'));
    candidates.push(pathApi.join(homeDir, '.local', 'bin', 'cleardiff'));
  }
  return candidates;
}

/**
 * Default file existence check that requires an actual file (not a directory).
 *
 * @param {string} targetPath
 * @returns {boolean}
 */
function isRegularFile(targetPath) {
  try {
    return fs.statSync(targetPath).isFile();
  } catch {
    return false;
  }
}

/**
 * Resolves the ClearDiff binary path from explicit configuration, standard OS
 * install directories, or `PATH`.
 *
 * @param {{
 *   configuredPath?: string,
 *   platform?: NodeJS.Platform,
 *   env?: NodeJS.ProcessEnv,
 *   homeDir?: string,
 *   isFile?: (p: string) => boolean,
 * }} [options]
 * @returns {{
 *   found: boolean,
 *   executablePath: string | null,
 *   source: 'configured' | 'standard' | 'path' | null,
 *   searched: string[],
 *   error?: string,
 * }}
 */
function resolveClearDiffBinary(options = {}) {
  const platform = options.platform || process.platform;
  const env = options.env || process.env;
  const homeDir = options.homeDir !== undefined ? options.homeDir : os.homedir();
  const isFile = options.isFile || isRegularFile;
  const pathApi = platform === 'win32' ? path.win32 : path.posix;
  const searched = [];

  const rawConfigured = typeof options.configuredPath === 'string'
    ? options.configuredPath.trim().replace(/^"+|"+$/g, '')
    : '';

  if (rawConfigured) {
    if (CONTROL_CHAR_RE.test(rawConfigured)) {
      return {
        found: false,
        executablePath: null,
        source: null,
        searched,
        error: 'Configured cleardiff.executablePath contains illegal control characters.',
      };
    }
    const expanded = expandHomeDir(rawConfigured, homeDir);
    searched.push(expanded);
    if (isFile(expanded)) {
      return { found: true, executablePath: expanded, source: 'configured', searched };
    }
    // Convenience: allow selecting /Applications/ClearDiff.app directly on macOS.
    if (platform === 'darwin' && expanded.toLowerCase().endsWith('.app')) {
      const inner = pathApi.join(expanded, 'Contents', 'MacOS', 'ClearDiff');
      searched.push(inner);
      if (isFile(inner)) {
        return { found: true, executablePath: inner, source: 'configured', searched };
      }
    }
    return {
      found: false,
      executablePath: null,
      source: null,
      searched,
      error: `Configured ClearDiff executable was not found: ${expanded}`,
    };
  }

  for (const candidate of getCandidateBinaryPaths(platform, env, homeDir)) {
    searched.push(candidate);
    if (isFile(candidate)) {
      return { found: true, executablePath: candidate, source: 'standard', searched };
    }
  }

  const rawPathEnv = env.PATH || env.Path || '';
  const pathDelim = platform === 'win32' ? ';' : ':';
  const exeNames = platform === 'win32'
    ? ['ClearDiff.exe', 'cleardiff.exe']
    : ['ClearDiff', 'cleardiff'];

  for (const dirEntry of rawPathEnv.split(pathDelim)) {
    const cleanDir = dirEntry.trim().replace(/^"+|"+$/g, '');
    if (!cleanDir) {
      continue;
    }
    for (const exeName of exeNames) {
      const full = pathApi.join(cleanDir, exeName);
      searched.push(full);
      if (isFile(full)) {
        return { found: true, executablePath: full, source: 'path', searched };
      }
    }
  }

  return {
    found: false,
    executablePath: null,
    source: null,
    searched,
    error: 'ClearDiff executable could not be auto-detected. Configure cleardiff.executablePath or install ClearDiff from https://fwpt.cn/cleardiff.html.',
  };
}

/**
 * Builds the exact argv array passed to ClearDiff.
 * Always places `--` before target file/folder paths so filenames beginning
 * with `-` (e.g. `--report=...`) cannot inject CLI flags.
 *
 * @param {string[]} targetPaths
 * @param {string[]} [extraArgs]
 * @returns {string[]}
 */
function buildCompareArgs(targetPaths, extraArgs = []) {
  if (!Array.isArray(targetPaths) || targetPaths.length === 0 || targetPaths.length > 4) {
    throw new Error('ClearDiff requires between 1 and 4 comparison paths.');
  }
  const cleanExtra = validateExtraArgs(extraArgs);
  const cleanTargets = targetPaths.map((p, idx) => validatePathInput(p, `Target path #${idx + 1}`));
  return [...cleanExtra, '--', ...cleanTargets];
}

/**
 * Sanitizes a reference filename into a safe temp-file leaf name while
 * preserving the file extension so ClearDiff detects language/format accurately.
 *
 * @param {string} [referencePath]
 * @param {string} [fallbackBase]
 * @returns {{ stem: string, ext: string }}
 */
function sanitizeReferenceFilename(referencePath, fallbackBase = 'clipboard') {
  const base = typeof referencePath === 'string' && referencePath.trim()
    ? path.basename(referencePath.trim())
    : '';
  const rawExt = base ? path.extname(base) : '';
  const safeExt = /^\.[A-Za-z0-9_-]{1,16}$/.test(rawExt) ? rawExt : '.txt';
  const rawStem = base ? base.slice(0, base.length - rawExt.length) : fallbackBase;
  const safeStem = rawStem
    .replace(/[^A-Za-z0-9._-]+/g, '_')
    .replace(/^\.+/, '')
    .slice(0, 48) || fallbackBase;
  return { stem: safeStem, ext: safeExt };
}

/**
 * Writes content (string or Buffer) into a private temporary file using
 * exclusive creation (`wx`, mode `0600`) to prevent symlink races.
 *
 * @param {{
 *   content: string | Buffer,
 *   prefix?: string,
 *   referencePath?: string,
 *   tempRoot?: string,
 * }} options
 * @returns {string}
 */
function writeSafeTempFile(options) {
  const { content, prefix = 'compare', referencePath, tempRoot } = options || {};
  if (typeof content !== 'string' && !Buffer.isBuffer(content)) {
    throw new TypeError('Temp file content must be a string or Buffer.');
  }
  const safePrefix = String(prefix).replace(/[^A-Za-z0-9_-]+/g, '_').slice(0, 24) || 'compare';
  const rootDir = tempRoot || path.join(os.tmpdir(), 'cleardiff-vscode');
  fs.mkdirSync(rootDir, { recursive: true, mode: 0o700 });
  if (process.platform !== 'win32') {
    try {
      fs.chmodSync(rootDir, 0o700);
    } catch {
      // Ignore chmod failures on filesystems that do not support POSIX modes.
    }
  }

  const { stem, ext } = sanitizeReferenceFilename(referencePath, safePrefix);
  const nonce = crypto.randomBytes(8).toString('hex');
  const filePath = path.join(rootDir, `${safePrefix}_${stem}_${nonce}${ext}`);

  if (Buffer.isBuffer(content)) {
    fs.writeFileSync(filePath, content, { mode: 0o600, flag: 'wx' });
  } else {
    fs.writeFileSync(filePath, content, { encoding: 'utf8', mode: 0o600, flag: 'wx' });
  }
  return filePath;
}

/**
 * Removes temporary comparison files previously created by this extension.
 *
 * @param {Iterable<string>} filePaths
 */
function cleanupTempFiles(filePaths) {
  for (const filePath of filePaths) {
    if (typeof filePath !== 'string' || !filePath) {
      continue;
    }
    try {
      fs.unlinkSync(filePath);
    } catch {
      // Best-effort cleanup.
    }
  }
}

/**
 * Constructs safe `git show` argument array for a file inside `repoRoot`.
 * Validates that `filePath` is strictly inside `repoRoot` (no `..` escape).
 *
 * @param {string} repoRoot
 * @param {string} filePath
 * @param {string} [revision]
 * @returns {{ args: string[], relPosix: string, revisionSpec: string }}
 */
function buildGitShowArgs(repoRoot, filePath, revision = 'HEAD') {
  const cleanRepo = validatePathInput(repoRoot, 'Repository root');
  const cleanFile = validatePathInput(filePath, 'File path');
  const cleanRev = validatePathInput(revision, 'Git revision');
  if (cleanRev.startsWith('-') || /\s/.test(cleanRev)) {
    throw new Error(`Invalid Git revision: ${cleanRev}`);
  }

  const resolvedRepo = path.resolve(cleanRepo);
  const resolvedFile = path.resolve(cleanFile);
  const rel = path.relative(resolvedRepo, resolvedFile);
  if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) {
    throw new Error('Target file is outside the Git repository root.');
  }

  const relPosix = rel.split(path.sep).join('/');
  const revisionSpec = `${cleanRev}:${relPosix}`;
  return {
    args: ['-C', resolvedRepo, 'show', revisionSpec],
    relPosix,
    revisionSpec,
  };
}

/**
 * Executes a process via `execFile` (never invoking a shell).
 *
 * @param {string} file
 * @param {string[]} args
 * @param {{ encoding?: BufferEncoding | 'buffer', maxBuffer?: number }} [options]
 * @returns {Promise<{ stdout: string | Buffer, stderr: string | Buffer }>}
 */
function execFileSafe(file, args, options = {}) {
  return new Promise((resolve, reject) => {
    cp.execFile(
      file,
      args,
      {
        shell: false,
        windowsHide: true,
        maxBuffer: options.maxBuffer || 64 * 1024 * 1024,
        encoding: options.encoding || 'utf8',
      },
      (err, stdout, stderr) => {
        if (err) {
          const detail = Buffer.isBuffer(stderr)
            ? stderr.toString('utf8').trim()
            : String(stderr || '').trim();
          reject(new Error(detail || err.message));
          return;
        }
        resolve({ stdout, stderr });
      }
    );
  });
}

/**
 * Extracts `HEAD:<relPath>` from Git into a private temporary file for
 * side-by-side comparison with the working-tree file.
 *
 * @param {string} filePath
 * @param {{
 *   revision?: string,
 *   tempRoot?: string,
 *   execFileFn?: typeof execFileSafe,
 * }} [options]
 * @returns {Promise<{ tempPath: string, repoRoot: string, relPosix: string }>}
 */
async function extractGitHeadToTempFile(filePath, options = {}) {
  const cleanFile = validatePathInput(filePath, 'File path');
  const execFn = options.execFileFn || execFileSafe;
  const revision = options.revision || 'HEAD';
  const fileDir = path.dirname(path.resolve(cleanFile));

  const topRes = await execFn('git', ['-C', fileDir, 'rev-parse', '--show-toplevel'], {
    encoding: 'utf8',
  });
  const repoRoot = String(topRes.stdout || '').trim();
  if (!repoRoot) {
    throw new Error('Unable to locate the Git repository root for this file.');
  }

  const { args, relPosix } = buildGitShowArgs(repoRoot, cleanFile, revision);
  const showRes = await execFn('git', args, { encoding: 'buffer' });
  const content = Buffer.isBuffer(showRes.stdout)
    ? showRes.stdout
    : Buffer.from(String(showRes.stdout || ''), 'utf8');

  const tempPath = writeSafeTempFile({
    content,
    prefix: revision,
    referencePath: cleanFile,
    tempRoot: options.tempRoot,
  });

  return { tempPath, repoRoot, relPosix };
}

/**
 * Constructs safe `git show :<stage>:<relPosix>` argv for a conflicted file inside `repoRoot`.
 * Strictly validates that `stage` is 1 (Base), 2 (Ours), or 3 (Theirs) and that `filePath`
 * remains confined inside `repoRoot`.
 *
 * @param {string} repoRoot
 * @param {string} filePath
 * @param {1 | 2 | 3} stage
 * @returns {{ args: string[], relPosix: string, stageSpec: string }}
 */
function buildGitStageShowArgs(repoRoot, filePath, stage) {
  if (stage !== 1 && stage !== 2 && stage !== 3) {
    throw new Error(`Invalid Git conflict stage: ${stage} (expected 1, 2, or 3).`);
  }
  const cleanRepo = validatePathInput(repoRoot, 'Repository root');
  const cleanFile = validatePathInput(filePath, 'File path');

  const resolvedRepo = path.resolve(cleanRepo);
  const resolvedFile = path.resolve(cleanFile);
  const rel = path.relative(resolvedRepo, resolvedFile);
  if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) {
    throw new Error('Target file is outside the Git repository root.');
  }

  const relPosix = rel.split(path.sep).join('/');
  const stageSpec = `:${stage}:${relPosix}`;
  return {
    args: ['-C', resolvedRepo, 'show', stageSpec],
    relPosix,
    stageSpec,
  };
}

/**
 * Parses `git ls-files -u` stdout lines to identify which conflict index stages
 * (`1` Base, `2` Ours, `3` Theirs) exist for the target file.
 *
 * @param {string} stdout
 * @returns {Set<number>}
 */
function parseGitUnmergedStages(stdout) {
  const stages = new Set();
  for (const line of String(stdout || '').split(/\r?\n/)) {
    const m = line.match(/^\d+\s+[0-9a-fA-F]{40,64}\s+([123])\t/);
    if (m) {
      stages.add(Number(m[1]));
    }
  }
  return stages;
}

/**
 * Builds the exact ClearDiff 3-Way Merge argv array:
 * `[...extraArgs, '--', oursPath, theirsPath, basePath, outputPath]`.
 *
 * @param {string} oursPath
 * @param {string} theirsPath
 * @param {string} basePath
 * @param {string} outputPath
 * @param {string[]} [extraArgs]
 * @returns {string[]}
 */
function buildThreeWayMergeArgs(oursPath, theirsPath, basePath, outputPath, extraArgs = []) {
  return buildCompareArgs([oursPath, theirsPath, basePath, outputPath], extraArgs);
}

/**
 * Extracts Git index conflict stages `:1:` (Base), `:2:` (Ours), and `:3:` (Theirs)
 * without invoking a shell into private temporary files, ready to launch ClearDiff
 * 3-Way Merge writing directly to the conflicted workspace file.
 *
 * @param {string} filePath
 * @param {{
 *   tempRoot?: string,
 *   execFileFn?: typeof execFileSafe,
 * }} [options]
 * @returns {Promise<{
 *   oursPath: string,
 *   theirsPath: string,
 *   basePath: string,
 *   outputPath: string,
 *   repoRoot: string,
 *   relPosix: string,
 *   stagesPresent: number[],
 *   tempFiles: string[],
 * }>}
 */
async function extractGitConflictStagesToTempFiles(filePath, options = {}) {
  const cleanFile = validatePathInput(filePath, 'File path');
  const resolvedFile = path.resolve(cleanFile);
  const execFn = options.execFileFn || execFileSafe;
  const fileDir = path.dirname(resolvedFile);

  const topRes = await execFn('git', ['-C', fileDir, 'rev-parse', '--show-toplevel'], {
    encoding: 'utf8',
  });
  const repoRoot = String(topRes.stdout || '').trim();
  if (!repoRoot) {
    throw new Error('Unable to locate the Git repository root for this file.');
  }

  const stage1 = buildGitStageShowArgs(repoRoot, resolvedFile, 1);
  const stage2 = buildGitStageShowArgs(repoRoot, resolvedFile, 2);
  const stage3 = buildGitStageShowArgs(repoRoot, resolvedFile, 3);

  const lsRes = await execFn(
    'git',
    ['-C', path.resolve(repoRoot), 'ls-files', '-u', '--', stage1.relPosix],
    { encoding: 'utf8' }
  );
  const stages = parseGitUnmergedStages(String(lsRes.stdout || ''));
  if (stages.size === 0) {
    throw new Error('Selected file has no active Git merge conflict stages.');
  }

  const readStageBytes = async (stageNum, showArgs) => {
    if (!stages.has(stageNum)) {
      return Buffer.alloc(0);
    }
    const res = await execFn('git', showArgs, { encoding: 'buffer' });
    return Buffer.isBuffer(res.stdout)
      ? res.stdout
      : Buffer.from(String(res.stdout || ''), 'utf8');
  };

  const created = [];
  try {
    const [baseBytes, oursBytes, theirsBytes] = await Promise.all([
      readStageBytes(1, stage1.args),
      readStageBytes(2, stage2.args),
      readStageBytes(3, stage3.args),
    ]);

    const basePath = writeSafeTempFile({
      content: baseBytes,
      prefix: 'git_base',
      referencePath: resolvedFile,
      tempRoot: options.tempRoot,
    });
    created.push(basePath);

    const oursPath = writeSafeTempFile({
      content: oursBytes,
      prefix: 'git_ours',
      referencePath: resolvedFile,
      tempRoot: options.tempRoot,
    });
    created.push(oursPath);

    const theirsPath = writeSafeTempFile({
      content: theirsBytes,
      prefix: 'git_theirs',
      referencePath: resolvedFile,
      tempRoot: options.tempRoot,
    });
    created.push(theirsPath);

    return {
      oursPath,
      theirsPath,
      basePath,
      outputPath: resolvedFile,
      repoRoot: path.resolve(repoRoot),
      relPosix: stage1.relPosix,
      stagesPresent: Array.from(stages).sort((a, b) => a - b),
      tempFiles: [oursPath, theirsPath, basePath],
    };
  } catch (err) {
    cleanupTempFiles(created);
    throw err;
  }
}

/**
 * Launches ClearDiff directly via `child_process.spawn` with `shell: false`.
 *
 * @param {string} executablePath
 * @param {string[]} targetPaths
 * @param {{
 *   extraArgs?: string[],
 *   spawnFn?: typeof cp.spawn,
 * }} [options]
 * @returns {Promise<{ executablePath: string, args: string[], pid: number | undefined }>}
 */
function launchClearDiff(executablePath, targetPaths, options = {}) {
  const cleanExe = validatePathInput(executablePath, 'ClearDiff executable');
  const args = buildCompareArgs(targetPaths, options.extraArgs);
  const spawnFn = options.spawnFn || cp.spawn;

  return new Promise((resolve, reject) => {
    let settled = false;
    let child;
    try {
      child = spawnFn(cleanExe, args, {
        detached: true,
        stdio: 'ignore',
        shell: false,
        windowsHide: false,
      });
    } catch (err) {
      reject(err);
      return;
    }

    const done = (fn, value) => {
      if (!settled) {
        settled = true;
        fn(value);
      }
    };

    if (child && typeof child.once === 'function') {
      child.once('error', (err) => {
        done(reject, err);
      });
      child.once('spawn', () => {
        if (typeof child.unref === 'function') {
          child.unref();
        }
        done(resolve, { executablePath: cleanExe, args, pid: child.pid });
      });
    } else {
      if (child && typeof child.unref === 'function') {
        child.unref();
      }
      done(resolve, { executablePath: cleanExe, args, pid: child && child.pid });
    }
  });
}

module.exports = {
  validatePathInput,
  expandHomeDir,
  validateExtraArgs,
  getCandidateBinaryPaths,
  resolveClearDiffBinary,
  buildCompareArgs,
  sanitizeReferenceFilename,
  writeSafeTempFile,
  cleanupTempFiles,
  buildGitShowArgs,
  buildGitStageShowArgs,
  parseGitUnmergedStages,
  buildThreeWayMergeArgs,
  execFileSafe,
  extractGitHeadToTempFile,
  extractGitConflictStagesToTempFiles,
  launchClearDiff,
};

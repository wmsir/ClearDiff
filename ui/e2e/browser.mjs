import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { chromium } from 'playwright-core';
import { createServer } from 'vite';

/**
 * Reserves an available OS-assigned ephemeral TCP port on 127.0.0.1.
 */
function pickEphemeralPort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.unref();
    srv.on('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const addr = srv.address();
      const port = typeof addr === 'object' && addr ? addr.port : 0;
      srv.close((closeErr) => {
        if (closeErr) reject(closeErr);
        else if (!port) reject(new Error('Failed to allocate an ephemeral localhost port'));
        else resolve(port);
      });
    });
  });
}

/**
 * Resolves a command name on PATH (POSIX `which` / Windows `where`).
 */
function findInPath(binName) {
  try {
    const cmd = process.platform === 'win32' ? 'where' : 'which';
    const out = execFileSync(cmd, [binName], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
      timeout: 3000,
    });
    const first = out
      .split(/\r?\n/)
      .map((line) => line.trim())
      .find((line) => line && fs.existsSync(line));
    return first ?? null;
  } catch {
    return null;
  }
}

/**
 * Auto-detects an installed system Chrome, Edge, or Chromium executable across
 * Windows, macOS, and Linux, respecting `PLAYWRIGHT_CHROME_PATH` if set.
 */
export function detectChromeExecutable() {
  const override = process.env.PLAYWRIGHT_CHROME_PATH?.trim();
  if (override) {
    if (fs.existsSync(override)) return override;
    throw new Error(`PLAYWRIGHT_CHROME_PATH does not exist: ${override}`);
  }

  const candidates = [];
  const platform = process.platform;

  if (platform === 'win32') {
    const localAppData = process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local');
    const programFiles = process.env.ProgramFiles || 'C:\\Program Files';
    const programFilesX86 = process.env['ProgramFiles(x86)'] || 'C:\\Program Files (x86)';
    candidates.push(
      path.join(programFiles, 'Google', 'Chrome', 'Application', 'chrome.exe'),
      path.join(programFilesX86, 'Google', 'Chrome', 'Application', 'chrome.exe'),
      path.join(localAppData, 'Google', 'Chrome', 'Application', 'chrome.exe'),
      path.join(programFiles, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
      path.join(programFilesX86, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
      path.join(localAppData, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
      path.join(programFiles, 'Chromium', 'Application', 'chrome.exe'),
      path.join(programFiles, 'BraveSoftware', 'Brave-Browser', 'Application', 'brave.exe'),
    );
  } else if (platform === 'darwin') {
    const homeApps = path.join(os.homedir(), 'Applications');
    candidates.push(
      '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
      path.join(homeApps, 'Google Chrome.app/Contents/MacOS/Google Chrome'),
      '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
      '/Applications/Chromium.app/Contents/MacOS/Chromium',
      '/Applications/Brave Browser.app/Contents/MacOS/Brave Browser',
    );
  } else {
    candidates.push(
      '/usr/bin/google-chrome',
      '/usr/bin/google-chrome-stable',
      '/usr/bin/chromium',
      '/usr/bin/chromium-browser',
      '/usr/bin/microsoft-edge',
      '/usr/bin/microsoft-edge-stable',
      '/snap/bin/chromium',
    );
  }

  for (const candidate of candidates) {
    if (candidate && fs.existsSync(candidate)) {
      return candidate;
    }
  }

  const pathBins =
    platform === 'win32'
      ? ['chrome.exe', 'msedge.exe', 'chromium.exe']
      : ['google-chrome', 'google-chrome-stable', 'chromium', 'chromium-browser', 'microsoft-edge'];

  for (const bin of pathBins) {
    const found = findInPath(bin);
    if (found) return found;
  }

  throw new Error(
    'Unable to locate a local Chrome, Edge, or Chromium browser executable. ' +
      'Install Chrome/Edge/Chromium or set PLAYWRIGHT_CHROME_PATH.',
  );
}

/**
 * Starts a clean local Vite dev server on `127.0.0.1` with an OS-assigned ephemeral port.
 */
export async function startLocalViteServer(uiDir) {
  const ephemeralPort = await pickEphemeralPort();
  const server = await createServer({
    root: uiDir,
    configFile: path.join(uiDir, 'vite.config.ts'),
    logLevel: 'error',
    clearScreen: false,
    server: {
      host: '127.0.0.1',
      port: ephemeralPort,
      strictPort: false,
      hmr: false,
      open: false,
    },
  });
  await server.listen();
  const address = server.httpServer?.address();
  if (!address || typeof address === 'string') {
    await server.close();
    throw new Error('Failed to obtain ephemeral port from Vite HTTP server');
  }
  const baseUrl = `http://127.0.0.1:${address.port}`;
  return {
    server,
    port: address.port,
    baseUrl,
    async close() {
      await server.close();
    },
  };
}

/**
 * Launches the Vite dev server and headless Chromium browser, returning a unified teardown handle.
 */
export async function launchE2eEnvironment(uiDir) {
  const executablePath = detectChromeExecutable();
  const vite = await startLocalViteServer(uiDir);
  let browser = null;
  try {
    browser = await chromium.launch({
      executablePath,
      headless: true,
      args: [
        '--no-sandbox',
        '--disable-gpu',
        '--disable-dev-shm-usage',
        '--disable-extensions',
        '--disable-background-networking',
      ],
    });
  } catch (err) {
    await vite.close().catch(() => {});
    throw err;
  }

  let closed = false;
  return {
    browser,
    baseUrl: vite.baseUrl,
    executablePath,
    async close() {
      if (closed) return;
      closed = true;
      const errors = [];
      try {
        await browser.close();
      } catch (err) {
        errors.push(err);
      }
      try {
        await vite.close();
      } catch (err) {
        errors.push(err);
      }
      if (errors.length > 0) {
        throw errors[0];
      }
    },
  };
}

/**
 * Minimal desktop Tauri runtime shim injected ONLY for isolated tests of desktop-only modals
 * (such as RemoteConnectModal) so they can be exercised interactively inside real Chrome.
 */
function installDesktopTauriShimScript() {
  const callbacks = new Map();
  let nextCbId = 1;
  const storeState = {
    sessions: [],
    recents: [],
    workspaces: [],
    folderFilterPresets: [],
    preferences: {
      locale: 'zh-CN',
      theme: 'light',
      fontSize: 13,
      tabSize: 4,
      showLineNumbers: true,
      showWhitespace: false,
      wordWrap: false,
      confirmBeforeDelete: true,
      timestampToleranceSecs: 2,
      editorFontFamily: '',
      checkUpdates: false,
      updateChannel: 'stable',
      desktopPrivacyAck: true,
      autoRefresh: true,
      viewDefaults: {},
      skippedUpdateVersion: '',
      permanentDelete: false,
      enableAuditLog: false,
      maxTextFileMb: 64,
      allowAnonymousTelemetry: false,
      onlineLicenseRevocationCheck: false,
      restoreLastTabs: false,
      reduceMotion: false,
      createBakOnSave: false,
      customKeybindings: {},
      diffPalette: {},
      fileFormatConverters: [],
      alignmentOverrides: [],
      pdfRendererPath: '',
    },
  };

  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener() {},
  };

  window.__TAURI_INTERNALS__ = {
    metadata: {
      currentWindow: { label: 'main' },
      currentWebview: { label: 'main', windowLabel: 'main' },
      windows: [{ label: 'main' }],
      webviews: [{ label: 'main', windowLabel: 'main' }],
    },
    transformCallback(cb) {
      const id = nextCbId++;
      callbacks.set(id, cb);
      return id;
    },
    unregisterCallback(id) {
      callbacks.delete(id);
    },
    convertFileSrc(filePath) {
      return filePath;
    },
    async invoke(cmd, args) {
      switch (cmd) {
        case 'get_app_info_cmd':
          return {
            version: '1.13.0',
            platform: 'windows',
            arch: 'x86_64',
            workspaceDir: 'C:\\cleardiff-e2e',
            portable: false,
            distributionChannel: 'direct',
          };
        case 'load_session_store_cmd':
          return storeState;
        case 'save_preferences_cmd':
          storeState.preferences = { ...storeState.preferences, ...(args?.preferences ?? {}) };
          return storeState.preferences;
        case 'get_license_status_cmd':
          return {
            state: 'noncommercial',
            edition: 'noncommercial',
            commercial: false,
            verifiedBySignature: false,
            licenseId: null,
            licensee: null,
            email: null,
            seats: 0,
            issuedAt: 0,
            expiresAt: 0,
            maintenanceUntil: 0,
            features: [],
            orderId: null,
            notes: null,
            source: 'none',
            sourcePath: null,
            error: null,
          };
        case 'get_enterprise_policy_cmd':
          return {
            active: false,
            sourcePath: null,
            organizationName: null,
            disableUpdateChecks: true,
            disablePermanentDelete: false,
            requireCommercialLicense: false,
            enableAuditLog: false,
            auditLogPath: null,
            maxTextFileMb: null,
            updateEndpointUrl: null,
            disableCloudDrives: false,
            disableLocalOcr: false,
            floatingLicenseUrl: null,
            lockedFields: [],
          };
        case 'get_initial_locale_cmd':
          return 'zh-CN';
        case 'get_shell_integration_status_cmd':
          return { supported: false, registered: false, platform: 'windows', detail: '' };
        case 'get_cli_launch_args_cmd':
          return null;
        case 'drain_pending_open_compares_cmd':
        case 'drain_pending_license_imports_cmd':
        case 'get_ide_integration_snippets_cmd':
          return [];
        case 'list_remote_profiles_cmd':
          return [
            {
              id: 'e2e-onedrive',
              name: 'Team OneDrive',
              protocol: 'oneDrive',
              host: 'graph.microsoft.com',
              port: 443,
              username: 'team@fwpt.cn',
              basePath: '/releases',
              bucket: '',
              region: '',
              useTls: true,
              pathStyle: true,
              privateKeyPath: '',
              apiEndpoint: 'https://graph.microsoft.com/v1.0',
              driveId: 'b!team-drive-01',
              hasSecret: true,
            },
            {
              id: 'e2e-s3',
              name: 'Aliyun OSS Releases',
              protocol: 's3',
              host: 'https://oss-cn-beijing.aliyuncs.com',
              port: 443,
              username: 'deploy',
              basePath: 'cleardiff/',
              bucket: 'fwpt-releases',
              region: 'cn-beijing',
              useTls: true,
              pathStyle: true,
              privateKeyPath: '',
              hasSecret: true,
            },
          ];
        case 'detect_ide_vcs_integrations_cmd':
          return {
            platform: 'windows',
            executablePath: 'C:\\Program Files\\ClearDiff\\ClearDiff.exe',
            tools: [
              {
                id: 'vscode',
                name: 'Visual Studio Code',
                supported: true,
                installed: true,
                registered: false,
                configPaths: [],
                backupPaths: [],
                detail: 'Detected',
              },
              {
                id: 'jetbrains',
                name: 'JetBrains IDEs',
                supported: true,
                installed: true,
                registered: false,
                configPaths: [],
                backupPaths: [],
                detail: 'Detected',
              },
              {
                id: 'tortoisegit',
                name: 'TortoiseGit',
                supported: true,
                installed: false,
                registered: false,
                configPaths: [],
                backupPaths: [],
                detail: 'Not installed',
              },
            ],
          };
        case 'get_seat_lease_status_cmd':
          return null;
        case 'heartbeat_floating_seat_cmd':
          return null;
        case 'release_floating_seat_cmd':
          return true;
        case 'get_audit_log_cmd':
          return [
            {
              seq: 1,
              timestamp: '2026-12-28T10:00:00Z',
              osUser: 'e2e-user',
              action: 'folder_sync',
              outcome: 'ok',
              targets: ['C:\\workspace\\left', 'C:\\workspace\\right'],
              detail: 'synced 3 files',
              prevHash: '000000000000',
              entryHash: 'a1b2c3d4e5f67890abcd',
            },
            {
              seq: 2,
              timestamp: '2026-12-28T10:05:00Z',
              osUser: 'e2e-user',
              action: 'reg_edit',
              outcome: 'ok',
              targets: ['HKEY_CURRENT_USER\\Software\\ClearDiffDemo'],
              detail: 'updated Theme=dark',
              prevHash: 'a1b2c3d4e5f67890abcd',
              entryHash: '99887766554433221100',
            },
          ];
        case 'verify_audit_log_cmd':
          return {
            path: 'C:\\cleardiff-e2e\\audit.jsonl',
            totalEntries: 2,
            intact: true,
            brokenAtSeq: null,
          };
        case 'list_live_registry_hives_cmd':
          return ['HKEY_CURRENT_USER', 'HKEY_LOCAL_MACHINE'];
        case 'list_remote_dir_cmd':
          return [
            { relPath: 'releases', isDir: true, size: 0, modifiedMs: 1700000000000 },
            { relPath: 'README.md', isDir: false, size: 1024, modifiedMs: 1700000000000 },
          ];
        case 'parse_ssh_config_cmd':
        case 'load_aws_profile_cmd':
          return null;
        case 'import_ssh_known_hosts_cmd':
          return [];
        case 'preview_external_conversion_cmd':
          return {
            ruleId: 'builtin-ipynb',
            ruleName: 'Jupyter Notebook (.ipynb)',
            content: '# %% [markdown]\n# Demo Notebook\nprint("ok")',
            suggestedLanguage: 'python',
            truncated: false,
            elapsedMs: 6,
          };
        case 'cancel_scan_job_cmd':
          return true;
        case 'merge_three_way_structured_cmd':
          return {
            format: args?.format && args.format !== 'auto' ? args.format : 'json',
            mergedText: typeof args?.leftText === 'string' ? args.leftText : '{}',
            autoMergedPaths: 2,
            conflictCount: 1,
            conflicts: [
              {
                path: '$.maxConnections',
                baseValue: '100',
                leftValue: '250',
                rightValue: '500',
                reason: 'Concurrent modification on scalar value',
              },
            ],
            usedStructuredEngine: true,
          };
        case 'git_create_branch_cmd':
          return {
            ok: true,
            summary: `Created branch ${args?.branchName ?? 'feature/new'}`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_switch_branch_cmd':
          return {
            ok: true,
            summary: `Switched to branch ${args?.branchName ?? 'main'}`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_delete_branch_cmd':
          return {
            ok: true,
            summary: `Deleted branch ${args?.branchName ?? 'feature/old'}`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_fetch_remote_cmd':
          return {
            ok: true,
            summary: `Fetched ${args?.remote ?? 'origin'}`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_pull_remote_cmd':
          return {
            ok: true,
            summary: `Pulled ${args?.remote ?? 'origin'}`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_push_remote_cmd':
          return {
            ok: true,
            summary: `Pushed ${args?.remote ?? 'origin'}`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_merge_branch_cmd':
          return {
            ok: true,
            summary: `Merged ${args?.targetRef ?? 'main'}`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_abort_merge_cmd':
          return {
            ok: true,
            summary: 'Aborted in-progress merge',
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_cherry_pick_cmd':
          return {
            ok: true,
            summary: `Cherry-picked ${args?.commitHash ?? 'HEAD'}`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_mark_conflict_resolved_cmd':
          return {
            ok: true,
            summary: `Marked ${args?.relPath ?? ''} resolved`,
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_commit_amend_cmd':
          return {
            ok: true,
            summary: 'Amended latest commit',
            stdout: '',
            stderr: '',
            hasConflicts: false,
          };
        case 'git_rebase_todo_preview_cmd':
          return [
            { action: 'pick', hash: 'aaaa1111', subject: 'feat: initial' },
            { action: 'pick', hash: 'bbbb2222', subject: 'fix: polish' },
          ];
        case 'git_list_reflog_cmd':
          return [
            {
              hash: 'aaaa1111aaaa1111',
              shortHash: 'aaaa111',
              selector: 'HEAD@{0}',
              action: 'commit',
              message: 'feat: e2e baseline',
              date: '2027-01-02',
            },
          ];
        case 'git_list_worktrees_cmd':
          return [
            {
              path: args?.repoPath || 'C:\\repo',
              head: 'aaaa1111aaaa1111',
              branch: 'main',
              bare: false,
              detached: false,
              locked: false,
            },
          ];
        case 'set_enterprise_offline_policy_cmd':
          return {
            ok: true,
            disabled: Boolean(args?.disabled),
          };
        case 'analyze_folder_insights_cmd':
          return {
            totalFiles: 4,
            totalBytes: 8192,
            leftBytes: 4096,
            rightBytes: 4096,
            duplicateGroups: [],
            totalDuplicateFiles: 0,
            totalWastedBytes: 0,
            extensionBreakdown: [{ extension: '.ts', fileCount: 4, totalBytes: 8192, percent: 100 }],
            largestFiles: [],
            largestDirs: [],
            truncated: false,
          };
        case 'run_batch_script_cmd':
          return {
            ok: true,
            exitCode: 0,
            executedSteps: 2,
            logs: ['[DRY-RUN] completed'],
            errors: [],
          };
        case 'test_live_db_connection_cmd':
          return {
            connected: true,
            kind: args?.config?.kind ?? 'postgres',
            serverVersion: args?.config?.kind === 'mysql' ? 'MySQL 8.4.1' : 'PostgreSQL 16.3',
            database: args?.config?.database || 'app_prod',
            schema: args?.config?.schema || 'public',
            latencyMs: 9,
            tableCount: 2,
          };
        case 'list_live_db_tables_cmd':
          return [
            {
              schema: args?.config?.schema || 'public',
              name: 'orders',
              rowEstimate: 240,
              columns: [
                { name: 'id', dataType: 'bigint', nullable: false, defaultValue: null, isPrimaryKey: true, ordinalPosition: 1 },
                { name: 'amount', dataType: 'numeric', nullable: false, defaultValue: '0', isPrimaryKey: false, ordinalPosition: 2 },
              ],
            },
          ];
        case 'compare_live_db_schemas_cmd':
          return {
            leftLabel: 'postgres://127.0.0.1:5432/app_prod',
            rightLabel: 'postgres://127.0.0.1:5432/app_stage',
            leftKind: args?.leftConfig?.kind ?? 'postgres',
            rightKind: args?.rightConfig?.kind ?? 'postgres',
            equalCount: 1,
            modifiedCount: 1,
            leftOnlyCount: 0,
            rightOnlyCount: 0,
            items: [
              {
                schema: 'public',
                name: 'orders',
                status: 'modified',
                leftDdl: 'CREATE TABLE public.orders (id bigint PRIMARY KEY, amount numeric);',
                rightDdl: 'CREATE TABLE public.orders (id bigint PRIMARY KEY, amount numeric, currency text);',
                addedColumns: ['currency'],
                removedColumns: [],
                modifiedColumns: [],
              },
            ],
            migrationSqlLr: 'ALTER TABLE public.orders ADD COLUMN currency text;',
            migrationSqlRl: 'ALTER TABLE public.orders DROP COLUMN currency;',
          };
        case 'git_bisect_status_cmd':
          return {
            active: false,
            currentHash: null,
            currentSubject: null,
            badRef: null,
            goodRefs: [],
            remainingSteps: null,
            culpritHash: null,
            logSummary: '',
          };
        case 'git_list_tags_cmd':
          return [
            {
              name: 'v1.13.0',
              hash: 'aaaa1111aaaa1111',
              isAnnotated: true,
              date: '2027-01-02',
              message: 'ClearDiff v1.13.0',
            },
          ];
        case 'git_format_patch_cmd':
          return ['C:\\patches\\0001-e2e.patch'];
        case 'list_portable_devices_cmd':
          return [];
        case 'watch_active_paths_cmd':
        case 'get_fwpt_account_cmd':
          return cmd === 'get_fwpt_account_cmd' ? { loggedIn: false } : null;
        case 'plugin:event|listen':
          return nextCbId++;
        case 'plugin:event|unlisten':
        case 'plugin:window|show':
        case 'plugin:window|set_focus':
        case 'plugin:window|set_title':
          return null;
        default:
          return null;
      }
    },
  };
}

/**
 * Asserts zero horizontal page overflow at the active viewport width.
 */
export async function assertNoHorizontalOverflow(page, label) {
  const metrics = await page.evaluate(() => ({
    innerWidth: window.innerWidth,
    docScrollW: document.documentElement.scrollWidth,
    bodyScrollW: document.body.scrollWidth,
  }));
  if (metrics.docScrollW > metrics.innerWidth + 1 || metrics.bodyScrollW > metrics.innerWidth + 1) {
    throw new Error(
      `Horizontal overflow detected at "${label}" (viewport=${metrics.innerWidth}px, ` +
        `docScrollW=${metrics.docScrollW}px, bodyScrollW=${metrics.bodyScrollW}px)`,
    );
  }
}

/**
 * Asserts zero visible topbar header button clipping at the active viewport width.
 */
export async function assertNoHeaderButtonClipping(page, label) {
  const clipped = await page.evaluate(() => {
    const header = document.querySelector('.wb-topbar');
    if (!header) return [];
    const headerRect = header.getBoundingClientRect();
    const vw = window.innerWidth;
    const issues = [];
    for (const btn of header.querySelectorAll('button')) {
      const style = window.getComputedStyle(btn);
      if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') continue;
      if (btn.closest('.wb-tools-popover, .wb-locale-menu')) continue;
      const r = btn.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;
      if (
        r.left < -1 ||
        r.right > vw + 1 ||
        r.left < headerRect.left - 1 ||
        r.right > headerRect.right + 1
      ) {
        issues.push({
          text: (btn.textContent || btn.getAttribute('aria-label') || btn.getAttribute('title') || '')
            .trim()
            .slice(0, 40),
          left: Math.round(r.left),
          right: Math.round(r.right),
          vw,
          headerRight: Math.round(headerRect.right),
        });
      }
    }
    return issues;
  });
  if (clipped.length > 0) {
    throw new Error(`Header button clipping detected at "${label}": ${JSON.stringify(clipped)}`);
  }
}

/**
 * Asserts zero bounding-box clipping of visible modals and primary action buttons
 * at the active viewport width/height (verified at both 1280x800 and 900x700).
 */
export async function assertNoPrimaryButtonOrModalClipping(page, label) {
  const issues = await page.evaluate(() => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const found = [];

    const isActuallyVisible = (el) => {
      const st = window.getComputedStyle(el);
      if (st.display === 'none' || st.visibility === 'hidden' || st.opacity === '0') return false;
      const r = el.getBoundingClientRect();
      return r.width > 0 && r.height > 0;
    };

    // 1. Check all visible modal dialog cards fit within viewport without horizontal/vertical clipping
    const modalCardSelector =
      '.modal-card, .fi-card, .bs-card, .cd-rem-card, .modal-prefs, .fc-modal-card, .cm-card, .ssm-card, .gam-card, .pic-compose-card, .hx-info-card, .hx-patch-card, .ig-card, .cf-card, .ds-card, .ov-modal, .ldb-card, .gbt-card, .git-patch-modal, .wb-compare-tabs-dialog';
    const dialogs = document.querySelectorAll(
      `[role="dialog"], ${modalCardSelector}`,
    );
    const checkedEls = new Set();
    for (const dlg of dialogs) {
      const card = dlg.matches(modalCardSelector)
        ? dlg
        : dlg.querySelector(modalCardSelector) || dlg;
      if (checkedEls.has(card)) continue;
      checkedEls.add(card);
      if (!isActuallyVisible(card)) continue;
      const r = card.getBoundingClientRect();
      if (r.left < -2 || r.right > vw + 2 || r.top < -2 || r.bottom > vh + 2) {
        found.push({
          kind: 'modal',
          cls: card.className,
          left: Math.round(r.left),
          right: Math.round(r.right),
          top: Math.round(r.top),
          bottom: Math.round(r.bottom),
          vw,
          vh,
        });
      }
      if (card.scrollWidth > card.clientWidth + 2) {
        found.push({
          kind: 'modal-overflow-x',
          cls: card.className,
          scrollWidth: card.scrollWidth,
          clientWidth: card.clientWidth,
        });
      }
    }

    // 1b. Check all visible floating popovers fit inside viewport without clipping or horizontal overflow
    const popovers = document.querySelectorAll(
      '.pro-popover, .tm-struct-popover, .tm-regex-popover, .hx-popover, .hx-tw-popover, .fc-presets-popover, .fc-rules-popover, .git-bs-popover, .format-popover',
    );
    for (const pop of popovers) {
      if (checkedEls.has(pop) || !isActuallyVisible(pop)) continue;
      checkedEls.add(pop);
      const r = pop.getBoundingClientRect();
      if (r.left < -2 || r.right > vw + 2 || r.top < -2 || r.bottom > vh + 2) {
        found.push({
          kind: 'popover',
          cls: pop.className,
          testid: pop.getAttribute('data-testid') || '',
          left: Math.round(r.left),
          right: Math.round(r.right),
          top: Math.round(r.top),
          bottom: Math.round(r.bottom),
          vw,
          vh,
        });
      }
      if (pop.scrollWidth > pop.clientWidth + 2) {
        found.push({
          kind: 'popover-overflow-x',
          cls: pop.className,
          testid: pop.getAttribute('data-testid') || '',
          scrollWidth: pop.scrollWidth,
          clientWidth: pop.clientWidth,
        });
      }
    }

    // 2. Check visible primary buttons inside active session toolbar, open modals & popovers are not clipped by viewport
    const primaryBtns = document.querySelectorAll(
      '.session-view .session-toolbar button.btn.primary, [role="dialog"] button.btn.primary, .fi-card button.btn.primary, .bs-card button.btn.primary, .cm-card button.btn.primary, .ssm-card button.btn.primary, .gam-card button.btn.primary, .pic-compose-card button.btn.primary, .hx-patch-card button.btn.primary, .ig-card button.btn.primary, .cf-card button.btn.primary, .ds-card button.btn.primary, .ov-modal button.btn.primary, .ldb-card button.btn.primary, .gbt-card button.btn.primary, .git-patch-modal button.btn.primary, .wb-compare-tabs-dialog button.btn.primary, .pro-popover button.btn.primary, .tm-struct-popover button.btn.primary, .tm-regex-popover button.btn.primary, .hx-popover button.btn.primary',
    );
    for (const btn of primaryBtns) {
      if (!isActuallyVisible(btn)) continue;
      const r = btn.getBoundingClientRect();
      // Skip buttons scrolled out of view vertically inside a scrollable modal body (only enforce horizontal + viewport fit when in toolbar)
      const inToolbar = Boolean(btn.closest('.session-toolbar'));
      if (
        r.left < -2 ||
        r.right > vw + 2 ||
        (inToolbar && (r.top < -2 || r.bottom > vh + 2))
      ) {
        found.push({
          kind: 'primary-button',
          text: (btn.textContent || btn.getAttribute('aria-label') || '').trim().slice(0, 40),
          left: Math.round(r.left),
          right: Math.round(r.right),
          top: Math.round(r.top),
          bottom: Math.round(r.bottom),
          vw,
          vh,
        });
      }
    }

    return found;
  });

  if (issues.length > 0) {
    throw new Error(`Modal / primary button clipping detected at "${label}": ${JSON.stringify(issues)}`);
  }
}

/**
 * Opens an isolated Playwright context & page with strict console/pageerror collection
 * and deterministic stubbing of external update endpoints.
 */
export async function createCleanPage(browser, baseUrl, viewport, options = {}) {
  const context = await browser.newContext({
    viewport,
    locale: options.locale ?? 'zh-CN',
    deviceScaleFactor: 1,
  });

  // Prevent headless tests from hitting external production hosts or logging offline fetch errors.
  await context.route('https://fwpt.cn/**', async (route) => {
    const url = route.request().url();
    if (url.includes('latest.json')) {
      await route.fulfill({
        status: 200,
        contentType: 'application/json',
        headers: { 'access-control-allow-origin': '*' },
        body: JSON.stringify({
          version: '1.13.0',
          notes: '',
          pub_date: '2027-01-02T00:00:00Z',
          platforms: {},
        }),
      });
      return;
    }
    await route.fulfill({
      status: 200,
      contentType: 'application/json',
      headers: { 'access-control-allow-origin': '*' },
      body: JSON.stringify({ ok: true }),
    });
  });

  const page = await context.newPage();
  page.setDefaultTimeout(options.timeoutMs ?? 15000);

  if (options.desktopTauriMock) {
    await page.addInitScript(installDesktopTauriShimScript);
  }

  const consoleErrors = [];
  const pageErrors = [];

  page.on('console', (msg) => {
    if (msg.type() === 'error') {
      consoleErrors.push(msg.text());
    }
  });
  page.on('pageerror', (err) => {
    pageErrors.push(err instanceof Error ? `${err.name}: ${err.message}` : String(err));
  });

  await page.goto(baseUrl, { waitUntil: 'domcontentloaded', timeout: 30000 });
  await page.locator('.wb-shell').waitFor({ state: 'visible', timeout: 30000 });
  await page.locator('.home-layout').waitFor({ state: 'visible' });

  return {
    context,
    page,
    consoleErrors,
    pageErrors,
    async assertHealthy(label) {
      await assertNoHorizontalOverflow(page, label);
      await assertNoHeaderButtonClipping(page, label);
      await assertNoPrimaryButtonOrModalClipping(page, label);
      if (pageErrors.length > 0) {
        throw new Error(`Uncaught pageerror(s) at "${label}":\n  - ${pageErrors.join('\n  - ')}`);
      }
      if (consoleErrors.length > 0) {
        throw new Error(`console.error(s) at "${label}":\n  - ${consoleErrors.join('\n  - ')}`);
      }
    },
    async dispose() {
      await context.close();
    },
  };
}

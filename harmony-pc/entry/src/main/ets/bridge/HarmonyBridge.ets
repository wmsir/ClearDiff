import { common, Want } from '@kit.AbilityKit';
import { pasteboard } from '@kit.BasicServicesKit';
import { fileIo as fs, fileShare, fileUri, picker } from '@kit.CoreFileKit';
import { textRecognition } from '@kit.CoreVisionKit';
import { image } from '@kit.ImageKit';
import { http } from '@kit.NetworkKit';
import { hilog } from '@kit.PerformanceAnalysisKit';
import { util } from '@kit.ArkTS';
import { window } from '@kit.ArkUI';
import {
  HUAWEI_IAP_PRO_LIFETIME_ID,
  HUAWEI_IAP_PRO_YEARLY_ID,
  HuaweiIapBridge,
  HuaweiIapPurchaseResult,
  HuaweiIapQueryResult,
  HuaweiIapRestoreResult
} from './HuaweiIapBridge';

const DOMAIN = 0x0000;
const TAG = 'ClearDiffBridge';
const MAX_BRIDGE_READ_BYTES = 64 * 1024 * 1024;
const MAX_BRIDGE_WRITE_BYTES = 64 * 1024 * 1024;
const MAX_BRIDGE_SLICE_BYTES = 2 * 1024 * 1024;
const MAX_BRIDGE_CHUNK_BYTES = 4 * 1024 * 1024;
const MAX_STORAGE_BYTES = 5 * 1024 * 1024;
const MAX_TRASH_ENTRIES = 500;
const MAX_STAT_PATHS = 512;
const MAX_ENTRY_NAME_LEN = 255;
const MAX_PENDING_OPEN_QUEUE = 8;
const MAX_PATCH_RUNS = 100000;
const MAX_PERSISTED_GRANTS = 64;
const MAX_WALK_DEPTH = 32;
const MAX_WALK_ENTRIES = 50000;
const WALK_YIELD_BATCH = 200;
const MAX_WATCHED_PATHS = 8;
const WATCH_DEBOUNCE_MS = 300;
// @ohos.file.fs createWatcher event mask: MODIFY | CLOSE_WRITE | MOVED_FROM | MOVED_TO | CREATE | DELETE | DELETE_SELF
const WATCH_EVENTS_MASK = 0x0002 | 0x0008 | 0x0040 | 0x0080 | 0x0100 | 0x0200 | 0x0400;
const MAX_OCR_IMAGE_BYTES = 32 * 1024 * 1024;
const MAX_HTTP_RESPONSE_BYTES = 32 * 1024 * 1024;
const MAX_HTTP_TEXT_DECODE_BYTES = 8 * 1024 * 1024;
const DEFAULT_HTTP_TIMEOUT_MS = 15000;
const MAX_HTTP_TIMEOUT_MS = 30000;
const MAX_HTTP_URL_LEN = 4096;
const ALLOWED_HTTP_METHODS: ReadonlyArray<string> = [
  'GET',
  'POST',
  'PUT',
  'DELETE',
  'HEAD',
  'PROPFIND',
  'MKCOL',
  'MOVE'
];

const MSG_CANNOT_READ = '无法读取文件，可能已被移动或访问授权已失效，请重新选择该文件 / Cannot read the file — it may have been moved or access has expired; please re-select it';
const MSG_CANNOT_WRITE = '无法写入文件，可能已被移动、只读或访问授权已失效 / Cannot write the file — it may have been moved, be read-only, or access has expired';
const MSG_WRITE_TOO_LARGE = '文件内容超过 64 MB 写入上限 / File content exceeds the 64 MB write limit';

function formatMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function tooLargeMessage(bytes: number): string {
  return `文件过大（${formatMb(bytes)}），超出文本/表格/图片对比上限 64 MB，请改用十六进制对比 / File too large (${formatMb(bytes)}) — exceeds the 64 MB limit for text/table/image compare; please use Hex Compare`;
}

interface BytePatchDto {
  offset: number;
  bytesBase64: string;
}

interface DirScanEntry {
  relPath: string;
  fullPath: string;
  size: number;
  modifiedMs: number;
  isDir: boolean;
}

interface DirWalkState {
  truncated: boolean;
  sinceYield: number;
}

interface DirListResultDto {
  entries: DirScanEntry[];
  truncated: boolean;
}

interface FileStatDto {
  size: number;
  modifiedMs: number;
  isDir: boolean;
}

export interface FileChunkDto {
  base64: string;
  bytesRead: number;
  fileSize: number;
  eof: boolean;
}

interface TrashManifestEntryDto {
  id: string;
  originalPath: string;
  trashPath: string;
  isDir: boolean;
  size: number;
  deletedAt: number;
}

interface PathStatItemDto {
  path: string;
  exists: boolean;
  size: number;
  modifiedMs: number;
  isDir: boolean;
}

export interface PendingOpenPayload {
  uris: string[];
  menuHandler: string;
}

interface ResolvedOpenItem {
  path: string;
  isDir: boolean;
}

interface ResolvedOpenPayloadDto {
  items: ResolvedOpenItem[];
  menuHandler: string;
}

interface PersistedGrantDto {
  uri: string;
  posix: string;
  isDir: boolean;
  savedAt: number;
}

export interface WindowStateDto {
  width: number;
  height: number;
  maximized: boolean;
}

export interface HuaweiIapStatusDto {
  enabled: boolean;
  status: string;
  proYearlyId: string;
  proLifetimeId: string;
  message: string;
}

export interface HarmonyOcrResultDto {
  available: boolean;
  engine: string;
  text: string;
  lines: string[];
  error?: string;
}

export interface HarmonyWatcherResultDto {
  ok: boolean;
  watchedPaths: string[];
  skippedPaths: string[];
  error?: string;
}

export interface HarmonyHttpRequestDto {
  url?: string;
  method?: string;
  headers?: Record<string, string>;
  bodyBase64?: string;
  bodyText?: string;
  timeoutMs?: number;
}

export interface HarmonyHttpResponseDto {
  ok: boolean;
  status: number;
  headers: Record<string, string>;
  bodyBase64: string;
  bodyText: string;
  error?: string;
}

export class HarmonyRuntimeHolder {
  private static abilityContext: common.UIAbilityContext | null = null;
  private static mainWindow: window.Window | null = null;
  private static pendingOpenQueue: PendingOpenPayload[] = [];
  private static systemDarkMode: boolean = false;
  private static systemLanguage: string = 'zh-CN';
  private static privacyChangedCallback: ((accepted: boolean) => void) | null = null;
  private static openFileCallback: (() => void) | null = null;
  private static colorModeChangedCallback: ((isDark: boolean) => void) | null = null;
  private static localeChangedCallback: ((locale: string) => void) | null = null;
  private static windowCloseRequestCallback: (() => void) | null = null;
  private static fileChangedCallback: ((path: string) => void) | null = null;
  private static hasUnsavedChanges: boolean = false;
  private static webCloseHandlerLive: boolean = false;

  static setContext(ctx: common.UIAbilityContext | null): void {
    HarmonyRuntimeHolder.abilityContext = ctx;
  }

  static getContext(): common.UIAbilityContext | null {
    return HarmonyRuntimeHolder.abilityContext;
  }

  static setMainWindow(win: window.Window | null): void {
    HarmonyRuntimeHolder.mainWindow = win;
  }

  static getMainWindow(): window.Window | null {
    return HarmonyRuntimeHolder.mainWindow;
  }

  static isSafeExternalFileUri(uri: string): boolean {
    const trimmed = typeof uri === 'string' ? uri.trim() : '';
    if (!trimmed || /[\u0000-\u001f\u007f]/.test(trimmed)) {
      return false;
    }
    if (!trimmed.startsWith('file://') && !trimmed.startsWith('/storage/Users/')) {
      return false;
    }
    let decodedPath = trimmed;
    if (trimmed.startsWith('file://')) {
      try {
        decodedPath = new fileUri.FileUri(trimmed).path;
      } catch {
        return false;
      }
    }
    // Reject percent-encoded traversal tricks (e.g. %2e%2e, %2f, double-encoding)
    let cur = decodedPath;
    for (let round = 0; round < 2; round++) {
      if (!cur.includes('%')) break;
      try {
        const next = decodeURIComponent(cur);
        if (next === cur) break;
        cur = next;
      } catch {
        return false;
      }
    }
    if (cur.includes('%') || cur.includes('\\') || /[\u0000-\u001f\u007f]/.test(cur)) {
      return false;
    }
    const lower = cur.toLowerCase();
    const segs = lower.split('/');
    for (let i = 0; i < segs.length; i++) {
      if (segs[i] === '..' || segs[i] === '.') {
        return false;
      }
    }
    const blocked = ['/data/storage', '/data/app', '/system', '/vendor', '/proc', '/sys', '/dev', '/etc'];
    for (let i = 0; i < blocked.length; i++) {
      if (lower === blocked[i] || lower.startsWith(`${blocked[i]}/`)) {
        return false;
      }
    }
    const ctx = HarmonyRuntimeHolder.abilityContext;
    if (ctx) {
      const privDirs = [
        ctx.filesDir,
        ctx.cacheDir,
        ctx.tempDir,
        ctx.preferencesDir,
        ctx.databaseDir,
        ctx.bundleCodeDir,
        ctx.distributedFilesDir
      ];
      for (let i = 0; i < privDirs.length; i++) {
        const d = privDirs[i] ? privDirs[i].replace(/\/+$/, '').toLowerCase() : '';
        if (d && (lower === d || lower.startsWith(`${d}/`))) {
          return false;
        }
      }
    }
    return true;
  }

  static setSystemDarkMode(isDark: boolean): void {
    HarmonyRuntimeHolder.systemDarkMode = isDark;
    if (HarmonyRuntimeHolder.colorModeChangedCallback) {
      HarmonyRuntimeHolder.colorModeChangedCallback(isDark);
    }
  }

  static getSystemDarkMode(): boolean {
    return HarmonyRuntimeHolder.systemDarkMode;
  }

  static setSystemLanguage(lang: string, notify: boolean = false): void {
    const normalized = lang || 'zh-CN';
    HarmonyRuntimeHolder.systemLanguage = normalized;
    if (notify && HarmonyRuntimeHolder.localeChangedCallback) {
      HarmonyRuntimeHolder.localeChangedCallback(normalized);
    }
  }

  static getSystemLanguage(): string {
    return HarmonyRuntimeHolder.systemLanguage;
  }

  static setColorModeChangedCallback(cb: ((isDark: boolean) => void) | null): void {
    HarmonyRuntimeHolder.colorModeChangedCallback = cb;
  }

  static setLocaleChangedCallback(cb: ((locale: string) => void) | null): void {
    HarmonyRuntimeHolder.localeChangedCallback = cb;
  }

  private static enqueuePendingOpen(payload: PendingOpenPayload): void {
    HarmonyRuntimeHolder.pendingOpenQueue.push(payload);
    while (HarmonyRuntimeHolder.pendingOpenQueue.length > MAX_PENDING_OPEN_QUEUE) {
      HarmonyRuntimeHolder.pendingOpenQueue.shift();
    }
  }

  /** 传入 null 清空全部待打开队列；否则追加单文件待打开项 */
  static setPendingFileUri(uri: string | null): void {
    if (!uri) {
      HarmonyRuntimeHolder.pendingOpenQueue = [];
      return;
    }
    const payload: PendingOpenPayload = { uris: [uri], menuHandler: '' };
    HarmonyRuntimeHolder.enqueuePendingOpen(payload);
  }

  /** 追加一组待打开项到 FIFO 队列（上限 MAX_PENDING_OPEN_QUEUE，超出时丢弃最旧项） */
  static setPendingOpenPayload(uris: string[], menuHandler: string): void {
    if (!uris || uris.length === 0) return;
    const payload: PendingOpenPayload = { uris: uris.slice(), menuHandler: menuHandler || '' };
    HarmonyRuntimeHolder.enqueuePendingOpen(payload);
  }

  /** 取出并移除最旧的待打开项，无则返回 null */
  static takePendingOpenPayload(): PendingOpenPayload | null {
    const payload = HarmonyRuntimeHolder.pendingOpenQueue.shift();
    return payload ? payload : null;
  }

  static takePendingFileUri(): string | null {
    const payload = HarmonyRuntimeHolder.takePendingOpenPayload();
    return payload && payload.uris.length > 0 ? payload.uris[0] : null;
  }

  static setPrivacyChangedCallback(cb: ((accepted: boolean) => void) | null): void {
    HarmonyRuntimeHolder.privacyChangedCallback = cb;
  }

  static notifyPrivacyChanged(accepted: boolean): void {
    if (HarmonyRuntimeHolder.privacyChangedCallback) {
      HarmonyRuntimeHolder.privacyChangedCallback(accepted);
    }
  }

  static setOpenFileCallback(cb: (() => void) | null): void {
    HarmonyRuntimeHolder.openFileCallback = cb;
  }

  static notifyOpenFile(): void {
    if (HarmonyRuntimeHolder.openFileCallback) {
      HarmonyRuntimeHolder.openFileCallback();
    }
  }

  static setHasUnsavedChanges(dirty: boolean): void {
    HarmonyRuntimeHolder.hasUnsavedChanges = dirty;
  }

  static getHasUnsavedChanges(): boolean {
    return HarmonyRuntimeHolder.hasUnsavedChanges;
  }

  static setWebCloseHandlerLive(live: boolean): void {
    HarmonyRuntimeHolder.webCloseHandlerLive = live;
  }

  static isWebCloseHandlerLive(): boolean {
    return HarmonyRuntimeHolder.webCloseHandlerLive;
  }

  static setWindowCloseRequestCallback(cb: (() => void) | null): void {
    HarmonyRuntimeHolder.windowCloseRequestCallback = cb;
  }

  static notifyWindowCloseRequested(): void {
    if (HarmonyRuntimeHolder.windowCloseRequestCallback) {
      HarmonyRuntimeHolder.windowCloseRequestCallback();
    }
  }

  static setFileChangedCallback(cb: ((path: string) => void) | null): void {
    HarmonyRuntimeHolder.fileChangedCallback = cb;
  }

  static notifyFileChanged(path: string): void {
    if (HarmonyRuntimeHolder.fileChangedCallback) {
      HarmonyRuntimeHolder.fileChangedCallback(path);
    }
  }

  static readWindowState(): WindowStateDto | null {
    const ctx = HarmonyRuntimeHolder.abilityContext;
    if (!ctx) return null;
    const statePath = `${ctx.filesDir}/ClearDiff-data/window_state.json`;
    try {
      if (!fs.accessSync(statePath)) return null;
      const raw = fs.readTextSync(statePath);
      const parsed = JSON.parse(raw) as WindowStateDto;
      if (
        typeof parsed.width === 'number' &&
        typeof parsed.height === 'number' &&
        Number.isFinite(parsed.width) &&
        Number.isFinite(parsed.height) &&
        parsed.width >= 600 &&
        parsed.height >= 400
      ) {
        return {
          width: Math.round(parsed.width),
          height: Math.round(parsed.height),
          maximized: Boolean(parsed.maximized)
        };
      }
      return null;
    } catch {
      return null;
    }
  }

  static writeWindowState(state: WindowStateDto): void {
    const ctx = HarmonyRuntimeHolder.abilityContext;
    if (!ctx) return;
    const dataDir = `${ctx.filesDir}/ClearDiff-data`;
    const flagPath = `${dataDir}/privacy.flag`;
    try {
      // Do not persist window geometry before the user agrees to the Privacy Policy
      if (!fs.accessSync(flagPath) || fs.readTextSync(flagPath).trim() !== '1') {
        return;
      }
      const statePath = `${dataDir}/window_state.json`;
      const tmpPath = `${statePath}.tmp`;
      const payload = JSON.stringify(state);
      const file = fs.openSync(tmpPath, fs.OpenMode.CREATE | fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
      try {
        fs.writeSync(file.fd, payload);
      } finally {
        fs.closeSync(file);
      }
      fs.renameSync(tmpPath, statePath);
    } catch {
      // Ignore non-critical window geometry persistence errors
    }
  }

  static clearRuntimeRefs(): void {
    HarmonyRuntimeHolder.mainWindow = null;
    HarmonyRuntimeHolder.abilityContext = null;
    HarmonyRuntimeHolder.pendingOpenQueue = [];
    HarmonyRuntimeHolder.privacyChangedCallback = null;
    HarmonyRuntimeHolder.openFileCallback = null;
    HarmonyRuntimeHolder.colorModeChangedCallback = null;
    HarmonyRuntimeHolder.localeChangedCallback = null;
    HarmonyRuntimeHolder.windowCloseRequestCallback = null;
    HarmonyRuntimeHolder.fileChangedCallback = null;
    HarmonyRuntimeHolder.hasUnsavedChanges = false;
    HarmonyRuntimeHolder.webCloseHandlerLive = false;
  }
}

/**
 * 注入到 ArkWeb 的 `window.__CLEARDIFF_HARMONY__` 鸿蒙电脑原生文件/目录与隐私合规桥接对象
 */
export class HarmonyBridge {
  readonly platform: string = 'harmonyos-pc';
  readonly appVersion: string = '1.12.0';
  private authorizedRoots: Set<string> = new Set<string>();
  private authorizedFiles: Set<string> = new Set<string>();
  private authorizedUris: Set<string> = new Set<string>();
  private posixToUri: Map<string, string> = new Map<string, string>();
  private persistedGrants: Map<string, PersistedGrantDto> = new Map<string, PersistedGrantDto>();
  private persistedRestored: boolean = false;
  private activationPromise: Promise<void> | null = null;
  private pendingRevokePromise: Promise<void> | null = null;
  private scanCancelled: boolean = false;
  private activeWatchers: Map<string, fs.Watcher> = new Map<string, fs.Watcher>();
  private watchDebounceTimers: Map<string, number> = new Map<string, number>();
  private readonly iapBridge: HuaweiIapBridge = new HuaweiIapBridge();

  getPlatform(): string {
    return 'harmonyos-pc';
  }

  getAppVersion(): string {
    return this.appVersion;
  }

  isSystemDarkMode(): boolean {
    return HarmonyRuntimeHolder.getSystemDarkMode();
  }

  getSystemLanguage(): string {
    return HarmonyRuntimeHolder.getSystemLanguage();
  }

  private getDataDir(): string | null {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) return null;
    const dataDir = `${ctx.filesDir}/ClearDiff-data`;
    try {
      if (!fs.accessSync(dataDir)) {
        fs.mkdirSync(dataDir);
      }
    } catch {
      try {
        fs.mkdirSync(dataDir);
      } catch {
        return null;
      }
    }
    return dataDir;
  }

  private writeAtomicText(filePath: string, text: string): boolean {
    const tmpPath = `${filePath}.tmp`;
    try {
      const file = fs.openSync(tmpPath, fs.OpenMode.CREATE | fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
      try {
        fs.writeSync(file.fd, text);
      } finally {
        fs.closeSync(file);
      }
      fs.renameSync(tmpPath, filePath);
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'writeAtomicText failed: %{private}s', String(err));
      try {
        fs.unlinkSync(tmpPath);
      } catch {
        // ignore cleanup error
      }
      return false;
    }
  }

  /** 读取用户是否已在首次启动时明确同意《用户协议》与《隐私政策》 */
  readPrivacyAccepted(): boolean {
    const dataDir = this.getDataDir();
    if (!dataDir) return false;
    const flagPath = `${dataDir}/privacy.flag`;
    try {
      if (!fs.accessSync(flagPath)) return false;
      return fs.readTextSync(flagPath).trim() === '1';
    } catch {
      return false;
    }
  }

  /**
   * 持久化记录用户隐私政策同意状态（仅由原生 PrivacyConsentGate 或 revokePrivacyConsent 调用，不暴露给 WebView JS）
   */
  writePrivacyAcceptedInternal(accepted: boolean): boolean {
    const dataDir = this.getDataDir();
    if (!dataDir) return false;
    const ok = this.writeAtomicText(`${dataDir}/privacy.flag`, accepted ? '1' : '0');
    if (ok) {
      HarmonyRuntimeHolder.notifyPrivacyChanged(accepted);
    }
    return ok;
  }

  /** 同步前端是否存在未保存修改，用于主窗口关闭前拦截确认 */
  setHasUnsavedChanges(dirty: boolean): void {
    HarmonyRuntimeHolder.setHasUnsavedChanges(Boolean(dirty));
  }

  private hasFolderAuthorizationCap(): boolean {
    try {
      return canIUse('SystemCapability.FileManagement.AppFileService.FolderAuthorization');
    } catch {
      return false;
    }
  }

  /** 等待任何进行中的权限撤销完成，避免重新同意隐私或激活授权时发生竞态 */
  async awaitPendingRevoke(): Promise<void> {
    const revoking = this.pendingRevokePromise;
    if (revoking) {
      try {
        await revoking;
      } catch {
        // ignore revocation completion error
      }
    }
  }

  private cleanErrorMessage(raw: string, fallback: string): string {
    const clean = raw.replace(/^(?:Error:\s*)+/i, '').trim();
    if (!clean) return fallback;
    if (clean.includes(' / ')) return clean;
    return `${fallback} (${clean})`;
  }

  private persistUriPermissionAsync(uri: string): void {
    if (!uri || !uri.startsWith('file://') || !this.hasFolderAuthorizationCap()) {
      return;
    }
    const executePersist = (): void => {
      const rwPolicy: fileShare.PolicyInfo = {
        uri,
        operationMode: fileShare.OperationMode.READ_MODE | fileShare.OperationMode.WRITE_MODE
      };
      fileShare.persistPermission([rwPolicy]).catch(() => {
        const roPolicy: fileShare.PolicyInfo = {
          uri,
          operationMode: fileShare.OperationMode.READ_MODE
        };
        fileShare.persistPermission([roPolicy]).catch(() => {
          // Ignore if URI does not support persistent authorization (e.g. read-only virtual mount)
        });
      });
    };
    const revoking = this.pendingRevokePromise;
    if (revoking) {
      revoking.catch(() => {}).then(() => {
        executePersist();
      });
    } else {
      executePersist();
    }
  }

  private async activateSinglePolicyAsync(uri: string): Promise<void> {
    const singleRw: fileShare.PolicyInfo = {
      uri,
      operationMode: fileShare.OperationMode.READ_MODE | fileShare.OperationMode.WRITE_MODE
    };
    try {
      await fileShare.activatePermission([singleRw]);
    } catch {
      const singleRo: fileShare.PolicyInfo = {
        uri,
        operationMode: fileShare.OperationMode.READ_MODE
      };
      try {
        await fileShare.activatePermission([singleRo]);
      } catch {
        // Ignore moved, deleted, or revoked URI
      }
    }
  }

  private async activatePersistedPoliciesAsync(uris: string[]): Promise<void> {
    if (uris.length === 0 || !this.hasFolderAuthorizationCap()) {
      return;
    }
    const rwPolicies: fileShare.PolicyInfo[] = [];
    for (let i = 0; i < uris.length; i++) {
      const policy: fileShare.PolicyInfo = {
        uri: uris[i],
        operationMode: fileShare.OperationMode.READ_MODE | fileShare.OperationMode.WRITE_MODE
      };
      rwPolicies.push(policy);
    }
    try {
      await fileShare.activatePermission(rwPolicies);
    } catch {
      // Fallback per URI so one moved/deleted or read-only item never blocks activating remaining grants
      const tasks: Promise<void>[] = [];
      for (let i = 0; i < uris.length; i++) {
        tasks.push(this.activateSinglePolicyAsync(uris[i]));
      }
      await Promise.allSettled(tasks);
    }
  }

  private async revokeSinglePolicyAsync(uri: string): Promise<void> {
    const singleRw: fileShare.PolicyInfo = {
      uri,
      operationMode: fileShare.OperationMode.READ_MODE | fileShare.OperationMode.WRITE_MODE
    };
    try {
      await fileShare.revokePermission([singleRw]);
    } catch {
      const singleRo: fileShare.PolicyInfo = {
        uri,
        operationMode: fileShare.OperationMode.READ_MODE
      };
      try {
        await fileShare.revokePermission([singleRo]);
      } catch {
        // Ignore already-revoked or invalid URI
      }
    }
  }

  private async deactivateSinglePolicyAsync(uri: string): Promise<void> {
    const singleRw: fileShare.PolicyInfo = {
      uri,
      operationMode: fileShare.OperationMode.READ_MODE | fileShare.OperationMode.WRITE_MODE
    };
    try {
      await fileShare.deactivatePermission([singleRw]);
    } catch {
      const singleRo: fileShare.PolicyInfo = {
        uri,
        operationMode: fileShare.OperationMode.READ_MODE
      };
      try {
        await fileShare.deactivatePermission([singleRo]);
      } catch {
        // Ignore already-deactivated or invalid URI
      }
    }
  }

  private async revokePersistedPoliciesAsync(uris: string[]): Promise<void> {
    if (uris.length === 0 || !this.hasFolderAuthorizationCap()) {
      return;
    }
    const rwPolicies: fileShare.PolicyInfo[] = [];
    for (let i = 0; i < uris.length; i++) {
      const policy: fileShare.PolicyInfo = {
        uri: uris[i],
        operationMode: fileShare.OperationMode.READ_MODE | fileShare.OperationMode.WRITE_MODE
      };
      rwPolicies.push(policy);
    }
    try {
      await fileShare.revokePermission(rwPolicies);
    } catch {
      const revokeTasks: Promise<void>[] = [];
      for (let i = 0; i < uris.length; i++) {
        revokeTasks.push(this.revokeSinglePolicyAsync(uris[i]));
      }
      await Promise.allSettled(revokeTasks);
    }
    try {
      await fileShare.deactivatePermission(rwPolicies);
    } catch {
      const deactivateTasks: Promise<void>[] = [];
      for (let i = 0; i < uris.length; i++) {
        deactivateTasks.push(this.deactivateSinglePolicyAsync(uris[i]));
      }
      await Promise.allSettled(deactivateTasks);
    }
  }

  private async ensurePersistedGrantsActivated(): Promise<void> {
    await this.awaitPendingRevoke();
    if (!this.persistedRestored) {
      this.restorePersistedGrants();
    }
    const pending = this.activationPromise;
    if (pending) {
      try {
        await pending;
      } catch {
        // Never block caller on persisted-grant activation failures
      }
    }
  }

  private savePersistedGrantsManifest(): void {
    if (!this.readPrivacyAccepted()) return;
    const dataDir = this.getDataDir();
    if (!dataDir) return;
    const list: PersistedGrantDto[] = [];
    this.persistedGrants.forEach((v) => list.push(v));
    list.sort((a: PersistedGrantDto, b: PersistedGrantDto) => b.savedAt - a.savedAt);
    const trimmed = list.slice(0, MAX_PERSISTED_GRANTS);
    if (trimmed.length < list.length) {
      this.persistedGrants.clear();
      for (let i = 0; i < trimmed.length; i++) {
        this.persistedGrants.set(trimmed[i].posix, trimmed[i]);
      }
    }
    this.writeAtomicText(`${dataDir}/persisted_grants.json`, JSON.stringify(trimmed));
  }

  private recordPersistedGrant(uriOrPath: string, posix: string, isDir: boolean): void {
    if (!uriOrPath.startsWith('file://') || !posix || this.isPrivateOrSystemPath(posix)) {
      return;
    }
    const item: PersistedGrantDto = {
      uri: uriOrPath,
      posix,
      isDir,
      savedAt: Date.now()
    };
    this.persistedGrants.set(posix, item);
    this.savePersistedGrantsManifest();
    this.persistUriPermissionAsync(uriOrPath);
  }

  /** 启动后（用户已同意隐私政策）自动激活上次持久化的文件/目录访问授权，保障最近记录重启可用 */
  restorePersistedGrants(): void {
    if (this.persistedRestored || !this.readPrivacyAccepted()) {
      return;
    }
    this.persistedRestored = true;
    const dataDir = this.getDataDir();
    if (!dataDir) return;
    const manifestPath = `${dataDir}/persisted_grants.json`;
    try {
      if (!fs.accessSync(manifestPath)) return;
      const raw = fs.readTextSync(manifestPath);
      const parsed = JSON.parse(raw) as PersistedGrantDto[];
      if (!Array.isArray(parsed) || parsed.length === 0) return;
      const urisToActivate: string[] = [];
      for (let i = 0; i < parsed.length && i < MAX_PERSISTED_GRANTS; i++) {
        const g = parsed[i];
        if (!g || typeof g.uri !== 'string' || typeof g.posix !== 'string') continue;
        if (!g.uri.startsWith('file://')) continue;
        const cleanPosix = this.normalizePosixPath(g.posix);
        if (!cleanPosix || this.isPrivateOrSystemPath(cleanPosix)) continue;
        this.persistedGrants.set(cleanPosix, {
          uri: g.uri,
          posix: cleanPosix,
          isDir: Boolean(g.isDir),
          savedAt: typeof g.savedAt === 'number' ? g.savedAt : Date.now()
        });
        this.authorizedUris.add(g.uri);
        this.posixToUri.set(cleanPosix, g.uri);
        if (g.isDir) {
          this.authorizedRoots.add(cleanPosix);
        } else {
          this.authorizedFiles.add(cleanPosix);
        }
        urisToActivate.push(g.uri);
      }
      if (urisToActivate.length > 0) {
        const revoking = this.pendingRevokePromise;
        this.activationPromise = revoking
          ? revoking.catch(() => {}).then((): Promise<void> => this.activatePersistedPoliciesAsync(urisToActivate))
          : this.activatePersistedPoliciesAsync(urisToActivate);
      }
      hilog.info(DOMAIN, TAG, 'Restored %{public}d persisted file/folder grant(s)', urisToActivate.length);
    } catch (err) {
      hilog.warn(DOMAIN, TAG, 'restorePersistedGrants skipped: %{private}s', String(err));
    }
  }

  /** 撤回隐私同意：撤销已持久化文件授权、清除本地会话与窗口状态并切回首次启动隐私确认页 */
  revokePrivacyConsent(): boolean {
    this.unwatchLocalPaths();
    HarmonyRuntimeHolder.setPendingFileUri(null);
    HarmonyRuntimeHolder.setHasUnsavedChanges(false);
    this.activationPromise = null;
    if (this.persistedGrants.size > 0 && this.hasFolderAuthorizationCap()) {
      const urisToRevoke: string[] = [];
      this.persistedGrants.forEach((g: PersistedGrantDto) => {
        urisToRevoke.push(g.uri);
      });
      const prevRevoke = this.pendingRevokePromise;
      const revokeTask: Promise<void> = (prevRevoke ? prevRevoke.catch(() => {}) : Promise.resolve())
        .then((): Promise<void> => this.revokePersistedPoliciesAsync(urisToRevoke))
        .catch(() => {
          // ignore revocation error
        });
      this.pendingRevokePromise = revokeTask;
      revokeTask.finally(() => {
        if (this.pendingRevokePromise === revokeTask) {
          this.pendingRevokePromise = null;
        }
      });
    }
    this.persistedGrants.clear();
    this.persistedRestored = false;
    this.authorizedRoots.clear();
    this.authorizedFiles.clear();
    this.authorizedUris.clear();
    this.posixToUri.clear();
    const dataDir = this.getDataDir();
    if (dataDir) {
      const toRemove = ['sessions.json', 'persisted_grants.json', 'window_state.json'];
      for (let i = 0; i < toRemove.length; i++) {
        const target = `${dataDir}/${toRemove[i]}`;
        try {
          if (fs.accessSync(target)) {
            fs.unlinkSync(target);
          }
        } catch {
          // ignore cleanup error
        }
      }
    }
    return this.writePrivacyAcceptedInternal(false);
  }

  /** 优雅退出应用（用于隐私协议「暂不同意并退出」及崩溃恢复页退出） */
  async exitApp(): Promise<void> {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) return;
    try {
      await ctx.terminateSelf();
    } catch {
      // ignore exit error
    }
  }

  private detectIsDirectory(uri: string): boolean {
    const posix = this.normalizePosixPath(this.toFsPath(uri));
    if (posix) {
      try {
        const st = fs.statSync(posix);
        return st.isDirectory();
      } catch {
        // Fallback to lstatSync / listFileSync probe
      }
      try {
        const st = fs.lstatSync(posix);
        return st.isDirectory();
      } catch {
        // Fallback to listFileSync probe
      }
      try {
        fs.listFileSync(posix);
        return true;
      } catch {
        // Fallback to URI open probe
      }
    }
    if (uri.startsWith('file://')) {
      let opened: fs.File | null = null;
      try {
        opened = fs.openSync(uri, fs.OpenMode.READ_ONLY);
        return fs.statSync(opened.fd).isDirectory();
      } catch {
        return false;
      } finally {
        if (opened) {
          this.safeClose(opened);
        }
      }
    }
    return false;
  }

  /** 消费并授权右键菜单/分享/打开方式传入的单/多文件或文件夹列表 */
  consumePendingOpenPayloadJson(): string {
    const payload = HarmonyRuntimeHolder.takePendingOpenPayload();
    if (!payload || payload.uris.length === 0) {
      return '';
    }
    const items: ResolvedOpenItem[] = [];
    for (let i = 0; i < payload.uris.length; i++) {
      const uri = payload.uris[i];
      const isDir = this.detectIsDirectory(uri);
      const displayPath = isDir ? this.grantFolderAccess(uri) : this.grantFileAccess(uri);
      if (displayPath) {
        items.push({ path: displayPath, isDir });
      }
    }
    if (items.length === 0) return '';
    const dto: ResolvedOpenPayloadDto = {
      items,
      menuHandler: payload.menuHandler
    };
    return JSON.stringify(dto);
  }

  /** 消费并授权系统文件管理器「打开方式」传入的单个待对比文件 URI */
  consumePendingOpenFile(): string {
    const uri = HarmonyRuntimeHolder.takePendingFileUri();
    if (!uri) return '';
    const isDir = this.detectIsDirectory(uri);
    return isDir ? this.grantFolderAccess(uri) : this.grantFileAccess(uri);
  }

  private normalizePosixPath(raw: string): string {
    const trimmed = raw.trim();
    if (!trimmed || trimmed.includes('\0') || trimmed.includes('\\') || /[\u0000-\u001f\u007f]/.test(trimmed)) {
      return '';
    }
    const clean = trimmed.length > 1 ? trimmed.replace(/\/+$/, '') : trimmed;
    const segments = clean.split('/');
    for (const seg of segments) {
      if (seg === '..' || seg === '.') {
        return '';
      }
    }
    return clean;
  }

  private validateSingleName(rawName: string): string {
    const clean = typeof rawName === 'string' ? rawName.trim() : '';
    if (
      !clean ||
      clean.length > MAX_ENTRY_NAME_LEN ||
      clean === '.' ||
      clean === '..' ||
      clean.includes('/') ||
      clean.includes('\\') ||
      /[\u0000-\u001f\u007f]/.test(clean)
    ) {
      throw new Error('名称不合法（不得为空、包含路径分隔符或控制字符） / Invalid name (must not be empty or contain path separators or control characters)');
    }
    return clean;
  }

  private isPrivateOrSystemPath(posixPath: string): boolean {
    if (!posixPath) return true;
    const lower = posixPath.toLowerCase();
    const blockedPrefixes = [
      '/proc',
      '/sys',
      '/dev',
      '/etc',
      '/data/storage',
      '/data/app',
      '/system',
      '/vendor'
    ];
    for (const p of blockedPrefixes) {
      if (lower === p || lower.startsWith(`${p}/`)) {
        return true;
      }
    }
    const ctx = HarmonyRuntimeHolder.getContext();
    if (ctx) {
      const appDirs = [
        ctx.filesDir,
        ctx.cacheDir,
        ctx.tempDir,
        ctx.preferencesDir,
        ctx.databaseDir,
        ctx.bundleCodeDir,
        ctx.distributedFilesDir
      ]
        .filter((d) => typeof d === 'string' && d.length > 0)
        .map((d) => d.replace(/\/+$/, '').toLowerCase());
      for (const dir of appDirs) {
        if (lower === dir || lower.startsWith(`${dir}/`)) {
          return true;
        }
      }
    }
    return false;
  }

  private grantFileAccess(uriOrPath: string): string {
    if (!uriOrPath) return '';
    const posix = this.normalizePosixPath(this.toFsPath(uriOrPath));
    if (!posix || this.isPrivateOrSystemPath(posix)) {
      return '';
    }
    this.authorizedUris.add(uriOrPath);
    this.authorizedFiles.add(posix);
    if (uriOrPath.startsWith('file://')) {
      this.posixToUri.set(posix, uriOrPath);
      this.recordPersistedGrant(uriOrPath, posix, false);
    }
    return posix;
  }

  private grantFolderAccess(uriOrPath: string): string {
    if (!uriOrPath) return '';
    const posix = this.normalizePosixPath(this.toFsPath(uriOrPath));
    if (!posix || this.isPrivateOrSystemPath(posix)) {
      return '';
    }
    this.authorizedUris.add(uriOrPath);
    this.authorizedRoots.add(posix);
    if (uriOrPath.startsWith('file://')) {
      this.posixToUri.set(posix, uriOrPath);
      this.recordPersistedGrant(uriOrPath, posix, true);
    }
    return posix;
  }

  private resolveUriForPosix(posixPath: string): string {
    const direct = this.posixToUri.get(posixPath);
    if (direct) return direct;
    let derived = '';
    this.posixToUri.forEach((rootUri, rootPosix) => {
      if (!derived && posixPath.startsWith(`${rootPosix}/`)) {
        const rel = posixPath.slice(rootPosix.length + 1);
        const encodedRel = rel
          .split('/')
          .map((seg) => encodeURIComponent(seg))
          .join('/');
        const base = rootUri.endsWith('/') ? rootUri.slice(0, -1) : rootUri;
        derived = `${base}/${encodedRel}`;
      }
    });
    return derived;
  }

  private resolveAuthorizedPath(uriOrPath: string): string {
    if (!this.persistedRestored) {
      this.restorePersistedGrants();
    }
    const raw = typeof uriOrPath === 'string' ? uriOrPath.trim() : '';
    if (!raw || raw.includes('\0') || /[\u0000-\u001f\u007f]/.test(raw)) {
      throw new Error('路径无效 / Invalid path');
    }
    const posix = this.normalizePosixPath(this.toFsPath(raw));
    if (!posix || this.isPrivateOrSystemPath(posix)) {
      throw new Error('该位置受系统保护，无法访问 / This location is protected and cannot be accessed');
    }
    if (this.authorizedUris.has(raw) || this.authorizedFiles.has(posix)) {
      return posix;
    }
    let matchedRoot = '';
    this.authorizedRoots.forEach((root) => {
      if (!matchedRoot && (posix === root || posix.startsWith(`${root}/`))) {
        matchedRoot = root;
      }
    });
    if (!matchedRoot) {
      throw new Error('请点击「浏览...」通过系统文件/目录选择器授权该路径 / Access denied: please select via system picker');
    }
    // Walk relative segments under matchedRoot checking lstatSync to block symlink escape
    if (posix.length > matchedRoot.length) {
      const rel = posix.slice(matchedRoot.length + 1);
      let cur = matchedRoot;
      for (const seg of rel.split('/')) {
        if (!seg) continue;
        cur = `${cur}/${seg}`;
        try {
          const st = fs.lstatSync(cur);
          if (st.isSymbolicLink()) {
            throw new Error('访问被拒绝：已阻止符号链接越权访问 / Access denied: symlink traversal blocked');
          }
        } catch (err) {
          if (String(err).includes('symlink')) {
            throw new Error('访问被拒绝：已阻止符号链接越权访问 / Access denied: symlink traversal blocked');
          }
          // Non-existent target leaf (e.g., copy destination) — stop walking
          break;
        }
      }
    }
    return posix;
  }

  private toArrayBufferView(bytes: Uint8Array): ArrayBuffer {
    if (bytes.byteOffset === 0 && bytes.byteLength === bytes.buffer.byteLength) {
      return bytes.buffer;
    }
    return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
  }

  readStorage(): string {
    if (!this.readPrivacyAccepted()) return '';
    const dataDir = this.getDataDir();
    if (!dataDir) return '';
    const filePath = `${dataDir}/sessions.json`;
    try {
      if (!fs.accessSync(filePath)) return '';
      return fs.readTextSync(filePath);
    } catch {
      return '';
    }
  }

  writeStorage(json: string): boolean {
    if (!this.readPrivacyAccepted()) return false;
    if (typeof json !== 'string' || json.length > MAX_STORAGE_BYTES) {
      return false;
    }
    const dataDir = this.getDataDir();
    if (!dataDir) return false;
    return this.writeAtomicText(`${dataDir}/sessions.json`, json);
  }

  async pickFile(_title: string): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) return '';
    try {
      const opts = new picker.DocumentSelectOptions();
      opts.maxSelectNumber = 1;
      const docPicker = new picker.DocumentViewPicker(ctx);
      const uris = await docPicker.select(opts);
      const picked = uris && uris.length > 0 ? uris[0] : '';
      if (!picked) return '';
      const displayPath = this.grantFileAccess(picked);
      hilog.info(DOMAIN, TAG, 'pickFile selected: %{private}s', displayPath);
      return displayPath;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'pickFile failed: %{private}s', String(err));
      return '';
    }
  }

  async pickFolder(_title: string): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) return '';
    try {
      const opts = new picker.DocumentSelectOptions();
      opts.selectMode = picker.DocumentSelectMode.FOLDER;
      opts.maxSelectNumber = 1;
      const docPicker = new picker.DocumentViewPicker(ctx);
      const uris = await docPicker.select(opts);
      const picked = uris && uris.length > 0 ? uris[0] : '';
      if (!picked) return '';
      const displayPath = this.grantFolderAccess(picked);
      hilog.info(DOMAIN, TAG, 'pickFolder selected: %{private}s', displayPath);
      return displayPath;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'pickFolder failed: %{private}s', String(err));
      return '';
    }
  }

  private toFsPath(uriOrPath: string): string {
    const raw = typeof uriOrPath === 'string' ? uriOrPath.trim() : '';
    if (!raw) return '';
    if (raw.startsWith('file://')) {
      try {
        return new fileUri.FileUri(raw).path;
      } catch {
        const stripped = raw.replace(/^file:\/\/[^/]*/, '');
        try {
          return decodeURIComponent(stripped);
        } catch {
          return stripped;
        }
      }
    }
    return raw;
  }

  private ensureDirRecursive(dirPath: string): void {
    if (!dirPath) return;
    try {
      if (fs.accessSync(dirPath)) return;
    } catch {
      // continue to create
    }
    try {
      fs.mkdirSync(dirPath, true);
      return;
    } catch {
      // fallback segment-by-segment creation
    }
    const parts = dirPath.split('/').filter((s) => s.length > 0);
    let cur = dirPath.startsWith('/') ? '' : '.';
    for (const part of parts) {
      cur = `${cur}/${part}`;
      try {
        if (!fs.accessSync(cur)) {
          fs.mkdirSync(cur);
        }
      } catch {
        try {
          fs.mkdirSync(cur);
        } catch {
          // ignore already-existing or intermediate permission errors
        }
      }
    }
  }

  private ensureParentDir(filePath: string): void {
    const idx = filePath.lastIndexOf('/');
    if (idx > 0) {
      this.ensureDirRecursive(filePath.slice(0, idx));
    }
  }

  private openWithFallback(uriOrPath: string, mode: number): fs.File {
    const posix = this.toFsPath(uriOrPath);
    const mappedUri = posix ? this.resolveUriForPosix(posix) : '';
    const candidates: string[] = [];
    if (mappedUri) candidates.push(mappedUri);
    if (uriOrPath && !candidates.includes(uriOrPath)) candidates.push(uriOrPath);
    if (posix && !candidates.includes(posix)) candidates.push(posix);

    let lastErr = '无法打开文件 / Failed to open file';
    for (const target of candidates) {
      try {
        return fs.openSync(target, mode);
      } catch (err) {
        lastErr = String(err);
      }
    }
    throw new Error(lastErr);
  }

  private safeClose(file: fs.File): void {
    try {
      fs.closeSync(file);
    } catch {
      // ignore close error
    }
  }

  private async writeAllFd(fd: number, payload: ArrayBuffer): Promise<void> {
    const WRITE_CHUNK = 1024 * 1024;
    if (payload.byteLength > 0) {
      let written = 0;
      while (written < payload.byteLength) {
        const end = Math.min(payload.byteLength, written + WRITE_CHUNK);
        const chunk: ArrayBuffer =
          written === 0 && end === payload.byteLength ? payload : payload.slice(written, end);
        let n = 0;
        try {
          n = await fs.write(fd, chunk, { length: end - written });
        } catch (err) {
          const detail = err instanceof Error ? err.message : String(err);
          throw new Error(`${MSG_CANNOT_WRITE} (${detail})`);
        }
        if (n <= 0) {
          throw new Error(MSG_CANNOT_WRITE);
        }
        written += n;
      }
    }
    try {
      fs.fsyncSync(fd);
    } catch {
      // ignore fsync failure
    }
  }

  /** 以只读方式打开已授权文件；失败时抛出双语友好提示 */
  private openAuthorized(uriOrPath: string, mode: number, failMessage: string): fs.File {
    const posix = this.resolveAuthorizedPath(uriOrPath);
    const openTarget = uriOrPath.startsWith('file://') ? uriOrPath : posix;
    try {
      return this.openWithFallback(openTarget, mode);
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'open failed: %{private}s', String(err));
      throw new Error(failMessage);
    }
  }

  async readFileBase64(uriOrPath: string): Promise<string> {
    await this.ensurePersistedGrantsActivated();
    const file = this.openAuthorized(uriOrPath, fs.OpenMode.READ_ONLY, MSG_CANNOT_READ);
    let tooLarge = false;
    try {
      const stat = await fs.stat(file.fd);
      if (stat.size > MAX_BRIDGE_READ_BYTES) {
        tooLarge = true;
        throw new Error(tooLargeMessage(stat.size));
      }
      if (stat.size === 0) {
        return '';
      }
      const out = new Uint8Array(stat.size);
      let offset = 0;
      const chunkSize = Math.min(stat.size, 1024 * 1024);
      const chunkBuf = new ArrayBuffer(chunkSize);
      while (offset < stat.size) {
        const readLen = await fs.read(file.fd, chunkBuf, { offset, length: Math.min(chunkSize, stat.size - offset) });
        if (readLen <= 0) break;
        out.set(new Uint8Array(chunkBuf, 0, readLen), offset);
        offset += readLen;
      }
      const helper = new util.Base64Helper();
      return helper.encodeToStringSync(out.subarray(0, offset));
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'readFileBase64 failed: %{private}s', String(err));
      if (tooLarge && err instanceof Error) {
        throw err;
      }
      throw new Error(MSG_CANNOT_READ);
    } finally {
      this.safeClose(file);
    }
  }

  async statFileJson(uriOrPath: string): Promise<string> {
    await this.ensurePersistedGrantsActivated();
    const file = this.openAuthorized(uriOrPath, fs.OpenMode.READ_ONLY, MSG_CANNOT_READ);
    try {
      const stat = await fs.stat(file.fd);
      const dto: FileStatDto = {
        size: stat.size,
        modifiedMs: stat.mtime * 1000,
        isDir: stat.isDirectory()
      };
      return JSON.stringify(dto);
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'statFileJson failed: %{private}s', String(err));
      throw new Error(MSG_CANNOT_READ);
    } finally {
      this.safeClose(file);
    }
  }

  async readFileSliceBase64(uriOrPath: string, offset: number, length: number): Promise<string> {
    await this.ensurePersistedGrantsActivated();
    const safeOffset = Math.max(0, Math.floor(Number(offset) || 0));
    const safeLen = Math.min(MAX_BRIDGE_SLICE_BYTES, Math.max(0, Math.floor(Number(length) || 0)));
    if (safeLen === 0) return '';
    const file = this.openAuthorized(uriOrPath, fs.OpenMode.READ_ONLY, MSG_CANNOT_READ);
    try {
      const stat = await fs.stat(file.fd);
      if (safeOffset >= stat.size) return '';
      const toRead = Math.min(safeLen, stat.size - safeOffset);
      const buf = new ArrayBuffer(toRead);
      const readLen = await fs.read(file.fd, buf, { offset: safeOffset, length: toRead });
      if (readLen <= 0) return '';
      const helper = new util.Base64Helper();
      return helper.encodeToStringSync(new Uint8Array(buf, 0, readLen));
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'readFileSliceBase64 failed: %{private}s', String(err));
      throw new Error(MSG_CANNOT_READ);
    } finally {
      this.safeClose(file);
    }
  }

  /** 分块读取文件（单次上限 4 MB），返回 Base64、本次读取字节数、总大小与 EOF 标记 */
  async readFileChunkBase64(uriOrPath: string, offset: number, length: number): Promise<FileChunkDto> {
    await this.ensurePersistedGrantsActivated();
    const safeOffset = Math.max(0, Math.floor(Number(offset) || 0));
    const safeLen = Math.min(MAX_BRIDGE_CHUNK_BYTES, Math.max(0, Math.floor(Number(length) || 0)));
    const file = this.openAuthorized(uriOrPath, fs.OpenMode.READ_ONLY, MSG_CANNOT_READ);
    try {
      const stat = await fs.stat(file.fd);
      const fileSize = stat.size;
      if (safeLen === 0 || safeOffset >= fileSize) {
        const emptyDto: FileChunkDto = {
          base64: '',
          bytesRead: 0,
          fileSize,
          eof: safeOffset >= fileSize
        };
        return emptyDto;
      }
      const toRead = Math.min(safeLen, fileSize - safeOffset);
      const out = new Uint8Array(toRead);
      let totalRead = 0;
      const subChunkSize = Math.min(toRead, 1024 * 1024);
      const subBuf = new ArrayBuffer(subChunkSize);
      while (totalRead < toRead) {
        const want = Math.min(subChunkSize, toRead - totalRead);
        const n = await fs.read(file.fd, subBuf, { offset: safeOffset + totalRead, length: want });
        if (n <= 0) break;
        out.set(new Uint8Array(subBuf, 0, n), totalRead);
        totalRead += n;
      }
      const helper = new util.Base64Helper();
      const base64 = totalRead > 0 ? helper.encodeToStringSync(out.subarray(0, totalRead)) : '';
      const dto: FileChunkDto = {
        base64,
        bytesRead: totalRead,
        fileSize,
        eof: safeOffset + totalRead >= fileSize || totalRead === 0
      };
      return dto;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'readFileChunkBase64 failed: %{private}s', String(err));
      throw new Error(MSG_CANNOT_READ);
    } finally {
      this.safeClose(file);
    }
  }

  /** 分块写入文件（单次上限 4 MB），支持指定偏移量写入与可选截断 */
  async writeFileChunkBase64(uriOrPath: string, offset: number, contentBase64: string, truncate: boolean): Promise<number> {
    await this.ensurePersistedGrantsActivated();
    const rawOffset = Number(offset);
    if (!Number.isFinite(rawOffset) || rawOffset < 0 || Math.floor(rawOffset) !== rawOffset) {
      throw new Error('分块写入偏移量无效 / Invalid chunk write offset');
    }
    const safeOffset = rawOffset;
    if (typeof contentBase64 !== 'string' || contentBase64.length > Math.ceil(MAX_BRIDGE_CHUNK_BYTES * 4 / 3) + 16) {
      throw new Error('单次分块写入超过 4 MB 上限 / Chunk write exceeds the 4 MB limit');
    }
    let bytes: Uint8Array;
    try {
      const helper = new util.Base64Helper();
      bytes = contentBase64.length > 0 ? helper.decodeSync(contentBase64) : new Uint8Array(0);
    } catch {
      throw new Error('分块内容编码无效 / Invalid chunk Base64 payload');
    }
    if (bytes.byteLength > MAX_BRIDGE_CHUNK_BYTES) {
      throw new Error('单次分块写入超过 4 MB 上限 / Chunk write exceeds the 4 MB limit');
    }
    const posix = this.resolveAuthorizedPath(uriOrPath);
    if (!uriOrPath.startsWith('file://') && posix) {
      this.ensureParentDir(posix);
    }
    const openTarget = uriOrPath.startsWith('file://') ? uriOrPath : posix;
    const shouldTruncateOnOpen = Boolean(truncate) && safeOffset === 0;
    const mode = shouldTruncateOnOpen
      ? (fs.OpenMode.CREATE | fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC)
      : (fs.OpenMode.CREATE | fs.OpenMode.READ_WRITE);
    const file = this.openWithFallback(openTarget, mode);
    try {
      const st = await fs.stat(file.fd);
      if (safeOffset > st.size + MAX_BRIDGE_WRITE_BYTES) {
        throw new Error('写入偏移量超出允许范围 / Write offset exceeds allowed range');
      }
      let written = 0;
      if (bytes.byteLength > 0) {
        const payload = this.toArrayBufferView(bytes);
        const subChunkSize = 1024 * 1024;
        while (written < payload.byteLength) {
          const end = Math.min(payload.byteLength, written + subChunkSize);
          const sub = written === 0 && end === payload.byteLength ? payload : payload.slice(written, end);
          const n = await fs.write(file.fd, sub, { offset: safeOffset + written, length: end - written });
          if (n <= 0) {
            throw new Error(MSG_CANNOT_WRITE);
          }
          written += n;
        }
      }
      if (Boolean(truncate) && safeOffset > 0) {
        fs.truncateSync(file.fd, safeOffset + written);
      }
      try {
        fs.fsyncSync(file.fd);
      } catch {
        // ignore fsync failure
      }
      return written;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'writeFileChunkBase64 failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, MSG_CANNOT_WRITE));
    } finally {
      this.safeClose(file);
    }
  }

  /** 请求取消当前进行中的目录扫描 */
  cancelCurrentScan(): boolean {
    this.scanCancelled = true;
    return true;
  }

  /** 查询当前是否处于已取消扫描状态 */
  isScanCancelled(): boolean {
    return this.scanCancelled;
  }

  /** 重置扫描取消标记，用于发起新一轮目录扫描前 */
  resetScanCancel(): void {
    this.scanCancelled = false;
  }

  /** 批量查询已授权路径的快速 mtime 与大小元信息（用于文件变更监听） */
  statPaths(pathsJson: string): string {
    if (!this.persistedRestored) {
      this.restorePersistedGrants();
    }
    let parsed: string[] = [];
    try {
      const raw = JSON.parse(pathsJson) as string[];
      if (Array.isArray(raw)) {
        parsed = raw;
      }
    } catch {
      return '[]';
    }
    const results: PathStatItemDto[] = [];
    const limit = Math.min(parsed.length, MAX_STAT_PATHS);
    for (let i = 0; i < limit; i++) {
      const rawPath = typeof parsed[i] === 'string' ? parsed[i] : '';
      if (!rawPath) continue;
      let item: PathStatItemDto = {
        path: rawPath,
        exists: false,
        size: 0,
        modifiedMs: 0,
        isDir: false
      };
      try {
        const posix = this.resolveAuthorizedPath(rawPath);
        const st = fs.lstatSync(posix);
        if (!st.isSymbolicLink()) {
          const isDir = st.isDirectory();
          item = {
            path: rawPath,
            exists: true,
            size: isDir ? 0 : st.size,
            modifiedMs: st.mtime * 1000,
            isDir
          };
        }
      } catch {
        // Missing, moved, or unauthorized path -> report exists: false
      }
      results.push(item);
    }
    return JSON.stringify(results);
  }

  /**
   * 就地修补文件字节（不截断、不整体重写）：patchesJson 为 [{offset, bytesBase64}] 数组。
   * 写入位置超过文件末尾时按原语义扩展文件（与整体写回一致），但拒绝远超文件末尾的异常偏移。
   */
  async patchFileBytes(uriOrPath: string, patchesJson: string): Promise<boolean> {
    await this.ensurePersistedGrantsActivated();
    if (typeof patchesJson !== 'string' || patchesJson.length > Math.ceil(MAX_BRIDGE_WRITE_BYTES * 4 / 3) * 2) {
      throw new Error('修改内容过多，请分批保存 / Too many changes — please save in smaller batches');
    }
    let parsed: BytePatchDto[] = [];
    try {
      parsed = JSON.parse(patchesJson) as BytePatchDto[];
    } catch {
      throw new Error('修改内容格式无效 / Invalid change data');
    }
    if (!Array.isArray(parsed) || parsed.length > MAX_PATCH_RUNS) {
      throw new Error('修改内容格式无效 / Invalid change data');
    }
    if (parsed.length === 0) return true;
    const helper = new util.Base64Helper();
    const offsets: number[] = [];
    const buffers: ArrayBuffer[] = [];
    let totalBytes = 0;
    let maxEnd = 0;
    for (let i = 0; i < parsed.length; i++) {
      const item = parsed[i];
      const off = Number(item.offset);
      if (!Number.isFinite(off) || off < 0 || Math.floor(off) !== off || typeof item.bytesBase64 !== 'string') {
        throw new Error('修改内容格式无效 / Invalid change data');
      }
      const bytes = helper.decodeSync(item.bytesBase64);
      totalBytes += bytes.byteLength;
      if (totalBytes > MAX_BRIDGE_WRITE_BYTES) {
        throw new Error('修改内容过多，请分批保存 / Too many changes — please save in smaller batches');
      }
      if (bytes.byteLength === 0) continue;
      offsets.push(off);
      buffers.push(this.toArrayBufferView(bytes));
      maxEnd = Math.max(maxEnd, off + bytes.byteLength);
    }
    const file = this.openAuthorized(uriOrPath, fs.OpenMode.READ_WRITE, MSG_CANNOT_WRITE);
    try {
      const stat = fs.statSync(file.fd);
      if (maxEnd > stat.size + MAX_BRIDGE_WRITE_BYTES) {
        throw new Error('修改位置超出文件范围 / Change position is beyond the end of the file');
      }
      const PATCH_CHUNK = 1024 * 1024;
      for (let i = 0; i < buffers.length; i++) {
        const buf = buffers[i];
        let written = 0;
        while (written < buf.byteLength) {
          const end = Math.min(buf.byteLength, written + PATCH_CHUNK);
          const chunk = written === 0 && end === buf.byteLength ? buf : buf.slice(written, end);
          const n = await fs.write(file.fd, chunk, { offset: offsets[i] + written, length: end - written });
          if (n <= 0) {
            throw new Error(MSG_CANNOT_WRITE);
          }
          written += n;
        }
        if ((i & 31) === 31) {
          await this.yieldToEventLoop();
        }
      }
      try {
        fs.fsyncSync(file.fd);
      } catch {
        // ignore fsync failure
      }
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'patchFileBytes failed: %{private}s', String(err));
      const msg = err instanceof Error ? err.message : '';
      if (msg.includes(' / ')) {
        throw new Error(msg);
      }
      throw new Error(MSG_CANNOT_WRITE);
    } finally {
      this.safeClose(file);
    }
  }

  private hasAuthorizedParentDir(posix: string): boolean {
    const slashIdx = posix.lastIndexOf('/');
    if (slashIdx <= 0) return false;
    const parent = posix.slice(0, slashIdx);
    let matched = false;
    this.authorizedRoots.forEach((root: string) => {
      if (!matched && (parent === root || parent.startsWith(`${root}/`))) {
        matched = true;
      }
    });
    return matched;
  }

  async writeFileBase64(uriOrPath: string, contentBase64: string): Promise<boolean> {
    await this.ensurePersistedGrantsActivated();
    try {
      const posix = this.resolveAuthorizedPath(uriOrPath);
      if (typeof contentBase64 !== 'string' || contentBase64.length > Math.ceil(MAX_BRIDGE_WRITE_BYTES * 4 / 3) + 16) {
        throw new Error(MSG_WRITE_TOO_LARGE);
      }
      const helper = new util.Base64Helper();
      const bytes = helper.decodeSync(contentBase64);
      if (bytes.byteLength > MAX_BRIDGE_WRITE_BYTES) {
        throw new Error(MSG_WRITE_TOO_LARGE);
      }
      const payload: ArrayBuffer = this.toArrayBufferView(bytes);
      if (this.hasAuthorizedParentDir(posix)) {
        this.ensureParentDir(posix);
        const slashIdx = posix.lastIndexOf('/');
        const parentDir = posix.slice(0, slashIdx);
        let tmpPath = '';
        for (let attempt = 0; attempt < 3; attempt++) {
          const candidate = `${parentDir}/.cleardiff-tmp-${util.generateRandomUUID(false)}`;
          let exists = false;
          try {
            fs.lstatSync(candidate);
            exists = true;
          } catch {
            exists = false;
          }
          if (!exists) {
            tmpPath = candidate;
            break;
          }
        }
        if (!tmpPath) {
          throw new Error(MSG_CANNOT_WRITE);
        }
        let tmpFile: fs.File | null = null;
        let tmpCreated = false;
        try {
          // HarmonyOS SDK OpenMode has no O_EXCL; combine CSPRNG UUID + lstatSync pre-check + NOFOLLOW + WRITE_ONLY
          tmpFile = fs.openSync(
            tmpPath,
            fs.OpenMode.CREATE | fs.OpenMode.WRITE_ONLY | fs.OpenMode.NOFOLLOW
          );
          tmpCreated = true;
          await this.writeAllFd(tmpFile.fd, payload);
          this.safeClose(tmpFile);
          tmpFile = null;
          fs.renameSync(tmpPath, posix);
          return true;
        } catch (atomicErr) {
          if (tmpFile) {
            this.safeClose(tmpFile);
            tmpFile = null;
          }
          if (tmpCreated) {
            try {
              fs.unlinkSync(tmpPath);
            } catch {
              // ignore temp cleanup error
            }
          }
          const atomicRaw = atomicErr instanceof Error ? atomicErr.message : String(atomicErr);
          throw new Error(this.cleanErrorMessage(atomicRaw, MSG_CANNOT_WRITE));
        }
      }
      if (!uriOrPath.startsWith('file://') && posix) {
        this.ensureParentDir(posix);
      }
      const openTarget = uriOrPath.startsWith('file://') ? uriOrPath : posix;
      const file = this.openWithFallback(openTarget, fs.OpenMode.CREATE | fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC);
      try {
        await this.writeAllFd(file.fd, payload);
      } finally {
        this.safeClose(file);
      }
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'writeFileBase64 failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, MSG_CANNOT_WRITE));
    }
  }

  private async yieldToEventLoop(): Promise<void> {
    await new Promise<void>((resolve) => {
      setTimeout(() => {
        resolve();
      }, 0);
    });
  }

  private async walkDir(
    rootDir: string,
    curRel: string,
    out: DirScanEntry[],
    depth: number,
    visited: Set<string>,
    state: DirWalkState,
  ): Promise<void> {
    if (this.scanCancelled) {
      throw new Error('已取消扫描 / Comparison cancelled');
    }
    if (depth > MAX_WALK_DEPTH) {
      state.truncated = true;
      return;
    }
    if (out.length >= MAX_WALK_ENTRIES) {
      state.truncated = true;
      return;
    }
    const target = curRel ? `${rootDir}/${curRel}` : rootDir;
    if (visited.has(target)) return;
    visited.add(target);
    let names: string[];
    try {
      names = await fs.listFile(target);
    } catch (err) {
      hilog.warn(DOMAIN, TAG, 'listFile failed at depth=%{public}d: %{private}s', depth, String(err));
      if (depth === 0) {
        throw new Error('无法读取文件夹内容，访问授权可能已失效，请重新选择该文件夹 / Cannot read the folder — access may have expired; please re-select it');
      }
      return;
    }
    for (let i = 0; i < names.length; i++) {
      if (this.scanCancelled) {
        throw new Error('已取消扫描 / Comparison cancelled');
      }
      if (out.length >= MAX_WALK_ENTRIES) {
        state.truncated = true;
        break;
      }
      state.sinceYield++;
      if (state.sinceYield >= WALK_YIELD_BATCH) {
        state.sinceYield = 0;
        await this.yieldToEventLoop();
        if (this.scanCancelled) {
          throw new Error('已取消扫描 / Comparison cancelled');
        }
      }
      const name = names[i];
      const relPath = curRel ? `${curRel}/${name}` : name;
      const fullPath = `${rootDir}/${relPath}`;
      try {
        const st = fs.lstatSync(fullPath);
        if (st.isSymbolicLink()) {
          continue;
        }
        const isDir = st.isDirectory();
        out.push({
          relPath,
          fullPath,
          size: isDir ? 0 : st.size,
          modifiedMs: st.mtime * 1000,
          isDir
        });
        if (isDir) {
          await this.walkDir(rootDir, relPath, out, depth + 1, visited, state);
        }
      } catch {
        // skip inaccessible entry
      }
    }
  }

  async listDirectoryJson(dirPath: string): Promise<string> {
    await this.ensurePersistedGrantsActivated();
    if (this.scanCancelled) {
      throw new Error('已取消扫描 / Comparison cancelled');
    }
    const out: DirScanEntry[] = [];
    const state: DirWalkState = { truncated: false, sinceYield: 0 };
    const clean = this.resolveAuthorizedPath(dirPath);
    if (clean) {
      const visited = new Set<string>();
      await this.walkDir(clean, '', out, 0, visited, state);
    }
    const dto: DirListResultDto = {
      entries: out,
      truncated: state.truncated
    };
    return JSON.stringify(dto);
  }

  private async copyRecursiveAsync(src: string, dst: string, depth: number, state: DirWalkState): Promise<void> {
    if (depth > MAX_WALK_DEPTH) {
      throw new Error('目录层级过深（超过 32 层），已中止复制 / Directory nesting exceeds 32 levels; copy aborted');
    }
    try {
      const st = fs.lstatSync(src);
      if (st.isSymbolicLink()) return;
      // Refuse overwriting or descending into a destination symbolic link
      try {
        const dstSt = fs.lstatSync(dst);
        if (dstSt.isSymbolicLink()) {
          throw new Error('访问被拒绝：目标位置为符号链接 / Access denied: destination is a symbolic link');
        }
      } catch (dstErr) {
        if (String(dstErr).includes('symbolic link')) {
          throw new Error('访问被拒绝：目标位置为符号链接 / Access denied: destination is a symbolic link');
        }
      }
      state.sinceYield++;
      if (state.sinceYield >= WALK_YIELD_BATCH) {
        state.sinceYield = 0;
        await this.yieldToEventLoop();
      }
      if (st.isDirectory()) {
        this.ensureDirRecursive(dst);
        const names = await fs.listFile(src);
        for (let i = 0; i < names.length; i++) {
          const name = names[i];
          if (name === '.' || name === '..' || name.includes('/') || name.includes('\\')) continue;
          await this.copyRecursiveAsync(`${src}/${name}`, `${dst}/${name}`, depth + 1, state);
        }
      } else {
        this.ensureParentDir(dst);
        await fs.copyFile(src, dst);
      }
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, '复制失败 / Copy failed'));
    }
  }

  async copyFile(srcPath: string, dstPath: string): Promise<boolean> {
    await this.ensurePersistedGrantsActivated();
    try {
      const src = this.resolveAuthorizedPath(srcPath);
      const dst = this.resolveAuthorizedPath(dstPath);
      if (!src || !dst) {
        throw new Error('路径无效 / Invalid path');
      }
      if (dst === src || dst.startsWith(`${src}/`)) {
        throw new Error('无法将文件夹复制到其自身或子目录中 / Cannot copy a folder into itself or its subfolder');
      }
      const state: DirWalkState = { truncated: false, sinceYield: 0 };
      await this.copyRecursiveAsync(src, dst, 0, state);
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'copyFile failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, '复制失败 / Copy failed'));
    }
  }

  private isAuthorizedRoot(posixPath: string): boolean {
    const normalizedTarget = this.normalizePosixPath(posixPath);
    if (!normalizedTarget) return false;
    let isRoot = false;
    this.authorizedRoots.forEach((root: string) => {
      if (!isRoot && normalizedTarget === this.normalizePosixPath(root)) {
        isRoot = true;
      }
    });
    return isRoot;
  }

  private async deleteRecursiveAsync(target: string, depth: number, state: DirWalkState): Promise<void> {
    if (depth > MAX_WALK_DEPTH) {
      throw new Error('目录层级过深（超过 32 层），已中止删除 / Directory nesting exceeds 32 levels; delete aborted');
    }
    try {
      state.sinceYield++;
      if (state.sinceYield >= WALK_YIELD_BATCH) {
        state.sinceYield = 0;
        await this.yieldToEventLoop();
      }
      const st = fs.lstatSync(target);
      if (st.isDirectory() && !st.isSymbolicLink()) {
        const names = await fs.listFile(target);
        for (let i = 0; i < names.length; i++) {
          const name = names[i];
          if (name === '.' || name === '..' || name.includes('/') || name.includes('\\')) continue;
          await this.deleteRecursiveAsync(`${target}/${name}`, depth + 1, state);
        }
        await fs.rmdir(target);
      } else {
        await fs.unlink(target);
      }
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, '删除失败 / Delete failed'));
    }
  }

  private getTrashRoot(): string {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) {
      throw new Error('无法访问应用上下文 / Cannot access application context');
    }
    const trashRoot = `${ctx.filesDir}/cleardiff-trash`;
    this.ensureDirRecursive(trashRoot);
    return trashRoot;
  }

  private readTrashManifest(trashRoot: string): TrashManifestEntryDto[] {
    const manifestPath = `${trashRoot}/manifest.json`;
    try {
      if (!fs.accessSync(manifestPath)) return [];
      const raw = fs.readTextSync(manifestPath);
      const parsed = JSON.parse(raw) as TrashManifestEntryDto[];
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  }

  private writeTrashManifest(trashRoot: string, entries: TrashManifestEntryDto[]): void {
    const trimmed = entries.length > MAX_TRASH_ENTRIES
      ? entries.slice(entries.length - MAX_TRASH_ENTRIES)
      : entries;
    this.writeAtomicText(`${trashRoot}/manifest.json`, JSON.stringify(trimmed));
  }

  /** 将文件或文件夹安全移入应用沙箱回收站（<filesDir>/cleardiff-trash/<timestamp>_<name>），记录清单以便恢复 */
  async moveToTrash(targetPath: string): Promise<string> {
    await this.ensurePersistedGrantsActivated();
    try {
      const target = this.resolveAuthorizedPath(targetPath);
      const normalizedTarget = this.normalizePosixPath(target);
      if (!normalizedTarget) {
        throw new Error('路径无效 / Invalid path');
      }
      if (normalizedTarget === '/' || this.isAuthorizedRoot(normalizedTarget)) {
        throw new Error('出于安全原因，禁止将已授权的根目录移入回收站 / Refusing to move an authorized root folder to trash');
      }
      const st = fs.lstatSync(normalizedTarget);
      if (st.isSymbolicLink()) {
        throw new Error('出于安全原因，不支持将符号链接移入回收站 / Refusing to move symbolic link to trash');
      }
      const isDir = st.isDirectory();
      const size = isDir ? 0 : st.size;
      const trashRoot = this.getTrashRoot();
      const slashIdx = normalizedTarget.lastIndexOf('/');
      const rawName = slashIdx >= 0 ? normalizedTarget.slice(slashIdx + 1) : normalizedTarget;
      const safeName = rawName.replace(/[\\/:*?"<>|\u0000-\u001f\u007f]/g, '_').slice(0, 120) || 'item';
      const trashId = `${Date.now()}_${util.generateRandomUUID(false).slice(0, 8)}_${safeName}`;
      const trashPath = `${trashRoot}/${trashId}`;

      let moved = false;
      try {
        fs.renameSync(normalizedTarget, trashPath);
        moved = true;
      } catch {
        const copyState: DirWalkState = { truncated: false, sinceYield: 0 };
        try {
          await this.copyRecursiveAsync(normalizedTarget, trashPath, 0, copyState);
          if (!fs.accessSync(trashPath)) {
            throw new Error('移入回收站校验失败 / Trash copy verification failed');
          }
          const delState: DirWalkState = { truncated: false, sinceYield: 0 };
          await this.deleteRecursiveAsync(normalizedTarget, 0, delState);
          moved = true;
        } catch (moveErr) {
          try {
            if (fs.accessSync(trashPath)) {
              const cleanupState: DirWalkState = { truncated: false, sinceYield: 0 };
              await this.deleteRecursiveAsync(trashPath, 0, cleanupState);
            }
          } catch {
            // ignore partial trash cleanup failure
          }
          throw moveErr;
        }
      }
      if (!moved) {
        throw new Error('移入回收站失败 / Failed to move to trash');
      }

      const entries = this.readTrashManifest(trashRoot);
      const entry: TrashManifestEntryDto = {
        id: trashId,
        originalPath: normalizedTarget,
        trashPath,
        isDir,
        size,
        deletedAt: Date.now()
      };
      entries.push(entry);
      this.writeTrashManifest(trashRoot, entries);
      return trashPath;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'moveToTrash failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, '移入回收站失败 / Failed to move to trash'));
    }
  }

  /** 从应用沙箱回收站还原指定条目到原始路径 */
  async restoreFromTrash(trashIdOrPath: string): Promise<string> {
    await this.ensurePersistedGrantsActivated();
    try {
      const key = typeof trashIdOrPath === 'string' ? trashIdOrPath.trim() : '';
      if (!key || key.includes('\0')) {
        throw new Error('回收站条目标识无效 / Invalid trash item identifier');
      }
      const trashRoot = this.getTrashRoot();
      const entries = this.readTrashManifest(trashRoot);
      let idx = -1;
      for (let i = 0; i < entries.length; i++) {
        if (entries[i].id === key || entries[i].trashPath === key) {
          idx = i;
          break;
        }
      }
      if (idx < 0) {
        throw new Error('未在回收站中找到对应条目 / Trash entry not found');
      }
      const entry = entries[idx];
      const normalizedTrash = this.normalizePosixPath(entry.trashPath);
      if (!normalizedTrash || !normalizedTrash.startsWith(`${trashRoot}/`)) {
        throw new Error('回收站路径无效 / Invalid trash path');
      }
      if (!fs.accessSync(normalizedTrash)) {
        throw new Error('回收站中的备份文件已不存在 / Trashed item no longer exists');
      }
      const dst = this.resolveAuthorizedPath(entry.originalPath);
      let dstExists = false;
      try {
        dstExists = fs.accessSync(dst);
      } catch {
        dstExists = false;
      }
      if (dstExists) {
        throw new Error('目标位置已存在同名文件或文件夹，无法还原 / Destination already exists; cannot restore from trash');
      }
      this.ensureParentDir(dst);
      try {
        fs.renameSync(normalizedTrash, dst);
      } catch {
        const copyState: DirWalkState = { truncated: false, sinceYield: 0 };
        try {
          await this.copyRecursiveAsync(normalizedTrash, dst, 0, copyState);
          const delState: DirWalkState = { truncated: false, sinceYield: 0 };
          await this.deleteRecursiveAsync(normalizedTrash, 0, delState);
        } catch (restoreErr) {
          try {
            if (fs.accessSync(dst)) {
              const cleanupState: DirWalkState = { truncated: false, sinceYield: 0 };
              await this.deleteRecursiveAsync(dst, 0, cleanupState);
            }
          } catch {
            // ignore partial restore cleanup failure
          }
          throw restoreErr;
        }
      }
      entries.splice(idx, 1);
      this.writeTrashManifest(trashRoot, entries);
      return dst;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'restoreFromTrash failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, '从回收站还原失败 / Failed to restore from trash'));
    }
  }

  async deletePath(targetPath: string): Promise<boolean> {
    await this.ensurePersistedGrantsActivated();
    try {
      const target = this.resolveAuthorizedPath(targetPath);
      const normalizedTarget = this.normalizePosixPath(target);
      if (!normalizedTarget) {
        throw new Error('路径无效 / Invalid path');
      }
      if (normalizedTarget === '/' || this.isAuthorizedRoot(normalizedTarget)) {
        throw new Error('出于安全原因，禁止直接删除已授权的根目录 / Refusing to delete an authorized root folder');
      }
      const state: DirWalkState = { truncated: false, sinceYield: 0 };
      await this.deleteRecursiveAsync(normalizedTarget, 0, state);
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'deletePath failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, '删除失败 / Delete failed'));
    }
  }

  async renamePath(srcPath: string, newName: string): Promise<string> {
    await this.ensurePersistedGrantsActivated();
    try {
      const cleanName = this.validateSingleName(newName);
      const src = this.resolveAuthorizedPath(srcPath);
      const slashIdx = src.lastIndexOf('/');
      if (slashIdx <= 0) {
        throw new Error('无法重命名根目录 / Cannot rename root directory');
      }
      const parent = src.slice(0, slashIdx);
      const dst = this.resolveAuthorizedPath(`${parent}/${cleanName}`);
      const st = fs.lstatSync(src);
      if (st.isSymbolicLink()) {
        throw new Error('出于安全原因，不支持重命名符号链接 / Refusing to rename symbolic link');
      }
      if (fs.accessSync(dst)) {
        throw new Error('目标名称已存在 / Target name already exists');
      }
      fs.renameSync(src, dst);
      return dst;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'renamePath failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, '重命名失败 / Rename failed'));
    }
  }

  async createDir(parentPath: string, dirName: string): Promise<string> {
    await this.ensurePersistedGrantsActivated();
    try {
      const cleanName = this.validateSingleName(dirName);
      const parent = this.resolveAuthorizedPath(parentPath);
      const dst = this.resolveAuthorizedPath(`${parent}/${cleanName}`);
      if (fs.accessSync(dst)) {
        throw new Error('目标文件夹已存在 / Folder already exists');
      }
      fs.mkdirSync(dst);
      return dst;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'createDir failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, '创建文件夹失败 / Failed to create folder'));
    }
  }

  async touchPath(targetPath: string, timestampMs: number): Promise<boolean> {
    await this.ensurePersistedGrantsActivated();
    try {
      const target = this.resolveAuthorizedPath(targetPath);
      if (!target) return false;
      const st = fs.lstatSync(target);
      if (st.isSymbolicLink()) {
        throw new Error('出于安全原因，不支持修改符号链接时间戳 / Refusing to modify symbolic link timestamp');
      }
      const safeMs = Number.isFinite(timestampMs) && timestampMs > 0 ? Math.floor(timestampMs) : Date.now();
      fs.utimes(target, safeMs);
      return true;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'touchPath failed: %{private}s', String(err));
      return false;
    }
  }

  async saveFile(filename: string, contentBase64: string, _mimeType: string): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    if (!ctx) {
      throw new Error('无法访问应用上下文，无法保存文件 / Cannot access application context to save file');
    }
    if (typeof contentBase64 !== 'string' || contentBase64.length > Math.ceil(MAX_BRIDGE_WRITE_BYTES * 4 / 3) + 16) {
      throw new Error(MSG_WRITE_TOO_LARGE);
    }
    let bytes: Uint8Array;
    try {
      const helper = new util.Base64Helper();
      bytes = helper.decodeSync(contentBase64);
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'saveFile base64 decode failed: %{private}s', String(err));
      throw new Error('保存内容编码无效 / Invalid file content encoding');
    }
    if (bytes.byteLength > MAX_BRIDGE_WRITE_BYTES) {
      throw new Error(MSG_WRITE_TOO_LARGE);
    }
    const cleanName = (filename || 'cleardiff-report.html')
      .replace(/[\\/:*?"<>|\u0000-\u001f\u007f]/g, '_')
      .slice(0, 120);
    const saveOpts = new picker.DocumentSaveOptions();
    saveOpts.newFileNames = [cleanName];
    let uris: string[];
    try {
      const docPicker = new picker.DocumentViewPicker(ctx);
      uris = await docPicker.save(saveOpts);
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      if (/cancel/i.test(raw)) {
        return '';
      }
      hilog.error(DOMAIN, TAG, 'saveFile picker failed: %{private}s', raw);
      throw new Error(this.cleanErrorMessage(raw, '无法打开系统保存对话框 / Failed to open system save dialog'));
    }
    if (!uris || uris.length === 0 || !uris[0]) {
      return '';
    }
    const targetUri = uris[0];
    const displayPath = this.grantFileAccess(targetUri);
    const payload: ArrayBuffer = this.toArrayBufferView(bytes);
    let file: fs.File | null = null;
    try {
      file = fs.openSync(targetUri, fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC);
      await this.writeAllFd(file.fd, payload);
      return displayPath;
    } catch (err) {
      hilog.error(DOMAIN, TAG, 'saveFile write failed: %{private}s', String(err));
      const raw = err instanceof Error ? err.message : String(err);
      throw new Error(this.cleanErrorMessage(raw, MSG_CANNOT_WRITE));
    } finally {
      if (file) {
        this.safeClose(file);
      }
    }
  }

  async openExternalUrl(url: string): Promise<boolean> {
    const ctx = HarmonyRuntimeHolder.getContext();
    const trimmed = typeof url === 'string' ? url.trim() : '';
    if (
      !ctx ||
      trimmed.length > 2048 ||
      !/^https:\/\/fwpt\.cn(?:\/[^\s\u0000-\u001f\u007f"'`<>\\|;^@]*)?$/i.test(trimmed)
    ) {
      return false;
    }
    try {
      const want: Want = {
        action: 'ohos.want.action.viewData',
        entities: ['entity.system.browsable'],
        uri: trimmed
      };
      await ctx.startAbility(want);
      return true;
    } catch {
      return false;
    }
  }

  async readClipboardText(): Promise<string> {
    try {
      const sysPasteboard = pasteboard.getSystemPasteboard();
      const hasData = await sysPasteboard.hasData();
      if (!hasData) return '';
      const data = await sysPasteboard.getData();
      if (!data) return '';
      const primary = data.getPrimaryText();
      if (typeof primary === 'string' && primary.length > 0) {
        return primary;
      }
      const count = data.getRecordCount();
      for (let i = 0; i < count; i++) {
        const rec = data.getRecord(i);
        if (rec && typeof rec.plainText === 'string' && rec.plainText.length > 0) {
          return rec.plainText;
        }
      }
      return '';
    } catch (err) {
      hilog.warn(DOMAIN, TAG, 'readClipboardText failed: %{private}s', String(err));
      return '';
    }
  }

  async writeClipboardText(text: string): Promise<boolean> {
    try {
      const data = pasteboard.createData(pasteboard.MIMETYPE_TEXT_PLAIN, text ?? '');
      const sysPasteboard = pasteboard.getSystemPasteboard();
      await sysPasteboard.setData(data);
      return true;
    } catch (err) {
      hilog.warn(DOMAIN, TAG, 'writeClipboardText failed: %{private}s', String(err));
      return false;
    }
  }

  getHuaweiIapStatus(): string {
    const enabled = this.iapBridge.isEnabled();
    const dto: HuaweiIapStatusDto = {
      enabled,
      status: enabled ? 'iap_enabled' : 'iap_disabled',
      proYearlyId: HUAWEI_IAP_PRO_YEARLY_ID,
      proLifetimeId: HUAWEI_IAP_PRO_LIFETIME_ID,
      message: enabled
        ? '华为应用内支付服务已启用 / Huawei IAP Kit is enabled'
        : '当前版本为免费离线无内购版，应用内购买尚未启用 / In-app purchases are disabled in this free offline build'
    };
    return JSON.stringify(dto);
  }

  async listHuaweiIapProducts(): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    const res: HuaweiIapQueryResult = await this.iapBridge.queryProProducts(ctx);
    return JSON.stringify(res);
  }

  async purchaseHuaweiIapProduct(productId: string, developerPayload: string = ''): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    const safeId = typeof productId === 'string' ? productId : '';
    const safePayload = typeof developerPayload === 'string' ? developerPayload : '';
    const res: HuaweiIapPurchaseResult = await this.iapBridge.purchaseProProduct(ctx, safeId, safePayload);
    return JSON.stringify(res);
  }

  async restoreHuaweiIapPurchases(): Promise<string> {
    const ctx = HarmonyRuntimeHolder.getContext();
    const res: HuaweiIapRestoreResult = await this.iapBridge.restorePurchases(ctx);
    return JSON.stringify(res);
  }

  private hasCoreVisionOcrCap(): boolean {
    try {
      return canIUse('SystemCapability.AI.OCR.TextRecognition');
    } catch {
      return false;
    }
  }

  private scheduleWatchedPathNotify(watchedPath: string): void {
    const existing = this.watchDebounceTimers.get(watchedPath);
    if (existing !== undefined) {
      clearTimeout(existing);
    }
    const timerId: number = setTimeout(() => {
      this.watchDebounceTimers.delete(watchedPath);
      HarmonyRuntimeHolder.notifyFileChanged(watchedPath);
    }, WATCH_DEBOUNCE_MS);
    this.watchDebounceTimers.set(watchedPath, timerId);
  }

  private isAllowedHttpUrl(rawUrl: string): boolean {
    const trimmed = rawUrl.trim();
    if (
      !trimmed ||
      trimmed.length > MAX_HTTP_URL_LEN ||
      /[\u0000-\u001f\u007f\s]/.test(trimmed)
    ) {
      return false;
    }
    return /^https?:\/\/[^/\s?#]+(?:[/?#].*)?$/i.test(trimmed);
  }

  private isAllowedHttpMethod(method: string): boolean {
    for (let i = 0; i < ALLOWED_HTTP_METHODS.length; i++) {
      if (ALLOWED_HTTP_METHODS[i] === method) {
        return true;
      }
    }
    return false;
  }

  private sanitizeRequestHeaders(rawHeaders: Record<string, string> | undefined): Record<string, string> {
    const clean: Record<string, string> = {};
    if (!rawHeaders || typeof rawHeaders !== 'object') {
      return clean;
    }
    const keys = Object.keys(rawHeaders);
    for (let i = 0; i < keys.length && i < 64; i++) {
      const k = keys[i].trim();
      const v = rawHeaders[keys[i]];
      if (!k || typeof v !== 'string') continue;
      if (/[\r\n\u0000-\u001f\u007f]/.test(k) || /[\r\n\u0000]/.test(v)) {
        throw new Error('请求头包含非法控制字符 / Request header contains disallowed control characters');
      }
      clean[k] = v;
    }
    return clean;
  }

  private normalizeResponseHeaders(rawHeader: Object | undefined): Record<string, string> {
    const out: Record<string, string> = {};
    if (!rawHeader || typeof rawHeader !== 'object') {
      return out;
    }
    const headerRec = rawHeader as Record<string, Object>;
    const keys = Object.keys(headerRec);
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      const val = headerRec[k];
      if (typeof val === 'string') {
        out[k.toLowerCase()] = val;
      } else if (typeof val === 'number' || typeof val === 'boolean') {
        out[k.toLowerCase()] = String(val);
      } else if (Array.isArray(val)) {
        const parts: string[] = [];
        for (let j = 0; j < val.length; j++) {
          parts.push(String(val[j]));
        }
        out[k.toLowerCase()] = parts.join(', ');
      }
    }
    return out;
  }

  private decodeUtf8BytesSafe(bytes: Uint8Array): string {
    if (bytes.byteLength === 0 || bytes.byteLength > MAX_HTTP_TEXT_DECODE_BYTES) {
      return '';
    }
    try {
      const decoder = util.TextDecoder.create('utf-8', { ignoreBOM: true });
      return decoder.decodeToString(bytes);
    } catch {
      return '';
    }
  }

  /** 调用鸿蒙系统原生文字识别能力对已授权图片执行离线 OCR，不可用时安全降级返回 JSON */
  async runHarmonyOcr(filePath: string, language: string = ''): Promise<string> {
    const engineName = 'harmony-core-vision-ocr';
    const _langHint = typeof language === 'string' ? language.trim().slice(0, 32) : '';
    if (!this.hasCoreVisionOcrCap() || typeof textRecognition?.recognizeText !== 'function') {
      const unavailable: HarmonyOcrResultDto = {
        available: false,
        engine: engineName,
        text: '',
        lines: [],
        error: '当前设备未启用系统文字识别能力 / Native OCR capability is unavailable on this device'
      };
      return JSON.stringify(unavailable);
    }

    await this.ensurePersistedGrantsActivated();
    let file: fs.File | null = null;
    let imgSource: image.ImageSource | null = null;
    let pixelMap: image.PixelMap | null = null;
    try {
      file = this.openAuthorized(filePath, fs.OpenMode.READ_ONLY, MSG_CANNOT_READ);
      const stat = await fs.stat(file.fd);
      if (stat.size <= 0 || stat.size > MAX_OCR_IMAGE_BYTES) {
        const badSize: HarmonyOcrResultDto = {
          available: true,
          engine: engineName,
          text: '',
          lines: [],
          error: '图片大小无效或超过 32 MB 识别上限 / Image size is empty or exceeds the 32 MB OCR limit'
        };
        return JSON.stringify(badSize);
      }
      imgSource = image.createImageSource(file.fd);
      pixelMap = await imgSource.createPixelMap();
      const visionInfo: textRecognition.VisionInfo = {
        pixelMap
      };
      const ocrConfig: textRecognition.TextRecognitionConfiguration = {
        isDirectionDetectionSupported: true
      };
      const recognitionResult = await textRecognition.recognizeText(visionInfo, ocrConfig);
      const fullText = recognitionResult && typeof recognitionResult.value === 'string'
        ? recognitionResult.value
        : '';
      const lines: string[] = [];
      if (recognitionResult && Array.isArray(recognitionResult.blocks)) {
        for (let bi = 0; bi < recognitionResult.blocks.length; bi++) {
          const block = recognitionResult.blocks[bi];
          if (block && Array.isArray(block.lines)) {
            for (let li = 0; li < block.lines.length; li++) {
              const lineItem = block.lines[li];
              if (lineItem && typeof lineItem.value === 'string' && lineItem.value.length > 0) {
                lines.push(lineItem.value);
              }
            }
          }
        }
      }
      if (lines.length === 0 && fullText.length > 0) {
        const splitLines = fullText.replace(/\r\n/g, '\n').split('\n');
        for (let i = 0; i < splitLines.length; i++) {
          if (splitLines[i].length > 0) {
            lines.push(splitLines[i]);
          }
        }
      }
      const okDto: HarmonyOcrResultDto = {
        available: true,
        engine: _langHint ? `${engineName}:${_langHint}` : engineName,
        text: fullText,
        lines
      };
      return JSON.stringify(okDto);
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      hilog.warn(DOMAIN, TAG, 'runHarmonyOcr failed: %{private}s', raw);
      const failDto: HarmonyOcrResultDto = {
        available: false,
        engine: engineName,
        text: '',
        lines: [],
        error: this.cleanErrorMessage(raw, '文字识别失败 / Native OCR failed')
      };
      return JSON.stringify(failDto);
    } finally {
      if (pixelMap) {
        try {
          await pixelMap.release();
        } catch {
          // ignore pixelMap release failure
        }
      }
      if (imgSource) {
        try {
          await imgSource.release();
        } catch {
          // ignore imageSource release failure
        }
      }
      if (file) {
        this.safeClose(file);
      }
    }
  }

  /** 启动最多 8 个已授权本地路径的文件变更监听（300ms 防抖），回调前端 window.__cleardiffHarmonyFileChanged */
  watchLocalPaths(pathsJson: string): string {
    this.unwatchLocalPaths();
    if (!this.persistedRestored) {
      this.restorePersistedGrants();
    }
    let parsed: string[] = [];
    try {
      const raw = JSON.parse(pathsJson) as string[];
      if (Array.isArray(raw)) {
        parsed = raw;
      }
    } catch {
      const badJson: HarmonyWatcherResultDto = {
        ok: false,
        watchedPaths: [],
        skippedPaths: [],
        error: '监听路径列表 JSON 无效 / Invalid watch paths JSON'
      };
      return JSON.stringify(badJson);
    }

    const watchedPaths: string[] = [];
    const skippedPaths: string[] = [];
    const seenPosix = new Set<string>();

    for (let i = 0; i < parsed.length; i++) {
      const rawPath = typeof parsed[i] === 'string' ? parsed[i].trim() : '';
      if (!rawPath) continue;
      if (watchedPaths.length >= MAX_WATCHED_PATHS) {
        skippedPaths.push(rawPath);
        continue;
      }
      try {
        const posix = this.resolveAuthorizedPath(rawPath);
        if (!posix || seenPosix.has(posix)) {
          skippedPaths.push(rawPath);
          continue;
        }
        const st = fs.lstatSync(posix);
        if (st.isSymbolicLink()) {
          skippedPaths.push(rawPath);
          continue;
        }
        const capturedPath = rawPath;
        const watcher = fs.createWatcher(posix, WATCH_EVENTS_MASK, (_event: fs.WatchEvent) => {
          this.scheduleWatchedPathNotify(capturedPath);
        });
        watcher.start();
        this.activeWatchers.set(posix, watcher);
        seenPosix.add(posix);
        watchedPaths.push(rawPath);
      } catch (err) {
        hilog.warn(DOMAIN, TAG, 'watchLocalPaths skipped path: %{private}s', String(err));
        skippedPaths.push(rawPath);
      }
    }

    const dto: HarmonyWatcherResultDto = {
      ok: true,
      watchedPaths,
      skippedPaths
    };
    return JSON.stringify(dto);
  }

  /** 停止并释放全部已注册的本地文件/目录监听器及防抖定时器 */
  unwatchLocalPaths(): void {
    this.watchDebounceTimers.forEach((timerId: number) => {
      try {
        clearTimeout(timerId);
      } catch {
        // ignore clearTimeout failure
      }
    });
    this.watchDebounceTimers.clear();

    this.activeWatchers.forEach((watcher: fs.Watcher) => {
      try {
        watcher.stop();
      } catch {
        // ignore watcher stop failure
      }
    });
    this.activeWatchers.clear();
  }

  /** 通过系统 HTTP 能力执行受限远程请求（白名单方法、32 MiB 上限、<= 30s 超时、严格 URL 校验） */
  async harmonyHttpRequest(requestJson: string): Promise<string> {
    const emptyHeaders: Record<string, string> = {};
    let reqDto: HarmonyHttpRequestDto;
    try {
      const parsed = JSON.parse(requestJson) as HarmonyHttpRequestDto;
      if (!parsed || typeof parsed !== 'object') {
        throw new Error('请求参数无效 / Invalid HTTP request payload');
      }
      reqDto = parsed;
    } catch {
      const badReq: HarmonyHttpResponseDto = {
        ok: false,
        status: 0,
        headers: emptyHeaders,
        bodyBase64: '',
        bodyText: '',
        error: 'HTTP 请求 JSON 解析失败 / Failed to parse HTTP request JSON'
      };
      return JSON.stringify(badReq);
    }

    const url = typeof reqDto.url === 'string' ? reqDto.url.trim() : '';
    if (!this.isAllowedHttpUrl(url)) {
      const badUrl: HarmonyHttpResponseDto = {
        ok: false,
        status: 0,
        headers: emptyHeaders,
        bodyBase64: '',
        bodyText: '',
        error: '仅允许合法的 http:// 或 https:// 地址 / Only valid http:// or https:// URLs are allowed'
      };
      return JSON.stringify(badUrl);
    }

    const method = (typeof reqDto.method === 'string' ? reqDto.method.trim().toUpperCase() : 'GET') || 'GET';
    if (!this.isAllowedHttpMethod(method)) {
      const badMethod: HarmonyHttpResponseDto = {
        ok: false,
        status: 0,
        headers: emptyHeaders,
        bodyBase64: '',
        bodyText: '',
        error: `不支持的 HTTP 方法: ${method} / Unsupported HTTP method: ${method}`
      };
      return JSON.stringify(badMethod);
    }

    let safeHeaders: Record<string, string>;
    try {
      safeHeaders = this.sanitizeRequestHeaders(reqDto.headers);
    } catch (hdrErr) {
      const badHdr: HarmonyHttpResponseDto = {
        ok: false,
        status: 0,
        headers: emptyHeaders,
        bodyBase64: '',
        bodyText: '',
        error: hdrErr instanceof Error ? hdrErr.message : String(hdrErr)
      };
      return JSON.stringify(badHdr);
    }

    const rawTimeout = typeof reqDto.timeoutMs === 'number' && Number.isFinite(reqDto.timeoutMs)
      ? Math.floor(reqDto.timeoutMs)
      : DEFAULT_HTTP_TIMEOUT_MS;
    const timeoutMs = Math.max(1000, Math.min(MAX_HTTP_TIMEOUT_MS, rawTimeout));

    let extraData: ArrayBuffer | string | undefined = undefined;
    if (typeof reqDto.bodyBase64 === 'string' && reqDto.bodyBase64.length > 0) {
      if (reqDto.bodyBase64.length > Math.ceil(MAX_HTTP_RESPONSE_BYTES * 4 / 3) + 16) {
        const tooBigReq: HarmonyHttpResponseDto = {
          ok: false,
          status: 0,
          headers: emptyHeaders,
          bodyBase64: '',
          bodyText: '',
          error: '请求体超过 32 MiB 上限 / Request body exceeds 32 MiB limit'
        };
        return JSON.stringify(tooBigReq);
      }
      try {
        const helper = new util.Base64Helper();
        const decoded = helper.decodeSync(reqDto.bodyBase64);
        if (decoded.byteLength > MAX_HTTP_RESPONSE_BYTES) {
          throw new Error('请求体超过 32 MiB 上限 / Request body exceeds 32 MiB limit');
        }
        extraData = this.toArrayBufferView(decoded);
      } catch (decErr) {
        const badBody: HarmonyHttpResponseDto = {
          ok: false,
          status: 0,
          headers: emptyHeaders,
          bodyBase64: '',
          bodyText: '',
          error: decErr instanceof Error ? decErr.message : '无效的请求体编码 / Invalid request bodyBase64'
        };
        return JSON.stringify(badBody);
      }
    } else if (typeof reqDto.bodyText === 'string' && reqDto.bodyText.length > 0) {
      const encoder = new util.TextEncoder();
      const encoded = encoder.encodeInto(reqDto.bodyText);
      if (encoded.byteLength > MAX_HTTP_RESPONSE_BYTES) {
        const tooBigTxt: HarmonyHttpResponseDto = {
          ok: false,
          status: 0,
          headers: emptyHeaders,
          bodyBase64: '',
          bodyText: '',
          error: '请求体超过 32 MiB 上限 / Request body exceeds 32 MiB limit'
        };
        return JSON.stringify(tooBigTxt);
      }
      extraData = reqDto.bodyText;
    }

    const client = http.createHttp();
    try {
      const opts: http.HttpRequestOptions = {
        method: method as http.RequestMethod,
        header: safeHeaders,
        extraData,
        expectDataType: http.HttpDataType.ARRAY_BUFFER,
        connectTimeout: timeoutMs,
        readTimeout: timeoutMs,
        maxLimit: MAX_HTTP_RESPONSE_BYTES
      };
      const resp = await client.request(url, opts);
      const status = typeof resp.responseCode === 'number' ? resp.responseCode : 0;
      const respHeaders = this.normalizeResponseHeaders(resp.header);
      let respBytes = new Uint8Array(0);
      if (resp.result instanceof ArrayBuffer) {
        if (resp.result.byteLength > MAX_HTTP_RESPONSE_BYTES) {
          throw new Error('响应体超过 32 MiB 安全上限 / Response body exceeds 32 MiB limit');
        }
        respBytes = new Uint8Array(resp.result);
      } else if (typeof resp.result === 'string' && resp.result.length > 0) {
        const encoder = new util.TextEncoder();
        const enc = encoder.encodeInto(resp.result);
        if (enc.byteLength > MAX_HTTP_RESPONSE_BYTES) {
          throw new Error('响应体超过 32 MiB 安全上限 / Response body exceeds 32 MiB limit');
        }
        respBytes = enc;
      }
      const b64Helper = new util.Base64Helper();
      const bodyBase64 = respBytes.byteLength > 0 ? b64Helper.encodeToStringSync(respBytes) : '';
      const bodyText = this.decodeUtf8BytesSafe(respBytes);
      const out: HarmonyHttpResponseDto = {
        ok: status >= 200 && status < 300,
        status,
        headers: respHeaders,
        bodyBase64,
        bodyText
      };
      return JSON.stringify(out);
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      hilog.warn(DOMAIN, TAG, 'harmonyHttpRequest failed: %{private}s', raw);
      const failDto: HarmonyHttpResponseDto = {
        ok: false,
        status: 0,
        headers: emptyHeaders,
        bodyBase64: '',
        bodyText: '',
        error: this.cleanErrorMessage(raw, '网络请求失败 / HTTP request failed')
      };
      return JSON.stringify(failDto);
    } finally {
      try {
        client.destroy();
      } catch {
        // ignore destroy failure
      }
    }
  }

  setWindowTitle(title: string): void {
    const win = HarmonyRuntimeHolder.getMainWindow();
    if (!win) return;
    const clean = typeof title === 'string'
      ? title.replace(/[\u0000-\u001f\u007f]/g, ' ').trim().slice(0, 120)
      : '';
    if (!clean) return;
    try {
      win.setWindowTitle(clean).catch(() => {});
    } catch {
      // ignore unsupported window title update
    }
  }

  async windowAction(action: string): Promise<void> {
    const win = HarmonyRuntimeHolder.getMainWindow();
    if (!win) return;
    try {
      if (action === 'minimize') await win.minimize();
      else if (action === 'toggleMaximize') {
        if (win.getWindowStatus() === window.WindowStatusType.MAXIMIZE) await win.recover();
        else await win.maximize();
      } else if (action === 'close') {
        if (HarmonyRuntimeHolder.getHasUnsavedChanges() && HarmonyRuntimeHolder.isWebCloseHandlerLive()) {
          HarmonyRuntimeHolder.notifyWindowCloseRequested();
          return;
        }
        await win.destroyWindow();
      }
    } catch {
      // ignore unsupported window action
    }
  }
}

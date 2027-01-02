import { invoke } from '@tauri-apps/api/core';
import { htmlLangTag, isRtlLocale, localeTag, matchLocaleTag, t, tr as trIpc, type Locale } from '../i18n';
import type {
  AlignmentOverridePref,
  AlignmentOverrideRule,
  AppInfoDto,
  AppPreferences,
  ArchiveCompareMode,
  ArchiveWriteSummary,
  AudioDiffRegion,
  AudioWaveformBin,
  AudioWaveformCompareResult,
  AudioWaveformMeta,
  AuditLogEntry,
  AuditVerifyReport,
  AwsProfileCredentials,
  BatchRenameOptions,
  BatchRenameReport,
  BatchScriptRunResult,
  BinaryPatchApplyReport,
  BinaryPatchFormat,
  BinaryPatchReport,
  BinaryStructureReport,
  ChecksumManifestAlgorithm,
  ChecksumManifestEntry,
  ChecksumManifestResult,
  ChecksumVerifyItem,
  ChecksumVerifyReport,
  CliLaunchArgs,
  CloudOAuthStartRequest,
  CloudOAuthTokenSet,
  ColorReplacementPair,
  ConvertedFileResult,
  CopyStructureReport,
  CopyToFolderReport,
  CrossFormatChangeKind,
  CrossFormatCompareResult,
  CrossFormatDiffEntry,
  DelimitedIgnoreRule,
  DemoPathsDto,
  DiffColorPalette,
  DiffReviewComment,
  DirectoryPatchResult,
  DisasmArch,
  DisasmInstruction,
  DocumentHeading,
  DocumentMetricDiff,
  DocumentStructureCompare,
  DocumentStructureInfo,
  DuplicateFileEntry,
  DuplicateFileGroup,
  DuplicateGroup,
  EffectivePolicyDto,
  ExtensionSizeStat,
  ExternalImportSummaryDto,
  FileFormatConversionRule,
  FileInfoCompare,
  FolderCompareOptions,
  FolderCompareResult,
  FolderEntryNode,
  FolderFilterPreset,
  FolderInsightsReport,
  FolderMergePlan,
  FolderMergeReport,
  GitActionResult,
  GitBisectStatus,
  GitBlameLine,
  GitCommitInfo,
  GitCommitResult,
  GitCompareResult,
  GitConflictStages,
  GitRebaseStep,
  GitReflogEntry,
  GitRepoInfo,
  GitStatusEntry,
  GitSubmoduleStatus,
  GitTagInfo,
  GitWorktreeEntry,
  HexAlignedScan,
  HexAlignedScanOptions,
  HexBytePatch,
  HexChecksumReport,
  HexCodeSnippetFormat,
  HexDiffOnlyPage,
  HexDiffOnlyRow,
  HexDiffRange,
  HexDualSlice,
  HexEditOp,
  HexEditResult,
  HexEntropyBin,
  HexEntropyProfile,
  HexExtendedInspector,
  HexExtractedString,
  HexPageResult,
  HexPatternSearchResult,
  HexReplaceReport,
  HexScanOptions,
  HexScanSummary,
  HexSearchMode,
  HexStringStatus,
  HexStringsCompareResult,
  HexTextEncoding,
  HexThreeWayByteStatus,
  HexThreeWayMergeReport,
  HexThreeWayPage,
  HexWildcardMatch,
  HuaweiIapProduct,
  HuaweiIapPurchaseResult,
  HuaweiIapQueryResult,
  HuaweiIapRestoreResult,
  HuaweiIapStatusDto,
  IdeIntegrationSnippetDto,
  IdeVcsIntegrationReport,
  IdeVcsToolStatus,
  ImageAlignResult,
  ImageCompareOptions,
  ImageCompareResult,
  ImageCompositeRegion,
  ImageDiffStats,
  ImageGalleryItem,
  ImageGalleryItemStatus,
  ImageGalleryReport,
  ImageMetaDto,
  ImageMetadataCompare,
  ImageMetadataCompareResult,
  ImageRoiRect,
  KnownHostEntry,
  LargeInlineSpan,
  LargeTextEditSummary,
  LargeTextLineEdit,
  LargeTextPatchSummary,
  LargeTextReplaceReport,
  LargeTextSearchResult,
  LargeTextThreeWayWindow,
  LargeTextWindowPair,
  LargeThreeWayRow,
  LargeThreeWayRowStatus,
  LargestDirEntry,
  LargestFileEntry,
  LicenseImportIntent,
  LicenseStatusDto,
  LineDetailAlignment,
  LineDetailByte,
  LineDetailChar,
  LinkedHtmlReportResult,
  LiveDbColumnInfo,
  LiveDbConfig,
  LiveDbConnectionStatus,
  LiveDbKind,
  LiveDbSchemaDiffItem,
  LiveDbSchemaDiffKind,
  LiveDbSchemaDiffResult,
  LiveDbTableInfo,
  ManualAlignmentPair,
  MergeOptions,
  MergeRegexRule,
  NestedArchiveEntry,
  OcrEngineInfo,
  OcrResult,
  OfficeVisualPageCompare,
  OfficeVisualPageResult,
  PatchApplyOptions,
  PatchApplyResult,
  PatchVisualFile,
  PatchVisualFileStatus,
  PatchVisualHunk,
  PatchVisualPreview,
  PatchVisualRow,
  PdfDocumentInfo,
  PdfPageVisualDiff,
  PdfRenderBackend,
  PortableDeviceInfo,
  PrDiffPatchResult,
  PrDiffUrlTarget,
  RealtimeSyncEventPayload,
  RegCompareResult,
  RegDiffStatus,
  RegDocument,
  RegEditOp,
  RegKeyNode,
  RegValueDiffRow,
  RegValueEntry,
  RegValueType,
  RegexReplaceResult,
  RemoteEntry,
  RemoteProfile,
  RemoteProtocol,
  RemoteRangeChunk,
  RemoteSecret,
  RemoteSyncDirection,
  RemoteTestResult,
  RemoteToRemoteSyncResult,
  RenderedPdfPage,
  ReportReviewComment,
  SavedSession,
  SavedWorkspace,
  SeatLeaseMode,
  SeatLeaseState,
  SemanticDiffResult,
  SessionKind,
  SessionStoreData,
  SheetDiffSummary,
  ShellMenuStatus,
  SignedCrlPayload,
  SqliteSchemaDiffItem,
  SqliteSchemaDiffKind,
  SqliteSchemaDiffResult,
  SshConfigHint,
  StoreKitEntitlementStatus,
  StoreKitProduct,
  StoreKitPurchaseResult,
  StructuredFormat,
  StructuredMergeConflict,
  StructuredMergeResult,
  SvnBlameLine,
  SvnLogEntry,
  SyncActionItem,
  SyncConflictPolicy,
  SyncExecutionReport,
  SyncOptions,
  SyncPlan,
  SyncPreset,
  TableCellEdit,
  TableColumnSummary,
  TableCompareOptions,
  TableCompareResult,
  TableEditResult,
  TableGroupByEntry,
  TableGroupByResult,
  TableMergeCell,
  TableMergeResult,
  TableMergeRow,
  TableMergeRowKind,
  TableMergeSummary,
  TableSortSpec,
  TableStructuralEdit,
  TextDiffOptions,
  TextDiffResult,
  TextFileDocument,
  TextFileDto,
  TextFileStats,
  TextReadOptions,
  ThreeWayAlignmentAnchor,
  ThreeWayMergeOptions,
  ThreeWayMergeResult,
  TwoWayMergeChoice,
  TwoWayMergeHunk,
  TwoWayMergeHunkKind,
  TwoWayMergeResult,
  UnifiedPatch,
  ZipBatchOp,
  ZipMutationReport,
} from './types';

export type {
  AlignmentOverridePref,
  AlignmentOverrideRule,
  AppPreferences,
  ArchiveCompareMode,
  AudioDiffRegion,
  AudioWaveformBin,
  AudioWaveformCompareResult,
  AudioWaveformMeta,
  BatchScriptRunResult,
  BinaryPatchApplyReport,
  BinaryPatchFormat,
  BinaryPatchReport,
  ChecksumManifestAlgorithm,
  ChecksumManifestEntry,
  ChecksumManifestResult,
  ChecksumVerifyItem,
  ChecksumVerifyReport,
  CloudOAuthStartRequest,
  CloudOAuthTokenSet,
  ColorReplacementPair,
  ConvertedFileResult,
  CopyStructureReport,
  CrossFormatChangeKind,
  CrossFormatCompareResult,
  CrossFormatDiffEntry,
  DelimitedIgnoreRule,
  DiffColorPalette,
  DiffReviewComment,
  DisasmArch,
  DisasmInstruction,
  DocumentHeading,
  DocumentMetricDiff,
  DocumentStructureCompare,
  DocumentStructureInfo,
  DuplicateFileEntry,
  DuplicateFileGroup,
  ExtensionSizeStat,
  FileFormatConversionRule,
  FolderCompareOptions,
  FolderEntryNode,
  FolderInsightsReport,
  GitActionResult,
  GitBisectStatus,
  GitRebaseStep,
  GitReflogEntry,
  GitTagInfo,
  GitWorktreeEntry,
  HexChecksumReport,
  HexCodeSnippetFormat,
  HexDiffOnlyPage,
  HexDiffOnlyRow,
  HexEntropyBin,
  HexEntropyProfile,
  HexExtendedInspector,
  HexExtractedString,
  HexPatternSearchResult,
  HexReplaceReport,
  HexSearchMode,
  HexStringStatus,
  HexStringsCompareResult,
  HexTextEncoding,
  HexThreeWayByteStatus,
  HexThreeWayMergeReport,
  HexThreeWayPage,
  HexWildcardMatch,
  HuaweiIapProduct,
  HuaweiIapPurchaseResult,
  HuaweiIapQueryResult,
  HuaweiIapRestoreResult,
  HuaweiIapStatusDto,
  ImageCompareOptions,
  ImageCompositeRegion,
  ImageDiffStats,
  ImageGalleryItem,
  ImageGalleryItemStatus,
  ImageGalleryReport,
  ImageMetaDto,
  ImageMetadataCompareResult,
  ImageRoiRect,
  LargeInlineSpan,
  LargeTextReplaceReport,
  LargeTextThreeWayWindow,
  LargeThreeWayRow,
  LargeThreeWayRowStatus,
  LargestDirEntry,
  LargestFileEntry,
  LineDetailAlignment,
  LineDetailByte,
  LineDetailChar,
  LinkedHtmlReportResult,
  LiveDbColumnInfo,
  LiveDbConfig,
  LiveDbConnectionStatus,
  LiveDbKind,
  LiveDbSchemaDiffItem,
  LiveDbSchemaDiffKind,
  LiveDbSchemaDiffResult,
  LiveDbTableInfo,
  ManualAlignmentPair,
  MergeOptions,
  MergeRegexRule,
  OfficeVisualPageCompare,
  OfficeVisualPageResult,
  PatchVisualFile,
  PatchVisualFileStatus,
  PatchVisualHunk,
  PatchVisualPreview,
  PatchVisualRow,
  PdfPageVisualDiff,
  PdfRenderBackend,
  PrDiffPatchResult,
  PrDiffUrlTarget,
  RealtimeSyncEventPayload,
  RegCompareResult,
  RegDiffStatus,
  RegDocument,
  RegEditOp,
  RegKeyNode,
  RegValueDiffRow,
  RegValueEntry,
  RegValueType,
  RegexReplaceResult,
  RemoteProfile,
  RemoteProtocol,
  RemoteRangeChunk,
  RemoteSecret,
  RenderedPdfPage,
  ReportReviewComment,
  SessionKind,
  SqliteSchemaDiffItem,
  SqliteSchemaDiffKind,
  SqliteSchemaDiffResult,
  StructuredFormat,
  StructuredMergeConflict,
  StructuredMergeResult,
  SvnBlameLine,
  SvnLogEntry,
  SyncConflictPolicy,
  SyncExecutionReport,
  SyncOptions,
  TableColumnSummary,
  TableCompareOptions,
  TableGroupByEntry,
  TableGroupByResult,
  TableMergeCell,
  TableMergeResult,
  TableMergeRow,
  TableMergeRowKind,
  TableMergeSummary,
  TableSortSpec,
  TextDiffOptions,
  TextFileDocument,
  TextFileDto,
  ThreeWayAlignmentAnchor,
  ThreeWayMergeOptions,
  TwoWayMergeChoice,
  TwoWayMergeHunk,
  TwoWayMergeHunkKind,
  TwoWayMergeResult,
  ZipBatchOp,
  ZipMutationReport,
};
import {
  exportHexSliceAsCodeWeb,
  inspectHexExtendedTypesWeb,
} from './webEngine/hexProWeb';
import { evaluateTableFilterExprWeb } from './webEngine/sqliteTableWeb';
import {
  HARMONY_LICENSE_STORAGE_KEY,
  noncommercialLicenseStatus,
  verifyOfflineLicenseTokenWeb,
} from '../utils/licenseVerify';
import type { HarmonyBridgeApi, HarmonyOcrResultDto } from './webEngine';

type WebEngineModule = typeof import('./webEngine');
let webEnginePromise: Promise<WebEngineModule> | null = null;
function loadWebEngine(): Promise<WebEngineModule> {
  return (webEnginePromise ??= import('./webEngine'));
}

type PatchApplyModule = typeof import('../utils/patchApply');
let patchApplyPromise: Promise<PatchApplyModule> | null = null;
function loadPatchApply(): Promise<PatchApplyModule> {
  return (patchApplyPromise ??= import('../utils/patchApply'));
}

type SemanticDiffModule = typeof import('../utils/semanticDiff');
let semanticDiffPromise: Promise<SemanticDiffModule> | null = null;
function loadSemanticDiff(): Promise<SemanticDiffModule> {
  return (semanticDiffPromise ??= import('../utils/semanticDiff'));
}

type PdfVisualModule = typeof import('../utils/pdfVisual');
let pdfVisualPromise: Promise<PdfVisualModule> | null = null;
function loadPdfVisual(): Promise<PdfVisualModule> {
  return (pdfVisualPromise ??= import('../utils/pdfVisual'));
}

type DocumentTextModule = typeof import('../utils/documentText');
let documentTextPromise: Promise<DocumentTextModule> | null = null;
function loadDocumentText(): Promise<DocumentTextModule> {
  return (documentTextPromise ??= import('../utils/documentText'));
}

function getHarmonyBridge(): HarmonyBridgeApi | null {
  if (typeof window === 'undefined') return null;
  const bridge = (window as Window & { __CLEARDIFF_HARMONY__?: HarmonyBridgeApi })
    .__CLEARDIFF_HARMONY__;
  return bridge && typeof bridge.getPlatform === 'function' ? bridge : null;
}

function makeUuid(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID();
  }
  if (typeof crypto !== 'undefined' && typeof crypto.getRandomValues === 'function') {
    const buf = new Uint8Array(16);
    crypto.getRandomValues(buf);
    buf[6] = (buf[6] & 0x0f) | 0x40;
    buf[8] = (buf[8] & 0x3f) | 0x80;
    const hex = Array.from(buf, (b) => b.toString(16).padStart(2, '0')).join('');
    return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
  }
  return `cd-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

function isHarmonyCancelError(err: unknown): boolean {
  if (!err) return false;
  const code =
    typeof err === 'object' && err !== null && 'code' in err
      ? String((err as { code?: unknown }).code ?? '')
      : '';
  const msg = err instanceof Error ? err.message : String(err);
  return (
    code === '13900042' ||
    code === '14000011' ||
    /\b(cancel(?:led|ed)?|user[_\s-]*cancel|aborted)\b/i.test(msg) ||
    /已取消|用户取消/.test(msg)
  );
}

function escapeHtmlBasic(s: string): string {
  return s
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function isHarmonyRuntime(): boolean {
  return getHarmonyBridge() !== null;
}

export interface HarmonyPendingOpenItem {
  path: string;
  isDir: boolean;
}

export interface HarmonyPendingOpenPayload {
  items: HarmonyPendingOpenItem[];
  menuHandler: string;
}

export function consumeHarmonyPendingOpenPayload(): HarmonyPendingOpenPayload | null {
  const harmony = getHarmonyBridge();
  if (!harmony) return null;
  if (typeof harmony.consumePendingOpenPayloadJson === 'function') {
    const raw = harmony.consumePendingOpenPayloadJson();
    if (typeof raw === 'string' && raw.trim()) {
      try {
        const parsed = JSON.parse(raw) as { items?: unknown[]; menuHandler?: unknown };
        if (Array.isArray(parsed?.items)) {
          const items: HarmonyPendingOpenItem[] = parsed.items
            .filter(
              (x): x is { path: string; isDir?: boolean } =>
                Boolean(x) && typeof x === 'object' && typeof (x as { path?: unknown }).path === 'string',
            )
            .map((x) => ({ path: x.path.trim(), isDir: Boolean(x.isDir) }))
            .filter((x) => Boolean(x.path));
          if (items.length > 0) {
            return {
              items,
              menuHandler: typeof parsed.menuHandler === 'string' ? parsed.menuHandler : '',
            };
          }
        }
      } catch {
        // fallback below
      }
    }
  }
  const single = consumeHarmonyPendingOpenFile();
  if (single) {
    return { items: [{ path: single, isDir: false }], menuHandler: '' };
  }
  return null;
}

export function consumeHarmonyPendingOpenFile(): string | null {
  const harmony = getHarmonyBridge();
  if (harmony && typeof harmony.consumePendingOpenFile === 'function') {
    const uri = harmony.consumePendingOpenFile();
    return typeof uri === 'string' && uri.trim() ? uri.trim() : null;
  }
  return null;
}

export function revokeHarmonyPrivacyConsent(): boolean {
  const harmony = getHarmonyBridge();
  if (harmony && typeof harmony.revokePrivacyConsent === 'function') {
    return Boolean(harmony.revokePrivacyConsent());
  }
  return false;
}

export function getHarmonySystemDarkMode(): boolean | null {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.isSystemDarkMode !== 'function') return null;
  try {
    return Boolean(harmony.isSystemDarkMode());
  } catch {
    return null;
  }
}

export function getHarmonySystemLanguage(): Locale | null {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.getSystemLanguage !== 'function') return null;
  try {
    const lang = String(harmony.getSystemLanguage() || '').trim();
    if (!lang) return null;
    return matchLocaleTag(lang) ?? 'en';
  } catch {
    return null;
  }
}

export async function getInitialLocale(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  try {
    return await invoke<string | null>('get_initial_locale_cmd');
  } catch {
    return null;
  }
}

export function setHarmonyWindowTitle(title: string): void {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.setWindowTitle !== 'function') return;
  try {
    void harmony.setWindowTitle(title);
  } catch {
    // ignore
  }
}

export function setHarmonyUnsavedChanges(dirty: boolean): void {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.setHasUnsavedChanges !== 'function') return;
  try {
    void harmony.setHasUnsavedChanges(Boolean(dirty));
  } catch {
    // ignore
  }
}

export async function exitHarmonyApp(): Promise<void> {
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.exitApp !== 'function') return;
  try {
    await harmony.exitApp();
  } catch {
    // ignore
  }
}

export async function getHarmonyFileSize(path: string): Promise<number | null> {
  const p = path.trim();
  if (!p || p.startsWith('demo://') || p.includes('!/')) return null;
  const harmony = getHarmonyBridge();
  if (!harmony || typeof harmony.statFileJson !== 'function') return null;
  try {
    const raw = await harmony.statFileJson(p);
    const parsed = JSON.parse(raw) as { size?: number; isDir?: boolean };
    if (parsed.isDir) return null;
    return typeof parsed.size === 'number' && Number.isFinite(parsed.size) ? parsed.size : null;
  } catch {
    return null;
  }
}

export async function getAppInfo(): Promise<AppInfoDto> {
  if (isTauriRuntime()) {
    return invoke<AppInfoDto>('get_app_info_cmd');
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    return {
      version: harmony.getAppVersion() || __APP_VERSION__,
      platform: 'harmonyos-pc',
      arch: 'arm64',
      workspaceDir: trIpc('本机离线工作区', 'Local Offline Workspace'),
      portable: false,
    };
  }
  return {
    version: __APP_VERSION__,
    platform: 'web',
    arch: 'browser',
    workspaceDir: 'browser-storage',
    portable: false,
  };
}

export async function exportDiagnostics(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  return invoke<string | null>('export_diagnostics_cmd');
}

export async function getCliLaunchArgs(): Promise<CliLaunchArgs | null> {
  if (!isTauriRuntime()) return null;
  return invoke<CliLaunchArgs | null>('get_cli_launch_args_cmd');
}

export async function drainPendingOpenCompares(): Promise<CliLaunchArgs[]> {
  if (!isTauriRuntime()) return [];
  return invoke<CliLaunchArgs[]>('drain_pending_open_compares_cmd');
}

export async function drainPendingLicenseImports(): Promise<LicenseImportIntent[]> {
  if (!isTauriRuntime()) return [];
  return invoke<LicenseImportIntent[]>('drain_pending_license_imports_cmd');
}

/**
 * Returns false when the current runtime intentionally withholds background OS clipboard read
 * (e.g. HarmonyOS PC zero-clipboard-permission mode), so views can show a manual Ctrl+V prompt.
 */
export function canReadClipboard(): boolean {
  const harmony = getHarmonyBridge();
  if (harmony) {
    return typeof harmony.readClipboardText === 'function';
  }
  return true;
}

/**
 * Reads plain text from the OS clipboard natively on desktop and HarmonyOS,
 * falling back cleanly to browser clipboard APIs on web previews.
 */
export async function readClipboardText(): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('read_clipboard_text_cmd');
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    const web = await loadWebEngine();
    const res = await web.harmonyReadClipboardText();
    return res ?? '';
  }
  if (typeof navigator !== 'undefined' && navigator.clipboard?.readText) {
    return navigator.clipboard.readText();
  }
  throw new Error('Clipboard read unavailable');
}

/**
 * Writes plain text to the OS clipboard natively on desktop (Tauri `arboard`)
 * and HarmonyOS Pasteboard, falling back cleanly on web previews.
 */
export async function writeClipboardText(text: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('write_clipboard_text_cmd', { text });
    return;
  }
  const harmony = getHarmonyBridge();
  if (harmony && typeof harmony.writeClipboardText === 'function') {
    const ok = await harmony.writeClipboardText(text);
    if (ok) return;
  }
  if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(text);
      return;
    } catch {
      // fall through to textarea fallback
    }
  }
  if (typeof document !== 'undefined') {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    ta.style.pointerEvents = 'none';
    document.body.appendChild(ta);
    ta.select();
    document.execCommand('copy');
    document.body.removeChild(ta);
    return;
  }
  throw new Error('Clipboard write unavailable');
}

export async function getShellIntegrationStatus(): Promise<ShellMenuStatus> {
  if (!isTauriRuntime()) {
    return {
      supported: false,
      registered: false,
      platform: isHarmonyRuntime() ? 'harmonyos-pc' : 'web',
      detail: '',
      savedLeftPath: null,
    };
  }
  return invoke<ShellMenuStatus>('get_shell_integration_status_cmd');
}

export async function registerShellIntegration(locale: string): Promise<ShellMenuStatus> {
  if (!isTauriRuntime()) {
    throw new Error('OS context menu integration requires the desktop client');
  }
  return invoke<ShellMenuStatus>('register_shell_integration_cmd', { locale });
}

export async function unregisterShellIntegration(): Promise<ShellMenuStatus> {
  if (!isTauriRuntime()) {
    throw new Error('OS context menu integration requires the desktop client');
  }
  return invoke<ShellMenuStatus>('unregister_shell_integration_cmd');
}

export async function pickFile(
  title?: string,
  filterName?: string,
  extensions?: string[],
): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>('pick_file_cmd', {
      title: title ?? null,
      filterName: filterName ?? null,
      extensions: extensions ?? null,
    });
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    try {
      const uri = await harmony.pickFile(title || trIpc('选择文件', 'Select File'));
      return uri && uri.trim() ? uri.trim() : null;
    } catch (err) {
      if (isHarmonyCancelError(err)) return null;
      throw err;
    }
  }
  return null;
}

export async function pickFolder(title?: string): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>('pick_folder_cmd', { title: title ?? null });
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    try {
      const uri = await harmony.pickFolder(title || trIpc('选择文件夹', 'Select Folder'));
      return uri && uri.trim() ? uri.trim() : null;
    } catch (err) {
      if (isHarmonyCancelError(err)) return null;
      throw err;
    }
  }
  return null;
}

export async function saveFileDialog(
  title?: string,
  defaultName?: string,
  filterName?: string,
  extensions?: string[],
): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>('save_file_dialog_cmd', {
      title: title ?? null,
      defaultName: defaultName ?? null,
      filterName: filterName ?? null,
      extensions: extensions ?? null,
    });
  }
  const cleanDefault = defaultName?.trim();
  if (cleanDefault) return cleanDefault;
  const ext = extensions?.[0]?.trim().replace(/^\./, '');
  return ext ? `cleardiff.${ext}` : 'cleardiff.txt';
}

export async function revealInExplorer(path: string): Promise<'opened' | 'copied'> {
  if (isTauriRuntime()) {
    await invoke('reveal_in_explorer_cmd', { path });
    return 'opened';
  }
  await writeClipboardText(path);
  return 'copied';
}

export async function openExternalUrl(url: string): Promise<void> {
  const trimmed = url.trim();
  if (!trimmed || trimmed.length > 2048 || /[\u0000-\u001f\u007f]/.test(trimmed)) {
    throw new Error(trIpc('无效的链接', 'Invalid URL'));
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error(trIpc('无效的链接', 'Invalid URL'));
  }
  if (parsed.protocol !== 'https:' || !parsed.hostname) {
    throw new Error(trIpc('仅允许打开 https:// 链接', 'Only https:// URLs are allowed'));
  }
  const safeUrl = parsed.toString();
  if (isTauriRuntime()) {
    await invoke('open_external_url_cmd', { url: safeUrl });
    return;
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    const ok = await harmony.openExternalUrl(safeUrl);
    if (!ok) throw new Error(trIpc('无法打开外部链接', 'Failed to open external URL'));
    return;
  }
  window.open(safeUrl, '_blank', 'noopener,noreferrer');
}

export type WatchChangeCallback = (tabId: string, paths: string[]) => void;

let harmonyWatchedTabId = '';
let harmonyWatchDirectCallback: WatchChangeCallback | null = null;
const harmonyFileChangeListeners = new Set<(payload: { tabId: string; paths: string[] }) => void>();

export function onHarmonyFileChanged(
  listener: (payload: { tabId: string; paths: string[] }) => void,
): () => void {
  harmonyFileChangeListeners.add(listener);
  return () => {
    harmonyFileChangeListeners.delete(listener);
  };
}

export async function watchActivePaths(
  tabId: string,
  paths: string[],
  onChanged?: WatchChangeCallback | null,
): Promise<void> {
  if (isTauriRuntime()) {
    try {
      await invoke('watch_active_paths_cmd', { tabId, paths });
    } catch {
      // Non-fatal if OS watcher quota is reached
    }
    return;
  }
  const harmony = getHarmonyBridge();
  if (!harmony) return;
  const cleanPaths = paths
    .map((p) => p.trim())
    .filter(
      (p) =>
        Boolean(p) &&
        !p.startsWith('demo://') &&
        !p.startsWith('remote://') &&
        !p.startsWith('git::') &&
        !p.startsWith('reg://'),
    );
  if (!tabId || cleanPaths.length === 0) {
    harmonyWatchedTabId = '';
    harmonyWatchDirectCallback = null;
    if (typeof window !== 'undefined') {
      window.__cleardiffHarmonyFileChanged = undefined;
    }
    try {
      harmony.unwatchLocalPaths?.();
    } catch {
      // Non-fatal on teardown
    }
    return;
  }
  harmonyWatchedTabId = tabId;
  if (onChanged !== undefined) {
    harmonyWatchDirectCallback = onChanged;
  }
  if (typeof window !== 'undefined') {
    window.__cleardiffHarmonyFileChanged = (changedPath: string) => {
      const normalized = typeof changedPath === 'string' ? changedPath.trim() : '';
      if (!normalized || !harmonyWatchedTabId) return;
      const activeId = harmonyWatchedTabId;
      const changedList = [normalized];
      try {
        harmonyWatchDirectCallback?.(activeId, changedList);
      } catch {
        // Isolate callback errors
      }
      for (const listener of harmonyFileChangeListeners) {
        try {
          listener({ tabId: activeId, paths: changedList });
        } catch {
          // Isolate subscriber errors
        }
      }
      if (typeof CustomEvent === 'function') {
        window.dispatchEvent(
          new CustomEvent('cleardiff:external-change', {
            detail: { tabId: activeId, paths: changedList },
          }),
        );
      }
    };
  }
  try {
    harmony.watchLocalPaths?.(JSON.stringify(cleanPaths));
  } catch {
    // Non-fatal if Harmony watcher quota or capability is unavailable
  }
}

export async function detectSessionKind(
  leftPath: string,
  rightPath: string,
  basePath?: string | null,
): Promise<SessionKind> {
  if (isTauriRuntime()) {
    return invoke<SessionKind>('detect_session_kind_cmd', {
      leftPath,
      rightPath,
      basePath: basePath ?? null,
    });
  }
  const web = await loadWebEngine();
  if (!basePath) {
    const isReg = (p: string) => web.isRegFilePathWeb(p) || web.isLiveRegistryPathWeb(p);
    const lt = leftPath.trim();
    const rt = rightPath.trim();
    if ((isReg(lt) && (!rt || isReg(rt))) || (!lt && isReg(rt))) {
      return 'registryCompare';
    }
  }
  return web.detectSessionKindWeb(leftPath, rightPath, basePath ?? undefined);
}

export async function loadSessionStore(): Promise<SessionStoreData> {
  if (isTauriRuntime()) {
    return invoke<SessionStoreData>('load_session_store_cmd');
  }
  const web = await loadWebEngine();
  return web.loadStoreWeb();
}

export async function upsertSession(session: SavedSession): Promise<SavedSession> {
  if (isTauriRuntime()) {
    return invoke<SavedSession>('upsert_session_cmd', { session });
  }
  const web = await loadWebEngine();
  const store = web.loadStoreWeb();
  const next: SavedSession = {
    ...session,
    id: session.id || makeUuid(),
    updatedAt: new Date().toISOString(),
  };
  const idx = store.sessions.findIndex((s) => s.id === next.id);
  if (idx >= 0) store.sessions[idx] = next;
  else store.sessions.unshift(next);
  web.saveStoreWeb(store);
  return next;
}

export async function deleteSession(id: string): Promise<boolean> {
  if (isTauriRuntime()) {
    return invoke<boolean>('delete_session_cmd', { id });
  }
  const web = await loadWebEngine();
  const store = web.loadStoreWeb();
  const prev = store.sessions.length;
  store.sessions = store.sessions.filter((s) => s.id !== id);
  web.saveStoreWeb(store);
  return store.sessions.length !== prev;
}

export async function recordRecent(
  kind: SessionKind,
  leftPath: string,
  rightPath: string,
  basePath?: string | null,
): Promise<SessionStoreData> {
  if (isTauriRuntime()) {
    return invoke<SessionStoreData>('record_recent_cmd', {
      kind,
      leftPath,
      rightPath,
      basePath: basePath ?? null,
    });
  }
  const web = await loadWebEngine();
  const store = web.loadStoreWeb();
  store.recents = store.recents.filter(
    (r) => !(r.kind === kind && r.leftPath === leftPath && r.rightPath === rightPath),
  );
  store.recents.unshift({
    id: makeUuid(),
    kind,
    leftPath,
    rightPath,
    basePath: basePath ?? null,
    openedAt: new Date().toISOString(),
  });
  store.recents = store.recents.slice(0, 40);
  web.saveStoreWeb(store);
  return store;
}

export async function deleteRecent(id: string): Promise<SessionStoreData> {
  if (isTauriRuntime()) {
    return invoke<SessionStoreData>('delete_recent_cmd', { id });
  }
  const web = await loadWebEngine();
  const store = web.loadStoreWeb();
  store.recents = store.recents.filter((r) => r.id !== id);
  web.saveStoreWeb(store);
  return store;
}

export async function clearRecents(): Promise<SessionStoreData> {
  if (isTauriRuntime()) {
    return invoke<SessionStoreData>('clear_recents_cmd');
  }
  const web = await loadWebEngine();
  const store = web.loadStoreWeb();
  store.recents = [];
  web.saveStoreWeb(store);
  return store;
}

export async function savePreferences(preferences: AppPreferences): Promise<AppPreferences> {
  if (isTauriRuntime()) {
    return invoke<AppPreferences>('save_preferences_cmd', { preferences });
  }
  const web = await loadWebEngine();
  const store = web.loadStoreWeb();
  store.preferences = preferences;
  web.saveStoreWeb(store);
  return preferences;
}

export async function upsertFilterPreset(preset: FolderFilterPreset): Promise<FolderFilterPreset[]> {
  if (isTauriRuntime()) {
    return invoke<FolderFilterPreset[]>('upsert_filter_preset_cmd', { preset });
  }
  const web = await loadWebEngine();
  const store = web.loadStoreWeb();
  const list = store.folderFilterPresets ?? [];
  const cleanName = preset.name.trim();
  if (!cleanName) throw new Error(trIpc('预设名称不能为空', 'Preset name cannot be empty'));
  const next: FolderFilterPreset = {
    name: cleanName,
    includeMasks: preset.includeMasks.map((s) => s.trim()).filter(Boolean),
    excludeMasks: preset.excludeMasks.map((s) => s.trim()).filter(Boolean),
    updatedAt: new Date().toISOString(),
  };
  const lower = cleanName.toLowerCase();
  const idx = list.findIndex((p) => p.name.trim().toLowerCase() === lower);
  if (idx >= 0) list[idx] = next;
  else list.push(next);
  list.sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()));
  store.folderFilterPresets = list;
  web.saveStoreWeb(store);
  return list;
}

export async function deleteFilterPreset(name: string): Promise<FolderFilterPreset[]> {
  if (isTauriRuntime()) {
    return invoke<FolderFilterPreset[]>('delete_filter_preset_cmd', { name });
  }
  const web = await loadWebEngine();
  const store = web.loadStoreWeb();
  const lower = name.trim().toLowerCase();
  store.folderFilterPresets = (store.folderFilterPresets ?? []).filter(
    (p) => p.name.trim().toLowerCase() !== lower,
  );
  web.saveStoreWeb(store);
  return store.folderFilterPresets;
}

export async function ensureDemoWorkspace(): Promise<DemoPathsDto> {
  if (isTauriRuntime()) {
    return invoke<DemoPathsDto>('ensure_demo_workspace_cmd');
  }
  const web = await loadWebEngine();
  return web.getWebDemoPaths();
}

export async function readTextFile(
  path: string,
  encodingOverrideOrOptions?: string | TextReadOptions | null,
  pdfPassword?: string | null,
  extractOptions?: Omit<TextReadOptions, 'encodingOverride' | 'pdfPassword' | 'archivePassword'> | null,
): Promise<TextFileDocument> {
  let encodingOverride: string | null = null;
  let resolvedPdfPassword: string | null = pdfPassword ?? null;
  let resolvedArchivePassword: string | null = null;
  let resolvedExtract: Omit<TextReadOptions, 'encodingOverride' | 'pdfPassword' | 'archivePassword'> | null =
    extractOptions ?? null;

  if (encodingOverrideOrOptions && typeof encodingOverrideOrOptions === 'object') {
    encodingOverride = encodingOverrideOrOptions.encodingOverride ?? null;
    resolvedPdfPassword = encodingOverrideOrOptions.pdfPassword ?? resolvedPdfPassword;
    resolvedArchivePassword = encodingOverrideOrOptions.archivePassword ?? null;
    resolvedExtract = {
      includeCommentsAndHeaders: encodingOverrideOrOptions.includeCommentsAndHeaders,
      includeFormatting: encodingOverrideOrOptions.includeFormatting,
      includeMediaManifest: encodingOverrideOrOptions.includeMediaManifest,
      enableOcrFallback: encodingOverrideOrOptions.enableOcrFallback,
      ocrLanguage: encodingOverrideOrOptions.ocrLanguage,
      ocrBinaryPath: encodingOverrideOrOptions.ocrBinaryPath,
    };
  } else {
    encodingOverride = encodingOverrideOrOptions ?? null;
  }

  const hasExtractOpts = Boolean(
    resolvedExtract &&
      (resolvedExtract.includeCommentsAndHeaders === false ||
        resolvedExtract.includeFormatting ||
        resolvedExtract.includeMediaManifest ||
        resolvedExtract.enableOcrFallback ||
        resolvedExtract.ocrLanguage ||
        resolvedExtract.ocrBinaryPath),
  );

  if (isTauriRuntime()) {
    return invoke<TextFileDocument>('read_text_file_cmd', {
      path,
      encodingOverride,
      pdfPassword: resolvedPdfPassword,
      extractOptions: hasExtractOpts ? resolvedExtract : null,
      archivePassword: resolvedArchivePassword,
    });
  }
  const web = await loadWebEngine();
  if (hasExtractOpts && resolvedExtract) {
    const docMod = await loadDocumentText();
    const fileName = path.split(/[\\/]/).pop() || path;
    const docKind = docMod.documentKindFromPath(fileName);
    if (docKind) {
      const bytes = await web.readRawBytesWeb(path);
      const extracted = await docMod.extractDocumentFromBytes(fileName, bytes, {
        includeCommentsAndHeaders: resolvedExtract.includeCommentsAndHeaders,
        includeFormatting: resolvedExtract.includeFormatting,
        includeMediaManifest: resolvedExtract.includeMediaManifest,
      });
      if (extracted) {
        const content = extracted.text;
        return {
          path,
          fileName,
          content,
          encoding: 'UTF-8',
          hasBom: false,
          lineEnding: 'LF',
          byteSize: bytes.length,
          lineCount: content === '' ? 0 : content.split('\n').length,
          language: 'plaintext',
          isBinary: false,
          readOnly: true,
          modifiedMs: Date.now(),
          sourceFormat: extracted.format,
          extractionNote: trIpc(
            docMod.documentExtractionNote(docKind, false),
            docMod.documentExtractionNote(docKind, true),
          ),
        };
      }
    }
  }
  if (/\.ipynb$/i.test(path.trim())) {
    const store = web.loadStoreWeb();
    const convs = store.preferences.fileFormatConverters;
    const ipynbRule =
      convs === undefined
        ? { id: 'builtin-ipynb', name: 'Jupyter Notebook (.ipynb)', enabled: true, builtin: 'ipynb_code' }
        : convs.find((r) => r.enabled && r.builtin === 'ipynb_code');
    if (ipynbRule) {
      try {
        const rawDoc = await web.readTextFileWeb(path, 'UTF-8');
        const converted = convertIpynbTextWeb(rawDoc.content);
        const content = converted.content;
        return {
          ...rawDoc,
          content,
          encoding: 'UTF-8',
          hasBom: false,
          lineEnding: 'LF',
          lineCount: content === '' ? 0 : content.split('\n').length,
          language: converted.suggestedLanguage,
          isBinary: false,
          readOnly: true,
          sourceFormat: ipynbRule.id,
          extractionNote: trIpc(
            `已通过转换规则「${ipynbRule.name}」提取可比对文本（只读保护原文件）`,
            `Converted via '${ipynbRule.name}' (read-only to protect original file)`,
          ),
          convertedByRule: ipynbRule.name,
        };
      } catch {
        // Fall through to raw text read if notebook JSON is malformed
      }
    }
  }
  return web.readTextFileWeb(path, encodingOverride);
}

export async function saveTextFile(
  path: string,
  content: string,
  encoding: string,
  lineEnding: string,
  withBom: boolean,
  archivePassword?: string | null,
): Promise<TextFileStats> {
  if (isTauriRuntime()) {
    return invoke<TextFileStats>('save_text_file_cmd', {
      path,
      content,
      encoding,
      lineEnding,
      withBom,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.saveTextFileWeb(path, content, encoding, lineEnding, withBom);
}

export async function diffTexts(
  left: string,
  right: string,
  options: TextDiffOptions,
): Promise<TextDiffResult> {
  if (isTauriRuntime()) {
    return invoke<TextDiffResult>('diff_texts_cmd', { left, right, options });
  }
  const web = await loadWebEngine();
  return web.diffTextsWeb(left, right, options);
}

/** @deprecated Use {@link mergeThreeWayEx} or {@link mergeThreeWayStructured} instead. */
export async function mergeThreeWay(
  left: string,
  base: string,
  right: string,
  options?: MergeOptions | null,
): Promise<ThreeWayMergeResult> {
  if (isTauriRuntime()) {
    return invoke<ThreeWayMergeResult>('merge_three_way_cmd', {
      left,
      base,
      right,
      options: options ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.mergeThreeWayWeb(left, base, right, options ?? undefined);
}

export async function mergeThreeWayStructured(
  leftText: string,
  baseText: string,
  rightText: string,
  format?: StructuredFormat | null,
  fileHint?: string | null,
): Promise<StructuredMergeResult> {
  if (isTauriRuntime()) {
    return invoke<StructuredMergeResult>('merge_three_way_structured_cmd', {
      leftText,
      baseText,
      rightText,
      format: format ?? null,
      fileHint: fileHint ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.mergeThreeWayStructuredWeb(
    leftText,
    baseText,
    rightText,
    format ?? 'auto',
    fileHint ?? null,
  );
}

export async function computeLineDetailAlignment(
  leftLine: string,
  rightLine: string,
): Promise<LineDetailAlignment> {
  if (isTauriRuntime()) {
    return invoke<LineDetailAlignment>('compute_line_detail_alignment_cmd', {
      leftLine,
      rightLine,
    });
  }
  const web = await loadWebEngine();
  return web.computeLineDetailAlignmentWeb(leftLine, rightLine);
}

export async function mergeTwoWayLines(
  leftText: string,
  rightText: string,
  options?: Partial<TextDiffOptions> | null,
): Promise<TwoWayMergeResult> {
  if (isTauriRuntime()) {
    return invoke<TwoWayMergeResult>('merge_two_way_lines_cmd', {
      leftText,
      rightText,
      options: options ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.mergeTwoWayLinesWeb(leftText, rightText, options ?? undefined);
}

export async function buildPatchSideBySidePreview(patchText: string): Promise<PatchVisualPreview> {
  if (isTauriRuntime()) {
    return invoke<PatchVisualPreview>('build_patch_side_by_side_preview_cmd', { patchText });
  }
  const web = await loadWebEngine();
  return web.buildPatchSideBySidePreviewWeb(patchText);
}

export async function parseUnifiedPatch(patchText: string): Promise<UnifiedPatch> {
  if (isTauriRuntime()) {
    return invoke<UnifiedPatch>('parse_unified_patch_cmd', { patchText });
  }
  const mod = await loadPatchApply();
  return mod.parseUnifiedPatch(patchText);
}

export async function applyPatchText(
  original: string,
  patchText: string,
  fileIndex = 0,
  options?: Partial<PatchApplyOptions>,
): Promise<PatchApplyResult> {
  if (isTauriRuntime()) {
    return invoke<PatchApplyResult>('apply_unified_patch_cmd', {
      original,
      patchText,
      fileIndex,
      options: options ?? null,
    });
  }
  const mod = await loadPatchApply();
  return mod.applyPatchText(original, patchText, fileIndex, options);
}

export const applyUnifiedPatch = applyPatchText;

export async function applyPatchToDirectory(
  rootDir: string,
  patchText: string,
  dryRun = false,
  reverse = false,
): Promise<DirectoryPatchResult> {
  if (isTauriRuntime()) {
    return invoke<DirectoryPatchResult>('apply_patch_to_directory_cmd', {
      rootDir,
      patchText,
      dryRun,
      reverse,
    });
  }
  throw new Error(
    trIpc(
      '目录级原子批量补丁应用仅在桌面客户端中提供',
      'Atomic multi-file directory patching requires the desktop client',
    ),
  );
}

export async function exportUnifiedPatch(
  leftLabel: string,
  rightLabel: string,
  left: string,
  right: string,
  contextRadius = 3,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_unified_patch_cmd', {
      leftLabel,
      rightLabel,
      left,
      right,
      contextRadius,
    });
  }
  const web = await loadWebEngine();
  return web.exportUnifiedPatchWeb(leftLabel, rightLabel, left, right, contextRadius);
}

export async function exportTextDiffHtml(
  title: string,
  leftLabel: string,
  rightLabel: string,
  left: string,
  right: string,
  options: TextDiffOptions,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_text_diff_html_cmd', {
      title,
      leftLabel,
      rightLabel,
      left,
      right,
      options,
      locale: localeTag(),
    });
  }
  const web = await loadWebEngine();
  const diff = web.diffTextsWeb(left, right, options);
  return web.exportTextHtmlWeb(title, leftLabel, rightLabel, diff);
}

export interface FolderCompareRunHooks {
  signal?: AbortSignal;
  jobId?: string;
  onProgress?: (done: number, total: number, currentRel: string) => void;
  /** Optional (web/Harmony engine only): fired after each side's folder scan finishes */
  onScanProgress?: (scanned: number, root: string, rootsDone: number) => void;
}

interface FolderCompareProgressPayload {
  jobId: string;
  phase: 'scan' | 'compare';
  scanned: number;
  done: number;
  total: number;
  current: string;
}

function makeAbortError(): Error {
  const err = new Error('Aborted');
  err.name = 'AbortError';
  return err;
}

export async function cancelScanJob(jobId: string): Promise<boolean> {
  if (!jobId.trim()) return false;
  if (isTauriRuntime()) {
    try {
      return await invoke<boolean>('cancel_scan_job_cmd', { jobId });
    } catch {
      return false;
    }
  }
  try {
    const web = await loadWebEngine();
    return web.cancelScanJobWeb(jobId);
  } catch {
    return false;
  }
}

export async function compareFolders(
  leftRoot: string,
  rightRoot: string,
  options: FolderCompareOptions,
  hooks?: FolderCompareRunHooks,
): Promise<FolderCompareResult> {
  if (isTauriRuntime()) {
    const signal = hooks?.signal;
    if (signal?.aborted) throw makeAbortError();
    const jobId = makeUuid();
    let unlisten: (() => void) | null = null;
    const onAbort = () => {
      void cancelScanJob(jobId);
    };
    signal?.addEventListener('abort', onAbort, { once: true });
    try {
      if (hooks?.onProgress || hooks?.onScanProgress) {
        try {
          const { listen } = await import('@tauri-apps/api/event');
          const off = await listen<FolderCompareProgressPayload>('folder-compare-progress', (ev) => {
            const p = ev.payload;
            if (!p || p.jobId !== jobId || signal?.aborted) return;
            if (p.phase === 'scan') {
              hooks.onScanProgress?.(p.scanned, '', 0);
            } else if (p.phase === 'compare') {
              hooks.onProgress?.(p.done, p.total, p.current);
            }
          });
          if (signal?.aborted) {
            off();
            throw makeAbortError();
          }
          unlisten = off;
        } catch (err) {
          if ((err as { name?: string })?.name === 'AbortError') throw err;
          // Progress listener is best-effort; continue compare if event API is unavailable
        }
      }
      if (signal?.aborted) throw makeAbortError();
      return await invoke<FolderCompareResult>('compare_folders_cmd', {
        leftRoot,
        rightRoot,
        options,
        jobId,
      });
    } catch (err) {
      if (signal?.aborted || String(err).includes('CLEARDIFF_CANCELLED')) {
        throw makeAbortError();
      }
      throw err;
    } finally {
      signal?.removeEventListener('abort', onAbort);
      if (unlisten) {
        unlisten();
        unlisten = null;
      }
    }
  }
  const web = await loadWebEngine();
  return web.compareFoldersWeb(leftRoot, rightRoot, options, hooks);
}

const WEB_SYNC_STATE_DB_PREFIX = 'cleardiff.syncStateDb.v1:';

function syncStateDbStorageKey(leftRoot: string, rightRoot: string): string {
  return `${WEB_SYNC_STATE_DB_PREFIX}${leftRoot.trim()}\0${rightRoot.trim()}`;
}

function loadWebSyncStateDb(
  leftRoot: string,
  rightRoot: string,
): import('./webEngine/folderEngine').SyncStateDbWeb | null {
  try {
    if (typeof localStorage === 'undefined') return null;
    const raw = localStorage.getItem(syncStateDbStorageKey(leftRoot, rightRoot));
    if (!raw) return null;
    const parsed = JSON.parse(raw) as import('./webEngine/folderEngine').SyncStateDbWeb;
    if (parsed && typeof parsed === 'object' && parsed.entries && typeof parsed.entries === 'object') {
      return parsed;
    }
  } catch {
    // ignore corrupted local baseline
  }
  return null;
}

function saveWebSyncStateDb(
  leftRoot: string,
  rightRoot: string,
  db: import('./webEngine/folderEngine').SyncStateDbWeb,
): void {
  try {
    if (typeof localStorage === 'undefined') return;
    localStorage.setItem(syncStateDbStorageKey(leftRoot, rightRoot), JSON.stringify(db));
  } catch {
    // ignore storage quota errors
  }
}

export async function planFolderSync(
  leftRoot: string,
  rightRoot: string,
  preset: SyncPreset,
  options: FolderCompareOptions,
  useStatefulTwoWayDb?: boolean | null,
): Promise<SyncPlan> {
  if (isTauriRuntime()) {
    return invoke<SyncPlan>('plan_folder_sync_cmd', {
      leftRoot,
      rightRoot,
      preset,
      options,
      useStatefulTwoWayDb: useStatefulTwoWayDb ?? null,
    });
  }
  const web = await loadWebEngine();
  if (useStatefulTwoWayDb && preset === 'twoWayUpdate') {
    const cmp = await web.compareFoldersWeb(leftRoot, rightRoot, options);
    const prevDb = loadWebSyncStateDb(leftRoot, rightRoot);
    return web.planStatefulTwoWaySyncWeb(cmp, prevDb);
  }
  return web.planFolderSyncWeb(leftRoot, rightRoot, preset, options);
}

export async function executeFolderSync(
  leftRoot: string,
  rightRoot: string,
  items: SyncActionItem[],
  permanentDeleteOrOptions?: boolean | SyncOptions,
): Promise<SyncExecutionReport> {
  const opts: SyncOptions =
    typeof permanentDeleteOrOptions === 'boolean'
      ? { permanentDelete: permanentDeleteOrOptions }
      : (permanentDeleteOrOptions ?? {});
  if (isTauriRuntime()) {
    return invoke<SyncExecutionReport>('execute_folder_sync_cmd', {
      leftRoot,
      rightRoot,
      items,
      permanentDelete: opts.permanentDelete ?? null,
      backupDir: opts.backupDir ?? null,
      syncPermissions: opts.syncPermissions ?? null,
      verifyAfterCopy: opts.verifyAfterCopy ?? null,
      useStatefulTwoWayDb: opts.useStatefulTwoWayDb ?? null,
      maxBytesPerSec: opts.maxBytesPerSec ?? null,
      maxParallelJobs: opts.maxParallelJobs ?? null,
      syncWinAttributes: opts.syncWinAttributes ?? null,
      conflictPolicy: opts.conflictPolicy ?? null,
    });
  }
  const web = await loadWebEngine();
  const permanent = Boolean(opts.permanentDelete);
  const report = await web.executeFolderSyncWeb(leftRoot, rightRoot, items, {
    permanentDelete: permanent,
    useTrash: !permanent,
    conflictPolicy: opts.conflictPolicy,
  });
  if (opts.useStatefulTwoWayDb && report.errors.length === 0) {
    try {
      const postCmp = await web.compareFoldersWeb(leftRoot, rightRoot, defaultFolderCompareOptionsIpc());
      const nextDb = web.buildSyncStateDbFromCompareWeb(postCmp);
      saveWebSyncStateDb(leftRoot, rightRoot, nextDb);
    } catch {
      // best-effort stateful baseline persistence in offline mode
    }
  }
  return report;
}

export async function compareFoldersThreeWay(
  leftRoot: string,
  baseRoot: string,
  rightRoot: string,
  options: FolderCompareOptions,
): Promise<FolderMergePlan> {
  if (isTauriRuntime()) {
    return invoke<FolderMergePlan>('compare_folders_three_way_cmd', {
      leftRoot,
      baseRoot,
      rightRoot,
      options,
    });
  }
  const web = await loadWebEngine();
  return web.compareFoldersThreeWayWeb(leftRoot, baseRoot, rightRoot, options);
}

export async function executeFolderMerge(
  plan: FolderMergePlan,
  outputDir: string,
  options?: { useTrash?: boolean },
): Promise<FolderMergeReport> {
  if (isTauriRuntime()) {
    return invoke<FolderMergeReport>('execute_folder_merge_cmd', { plan, outputDir });
  }
  const web = await loadWebEngine();
  return web.executeFolderMergeWeb(plan, outputDir, {
    useTrash: options?.useTrash !== undefined ? options.useTrash : !plan.permanentDelete,
  });
}

export async function copyPath(src: string, dst: string): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>('copy_path_cmd', { src, dst });
  }
  const web = await loadWebEngine();
  return web.copyPathWeb(src, dst);
}

export async function deletePath(target: string, permanent?: boolean): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('delete_path_cmd', { target, permanent: permanent ?? null });
    return;
  }
  const web = await loadWebEngine();
  await web.deletePathWithTrashWeb(target, !permanent);
}

export async function touchPath(target: string, timestampMs?: number | null): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('touch_path_cmd', { target, timestampMs: timestampMs ?? null });
    return;
  }
  const web = await loadWebEngine();
  await web.touchPathWeb(target, timestampMs);
}

export async function saveFolderSnapshot(
  rootPath: string,
  includeHashes: boolean,
  options: FolderCompareOptions,
  fallbackResult?: FolderCompareResult | null,
  fallbackSide: 'left' | 'right' = 'left',
): Promise<{ path: string; count: number } | null> {
  const defaultName = `cleardiff-snapshot-${new Date().toISOString().slice(0, 10)}.cdsnap`;
  if (isTauriRuntime()) {
    const outPath = await saveFileDialog(
      trIpc('保存目录快照 (.cdsnap)', 'Save Folder Snapshot (.cdsnap)'),
      defaultName,
      'ClearDiff Snapshot',
      ['cdsnap'],
    );
    if (!outPath) return null;
    const count = await invoke<number>('save_folder_snapshot_cmd', {
      rootPath,
      outPath,
      includeHashes,
      options,
    });
    return { path: outPath, count };
  }
  if (!fallbackResult) return null;
  const entries = fallbackResult.entries
    .filter((e) => (fallbackSide === 'left' ? e.left : e.right))
    .map((e) => {
      const m = fallbackSide === 'left' ? e.left! : e.right!;
      return {
        relPath: e.relPath,
        isDir: e.isDir,
        size: m.size,
        modifiedMs: m.modifiedMs,
        ...(m.crc32 != null ? { crc32: m.crc32 } : {}),
      };
    });
  const payload = JSON.stringify(
    {
      format: 'cleardiff-folder-snapshot',
      version: 1,
      rootLabel: rootPath,
      createdAt: new Date().toISOString(),
      includeHashes: false,
      entries,
    },
    null,
    2,
  );
  const saved = await saveExportReport(defaultName, payload, 'ClearDiff Snapshot', ['cdsnap']);
  return saved ? { path: saved, count: entries.length } : null;
}

export interface FileChecksumDto {
  size: number;
  crc32: string;
  sha256: string;
}

export interface DualFileChecksumsDto {
  left: FileChecksumDto;
  right: FileChecksumDto;
  identical: boolean;
}

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let b = 0; b < 8; b++) {
      c = (c >>> 1) ^ (c & 1 ? 0xedb88320 : 0);
    }
    table[i] = c >>> 0;
  }
  return table;
})();

export async function computeFileChecksums(
  leftPath: string,
  rightPath: string,
): Promise<DualFileChecksumsDto> {
  if (isTauriRuntime()) {
    return invoke<DualFileChecksumsDto>('compute_file_checksums_cmd', {
      leftPath,
      rightPath,
    });
  }
  const web = await loadWebEngine();
  const [lBytes, rBytes] = await Promise.all([
    web.readRawBytesWeb(leftPath),
    web.readRawBytesWeb(rightPath),
  ]);
  const calc = async (bytes: Uint8Array): Promise<FileChecksumDto> => {
    let crc = 0xffffffff;
    for (let i = 0; i < bytes.length; i++) {
      crc = (crc >>> 8) ^ CRC32_TABLE[(crc ^ bytes[i]) & 0xff];
    }
    const crcHex = ((crc ^ 0xffffffff) >>> 0).toString(16).toUpperCase().padStart(8, '0');
    let shaHex = '';
    if (globalThis.crypto?.subtle) {
      const buf: ArrayBuffer =
        bytes.buffer instanceof ArrayBuffer &&
        bytes.byteOffset === 0 &&
        bytes.byteLength === bytes.buffer.byteLength
          ? bytes.buffer
          : (bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength) as ArrayBuffer);
      const digest = new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256', buf));
      shaHex = Array.from(digest)
        .map((x) => x.toString(16).padStart(2, '0'))
        .join('');
    }
    return { size: bytes.length, crc32: crcHex, sha256: shaHex };
  };
  const [left, right] = await Promise.all([calc(lBytes), calc(rBytes)]);
  return {
    left,
    right,
    identical: left.size === right.size && left.crc32 === right.crc32 && left.sha256 === right.sha256,
  };
}

export async function exportFolderDiffHtml(
  title: string,
  result: FolderCompareResult,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_folder_diff_html_cmd', {
      title,
      result,
      locale: localeTag(),
    });
  }
  const lang = htmlLangTag();
  const dir = isRtlLocale() ? 'rtl' : 'ltr';
  const colName = t('reportColName');
  const colLeftSize = t('reportColLeftSize');
  const colStatus = t('reportColStatus');
  const colRightSize = t('reportColRightSize');
  const statusLabel = (s: string): string => {
    const map: Record<string, [string, string]> = {
      same: ['相同', 'Same'],
      diff: ['差异', 'Diff'],
      leftNewer: ['左侧较新', 'Left Newer'],
      rightNewer: ['右侧较新', 'Right Newer'],
      leftOrphan: ['仅左侧', 'Left Only'],
      rightOrphan: ['仅右侧', 'Right Only'],
      renamed: ['重命名', 'Renamed'],
      error: ['错误', 'Error'],
    };
    const pair = map[s];
    return pair ? trIpc(pair[0], pair[1]) : s;
  };
  const safeTitle = escapeHtmlBasic(title);
  const rows = result.entries
    .map(
      (e) =>
        `<tr><td style="padding-left:${e.depth * 18 + 8}px">${e.isDir ? '📁' : '📄'} ${escapeHtmlBasic(e.name)}</td><td>${e.left?.size ?? ''}</td><td>${escapeHtmlBasic(statusLabel(e.status))}</td><td>${e.right?.size ?? ''}</td></tr>`,
    )
    .join('\n');
  return `<!DOCTYPE html><html lang="${lang}" dir="${dir}"><head><meta charset="UTF-8"><title>${safeTitle}</title><style>body{background:#f7f9fc;color:#1e2430;font-family:sans-serif;margin:0}h2{padding:14px 16px;margin:0;background:#eef2f7;border-bottom:1px solid #dfe4ee}table{width:100%;border-collapse:collapse;background:#fff}th,td{padding:6px 10px;border-bottom:1px solid #e5e9f0;text-align:left;font-size:13px}th{background:#f1f5f9}@media (prefers-color-scheme:dark){body{background:#1e1f22;color:#dfe1e5}h2{background:#2b2d30;border-bottom-color:#323438}table{background:#1e1f22}th{background:#26282e}th,td{border-bottom-color:#323438}}</style></head><body><h2>${safeTitle}</h2><table><thead><tr><th>${colName}</th><th>${colLeftSize}</th><th>${colStatus}</th><th>${colRightSize}</th></tr></thead><tbody>${rows}</tbody></table></body></html>`;
}

export async function compareTableFiles(
  leftPath: string,
  rightPath: string,
  options: TableCompareOptions,
  archivePassword?: string | null,
): Promise<TableCompareResult> {
  if (isTauriRuntime()) {
    return invoke<TableCompareResult>('compare_table_files_cmd', {
      leftPath,
      rightPath,
      options,
      archivePassword: archivePassword ?? null,
    });
  }
  const isLegacyBinarySheet = (p: string) => /\.(xls|xlsb)$/i.test(p.trim());
  if (isLegacyBinarySheet(leftPath) || isLegacyBinarySheet(rightPath)) {
    throw new Error(
      trIpc(
        '当前离线工作台直接支持 .xlsx / .ods / CSV / TSV / JSON 表格对比；旧版二进制 .xls/.xlsb 请先另存为 .xlsx 或 CSV 后载入',
        '.xlsx, .ods, CSV, TSV, and JSON files are supported directly here; please save legacy .xls/.xlsb files as .xlsx or CSV first.',
      ),
    );
  }
  const web = await loadWebEngine();
  return web.compareTableFilesWeb(leftPath, rightPath, options);
}

export async function compareWorkbookSheets(
  leftPath: string,
  rightPath: string,
  options?: TableCompareOptions | null,
  archivePassword?: string | null,
): Promise<SheetDiffSummary[]> {
  if (isTauriRuntime()) {
    return invoke<SheetDiffSummary[]>('compare_workbook_sheets_cmd', {
      leftPath,
      rightPath,
      options: options ?? null,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  const baseOpts: TableCompareOptions = options ?? {
    hasHeader: true,
    keyColumns: [],
    ignoreCase: false,
    ignoreWhitespace: false,
  };
  const first = await web.compareTableFilesWeb(leftPath, rightPath, baseOpts);
  const leftSheets = first.leftSheets ?? [];
  const rightSheets = first.rightSheets ?? [];
  if (leftSheets.length === 0 && rightSheets.length === 0) {
    const diffs =
      first.stats.diffRows + first.stats.leftOnlyRows + first.stats.rightOnlyRows;
    return [
      {
        sheetName: 'Sheet1',
        status: diffs === 0 ? 'equal' : 'modified',
        diffRows: diffs,
        leftRows: first.stats.sameRows + first.stats.diffRows + first.stats.leftOnlyRows,
        rightRows: first.stats.sameRows + first.stats.diffRows + first.stats.rightOnlyRows,
      },
    ];
  }
  const rightSet = new Set(rightSheets);
  const leftSet = new Set(leftSheets);
  const ordered = [...leftSheets, ...rightSheets.filter((s) => !leftSet.has(s))];
  const out: SheetDiffSummary[] = [];
  for (const sheetName of ordered) {
    const hasL = leftSet.has(sheetName);
    const hasR = rightSet.has(sheetName);
    if (hasL && !hasR) {
      const res = await web.compareTableFilesWeb(leftPath, rightPath, {
        ...baseOpts,
        leftSheet: sheetName,
        rightSheet: rightSheets[0] ?? null,
      });
      const leftRows = res.stats.sameRows + res.stats.diffRows + res.stats.leftOnlyRows;
      out.push({ sheetName, status: 'leftOnly', diffRows: leftRows, leftRows, rightRows: 0 });
    } else if (!hasL && hasR) {
      const res = await web.compareTableFilesWeb(leftPath, rightPath, {
        ...baseOpts,
        leftSheet: leftSheets[0] ?? null,
        rightSheet: sheetName,
      });
      const rightRows = res.stats.sameRows + res.stats.diffRows + res.stats.rightOnlyRows;
      out.push({ sheetName, status: 'rightOnly', diffRows: rightRows, leftRows: 0, rightRows });
    } else {
      const res = await web.compareTableFilesWeb(leftPath, rightPath, {
        ...baseOpts,
        leftSheet: sheetName,
        rightSheet: sheetName,
      });
      const diffRows =
        res.stats.diffRows + res.stats.leftOnlyRows + res.stats.rightOnlyRows;
      out.push({
        sheetName,
        status: diffRows === 0 ? 'equal' : 'modified',
        diffRows,
        leftRows: res.stats.sameRows + res.stats.diffRows + res.stats.leftOnlyRows,
        rightRows: res.stats.sameRows + res.stats.diffRows + res.stats.rightOnlyRows,
      });
    }
  }
  return out;
}

/** @deprecated Use {@link compareTableFiles} instead. */
export async function compareTableTexts(
  leftText: string,
  rightText: string,
  isJson: boolean,
  options: TableCompareOptions,
): Promise<TableCompareResult> {
  if (isTauriRuntime()) {
    return invoke<TableCompareResult>('compare_table_texts_cmd', {
      leftText,
      rightText,
      isJson,
      options,
    });
  }
  const web = await loadWebEngine();
  return web.compareTableTextsWeb(leftText, rightText, isJson, options);
}

export async function saveTableCellEdits(
  path: string,
  delimiter: string | null,
  hasHeader: boolean,
  edits: TableCellEdit[],
  sheetName?: string | null,
): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>('save_table_cell_edits_cmd', {
      path,
      delimiter,
      hasHeader,
      edits,
      sheetName: sheetName ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.saveTableCellEditsWeb(path, delimiter, hasHeader, edits);
}

export async function applyTableStructuralEdits(
  path: string,
  sheetName: string | null | undefined,
  edits: TableStructuralEdit[],
): Promise<TableEditResult> {
  if (isTauriRuntime()) {
    return invoke<TableEditResult>('apply_table_structural_edits_cmd', {
      path,
      sheetName: sheetName ?? null,
      edits,
    });
  }
  throw new Error(
    trIpc(
      '表格行列增删与电子表格回写仅在桌面客户端中提供',
      'Structural table row/column editing requires the desktop client',
    ),
  );
}

export async function exportTableDiffHtml(
  result: TableCompareResult,
  leftLabel: string,
  rightLabel: string,
  onlyDiffs = false,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_table_diff_html_cmd', {
      result,
      leftLabel,
      rightLabel,
      onlyDiffs,
      locale: localeTag(),
    });
  }
  const web = await loadWebEngine();
  return web.exportTableDiffHtmlWeb(result, leftLabel, rightLabel, onlyDiffs);
}

let cachedWebHexScan: { key: string; ts: number; summary: HexScanSummary } | null = null;

export async function scanHexDiff(
  leftPath: string,
  rightPath: string,
  options?: HexScanOptions,
): Promise<HexScanSummary> {
  if (isTauriRuntime()) {
    return invoke<HexScanSummary>('scan_hex_diff_cmd', { leftPath, rightPath });
  }
  const web = await loadWebEngine();
  const summary = await web.scanHexDiffWeb(leftPath, rightPath, options);
  cachedWebHexScan = { key: `${leftPath}\0${rightPath}`, ts: Date.now(), summary };
  return summary;
}

export async function readHexPage(
  leftPath: string,
  rightPath: string,
  offset: number,
  pageSize: number,
): Promise<HexPageResult> {
  if (isTauriRuntime()) {
    return invoke<HexPageResult>('read_hex_page_cmd', {
      leftPath,
      rightPath,
      offset,
      pageSize,
    });
  }
  const web = await loadWebEngine();
  return web.readHexPageWeb(leftPath, rightPath, offset, pageSize);
}

export async function findHexPattern(
  path: string,
  pattern: number[],
  startOffset: number,
): Promise<number | null> {
  if (pattern.length === 0) return null;
  if (isTauriRuntime()) {
    return invoke<number | null>('find_hex_pattern_cmd', { path, pattern, startOffset });
  }
  const web = await loadWebEngine();
  return web.findHexPatternWeb(path, pattern, startOffset);
}

export async function patchHexFile(path: string, patches: HexBytePatch[]): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>('patch_hex_file_cmd', { path, patches });
  }
  const web = await loadWebEngine();
  return web.patchHexFileWeb(path, patches);
}

export async function applyHexEdits(path: string, ops: HexEditOp[]): Promise<HexEditResult> {
  if (isTauriRuntime()) {
    return invoke<HexEditResult>('apply_hex_edits_cmd', { path, ops });
  }
  throw new Error(
    trIpc(
      '二进制字节插入与删除编辑仅在桌面客户端中提供',
      'Binary byte insert/delete editing requires the desktop client',
    ),
  );
}

export async function inspectBinaryStructure(
  path: string,
  archivePassword?: string | null,
): Promise<BinaryStructureReport> {
  if (isTauriRuntime()) {
    return invoke<BinaryStructureReport>('inspect_binary_structure_cmd', {
      path,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.inspectBinaryStructureWeb(path);
}

export async function findNextHexDiff(
  leftPath: string,
  rightPath: string,
  fromOffset: number | null,
  backward = false,
): Promise<HexDiffRange | null> {
  if (isTauriRuntime()) {
    return invoke<HexDiffRange | null>('find_next_hex_diff_cmd', {
      leftPath,
      rightPath,
      fromOffset,
      backward,
    });
  }
  const key = `${leftPath}\0${rightPath}`;
  let summary: HexScanSummary;
  if (cachedWebHexScan && cachedWebHexScan.key === key && Date.now() - cachedWebHexScan.ts < 30_000) {
    summary = cachedWebHexScan.summary;
  } else {
    const web = await loadWebEngine();
    summary = await web.scanHexDiffWeb(leftPath, rightPath);
    cachedWebHexScan = { key, ts: Date.now(), summary };
  }
  if (summary.diffRanges.length === 0) return null;
  if (fromOffset == null) {
    return backward ? summary.diffRanges[summary.diffRanges.length - 1] : summary.diffRanges[0];
  }
  if (backward) {
    for (let i = summary.diffRanges.length - 1; i >= 0; i--) {
      if (summary.diffRanges[i].startOffset < fromOffset) return summary.diffRanges[i];
    }
    return null;
  }
  return summary.diffRanges.find((r) => r.startOffset > fromOffset) ?? null;
}

export async function scanHexAligned(
  leftPath: string,
  rightPath: string,
  options?: HexAlignedScanOptions,
): Promise<HexAlignedScan> {
  if (isTauriRuntime()) {
    return invoke<HexAlignedScan>('scan_hex_aligned_cmd', {
      leftPath,
      rightPath,
      options: options
        ? { window: options.window, minMatch: options.minMatch }
        : null,
    });
  }
  const web = await loadWebEngine();
  return web.scanHexAlignedWeb(leftPath, rightPath, options);
}

export async function readHexDualSlice(
  leftPath: string,
  leftOffset: number,
  leftLen: number,
  rightPath: string,
  rightOffset: number,
  rightLen: number,
): Promise<HexDualSlice> {
  if (isTauriRuntime()) {
    return invoke<HexDualSlice>('read_hex_dual_slice_cmd', {
      leftPath,
      leftOffset,
      leftLen,
      rightPath,
      rightOffset,
      rightLen,
    });
  }
  const web = await loadWebEngine();
  const [lSide, rSide] = await Promise.all([
    web.readHexSliceWeb(leftPath, leftOffset, leftLen),
    web.readHexSliceWeb(rightPath, rightOffset, rightLen),
  ]);
  return {
    leftOffset,
    rightOffset,
    leftSize: lSide.size,
    rightSize: rSide.size,
    leftBytes: lSide.bytes,
    rightBytes: rSide.bytes,
  };
}

/** @deprecated Use {@link compareImagesEx} instead. */
export async function compareImages(
  leftPath: string,
  rightPath: string,
  tolerance: number,
  ignoreAlpha: boolean,
): Promise<ImageCompareResult> {
  if (isTauriRuntime()) {
    return invoke<ImageCompareResult>('compare_images_cmd', {
      leftPath,
      rightPath,
      tolerance,
      ignoreAlpha,
    });
  }
  const web = await loadWebEngine();
  return web.compareImagesWeb(leftPath, rightPath, tolerance, ignoreAlpha);
}

export async function compareImageMetadata(
  leftPath: string,
  rightPath: string,
  archivePassword?: string | null,
): Promise<ImageMetadataCompare> {
  if (isTauriRuntime()) {
    return invoke<ImageMetadataCompare>('compare_image_metadata_cmd', {
      leftPath,
      rightPath,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.compareImageMetadataWeb(leftPath, rightPath);
}

export async function saveExportReport(
  defaultFileName: string,
  content: string,
  filterName = 'HTML Report',
  extensions = ['html'],
): Promise<string | null> {
  if (isTauriRuntime()) {
    const dialogTitle =
      extensions.includes('patch') || extensions.includes('diff')
        ? trIpc('导出补丁', 'Export Patch')
        : extensions.includes('html') || extensions.includes('htm')
          ? trIpc('导出 HTML 报告', 'Export HTML Report')
          : extensions.includes('csv')
            ? trIpc('导出 CSV 报告', 'Export CSV Report')
            : trIpc('导出对比报告', 'Export Report');
    const target = await saveFileDialog(dialogTitle, defaultFileName, filterName, extensions);
    if (!target) return null;
    return invoke<string>('write_report_file_cmd', { path: target, content });
  }
  const mime = extensions.includes('csv')
    ? 'text/csv'
    : extensions.includes('json')
      ? 'application/json'
      : extensions.includes('patch') || extensions.includes('diff') || extensions.includes('txt')
        ? 'text/plain'
        : 'text/html';
  const web = await loadWebEngine();
  return web.downloadOrSaveReportWeb(defaultFileName, content, mime);
}

export async function saveBinaryDataUrl(
  defaultFileName: string,
  dataUrl: string,
): Promise<string | null> {
  const commaIdx = dataUrl.indexOf(',');
  if (commaIdx < 0) {
    throw new Error(trIpc('无效的图像数据', 'Invalid image data URL'));
  }
  const header = dataUrl.slice(0, commaIdx);
  const base64Body = dataUrl.slice(commaIdx + 1);
  const mimeMatch = /^data:([^;]+);base64$/i.exec(header);
  const mime = mimeMatch?.[1] || 'application/octet-stream';

  if (isTauriRuntime()) {
    const target = await saveFileDialog(
      trIpc('导出图片', 'Export Image'),
      defaultFileName,
      'PNG Image',
      ['png'],
    );
    if (!target) return null;
    return invoke<string>('write_binary_file_cmd', {
      path: target,
      base64Content: base64Body,
    });
  }

  const harmony = getHarmonyBridge();
  if (harmony) {
    try {
      const saved = await harmony.saveFile(defaultFileName, base64Body, mime);
      return saved && saved.trim() ? saved.trim() : null;
    } catch (err) {
      if (isHarmonyCancelError(err)) return null;
      throw err;
    }
  }

  const binStr = atob(base64Body);
  const bytes = new Uint8Array(binStr.length);
  for (let i = 0; i < binStr.length; i++) {
    bytes[i] = binStr.charCodeAt(i);
  }
  const blob = new Blob([bytes], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = defaultFileName;
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  window.setTimeout(() => URL.revokeObjectURL(url), 5000);
  return defaultFileName;
}

export async function formatStructuredText(
  text: string,
  kind: string,
  sortKeys = false,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('format_structured_text_cmd', { text, kind, sortKeys });
  }
  const web = await loadWebEngine();
  return web.formatStructuredTextWeb(text, kind, sortKeys);
}

export async function renamePath(src: string, newName: string): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('rename_path_cmd', { src, newName });
  }
  const web = await loadWebEngine();
  return web.renamePathWeb(src, newName);
}

export async function createDirPath(parent: string, dirName: string): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('create_dir_path_cmd', { parent, dirName });
  }
  const web = await loadWebEngine();
  return web.createDirPathWeb(parent, dirName);
}

export async function exportFolderDiffCsv(result: FolderCompareResult): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_folder_diff_csv_cmd', { result });
  }
  const web = await loadWebEngine();
  return web.exportFolderDiffCsvWeb(result);
}

export async function findDuplicateFiles(
  root: string,
  hooks?: { signal?: AbortSignal },
): Promise<DuplicateGroup[]> {
  const signal = hooks?.signal;
  if (signal?.aborted) throw makeAbortError();
  if (isTauriRuntime()) {
    const jobId = makeUuid();
    const onAbort = () => {
      void cancelScanJob(jobId);
    };
    signal?.addEventListener('abort', onAbort, { once: true });
    try {
      return await invoke<DuplicateGroup[]>('find_duplicate_files_cmd', { root, jobId });
    } catch (err) {
      if (signal?.aborted || String(err).includes('CLEARDIFF_CANCELLED')) {
        throw makeAbortError();
      }
      throw err;
    } finally {
      signal?.removeEventListener('abort', onAbort);
    }
  }
  const web = await loadWebEngine();
  return web.findDuplicateFilesWeb(root, signal);
}

export async function inspectGitRepo(path: string): Promise<GitRepoInfo> {
  if (isTauriRuntime()) {
    return invoke<GitRepoInfo>('inspect_git_repo_cmd', { path });
  }
  const web = await loadWebEngine();
  return await web.inspectGitRepoWeb(path);
}

export async function compareGitRefs(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): Promise<GitCompareResult> {
  if (isTauriRuntime()) {
    return invoke<GitCompareResult>('compare_git_refs_cmd', { repoRoot, leftRef, rightRef });
  }
  const web = await loadWebEngine();
  return await web.compareGitRefsWeb(repoRoot, leftRef, rightRef);
}

export async function compareGitCommit(
  repoRoot: string,
  commitHash: string,
): Promise<GitCompareResult> {
  if (isTauriRuntime()) {
    return invoke<GitCompareResult>('compare_git_commit_cmd', { repoRoot, commitHash });
  }
  const web = await loadWebEngine();
  return web.compareGitCommitWeb(repoRoot, commitHash);
}

export async function readGitFileContent(
  repoRoot: string,
  gitRef: string,
  relPath: string,
): Promise<TextFileDocument> {
  if (isTauriRuntime()) {
    return invoke<TextFileDocument>('read_git_file_content_cmd', { repoRoot, gitRef, relPath });
  }
  const web = await loadWebEngine();
  return await web.readGitFileContentWeb(repoRoot, gitRef, relPath);
}

export async function getGitFileHistory(
  repoRoot: string,
  relPath: string,
  maxCount = 30,
): Promise<GitCommitInfo[]> {
  if (isTauriRuntime()) {
    return invoke<GitCommitInfo[]>('get_git_file_history_cmd', {
      repoRoot,
      relPath,
      maxCount,
    });
  }
  const web = await loadWebEngine();
  return web.getGitFileHistoryWeb(repoRoot, relPath, maxCount);
}

export async function getGitFileBlame(
  repoRoot: string,
  gitRef: string,
  relPath: string,
): Promise<GitBlameLine[]> {
  if (isTauriRuntime()) {
    return invoke<GitBlameLine[]>('get_git_file_blame_cmd', {
      repoRoot,
      gitRef,
      relPath,
    });
  }
  const web = await loadWebEngine();
  return web.getGitFileBlameWeb(repoRoot, gitRef, relPath);
}

export async function readGitConflictStages(
  repoRoot: string,
  relPath: string,
): Promise<GitConflictStages> {
  if (isTauriRuntime()) {
    return invoke<GitConflictStages>('read_git_conflict_stages_cmd', {
      repoRoot,
      relPath,
    });
  }
  const web = await loadWebEngine();
  return web.readGitConflictStagesWeb(repoRoot, relPath);
}

export async function checkoutGitFile(
  repoRoot: string,
  sourceRef: string,
  relPath: string,
): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('checkout_git_file_cmd', { repoRoot, sourceRef, relPath });
    return;
  }
  const web = await loadWebEngine();
  web.checkoutGitFileWeb(repoRoot, sourceRef, relPath);
}

export async function exportGitDiffPatch(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_git_diff_patch_cmd', { repoRoot, leftRef, rightRef });
  }
  const web = await loadWebEngine();
  return web.exportGitDiffPatchWeb(repoRoot, leftRef, rightRef);
}

export async function exportGitDiffHtml(
  repoRoot: string,
  result: GitCompareResult,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_git_diff_html_cmd', {
      repoRoot,
      result,
      locale: localeTag(),
    });
  }
  const web = await loadWebEngine();
  return web.exportGitDiffHtmlWeb(repoRoot, result);
}

export async function listPathCompletions(prefix: string): Promise<string[]> {
  if (!isTauriRuntime()) return [];
  const trimmed = prefix.trim();
  if (!trimmed || trimmed.startsWith('remote://') || trimmed.startsWith('git:')) return [];
  try {
    return await invoke<string[]>('list_path_completions_cmd', { prefix: trimmed });
  } catch {
    return [];
  }
}

export async function configureGitExternalTool(exePath?: string | null): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('configure_git_external_tool_cmd', { exePath: exePath ?? null });
  }
  const web = await loadWebEngine();
  return web.configureGitExternalToolWeb(exePath);
}

/** @deprecated Use {@link compareGitRefsMergeBase} instead. */
export async function findGitMergeBase(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('find_git_merge_base_cmd', { repoRoot, leftRef, rightRef });
  }
  const web = await loadWebEngine();
  return web.findGitMergeBaseWeb(repoRoot, leftRef, rightRef);
}

export async function compareGitRefsMergeBase(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): Promise<GitCompareResult> {
  if (isTauriRuntime()) {
    return invoke<GitCompareResult>('compare_git_refs_merge_base_cmd', {
      repoRoot,
      leftRef,
      rightRef,
    });
  }
  const web = await loadWebEngine();
  return web.compareGitRefsMergeBaseWeb(repoRoot, leftRef, rightRef);
}

export async function searchGitCommits(
  repoRoot: string,
  query: string,
  allRefs = false,
  maxCount = 80,
): Promise<GitCommitInfo[]> {
  if (isTauriRuntime()) {
    return invoke<GitCommitInfo[]>('search_git_commits_cmd', {
      repoRoot,
      query,
      allRefs,
      maxCount,
    });
  }
  const web = await loadWebEngine();
  return web.searchGitCommitsWeb(repoRoot, query, allRefs, maxCount);
}

export async function getGitStatusEntries(repoRoot: string): Promise<GitStatusEntry[]> {
  if (isTauriRuntime()) {
    return invoke<GitStatusEntry[]>('get_git_status_entries_cmd', { repoRoot });
  }
  const web = await loadWebEngine();
  return web.getGitStatusEntriesWeb(repoRoot);
}

export async function stageGitFile(repoRoot: string, relPath: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('stage_git_file_cmd', { repoRoot, relPath });
    return;
  }
  const web = await loadWebEngine();
  web.stageGitFileWeb(repoRoot, relPath);
}

export async function unstageGitFile(repoRoot: string, relPath: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('unstage_git_file_cmd', { repoRoot, relPath });
    return;
  }
  const web = await loadWebEngine();
  web.unstageGitFileWeb(repoRoot, relPath);
}

export async function gitCommitStaged(
  repoRoot: string,
  message: string,
  amend = false,
): Promise<GitCommitResult> {
  if (isTauriRuntime()) {
    return invoke<GitCommitResult>('git_commit_staged_cmd', { repoRoot, message, amend });
  }
  throw new Error(
    trIpc(
      '提交暂存变更需要桌面客户端运行环境',
      'Committing staged Git changes requires the desktop client',
    ),
  );
}

export async function gitCreateBranch(
  repoRoot: string,
  branchName: string,
  startPoint?: string | null,
  checkout = false,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_create_branch_cmd', {
      repoRoot,
      branchName,
      startPoint: startPoint ?? null,
      checkout,
    });
  }
  throw new Error(
    trIpc(
      '创建 Git 分支需要桌面客户端运行环境',
      'Creating a Git branch requires the desktop client',
    ),
  );
}

export async function gitSwitchBranch(
  repoRoot: string,
  branchName: string,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_switch_branch_cmd', { repoRoot, branchName });
  }
  throw new Error(
    trIpc(
      '切换 Git 分支需要桌面客户端运行环境',
      'Switching Git branches requires the desktop client',
    ),
  );
}

export async function gitDeleteBranch(
  repoRoot: string,
  branchName: string,
  force = false,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_delete_branch_cmd', { repoRoot, branchName, force });
  }
  throw new Error(
    trIpc(
      '删除 Git 分支需要桌面客户端运行环境',
      'Deleting a Git branch requires the desktop client',
    ),
  );
}

export async function gitFetchRemote(
  repoRoot: string,
  remote?: string | null,
  prune = false,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_fetch_remote_cmd', {
      repoRoot,
      remote: remote ?? null,
      prune,
    });
  }
  throw new Error(
    trIpc(
      '拉取远程 Git 更新需要桌面客户端运行环境',
      'Fetching from a Git remote requires the desktop client',
    ),
  );
}

export async function gitPullRemote(
  repoRoot: string,
  remote?: string | null,
  branch?: string | null,
  rebase = false,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_pull_remote_cmd', {
      repoRoot,
      remote: remote ?? null,
      branch: branch ?? null,
      rebase,
    });
  }
  throw new Error(
    trIpc(
      '从远程拉取合并需要桌面客户端运行环境',
      'Pulling from a Git remote requires the desktop client',
    ),
  );
}

export async function gitPushRemote(
  repoRoot: string,
  remote?: string | null,
  branch?: string | null,
  setUpstream = false,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_push_remote_cmd', {
      repoRoot,
      remote: remote ?? null,
      branch: branch ?? null,
      setUpstream,
    });
  }
  throw new Error(
    trIpc(
      '推送分支到远程需要桌面客户端运行环境',
      'Pushing to a Git remote requires the desktop client',
    ),
  );
}

export async function gitMergeBranch(
  repoRoot: string,
  targetRef: string,
  noFf = false,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_merge_branch_cmd', { repoRoot, targetRef, noFf });
  }
  throw new Error(
    trIpc(
      '合并 Git 分支需要桌面客户端运行环境',
      'Merging Git branches requires the desktop client',
    ),
  );
}

export async function gitAbortMerge(repoRoot: string): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_abort_merge_cmd', { repoRoot });
  }
  throw new Error(
    trIpc(
      '中止 Git 合并需要桌面客户端运行环境',
      'Aborting a Git merge requires the desktop client',
    ),
  );
}

export async function gitCherryPick(
  repoRoot: string,
  commitHash: string,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_cherry_pick_cmd', { repoRoot, commitHash });
  }
  throw new Error(
    trIpc(
      '拣选 Git 提交需要桌面客户端运行环境',
      'Cherry-picking a Git commit requires the desktop client',
    ),
  );
}

export async function gitMarkConflictResolved(
  repoRoot: string,
  relPath: string,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_mark_conflict_resolved_cmd', { repoRoot, relPath });
  }
  throw new Error(
    trIpc(
      '标记 Git 冲突已解决需要桌面客户端运行环境',
      'Marking a Git conflict resolved requires the desktop client',
    ),
  );
}

export async function gitStageHunk(
  repoRoot: string,
  patchText: string,
  reverse = false,
): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('git_stage_hunk_cmd', { repoRoot, patchText, reverse });
    return;
  }
  throw new Error(
    trIpc(
      '按差异块暂存或取消暂存需要桌面客户端运行环境',
      'Staging or unstaging individual hunks requires the desktop client',
    ),
  );
}

export async function gitStashPush(
  repoRoot: string,
  message?: string | null,
  includeUntracked = false,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('git_stash_push_cmd', {
      repoRoot,
      message: message ?? null,
      includeUntracked,
    });
  }
  throw new Error(
    trIpc(
      '创建代码储藏需要桌面客户端运行环境',
      'Creating a Git stash requires the desktop client',
    ),
  );
}

export async function gitStashApply(repoRoot: string, stashRef: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('git_stash_apply_cmd', { repoRoot, stashRef });
    return;
  }
  throw new Error(
    trIpc(
      '应用代码储藏需要桌面客户端运行环境',
      'Applying a Git stash requires the desktop client',
    ),
  );
}

export async function gitStashPop(repoRoot: string, stashRef: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('git_stash_pop_cmd', { repoRoot, stashRef });
    return;
  }
  throw new Error(
    trIpc(
      '弹出代码储藏需要桌面客户端运行环境',
      'Popping a Git stash requires the desktop client',
    ),
  );
}

export async function gitStashDrop(repoRoot: string, stashRef: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('git_stash_drop_cmd', { repoRoot, stashRef });
    return;
  }
  throw new Error(
    trIpc(
      '删除代码储藏需要桌面客户端运行环境',
      'Dropping a Git stash requires the desktop client',
    ),
  );
}

export async function gitListSubmodules(repoRoot: string): Promise<GitSubmoduleStatus[]> {
  if (isTauriRuntime()) {
    return invoke<GitSubmoduleStatus[]>('git_list_submodules_cmd', { repoRoot });
  }
  return [];
}

export async function getLicenseStatus(): Promise<LicenseStatusDto> {
  if (isTauriRuntime()) {
    return invoke<LicenseStatusDto>('get_license_status_cmd');
  }
  try {
    const raw = localStorage.getItem(HARMONY_LICENSE_STORAGE_KEY);
    if (raw && raw.trim()) {
      return await verifyOfflineLicenseTokenWeb(raw);
    }
  } catch (err) {
    return {
      ...noncommercialLicenseStatus(),
      state: 'invalid',
      error: err instanceof Error ? err.message : String(err),
    };
  }
  return noncommercialLicenseStatus();
}

const CLEARDIFF_LICENSE_API = 'https://fwpt.cn/cleardiff-api';
const CLEARDIFF_MACHINE_KEY = 'cleardiff_machine_id_v1';
const CLEARDIFF_ACTIVE_CODE_KEY = 'cleardiff_active_code_v1';

function getClearDiffDeviceMeta(): { machineId: string; deviceName: string; platform: string } {
  let machineId = '';
  try {
    machineId = localStorage.getItem(CLEARDIFF_MACHINE_KEY) || '';
    if (!machineId) {
      const rnd =
        typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
          ? crypto.randomUUID().replace(/-/g, '')
          : `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 14)}`;
      machineId = `cd-${rnd.slice(0, 24)}`;
      localStorage.setItem(CLEARDIFF_MACHINE_KEY, machineId);
    }
  } catch {
    machineId = `cd-ephemeral-${Date.now().toString(36)}`;
  }
  const ua = typeof navigator !== 'undefined' ? navigator.userAgent || '' : '';
  const platform = /Windows/i.test(ua)
    ? 'windows'
    : /Macintosh|Mac OS/i.test(ua)
      ? 'macos'
      : /Linux/i.test(ua)
        ? 'linux'
        : 'desktop';
  const deviceName = `ClearDiff (${platform})-${machineId.slice(-6)}`;
  return { machineId, deviceName, platform };
}

let cachedOfflinePolicyActive = false;

export function setEnterpriseOfflinePolicy(disabled: boolean): void {
  cachedOfflinePolicyActive = Boolean(disabled);
}

export async function activateLicense(rawOrPath: string): Promise<LicenseStatusDto> {
  const trimmed = rawOrPath.trim();
  let resolved = trimmed;
  const isShortCode = /^(CD|FWP|FWPT)-[A-Z0-9-]{8,}$/i.test(trimmed);
  const isInlineToken = /^CLEARDIFF1\./i.test(trimmed);
  const onlineDisabled = isHarmonyRuntime() || isAppStoreBuild() || cachedOfflinePolicyActive;

  if (isShortCode && onlineDisabled) {
    throw new Error(
      trIpc(
        '当前运行模式或企业离线策略已禁止在线激活，请导入离线 .cdlic 证书文件',
        'Online activation is disabled by current build or enterprise offline policy; import an offline .cdlic certificate instead',
      ),
    );
  }

  if ((isShortCode || isInlineToken) && !onlineDisabled) {
    const dev = getClearDiffDeviceMeta();
    const appVersion =
      getHarmonyBridge()?.getAppVersion() ||
      (typeof __APP_VERSION__ !== 'undefined' ? __APP_VERSION__ : '');
    const ctrl = typeof AbortController !== 'undefined' ? new AbortController() : null;
    const timer = ctrl ? setTimeout(() => ctrl.abort(), 10_000) : null;
    try {
      const resp = await fetch(`${CLEARDIFF_LICENSE_API}/api/v1/license/activate`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          ...(isShortCode ? { code: trimmed } : { token: trimmed }),
          machineId: dev.machineId,
          deviceName: dev.deviceName,
          platform: dev.platform,
          appVersion,
        }),
        ...(ctrl ? { signal: ctrl.signal } : {}),
      });
      const data = (await resp.json().catch(() => ({}))) as {
        ok?: boolean;
        error?: string;
        token?: string;
        certificate?: Record<string, unknown>;
        licenseId?: string;
        licenseCode?: string;
      };
      if (!resp.ok || !data.ok) {
        if (isShortCode || resp.status === 403 || resp.status === 409) {
          throw new Error(data.error || `在线激活失败 (HTTP ${resp.status})`);
        }
      } else if (data.token) {
        resolved = data.certificate ? JSON.stringify(data.certificate, null, 2) : data.token;
        try {
          const savedCode = data.licenseCode || (isShortCode ? trimmed.toUpperCase() : '');
          localStorage.setItem(
            CLEARDIFF_ACTIVE_CODE_KEY,
            JSON.stringify({
              code: savedCode,
              token: savedCode ? '' : data.token,
              licenseId: data.licenseId || '',
              machineId: dev.machineId,
            }),
          );
        } catch {
          // ignore
        }
      }
    } catch (err) {
      if (isShortCode) {
        throw err instanceof Error ? err : new Error(String(err));
      }
      // Offline fallback for CLEARDIFF1. offline certificates when network is unreachable
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  if (isTauriRuntime()) {
    return invoke<LicenseStatusDto>('activate_license_cmd', { rawOrPath: resolved });
  }
  const status = await verifyOfflineLicenseTokenWeb(resolved);
  try {
    localStorage.setItem(HARMONY_LICENSE_STORAGE_KEY, resolved);
  } catch {
    // ignore storage quota errors
  }
  return status;
}

export async function removeLicense(): Promise<LicenseStatusDto> {
  const onlineDisabled = isHarmonyRuntime() || isAppStoreBuild() || cachedOfflinePolicyActive;
  try {
    const rawSaved = localStorage.getItem(CLEARDIFF_ACTIVE_CODE_KEY);
    if (rawSaved) {
      const saved = JSON.parse(rawSaved) as {
        code?: string;
        token?: string;
        licenseId?: string;
        machineId?: string;
      };
      if (!onlineDisabled && saved.machineId && (saved.code || saved.token || saved.licenseId)) {
        const ctrl = typeof AbortController !== 'undefined' ? new AbortController() : null;
        const timer = ctrl ? setTimeout(() => ctrl.abort(), 10_000) : null;
        await fetch(`${CLEARDIFF_LICENSE_API}/api/v1/license/deactivate`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({
            code: saved.code || '',
            token: saved.token || '',
            licenseId: saved.licenseId || '',
            machineId: saved.machineId,
          }),
          ...(ctrl ? { signal: ctrl.signal } : {}),
        })
          .catch(() => {})
          .finally(() => {
            if (timer) clearTimeout(timer);
          });
      }
      localStorage.removeItem(CLEARDIFF_ACTIVE_CODE_KEY);
    }
  } catch {
    // ignore
  }
  if (isTauriRuntime()) {
    return invoke<LicenseStatusDto>('remove_license_cmd');
  }
  try {
    localStorage.removeItem(HARMONY_LICENSE_STORAGE_KEY);
  } catch {
    // ignore
  }
  return noncommercialLicenseStatus();
}

export async function getEnterprisePolicy(): Promise<EffectivePolicyDto> {
  if (isTauriRuntime()) {
    const pol = await invoke<EffectivePolicyDto>('get_enterprise_policy_cmd');
    cachedOfflinePolicyActive = Boolean(pol?.disableUpdateChecks);
    return pol;
  }
  cachedOfflinePolicyActive = false;
  return {
    active: false,
    sourcePath: null,
    organizationName: null,
    disableUpdateChecks: false,
    disablePermanentDelete: false,
    requireCommercialLicense: false,
    enableAuditLog: false,
    auditLogPath: null,
    maxTextFileMb: null,
    updateEndpointUrl: null,
    floatingLicenseUrl: null,
    enforceOnlineSeatCheck: false,
    crlCheckIntervalHours: null,
    disableCloudDrives: false,
    disableOcr: false,
    lockedFields: [],
  };
}

export async function getAuditLog(limit = 100): Promise<AuditLogEntry[]> {
  if (!isTauriRuntime()) return [];
  return invoke<AuditLogEntry[]>('get_audit_log_cmd', { limit });
}

export async function verifyAuditLog(): Promise<AuditVerifyReport | null> {
  if (!isTauriRuntime()) return null;
  return invoke<AuditVerifyReport>('verify_audit_log_cmd');
}

export async function importExternalConfig(filePath: string): Promise<ExternalImportSummaryDto> {
  if (!isTauriRuntime()) {
    throw new Error('External session import requires the Desktop client');
  }
  return invoke<ExternalImportSummaryDto>('import_external_config_cmd', { filePath });
}

let cachedDistributionChannel: 'direct' | 'macAppStore' | 'harmonyos' | 'web' = 'direct';

export function setDistributionChannel(ch?: 'direct' | 'macAppStore' | 'harmonyos' | 'web'): void {
  if (ch) cachedDistributionChannel = ch;
}

export function isAppStoreBuild(): boolean {
  return cachedDistributionChannel === 'macAppStore';
}

export async function getIdeIntegrationSnippets(): Promise<IdeIntegrationSnippetDto[]> {
  if (isTauriRuntime()) {
    return invoke<IdeIntegrationSnippetDto[]>('get_ide_integration_snippets_cmd');
  }
  return [];
}

export async function verifyLicenseOnline(): Promise<LicenseStatusDto> {
  if (isHarmonyRuntime()) {
    return getLicenseStatus();
  }
  if (isTauriRuntime()) {
    return invoke<LicenseStatusDto>('verify_license_online_cmd');
  }
  return getLicenseStatus();
}

export async function readLargeTextWindow(
  leftPath: string,
  rightPath: string,
  windowIndex: number,
  linesPerWindow = 2000,
  leftEncoding?: string | null,
  rightEncoding?: string | null,
): Promise<LargeTextWindowPair> {
  if (isTauriRuntime()) {
    return invoke<LargeTextWindowPair>('read_large_text_window_cmd', {
      leftPath,
      rightPath,
      windowIndex,
      linesPerWindow,
      leftEncoding: leftEncoding || null,
      rightEncoding: rightEncoding || null,
    });
  }
  const web = await loadWebEngine();
  return web.readLargeTextWindowWeb(
    leftPath,
    rightPath,
    windowIndex,
    linesPerWindow,
    leftEncoding ?? null,
    rightEncoding ?? null,
  );
}

export async function findNextLargeTextDiffWindow(
  leftPath: string,
  rightPath: string,
  fromWindow: number,
  linesPerWindow = 2000,
): Promise<number | null> {
  if (isTauriRuntime()) {
    return invoke<number | null>('find_next_large_text_diff_window_cmd', {
      leftPath,
      rightPath,
      fromWindow,
      linesPerWindow,
    });
  }
  const web = await loadWebEngine();
  return web.findNextLargeTextDiffWindowWeb(leftPath, rightPath, fromWindow, linesPerWindow);
}

export async function searchLargeTextFile(
  path: string,
  query: string,
  options?: {
    caseSensitive?: boolean;
    isRegex?: boolean;
    startLine?: number;
    maxMatches?: number;
    encodingOverride?: string | null;
  },
): Promise<LargeTextSearchResult> {
  if (isTauriRuntime()) {
    return invoke<LargeTextSearchResult>('search_large_text_file_cmd', {
      path,
      query,
      caseSensitive: options?.caseSensitive ?? false,
      isRegex: options?.isRegex ?? false,
      startLine: options?.startLine ?? 1,
      maxMatches: options?.maxMatches ?? 200,
      encodingOverride: options?.encodingOverride ?? null,
    });
  }
  throw new Error(
    trIpc(
      '大文件流式全文检索仅在桌面客户端中提供',
      'Streaming full-file search for huge files requires the desktop client',
    ),
  );
}

export async function applyLargeTextWindowEdits(
  path: string,
  edits: LargeTextLineEdit[],
  encodingOverride?: string | null,
): Promise<LargeTextEditSummary> {
  if (isTauriRuntime()) {
    return invoke<LargeTextEditSummary>('apply_large_text_window_edits_cmd', {
      path,
      edits,
      encodingOverride: encodingOverride ?? null,
    });
  }
  throw new Error(
    trIpc(
      '大文件流式分段写回仅在桌面客户端中提供',
      'Streaming large-file line edits require the desktop client',
    ),
  );
}

export async function exportLargeTextPatch(
  leftPath: string,
  rightPath: string,
  outputPath: string,
  encodingOverride?: string | null,
): Promise<LargeTextPatchSummary> {
  if (isTauriRuntime()) {
    return invoke<LargeTextPatchSummary>('export_large_text_patch_cmd', {
      leftPath,
      rightPath,
      outputPath,
      encodingOverride: encodingOverride ?? null,
    });
  }
  throw new Error(
    trIpc(
      '大文件流式补丁导出仅在桌面客户端中提供',
      'Streaming large-file patch export requires the desktop client',
    ),
  );
}

const HARMONY_REMOTE_PROFILES_KEY = 'cleardiff.harmony.remoteProfiles.v1';
const harmonyRemoteSecrets = new Map<string, RemoteSecret>();
const HARMONY_HTTP_REMOTE_PROTOCOLS: ReadonlySet<RemoteProtocol> = new Set([
  'webdav',
  'oneDrive',
  'dropbox',
  'googleDrive',
  'aliyunDrive',
  'baiduNetdisk',
]);

function isHarmonyHttpRemoteProtocol(protocol: RemoteProtocol): boolean {
  return HARMONY_HTTP_REMOTE_PROTOCOLS.has(protocol);
}

function emptyRemoteSecret(): RemoteSecret {
  return {
    password: '',
    privateKeyPassphrase: '',
    sessionToken: '',
  };
}

function loadHarmonyRemoteProfiles(): RemoteProfile[] {
  try {
    const raw = localStorage.getItem(HARMONY_REMOTE_PROFILES_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return (parsed as RemoteProfile[]).map((p) => ({
      ...p,
      hasSecret: harmonyRemoteSecrets.has(p.id),
    }));
  } catch {
    return [];
  }
}

function saveHarmonyRemoteProfiles(profiles: RemoteProfile[]): void {
  try {
    localStorage.setItem(HARMONY_REMOTE_PROFILES_KEY, JSON.stringify(profiles));
  } catch {
    // ignore storage quota errors
  }
}

export async function listRemoteProfiles(): Promise<RemoteProfile[]> {
  if (isTauriRuntime()) {
    return invoke<RemoteProfile[]>('list_remote_profiles_cmd');
  }
  if (isHarmonyRuntime()) {
    const web = await loadWebEngine();
    if (web.isHarmonyHttpAvailable()) {
      return loadHarmonyRemoteProfiles();
    }
  }
  return [];
}

export async function saveRemoteProfile(
  profile: RemoteProfile,
  secret?: RemoteSecret | null,
): Promise<RemoteProfile> {
  if (isTauriRuntime()) {
    return invoke<RemoteProfile>('save_remote_profile_cmd', {
      profile,
      secret: secret || null,
    });
  }
  if (isHarmonyRuntime()) {
    const web = await loadWebEngine();
    if (web.isHarmonyHttpAvailable() && isHarmonyHttpRemoteProtocol(profile.protocol)) {
      const cleanName = profile.name.trim();
      if (!cleanName) {
        throw new Error(trIpc('连接名称不能为空', 'Profile name is required'));
      }
      const id = profile.id?.trim() || `rem-${makeUuid().replace(/-/g, '').slice(0, 10)}`;
      if (secret) {
        harmonyRemoteSecrets.set(id, { ...secret });
      }
      const saved: RemoteProfile = {
        ...profile,
        id,
        name: cleanName,
        hasSecret: harmonyRemoteSecrets.has(id),
      };
      const existing = loadHarmonyRemoteProfiles();
      const idx = existing.findIndex((p) => p.id === id);
      if (idx >= 0) existing[idx] = saved;
      else existing.push(saved);
      saveHarmonyRemoteProfiles(existing);
      return saved;
    }
  }
  throw new Error('远程对比仅在桌面端提供 / Remote compare is available on Desktop only');
}

export async function deleteRemoteProfile(id: string): Promise<boolean> {
  if (isTauriRuntime()) {
    return invoke<boolean>('delete_remote_profile_cmd', { id });
  }
  if (isHarmonyRuntime()) {
    const web = await loadWebEngine();
    if (web.isHarmonyHttpAvailable()) {
      harmonyRemoteSecrets.delete(id);
      const existing = loadHarmonyRemoteProfiles();
      const next = existing.filter((p) => p.id !== id);
      if (next.length !== existing.length) {
        saveHarmonyRemoteProfiles(next);
        return true;
      }
    }
  }
  return false;
}

export async function testRemoteProfile(
  profile: RemoteProfile,
  secret?: RemoteSecret | null,
): Promise<RemoteTestResult> {
  if (isTauriRuntime()) {
    return invoke<RemoteTestResult>('test_remote_profile_cmd', {
      profile,
      secret: secret || null,
    });
  }
  if (isHarmonyRuntime()) {
    const web = await loadWebEngine();
    if (web.isHarmonyHttpAvailable() && isHarmonyHttpRemoteProtocol(profile.protocol)) {
      const effSecret = secret ?? harmonyRemoteSecrets.get(profile.id) ?? emptyRemoteSecret();
      return web.testHarmonyRemoteWeb(profile, effSecret);
    }
  }
  throw new Error('远程对比仅在桌面端提供 / Remote compare is available on Desktop only');
}

export async function readRemoteFileRange(
  remoteUri: string,
  offset: number,
  maxLen: number,
): Promise<RemoteRangeChunk> {
  if (isTauriRuntime()) {
    return invoke<RemoteRangeChunk>('read_remote_file_range_cmd', {
      remoteUri,
      offset,
      maxLen,
    });
  }
  if (isHarmonyRuntime()) {
    const web = await loadWebEngine();
    if (web.isHarmonyHttpAvailable()) {
      const match = /^remote:\/\/([^/]+)\/?(.*)$/i.exec(remoteUri.trim());
      if (match) {
        const [, profileId, subPath] = match;
        const profile = loadHarmonyRemoteProfiles().find((p) => p.id === profileId);
        if (profile && isHarmonyHttpRemoteProtocol(profile.protocol)) {
          const secret = harmonyRemoteSecrets.get(profile.id) ?? emptyRemoteSecret();
          const allBytes = await web.readHarmonyRemoteBytesWeb(profile, secret, subPath);
          const safeOffset = Math.max(0, Math.floor(offset));
          const safeLen = Math.max(0, Math.floor(maxLen));
          const slice =
            safeOffset >= allBytes.byteLength
              ? new Uint8Array(0)
              : allBytes.subarray(safeOffset, Math.min(allBytes.byteLength, safeOffset + safeLen));
          return {
            bytes: Array.from(slice),
            totalSize: allBytes.byteLength,
            eof: safeOffset + slice.byteLength >= allBytes.byteLength,
          };
        }
      }
    }
  }
  throw new Error(
    trIpc(
      '远程文件分段读取仅在桌面客户端中提供',
      'Streaming remote file range reads require the desktop client',
    ),
  );
}

const WEB_WORKSPACES_KEY = 'cleardiff.workspaces.v1';

export async function upsertWorkspace(workspace: SavedWorkspace): Promise<SavedWorkspace[]> {
  if (isTauriRuntime()) {
    return invoke<SavedWorkspace[]>('upsert_workspace_cmd', { workspace });
  }
  const existing = loadWebWorkspaces();
  const cleanName = workspace.name.trim();
  const entry: SavedWorkspace = {
    ...workspace,
    id: workspace.id || makeUuid(),
    name: cleanName,
    updatedAt: new Date().toISOString(),
  };
  const idx = existing.findIndex(
    (w) => w.id === entry.id || w.name.toLowerCase() === cleanName.toLowerCase(),
  );
  if (idx >= 0) {
    entry.id = existing[idx].id;
    existing[idx] = entry;
  } else {
    existing.unshift(entry);
  }
  const capped = existing.slice(0, 50);
  try {
    localStorage.setItem(WEB_WORKSPACES_KEY, JSON.stringify(capped));
  } catch {
    // ignore storage quota
  }
  return capped;
}

export async function deleteWorkspace(id: string): Promise<SavedWorkspace[]> {
  if (isTauriRuntime()) {
    return invoke<SavedWorkspace[]>('delete_workspace_cmd', { id });
  }
  const next = loadWebWorkspaces().filter((w) => w.id !== id);
  try {
    localStorage.setItem(WEB_WORKSPACES_KEY, JSON.stringify(next));
  } catch {
    // ignore
  }
  return next;
}

export function loadWebWorkspaces(): SavedWorkspace[] {
  try {
    const raw = localStorage.getItem(WEB_WORKSPACES_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as SavedWorkspace[]) : [];
  } catch {
    return [];
  }
}

export async function compareFileInfo(
  leftPath: string,
  rightPath: string,
  archivePassword?: string | null,
): Promise<FileInfoCompare> {
  if (isTauriRuntime()) {
    return invoke<FileInfoCompare>('compare_file_info_cmd', {
      leftPath,
      rightPath,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.compareFileInfoWeb(leftPath, rightPath);
}

export async function compareImagesEx(
  leftPath: string,
  rightPath: string,
  options: ImageCompareOptions,
  archivePassword?: string | null,
): Promise<ImageCompareResult> {
  if (isTauriRuntime()) {
    return invoke<ImageCompareResult>('compare_images_ex_cmd', {
      leftPath,
      rightPath,
      options,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.compareImagesWeb(leftPath, rightPath, options.tolerance, options.ignoreAlpha, {
    replacedColors: options.replacedColors?.map((c) => ({
      leftHex: c.leftHex,
      rightHex: c.rightHex,
      tolerance: c.tolerance ?? 0,
    })),
  });
}

export async function autoAlignImages(
  leftPath: string,
  rightPath: string,
  maxShift = 24,
  archivePassword?: string | null,
): Promise<ImageAlignResult> {
  if (isTauriRuntime()) {
    return invoke<ImageAlignResult>('auto_align_images_cmd', {
      leftPath,
      rightPath,
      maxShift,
      archivePassword: archivePassword ?? null,
    });
  }
  return { offsetX: 0, offsetY: 0, mismatchScore: 0 };
}

export async function copyEntriesToFolder(
  sourceRoot: string,
  targetRoot: string,
  relPaths: string[],
): Promise<CopyToFolderReport> {
  if (isTauriRuntime()) {
    return invoke<CopyToFolderReport>('copy_entries_to_folder_cmd', {
      sourceRoot,
      targetRoot,
      relPaths,
    });
  }
  const web = await loadWebEngine();
  return web.copyEntriesToFolderWeb(sourceRoot, targetRoot, relPaths);
}

export async function batchRenameEntries(
  root: string,
  relPaths: string[],
  options: BatchRenameOptions,
): Promise<BatchRenameReport> {
  if (isTauriRuntime()) {
    return invoke<BatchRenameReport>('batch_rename_entries_cmd', {
      root,
      relPaths,
      options,
    });
  }
  const web = await loadWebEngine();
  return web.batchRenameEntriesWeb(root, relPaths, options);
}

export async function exportFolderDiffPatch(
  result: FolderCompareResult,
  maxFiles = 200,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_folder_diff_patch_cmd', { result, maxFiles });
  }
  const lines = [
    `# ClearDiff Folder Diff Patch Summary`,
    `# Left:  ${result.leftRoot}`,
    `# Right: ${result.rightRoot}`,
  ];
  for (const e of result.entries) {
    if (!e.isDir && e.status !== 'same') {
      lines.push(`# [${e.status}] ${e.relPath}`);
    }
  }
  return `${lines.join('\n')}\n`;
}

export async function exportHexDiffHtml(
  leftPath: string,
  rightPath: string,
  startOffset: number,
  maxBytes: number,
  bytesPerRow: number,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_hex_diff_html_cmd', {
      leftPath,
      rightPath,
      startOffset,
      maxBytes,
      bytesPerRow,
    });
  }
  const page = await readHexPage(leftPath, rightPath, startOffset, Math.min(maxBytes, 16384));
  const bpr = bytesPerRow === 8 || bytesPerRow === 32 ? bytesPerRow : 16;
  const rows = Math.ceil(Math.max(page.leftBytes.length, page.rightBytes.length) / bpr);
  const trs: string[] = [];
  for (let r = 0; r < rows; r++) {
    const off = (page.offset + r * bpr).toString(16).toUpperCase().padStart(8, '0');
    const lh: string[] = [];
    const rh: string[] = [];
    for (let c = 0; c < bpr; c++) {
      const lb = page.leftBytes[r * bpr + c];
      const rb = page.rightBytes[r * bpr + c];
      const diff = lb !== rb;
      const ls = lb != null ? lb.toString(16).toUpperCase().padStart(2, '0') : '  ';
      const rs = rb != null ? rb.toString(16).toUpperCase().padStart(2, '0') : '  ';
      lh.push(diff ? `<mark>${ls}</mark>` : ls);
      rh.push(diff ? `<mark>${rs}</mark>` : rs);
    }
    trs.push(`<tr><td>0x${off}</td><td>${lh.join(' ')}</td><td>${rh.join(' ')}</td></tr>`);
  }
  return `<!DOCTYPE html><html lang="${htmlLangTag()}"><head><meta charset="utf-8"><title>ClearDiff Hex Diff</title><style>body{font-family:monospace;background:#1e1f22;color:#dfe1e5}table{border-collapse:collapse;width:100%}td,th{padding:3px 8px;border-bottom:1px solid #323438;white-space:pre}mark{background:#ef444466;color:#fff}</style></head><body><table><thead><tr><th>Offset</th><th>Left</th><th>Right</th></tr></thead><tbody>${trs.join('')}</tbody></table></body></html>`;
}

export async function mergeThreeWayEx(
  left: string,
  base: string,
  right: string,
  options: MergeOptions,
): Promise<ThreeWayMergeResult> {
  if (isTauriRuntime()) {
    return invoke<ThreeWayMergeResult>('merge_three_way_ex_cmd', {
      left,
      base,
      right,
      options,
    });
  }
  const web = await loadWebEngine();
  return web.mergeThreeWayWeb(left, base, right, options);
}

export async function exportThreeWayMergeHtml(
  title: string,
  leftLabel: string,
  baseLabel: string,
  rightLabel: string,
  result: ThreeWayMergeResult,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_three_way_merge_html_cmd', {
      title,
      leftLabel,
      baseLabel,
      rightLabel,
      result,
    });
  }
  const rows = result.hunks
    .map(
      (h) =>
        `<tr><td>#${h.id + 1} (${escapeHtmlBasic(h.kind)})</td><td><pre>${escapeHtmlBasic(h.leftLines.join('\n'))}</pre></td><td><pre>${escapeHtmlBasic(h.baseLines.join('\n'))}</pre></td><td><pre>${escapeHtmlBasic(h.rightLines.join('\n'))}</pre></td><td><pre>${escapeHtmlBasic(h.mergedLines.join('\n'))}</pre></td></tr>`,
    )
    .join('\n');
  return `<!DOCTYPE html><html lang="${htmlLangTag()}"><head><meta charset="utf-8"><title>${escapeHtmlBasic(title)}</title><style>body{font-family:system-ui,sans-serif;background:#1e1f22;color:#dfe1e5}table{width:100%;border-collapse:collapse;font-size:12px}th,td{border:1px solid #323438;padding:4px 6px;vertical-align:top}pre{margin:0;white-space:pre-wrap}</style></head><body><h2>${escapeHtmlBasic(title)}</h2><table><thead><tr><th>Status</th><th>${escapeHtmlBasic(leftLabel)}</th><th>${escapeHtmlBasic(baseLabel)}</th><th>${escapeHtmlBasic(rightLabel)}</th><th>Merged</th></tr></thead><tbody>${rows}</tbody></table></body></html>`;
}

// ============================================================================
// Local Offline OCR & Visual PDF Page Diff
// ============================================================================

export async function detectOcrEngine(customPath?: string | null): Promise<OcrEngineInfo> {
  if (isTauriRuntime()) {
    return invoke<OcrEngineInfo>('detect_ocr_engine_cmd', {
      customPath: customPath ?? null,
    });
  }
  const harmony = getHarmonyBridge();
  if (harmony && typeof harmony.runHarmonyOcr === 'function') {
    return {
      available: true,
      kind: 'custom',
      engineName: 'HarmonyOS Core Vision OCR',
      binaryPath: null,
      version: null,
      detail: trIpc(
        '系统原生离线文字识别引擎可用',
        'System native offline OCR engine is available',
      ),
    };
  }
  return {
    available: false,
    kind: 'unavailable',
    engineName: trIpc('未检测到', 'Unavailable'),
    binaryPath: null,
    version: null,
    detail: trIpc(
      '本地离线 OCR 识别仅在桌面客户端中提供',
      'Local offline OCR is available in the desktop client only',
    ),
  };
}

export async function runOcrOnFile(
  path: string,
  language?: string | null,
  customPath?: string | null,
  maxPages?: number | null,
  pdfPassword?: string | null,
): Promise<OcrResult> {
  if (isTauriRuntime()) {
    return invoke<OcrResult>('run_ocr_on_file_cmd', {
      path,
      language: language ?? null,
      customPath: customPath ?? null,
      maxPages: maxPages ?? null,
      pdfPassword: pdfPassword ?? null,
    });
  }
  const harmony = getHarmonyBridge();
  if (harmony && typeof harmony.runHarmonyOcr === 'function') {
    const started = Date.now();
    const raw = await harmony.runHarmonyOcr(path, language ?? undefined);
    let parsed: Partial<HarmonyOcrResultDto> = {};
    try {
      parsed = JSON.parse(raw || '{}') as Partial<HarmonyOcrResultDto>;
    } catch {
      throw new Error(trIpc('系统 OCR 返回结果解析失败', 'Failed to parse native OCR response'));
    }
    if (!parsed.available) {
      throw new Error(
        parsed.error ||
          trIpc(
            '当前设备未启用系统文字识别能力',
            'Native OCR capability is unavailable on this device',
          ),
      );
    }
    const elapsedMs = Math.max(0, Date.now() - started);
    const text =
      typeof parsed.text === 'string' && parsed.text.length > 0
        ? parsed.text
        : Array.isArray(parsed.lines)
          ? parsed.lines.join('\n')
          : '';
    return {
      engine: {
        available: true,
        kind: 'custom',
        engineName: parsed.engine || 'harmony-core-vision-ocr',
        binaryPath: null,
        version: null,
        detail: trIpc('系统原生离线 OCR 识别', 'System native offline OCR recognition'),
      },
      text,
      pages: [{ pageIndex: 0, text, elapsedMs }],
      totalPages: 1,
      truncatedByPageLimit: false,
      elapsedMs,
    };
  }
  throw new Error(
    trIpc(
      '本地离线 OCR 文本识别需要桌面客户端运行环境',
      'Local offline OCR requires the desktop client runtime',
    ),
  );
}

export async function runLocalOcr(
  path: string,
  language?: string | null,
  customPath?: string | null,
  maxPages?: number | null,
  pdfPassword?: string | null,
): Promise<OcrResult> {
  return runOcrOnFile(path, language, customPath, maxPages, pdfPassword);
}

export async function inspectPdfDocument(
  path: string,
  password?: string | null,
): Promise<PdfDocumentInfo> {
  if (isTauriRuntime()) {
    return invoke<PdfDocumentInfo>('inspect_pdf_document_cmd', {
      path,
      password: password ?? null,
    });
  }
  const [web, pdfVis] = await Promise.all([loadWebEngine(), loadPdfVisual()]);
  const bytes = await web.readRawBytesWeb(path);
  const lite = pdfVis.inspectPdfPagesLite(bytes);
  return {
    path,
    pageCount: lite.pageCount,
    isEncrypted: lite.isEncrypted,
    pdfVersion: '1.4',
    pages: lite.pages.map((p) => ({
      pageIndex: p.pageIndex,
      pageNumber: p.pageNumber,
      widthPt: p.widthPt,
      heightPt: p.heightPt,
      rotation: 0,
      hasTextLayer: !lite.isEncrypted,
      textCharCount: 0,
      imageCount: 0,
    })),
  };
}

export async function renderPdfPage(
  path: string,
  pageIndex: number,
  dpi?: number | null,
  password?: string | null,
  rendererPathOverride?: string | null,
): Promise<RenderedPdfPage> {
  if (isTauriRuntime()) {
    return invoke<RenderedPdfPage>('render_pdf_page_cmd', {
      path,
      pageIndex,
      dpi: dpi ?? null,
      password: password ?? null,
      rendererPathOverride: rendererPathOverride ?? null,
    });
  }
  const [web, pdfVis] = await Promise.all([loadWebEngine(), loadPdfVisual()]);
  const bytes = await web.readRawBytesWeb(path);
  const effDpi = dpi && dpi > 0 ? dpi : 144;
  const p = await pdfVis.renderPdfPageFallbackSvg(bytes, pageIndex, effDpi);
  return {
    pageIndex: p.pageIndex,
    pageNumber: p.pageNumber,
    widthPx: p.widthPx,
    heightPx: p.heightPx,
    widthPt: p.widthPt,
    heightPt: p.heightPt,
    dpi: effDpi,
    mimeType: 'image/svg+xml',
    dataUrl: p.dataUrl,
    backend: 'builtinVectorFallback',
    renderer: 'builtin-vector-fallback',
    hasTextLayer: p.hasTextLayer,
    imageCount: 0,
    textPreview: p.textPreview,
    contentSha256: p.contentSha256,
  };
}

export async function comparePdfVisualPage(
  leftPath: string,
  rightPath: string,
  pageIndex: number,
  dpi?: number | null,
  leftPassword?: string | null,
  rightPassword?: string | null,
  rendererPathOverride?: string | null,
): Promise<PdfPageVisualDiff> {
  if (isTauriRuntime()) {
    return invoke<PdfPageVisualDiff>('compare_pdf_visual_page_cmd', {
      leftPath,
      rightPath,
      pageIndex,
      dpi: dpi ?? null,
      leftPassword: leftPassword ?? null,
      rightPassword: rightPassword ?? null,
      rendererPathOverride: rendererPathOverride ?? null,
    });
  }
  const [web, pdfVis] = await Promise.all([loadWebEngine(), loadPdfVisual()]);
  const [leftBytes, rightBytes] = await Promise.all([
    web.readRawBytesWeb(leftPath),
    web.readRawBytesWeb(rightPath),
  ]);
  const effDpi = dpi && dpi > 0 ? dpi : 144;
  const fallback = await pdfVis.comparePdfPagesFallbackVisual(
    leftBytes,
    rightBytes,
    pageIndex,
    effDpi,
  );
  const mapPreview = (
    p: Awaited<ReturnType<typeof pdfVis.renderPdfPageFallbackSvg>> | null,
  ): PdfPageVisualDiff['left'] =>
    p
      ? {
          pageIndex: p.pageIndex,
          pageNumber: p.pageNumber,
          widthPx: p.widthPx,
          heightPx: p.heightPx,
          widthPt: p.widthPt,
          heightPt: p.heightPt,
          dpi: effDpi,
          mimeType: 'image/svg+xml',
          dataUrl: p.dataUrl,
          backend: 'builtinVectorFallback',
          renderer: 'builtin-vector-fallback',
          hasTextLayer: p.hasTextLayer,
          imageCount: 0,
          textPreview: p.textPreview,
          contentSha256: p.contentSha256,
        }
      : null;

  return {
    pageIndex: fallback.pageIndex,
    leftPageCount: fallback.leftPageCount,
    rightPageCount: fallback.rightPageCount,
    left: mapPreview(fallback.left),
    right: mapPreview(fallback.right),
    renderer: 'builtin-vector-fallback',
    dimensionsMatch: fallback.dimensionsMatch,
    visualIdentical: fallback.visualIdentical,
    textIdentical: fallback.textIdentical,
    textChangeRatio: fallback.textIdentical ? 0 : 1,
    leftTextSummary: fallback.left?.textPreview ?? '',
    rightTextSummary: fallback.right?.textPreview ?? '',
    summary: fallback.summary,
  };
}

// ============================================================================
// Archive In-Place Write-Back & Portable / MTP Devices
// ============================================================================

/** @deprecated Use {@link applyArchiveBatchOps} instead. */
export async function writeArchiveEntry(
  archivePath: string,
  innerPath: string,
  contentBase64: string,
): Promise<ArchiveWriteSummary> {
  if (isTauriRuntime()) {
    return invoke<ArchiveWriteSummary>('write_archive_entry_cmd', {
      archivePath,
      innerPath,
      contentBase64,
      textContent: null,
    });
  }
  throw new Error(
    trIpc(
      '压缩包原地回写仅在桌面客户端中提供',
      'Archive in-place write-back requires the desktop client',
    ),
  );
}

/** @deprecated Use {@link applyArchiveBatchOps} instead. */
export async function writeArchiveTextEntry(
  archivePath: string,
  innerPath: string,
  textContent: string,
): Promise<ArchiveWriteSummary> {
  if (isTauriRuntime()) {
    return invoke<ArchiveWriteSummary>('write_archive_entry_cmd', {
      archivePath,
      innerPath,
      contentBase64: null,
      textContent,
    });
  }
  throw new Error(
    trIpc(
      '压缩包原地回写仅在桌面客户端中提供',
      'Archive in-place write-back requires the desktop client',
    ),
  );
}

/** @deprecated Use {@link applyArchiveBatchOps} instead. */
export async function copyFileIntoArchive(
  srcPath: string,
  archivePath: string,
  innerPath: string,
): Promise<ArchiveWriteSummary> {
  if (isTauriRuntime()) {
    return invoke<ArchiveWriteSummary>('copy_file_into_archive_cmd', {
      srcPath,
      archivePath,
      innerPath,
    });
  }
  throw new Error(
    trIpc(
      '将文件写入压缩包仅在桌面客户端中提供',
      'Copying files into archives requires the desktop client',
    ),
  );
}

/** @deprecated Use {@link applyArchiveBatchOps} instead. */
export async function deleteArchiveEntry(
  archivePath: string,
  innerPath: string,
): Promise<ArchiveWriteSummary> {
  if (isTauriRuntime()) {
    return invoke<ArchiveWriteSummary>('delete_archive_entry_cmd', {
      archivePath,
      innerPath,
    });
  }
  throw new Error(
    trIpc(
      '删除压缩包条目仅在桌面客户端中提供',
      'Deleting archive entries requires the desktop client',
    ),
  );
}

export async function renameArchiveEntry(
  archivePath: string,
  oldInner: string,
  newInner: string,
): Promise<ArchiveWriteSummary> {
  if (isTauriRuntime()) {
    return invoke<ArchiveWriteSummary>('rename_archive_entry_cmd', {
      archivePath,
      oldInner,
      newInner,
    });
  }
  throw new Error(
    trIpc(
      '重命名压缩包条目仅在桌面客户端中提供',
      'Renaming archive entries requires the desktop client',
    ),
  );
}

export async function listNestedArchiveEntries(
  virtualArchivePath: string,
  password?: string | null,
): Promise<NestedArchiveEntry[]> {
  if (isTauriRuntime()) {
    return invoke<NestedArchiveEntry[]>('list_nested_archive_entries_cmd', {
      virtualArchivePath,
      password: password ?? null,
    });
  }
  const web = await loadWebEngine();
  const idx = await web.loadArchiveIndexWeb(virtualArchivePath);
  const cleanRoot = virtualArchivePath.replace(/!\/$/, '');
  return idx.entries.map((e) => ({
    relPath: e.relPath,
    fullVirtualPath: `${cleanRoot}!/${e.relPath}`,
    isDir: e.isDir,
    isNestedArchive: !e.isDir && web.isSupportedArchivePathWeb(e.relPath),
    size: e.size,
    modifiedMs: e.modifiedMs,
    crc32: e.crc32 ?? null,
  }));
}

export async function listPortableDevices(): Promise<PortableDeviceInfo[]> {
  if (!isTauriRuntime()) return [];
  return invoke<PortableDeviceInfo[]>('list_portable_devices_cmd');
}

// ============================================================================
// Cloud Storage Listing, Remote Rename, SSH/AWS Discovery & Remote Sync
// ============================================================================

export async function listRemoteDir(
  profileId: string,
  subPath = '',
  maxDepth?: number | null,
  profileOverride?: { profile: RemoteProfile; secret?: RemoteSecret | null } | null,
): Promise<RemoteEntry[]> {
  if (isTauriRuntime()) {
    return invoke<RemoteEntry[]>('list_remote_dir_cmd', {
      profileId,
      subPath,
      maxDepth: maxDepth ?? null,
    });
  }
  if (isHarmonyRuntime()) {
    const web = await loadWebEngine();
    if (web.isHarmonyHttpAvailable()) {
      const profile =
        profileOverride?.profile ??
        loadHarmonyRemoteProfiles().find((p) => p.id === profileId);
      if (profile && isHarmonyHttpRemoteProtocol(profile.protocol)) {
        const secret =
          profileOverride?.secret ?? harmonyRemoteSecrets.get(profile.id) ?? emptyRemoteSecret();
        return web.listHarmonyRemoteDirWeb(profile, secret, subPath, maxDepth);
      }
    }
  }
  throw new Error(
    trIpc(
      '远程与云盘目录浏览仅在桌面端提供',
      'Remote and cloud directory browsing is available on desktop only',
    ),
  );
}

export async function renameRemoteEntry(
  profileId: string,
  oldPath: string,
  newPath: string,
): Promise<void> {
  if (isHarmonyRuntime() || !isTauriRuntime()) {
    throw new Error(
      trIpc(
        '远程条目重命名仅在桌面端提供',
        'Renaming remote entries is available on desktop only',
      ),
    );
  }
  await invoke('rename_remote_entry_cmd', { profileId, oldPath, newPath });
}

export async function importSshKnownHosts(): Promise<KnownHostEntry[]> {
  if (isHarmonyRuntime() || !isTauriRuntime()) return [];
  return invoke<KnownHostEntry[]>('import_ssh_known_hosts_cmd');
}

export async function parseSshConfig(host: string): Promise<SshConfigHint | null> {
  if (isHarmonyRuntime() || !isTauriRuntime()) return null;
  return invoke<SshConfigHint | null>('parse_ssh_config_cmd', { host });
}

export async function loadAwsProfile(profileName: string): Promise<AwsProfileCredentials | null> {
  if (isHarmonyRuntime() || !isTauriRuntime()) return null;
  return invoke<AwsProfileCredentials | null>('load_aws_profile_cmd', { profileName });
}

export async function syncRemoteToRemote(
  leftProfileId: string,
  leftSubPath: string,
  rightProfileId: string,
  rightSubPath: string,
  direction: RemoteSyncDirection | string,
  dryRun: boolean,
  resumeCheckpoint?: boolean | null,
): Promise<RemoteToRemoteSyncResult> {
  if (isHarmonyRuntime() || !isTauriRuntime()) {
    throw new Error(
      trIpc(
        '跨协议远程同步与断点续传仅在桌面端提供',
        'Cross-protocol remote sync with resume is available on desktop only',
      ),
    );
  }
  return invoke<RemoteToRemoteSyncResult>('sync_remote_to_remote_cmd', {
    leftProfileId,
    leftSubPath,
    rightProfileId,
    rightSubPath,
    direction,
    dryRun,
    resumeCheckpoint: resumeCheckpoint ?? null,
  });
}

// ============================================================================
// Structural Semantic Code Diff
// ============================================================================

export async function compareSemanticCode(
  leftText: string,
  rightText: string,
  language: string,
): Promise<SemanticDiffResult> {
  if (isTauriRuntime()) {
    return invoke<SemanticDiffResult>('compare_semantic_code_cmd', {
      leftText,
      rightText,
      language,
    });
  }
  const mod = await loadSemanticDiff();
  return mod.compareSemantic(leftText, rightText, language);
}

// ============================================================================
// Enterprise Floating Seats & Signed CRL Revocation Sync
// ============================================================================

export async function checkoutFloatingSeat(
  serverUrl?: string | null,
  mode?: SeatLeaseMode | string | null,
): Promise<SeatLeaseState> {
  if (!isTauriRuntime()) {
    throw new Error(
      trIpc(
        '企业浮动席位签出仅在桌面客户端中提供',
        'Floating seat checkout requires the desktop client',
      ),
    );
  }
  return invoke<SeatLeaseState>('checkout_floating_seat_cmd', {
    serverUrl: serverUrl ?? null,
    mode: mode ?? null,
  });
}

export async function heartbeatFloatingSeat(serverUrl?: string | null): Promise<SeatLeaseState> {
  if (!isTauriRuntime()) {
    throw new Error(
      trIpc(
        '企业浮动席位心跳续租仅在桌面客户端中提供',
        'Floating seat heartbeat requires the desktop client',
      ),
    );
  }
  return invoke<SeatLeaseState>('heartbeat_floating_seat_cmd', {
    serverUrl: serverUrl ?? null,
  });
}

export async function releaseFloatingSeat(serverUrl?: string | null): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return invoke<boolean>('release_floating_seat_cmd', {
    serverUrl: serverUrl ?? null,
  });
}

export async function getSeatLeaseStatus(): Promise<SeatLeaseState | null> {
  if (!isTauriRuntime()) return null;
  return invoke<SeatLeaseState | null>('get_seat_lease_status_cmd');
}

export async function syncSignedCrl(serverUrl?: string | null): Promise<SignedCrlPayload> {
  if (!isTauriRuntime()) {
    throw new Error(
      trIpc(
        '吊销列表同步仅在桌面客户端中提供',
        'Signed revocation list sync requires the desktop client',
      ),
    );
  }
  return invoke<SignedCrlPayload>('sync_signed_crl_cmd', {
    serverUrl: serverUrl ?? null,
  });
}

// ============================================================================
// Mac App Store StoreKit 2
// ============================================================================

export async function storekitQueryProducts(): Promise<StoreKitProduct[]> {
  if (!isTauriRuntime()) return [];
  return invoke<StoreKitProduct[]>('storekit_query_products_cmd');
}

export async function storekitPurchaseProduct(productId: string): Promise<StoreKitPurchaseResult> {
  if (!isTauriRuntime()) {
    return {
      ok: false,
      isMasBuild: false,
      status: 'not_mas_build',
      productId,
      error: trIpc(
        '当前运行环境非 Mac App Store 版本',
        'Store purchases are available in the Mac App Store edition only',
      ),
    };
  }
  return invoke<StoreKitPurchaseResult>('storekit_purchase_product_cmd', { productId });
}

export async function storekitRestorePurchases(): Promise<StoreKitEntitlementStatus> {
  if (!isTauriRuntime()) {
    return {
      isMasBuild: false,
      storeAvailable: false,
      receiptPresent: false,
      receiptValidFormat: false,
      entitled: false,
      isLifetime: false,
      status: 'not_mas_build',
      products: [],
    };
  }
  return invoke<StoreKitEntitlementStatus>('storekit_restore_purchases_cmd');
}

export async function storekitEntitlementStatus(): Promise<StoreKitEntitlementStatus> {
  if (!isTauriRuntime()) {
    return {
      isMasBuild: false,
      storeAvailable: false,
      receiptPresent: false,
      receiptValidFormat: false,
      entitled: false,
      isLifetime: false,
      status: 'not_mas_build',
      products: [],
    };
  }
  return invoke<StoreKitEntitlementStatus>('storekit_entitlement_status_cmd');
}

// ============================================================================
// One-Click IDE / VCS Integration Wizard
// ============================================================================

export async function detectIdeVcsIntegrations(): Promise<IdeVcsIntegrationReport> {
  if (!isTauriRuntime()) {
    return {
      platform: isHarmonyRuntime() ? 'harmonyos-pc' : 'web',
      executablePath: null,
      tools: [],
    };
  }
  return invoke<IdeVcsIntegrationReport>('detect_ide_vcs_integrations_cmd');
}

export async function configureIdeVcsTool(
  toolId: string,
  enable: boolean,
): Promise<IdeVcsToolStatus> {
  if (!isTauriRuntime()) {
    throw new Error(
      trIpc(
        '一键集成外部 IDE 与版本控制工具仅在桌面客户端中提供',
        'One-click IDE/VCS integration requires the desktop client',
      ),
    );
  }
  return invoke<IdeVcsToolStatus>('configure_ide_vcs_tool_cmd', { toolId, enable });
}

// ============================================================================
// ClearDiff v1.9.0 APIs: Bulk Archive Ops, File Converters, Registry Compare,
// Cross-Dir Move, Linked Folder HTML Report, Table XLSX Export,
// Hex Find/Replace & Diff-Only Fold View, Cloud OAuth PKCE & Huawei IAP
// ============================================================================

export async function applyArchiveBatchOps(
  targetArchive: string,
  ops: ZipBatchOp[],
  password?: string | null,
): Promise<ZipMutationReport> {
  if (isTauriRuntime()) {
    return invoke<ZipMutationReport>('apply_archive_batch_ops_cmd', {
      targetArchive,
      ops,
      password: password ?? null,
    });
  }
  throw new Error(
    trIpc(
      '压缩包批量原子写入仅在桌面客户端中提供',
      'Bulk atomic archive write-back requires the desktop client',
    ),
  );
}

function convertIpynbTextWeb(rawText: string): { content: string; suggestedLanguage: string } {
  const clean = rawText.charCodeAt(0) === 0xfeff ? rawText.slice(1) : rawText;
  const root = JSON.parse(clean) as {
    cells?: Array<{ cell_type?: string; source?: string | string[] }>;
    metadata?: { kernelspec?: { language?: string }; language_info?: { name?: string } };
  };
  if (!Array.isArray(root?.cells)) {
    throw new Error(
      trIpc('无效的 .ipynb 文件：缺少 cells 数组', 'Invalid .ipynb file: missing cells array'),
    );
  }
  const rawLang = String(
    root.metadata?.kernelspec?.language || root.metadata?.language_info?.name || 'python',
  )
    .trim()
    .toLowerCase();
  const langMap: Record<string, string> = {
    python: 'python',
    python3: 'python',
    py: 'python',
    typescript: 'typescript',
    ts: 'typescript',
    javascript: 'javascript',
    js: 'javascript',
    sql: 'sql',
    bash: 'shell',
    sh: 'shell',
    shell: 'shell',
  };
  const suggestedLanguage = langMap[rawLang] || 'python';
  const parts: string[] = [];
  for (const cell of root.cells) {
    const kind = String(cell?.cell_type || 'code').toLowerCase();
    const hdr =
      kind === 'markdown'
        ? '# %% [markdown]'
        : kind === 'raw'
          ? '# %% [raw]'
          : '# %% [code]';
    const srcRaw = Array.isArray(cell?.source)
      ? cell.source.join('')
      : typeof cell?.source === 'string'
        ? cell.source
        : '';
    const src = srcRaw.replace(/\r\n/g, '\n').replace(/\r/g, '\n');
    parts.push(src ? `${hdr}\n${src.endsWith('\n') ? src : `${src}\n`}` : `${hdr}\n`);
  }
  return { content: parts.join('\n'), suggestedLanguage };
}

export async function previewExternalConversion(
  path: string,
  rule?: FileFormatConversionRule | null,
): Promise<ConvertedFileResult | null> {
  if (isTauriRuntime()) {
    return invoke<ConvertedFileResult | null>('preview_external_conversion_cmd', {
      path,
      rule: rule ?? null,
    });
  }
  const isIpynb =
    rule?.builtin === 'ipynb_code' || (!rule && /\.ipynb$/i.test(path.trim()));
  if (isIpynb) {
    const started = Date.now();
    const web = await loadWebEngine();
    const doc = await web.readTextFileWeb(path, 'UTF-8');
    const converted = convertIpynbTextWeb(doc.content);
    return {
      ruleId: rule?.id || 'builtin-ipynb',
      ruleName: rule?.name || 'Jupyter Notebook (.ipynb)',
      content: converted.content,
      suggestedLanguage: converted.suggestedLanguage,
      truncated: false,
      elapsedMs: Math.max(0, Date.now() - started),
    };
  }
  if (rule && !rule.builtin) {
    throw new Error(
      trIpc(
        '外部命令行格式转换器仅在桌面客户端中提供',
        'External CLI file format converters require the desktop client',
      ),
    );
  }
  return null;
}

export async function compareRegistrySources(
  leftSource: string,
  rightSource: string,
  maxDepth?: number | null,
): Promise<RegCompareResult> {
  if (isTauriRuntime()) {
    return invoke<RegCompareResult>('compare_registry_sources_cmd', {
      leftSource,
      rightSource,
      maxDepth: maxDepth ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.compareRegistryFilesWeb(leftSource, rightSource);
}

export async function applyRegEdits(target: string, ops: RegEditOp[]): Promise<number> {
  if (isTauriRuntime()) {
    const normalizedOps = ops.map((op) => ({
      keyPath: op.keyPath,
      valueName: op.valueName ?? '',
      valueType: op.valueType ?? 'string',
      dataDisplay: op.dataDisplay ?? '',
      deleteValue: Boolean(op.deleteValue),
      deleteKey: Boolean(op.deleteKey),
    }));
    return invoke<number>('apply_reg_edits_cmd', {
      target,
      ops: normalizedOps,
    });
  }
  const web = await loadWebEngine();
  return web.applyRegEditsToFileWeb(target, ops);
}

export async function listLiveRegistryHives(): Promise<string[]> {
  if (isTauriRuntime()) {
    return invoke<string[]>('list_live_registry_hives_cmd');
  }
  return [];
}

export async function movePath(src: string, dst: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('move_path_cmd', { src, dst });
    return;
  }
  const web = await loadWebEngine();
  await web.movePathWeb(src, dst);
}

export async function exportLinkedFolderHtmlReport(
  result: FolderCompareResult,
  locale?: string | null,
  maxFileReports?: number | null,
): Promise<LinkedHtmlReportResult | null> {
  if (isTauriRuntime()) {
    return invoke<LinkedHtmlReportResult | null>('export_linked_folder_html_report_cmd', {
      result,
      locale: locale ?? localeTag(),
      maxFileReports: maxFileReports ?? null,
    });
  }
  const title = `${result.leftRoot} vs ${result.rightRoot}`;
  const html = await exportFolderDiffHtml(title, result);
  const defaultName = `cleardiff-folder-report-${new Date().toISOString().slice(0, 10)}.html`;
  const saved = await saveExportReport(defaultName, html, 'HTML Report', ['html']);
  if (!saved) return null;
  return {
    indexHtmlPath: saved,
    filesDirPath: '',
    generatedFileReports: 0,
    skippedBinaryOrLarge: 0,
    skippedOverCap: 0,
    totalEntries: result.entries.length,
  };
}

export async function exportTableAsXlsx(
  sourcePath: string,
  sheetName?: string | null,
  edits: TableStructuralEdit[] = [],
): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>('export_table_as_xlsx_cmd', {
      sourcePath,
      sheetName: sheetName ?? null,
      edits,
    });
  }
  throw new Error(
    trIpc(
      '将表格导出另存为 .xlsx 工作簿仅在桌面客户端中提供',
      'Exporting tables to .xlsx workbooks requires the desktop client',
    ),
  );
}

export async function findAndReplaceHex(
  path: string,
  findPattern: string,
  replacePattern: string,
  mode: HexSearchMode = 'hex',
  replaceAll = false,
  maxReplacements?: number | null,
): Promise<HexReplaceReport> {
  if (isTauriRuntime()) {
    return invoke<HexReplaceReport>('find_and_replace_hex_cmd', {
      path,
      findPattern,
      replacePattern,
      mode,
      replaceAll,
      maxReplacements: maxReplacements ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.findAndReplaceHexWeb(path, findPattern, replacePattern, {
    mode,
    replaceAll,
    maxReplacements: maxReplacements ?? undefined,
  });
}

export async function readHexDiffOnlyPage(
  leftPath: string,
  rightPath: string,
  bytesPerRow = 16,
  contextRows = 2,
  pageIndex = 0,
  maxRowsPerPage = 256,
  archivePassword?: string | null,
): Promise<HexDiffOnlyPage> {
  if (isTauriRuntime()) {
    return invoke<HexDiffOnlyPage>('read_hex_diff_only_page_cmd', {
      leftPath,
      rightPath,
      bytesPerRow,
      contextRows,
      pageIndex,
      maxRowsPerPage,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.readHexDiffOnlyPageWeb(
    leftPath,
    rightPath,
    bytesPerRow,
    contextRows,
    pageIndex,
    maxRowsPerPage,
  );
}

export async function startCloudOAuthLogin(
  req: CloudOAuthStartRequest,
): Promise<CloudOAuthTokenSet> {
  if (isHarmonyRuntime() || !isTauriRuntime()) {
    throw new Error(
      trIpc(
        '云盘浏览器 OAuth 授权登录仅在桌面客户端中提供',
        'Cloud browser OAuth login is available in the desktop client only',
      ),
    );
  }
  return invoke<CloudOAuthTokenSet>('start_cloud_oauth_login_cmd', { req });
}

export async function refreshCloudOAuthToken(
  provider: RemoteProtocol,
  clientId: string,
  refreshToken: string,
  clientSecret?: string | null,
  tokenEndpointOverride?: string | null,
): Promise<CloudOAuthTokenSet> {
  if (isHarmonyRuntime() || !isTauriRuntime()) {
    throw new Error(
      trIpc(
        '云盘 OAuth 令牌刷新仅在桌面客户端中提供',
        'Cloud OAuth token refresh is available in the desktop client only',
      ),
    );
  }
  return invoke<CloudOAuthTokenSet>('refresh_cloud_oauth_token_cmd', {
    provider,
    clientId,
    clientSecret: clientSecret ?? null,
    refreshToken,
    tokenEndpointOverride: tokenEndpointOverride ?? null,
  });
}

// ============================================================================
// HarmonyOS PC Huawei IAP JSProxy Wrappers (A7)
// ============================================================================

const HUAWEI_IAP_PRO_YEARLY_ID = 'cn.fwpt.cleardiff.pro.yearly';
const HUAWEI_IAP_PRO_LIFETIME_ID = 'cn.fwpt.cleardiff.pro.lifetime';

function getHarmonyIapBridge(): HarmonyBridgeApi | null {
  const primary = getHarmonyBridge();
  if (primary) return primary;
  if (typeof window !== 'undefined') {
    const alias = (window as Window & { ClearDiffHarmonyBridge?: HarmonyBridgeApi })
      .ClearDiffHarmonyBridge;
    if (alias && typeof alias === 'object') return alias;
  }
  return null;
}

export async function getHuaweiIapStatus(): Promise<HuaweiIapStatusDto> {
  const bridge = getHarmonyIapBridge();
  if (bridge && typeof bridge.getHuaweiIapStatus === 'function') {
    try {
      const raw = bridge.getHuaweiIapStatus();
      const parsed = JSON.parse(raw) as Partial<HuaweiIapStatusDto>;
      return {
        enabled: Boolean(parsed.enabled),
        status: typeof parsed.status === 'string' ? parsed.status : 'iap_disabled',
        proYearlyId:
          typeof parsed.proYearlyId === 'string' && parsed.proYearlyId
            ? parsed.proYearlyId
            : HUAWEI_IAP_PRO_YEARLY_ID,
        proLifetimeId:
          typeof parsed.proLifetimeId === 'string' && parsed.proLifetimeId
            ? parsed.proLifetimeId
            : HUAWEI_IAP_PRO_LIFETIME_ID,
        message: typeof parsed.message === 'string' ? parsed.message : '',
      };
    } catch (err) {
      return {
        enabled: false,
        status: 'error',
        proYearlyId: HUAWEI_IAP_PRO_YEARLY_ID,
        proLifetimeId: HUAWEI_IAP_PRO_LIFETIME_ID,
        message: err instanceof Error ? err.message : String(err),
      };
    }
  }
  return {
    enabled: false,
    status: 'unavailable',
    proYearlyId: HUAWEI_IAP_PRO_YEARLY_ID,
    proLifetimeId: HUAWEI_IAP_PRO_LIFETIME_ID,
    message: trIpc(
      '华为应用内购买仅在鸿蒙电脑端可用',
      'Huawei In-App Purchases are available on HarmonyOS PC only',
    ),
  };
}

export async function listHuaweiIapProducts(): Promise<HuaweiIapQueryResult> {
  const bridge = getHarmonyIapBridge();
  if (bridge && typeof bridge.listHuaweiIapProducts === 'function') {
    try {
      const raw = await bridge.listHuaweiIapProducts();
      const parsed = JSON.parse(raw) as Partial<HuaweiIapQueryResult>;
      return {
        ok: Boolean(parsed.ok),
        enabled: Boolean(parsed.enabled),
        status: typeof parsed.status === 'string' ? parsed.status : 'iap_disabled',
        products: Array.isArray(parsed.products) ? parsed.products : [],
        message: typeof parsed.message === 'string' ? parsed.message : '',
      };
    } catch (err) {
      return {
        ok: false,
        enabled: false,
        status: 'error',
        products: [],
        message: err instanceof Error ? err.message : String(err),
      };
    }
  }
  return {
    ok: false,
    enabled: false,
    status: 'unavailable',
    products: [],
    message: trIpc(
      '华为应用内购买仅在鸿蒙电脑端可用',
      'Huawei In-App Purchases are available on HarmonyOS PC only',
    ),
  };
}

export async function purchaseHuaweiIapProduct(
  productId: string,
  developerPayload = '',
): Promise<HuaweiIapPurchaseResult> {
  const bridge = getHarmonyIapBridge();
  if (bridge && typeof bridge.purchaseHuaweiIapProduct === 'function') {
    try {
      const raw = await bridge.purchaseHuaweiIapProduct(productId, developerPayload);
      const parsed = JSON.parse(raw) as Partial<HuaweiIapPurchaseResult>;
      return {
        ok: Boolean(parsed.ok),
        enabled: Boolean(parsed.enabled),
        status: typeof parsed.status === 'string' ? parsed.status : 'iap_disabled',
        productId: typeof parsed.productId === 'string' ? parsed.productId : productId,
        purchaseToken: typeof parsed.purchaseToken === 'string' ? parsed.purchaseToken : '',
        purchaseOrderId: typeof parsed.purchaseOrderId === 'string' ? parsed.purchaseOrderId : '',
        jwsPurchaseOrder:
          typeof parsed.jwsPurchaseOrder === 'string' ? parsed.jwsPurchaseOrder : '',
        jwsSubscriptionStatus:
          typeof parsed.jwsSubscriptionStatus === 'string' ? parsed.jwsSubscriptionStatus : '',
        message: typeof parsed.message === 'string' ? parsed.message : '',
      };
    } catch (err) {
      return {
        ok: false,
        enabled: false,
        status: 'error',
        productId,
        purchaseToken: '',
        purchaseOrderId: '',
        jwsPurchaseOrder: '',
        jwsSubscriptionStatus: '',
        message: err instanceof Error ? err.message : String(err),
      };
    }
  }
  return {
    ok: false,
    enabled: false,
    status: 'unavailable',
    productId,
    purchaseToken: '',
    purchaseOrderId: '',
    jwsPurchaseOrder: '',
    jwsSubscriptionStatus: '',
    message: trIpc(
      '华为应用内购买仅在鸿蒙电脑端可用',
      'Huawei In-App Purchases are available on HarmonyOS PC only',
    ),
  };
}

export async function restoreHuaweiIapPurchases(): Promise<HuaweiIapRestoreResult> {
  const bridge = getHarmonyIapBridge();
  if (bridge && typeof bridge.restoreHuaweiIapPurchases === 'function') {
    try {
      const raw = await bridge.restoreHuaweiIapPurchases();
      const parsed = JSON.parse(raw) as Partial<HuaweiIapRestoreResult>;
      return {
        ok: Boolean(parsed.ok),
        enabled: Boolean(parsed.enabled),
        status: typeof parsed.status === 'string' ? parsed.status : 'iap_disabled',
        restoredProductIds: Array.isArray(parsed.restoredProductIds)
          ? parsed.restoredProductIds
          : [],
        jwsReceipts: Array.isArray(parsed.jwsReceipts) ? parsed.jwsReceipts : [],
        message: typeof parsed.message === 'string' ? parsed.message : '',
      };
    } catch (err) {
      return {
        ok: false,
        enabled: false,
        status: 'error',
        restoredProductIds: [],
        jwsReceipts: [],
        message: err instanceof Error ? err.message : String(err),
      };
    }
  }
  return {
    ok: false,
    enabled: false,
    status: 'unavailable',
    restoredProductIds: [],
    jwsReceipts: [],
    message: trIpc(
      '华为应用内购买仅在鸿蒙电脑端可用',
      'Huawei In-App Purchases are available on HarmonyOS PC only',
    ),
  };
}

// ============================================================================
// ClearDiff v1.11.0 APIs: Redline HTML, Line Dedupe, Folder Insights &
// Structure Copy, Sync Plan HTML, Batch Script Runner, 3-Way Table Merge &
// Export, Image Diff HTML, Hex Checksums / Entropy / Strings / Text Decoder
// ============================================================================

export async function exportDocumentRedlineHtml(
  leftTitle: string,
  rightTitle: string,
  leftText: string,
  rightText: string,
  options: TextDiffOptions,
  locale?: string | null,
): Promise<string> {
  const effectiveLocale = locale ?? localeTag();
  if (isTauriRuntime()) {
    return invoke<string>('export_document_redline_html_cmd', {
      leftTitle,
      rightTitle,
      leftText,
      rightText,
      options,
      locale: effectiveLocale,
    });
  }
  const web = await loadWebEngine();
  const diff = web.diffTextsWeb(leftText, rightText, options);
  return web.exportDocumentRedlineHtmlWeb(leftTitle, rightTitle, diff, effectiveLocale);
}

export async function dedupeTextLines(
  text: string,
  caseInsensitive = false,
  preserveOrder = true,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('dedupe_text_lines_cmd', {
      text,
      caseInsensitive,
      preserveOrder,
    });
  }
  const web = await loadWebEngine();
  return web.dedupeLinesWeb(text, caseInsensitive, preserveOrder);
}

export async function analyzeFolderInsights(
  leftRoot: string,
  rightRoot: string,
  maxFiles?: number | null,
  hooks?: { signal?: AbortSignal },
): Promise<FolderInsightsReport> {
  if (isTauriRuntime()) {
    return invoke<FolderInsightsReport>('analyze_folder_insights_cmd', {
      leftRoot,
      rightRoot,
      maxFiles: maxFiles ?? null,
    });
  }
  const web = await loadWebEngine();
  const report = await web.analyzeFolderRootsInsightsWeb(
    leftRoot,
    rightRoot,
    maxFiles ?? 50_000,
    hooks?.signal,
  );
  return { ...report, truncated: false };
}

export async function copyFolderStructureOnly(
  srcRoot: string,
  dstRoot: string,
  maxDepth?: number | null,
  hooks?: { signal?: AbortSignal },
): Promise<CopyStructureReport> {
  if (isTauriRuntime()) {
    return invoke<CopyStructureReport>('copy_folder_structure_cmd', {
      srcRoot,
      dstRoot,
      maxDepth: maxDepth ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.copyFolderStructureOnlyWeb(srcRoot, dstRoot, maxDepth ?? null, hooks?.signal);
}

export async function exportSyncPlanHtml(
  plan: SyncPlan,
  report?: SyncExecutionReport | null,
  locale?: string | null,
): Promise<string> {
  const effectiveLocale = locale ?? localeTag();
  if (isTauriRuntime()) {
    return invoke<string>('export_sync_plan_html_cmd', {
      plan,
      report: report ?? null,
      locale: effectiveLocale,
    });
  }
  const web = await loadWebEngine();
  return web.exportSyncPlanHtmlWeb(plan, report ?? null, effectiveLocale);
}

function tokenizeBatchScriptLineWeb(line: string, args: string[]): string[] {
  const tokens: string[] = [];
  let cur = '';
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (quote) {
      if (ch === '\\' && line[i + 1] === quote) {
        cur += quote;
        i++;
      } else if (ch === quote) {
        quote = null;
      } else {
        cur += ch;
      }
    } else if (ch === '#' && cur.length === 0) {
      break;
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (/\s/.test(ch)) {
      if (cur.length > 0) {
        tokens.push(cur);
        cur = '';
      }
    } else {
      cur += ch;
    }
  }
  if (cur.length > 0) tokens.push(cur);
  return tokens.map((tok) => {
    let out = tok;
    for (let idx = 0; idx < Math.min(args.length, 9); idx++) {
      const needle = `%${idx + 1}`;
      if (out.includes(needle)) out = out.split(needle).join(args[idx]);
    }
    return out;
  });
}

function parseScriptBoolWeb(raw: string, directive: string, lineNo: number): boolean {
  const norm = raw.trim().toLowerCase();
  if (norm === 'on' || norm === 'true' || norm === '1' || norm === 'yes') return true;
  if (norm === 'off' || norm === 'false' || norm === '0' || norm === 'no') return false;
  throw new Error(`script line ${lineNo}: ${directive} expects <on|off>, got '${raw}'`);
}

function parseSyncPresetWeb(raw: string): SyncPreset {
  const norm = raw.trim().toLowerCase().replace(/_/g, '-');
  if (norm === 'update-lr' || norm === 'update-left-to-right' || norm === 'lr') {
    return 'updateLeftToRight';
  }
  if (norm === 'update-rl' || norm === 'update-right-to-left' || norm === 'rl') {
    return 'updateRightToLeft';
  }
  if (norm === 'mirror-lr' || norm === 'mirror-left-to-right') return 'mirrorLeftToRight';
  if (norm === 'mirror-rl' || norm === 'mirror-right-to-left') return 'mirrorRightToLeft';
  if (norm === 'two-way' || norm === 'twoway' || norm === 'two-way-update') return 'twoWayUpdate';
  throw new Error(`unknown sync preset '${raw}'`);
}

export async function runBatchScript(
  scriptText: string,
  args: string[] = [],
  dryRun = false,
): Promise<BatchScriptRunResult> {
  if (isTauriRuntime()) {
    return invoke<BatchScriptRunResult>('run_batch_script_cmd', {
      scriptText,
      args,
      dryRun,
    });
  }
  const web = await loadWebEngine();
  const logs: string[] = [];
  const errors: string[] = [];
  let executedSteps = 0;
  let allIdentical = true;
  let leftPath = '';
  let rightPath = '';
  let includeMasks: string[] = [];
  let excludeMasks: string[] = [];
  let criteria: FolderCompareOptions['criteria'] = 'timestampSize';
  let ignoreDstOneHour = false;
  let timezoneOffsetHours = 0;
  let verifyAfterCopy = false;
  let fixedWidths: number[] = [];
  let lastSyncPlan: SyncPlan | null = null;
  let lastSyncReport: SyncExecutionReport | null = null;
  const textRules: TextDiffOptions = {
    ignoreCase: false,
    whitespace: 'exact',
    ignoreBlankLines: false,
    ignoreLineEndings: true,
    ignoreComments: false,
    unimportantRegexes: [],
    algorithm: 'myers',
    computeInline: true,
  };

  const lines = scriptText.replace(/\r\n/g, '\n').split('\n');
  for (let i = 0; i < lines.length; i++) {
    const trimmed = lines[i].trim();
    if (!trimmed || trimmed.startsWith('#') || trimmed.startsWith('//')) continue;
    const tokens = tokenizeBatchScriptLineWeb(trimmed, args);
    if (tokens.length === 0) continue;
    const cmd = tokens[0].toLowerCase();
    const lineNo = i + 1;
    try {
      if (cmd === 'criteria') {
        const c = (tokens[1] || '').toLowerCase();
        if (!c) throw new Error(`script line ${lineNo}: criteria requires a mode`);
        if (c === 'binary' || c === 'content') criteria = 'binary';
        else if (c === 'crc32' || c === 'crc') criteria = 'crc32';
        else if (c === 'sha256' || c === 'sha') criteria = 'sha256';
        else if (c === 'rules' || c === 'rules-based') criteria = 'rulesBased';
        else criteria = 'timestampSize';
        logs.push(`line ${lineNo}: criteria ${c}`);
      } else if (cmd === 'rules') {
        for (const tok of tokens.slice(1)) {
          for (const part of tok.split(/[,;]/).map((s) => s.trim().toLowerCase()).filter(Boolean)) {
            if (part === 'ignore-case') textRules.ignoreCase = true;
            else if (part === 'ignore-ws' || part === 'ignore-whitespace') textRules.whitespace = 'ignoreAll';
            else if (part === 'ignore-blank-lines') textRules.ignoreBlankLines = true;
            else if (part === 'ignore-comments') textRules.ignoreComments = true;
            else if (part === 'ignore-numbers') textRules.ignoreNumbers = true;
            else if (part === 'ignore-strings') textRules.ignoreStrings = true;
            else if (part === 'ignore-keywords') textRules.ignoreKeywords = true;
            else if (part === 'ignore-identifiers') textRules.ignoreIdentifiers = true;
          }
        }
        logs.push(`line ${lineNo}: rules updated`);
      } else if (cmd === 'filter') {
        includeMasks = [];
        excludeMasks = [];
        for (const tok of tokens.slice(1)) {
          for (const part of tok.split(/[,;]/).map((s) => s.trim()).filter(Boolean)) {
            if (part.startsWith('-')) {
              const ex = part.slice(1).trim();
              if (ex) excludeMasks.push(ex);
            } else {
              includeMasks.push(part);
            }
          }
        }
        logs.push(`line ${lineNo}: filter updated`);
      } else if (cmd === 'fixed-widths') {
        const raw = tokens[1];
        if (!raw) throw new Error(`script line ${lineNo}: fixed-widths requires <w1,w2,...>`);
        fixedWidths = raw
          .split(/[,;]/)
          .map((s) => Number(s.trim()))
          .filter((n) => Number.isInteger(n) && n > 0);
        if (fixedWidths.length === 0) {
          throw new Error(`script line ${lineNo}: invalid fixed-widths '${raw}'`);
        }
        logs.push(`line ${lineNo}: fixed-widths ${fixedWidths.join(',')}`);
      } else if (cmd === 'ignore-dst') {
        if (!tokens[1]) throw new Error(`script line ${lineNo}: ignore-dst requires <on|off>`);
        ignoreDstOneHour = parseScriptBoolWeb(tokens[1], 'ignore-dst', lineNo);
        logs.push(`line ${lineNo}: ignore-dst ${ignoreDstOneHour ? 'on' : 'off'}`);
      } else if (cmd === 'tz-offset') {
        const n = Number(tokens[1]);
        if (!Number.isInteger(n) || n < -24 || n > 24) {
          throw new Error(`script line ${lineNo}: tz-offset requires integer hours in -24..=24`);
        }
        timezoneOffsetHours = n;
        logs.push(`line ${lineNo}: tz-offset ${n}`);
      } else if (cmd === 'verify-copy') {
        if (!tokens[1]) throw new Error(`script line ${lineNo}: verify-copy requires <on|off>`);
        verifyAfterCopy = parseScriptBoolWeb(tokens[1], 'verify-copy', lineNo);
        logs.push(`line ${lineNo}: verify-copy ${verifyAfterCopy ? 'on' : 'off'}`);
      } else if (cmd === 'load') {
        if (tokens.length < 3) {
          throw new Error(`script line ${lineNo}: load expects <left> <right>`);
        }
        leftPath = tokens[1];
        rightPath = tokens.length >= 4 ? tokens[3] : tokens[2];
        lastSyncPlan = null;
        lastSyncReport = null;
        logs.push(`line ${lineNo}: load ${leftPath} <-> ${rightPath}`);
      } else if (cmd === 'sync') {
        if (!leftPath || !rightPath) throw new Error(`script line ${lineNo}: sync called before load`);
        const preset = parseSyncPresetWeb(tokens[1] || 'update-lr');
        const stepDry =
          dryRun || tokens.slice(2).some((t) => t.toLowerCase() === 'dry-run' || t === '--dry-run');
        const folderOpts: FolderCompareOptions = {
          criteria,
          timestampToleranceSecs: 2,
          includeMasks,
          excludeMasks,
          ignoreEmptyDirs: false,
          followSymlinks: false,
          textRules,
          ignoreDstOneHour,
          timezoneOffsetHours,
        };
        const plan = await web.planFolderSyncWeb(leftPath, rightPath, preset, folderOpts);
        lastSyncPlan = plan;
        if (stepDry) {
          lastSyncReport = null;
          const actionable = plan.items.filter((it) => it.enabled).length;
          if (actionable > 0 || plan.conflictCount > 0) allIdentical = false;
          logs.push(`line ${lineNo}: [sync dry-run] ${actionable} planned action(s)`);
        } else {
          const exec = await web.executeFolderSyncWeb(leftPath, rightPath, plan.items, {
            useTrash: true,
          });
          lastSyncReport = exec;
          if (plan.conflictCount > 0) allIdentical = false;
          logs.push(
            `line ${lineNo}: [sync] copied ${exec.copiedFiles}, deleted ${exec.deletedItems}, skipped ${exec.skippedItems}`,
          );
          if (exec.errors.length > 0) throw new Error(exec.errors.join('; '));
        }
        executedSteps++;
      } else if (cmd === 'sync-report') {
        const outPath = tokens[1];
        if (!outPath) throw new Error(`script line ${lineNo}: sync-report requires <out.html>`);
        if (!leftPath || !rightPath) {
          throw new Error(`script line ${lineNo}: sync-report called before load`);
        }
        const plan =
          lastSyncPlan ??
          (await web.planFolderSyncWeb(leftPath, rightPath, 'updateLeftToRight', {
            criteria,
            timestampToleranceSecs: 2,
            includeMasks,
            excludeMasks,
            ignoreEmptyDirs: false,
            followSymlinks: false,
            textRules,
            ignoreDstOneHour,
            timezoneOffsetHours,
          }));
        const html = web.exportSyncPlanHtmlWeb(plan, lastSyncReport, localeTag());
        await web.saveTextFileWeb(outPath, html, 'UTF-8', 'LF', false);
        executedSteps++;
        logs.push(`line ${lineNo}: [sync-report] ${plan.items.length} item(s) -> ${outPath}`);
      } else if (cmd === 'redline-report') {
        const outPath = tokens[1];
        if (!outPath) throw new Error(`script line ${lineNo}: redline-report requires <out.html>`);
        if (!leftPath || !rightPath) {
          throw new Error(`script line ${lineNo}: redline-report called before load`);
        }
        const [ld, rd] = await Promise.all([
          web.readTextFileWeb(leftPath),
          web.readTextFileWeb(rightPath),
        ]);
        const diff = web.diffTextsWeb(ld.content, rd.content, textRules);
        if (diff.stats.changedLines + diff.stats.leftOnlyLines + diff.stats.rightOnlyLines > 0) {
          allIdentical = false;
        }
        const html = web.exportDocumentRedlineHtmlWeb(leftPath, rightPath, diff, localeTag());
        await web.saveTextFileWeb(outPath, html, 'UTF-8', 'LF', false);
        executedSteps++;
        logs.push(`line ${lineNo}: [redline-report] ${diff.stats.totalHunks} hunk(s) -> ${outPath}`);
      } else if (cmd === 'table-report') {
        const outPath = tokens[1];
        if (!outPath) {
          throw new Error(`script line ${lineNo}: table-report requires <out.html|out.csv>`);
        }
        if (!leftPath || !rightPath) {
          throw new Error(`script line ${lineNo}: table-report called before load`);
        }
        const res = await web.compareTableFilesWeb(leftPath, rightPath, {
          hasHeader: true,
          keyColumns: [],
          ignoreCase: textRules.ignoreCase,
          ignoreWhitespace: textRules.whitespace !== 'exact',
          fixedWidths: fixedWidths.length > 0 ? fixedWidths : undefined,
        });
        if (res.stats.diffRows + res.stats.leftOnlyRows + res.stats.rightOnlyRows > 0) {
          allIdentical = false;
        }
        const body = outPath.toLowerCase().endsWith('.csv')
          ? serializeCsvTableWeb(
              ['status', ...res.headers],
              res.rows.map((r) => [r.status, ...r.cells.map((c) => c.right ?? c.left ?? '')]),
              ',',
            )
          : web.exportTableDiffHtmlWeb(res, leftPath, rightPath, true);
        await web.saveTextFileWeb(outPath, body, 'UTF-8', 'LF', false);
        executedSteps++;
        logs.push(`line ${lineNo}: [table-report] ${res.stats.totalRows} row(s) -> ${outPath}`);
      } else if (cmd === 'log') {
        logs.push(`line ${lineNo}: log ${tokens[1] || ''}`);
      } else {
        throw new Error(`script line ${lineNo}: unknown or desktop-only script directive '${cmd}'`);
      }
    } catch (err) {
      errors.push(err instanceof Error ? err.message : String(err));
      break;
    }
  }

  const ok = errors.length === 0;
  return {
    ok,
    exitCode: !ok ? 2 : allIdentical ? 0 : 1,
    executedSteps,
    logs,
    errors,
  };
}

function serializeCsvTableWeb(headers: string[], rows: string[][], delim: string): string {
  const escCell = (cell: string): string => {
    const s = String(cell ?? '');
    if (s.includes('"') || s.includes(delim) || s.includes('\n') || s.includes('\r')) {
      return `"${s.replace(/"/g, '""')}"`;
    }
    return s;
  };
  const out: string[] = [];
  if (headers.length > 0) {
    out.push(headers.map(escCell).join(delim));
  }
  for (const row of rows) {
    out.push(row.map(escCell).join(delim));
  }
  return out.join('\n') + (out.length > 0 ? '\n' : '');
}

async function loadTableMatrixForMergeWeb(
  path: string,
  requestedSheet: string | null | undefined,
  options: TableCompareOptions,
  web: WebEngineModule,
): Promise<{ headers: string[]; rows: string[][]; sheets: string[]; activeSheet: string | null }> {
  const gridToTable = (all: string[][], hasHeader: boolean) => {
    if (all.length === 0) return { headers: [] as string[], rows: [] as string[][] };
    if (hasHeader) return { headers: all[0], rows: all.slice(1) };
    let cols = 0;
    for (const r of all) if (r.length > cols) cols = r.length;
    return { headers: Array.from({ length: cols }, (_, i) => `Col ${i + 1}`), rows: all };
  };

  if (web.isSqlitePathWeb(path)) {
    const bytes = await web.readRawBytesWeb(path);
    const parsed = web.parseSqlite3SheetWeb(bytes, requestedSheet);
    return {
      headers: parsed.headers,
      rows: parsed.rows,
      sheets: parsed.sheetNames,
      activeSheet: parsed.activeSheet,
    };
  }
  const zipXlsx = await import('./zipXlsxWeb');
  if (zipXlsx.isXlsxPath(path)) {
    const bytes = await web.readRawBytesWeb(path);
    const parsed = await zipXlsx.parseXlsxSheet(bytes, requestedSheet);
    const { headers, rows } = gridToTable(parsed.rows, options.hasHeader);
    return {
      headers,
      rows,
      sheets: parsed.sheetNames,
      activeSheet: parsed.activeSheet,
    };
  }
  if (web.isOdsPath(path)) {
    const bytes = await web.readRawBytesWeb(path);
    const parsed = await web.parseOdsSheet(bytes, requestedSheet);
    const { headers, rows } = gridToTable(parsed.rows, options.hasHeader);
    return {
      headers,
      rows,
      sheets: parsed.sheetNames,
      activeSheet: parsed.activeSheet,
    };
  }
  try {
    const raw = await web.readRawBytesWeb(path);
    if (web.isSqlite3Bytes(raw)) {
      const parsed = web.parseSqlite3SheetWeb(raw, requestedSheet);
      return {
        headers: parsed.headers,
        rows: parsed.rows,
        sheets: parsed.sheetNames,
        activeSheet: parsed.activeSheet,
      };
    }
  } catch {
    // fall through to text reader
  }
  const doc = await web.readTextFileWeb(path);
  const lower = path.toLowerCase();
  if (options.fixedWidths && options.fixedWidths.length > 0 && !lower.endsWith('.json') && !web.isJsonlPathWeb(lower)) {
    const parsed = web.parseFixedWidthTableWeb(doc.content, options.fixedWidths, options.hasHeader);
    return { headers: parsed.headers, rows: parsed.rows, sheets: [], activeSheet: null };
  }
  if (web.isJsonlPathWeb(lower)) {
    const parsed = web.parseJsonlTableWeb(doc.content);
    return { headers: parsed.headers, rows: parsed.rows, sheets: [], activeSheet: null };
  }
  if (web.isMarkdownTablePathWeb(lower)) {
    const tables = web.parseMarkdownTablesWeb(doc.content);
    if (tables.length === 0) return { headers: [], rows: [], sheets: [], activeSheet: null };
    const wanted = (requestedSheet ?? '').trim().toLowerCase();
    const chosen =
      (wanted ? tables.find((tbl) => tbl.name.toLowerCase() === wanted) : undefined) ?? tables[0];
    return {
      headers: chosen.headers,
      rows: chosen.rows,
      sheets: tables.map((tbl) => tbl.name),
      activeSheet: chosen.name,
    };
  }
  if (web.isHtmlTablePathWeb(lower)) {
    const parsed = web.parseHtmlTablesWeb(doc.content, requestedSheet);
    const { headers, rows } = gridToTable(parsed.rows, options.hasHeader);
    return {
      headers,
      rows,
      sheets: parsed.sheetNames,
      activeSheet: parsed.activeSheet || null,
    };
  }
  if (lower.endsWith('.json')) {
    const cmp = web.compareTableTextsWeb(doc.content, doc.content, 'json', options);
    return {
      headers: cmp.headers,
      rows: cmp.rows.map((r) => r.cells.map((c) => c.left ?? '')),
      sheets: [],
      activeSheet: null,
    };
  }
  const cmp = web.compareTableTextsWeb(
    doc.content,
    doc.content,
    lower.endsWith('.tsv') ? 'tsv' : 'csv',
    { ...options, sortBeforeCompare: false },
  );
  return {
    headers: cmp.headers,
    rows: cmp.rows.map((r) => r.cells.map((c) => c.left ?? '')),
    sheets: [],
    activeSheet: null,
  };
}

export async function mergeTablesThreeWay(
  basePath: string,
  leftPath: string,
  rightPath: string,
  options: TableCompareOptions,
  archivePassword?: string | null,
): Promise<TableMergeResult> {
  if (isTauriRuntime()) {
    return invoke<TableMergeResult>('merge_tables_three_way_cmd', {
      basePath,
      leftPath,
      rightPath,
      options,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  const baseSheet = options.leftSheet ?? null;
  const leftSheet = options.leftSheet ?? null;
  const rightSheet = options.rightSheet ?? options.leftSheet ?? null;
  const [baseTbl, leftTbl, rightTbl] = await Promise.all([
    loadTableMatrixForMergeWeb(basePath, baseSheet, options, web),
    loadTableMatrixForMergeWeb(leftPath, leftSheet, options, web),
    loadTableMatrixForMergeWeb(rightPath, rightSheet, options, web),
  ]);
  const raw = web.mergeTablesThreeWayWeb(
    { headers: baseTbl.headers, rows: baseTbl.rows },
    { headers: leftTbl.headers, rows: leftTbl.rows },
    { headers: rightTbl.headers, rows: rightTbl.rows },
    {
      keyColumns: options.keyColumns,
      ignoreCase: options.ignoreCase,
      ignoreWhitespace: options.ignoreWhitespace,
      numericTolerance: options.numericTolerance ?? null,
      ignoredColumns: options.ignoredColumns,
      alignByHeader: options.alignByHeader,
    },
  );
  const rows: TableMergeRow[] = raw.rows.map((r) => {
    const includeInOutput = r.kind !== 'deletedLeft' && r.kind !== 'deletedRight';
    const cells: TableMergeCell[] = r.cells.map((c) => ({
      base: c.base,
      left: c.left,
      right: c.right,
      merged: c.merged ?? '',
      status: c.status,
      conflict: c.conflict,
    }));
    const conflictCount = cells.filter((c) => c.conflict).length;
    return {
      rowIndex: r.rowIndex,
      baseRowNo: r.baseRowNo,
      leftRowNo: r.leftRowNo,
      rightRowNo: r.rightRowNo,
      keyLabel: r.keyLabel,
      kind: r.kind,
      conflictCount,
      includeInOutput,
      cells,
    };
  });
  const mergedRows = rows
    .filter((r) => r.includeInOutput)
    .map((r) => r.cells.map((c) => c.merged));
  const summary: TableMergeSummary = {
    totalRows: raw.summary.totalRows,
    equalRows: raw.summary.equalRows,
    autoLeftRows: raw.summary.autoLeftRows,
    autoRightRows: raw.summary.autoRightRows,
    autoBothSameRows: raw.summary.autoBothSameRows,
    addedLeftRows: raw.summary.addedLeftRows,
    addedRightRows: raw.summary.addedRightRows,
    deletedLeftRows: raw.summary.deletedLeftRows,
    deletedRightRows: raw.summary.deletedRightRows,
    conflictRows: raw.summary.conflictRows,
    conflictCells: raw.summary.conflictCells,
    outputRows: mergedRows.length,
  };
  return {
    headers: raw.headers,
    rows,
    mergedRows,
    summary,
    baseSheets: baseTbl.sheets,
    leftSheets: leftTbl.sheets,
    rightSheets: rightTbl.sheets,
    activeBaseSheet: baseTbl.activeSheet,
    activeLeftSheet: leftTbl.activeSheet,
    activeRightSheet: rightTbl.activeSheet,
  };
}

export async function exportMergedTable(
  outputPath: string,
  headers: string[],
  rows: string[][],
  sheetName?: string | null,
): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>('export_merged_table_cmd', {
      outputPath,
      headers,
      rows,
      sheetName: sheetName ?? null,
    });
  }
  const lower = outputPath.trim().toLowerCase();
  if (lower.endsWith('.xlsx')) {
    throw new Error(
      trIpc(
        '将合并表格导出为 .xlsx 工作簿仅在桌面客户端中提供，请改选 .csv / .tsv / .json',
        'Exporting merged tables to .xlsx requires the desktop client; choose .csv, .tsv, or .json instead',
      ),
    );
  }
  const web = await loadWebEngine();
  let serialized: string;
  let mime = 'text/csv';
  if (lower.endsWith('.json')) {
    serialized = web.serializeJsonTableWeb(headers, rows, 'objects');
    mime = 'application/json';
  } else if (lower.endsWith('.tsv')) {
    serialized = serializeCsvTableWeb(headers, rows, '\t');
    mime = 'text/tab-separated-values';
  } else {
    serialized = serializeCsvTableWeb(headers, rows, ',');
  }
  const cleanOut = outputPath.trim();
  if (cleanOut.startsWith('demo://') || cleanOut.includes('/') || cleanOut.includes('\\')) {
    await web.saveTextFileWeb(cleanOut, serialized, 'UTF-8', 'LF', false);
  } else {
    await web.downloadOrSaveReportWeb(cleanOut || 'merged.csv', serialized, mime);
  }
  return rows.length;
}

export async function exportImageDiffHtml(
  result: ImageCompareResult,
  metadata?: ImageMetadataCompare | null,
  locale?: string | null,
): Promise<string> {
  const effectiveLocale = locale ?? localeTag();
  if (isTauriRuntime()) {
    return invoke<string>('export_image_diff_html_cmd', {
      result,
      metadata: metadata ?? null,
      locale: effectiveLocale,
    });
  }
  const web = await loadWebEngine();
  return web.exportImageDiffHtmlWeb(result, metadata ?? null, effectiveLocale);
}

export async function computeHexChecksums(
  path: string,
  startOffset = 0,
  length?: number | null,
  archivePassword?: string | null,
): Promise<HexChecksumReport> {
  if (isTauriRuntime()) {
    return invoke<HexChecksumReport>('compute_hex_checksums_cmd', {
      path,
      startOffset,
      length: length ?? null,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  const bytes = await web.readAnyBytesWeb(path);
  return web.computeHexChecksumsWeb(bytes, startOffset, length ?? null, path);
}

export async function computeHexEntropyProfile(
  leftPath: string,
  rightPath: string,
  numBins?: number | null,
  archivePassword?: string | null,
): Promise<HexEntropyProfile> {
  if (isTauriRuntime()) {
    return invoke<HexEntropyProfile>('compute_hex_entropy_cmd', {
      leftPath,
      rightPath,
      numBins: numBins ?? null,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  const [leftBytes, rightBytes] = await Promise.all([
    web.readAnyBytesWeb(leftPath),
    web.readAnyBytesWeb(rightPath),
  ]);
  return web.computeHexEntropyProfileWeb(leftBytes, rightBytes, numBins ?? 64);
}

export async function extractAndCompareHexStrings(
  leftPath: string,
  rightPath: string,
  minLen?: number | null,
  includeUtf16le?: boolean | null,
  maxItems?: number | null,
  archivePassword?: string | null,
): Promise<HexStringsCompareResult> {
  if (isTauriRuntime()) {
    return invoke<HexStringsCompareResult>('extract_hex_strings_cmd', {
      leftPath,
      rightPath,
      minLen: minLen ?? null,
      includeUtf16le: includeUtf16le ?? null,
      maxItems: maxItems ?? null,
      archivePassword: archivePassword ?? null,
    });
  }
  const web = await loadWebEngine();
  const [leftBytes, rightBytes] = await Promise.all([
    web.readAnyBytesWeb(leftPath),
    web.readAnyBytesWeb(rightPath),
  ]);
  return web.extractAndCompareStringsWeb(
    leftBytes,
    rightBytes,
    minLen ?? 4,
    includeUtf16le ?? true,
    maxItems ?? 2000,
  );
}

// Complete standard IBM EBCDIC CP037 (USA/Canada) 256-byte lookup table
const IPC_EBCDIC_CP037_TABLE: readonly string[] = [
  '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.',
  '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.',
  '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.',
  '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.', '.',
  ' ', '\u00A0', 'â', 'ä', 'à', 'á', 'ã', 'å', 'ç', 'ñ', '¢', '.', '<', '(', '+', '|',
  '&', 'é', 'ê', 'ë', 'è', 'í', 'î', 'ï', 'ì', 'ß', '!', '$', '*', ')', ';', '¬',
  '-', '/', 'Â', 'Ä', 'À', 'Á', 'Ã', 'Å', 'Ç', 'Ñ', '¦', ',', '%', '_', '>', '?',
  'ø', 'É', 'Ê', 'Ë', 'È', 'Í', 'Î', 'Ï', 'Ì', '`', ':', '#', '@', "'", '=', '"',
  'Ø', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', '«', '»', 'ð', 'ý', 'þ', '±',
  '°', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 'ª', 'º', 'æ', '¸', 'Æ', '¤',
  'µ', '~', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', '¡', '¿', 'Ð', 'Ý', 'Þ', '®',
  '^', '£', '¥', '·', '©', '§', '¶', '¼', '½', '¾', '[', ']', '¯', '¨', '´', '×',
  '{', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', '\u00AD', 'ô', 'ö', 'ò', 'ó', 'õ',
  '}', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 'Q', 'R', '¹', 'û', 'ü', 'ù', 'ú', 'ÿ',
  '\\', '÷', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', '²', 'Ô', 'Ö', 'Ò', 'Ó', 'Õ',
  '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '³', 'Û', 'Ü', 'Ù', 'Ú', '.',
];

/**
 * Decodes raw binary bytes synchronously as ASCII, UTF-8, UTF-16LE, GBK/GB18030, or
 * IBM EBCDIC CP037 (matching the offline engine byte-for-byte with zero IPC overhead).
 */
export function decodeHexBytesAsText(
  bytes: Uint8Array | number[],
  encoding: HexTextEncoding,
): string {
  const buf = bytes instanceof Uint8Array ? bytes : Uint8Array.from(bytes);
  if (buf.length === 0) return '';
  if (encoding === 'ascii') {
    let out = '';
    for (let i = 0; i < buf.length; i++) {
      const b = buf[i];
      out += b >= 0x20 && b <= 0x7e ? String.fromCharCode(b) : '.';
    }
    return out;
  }
  if (encoding === 'ebcdic') {
    let out = '';
    for (let i = 0; i < buf.length; i++) {
      out += IPC_EBCDIC_CP037_TABLE[buf[i]] ?? '.';
    }
    return out;
  }
  if (encoding === 'utf16le') {
    const evenLen = buf.length & ~1;
    if (evenLen === 0) return '';
    try {
      return new TextDecoder('utf-16le', { fatal: false }).decode(buf.subarray(0, evenLen));
    } catch {
      let out = '';
      for (let i = 0; i + 1 < evenLen; i += 2) {
        out += String.fromCharCode(buf[i] | (buf[i + 1] << 8));
      }
      return out;
    }
  }
  if (encoding === 'gbk') {
    for (const label of ['gbk', 'gb18030']) {
      try {
        return new TextDecoder(label, { fatal: false }).decode(buf);
      } catch {
        // try next label
      }
    }
  }
  return new TextDecoder('utf-8', { fatal: false }).decode(buf);
}

// ============================================================================
// ClearDiff v1.12.0 APIs: DOCX Redline, Review Comment Reports, Office Visual
// Diff, Large Text Stream Replace & 3-Way Window, Realtime Auto-Sync Watch,
// Checksum Manifests, Win11 Modern Menu, SQLite Schema DDL Diff, Table Filter
// & Group-By Pivot, 3-Way Image Composite, Audio Waveform Compare, Hex 3-Way
// / IPS-BPS Patch / Custom Struct Template / Disassembler, Git Advanced &
// Online PR Diff, SVN Deep Workbench, Detached Session Tear-Off Windows
// ============================================================================

function defaultTextDiffOptionsIpc(): TextDiffOptions {
  return {
    ignoreCase: false,
    whitespace: 'exact',
    ignoreBlankLines: false,
    ignoreLineEndings: true,
    ignoreComments: false,
    unimportantRegexes: [],
    algorithm: 'myers',
    computeInline: true,
  };
}

function defaultFolderCompareOptionsIpc(): FolderCompareOptions {
  return {
    criteria: 'timestampSize',
    timestampToleranceSecs: 2,
    includeMasks: [],
    excludeMasks: [],
    ignoreEmptyDirs: false,
    followSymlinks: false,
    textRules: defaultTextDiffOptionsIpc(),
  };
}

export async function exportDocxRedline(
  outputPath: string,
  title: string,
  author: string,
  leftText: string,
  rightText: string,
  options?: TextDiffOptions | null,
  comments?: DiffReviewComment[] | null,
): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>('export_docx_redline_cmd', {
      outputPath,
      title,
      author,
      leftText,
      rightText,
      options: options ?? null,
      comments: comments ?? null,
    });
  }
  throw new Error(
    trIpc(
      '导出 Word (.docx) 修订红线文档仅在桌面客户端中提供，离线工作台可改用红线 HTML 报告导出',
      'Exporting Word (.docx) track-changes redline documents requires the desktop client; use HTML redline report export here',
    ),
  );
}

export async function exportTextDiffHtmlWithComments(
  leftTitle: string,
  rightTitle: string,
  leftText: string,
  rightText: string,
  options?: TextDiffOptions | null,
  comments?: DiffReviewComment[] | null,
  locale?: string | null,
): Promise<string> {
  const effectiveLocale = locale ?? localeTag();
  if (isTauriRuntime()) {
    return invoke<string>('export_text_diff_html_with_comments_cmd', {
      leftTitle,
      rightTitle,
      leftText,
      rightText,
      options: options ?? null,
      comments: comments ?? null,
      locale: effectiveLocale,
    });
  }
  const web = await loadWebEngine();
  const diff = web.diffTextsWeb(leftText, rightText, options ?? defaultTextDiffOptionsIpc());
  return web.exportTextDiffHtmlWithCommentsWeb(
    leftTitle,
    rightTitle,
    diff,
    comments ?? [],
    effectiveLocale,
  );
}

export async function exportDocumentRedlineHtmlWithComments(
  leftTitle: string,
  rightTitle: string,
  leftText: string,
  rightText: string,
  options?: TextDiffOptions | null,
  comments?: DiffReviewComment[] | null,
  locale?: string | null,
): Promise<string> {
  const effectiveLocale = locale ?? localeTag();
  if (isTauriRuntime()) {
    return invoke<string>('export_document_redline_html_with_comments_cmd', {
      leftTitle,
      rightTitle,
      leftText,
      rightText,
      options: options ?? null,
      comments: comments ?? null,
      locale: effectiveLocale,
    });
  }
  const web = await loadWebEngine();
  const diff = web.diffTextsWeb(leftText, rightText, options ?? defaultTextDiffOptionsIpc());
  return web.exportDocumentRedlineHtmlWithCommentsWeb(
    leftTitle,
    rightTitle,
    diff,
    comments ?? [],
    effectiveLocale,
  );
}

export async function compareOfficePagesVisual(
  leftPath: string,
  rightPath: string,
  pageIndex = 0,
): Promise<OfficeVisualPageCompare> {
  if (isTauriRuntime()) {
    return invoke<OfficeVisualPageCompare>('compare_office_pages_visual_cmd', {
      leftPath,
      rightPath,
      pageIndex,
    });
  }
  throw new Error(
    trIpc(
      '文档逐页视觉渲染对比仅在桌面客户端中提供，离线工作台可直接使用正文与红线文本对比',
      'Page-by-page document visual rendering comparison requires the desktop client; use extracted text and redline compare here',
    ),
  );
}

export async function replaceInLargeText(
  path: string,
  query: string,
  replacement: string,
  caseSensitive = false,
  isRegex = false,
  maxReplacements?: number | null,
  createBak?: boolean | null,
): Promise<LargeTextReplaceReport> {
  if (isTauriRuntime()) {
    return invoke<LargeTextReplaceReport>('replace_in_large_text_cmd', {
      path,
      query,
      replacement,
      caseSensitive,
      isRegex,
      maxReplacements: maxReplacements ?? null,
      createBak: createBak ?? null,
    });
  }
  throw new Error(
    trIpc(
      '大文件流式全文查找替换仅在桌面客户端中提供',
      'Streaming full-file find and replace for huge files requires the desktop client',
    ),
  );
}

export async function readLargeTextThreeWayWindow(
  basePath: string,
  leftPath: string,
  rightPath: string,
  windowIndex: number,
  windowLines?: number | null,
): Promise<LargeTextThreeWayWindow> {
  if (isTauriRuntime()) {
    return invoke<LargeTextThreeWayWindow>('read_large_text_three_way_window_cmd', {
      basePath,
      leftPath,
      rightPath,
      windowIndex,
      windowLines: windowLines ?? null,
    });
  }
  throw new Error(
    trIpc(
      '大文件流式三向分窗对比仅在桌面客户端中提供',
      'Streaming 3-way windowed large-file comparison requires the desktop client',
    ),
  );
}

export async function startRealtimeSyncWatch(
  watchId: string,
  leftRoot: string,
  rightRoot: string,
  preset: SyncPreset,
  debounceMs?: number | null,
  syncOptions?: SyncOptions | null,
  useStatefulDb?: boolean | null,
): Promise<boolean> {
  if (isTauriRuntime()) {
    return invoke<boolean>('start_realtime_sync_watch_cmd', {
      watchId,
      leftRoot,
      rightRoot,
      preset,
      debounceMs: debounceMs ?? null,
      syncOptions: syncOptions ?? null,
      useStatefulDb: useStatefulDb ?? null,
    });
  }
  throw new Error(
    trIpc(
      '目录实时监控自动同步仅在桌面客户端中提供',
      'Real-time background folder auto-sync watch requires the desktop client',
    ),
  );
}

export async function stopRealtimeSyncWatch(watchId: string): Promise<boolean> {
  if (isTauriRuntime()) {
    return invoke<boolean>('stop_realtime_sync_watch_cmd', { watchId });
  }
  return false;
}

export async function onRealtimeSyncEvent(
  listener: (payload: RealtimeSyncEventPayload) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const { listen } = await import('@tauri-apps/api/event');
  return listen<RealtimeSyncEventPayload>('cleardiff://realtime-sync-event', (event) => {
    if (event.payload) {
      listener(event.payload);
    }
  });
}

export async function generateChecksumManifest(
  root: string,
  algorithm: ChecksumManifestAlgorithm = 'sha256',
  maxFiles?: number | null,
): Promise<ChecksumManifestResult> {
  if (isTauriRuntime()) {
    return invoke<ChecksumManifestResult>('generate_checksum_manifest_cmd', {
      root,
      algorithm,
      maxFiles: maxFiles ?? null,
    });
  }
  const web = await loadWebEngine();
  const cmp = await web.compareFoldersWeb(root, root, defaultFolderCompareOptionsIpc());
  const limit = maxFiles && maxFiles > 0 ? maxFiles : 50_000;
  const files = cmp.entries.filter((e) => !e.isDir && e.left);
  const collected: Array<{ relPath: string; bytes: Uint8Array }> = [];
  for (let i = 0; i < files.length && collected.length < limit + 1; i++) {
    const entry = files[i];
    if (!entry.left) continue;
    const bytes = await web.readAnyBytesWeb(entry.left.fullPath);
    collected.push({ relPath: entry.relPath, bytes });
  }
  return web.generateChecksumManifestWeb(collected, algorithm, {
    root,
    maxFiles: maxFiles ?? undefined,
  });
}

export async function verifyChecksumManifest(
  root: string,
  manifestText: string,
): Promise<ChecksumVerifyReport> {
  if (isTauriRuntime()) {
    return invoke<ChecksumVerifyReport>('verify_checksum_manifest_cmd', {
      root,
      manifestText,
    });
  }
  const web = await loadWebEngine();
  const cmp = await web.compareFoldersWeb(root, root, defaultFolderCompareOptionsIpc());
  const collected: Array<{ relPath: string; bytes: Uint8Array }> = [];
  for (const entry of cmp.entries) {
    if (entry.isDir || !entry.left) continue;
    try {
      const bytes = await web.readAnyBytesWeb(entry.left.fullPath);
      collected.push({ relPath: entry.relPath, bytes });
    } catch {
      // skip unreadable entries; verifier reports them if listed in manifest
    }
  }
  return web.verifyChecksumManifestWeb(collected, manifestText, { root });
}

export async function exportWin11ModernMenu(targetDir: string): Promise<string[]> {
  if (isTauriRuntime()) {
    return invoke<string[]>('export_win11_modern_menu_cmd', { targetDir });
  }
  throw new Error(
    trIpc(
      '导出 Windows 11 新版右键菜单配置包仅在桌面客户端中提供',
      'Exporting Windows 11 modern context menu packages requires the desktop client',
    ),
  );
}

export async function compareSqliteSchemas(
  leftPath: string,
  rightPath: string,
): Promise<SqliteSchemaDiffResult> {
  if (isTauriRuntime()) {
    return invoke<SqliteSchemaDiffResult>('compare_sqlite_schemas_cmd', {
      leftPath,
      rightPath,
    });
  }
  const web = await loadWebEngine();
  const [leftBytes, rightBytes] = await Promise.all([
    web.readAnyBytesWeb(leftPath),
    web.readAnyBytesWeb(rightPath),
  ]);
  return web.compareSqliteSchemasWeb(leftBytes, rightBytes, leftPath, rightPath);
}

/**
 * Evaluates a safe zero-eval table filter expression synchronously against a single row
 * with zero IPC round-trip (used for instant interactive table filtering).
 */
export function evaluateTableFilterSync(
  expr: string,
  headers: string[],
  row: string[],
): boolean {
  return evaluateTableFilterExprWeb(expr, headers, row);
}

export async function evaluateTableFilter(
  expr: string,
  headers: string[],
  rows: string[][],
): Promise<number[]> {
  if (isTauriRuntime()) {
    return invoke<number[]>('evaluate_table_filter_cmd', { expr, headers, rows });
  }
  const web = await loadWebEngine();
  const compiled = web.compileTableFilterExprWeb(expr);
  const matched: number[] = [];
  for (let i = 0; i < rows.length; i++) {
    if (compiled.evaluate(headers, rows[i])) {
      matched.push(i);
    }
  }
  return matched;
}

export async function computeTableGroupBy(
  result: TableCompareResult,
  groupCol: number,
  valueCol?: number | null,
): Promise<TableGroupByResult> {
  if (isTauriRuntime()) {
    return invoke<TableGroupByResult>('compute_table_group_by_cmd', {
      result,
      groupCol,
      valueCol: valueCol ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.computeTableGroupByWeb(result, groupCol, valueCol ?? null);
}

export async function composeThreeWayImageMerge(
  basePath: string,
  leftPath: string,
  rightPath: string,
  defaultSource: 'base' | 'left' | 'right',
  regions: ImageCompositeRegion[],
  outputPath: string,
): Promise<ImageMetaDto> {
  if (isTauriRuntime()) {
    return invoke<ImageMetaDto>('compose_three_way_image_merge_cmd', {
      basePath,
      leftPath,
      rightPath,
      defaultSource,
      regions,
      outputPath,
    });
  }
  throw new Error(
    trIpc(
      '三向图像区域合成导出仅在桌面客户端中提供',
      '3-way image region composite export requires the desktop client',
    ),
  );
}

export async function compareAudioWaveforms(
  leftPath: string,
  rightPath: string,
  numBins?: number | null,
): Promise<AudioWaveformCompareResult> {
  if (isTauriRuntime()) {
    return invoke<AudioWaveformCompareResult>('compare_audio_waveforms_cmd', {
      leftPath,
      rightPath,
      numBins: numBins ?? null,
    });
  }
  const web = await loadWebEngine();
  const [leftBytes, rightBytes] = await Promise.all([
    web.readAnyBytesWeb(leftPath),
    web.readAnyBytesWeb(rightPath),
  ]);
  return web.compareAudioWaveformsWeb(
    leftBytes,
    rightBytes,
    leftPath,
    rightPath,
    numBins ?? 160,
  );
}

export async function readHexThreeWayPage(
  basePath: string,
  leftPath: string,
  rightPath: string,
  offset: number,
  pageSize?: number | null,
): Promise<HexThreeWayPage> {
  if (isTauriRuntime()) {
    return invoke<HexThreeWayPage>('read_hex_three_way_page_cmd', {
      basePath,
      leftPath,
      rightPath,
      offset,
      pageSize: pageSize ?? null,
    });
  }
  const web = await loadWebEngine();
  const [baseBytes, leftBytes, rightBytes] = await Promise.all([
    web.readAnyBytesWeb(basePath),
    web.readAnyBytesWeb(leftPath),
    web.readAnyBytesWeb(rightPath),
  ]);
  return web.compareHexThreeWayWeb(
    baseBytes,
    leftBytes,
    rightBytes,
    offset,
    pageSize ?? 4096,
  );
}

export async function mergeHexThreeWay(
  basePath: string,
  leftPath: string,
  rightPath: string,
  outputPath: string,
  conflictPolicy: 'left' | 'right' | 'base' = 'left',
  manualOverrides: HexBytePatch[] = [],
): Promise<HexThreeWayMergeReport> {
  if (isTauriRuntime()) {
    return invoke<HexThreeWayMergeReport>('merge_hex_three_way_cmd', {
      basePath,
      leftPath,
      rightPath,
      outputPath,
      conflictPolicy,
      manualOverrides,
    });
  }
  const web = await loadWebEngine();
  const [baseBytes, leftBytes, rightBytes] = await Promise.all([
    web.readAnyBytesWeb(basePath),
    web.readAnyBytesWeb(leftPath),
    web.readAnyBytesWeb(rightPath),
  ]);
  const merged = web.mergeHexThreeWayBytesWeb(
    baseBytes,
    leftBytes,
    rightBytes,
    conflictPolicy,
    manualOverrides,
  );
  const savedPath = await web.writeRawBytesWeb(outputPath, merged.mergedBytes);
  return {
    outputPath: savedPath,
    outputSize: merged.outputSize,
    equalBytes: merged.equalBytes,
    autoLeftBytes: merged.autoLeftBytes,
    autoRightBytes: merged.autoRightBytes,
    conflictBytes: merged.conflictBytes,
    sha256: merged.sha256,
  };
}

export async function exportBinaryPatch(
  sourcePath: string,
  targetPath: string,
  patchPath: string,
  format: BinaryPatchFormat = 'bps',
): Promise<BinaryPatchReport> {
  if (isTauriRuntime()) {
    return invoke<BinaryPatchReport>('export_binary_patch_cmd', {
      sourcePath,
      targetPath,
      patchPath,
      format,
    });
  }
  const web = await loadWebEngine();
  const [sourceBytes, targetBytes] = await Promise.all([
    web.readAnyBytesWeb(sourcePath),
    web.readAnyBytesWeb(targetPath),
  ]);
  const exported = web.exportBinaryPatchWeb(sourceBytes, targetBytes, format);
  const savedPath = await web.writeRawBytesWeb(patchPath, exported.patchBytes);
  return {
    format: exported.format,
    patchPath: savedPath,
    sourceSize: exported.sourceSize,
    targetSize: exported.targetSize,
    patchSize: exported.patchSize,
    hunkCount: exported.hunkCount,
    sourceCrc32: exported.sourceCrc32,
    targetCrc32: exported.targetCrc32,
    patchCrc32: exported.patchCrc32,
    patchSha256: exported.patchSha256,
  };
}

export async function applyBinaryPatch(
  sourcePath: string,
  patchPath: string,
  outputPath: string,
): Promise<BinaryPatchApplyReport> {
  if (isTauriRuntime()) {
    return invoke<BinaryPatchApplyReport>('apply_binary_patch_cmd', {
      sourcePath,
      patchPath,
      outputPath,
    });
  }
  const web = await loadWebEngine();
  const [sourceBytes, patchBytes] = await Promise.all([
    web.readAnyBytesWeb(sourcePath),
    web.readAnyBytesWeb(patchPath),
  ]);
  const applied = web.applyBinaryPatchWeb(sourceBytes, patchBytes);
  const savedPath = await web.writeRawBytesWeb(outputPath, applied.outputBytes);
  return {
    format: applied.format,
    outputPath: savedPath,
    sourceSize: applied.sourceSize,
    outputSize: applied.outputSize,
    appliedHunks: applied.appliedHunks,
    crcVerified: applied.crcVerified,
    outputCrc32: applied.outputCrc32,
    outputSha256: applied.outputSha256,
  };
}

export async function parseBinaryCustomTemplate(
  path: string,
  templateJson: string,
): Promise<BinaryStructureReport> {
  if (isTauriRuntime()) {
    return invoke<BinaryStructureReport>('parse_binary_custom_template_cmd', {
      path,
      templateJson,
    });
  }
  const web = await loadWebEngine();
  const bytes = await web.readAnyBytesWeb(path);
  return web.parseBinaryCustomTemplateWeb(bytes, templateJson);
}

export async function disassembleHexSlice(
  bytes: Uint8Array | number[],
  arch: DisasmArch,
  baseOffset = 0,
  maxInsns?: number | null,
): Promise<DisasmInstruction[]> {
  if (isTauriRuntime()) {
    return invoke<DisasmInstruction[]>('disassemble_hex_slice_cmd', {
      bytes: bytes instanceof Uint8Array ? Array.from(bytes) : bytes,
      arch,
      baseOffset,
      maxInsns: maxInsns ?? null,
    });
  }
  const web = await loadWebEngine();
  const buf = bytes instanceof Uint8Array ? bytes : Uint8Array.from(bytes);
  return web.disassembleHexSliceWeb(buf, arch, baseOffset, maxInsns ?? 256);
}

export async function gitCommitAmend(
  repoPath: string,
  message?: string | null,
  noEdit = false,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_commit_amend_cmd', {
      repoPath,
      message: message ?? null,
      noEdit,
    });
  }
  throw new Error(
    trIpc(
      '修正最近一次 Git 提交仅在桌面客户端中提供',
      'Amending the latest Git commit requires the desktop client',
    ),
  );
}

export async function gitListReflog(
  repoPath: string,
  limit?: number | null,
): Promise<GitReflogEntry[]> {
  if (isTauriRuntime()) {
    return invoke<GitReflogEntry[]>('git_list_reflog_cmd', {
      repoPath,
      limit: limit ?? null,
    });
  }
  throw new Error(
    trIpc(
      '查看 Git 引用历史 (Reflog) 仅在桌面客户端中提供',
      'Viewing Git reflog history requires the desktop client',
    ),
  );
}

export async function gitListWorktrees(repoPath: string): Promise<GitWorktreeEntry[]> {
  if (isTauriRuntime()) {
    return invoke<GitWorktreeEntry[]>('git_list_worktrees_cmd', { repoPath });
  }
  throw new Error(
    trIpc(
      '查看 Git 多工作树列表仅在桌面客户端中提供',
      'Listing Git worktrees requires the desktop client',
    ),
  );
}

export async function gitRebaseTodoPreview(
  repoPath: string,
  ontoRef: string,
): Promise<GitRebaseStep[]> {
  if (isTauriRuntime()) {
    return invoke<GitRebaseStep[]>('git_rebase_todo_preview_cmd', {
      repoPath,
      ontoRef,
    });
  }
  throw new Error(
    trIpc(
      '交互式变基步骤预览仅在桌面客户端中提供',
      'Interactive rebase preview requires the desktop client',
    ),
  );
}

export async function gitRunInteractiveRebase(
  repoPath: string,
  ontoRef: string,
  steps: GitRebaseStep[],
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_run_interactive_rebase_cmd', {
      repoPath,
      ontoRef,
      steps,
    });
  }
  throw new Error(
    trIpc(
      '执行交互式变基仅在桌面客户端中提供',
      'Running interactive rebase requires the desktop client',
    ),
  );
}

export async function gitAbortRebase(repoPath: string): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_abort_rebase_cmd', { repoPath });
  }
  throw new Error(
    trIpc(
      '中止变基操作仅在桌面客户端中提供',
      'Aborting rebase requires the desktop client',
    ),
  );
}

export async function gitContinueRebase(repoPath: string): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_continue_rebase_cmd', { repoPath });
  }
  throw new Error(
    trIpc(
      '继续变基操作仅在桌面客户端中提供',
      'Continuing rebase requires the desktop client',
    ),
  );
}

export async function fetchPrDiffPatch(
  url: string,
  authToken?: string | null,
): Promise<PrDiffPatchResult> {
  if (isTauriRuntime()) {
    return invoke<PrDiffPatchResult>('fetch_pr_diff_patch_cmd', {
      url,
      authToken: authToken ?? null,
    });
  }
  throw new Error(
    trIpc(
      '拉取在线合并请求 (PR/MR) 补丁差异仅在桌面客户端中提供',
      'Fetching online Pull/Merge Request diff patches requires the desktop client',
    ),
  );
}

export async function svnLog(
  target: string,
  limit?: number | null,
): Promise<SvnLogEntry[]> {
  if (isTauriRuntime()) {
    return invoke<SvnLogEntry[]>('svn_log_cmd', {
      target,
      limit: limit ?? null,
    });
  }
  throw new Error(
    trIpc(
      'SVN 提交日志查询仅在桌面客户端中提供',
      'SVN commit log queries require the desktop client',
    ),
  );
}

export async function svnDiff(
  target: string,
  revFrom: string,
  revTo: string,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('svn_diff_cmd', { target, revFrom, revTo });
  }
  throw new Error(
    trIpc(
      'SVN 版本差异对比仅在桌面客户端中提供',
      'SVN revision diff requires the desktop client',
    ),
  );
}

export async function svnBlame(
  target: string,
  rev?: string | null,
): Promise<SvnBlameLine[]> {
  if (isTauriRuntime()) {
    return invoke<SvnBlameLine[]>('svn_blame_cmd', {
      target,
      rev: rev ?? null,
    });
  }
  throw new Error(
    trIpc(
      'SVN 逐行追溯标注仅在桌面客户端中提供',
      'SVN line-by-line blame annotations require the desktop client',
    ),
  );
}

const WEB_DETACHED_SESSION_PREFIX = 'cleardiff.detached.v1:';
const WEB_DETACHED_SESSION_TTL_MS = 300_000;
const MAX_WEB_DETACHED_SESSION_BYTES = 64 * 1024;

export async function openDetachedSessionWindow(
  sessionJson: string,
  title?: string | null,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('open_detached_session_window_cmd', {
      sessionJson,
      title: title ?? null,
    });
  }
  if (isHarmonyRuntime() || typeof window === 'undefined' || typeof window.open !== 'function') {
    throw new Error(
      trIpc(
        '分离独立对比窗口仅在桌面客户端中提供',
        'Detaching a session into an independent window requires the desktop client',
      ),
    );
  }
  const trimmed = sessionJson.trim();
  if (!trimmed) {
    throw new Error(
      trIpc('分离窗口会话内容不能为空', 'Detached session payload cannot be empty'),
    );
  }
  if (new TextEncoder().encode(sessionJson).byteLength > MAX_WEB_DETACHED_SESSION_BYTES) {
    throw new Error(
      trIpc(
        '分离窗口会话数据超过 64 KiB 上限',
        'Detached session payload exceeds 64 KiB limit',
      ),
    );
  }
  JSON.parse(trimmed);
  const token = makeUuid().replace(/-/g, '');
  const key = `${WEB_DETACHED_SESSION_PREFIX}${token}`;
  try {
    localStorage.setItem(key, JSON.stringify({ payload: sessionJson, createdAt: Date.now() }));
  } catch {
    throw new Error(
      trIpc('无法保存分离窗口会话缓存', 'Failed to store detached session payload'),
    );
  }
  const baseUrl = window.location.href.split('#')[0];
  const popup = window.open(`${baseUrl}#detached=${token}`, '_blank', 'noopener');
  if (!popup) {
    try {
      localStorage.removeItem(key);
    } catch {
      // ignore cleanup error
    }
    throw new Error(
      trIpc(
        '浏览器拦截了新窗口弹出，请允许弹窗或在桌面客户端中使用多窗口分离',
        'Browser blocked the new window; allow popups or use the desktop client for detached windows',
      ),
    );
  }
  return `detached-${token.slice(0, 12)}`;
}

export async function consumeDetachedSession(token: string): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>('consume_detached_session_cmd', { token });
  }
  const clean = token.trim();
  if (!clean || clean.length > 64 || !/^[A-Za-z0-9-]+$/.test(clean)) {
    return null;
  }
  try {
    if (typeof localStorage === 'undefined') return null;
    const key = `${WEB_DETACHED_SESSION_PREFIX}${clean}`;
    const raw = localStorage.getItem(key);
    localStorage.removeItem(key);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as { payload?: unknown; createdAt?: unknown };
    if (
      typeof parsed?.payload === 'string' &&
      typeof parsed?.createdAt === 'number' &&
      Date.now() - parsed.createdAt < WEB_DETACHED_SESSION_TTL_MS
    ) {
      return parsed.payload;
    }
  } catch {
    // ignore storage errors
  }
  return null;
}

// ============================================================================
// ClearDiff v1.13.0 IPC Dispatchers
// ============================================================================

function normalizeLiveDbConfig(config: LiveDbConfig): LiveDbConfig {
  return {
    ...config,
    password: config.password ?? '',
    schema: config.schema ?? null,
    timeoutSecs: config.timeoutSecs ?? null,
    maxRows: config.maxRows ?? null,
  };
}

export async function testLiveDbConnection(
  config: LiveDbConfig,
): Promise<LiveDbConnectionStatus> {
  if (isTauriRuntime()) {
    return invoke<LiveDbConnectionStatus>('test_live_db_connection_cmd', {
      config: normalizeLiveDbConfig(config),
    });
  }
  throw new Error(
    trIpc(
      '实时数据库连接与结构对比（PostgreSQL / MySQL）仅在桌面客户端中提供',
      'Live database connection & comparison (PostgreSQL / MySQL) requires the desktop client',
    ),
  );
}

export async function listLiveDbTables(config: LiveDbConfig): Promise<LiveDbTableInfo[]> {
  if (isTauriRuntime()) {
    return invoke<LiveDbTableInfo[]>('list_live_db_tables_cmd', {
      config: normalizeLiveDbConfig(config),
    });
  }
  throw new Error(
    trIpc(
      '实时数据库表列表查询（PostgreSQL / MySQL）仅在桌面客户端中提供',
      'Listing live database tables (PostgreSQL / MySQL) requires the desktop client',
    ),
  );
}

export async function compareLiveDbSchemas(
  leftConfig: LiveDbConfig,
  rightConfig: LiveDbConfig,
): Promise<LiveDbSchemaDiffResult> {
  if (isTauriRuntime()) {
    return invoke<LiveDbSchemaDiffResult>('compare_live_db_schemas_cmd', {
      leftConfig: normalizeLiveDbConfig(leftConfig),
      rightConfig: normalizeLiveDbConfig(rightConfig),
    });
  }
  throw new Error(
    trIpc(
      '实时数据库架构对比与迁移 SQL 生成仅在桌面客户端中提供',
      'Live database schema diff & migration SQL generation requires the desktop client',
    ),
  );
}

export async function compareLiveDbTables(
  leftConfig: LiveDbConfig,
  rightConfig: LiveDbConfig,
  leftTable: string,
  rightTable: string,
  options?: TableCompareOptions | null,
): Promise<TableCompareResult> {
  if (isTauriRuntime()) {
    return invoke<TableCompareResult>('compare_live_db_tables_cmd', {
      leftConfig: normalizeLiveDbConfig(leftConfig),
      rightConfig: normalizeLiveDbConfig(rightConfig),
      leftTable,
      rightTable,
      options: options ?? null,
    });
  }
  throw new Error(
    trIpc(
      '实时数据库表数据行级对比仅在桌面客户端中提供',
      'Live database table row comparison requires the desktop client',
    ),
  );
}

export async function compareDocumentStructures(
  leftPath: string,
  rightPath: string,
): Promise<DocumentStructureCompare> {
  if (isTauriRuntime()) {
    return invoke<DocumentStructureCompare>('compare_document_structures_cmd', {
      leftPath,
      rightPath,
    });
  }
  const web = await loadWebEngine();
  const [leftDoc, rightDoc] = await Promise.all([
    readTextFile(leftPath, {
      includeCommentsAndHeaders: true,
      includeMediaManifest: true,
    }),
    readTextFile(rightPath, {
      includeCommentsAndHeaders: true,
      includeMediaManifest: true,
    }),
  ]);
  return web.compareDocumentStructuresWeb(leftPath, leftDoc.content, rightPath, rightDoc.content);
}

export async function compareCrossFormatConfigs(
  leftText: string,
  rightText: string,
  leftFormat?: string | null,
  rightFormat?: string | null,
  leftHint?: string | null,
  rightHint?: string | null,
): Promise<CrossFormatCompareResult> {
  if (isTauriRuntime()) {
    return invoke<CrossFormatCompareResult>('compare_cross_format_configs_cmd', {
      leftText,
      rightText,
      leftFormat: leftFormat ?? null,
      rightFormat: rightFormat ?? null,
      leftHint: leftHint ?? null,
      rightHint: rightHint ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.compareCrossFormatConfigsWeb(
    leftText,
    rightText,
    leftFormat ?? null,
    rightFormat ?? null,
    leftHint ?? null,
    rightHint ?? null,
  );
}

export async function replaceTextWithCaptures(
  text: string,
  query: string,
  replacement: string,
  caseSensitive = true,
  isRegex = false,
  wholeWord = false,
  multiline = false,
): Promise<RegexReplaceResult> {
  if (isTauriRuntime()) {
    return invoke<RegexReplaceResult>('replace_text_with_captures_cmd', {
      text,
      query,
      replacement,
      caseSensitive,
      isRegex,
      wholeWord,
      multiline,
    });
  }
  const web = await loadWebEngine();
  return web.replaceTextWithCapturesWeb(
    text,
    query,
    replacement,
    caseSensitive,
    isRegex,
    wholeWord,
    multiline,
  );
}

export async function exportFolderDiffMarkdown(
  compare: FolderCompareResult,
  maxRows?: number | null,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_folder_diff_markdown_cmd', {
      compare,
      maxRows: maxRows ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.exportFolderDiffMarkdownWeb(compare, maxRows ?? 0);
}

export async function exportFolderDiffJsonSummary(
  compare: FolderCompareResult,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_folder_diff_json_summary_cmd', { compare });
  }
  const web = await loadWebEngine();
  return web.exportFolderDiffJsonSummaryWeb(compare);
}

const WEB_GALLERY_IMAGE_EXT_RE = /\.(?:png|jpe?g|webp|gif|bmp|tiff?|svg|ico)$/i;

function webGalleryStatusRank(status: ImageGalleryItemStatus): number {
  switch (status) {
    case 'different':
      return 0;
    case 'leftOnly':
      return 1;
    case 'rightOnly':
      return 2;
    case 'error':
      return 3;
    case 'identical':
      return 4;
  }
}

function bytesToBase64Web(bytes: Uint8Array): string {
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    const slice = bytes.subarray(i, Math.min(i + chunk, bytes.length));
    let part = '';
    for (let j = 0; j < slice.length; j++) {
      part += String.fromCharCode(slice[j]);
    }
    binary += part;
  }
  return btoa(binary);
}

function imageMimeFromPathWeb(path: string): string {
  const clean = path.toLowerCase();
  if (clean.endsWith('.jpg') || clean.endsWith('.jpeg')) return 'image/jpeg';
  if (clean.endsWith('.webp')) return 'image/webp';
  if (clean.endsWith('.gif')) return 'image/gif';
  if (clean.endsWith('.bmp')) return 'image/bmp';
  if (clean.endsWith('.svg')) return 'image/svg+xml';
  if (clean.endsWith('.ico')) return 'image/x-icon';
  return 'image/png';
}

async function downscaleDataUrlWeb(
  dataUrl: string,
  maxDim: number,
): Promise<{ width: number; height: number; thumbUrl: string } | null> {
  if (typeof document === 'undefined' || typeof Image === 'undefined') {
    return null;
  }
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => {
      const w = img.naturalWidth || img.width;
      const h = img.naturalHeight || img.height;
      if (w <= 0 || h <= 0) {
        resolve(null);
        return;
      }
      const scale = Math.min(1, maxDim / Math.max(w, h));
      const tw = Math.max(1, Math.round(w * scale));
      const th = Math.max(1, Math.round(h * scale));
      try {
        const canvas = document.createElement('canvas');
        canvas.width = tw;
        canvas.height = th;
        const ctx = canvas.getContext('2d');
        if (!ctx) {
          resolve({ width: w, height: h, thumbUrl: dataUrl });
          return;
        }
        ctx.drawImage(img, 0, 0, tw, th);
        resolve({ width: w, height: h, thumbUrl: canvas.toDataURL('image/png') });
      } catch {
        resolve({ width: w, height: h, thumbUrl: dataUrl });
      }
    };
    img.onerror = () => resolve(null);
    img.src = dataUrl;
  });
}

export async function compareImageFoldersGallery(
  leftDir: string,
  rightDir: string,
  tolerance?: number | null,
  ignoreAlpha?: boolean | null,
  maxImages?: number | null,
  thumbMaxDim?: number | null,
): Promise<ImageGalleryReport> {
  if (isTauriRuntime()) {
    return invoke<ImageGalleryReport>('compare_image_folders_gallery_cmd', {
      leftDir,
      rightDir,
      tolerance: tolerance ?? null,
      ignoreAlpha: ignoreAlpha ?? null,
      maxImages: maxImages ?? null,
      thumbMaxDim: thumbMaxDim ?? null,
    });
  }
  const web = await loadWebEngine();
  const folderCmp = await web.compareFoldersWeb(leftDir, rightDir, defaultFolderCompareOptionsIpc());
  const candidates = folderCmp.entries.filter(
    (entry) => !entry.isDir && WEB_GALLERY_IMAGE_EXT_RE.test(entry.relPath),
  );
  const cap = maxImages && maxImages > 0 ? Math.min(Math.floor(maxImages), 500) : 120;
  const thumbDim =
    thumbMaxDim && thumbMaxDim > 0 ? Math.max(64, Math.min(360, Math.floor(thumbMaxDim))) : 220;
  const truncated = Boolean(folderCmp.truncated) || candidates.length > cap;
  const slice = candidates.slice(0, cap);

  const tol = Math.max(0, Math.min(255, Math.floor(Number(tolerance ?? 0) || 0)));
  const ignAlpha = Boolean(ignoreAlpha);

  const items: ImageGalleryItem[] = [];
  for (const entry of slice) {
    const leftFull = entry.left?.fullPath ?? null;
    const rightFull = entry.right?.fullPath ?? null;
    if (leftFull && rightFull) {
      try {
        const cmp = await web.compareImagesWeb(leftFull, rightFull, tol, ignAlpha);
        const [lt, rt, dt] = await Promise.all([
          downscaleDataUrlWeb(cmp.left.dataUrl, thumbDim),
          downscaleDataUrlWeb(cmp.right.dataUrl, thumbDim),
          downscaleDataUrlWeb(cmp.diffDataUrl, thumbDim),
        ]);
        items.push({
          relPath: entry.relPath,
          leftPath: leftFull,
          rightPath: rightFull,
          status: cmp.stats.identical ? 'identical' : 'different',
          leftWidth: cmp.left.width,
          leftHeight: cmp.left.height,
          rightWidth: cmp.right.width,
          rightHeight: cmp.right.height,
          mismatchPercent: cmp.stats.mismatchPercent,
          ssim: cmp.stats.ssim ?? null,
          psnrDb: cmp.stats.psnrDb ?? null,
          leftThumbUrl: lt?.thumbUrl ?? cmp.left.dataUrl,
          rightThumbUrl: rt?.thumbUrl ?? cmp.right.dataUrl,
          diffThumbUrl: dt?.thumbUrl ?? cmp.diffDataUrl,
          error: null,
        });
      } catch (err) {
        items.push({
          relPath: entry.relPath,
          leftPath: leftFull,
          rightPath: rightFull,
          status: 'error',
          leftWidth: null,
          leftHeight: null,
          rightWidth: null,
          rightHeight: null,
          mismatchPercent: 0,
          ssim: null,
          psnrDb: null,
          leftThumbUrl: null,
          rightThumbUrl: null,
          diffThumbUrl: null,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    } else if (leftFull || rightFull) {
      const sidePath = (leftFull ?? rightFull)!;
      const isLeft = Boolean(leftFull);
      try {
        const raw = await web.readAnyBytesWeb(sidePath);
        const dataUrl = `data:${imageMimeFromPathWeb(sidePath)};base64,${bytesToBase64Web(raw)}`;
        const thumb = await downscaleDataUrlWeb(dataUrl, thumbDim);
        items.push({
          relPath: entry.relPath,
          leftPath: isLeft ? sidePath : null,
          rightPath: isLeft ? null : sidePath,
          status: isLeft ? 'leftOnly' : 'rightOnly',
          leftWidth: isLeft ? (thumb?.width ?? null) : null,
          leftHeight: isLeft ? (thumb?.height ?? null) : null,
          rightWidth: isLeft ? null : (thumb?.width ?? null),
          rightHeight: isLeft ? null : (thumb?.height ?? null),
          mismatchPercent: 0,
          ssim: null,
          psnrDb: null,
          leftThumbUrl: isLeft ? (thumb?.thumbUrl ?? dataUrl) : null,
          rightThumbUrl: isLeft ? null : (thumb?.thumbUrl ?? dataUrl),
          diffThumbUrl: null,
          error: null,
        });
      } catch (err) {
        items.push({
          relPath: entry.relPath,
          leftPath: isLeft ? sidePath : null,
          rightPath: isLeft ? null : sidePath,
          status: 'error',
          leftWidth: null,
          leftHeight: null,
          rightWidth: null,
          rightHeight: null,
          mismatchPercent: 0,
          ssim: null,
          psnrDb: null,
          leftThumbUrl: null,
          rightThumbUrl: null,
          diffThumbUrl: null,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    }
  }

  items.sort((a, b) => {
    const ra = webGalleryStatusRank(a.status);
    const rb = webGalleryStatusRank(b.status);
    if (ra !== rb) return ra - rb;
    if (a.status === 'different') {
      const ma = Number.isFinite(a.mismatchPercent) ? a.mismatchPercent : -1;
      const mb = Number.isFinite(b.mismatchPercent) ? b.mismatchPercent : -1;
      if (mb !== ma) return mb - ma;
    }
    return a.relPath.localeCompare(b.relPath);
  });

  let identicalCount = 0;
  let differentCount = 0;
  let leftOnlyCount = 0;
  let rightOnlyCount = 0;
  let errorCount = 0;
  let ssimSum = 0;
  let ssimCount = 0;
  for (const it of items) {
    if (it.status === 'identical') identicalCount++;
    else if (it.status === 'different') differentCount++;
    else if (it.status === 'leftOnly') leftOnlyCount++;
    else if (it.status === 'rightOnly') rightOnlyCount++;
    else errorCount++;
    if (typeof it.ssim === 'number' && Number.isFinite(it.ssim)) {
      ssimSum += it.ssim;
      ssimCount++;
    }
  }

  return {
    leftDir,
    rightDir,
    totalItems: items.length,
    identicalCount,
    differentCount,
    leftOnlyCount,
    rightOnlyCount,
    errorCount,
    truncated,
    avgSsim: ssimCount > 0 ? ssimSum / ssimCount : null,
    items,
  };
}

export async function exportImageGalleryHtml(
  report: ImageGalleryReport,
  locale?: string | null,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_image_gallery_html_cmd', {
      report,
      locale: locale ?? null,
    });
  }
  const web = await loadWebEngine();
  return web.exportImageGalleryHtmlWeb(report, locale ?? undefined);
}

export async function findHexWildcardPattern(
  path: string,
  pattern: string,
  startOffset = 0,
  maxMatches?: number | null,
): Promise<HexPatternSearchResult> {
  if (isTauriRuntime()) {
    return invoke<HexPatternSearchResult>('find_hex_wildcard_pattern_cmd', {
      path,
      pattern,
      startOffset,
      maxMatches: maxMatches ?? null,
    });
  }
  const web = await loadWebEngine();
  const bytes = await web.readAnyBytesWeb(path);
  return web.findHexWildcardPatternWeb(
    bytes,
    pattern,
    startOffset,
    maxMatches && maxMatches > 0 ? maxMatches : 500,
  );
}

export async function findHexRegexAscii(
  path: string,
  regexPattern: string,
  caseSensitive = true,
  startOffset = 0,
  maxMatches?: number | null,
): Promise<HexPatternSearchResult> {
  if (isTauriRuntime()) {
    return invoke<HexPatternSearchResult>('find_hex_regex_ascii_cmd', {
      path,
      regexPattern,
      caseSensitive,
      startOffset,
      maxMatches: maxMatches ?? null,
    });
  }
  const web = await loadWebEngine();
  const bytes = await web.readAnyBytesWeb(path);
  return web.findHexRegexAsciiWeb(
    bytes,
    regexPattern,
    caseSensitive,
    startOffset,
    maxMatches && maxMatches > 0 ? maxMatches : 500,
  );
}

export async function inspectHexExtendedTypes(
  bytes: Uint8Array | number[],
  littleEndian = true,
): Promise<HexExtendedInspector> {
  if (isTauriRuntime()) {
    return invoke<HexExtendedInspector>('inspect_hex_extended_types_cmd', {
      bytes: bytes instanceof Uint8Array ? Array.from(bytes) : bytes,
      littleEndian,
    });
  }
  return inspectHexExtendedTypesWeb(bytes, littleEndian);
}

/**
 * Decodes extended binary data types synchronously with zero round-trip latency
 * for instant interactive Hex Data Inspector updates.
 */
export function inspectHexExtendedTypesSync(
  bytes: Uint8Array | number[],
  littleEndian = true,
): HexExtendedInspector {
  return inspectHexExtendedTypesWeb(bytes, littleEndian);
}

export async function exportHexSliceAsCode(
  bytes: Uint8Array | number[],
  format: HexCodeSnippetFormat | string,
  varName = 'data',
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_hex_slice_as_code_cmd', {
      bytes: bytes instanceof Uint8Array ? Array.from(bytes) : bytes,
      format,
      varName,
    });
  }
  return exportHexSliceAsCodeWeb(bytes, format, varName);
}

/**
 * Formats a selected binary slice as a code snippet synchronously with zero round-trip latency
 * for instant copy-as-code actions in the Hex Compare view.
 */
export function exportHexSliceAsCodeSync(
  bytes: Uint8Array | number[],
  format: HexCodeSnippetFormat | string,
  varName = 'data',
): string {
  return exportHexSliceAsCodeWeb(bytes, format, varName);
}

export async function gitBisectStatus(repoPath: string): Promise<GitBisectStatus> {
  if (isTauriRuntime()) {
    return invoke<GitBisectStatus>('git_bisect_status_cmd', { repoPath });
  }
  throw new Error(
    trIpc(
      'Git 二分排错状态查询仅在桌面客户端中提供',
      'Git bisect status inspection requires the desktop client',
    ),
  );
}

export async function gitBisectStart(
  repoPath: string,
  badRef: string,
  goodRef: string,
): Promise<GitBisectStatus> {
  if (isTauriRuntime()) {
    return invoke<GitBisectStatus>('git_bisect_start_cmd', {
      repoPath,
      badRef,
      goodRef,
    });
  }
  throw new Error(
    trIpc(
      '启动 Git 二分排错（Bisect）仅在桌面客户端中提供',
      'Starting a Git bisect session requires the desktop client',
    ),
  );
}

export async function gitBisectMark(
  repoPath: string,
  action: 'good' | 'bad' | 'skip' | string,
): Promise<GitBisectStatus> {
  if (isTauriRuntime()) {
    return invoke<GitBisectStatus>('git_bisect_mark_cmd', {
      repoPath,
      action,
    });
  }
  throw new Error(
    trIpc(
      '标记 Git 二分排错提交状态仅在桌面客户端中提供',
      'Marking a commit during Git bisect requires the desktop client',
    ),
  );
}

export async function gitBisectReset(repoPath: string): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_bisect_reset_cmd', { repoPath });
  }
  throw new Error(
    trIpc(
      '重置并退出 Git 二分排错仅在桌面客户端中提供',
      'Resetting a Git bisect session requires the desktop client',
    ),
  );
}

export async function gitListTags(
  repoPath: string,
  limit?: number | null,
): Promise<GitTagInfo[]> {
  if (isTauriRuntime()) {
    return invoke<GitTagInfo[]>('git_list_tags_cmd', {
      repoPath,
      limit: limit ?? null,
    });
  }
  throw new Error(
    trIpc(
      '查询 Git 标签详细列表仅在桌面客户端中提供',
      'Listing detailed Git tags requires the desktop client',
    ),
  );
}

export async function gitCreateTag(
  repoPath: string,
  name: string,
  targetRef?: string | null,
  message?: string | null,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_create_tag_cmd', {
      repoPath,
      name,
      targetRef: targetRef ?? null,
      message: message ?? null,
    });
  }
  throw new Error(
    trIpc(
      '创建 Git 标签仅在桌面客户端中提供',
      'Creating a Git tag requires the desktop client',
    ),
  );
}

export async function gitDeleteTag(
  repoPath: string,
  name: string,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_delete_tag_cmd', { repoPath, name });
  }
  throw new Error(
    trIpc(
      '删除 Git 标签仅在桌面客户端中提供',
      'Deleting a Git tag requires the desktop client',
    ),
  );
}

export async function gitPushTag(
  repoPath: string,
  remote: string,
  name: string,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_push_tag_cmd', {
      repoPath,
      remote,
      name,
    });
  }
  throw new Error(
    trIpc(
      '推送 Git 标签到远程仓库仅在桌面客户端中提供',
      'Pushing a Git tag to a remote requires the desktop client',
    ),
  );
}

export async function gitFormatPatch(
  repoPath: string,
  rangeSpec: string,
  outputDir: string,
): Promise<string[]> {
  if (isTauriRuntime()) {
    return invoke<string[]>('git_format_patch_cmd', {
      repoPath,
      rangeSpec,
      outputDir,
    });
  }
  throw new Error(
    trIpc(
      '导出 Git 邮件补丁系列（format-patch）仅在桌面客户端中提供',
      'Exporting a Git patch series (format-patch) requires the desktop client',
    ),
  );
}

export async function gitAmPatch(
  repoPath: string,
  patchPath: string,
): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_am_patch_cmd', {
      repoPath,
      patchPath,
    });
  }
  throw new Error(
    trIpc(
      '应用 Git 邮件补丁系列（git am）仅在桌面客户端中提供',
      'Applying a Git mailbox patch series (git am) requires the desktop client',
    ),
  );
}

export async function gitAmAbort(repoPath: string): Promise<GitActionResult> {
  if (isTauriRuntime()) {
    return invoke<GitActionResult>('git_am_abort_cmd', { repoPath });
  }
  throw new Error(
    trIpc(
      '中止 Git 邮件补丁应用（git am --abort）仅在桌面客户端中提供',
      'Aborting a Git mailbox patch application (git am --abort) requires the desktop client',
    ),
  );
}

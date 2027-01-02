import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { mount, flushPromises, type VueWrapper } from '@vue/test-utils';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AppInfoDto,
  AppPreferences,
  AudioWaveformCompareResult,
  AuditLogEntry,
  AwsProfileCredentials,
  BatchScriptRunResult,
  BinaryPatchApplyReport,
  BinaryPatchReport,
  BinaryStructureReport,
  ChecksumManifestResult,
  ChecksumVerifyReport,
  CloudOAuthTokenSet,
  ConvertedFileResult,
  CrossFormatCompareResult,
  DiffReviewComment,
  DirectoryPatchResult,
  DisasmInstruction,
  DocumentStructureCompare,
  FolderCompareResult,
  FolderInsightsReport,
  FolderMergeExecutionResult,
  FolderMergePlan,
  GitActionResult,
  GitBisectStatus,
  GitCommitInfo,
  GitCommitResult,
  GitCompareResult,
  GitRebaseStep,
  GitReflogEntry,
  GitRepoInfo,
  GitStatusEntry,
  GitTagInfo,
  GitWorktreeEntry,
  HexAlignedScan,
  HexChecksumReport,
  HexDualSlice,
  HexEditResult,
  HexEntropyProfile,
  HexPageResult,
  HexPatternSearchResult,
  HexScanSummary,
  HexStringsCompareResult,
  HexThreeWayMergeReport,
  HexThreeWayPage,
  HuaweiIapQueryResult,
  HuaweiIapStatusDto,
  ImageCompareResult,
  ImageGalleryReport,
  ImageMetadataCompare,
  KnownHostEntry,
  LargeTextEditSummary,
  LargeTextWindowPair,
  LicenseStatusDto,
  LineDetailAlignment,
  LiveDbConnectionStatus,
  LiveDbSchemaDiffResult,
  LiveDbTableInfo,
  OfficeVisualPageCompare,
  PatchApplyResult,
  PatchVisualPreview,
  PdfDocumentInfo,
  PdfPageVisualDiff,
  PrDiffPatchResult,
  RealtimeSyncEventPayload,
  RegCompareResult,
  RegexReplaceResult,
  RemoteEntry,
  RemoteProfile,
  RemoteTestResult,
  SeatLeaseState,
  SessionStoreData,
  SheetDiffSummary,
  SqliteSchemaDiffResult,
  SshConfigHint,
  StoreKitEntitlementStatus,
  StoreKitProduct,
  StructuredMergeResult,
  SvnBlameLine,
  SvnLogEntry,
  SyncExecutionReport,
  SyncPlan,
  TableCompareResult,
  TableEditResult,
  TableGroupByResult,
  TableMergeResult,
  TextDiffResult,
  TextFileDocument,
  ThreeWayMergeResult,
  TwoWayMergeResult,
  UnifiedPatch,
  ZipMutationReport,
} from '../src/api/types';
import type { ExtendedDiffOptions } from '../src/utils/movedBlocks';

type AugmentedWindow = Window & {
  __TAURI_INTERNALS__?: Record<string, unknown>;
  __CLEARDIFF_HARMONY__?: {
    getPlatform: () => string;
    getAppVersion: () => string;
  };
};

const ipcMocks = vi.hoisted(() => ({
  compareImagesEx: vi.fn(),
  compareImageMetadata: vi.fn(),
  autoAlignImages: vi.fn(),
  scanHexDiff: vi.fn(),
  scanHexAligned: vi.fn(),
  readHexPage: vi.fn(),
  readHexDualSlice: vi.fn(),
  findNextHexDiff: vi.fn(),
  applyHexEdits: vi.fn(),
  inspectBinaryStructure: vi.fn(),
  compareTableFiles: vi.fn(),
  compareWorkbookSheets: vi.fn(),
  applyTableStructuralEdits: vi.fn(),
  saveTableCellEdits: vi.fn(),
  diffTexts: vi.fn(),
  getEnterprisePolicy: vi.fn(),
  listPathCompletions: vi.fn(),
  mergeThreeWayEx: vi.fn(),
  parseUnifiedPatch: vi.fn(),
  applyPatchText: vi.fn(),
  applyPatchToDirectory: vi.fn(),
  loadSessionStore: vi.fn(),
  planFolderSync: vi.fn(),
  executeFolderSync: vi.fn(),
  compareFoldersThreeWay: vi.fn(),
  executeFolderMerge: vi.fn(),
  inspectGitRepo: vi.fn(),
  compareGitRefs: vi.fn(),
  compareGitRefsMergeBase: vi.fn(),
  getGitStatusEntries: vi.fn(),
  gitListSubmodules: vi.fn(),
  readGitFileContent: vi.fn(),
  gitCommitStaged: vi.fn(),
  gitStashPush: vi.fn(),
  gitStashApply: vi.fn(),
  gitStashPop: vi.fn(),
  gitStashDrop: vi.fn(),
  gitStageHunk: vi.fn(),
  stageGitFile: vi.fn(),
  unstageGitFile: vi.fn(),
  activateLicense: vi.fn(),
  openExternalUrl: vi.fn(),
  isAppStoreBuild: vi.fn(() => false),
  // v1.9.0 IPC mocks
  listLiveRegistryHives: vi.fn(),
  compareRegistrySources: vi.fn(),
  applyRegEdits: vi.fn(),
  computeLineDetailAlignment: vi.fn(),
  mergeTwoWayLines: vi.fn(),
  readTextFile: vi.fn(),
  readLargeTextWindow: vi.fn(),
  applyLargeTextWindowEdits: vi.fn(),
  buildPatchSideBySidePreview: vi.fn(),
  compareFolders: vi.fn(),
  cancelScanJob: vi.fn(),
  applyArchiveBatchOps: vi.fn(),
  listRemoteProfiles: vi.fn(),
  parseSshConfig: vi.fn(),
  importSshKnownHosts: vi.fn(),
  loadAwsProfile: vi.fn(),
  listRemoteDir: vi.fn(),
  startCloudOAuthLogin: vi.fn(),
  storekitQueryProducts: vi.fn(),
  storekitEntitlementStatus: vi.fn(),
  storekitPurchaseProduct: vi.fn(),
  storekitRestorePurchases: vi.fn(),
  getHuaweiIapStatus: vi.fn(),
  listHuaweiIapProducts: vi.fn(),
  purchaseHuaweiIapProduct: vi.fn(),
  restoreHuaweiIapPurchases: vi.fn(),
  getAuditLog: vi.fn(),
  previewExternalConversion: vi.fn(),
  pickFile: vi.fn(),
  detectIdeVcsIntegrations: vi.fn(),
  getIdeIntegrationSnippets: vi.fn(),
  getAppInfo: vi.fn(),
  getLicenseStatus: vi.fn(),
  getInitialLocale: vi.fn(),
  getShellIntegrationStatus: vi.fn(),
  getCliLaunchArgs: vi.fn(),
  drainPendingOpenCompares: vi.fn(),
  drainPendingLicenseImports: vi.fn(),
  getSeatLeaseStatus: vi.fn(),
  heartbeatFloatingSeat: vi.fn(),
  releaseFloatingSeat: vi.fn(),
  // v1.10.0 IPC mocks
  mergeThreeWayStructured: vi.fn(),
  inspectPdfDocument: vi.fn(),
  comparePdfVisualPage: vi.fn(),
  gitSwitchBranch: vi.fn(),
  gitCreateBranch: vi.fn(),
  gitDeleteBranch: vi.fn(),
  gitFetchRemote: vi.fn(),
  gitPullRemote: vi.fn(),
  gitPushRemote: vi.fn(),
  gitMergeBranch: vi.fn(),
  gitAbortMerge: vi.fn(),
  gitCherryPick: vi.fn(),
  gitMarkConflictResolved: vi.fn(),
  setEnterpriseOfflinePolicy: vi.fn(),
  saveRemoteProfile: vi.fn(),
  testRemoteProfile: vi.fn(),
  // v1.11.0 IPC mocks
  analyzeFolderInsights: vi.fn(),
  deletePath: vi.fn(),
  runBatchScript: vi.fn(),
  writeClipboardText: vi.fn(),
  mergeTablesThreeWay: vi.fn(),
  exportMergedTable: vi.fn(),
  saveFileDialog: vi.fn(),
  exportImageDiffHtml: vi.fn(),
  saveExportReport: vi.fn(),
  computeHexChecksums: vi.fn(),
  computeHexEntropyProfile: vi.fn(),
  extractAndCompareHexStrings: vi.fn(),
  // v1.12.0 IPC mocks
  generateChecksumManifest: vi.fn(),
  verifyChecksumManifest: vi.fn(),
  startRealtimeSyncWatch: vi.fn(),
  stopRealtimeSyncWatch: vi.fn(),
  onRealtimeSyncEvent: vi.fn(),
  compareSqliteSchemas: vi.fn(),
  computeTableGroupBy: vi.fn(),
  composeThreeWayImageMerge: vi.fn(),
  compareAudioWaveforms: vi.fn(),
  readHexThreeWayPage: vi.fn(),
  mergeHexThreeWay: vi.fn(),
  exportBinaryPatch: vi.fn(),
  applyBinaryPatch: vi.fn(),
  parseBinaryCustomTemplate: vi.fn(),
  disassembleHexSlice: vi.fn(),
  gitCommitAmend: vi.fn(),
  gitRebaseTodoPreview: vi.fn(),
  gitRunInteractiveRebase: vi.fn(),
  gitContinueRebase: vi.fn(),
  gitAbortRebase: vi.fn(),
  gitListReflog: vi.fn(),
  gitListWorktrees: vi.fn(),
  fetchPrDiffPatch: vi.fn(),
  svnLog: vi.fn(),
  svnDiff: vi.fn(),
  svnBlame: vi.fn(),
  openDetachedSessionWindow: vi.fn(),
  consumeDetachedSession: vi.fn(),
  // v1.13.0 IPC mocks
  pickFolder: vi.fn(),
  compareCrossFormatConfigs: vi.fn(),
  compareDocumentStructures: vi.fn(),
  compareOfficePagesVisual: vi.fn(),
  replaceTextWithCaptures: vi.fn(),
  exportFolderDiffMarkdown: vi.fn(),
  exportFolderDiffJsonSummary: vi.fn(),
  compareImageFoldersGallery: vi.fn(),
  exportImageGalleryHtml: vi.fn(),
  testLiveDbConnection: vi.fn(),
  listLiveDbTables: vi.fn(),
  compareLiveDbSchemas: vi.fn(),
  compareLiveDbTables: vi.fn(),
  findHexWildcardPattern: vi.fn(),
  findHexRegexAscii: vi.fn(),
  gitBisectStatus: vi.fn(),
  gitBisectStart: vi.fn(),
  gitBisectMark: vi.fn(),
  gitBisectReset: vi.fn(),
  gitListTags: vi.fn(),
  gitCreateTag: vi.fn(),
  gitDeleteTag: vi.fn(),
  gitPushTag: vi.fn(),
  gitFormatPatch: vi.fn(),
  gitAmPatch: vi.fn(),
  gitAmAbort: vi.fn(),
}));

vi.mock('/favicon.png', () => ({ default: '' }));

vi.mock('../src/api/ipc', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../src/api/ipc')>();
  return {
    ...actual,
    ...ipcMocks,
  };
});

vi.mock('../src/api/account', () => ({
  getFwptAccount: vi.fn().mockResolvedValue({ loggedIn: false }),
  listMyFeedbacks: vi.fn().mockResolvedValue({ unread_count: 0, items: [] }),
}));

vi.mock('../src/api/telemetry', () => ({
  setTelemetryOptOut: vi.fn(),
  startPlatformTelemetry: vi.fn(() => () => {}),
}));

vi.mock('../src/api/updater', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../src/api/updater')>();
  return {
    ...actual,
    checkForUpdates: vi.fn().mockResolvedValue(null),
  };
});

vi.mock('../src/utils/pdfVisual', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../src/utils/pdfVisual')>();
  return {
    ...actual,
    computeCanvasVisualDiff: vi.fn().mockResolvedValue({
      width: 100,
      height: 140,
      totalPixels: 14000,
      changedPixels: 140,
      changedRatio: 0.01,
      changedPercent: 1.0,
      regions: [],
      rgba: new Uint8ClampedArray(100 * 140 * 4),
      diffDataUrl:
        'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
    }),
  };
});

import App from '../src/App.vue';
import PictureCompareView from '../src/components/PictureCompareView.vue';
import PdfVisualComparePane from '../src/components/PdfVisualComparePane.vue';
import HexCompareView from '../src/components/HexCompareView.vue';
import TableCompareView from '../src/components/TableCompareView.vue';
import TextCompareView from '../src/components/TextCompareView.vue';
import TextMergeView from '../src/components/TextMergeView.vue';
import PatchApplyView from '../src/components/PatchApplyView.vue';
import FolderCompareView from '../src/components/FolderCompareView.vue';
import FolderSyncView from '../src/components/FolderSyncView.vue';
import FolderMergeView from '../src/components/FolderMergeView.vue';
import GitCompareView from '../src/components/GitCompareView.vue';
import RegistryCompareView from '../src/components/RegistryCompareView.vue';
import RemoteConnectModal from '../src/components/RemoteConnectModal.vue';
import LicenseCheckoutModal from '../src/components/LicenseCheckoutModal.vue';
import Modals from '../src/components/Modals.vue';
import TextRulesPopover from '../src/components/text/TextRulesPopover.vue';
import MarkdownDiffPreview from '../src/components/text/MarkdownDiffPreview.vue';
import ReviewCommentsDrawer from '../src/components/text/ReviewCommentsDrawer.vue';
import TextFindReplaceBar from '../src/components/text/TextFindReplaceBar.vue';
import CrossFormatCompareModal from '../src/components/text/CrossFormatCompareModal.vue';
import DocStructureModal from '../src/components/text/DocStructureModal.vue';
import OfficeVisualDiffModal from '../src/components/text/OfficeVisualDiffModal.vue';
import FolderRulesPopover from '../src/components/folder/FolderRulesPopover.vue';
import FolderInsightsModal from '../src/components/folder/FolderInsightsModal.vue';
import ImageGalleryModal from '../src/components/folder/ImageGalleryModal.vue';
import BatchScriptModal from '../src/components/folder/BatchScriptModal.vue';
import ChecksumManifestModal from '../src/components/folder/ChecksumManifestModal.vue';
import RealtimeSyncBar from '../src/components/folder/RealtimeSyncBar.vue';
import SqliteSchemaModal from '../src/components/table/SqliteSchemaModal.vue';
import LiveDbConnectModal from '../src/components/table/LiveDbConnectModal.vue';
import AudioWaveformPane from '../src/components/media/AudioWaveformPane.vue';
import VideoComparePane from '../src/components/media/VideoComparePane.vue';
import HexAnalysisDrawer from '../src/components/hex/HexAnalysisDrawer.vue';
import GitCommitGraph from '../src/components/git/GitCommitGraph.vue';
import GitAdvancedModal from '../src/components/git/GitAdvancedModal.vue';
import GitBisectTagModal from '../src/components/git/GitBisectTagModal.vue';
import GitPatchPreviewModal from '../src/components/git/GitPatchPreviewModal.vue';
import { activeAppDialog, resolveActiveAppDialog } from '../src/composables/useAppDialog';
import { activeLocale, ensureLocaleLoaded } from '../src/i18n';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const uiSrcDir = path.resolve(__dirname, '../src');

const mountedWrappers: VueWrapper[] = [];

function trackMount<T extends VueWrapper>(wrapper: T): T {
  mountedWrappers.push(wrapper);
  return wrapper;
}

function resetRuntimeGlobals() {
  const win = window as AugmentedWindow;
  delete win.__TAURI_INTERNALS__;
  delete win.__CLEARDIFF_HARMONY__;
}

function collectFilesRecursive(dir: string, ext: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...collectFilesRecursive(full, ext));
    } else if (entry.isFile() && entry.name.endsWith(ext)) {
      out.push(full);
    }
  }
  return out;
}

beforeAll(async () => {
  activeLocale.value = 'en';
  await ensureLocaleLoaded('en');
});

beforeEach(() => {
  vi.clearAllMocks();
  resetRuntimeGlobals();
  localStorage.removeItem('cleardiff.enterpriseOfflinePolicyDraft.v1');
  while (activeAppDialog.value) {
    resolveActiveAppDialog(false);
  }
  activeLocale.value = 'en';
  ipcMocks.isAppStoreBuild.mockReturnValue(false);
  ipcMocks.getEnterprisePolicy.mockResolvedValue({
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
    lockedFields: [],
  });
  ipcMocks.listPathCompletions.mockResolvedValue([]);
  ipcMocks.listLiveRegistryHives.mockResolvedValue([]);
  ipcMocks.computeLineDetailAlignment.mockResolvedValue({
    leftChars: [],
    rightChars: [],
    leftHexBytes: [],
    rightHexBytes: [],
    invisibleWarnings: [],
  });
  ipcMocks.buildPatchSideBySidePreview.mockResolvedValue({
    totalFiles: 0,
    totalAddedLines: 0,
    totalRemovedLines: 0,
    files: [],
  });
  ipcMocks.detectIdeVcsIntegrations.mockResolvedValue({
    platform: 'windows',
    executablePath: null,
    tools: [],
  });
  ipcMocks.getIdeIntegrationSnippets.mockResolvedValue([]);
  ipcMocks.getAuditLog.mockResolvedValue([]);
  ipcMocks.getAppInfo.mockResolvedValue({
    version: '1.9.0',
    platform: 'web',
    arch: 'browser',
    workspaceDir: 'browser-storage',
    distributionChannel: 'direct',
  });
  ipcMocks.getInitialLocale.mockResolvedValue('en');
  ipcMocks.getShellIntegrationStatus.mockResolvedValue({
    supported: false,
    registered: false,
    platform: 'windows',
    detail: '',
  });
  ipcMocks.getCliLaunchArgs.mockResolvedValue(null);
  ipcMocks.drainPendingOpenCompares.mockResolvedValue([]);
  ipcMocks.drainPendingLicenseImports.mockResolvedValue([]);
  ipcMocks.getSeatLeaseStatus.mockResolvedValue(null);
  ipcMocks.releaseFloatingSeat.mockResolvedValue(true);
  ipcMocks.onRealtimeSyncEvent.mockResolvedValue(() => {});
  ipcMocks.startRealtimeSyncWatch.mockResolvedValue(true);
  ipcMocks.stopRealtimeSyncWatch.mockResolvedValue(true);
  ipcMocks.consumeDetachedSession.mockResolvedValue(null);
  ipcMocks.openDetachedSessionWindow.mockResolvedValue(true);
  ipcMocks.writeClipboardText.mockResolvedValue(undefined);
});

afterEach(() => {
  vi.useRealTimers();
  while (activeAppDialog.value) {
    resolveActiveAppDialog(false);
  }
  while (mountedWrappers.length > 0) {
    mountedWrappers.pop()?.unmount();
  }
  localStorage.removeItem('cleardiff.enterpriseOfflinePolicyDraft.v1');
  resetRuntimeGlobals();
});

// ---------------------------------------------------------------------------
// 1. Architecture Guard (#6)
// ---------------------------------------------------------------------------
describe('Architecture Guard: centralized IPC boundary (#6)', () => {
  it('forbids direct @tauri-apps/api/core imports across all .vue and src/utils/*.ts files', () => {
    const vueFiles = collectFilesRecursive(uiSrcDir, '.vue');
    const utilTsFiles = collectFilesRecursive(path.join(uiSrcDir, 'utils'), '.ts');
    expect(vueFiles.length).toBeGreaterThanOrEqual(15);
    expect(utilTsFiles.length).toBeGreaterThanOrEqual(5);

    const offenders: string[] = [];
    for (const filePath of [...vueFiles, ...utilTsFiles]) {
      const src = fs.readFileSync(filePath, 'utf8');
      if (/@tauri-apps\/api\/core/.test(src)) {
        offenders.push(path.relative(uiSrcDir, filePath));
      }
    }
    expect(offenders).toEqual([]);
  });
});

// ---------------------------------------------------------------------------
// 2. PictureCompareView.vue (#3, #20)
// ---------------------------------------------------------------------------
describe('PictureCompareView.vue (#3, #20)', () => {
  it('invokes compareImageMetadata in non-Tauri mode and renders EXIF metadata, orientation badge & animated frame controls', async () => {
    const tinyPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
    const cmpRes: ImageCompareResult = {
      left: {
        path: '/photos/anim_left.gif',
        width: 320,
        height: 240,
        format: 'GIF',
        colorType: 'Rgba8',
        fileSize: 4096,
        sha256: 'aaa111',
        dataUrl: tinyPng,
        exifOrientation: 6,
      },
      right: {
        path: '/photos/anim_right.gif',
        width: 320,
        height: 240,
        format: 'GIF',
        colorType: 'Rgba8',
        fileSize: 4200,
        sha256: 'bbb222',
        dataUrl: tinyPng,
        exifOrientation: 1,
      },
      diffDataUrl: tinyPng,
      stats: {
        totalPixels: 76800,
        mismatchedPixels: 42,
        mismatchPercent: 0.05,
        maxChannelDelta: 18,
        identical: false,
        sameDimensions: true,
        diffBbox: null,
      },
      leftFrameCount: 4,
      rightFrameCount: 4,
      activeFrameIndex: 0,
    };

    const metaRes: ImageMetadataCompare = {
      left: {
        path: '/photos/anim_left.gif',
        format: 'GIF',
        width: 320,
        height: 240,
        colorType: 'Rgba8',
        bitsPerPixel: 32,
        hasAlpha: true,
        fileSize: 4096,
        sha256: 'aaa111',
        exif: [{ key: 'Model', name: 'Camera Model', group: 'exif', value: 'Fujifilm X-T5' }],
        exifOrientation: 6,
      },
      right: {
        path: '/photos/anim_right.gif',
        format: 'GIF',
        width: 320,
        height: 240,
        colorType: 'Rgba8',
        bitsPerPixel: 32,
        hasAlpha: true,
        fileSize: 4200,
        sha256: 'bbb222',
        exif: [{ key: 'Model', name: 'Camera Model', group: 'exif', value: 'Sony A7IV' }],
        exifOrientation: 1,
      },
      rows: [
        {
          key: 'exif.Model',
          group: 'exif',
          label: 'Camera Model',
          left: 'Fujifilm X-T5',
          right: 'Sony A7IV',
          differs: true,
        },
        {
          key: 'exif.Orientation',
          group: 'exif',
          label: 'Orientation',
          left: '6 (Rotate 90 CW)',
          right: '1 (Normal)',
          differs: true,
        },
      ],
      differingRows: 2,
    };

    ipcMocks.compareImagesEx.mockImplementation(
      async (_l: string, _r: string, opts: { frameIndex?: number | null }) => ({
        ...cmpRes,
        activeFrameIndex: opts.frameIndex ?? 0,
      }),
    );
    ipcMocks.compareImageMetadata.mockResolvedValue(metaRes);

    const wrapper = trackMount(
      mount(PictureCompareView, {
        props: {
          leftPath: '/photos/anim_left.gif',
          rightPath: '/photos/anim_right.gif',
          defaultOptions: { showMetadata: true },
        },
      }),
    );
    await flushPromises();

    // Non-Tauri runtime still delegates metadata through ipc.ts
    expect(ipcMocks.compareImageMetadata).toHaveBeenCalledWith(
      '/photos/anim_left.gif',
      '/photos/anim_right.gif',
    );
    expect(wrapper.find('.pic-meta-drawer').exists()).toBe(true);
    expect(wrapper.find('.pic-meta-table').text()).toContain('Fujifilm X-T5');
    expect(wrapper.find('.pic-meta-table').text()).toContain('Sony A7IV');
    expect(wrapper.find('.meta-group-pill.exif').exists()).toBe(true);

    // EXIF auto-orientation badge & multi-frame controls
    expect(wrapper.find('[data-testid="exif-rotated-badge"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="picture-frame-controls"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="picture-frame-label"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="picture-frame-label"]').text()).toContain('4');

    // Stepping to next frame forwards frameIndex=1 to compareImagesEx
    await wrapper.find('[data-testid="btn-picture-next-frame"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.compareImagesEx).toHaveBeenLastCalledWith(
      '/photos/anim_left.gif',
      '/photos/anim_right.gif',
      expect.objectContaining({ frameIndex: 1 }),
    );
  });
});

// ---------------------------------------------------------------------------
// 3. HexCompareView.vue (#7, #21)
// ---------------------------------------------------------------------------
describe('HexCompareView.vue (#7, #21)', () => {
  it('routes aligned & positional scans through ipc.ts, displays truncation badge, inspects binary structure, and supports undo/redo', async () => {
    const scanSummary: HexScanSummary = {
      leftSize: 262144,
      rightSize: 262144,
      maxSize: 262144,
      diffBytes: 128,
      diffRanges: [{ startOffset: 0, length: 4 }],
      truncatedRanges: true,
    };
    const aligned: HexAlignedScan = {
      leftSize: 262144,
      rightSize: 262144,
      segments: [{ kind: 'replace', leftOffset: 0, leftLen: 16, rightOffset: 0, rightLen: 16 }],
      diffSegments: 1,
      leftDiffBytes: 16,
      rightDiffBytes: 16,
      resyncPoints: 3,
      truncated: true,
    };
    const dualSlice: HexDualSlice = {
      leftOffset: 0,
      rightOffset: 0,
      leftSize: 262144,
      rightSize: 262144,
      leftBytes: [0x7f, 0x45, 0x4c, 0x46, 0x02, 0x01, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0, 0],
      rightBytes: [0x7f, 0x45, 0x4c, 0x00, 0x02, 0x01, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0, 0],
    };
    const pageRes: HexPageResult = {
      offset: 0,
      pageSize: 16,
      leftSize: 262144,
      rightSize: 262144,
      leftBytes: dualSlice.leftBytes,
      rightBytes: dualSlice.rightBytes,
    };
    const structRep: BinaryStructureReport = {
      formatName: 'ELF64 Executable',
      fileSize: 262144,
      nodes: [
        {
          name: 'ELF Header',
          offset: 0,
          length: 64,
          valueDisplay: '64 B',
          fieldType: 'struct',
          children: [
            {
              name: 'e_ident.magic',
              offset: 0,
              length: 4,
              valueDisplay: '7F 45 4C 46',
              fieldType: 'bytes',
              children: [],
            },
          ],
        },
      ],
    };
    const editRes: HexEditResult = {
      path: '/bins/firmware_a.bin',
      oldSize: 262144,
      newSize: 262143,
      appliedOps: 1,
      sha256: 'deadbeef',
    };

    ipcMocks.scanHexDiff.mockResolvedValue(scanSummary);
    ipcMocks.scanHexAligned.mockResolvedValue(aligned);
    ipcMocks.readHexDualSlice.mockResolvedValue(dualSlice);
    ipcMocks.readHexPage.mockResolvedValue(pageRes);
    ipcMocks.inspectBinaryStructure.mockResolvedValue(structRep);
    ipcMocks.applyHexEdits.mockResolvedValue(editRes);

    const wrapper = trackMount(
      mount(HexCompareView, {
        props: {
          leftPath: '/bins/firmware_a.bin',
          rightPath: '/bins/firmware_b.bin',
          defaultOptions: { resyncEnabled: true },
        },
      }),
    );
    await flushPromises();

    // Streaming scan & aligned scan both route through ipc.ts with >64 KB sizes intact
    expect(ipcMocks.scanHexDiff).toHaveBeenCalledWith(
      '/bins/firmware_a.bin',
      '/bins/firmware_b.bin',
      expect.objectContaining({ onProgress: expect.any(Function) }),
    );
    expect(ipcMocks.scanHexAligned).toHaveBeenCalledWith(
      '/bins/firmware_a.bin',
      '/bins/firmware_b.bin',
      expect.objectContaining({ window: 1024, minMatch: 8, onProgress: expect.any(Function) }),
    );
    expect(wrapper.find('[data-testid="hex-scan-truncated"]').exists()).toBe(true);

    // Binary structure template drawer
    await wrapper.find('[data-testid="btn-hex-struct-template"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.inspectBinaryStructure).toHaveBeenCalledWith('/bins/firmware_a.bin');
    const drawer = wrapper.find('[data-testid="hex-struct-drawer"]');
    expect(drawer.exists()).toBe(true);
    expect(drawer.text()).toContain('ELF64 Executable');
    expect(drawer.text()).toContain('ELF Header');
    expect(drawer.text()).toContain('e_ident.magic');

    // Undo / Redo on two-nibble staged byte patch
    const undoBtn = wrapper.find('[data-testid="btn-hex-undo"]');
    const redoBtn = wrapper.find('[data-testid="btn-hex-redo"]');
    expect(undoBtn.attributes('disabled')).toBeDefined();
    expect(redoBtn.attributes('disabled')).toBeDefined();

    await wrapper.find('.session-view').trigger('keydown', { key: 'a' });
    await wrapper.find('.session-view').trigger('keydown', { key: 'b' });
    await flushPromises();
    expect(undoBtn.attributes('disabled')).toBeUndefined();
    expect(wrapper.text()).toContain('(1)');

    await undoBtn.trigger('click');
    await flushPromises();
    expect(undoBtn.attributes('disabled')).toBeDefined();
    expect(redoBtn.attributes('disabled')).toBeUndefined();

    await redoBtn.trigger('click');
    await flushPromises();
    expect(undoBtn.attributes('disabled')).toBeUndefined();
    expect(redoBtn.attributes('disabled')).toBeDefined();

    // Structural byte delete + undo/redo via applyHexEdits
    await wrapper.find('[data-testid="btn-hex-delete"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.applyHexEdits).toHaveBeenCalledWith('/bins/firmware_a.bin', [
      { kind: 'delete', offset: 1, length: 1 },
    ]);

    await undoBtn.trigger('click');
    await flushPromises();
    expect(ipcMocks.applyHexEdits).toHaveBeenLastCalledWith('/bins/firmware_a.bin', [
      { kind: 'insert', offset: 1, bytes: [0x7f] },
    ]);
  });
});

// ---------------------------------------------------------------------------
// 4. TableCompareView.vue (#15)
// ---------------------------------------------------------------------------
describe('TableCompareView.vue (#15)', () => {
  it('renders multi-sheet diff overview badges, toggles formula mode, and exposes structural row/col controls', async () => {
    const tableRes: TableCompareResult = {
      headers: ['SKU', 'Amount'],
      leftSheets: ['Summary', 'Revenue', 'Archive'],
      rightSheets: ['Summary', 'Revenue', 'Forecast'],
      activeLeftSheet: 'Summary',
      activeRightSheet: 'Summary',
      alignedByHeader: true,
      rows: [
        {
          rowIndex: 0,
          leftRowNo: 1,
          rightRowNo: 1,
          status: 'diff',
          keyLabel: 'CD-101',
          cells: [
            { left: 'CD-101', right: 'CD-101', equal: true },
            { left: '=SUM(B2:B5)', right: '=SUM(B2:B6)', equal: false },
          ],
        },
      ],
      stats: {
        totalRows: 1,
        sameRows: 0,
        diffRows: 1,
        leftOnlyRows: 0,
        rightOnlyRows: 0,
        diffCells: 1,
      },
    };

    const sheetsRes: SheetDiffSummary[] = [
      { sheetName: 'Summary', status: 'modified', diffRows: 2, leftRows: 10, rightRows: 10 },
      { sheetName: 'Revenue', status: 'equal', diffRows: 0, leftRows: 8, rightRows: 8 },
      { sheetName: 'Archive', status: 'leftOnly', diffRows: 0, leftRows: 4, rightRows: 0 },
      { sheetName: 'Forecast', status: 'rightOnly', diffRows: 0, leftRows: 0, rightRows: 5 },
    ];

    const structEditRes: TableEditResult = {
      path: '/sheets/q1_v1.xlsx',
      sheetName: 'Summary',
      appliedEdits: 1,
      rowCount: 2,
      colCount: 2,
    };

    ipcMocks.compareTableFiles.mockResolvedValue(tableRes);
    ipcMocks.compareWorkbookSheets.mockResolvedValue(sheetsRes);
    ipcMocks.applyTableStructuralEdits.mockResolvedValue(structEditRes);

    const wrapper = trackMount(
      mount(TableCompareView, {
        props: {
          leftPath: '/sheets/q1_v1.xlsx',
          rightPath: '/sheets/q1_v2.xlsx',
        },
      }),
    );
    await flushPromises();

    // Multi-sheet overview strip & status badges
    expect(ipcMocks.compareWorkbookSheets).toHaveBeenCalledWith(
      '/sheets/q1_v1.xlsx',
      '/sheets/q1_v2.xlsx',
      expect.objectContaining({ compareFormulas: false }),
    );
    const overview = wrapper.find('[data-testid="table-sheet-overview"]');
    expect(overview.exists()).toBe(true);
    expect(wrapper.find('[data-testid="sheet-tab-Summary"]').text()).toContain('(2)');
    expect(wrapper.find('[data-testid="sheet-tab-Revenue"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="sheet-tab-Archive"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="sheet-tab-Forecast"]').exists()).toBe(true);

    // Structural row/col editing controls render for .xlsx
    expect(wrapper.find('[data-testid="select-table-struct-side"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-table-insert-row"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-table-delete-row"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-table-insert-col"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-table-delete-col"]').exists()).toBe(true);

    // Toggle Formula Comparison Mode -> triggers compareTableFiles with compareFormulas: true
    const formulaBtn = wrapper.find('[data-testid="btn-table-compare-formulas"]');
    await formulaBtn.trigger('click');
    await flushPromises();
    expect(formulaBtn.attributes('aria-pressed')).toBe('true');
    expect(ipcMocks.compareTableFiles).toHaveBeenLastCalledWith(
      '/sheets/q1_v1.xlsx',
      '/sheets/q1_v2.xlsx',
      expect.objectContaining({ compareFormulas: true }),
    );

    // Structural insert row routes to applyTableStructuralEdits
    await wrapper.find('[data-testid="btn-table-insert-row"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.applyTableStructuralEdits).toHaveBeenCalledWith(
      '/sheets/q1_v1.xlsx',
      'Summary',
      [expect.objectContaining({ kind: 'insertRow' })],
    );
  });
});

// ---------------------------------------------------------------------------
// 5. TextCompareView.vue & TextMergeView.vue (#22)
// ---------------------------------------------------------------------------
describe('TextCompareView.vue & TextMergeView.vue (#22)', () => {
  it('TextCompareView exposes Histogram algorithm and Replacement Equivalence Rules popover', async () => {
    const diffRes: TextDiffResult = {
      rows: [
        {
          rowIndex: 0,
          kind: 'equal',
          hunkId: null,
          leftLineNo: 1,
          rightLineNo: 1,
          leftText: 'const version = 1;',
          rightText: 'const version = 1;',
        },
        {
          rowIndex: 1,
          kind: 'changed',
          hunkId: 0,
          leftLineNo: 2,
          rightLineNo: 2,
          leftText: 'legacyCall();',
          rightText: 'modernCall();',
        },
      ],
      hunks: [
        {
          id: 0,
          startRow: 1,
          endRow: 1,
          leftStartLine: 2,
          leftLineCount: 1,
          rightStartLine: 2,
          rightLineCount: 1,
          kind: 'changed',
        },
      ],
      stats: {
        totalRows: 2,
        sameLines: 1,
        unimportantLines: 0,
        changedLines: 1,
        leftOnlyLines: 0,
        rightOnlyLines: 0,
        totalHunks: 1,
      },
    };
    ipcMocks.diffTexts.mockResolvedValue(diffRes);

    const wrapper = trackMount(
      mount(TextCompareView, {
        props: {
          leftPath: '',
          rightPath: '',
          initialLeftText: 'const version = 1;\nlegacyCall();\n',
          initialRightText: 'const version = 1;\nmodernCall();\n',
        },
      }),
    );
    await flushPromises();

    // Open Rules drawer and assert Histogram option is selectable
    const rulesBtn = wrapper
      .findAll('.session-toolbar button')
      .find((b) => /Rules|比较规则/i.test(b.text()));
    expect(rulesBtn).toBeDefined();
    await rulesBtn!.trigger('click');
    await flushPromises();

    const algoSelect = wrapper.find('[data-testid="select-diff-algorithm"]');
    expect(algoSelect.exists()).toBe(true);
    const algoValues = algoSelect.findAll('option').map((o) => o.attributes('value'));
    expect(algoValues).toContain('histogram');

    await algoSelect.setValue('histogram');
    await flushPromises();
    expect(ipcMocks.diffTexts).toHaveBeenLastCalledWith(
      expect.any(String),
      expect.any(String),
      expect.objectContaining({ algorithm: 'histogram' }),
    );

    // Open Replacements popover and add a rule
    await wrapper.find('[data-testid="btn-replacements-menu"]').trigger('click');
    await flushPromises();
    const popover = wrapper.find('[data-testid="replacements-popover"]');
    expect(popover.exists()).toBe(true);

    await popover.find('[data-testid="replacement-left-input"]').setValue('legacyCall');
    await popover.find('[data-testid="replacement-right-input"]').setValue('modernCall');
    await popover.find('[data-testid="btn-add-replacement"]').trigger('click');
    await flushPromises();

    expect(popover.find('[data-testid="btn-remove-replacement-0"]').exists()).toBe(true);
    expect(ipcMocks.diffTexts).toHaveBeenLastCalledWith(
      expect.any(String),
      expect.any(String),
      expect.objectContaining({
        replacements: [{ leftPattern: 'legacyCall', rightPattern: 'modernCall', isRegex: false }],
      }),
    );
  });

  it('TextMergeView renders syntax-highlighted code rows and interactive conflict minimap', async () => {
    const mergeRes: ThreeWayMergeResult = {
      hunks: [
        {
          id: 0,
          kind: 'equal',
          resolution: 'autoMerged',
          baseStart: 1,
          leftStart: 1,
          rightStart: 1,
          baseLines: ['const app = "cleardiff";'],
          leftLines: ['const app = "cleardiff";'],
          rightLines: ['const app = "cleardiff";'],
          mergedLines: ['const app = "cleardiff";'],
        },
        {
          id: 1,
          kind: 'conflict',
          resolution: 'unresolved',
          baseStart: 2,
          leftStart: 2,
          rightStart: 2,
          baseLines: ['export const retries = 3;'],
          leftLines: ['export const retries = 5;'],
          rightLines: ['export const retries = 8;'],
          mergedLines: ['export const retries = 3;'],
        },
      ],
      mergedText: 'const app = "cleardiff";\nexport const retries = 3;',
      conflictCount: 1,
      autoMergedCount: 0,
    };
    ipcMocks.mergeThreeWayEx.mockResolvedValue(mergeRes);

    const wrapper = trackMount(
      mount(TextMergeView, {
        props: {
          leftPath: '',
          basePath: '',
          rightPath: '',
          outputPath: '/workspace/service.ts',
          initialLeftText: 'const app = "cleardiff";\nexport const retries = 5;\n',
          initialBaseText: 'const app = "cleardiff";\nexport const retries = 3;\n',
          initialRightText: 'const app = "cleardiff";\nexport const retries = 8;\n',
        },
      }),
    );
    await flushPromises();

    // Syntax highlighting token classes rendered inside merge panes
    const kwSpans = wrapper.findAll('.mh-code .tok-kw');
    expect(kwSpans.length).toBeGreaterThan(0);
    expect(kwSpans.some((s) => s.text() === 'const' || s.text() === 'export')).toBe(true);
    expect(wrapper.findAll('.mh-code .tok-num').length).toBeGreaterThan(0);

    // Interactive conflict/diff minimap and marker for conflict hunk #1
    expect(wrapper.find('[data-testid="merge-minimap"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="merge-minimap-marker-1"]').exists()).toBe(true);
  });
});

// ---------------------------------------------------------------------------
// 6. PatchApplyView.vue (#18)
// ---------------------------------------------------------------------------
describe('PatchApplyView.vue (#18)', () => {
  it('switches to directory batch mode, invokes applyPatchToDirectory on dry-run, and renders per-file results', async () => {
    const samplePatch = [
      '--- a/src/a.ts',
      '+++ b/src/a.ts',
      '@@ -1,1 +1,1 @@',
      '-export const oldVal = 1;',
      '+export const newVal = 2;',
    ].join('\n');

    const parsedPatch: UnifiedPatch = {
      files: [
        {
          oldPath: 'src/a.ts',
          newPath: 'src/a.ts',
          isNewFile: false,
          isDeletedFile: false,
          header: [],
          hunks: [
            {
              oldStart: 1,
              oldCount: 1,
              newStart: 1,
              newCount: 1,
              section: '',
              lines: [
                { kind: 'remove', text: 'export const oldVal = 1;', noNewline: false },
                { kind: 'add', text: 'export const newVal = 2;', noNewline: false },
              ],
            },
          ],
        },
      ],
    };
    const singleApplyRes: PatchApplyResult = {
      output: 'export const newVal = 2;\n',
      appliedHunks: [],
      rejectedHunks: [],
      totalHunks: 1,
      maxOffset: 0,
      maxFuzz: 0,
      clean: true,
      endsWithNewline: true,
    };
    const batchRes: DirectoryPatchResult = {
      rootDir: '/workspace/project-root',
      dryRun: true,
      reverse: false,
      clean: true,
      applied: false,
      rolledBack: false,
      filesTotal: 2,
      filesSucceeded: 2,
      filesFailed: 0,
      files: [
        {
          path: 'src/a.ts',
          action: 'modify',
          appliedHunks: 1,
          rejectedHunks: 0,
          clean: true,
          message: 'dry-run ok',
        },
        {
          path: 'src/b.ts',
          action: 'create',
          appliedHunks: 1,
          rejectedHunks: 0,
          clean: true,
          message: 'created in preview',
        },
      ],
    };

    ipcMocks.parseUnifiedPatch.mockResolvedValue(parsedPatch);
    ipcMocks.applyPatchText.mockResolvedValue(singleApplyRes);
    ipcMocks.applyPatchToDirectory.mockResolvedValue(batchRes);

    const wrapper = trackMount(
      mount(PatchApplyView, {
        props: {
          leftPath: '',
          rightPath: '',
          initialPatchText: samplePatch,
        },
      }),
    );
    await flushPromises();

    await wrapper.find('[data-testid="btn-patch-mode-dir"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="patch-rollback-notice"]').exists()).toBe(true);

    const dirInput = wrapper.find('[data-testid="patch-target-dir-input"]');
    await dirInput.setValue('/workspace/project-root');
    await wrapper.find('[data-testid="btn-patch-batch-dry-run"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.applyPatchToDirectory).toHaveBeenCalledWith(
      '/workspace/project-root',
      samplePatch,
      true,
      false,
    );
    const resultsPanel = wrapper.find('[data-testid="patch-batch-results"]');
    expect(resultsPanel.exists()).toBe(true);
    expect(resultsPanel.text()).toContain('src/a.ts');
    expect(resultsPanel.text()).toContain('src/b.ts');
    expect(resultsPanel.findAll('tbody tr').length).toBe(2);
  });
});

// ---------------------------------------------------------------------------
// 7. FolderSyncView.vue & FolderMergeView.vue (#9, #24)
// ---------------------------------------------------------------------------
describe('FolderSyncView.vue & FolderMergeView.vue in HarmonyOS runtime (#9, #24)', () => {
  function enableSimulatedHarmonyRuntime() {
    const win = window as AugmentedWindow;
    delete win.__TAURI_INTERNALS__;
    win.__CLEARDIFF_HARMONY__ = {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.8.0',
    };
  }

  it('FolderSyncView enables safe Trash on HarmonyOS and forwards backupDir to executeFolderSync', async () => {
    enableSimulatedHarmonyRuntime();

    const storeData: SessionStoreData = {
      sessions: [],
      recents: [],
      preferences: {
        locale: 'en',
        theme: 'light',
        fontSize: 13,
        tabSize: 4,
        showLineNumbers: true,
        showWhitespace: false,
        wordWrap: false,
        confirmBeforeDelete: false,
        timestampToleranceSecs: 2,
        permanentDelete: false,
      },
    };
    const syncPlan: SyncPlan = {
      preset: 'updateLeftToRight',
      leftRoot: '/harmony/src',
      rightRoot: '/harmony/dst',
      items: [
        {
          relPath: 'docs/spec.md',
          isDir: false,
          action: 'copyLeftToRight',
          enabled: true,
          size: 512,
          reason: 'Left newer',
        },
      ],
      copyToRightCount: 1,
      copyToLeftCount: 0,
      deleteLeftCount: 0,
      deleteRightCount: 0,
      conflictCount: 0,
      totalTransferBytes: 512,
    };
    const syncReport: SyncExecutionReport = {
      copiedFiles: 1,
      deletedItems: 0,
      skippedItems: 0,
      bytesTransferred: 512,
      backedUpCount: 1,
      errors: [],
    };

    ipcMocks.loadSessionStore.mockResolvedValue(storeData);
    ipcMocks.planFolderSync.mockResolvedValue(syncPlan);
    ipcMocks.executeFolderSync.mockResolvedValue(syncReport);

    const wrapper = trackMount(
      mount(FolderSyncView, {
        props: {
          leftPath: '/harmony/src',
          rightPath: '/harmony/dst',
          confirmBeforeDelete: false,
          permanentDelete: false,
        },
      }),
    );
    await flushPromises();

    // HarmonyOS must NOT force permanent delete (Trash is enabled by default)
    const permCheckbox = wrapper.find('.session-toolbar .sync-del-mode input[type="checkbox"]');
    expect(permCheckbox.exists()).toBe(true);
    expect((permCheckbox.element as HTMLInputElement).checked).toBe(false);
    expect(wrapper.find('.sync-summary').text()).toContain('Trash');
    expect(wrapper.find('.sync-summary').text()).not.toContain('no Trash');

    // Provide backup directory and execute sync
    const backupInput = wrapper.find('[data-testid="sync-backup-dir-input"]');
    await backupInput.setValue('/harmony/sync-backups');
    await backupInput.trigger('change');
    await wrapper.find('.session-toolbar button.btn.primary').trigger('click');
    await flushPromises();

    expect(ipcMocks.executeFolderSync).toHaveBeenCalledWith(
      '/harmony/src',
      '/harmony/dst',
      syncPlan.items,
      {
        permanentDelete: false,
        backupDir: '/harmony/sync-backups',
        syncPermissions: false,
        verifyAfterCopy: false,
      },
    );
  });

  it('FolderMergeView enables safe Trash on HarmonyOS and passes useTrash: true to executeFolderMerge', async () => {
    enableSimulatedHarmonyRuntime();

    const mergePlan: FolderMergePlan = {
      leftRoot: '/harmony/left',
      baseRoot: '/harmony/base',
      rightRoot: '/harmony/right',
      permanentDelete: false,
      entries: [
        {
          relPath: 'obsolete.txt',
          name: 'obsolete.txt',
          parentRel: '',
          depth: 0,
          isDir: false,
          status: 'deletedLeft',
          action: 'delete',
          left: null,
          base: {
            fullPath: '/harmony/base/obsolete.txt',
            size: 120,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: false,
          },
          right: {
            fullPath: '/harmony/right/obsolete.txt',
            size: 120,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: false,
          },
          isText: true,
        },
      ],
      stats: {
        totalFiles: 1,
        unchanged: 0,
        changedLeft: 0,
        changedRight: 0,
        changedBothSame: 0,
        conflicts: 0,
        addedLeft: 0,
        addedRight: 0,
        addedBothSame: 0,
        deletedLeft: 1,
        deletedRight: 0,
        deletedBoth: 0,
        autoMergeableConflicts: 0,
        elapsedMs: 4,
      },
    };
    const mergeExecResult: FolderMergeExecutionResult = {
      outputRoot: '/harmony/out',
      writtenFiles: 0,
      autoMergedFiles: 0,
      deletedItems: 1,
      createdDirs: 0,
      skippedItems: 0,
      bytesWritten: 0,
      conflicts: [],
      errors: [],
    };

    ipcMocks.compareFoldersThreeWay.mockResolvedValue(mergePlan);
    ipcMocks.executeFolderMerge.mockResolvedValue(mergeExecResult);

    const wrapper = trackMount(
      mount(FolderMergeView, {
        props: {
          leftPath: '/harmony/left',
          basePath: '/harmony/base',
          rightPath: '/harmony/right',
          outputPath: '/harmony/out',
        },
      }),
    );
    await flushPromises();

    // Open merge confirm modal
    await wrapper.find('.session-toolbar button.btn.primary').trigger('click');
    await flushPromises();

    // HarmonyOS allows optional permanent delete checkbox (not forced permanent warning!)
    const optionalPermCheck = wrapper.find('.fm-confirm label.fm-check input[type="checkbox"]');
    expect(optionalPermCheck.exists()).toBe(true);
    expect((optionalPermCheck.element as HTMLInputElement).checked).toBe(false);

    // Confirm merge -> verify useTrash: true is forwarded
    await wrapper.find('.fm-confirm .modal-footer button.btn.primary').trigger('click');
    await flushPromises();
    expect(ipcMocks.executeFolderMerge).toHaveBeenCalledWith(
      expect.objectContaining({ leftRoot: '/harmony/left' }),
      '/harmony/out',
      { useTrash: true },
    );
  });
});

// ---------------------------------------------------------------------------
// 8. GitCompareView.vue (#19)
// ---------------------------------------------------------------------------
describe('GitCompareView.vue (#19)', () => {
  it('submits staged commits, toggles stash panel, and displays LFS pointer badge', async () => {
    const win = window as AugmentedWindow;
    win.__TAURI_INTERNALS__ = {};

    const repoInfo: GitRepoInfo = {
      repoRoot: '/repo/cleardiff',
      currentBranch: 'main',
      headShortSha: 'abc1234',
      isDirty: true,
      localBranches: ['main'],
      remoteBranches: ['origin/main'],
      tags: ['v1.7.0'],
      commits: [
        {
          hash: 'abc1234567890',
          shortHash: 'abc1234',
          author: 'Dev',
          date: '2026-12-28',
          subject: 'initial',
        },
      ],
      stashes: [
        {
          reference: 'stash@{0}',
          branch: 'main',
          subject: 'WIP parser tuning',
          date: '2026-12-28',
        },
      ],
      conflictFiles: [],
    };
    const cmpRes: GitCompareResult = {
      repoRoot: '/repo/cleardiff',
      leftRef: 'HEAD',
      rightRef: '__WORKING_TREE__',
      files: [
        {
          path: 'assets/model.onnx',
          status: 'modified',
          additions: 2,
          deletions: 1,
          isBinary: false,
          isLfsPointer: true,
          lfsOid: 'sha256:0123456789abcdef',
          lfsSize: 4194304,
        },
      ],
      commits: repoInfo.commits,
      stats: {
        totalFiles: 1,
        added: 0,
        modified: 1,
        deleted: 0,
        renamed: 0,
        typeChanged: 0,
        totalAdditions: 2,
        totalDeletions: 1,
      },
    };
    const statusEntries: GitStatusEntry[] = [
      {
        path: 'assets/model.onnx',
        indexStatus: 'M',
        worktreeStatus: ' ',
        isStaged: true,
        hasUnstaged: false,
        isUntracked: false,
        isConflicted: false,
      },
    ];
    const docStub: TextFileDocument = {
      path: 'assets/model.onnx',
      fileName: 'model.onnx',
      content: 'version https://git-lfs.github.com/spec/v1\noid sha256:0123456789abcdef\nsize 4194304\n',
      encoding: 'UTF-8',
      hasBom: false,
      lineEnding: 'LF',
      byteSize: 88,
      lineCount: 3,
      language: 'plaintext',
      isBinary: false,
      readOnly: false,
    };
    const commitRes: GitCommitResult = {
      hash: 'def5678901234',
      shortHash: 'def5678',
      branch: 'main',
      summary: 'feat: commit staged model pointer',
      amended: false,
    };
    const diffRes: TextDiffResult = {
      rows: [],
      hunks: [],
      stats: {
        totalRows: 0,
        sameLines: 0,
        unimportantLines: 0,
        changedLines: 0,
        leftOnlyLines: 0,
        rightOnlyLines: 0,
        totalHunks: 0,
      },
    };

    ipcMocks.inspectGitRepo.mockResolvedValue(repoInfo);
    ipcMocks.compareGitRefs.mockResolvedValue(cmpRes);
    ipcMocks.compareGitRefsMergeBase.mockResolvedValue(cmpRes);
    ipcMocks.getGitStatusEntries.mockResolvedValue(statusEntries);
    ipcMocks.gitListSubmodules.mockResolvedValue([]);
    ipcMocks.readGitFileContent.mockResolvedValue(docStub);
    ipcMocks.gitCommitStaged.mockResolvedValue(commitRes);
    ipcMocks.diffTexts.mockResolvedValue(diffRes);

    const wrapper = trackMount(
      mount(GitCompareView, {
        props: {
          leftPath: '/repo/cleardiff',
          rightPath: 'HEAD..__WORKING_TREE__',
        },
      }),
    );
    await flushPromises();

    // LFS pointer badge renders on LFS pointer files
    expect(wrapper.find('[data-testid="git-lfs-badge"]').exists()).toBe(true);

    // Commit panel submits gitCommitStaged
    const commitPanel = wrapper.find('[data-testid="git-commit-panel"]');
    expect(commitPanel.exists()).toBe(true);
    await commitPanel.find('[data-testid="git-commit-message"]').setValue('feat: commit staged model pointer');
    await commitPanel.find('[data-testid="btn-git-commit"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitCommitStaged).toHaveBeenCalledWith(
      '/repo/cleardiff',
      'feat: commit staged model pointer',
      false,
    );

    // Stash toggle opens git-stash-panel with apply/pop/drop actions
    await wrapper.find('[data-testid="btn-git-stash-toggle"]').trigger('click');
    await flushPromises();
    const stashPanel = wrapper.find('[data-testid="git-stash-panel"]');
    expect(stashPanel.exists()).toBe(true);
    expect(stashPanel.text()).toContain('stash@{0}');
    expect(stashPanel.find('[data-testid="btn-git-stash-apply"]').exists()).toBe(true);
    expect(stashPanel.find('[data-testid="btn-git-stash-pop"]').exists()).toBe(true);
    expect(stashPanel.find('[data-testid="btn-git-stash-drop"]').exists()).toBe(true);
  });
});

// ---------------------------------------------------------------------------
// 9. LicenseCheckoutModal.vue (#25, #26)
// ---------------------------------------------------------------------------
describe('LicenseCheckoutModal.vue (#25, #26)', () => {
  it('toggles USD currency with international payment buttons and switches to Self-Service Recovery panel', async () => {
    const wrapper = trackMount(
      mount(LicenseCheckoutModal, {
        props: { open: true },
      }),
    );
    await flushPromises();

    // Initial CNY plan rendered
    expect(wrapper.find('[data-testid="checkout-plan-pro_lifetime"]').exists()).toBe(true);

    // Switch to USD -> USD plan & Stripe/Paddle/PayPal payment buttons appear
    await wrapper.find('[data-testid="checkout-currency-usd"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="checkout-plan-pro_lifetime_usd"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="pay-method-stripe"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="pay-method-stripe"]').classes()).toContain('active');
    expect(wrapper.find('[data-testid="pay-method-paddle"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="pay-method-paypal"]').exists()).toBe(true);

    // Switch to Self-Service tab -> self-service-panel renders with email/code/recover controls
    await wrapper.find('[data-testid="btn-self-service-tab"]').trigger('click');
    await flushPromises();
    const ssPanel = wrapper.find('[data-testid="self-service-panel"]');
    expect(ssPanel.exists()).toBe(true);
    expect(ssPanel.find('[data-testid="self-service-email-input"]').exists()).toBe(true);
    expect(ssPanel.find('[data-testid="btn-self-service-send-code"]').exists()).toBe(true);
    expect(ssPanel.find('[data-testid="self-service-code-input"]').exists()).toBe(true);
    expect(ssPanel.find('[data-testid="btn-self-service-recover"]').exists()).toBe(true);
  });

  it('auto-switches to Mac App Store (StoreKit 2) and hides external URLs, QR & .cdlic checkout', async () => {
    const masProducts: StoreKitProduct[] = [
      {
        productId: 'cn.fwpt.cleardiff.pro.lifetime',
        displayName: 'ClearDiff Pro Lifetime',
        description: 'Unlock all Pro features permanently',
        displayPrice: '$12.99',
        currencyCode: 'USD',
        productType: 'nonConsumable',
        isAvailable: true,
      },
    ];
    const masEntitlement: StoreKitEntitlementStatus = {
      isMasBuild: true,
      storeAvailable: true,
      receiptPresent: false,
      receiptValidFormat: false,
      entitled: false,
      isLifetime: false,
      status: 'not_purchased',
      products: masProducts,
    };
    ipcMocks.storekitEntitlementStatus.mockResolvedValue(masEntitlement);
    ipcMocks.storekitQueryProducts.mockResolvedValue(masProducts);

    const wrapper = trackMount(
      mount(LicenseCheckoutModal, {
        props: { open: true, distributionChannel: 'macAppStore' },
      }),
    );
    await flushPromises();

    expect(ipcMocks.storekitEntitlementStatus).toHaveBeenCalledTimes(1);
    expect(ipcMocks.storekitQueryProducts).toHaveBeenCalledTimes(1);
    expect(wrapper.find('[data-testid="mas-iap-checkout"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-mas-iap-buy-cn.fwpt.cleardiff.pro.lifetime"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-mas-iap-restore"]').exists()).toBe(true);

    // Strictly zero direct-payment / external portal / QR / .cdlic UI exposed in MAS mode
    expect(wrapper.find('[data-testid="checkout-currency-cny"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="pay-method-wechat"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="btn-self-service-tab"]').exists()).toBe(false);
    expect(wrapper.text()).not.toContain('.cdlic');
    expect(wrapper.text()).not.toContain('fwpt.cn');
  });

  it('auto-switches to HarmonyOS Huawei IAP (products + disabled free/offline fallback)', async () => {
    const win = window as AugmentedWindow;
    delete win.__TAURI_INTERNALS__;
    win.__CLEARDIFF_HARMONY__ = {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.9.0',
    };

    const iapStatus: HuaweiIapStatusDto = {
      enabled: true,
      status: 'ready',
      proYearlyId: 'cn.fwpt.cleardiff.pro.yearly',
      proLifetimeId: 'cn.fwpt.cleardiff.pro.lifetime',
      message: '',
    };
    const iapProducts: HuaweiIapQueryResult = {
      ok: true,
      enabled: true,
      status: 'ready',
      products: [
        {
          productId: 'cn.fwpt.cleardiff.pro.lifetime',
          productType: 1,
          name: 'ClearDiff Pro Lifetime',
          description: 'AppGallery permanent unlock',
          localPrice: '¥79.00',
          currency: 'CNY',
          isAvailable: true,
        },
      ],
      message: '',
    };
    ipcMocks.getHuaweiIapStatus.mockResolvedValue(iapStatus);
    ipcMocks.listHuaweiIapProducts.mockResolvedValue(iapProducts);

    const wrapper = trackMount(
      mount(LicenseCheckoutModal, {
        props: { open: true },
      }),
    );
    await flushPromises();

    expect(ipcMocks.getHuaweiIapStatus).toHaveBeenCalledTimes(1);
    expect(ipcMocks.listHuaweiIapProducts).toHaveBeenCalledTimes(1);
    expect(wrapper.find('[data-testid="harmony-iap-checkout"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-huawei-iap-buy-cn.fwpt.cleardiff.pro.lifetime"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="btn-huawei-iap-restore"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="checkout-currency-cny"]').exists()).toBe(false);

    // Fallback check when Huawei IAP is disabled -> renders 100% free offline edition notice
    ipcMocks.getHuaweiIapStatus.mockResolvedValue({
      enabled: false,
      status: 'disabled',
      proYearlyId: '',
      proLifetimeId: '',
      message: '',
    });
    const fallbackWrapper = trackMount(
      mount(LicenseCheckoutModal, {
        props: { open: true },
      }),
    );
    await flushPromises();
    expect(fallbackWrapper.find('[data-testid="harmony-free-offline-notice"]').exists()).toBe(true);
  });
});

// ---------------------------------------------------------------------------
// 10. RegistryCompareView.vue (v1.9.0)
// ---------------------------------------------------------------------------
describe('RegistryCompareView.vue (v1.9.0)', () => {
  it('renders .reg inputs & live hives dropdown, compares sources, filters diff rows, and applies edits via applyRegEdits', async () => {
    const regResult: RegCompareResult = {
      leftSource: 'C:\\reg\\baseline.reg',
      rightSource: 'C:\\reg\\current.reg',
      leftIsLive: false,
      rightIsLive: false,
      totalKeys: 2,
      diffKeys: 2,
      equalValues: 1,
      modifiedValues: 1,
      leftOnlyValues: 1,
      rightOnlyValues: 0,
      keyPaths: [
        'HKEY_CURRENT_USER\\Software\\ClearDiff\\Prefs',
        'HKEY_CURRENT_USER\\Software\\ClearDiff\\Legacy',
      ],
      rows: [
        {
          keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiff\\Prefs',
          valueName: 'Theme',
          status: 'modified',
          left: { name: 'Theme', valueType: 'string', dataDisplay: 'light', rawHex: '' },
          right: { name: 'Theme', valueType: 'string', dataDisplay: 'dark', rawHex: '' },
        },
        {
          keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiff\\Prefs',
          valueName: 'FontSize',
          status: 'equal',
          left: { name: 'FontSize', valueType: 'dword', dataDisplay: '0x0000000d (13)', rawHex: '0d,00,00,00' },
          right: { name: 'FontSize', valueType: 'dword', dataDisplay: '0x0000000d (13)', rawHex: '0d,00,00,00' },
        },
        {
          keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiff\\Legacy',
          valueName: 'OldFlag',
          status: 'leftOnly',
          left: { name: 'OldFlag', valueType: 'dword', dataDisplay: '0x00000001 (1)', rawHex: '01,00,00,00' },
          right: null,
        },
      ],
    };

    ipcMocks.listLiveRegistryHives.mockResolvedValue(['HKEY_CURRENT_USER', 'HKEY_LOCAL_MACHINE']);
    ipcMocks.compareRegistrySources.mockResolvedValue(regResult);
    ipcMocks.applyRegEdits.mockResolvedValue(1);

    const wrapper = trackMount(
      mount(RegistryCompareView, {
        props: {
          leftPath: '',
          rightPath: '',
        },
      }),
    );
    await flushPromises();

    // Dual .reg inputs and live Windows registry hive dropdowns render
    const leftInput = wrapper.find('[data-testid="reg-left-input"]');
    const rightInput = wrapper.find('[data-testid="reg-right-input"]');
    const leftHiveSelect = wrapper.find('[data-testid="reg-left-hive-select"]');
    const rightHiveSelect = wrapper.find('[data-testid="reg-right-hive-select"]');
    expect(leftInput.exists()).toBe(true);
    expect(rightInput.exists()).toBe(true);
    expect(leftHiveSelect.exists()).toBe(true);
    expect(rightHiveSelect.exists()).toBe(true);
    expect(leftHiveSelect.text()).toContain('HKCU\\Software');

    // Enter two .reg paths and trigger compareRegistrySources
    await leftInput.setValue('C:\\reg\\baseline.reg');
    await rightInput.setValue('C:\\reg\\current.reg');
    await wrapper.find('[data-testid="btn-reg-compare"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.compareRegistrySources).toHaveBeenCalledWith(
      'C:\\reg\\baseline.reg',
      'C:\\reg\\current.reg',
      4,
    );
    expect(wrapper.find('[data-testid="reg-stats-bar"]').exists()).toBe(true);
    expect(wrapper.findAll('[data-testid="reg-value-table"] tbody tr.reg-row').length).toBe(3);

    // Filter rows to Diff Only -> excludes equal FontSize row
    const diffOnlyBtn = wrapper
      .findAll('.reg-filter-group button')
      .find((b) => /Diff Only|仅差异/i.test(b.text()));
    expect(diffOnlyBtn).toBeDefined();
    await diffOnlyBtn!.trigger('click');
    await flushPromises();
    expect(wrapper.findAll('[data-testid="reg-value-table"] tbody tr.reg-row').length).toBe(2);

    // Filter rows to Modified -> isolates Theme row
    const modifiedBtn = wrapper
      .findAll('.reg-filter-group button')
      .find((b) => /Modified|已修改/i.test(b.text()));
    expect(modifiedBtn).toBeDefined();
    await modifiedBtn!.trigger('click');
    await flushPromises();
    const modRows = wrapper.findAll('[data-testid="reg-value-table"] tbody tr.reg-row');
    expect(modRows.length).toBe(1);
    expect(modRows[0].text()).toContain('Theme');

    // Copy Left -> Right calls applyRegEdits on right target
    const copyLrBtn = modRows[0].findAll('.reg-sync-btns button')[0];
    await copyLrBtn.trigger('click');
    await flushPromises();
    expect(ipcMocks.applyRegEdits).toHaveBeenCalledWith('C:\\reg\\current.reg', [
      {
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiff\\Prefs',
        valueName: 'Theme',
        valueType: 'string',
        dataDisplay: 'light',
        deleteValue: false,
      },
    ]);

    // Open Add Value modal and save a new DWORD value via applyRegEdits
    await wrapper.find('[data-testid="btn-reg-add-value"]').trigger('click');
    await flushPromises();
    const editForm = wrapper.find('form.reg-edit-form');
    expect(editForm.exists()).toBe(true);
    await editForm.find('input[placeholder="@"]').setValue('MaxWorkers');
    await editForm.find('select.mono').setValue('dword');
    await editForm.find('textarea.reg-edit-textarea').setValue('0x00000008');
    await editForm.trigger('submit.prevent');
    await flushPromises();

    expect(ipcMocks.applyRegEdits).toHaveBeenLastCalledWith('C:\\reg\\current.reg', [
      expect.objectContaining({
        keyPath: 'HKEY_CURRENT_USER\\Software\\ClearDiff\\Prefs',
        valueName: 'MaxWorkers',
        valueType: 'dword',
        dataDisplay: '0x00000008',
        deleteValue: false,
        deleteKey: false,
      }),
    ]);
  });
});

// ---------------------------------------------------------------------------
// 11. TextCompareView.vue (v1.9.0: Line Details, 2-Way Merge, Text Edit, Large Text Write-Back)
// ---------------------------------------------------------------------------
describe('TextCompareView.vue (v1.9.0)', () => {
  it('renders Line Details ruler (computeLineDetailAlignment) and 2-Way Merge drawer (mergeTwoWayLines)', async () => {
    const diffRes: TextDiffResult = {
      rows: [
        {
          rowIndex: 0,
          kind: 'changed',
          hunkId: 0,
          leftLineNo: 1,
          rightLineNo: 1,
          leftText: 'hello\u200Bworld',
          rightText: 'hello world',
        },
      ],
      hunks: [
        {
          id: 0,
          startRow: 0,
          endRow: 0,
          leftStartLine: 1,
          leftLineCount: 1,
          rightStartLine: 1,
          rightLineCount: 1,
          kind: 'changed',
        },
      ],
      stats: {
        totalRows: 1,
        sameLines: 0,
        unimportantLines: 0,
        changedLines: 1,
        leftOnlyLines: 0,
        rightOnlyLines: 0,
        totalHunks: 1,
      },
    };
    const alignment: LineDetailAlignment = {
      leftChars: [
        { ch: 'h', codepoint: 0x68, utf8Hex: '68', changed: false, invisibleTag: null },
        { ch: '\u200B', codepoint: 0x200b, utf8Hex: 'E2 80 8B', changed: true, invisibleTag: 'ZWSP' },
      ],
      rightChars: [
        { ch: 'h', codepoint: 0x68, utf8Hex: '68', changed: false, invisibleTag: null },
        { ch: ' ', codepoint: 0x20, utf8Hex: '20', changed: true, invisibleTag: null },
      ],
      leftHexBytes: [
        { byte: 0x68, hex: '68', ascii: 'h', changed: false },
        { byte: 0xe2, hex: 'E2', ascii: '.', changed: true },
      ],
      rightHexBytes: [
        { byte: 0x68, hex: '68', ascii: 'h', changed: false },
        { byte: 0x20, hex: '20', ascii: ' ', changed: true },
      ],
      invisibleWarnings: ['Left contains Zero-Width Space (U+200B)'],
    };
    const twoWayRes: TwoWayMergeResult = {
      hunks: [
        {
          id: 0,
          kind: 'modified',
          choice: 'unresolved',
          leftStart: 1,
          rightStart: 1,
          leftLines: ['hello\u200Bworld'],
          rightLines: ['hello world'],
          mergedLines: ['hello\u200Bworld'],
        },
      ],
      mergedText: 'hello\u200Bworld',
      equalHunkCount: 0,
      diffHunkCount: 1,
      unresolvedCount: 1,
    };

    ipcMocks.diffTexts.mockResolvedValue(diffRes);
    ipcMocks.computeLineDetailAlignment.mockResolvedValue(alignment);
    ipcMocks.mergeTwoWayLines.mockResolvedValue(twoWayRes);

    const wrapper = trackMount(
      mount(TextCompareView, {
        props: {
          leftPath: '',
          rightPath: '',
          initialLeftText: 'hello\u200Bworld',
          initialRightText: 'hello world',
        },
      }),
    );
    await flushPromises();
    // Wait past the 40ms debounce inside scheduleLineDetailAlignment
    await new Promise((r) => setTimeout(r, 70));
    await flushPromises();

    expect(ipcMocks.computeLineDetailAlignment).toHaveBeenCalledWith('hello\u200Bworld', 'hello world');
    expect(wrapper.find('[data-testid="line-detail-panel"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="ld-invisible-warnings"]').text()).toContain('Zero-Width Space');
    expect(wrapper.find('[data-testid="ld-char-ruler"]').text()).toContain('ZWSP');

    // Switch Line Details ruler to Hex byte inspector mode
    await wrapper.find('[data-testid="btn-ld-mode-hex"]').trigger('click');
    await flushPromises();
    const hexRuler = wrapper.find('[data-testid="ld-hex-ruler"]');
    expect(hexRuler.exists()).toBe(true);
    expect(hexRuler.text()).toContain('E2');

    // Open 2-Way Merge Output drawer and pick Right on hunk #0
    await wrapper.find('[data-testid="btn-two-way-merge"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.mergeTwoWayLines).toHaveBeenCalledWith(
      'hello\u200Bworld',
      'hello world',
      expect.any(Object),
    );
    const drawer = wrapper.find('[data-testid="two-way-merge-drawer"]');
    expect(drawer.exists()).toBe(true);
    await drawer.find('[data-testid="twm-hunk-0-right"]').trigger('click');
    await flushPromises();
    expect((drawer.find('textarea').element as HTMLTextAreaElement).value).toBe('hello world');
  });

  it('supports singleFileEdit single-pane mode cleanly without dual diff panes', async () => {
    ipcMocks.diffTexts.mockResolvedValue({
      rows: [],
      hunks: [],
      stats: {
        totalRows: 0,
        sameLines: 0,
        unimportantLines: 0,
        changedLines: 0,
        leftOnlyLines: 0,
        rightOnlyLines: 0,
        totalHunks: 0,
      },
    });

    const wrapper = trackMount(
      mount(TextCompareView, {
        props: {
          leftPath: '',
          rightPath: '',
          initialLeftText: 'export const mode = "single";\n',
          singleFileEdit: true,
        },
      }),
    );
    await flushPromises();

    expect(wrapper.find('[data-testid="single-file-editor-workspace"]').exists()).toBe(true);
    const ta = wrapper.find('[data-testid="single-file-textarea"]');
    expect(ta.exists()).toBe(true);
    expect((ta.element as HTMLTextAreaElement).value).toContain('export const mode = "single";');
    expect(wrapper.find('.td-workspace').exists()).toBe(false);
    expect(wrapper.find('[data-testid="line-detail-panel"]').exists()).toBe(false);

    await ta.setValue('export const mode = "edited";\n');
    await flushPromises();
    expect((ta.element as HTMLTextAreaElement).value).toContain('edited');
  });

  it('writes back Large Text window edits via applyLargeTextWindowEdits', async () => {
    const win = window as AugmentedWindow;
    win.__TAURI_INTERNALS__ = {};

    const largeWindow: LargeTextWindowPair = {
      leftMeta: {
        path: '/huge/left.log',
        fileName: 'left.log',
        byteSize: 80 * 1024 * 1024,
        totalLines: 120000,
        totalWindows: 3,
        linesPerWindow: 2000,
        encoding: 'UTF-8',
        hasBom: false,
        lineEnding: 'LF',
        language: 'plaintext',
        isBinary: false,
        modifiedMs: 1700000000000,
      },
      rightMeta: {
        path: '/huge/right.log',
        fileName: 'right.log',
        byteSize: 80 * 1024 * 1024,
        totalLines: 120000,
        totalWindows: 3,
        linesPerWindow: 2000,
        encoding: 'UTF-8',
        hasBom: false,
        lineEnding: 'LF',
        language: 'plaintext',
        isBinary: false,
        modifiedMs: 1700000000000,
      },
      windowIndex: 0,
      totalWindows: 3,
      linesPerWindow: 2000,
      leftStartLine: 1,
      rightStartLine: 1,
      resyncDeltaLines: 0,
      leftContent: 'line-one\nline-two',
      rightContent: 'line-one\nline-two-updated',
      hasMoreLeft: true,
      hasMoreRight: true,
    };
    const diffRes: TextDiffResult = {
      rows: [
        {
          rowIndex: 0,
          kind: 'equal',
          hunkId: null,
          leftLineNo: 1,
          rightLineNo: 1,
          leftText: 'line-one',
          rightText: 'line-one',
        },
        {
          rowIndex: 1,
          kind: 'changed',
          hunkId: 0,
          leftLineNo: 2,
          rightLineNo: 2,
          leftText: 'line-two',
          rightText: 'line-two-updated',
        },
      ],
      hunks: [
        {
          id: 0,
          startRow: 1,
          endRow: 1,
          leftStartLine: 2,
          leftLineCount: 1,
          rightStartLine: 2,
          rightLineCount: 1,
          kind: 'changed',
        },
      ],
      stats: {
        totalRows: 2,
        sameLines: 1,
        unimportantLines: 0,
        changedLines: 1,
        leftOnlyLines: 0,
        rightOnlyLines: 0,
        totalHunks: 1,
      },
    };
    const editSummary: LargeTextEditSummary = {
      path: '/huge/left.log',
      editsApplied: 1,
      linesRemoved: 1,
      linesInserted: 1,
      newByteSize: 80 * 1024 * 1024 + 8,
      newTotalLines: 120000,
    };

    ipcMocks.readTextFile.mockRejectedValue(new Error('FileTooLarge: exceeds 64MB limit'));
    ipcMocks.readLargeTextWindow.mockResolvedValue(largeWindow);
    ipcMocks.diffTexts.mockResolvedValue(diffRes);
    ipcMocks.applyLargeTextWindowEdits.mockResolvedValue(editSummary);

    const wrapper = trackMount(
      mount(TextCompareView, {
        props: {
          leftPath: '/huge/left.log',
          rightPath: '/huge/right.log',
        },
      }),
    );
    await flushPromises();

    expect(ipcMocks.readLargeTextWindow).toHaveBeenCalledWith('/huge/left.log', '/huge/right.log', 0, 2000);
    expect(wrapper.find('.td-chunk-bar').exists()).toBe(true);

    // Copy hunk R->L to dirty the left window line #2, then save via streaming write-back
    const copyRlBtn = wrapper.find('.hunk-btn.rl');
    expect(copyRlBtn.exists()).toBe(true);
    await copyRlBtn.trigger('click');
    await flushPromises();

    expect(wrapper.find('[data-testid="large-dirty-indicator"]').exists()).toBe(true);
    const saveLargeBtn = wrapper.find('[data-testid="btn-large-save-edits"]');
    expect(saveLargeBtn.exists()).toBe(true);
    await saveLargeBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.applyLargeTextWindowEdits).toHaveBeenCalledWith(
      '/huge/left.log',
      [{ startLine: 2, endLine: 3, newLines: ['line-two-updated'] }],
      'UTF-8',
    );
  });
});

// ---------------------------------------------------------------------------
// 12. PatchApplyView.vue (v1.9.0 Standalone Side-by-Side Reader)
// ---------------------------------------------------------------------------
describe('PatchApplyView.vue (v1.9.0 Standalone Reader)', () => {
  it('defaults to Side-by-Side Reader via buildPatchSideBySidePreview without any target file', async () => {
    const standalonePatch = [
      'diff --git a/src/alpha.ts b/src/alpha.ts',
      '--- a/src/alpha.ts',
      '+++ b/src/alpha.ts',
      '@@ -1,2 +1,2 @@',
      ' export const a = 1;',
      '-export const b = 2;',
      '+export const b = 20;',
      'diff --git a/src/beta.ts b/src/beta.ts',
      '--- /dev/null',
      '+++ b/src/beta.ts',
      '@@ -0,0 +1,1 @@',
      '+export const beta = true;',
    ].join('\n');

    const parsedPatch: UnifiedPatch = {
      files: [
        {
          oldPath: 'src/alpha.ts',
          newPath: 'src/alpha.ts',
          isNewFile: false,
          isDeletedFile: false,
          header: [],
          hunks: [],
        },
        {
          oldPath: '/dev/null',
          newPath: 'src/beta.ts',
          isNewFile: true,
          isDeletedFile: false,
          header: [],
          hunks: [],
        },
      ],
    };
    const visualPreview: PatchVisualPreview = {
      totalFiles: 2,
      totalAddedLines: 2,
      totalRemovedLines: 1,
      files: [
        {
          oldPath: 'src/alpha.ts',
          newPath: 'src/alpha.ts',
          status: 'modified',
          isBinary: false,
          addedLines: 1,
          removedLines: 1,
          header: ['diff --git a/src/alpha.ts b/src/alpha.ts'],
          hunks: [
            {
              index: 0,
              header: '@@ -1,2 +1,2 @@',
              section: 'alpha',
              oldStart: 1,
              oldCount: 2,
              newStart: 1,
              newCount: 2,
              addedLines: 1,
              removedLines: 1,
              rows: [
                {
                  kind: 'equal',
                  oldLineNo: 1,
                  newLineNo: 1,
                  oldText: 'export const a = 1;',
                  newText: 'export const a = 1;',
                },
                {
                  kind: 'changed',
                  oldLineNo: 2,
                  newLineNo: 2,
                  oldText: 'export const b = 2;',
                  newText: 'export const b = 20;',
                  oldSpans: [
                    { text: 'export const b = ', changed: false },
                    { text: '2', changed: true },
                    { text: ';', changed: false },
                  ],
                  newSpans: [
                    { text: 'export const b = ', changed: false },
                    { text: '20', changed: true },
                    { text: ';', changed: false },
                  ],
                },
              ],
            },
          ],
        },
        {
          oldPath: '/dev/null',
          newPath: 'src/beta.ts',
          status: 'added',
          isBinary: false,
          addedLines: 1,
          removedLines: 0,
          header: ['diff --git a/src/beta.ts b/src/beta.ts'],
          hunks: [
            {
              index: 0,
              header: '@@ -0,0 +1,1 @@',
              section: '',
              oldStart: 0,
              oldCount: 0,
              newStart: 1,
              newCount: 1,
              addedLines: 1,
              removedLines: 0,
              rows: [
                {
                  kind: 'rightOnly',
                  oldLineNo: null,
                  newLineNo: 1,
                  oldText: null,
                  newText: 'export const beta = true;',
                },
              ],
            },
          ],
        },
      ],
    };

    ipcMocks.parseUnifiedPatch.mockResolvedValue(parsedPatch);
    ipcMocks.buildPatchSideBySidePreview.mockResolvedValue(visualPreview);

    const wrapper = trackMount(
      mount(PatchApplyView, {
        props: {
          leftPath: '',
          rightPath: '',
          initialPatchText: standalonePatch,
        },
      }),
    );
    await flushPromises();

    expect(ipcMocks.buildPatchSideBySidePreview).toHaveBeenCalledWith(standalonePatch);
    expect(wrapper.find('[data-testid="btn-patch-mode-reader"]').classes()).toContain('active');
    expect(wrapper.find('[data-testid="patch-visual-reader"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="patch-reader-file-list"]').text()).toContain('src/alpha.ts');
    expect(wrapper.find('[data-testid="patch-reader-file-list"]').text()).toContain('src/beta.ts');
    expect(wrapper.find('[data-testid="patch-reader-diff-table"]').text()).toContain('@@ -1,2 +1,2 @@');
    expect(wrapper.find('.pvr-inline-add').text()).toBe('20');

    // Switch to second file in sidebar
    await wrapper.find('[data-testid="patch-reader-file-1"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="patch-reader-diff-table"]').text()).toContain('export const beta = true;');
  });
});

// ---------------------------------------------------------------------------
// 13. FolderCompareView.vue (v1.9.0: Cancel Scan, Archive Batch Copy, Compare Options)
// ---------------------------------------------------------------------------
describe('FolderCompareView.vue (v1.9.0)', () => {
  const defaultStore: SessionStoreData = {
    sessions: [],
    recents: [],
    folderFilterPresets: [],
    preferences: {
      locale: 'en',
      theme: 'light',
      fontSize: 13,
      tabSize: 4,
      showLineNumbers: true,
      showWhitespace: false,
      wordWrap: false,
      confirmBeforeDelete: false,
      timestampToleranceSecs: 2,
      permanentDelete: false,
    },
  };

  it('invokes cancelScanJob with active jobId when Cancel Scan is clicked during scanning', async () => {
    let capturedJobId = '';
    let resolveCompare!: (val: FolderCompareResult) => void;
    const pendingCompare = new Promise<FolderCompareResult>((resolve) => {
      resolveCompare = resolve;
    });

    ipcMocks.loadSessionStore.mockResolvedValue(defaultStore);
    ipcMocks.cancelScanJob.mockResolvedValue(true);
    ipcMocks.compareFolders.mockImplementation(
      (_l: string, _r: string, _opts: unknown, hooks?: { jobId?: string }) => {
        capturedJobId = hooks?.jobId ?? '';
        return pendingCompare;
      },
    );

    const wrapper = trackMount(
      mount(FolderCompareView, {
        props: {
          leftPath: '/workspace/left-big',
          rightPath: '/workspace/right-big',
        },
      }),
    );
    await flushPromises();

    expect(capturedJobId).not.toBe('');
    expect(wrapper.find('[data-testid="fc-scan-banner"]').exists()).toBe(true);
    const cancelBtn = wrapper.find('[data-testid="btn-cancel-scan"]');
    expect(cancelBtn.exists()).toBe(true);
    await cancelBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.cancelScanJob).toHaveBeenCalledWith(capturedJobId);
    expect(wrapper.find('[data-testid="fc-scan-banner"]').exists()).toBe(false);

    // Resolve dangling promise cleanly so nothing leaks
    resolveCompare({
      leftRoot: '/workspace/left-big',
      rightRoot: '/workspace/right-big',
      leftIsArchive: false,
      rightIsArchive: false,
      entries: [],
      stats: {
        totalItems: 0,
        sameFiles: 0,
        diffFiles: 0,
        leftNewerFiles: 0,
        rightNewerFiles: 0,
        leftOrphanFiles: 0,
        rightOrphanFiles: 0,
        totalLeftBytes: 0,
        totalRightBytes: 0,
        elapsedMs: 1,
      },
    });
  });

  it('executes bulk applyArchiveBatchOps with copyFromArchive (Left ZIP -> Right ZIP) and forwards v1.9.0 compareFolders options', async () => {
    const win = window as AugmentedWindow;
    win.__TAURI_INTERNALS__ = {};

    const zipCmpResult: FolderCompareResult = {
      leftRoot: '/archives/left.zip',
      rightRoot: '/archives/right.zip',
      leftIsArchive: true,
      rightIsArchive: true,
      entries: [
        {
          relPath: 'src/a.txt',
          name: 'a.txt',
          parentRel: 'src',
          depth: 0,
          isDir: false,
          isArchive: false,
          status: 'leftOrphan',
          left: {
            fullPath: '/archives/left.zip!/src/a.txt',
            size: 120,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: true,
          },
          right: null,
        },
        {
          relPath: 'src/b.txt',
          name: 'b.txt',
          parentRel: 'src',
          depth: 0,
          isDir: false,
          isArchive: false,
          status: 'diff',
          left: {
            fullPath: '/archives/left.zip!/src/b.txt',
            size: 240,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: true,
          },
          right: {
            fullPath: '/archives/right.zip!/src/b.txt',
            size: 200,
            modifiedMs: 1699999000000,
            isDir: false,
            isArchiveEntry: true,
          },
        },
      ],
      stats: {
        totalItems: 2,
        sameFiles: 0,
        diffFiles: 1,
        leftNewerFiles: 0,
        rightNewerFiles: 0,
        leftOrphanFiles: 1,
        rightOrphanFiles: 0,
        totalLeftBytes: 360,
        totalRightBytes: 200,
        elapsedMs: 3,
      },
    };
    const zipReport: ZipMutationReport = {
      archivePath: '/archives/right.zip',
      entriesWritten: 2,
      entriesUpdated: 1,
      entriesAdded: 1,
      entriesDeleted: 0,
      entriesRenamed: 0,
      entriesPreserved: 5,
      totalEntries: 7,
      archiveSizeBytes: 2048,
    };

    ipcMocks.loadSessionStore.mockResolvedValue(defaultStore);
    ipcMocks.compareFolders.mockResolvedValue(zipCmpResult);
    ipcMocks.applyArchiveBatchOps.mockResolvedValue(zipReport);

    const wrapper = trackMount(
      mount(FolderCompareView, {
        props: {
          leftPath: '/archives/left.zip',
          rightPath: '/archives/right.zip',
        },
      }),
    );
    await flushPromises();

    // Select both ZIP entries and click Archive Write Left -> Right
    const rows = wrapper.findAll('tr.fc-row');
    expect(rows.length).toBe(2);
    await rows[0].trigger('click');
    await rows[1].trigger('click', { ctrlKey: true });
    await flushPromises();

    const writeLrBtn = wrapper.find('[data-testid="btn-archive-write-lr"]');
    expect(writeLrBtn.exists()).toBe(true);
    expect(writeLrBtn.attributes('disabled')).toBeUndefined();
    await writeLrBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.applyArchiveBatchOps).toHaveBeenCalledTimes(1);
    expect(ipcMocks.applyArchiveBatchOps).toHaveBeenCalledWith('/archives/right.zip', [
      {
        kind: 'copyFromArchive',
        srcArchivePath: '/archives/left.zip',
        srcEntryRel: 'src/a.txt',
        srcPassword: null,
        dstEntryRel: 'src/a.txt',
      },
      {
        kind: 'copyFromArchive',
        srcArchivePath: '/archives/left.zip',
        srcEntryRel: 'src/b.txt',
        srcPassword: null,
        dstEntryRel: 'src/b.txt',
      },
    ]);

    // Configure v1.9.0 Rules & Alignment popover options and assert forwarding to compareFolders
    await wrapper.find('[data-testid="btn-fc-rules-panel"]').trigger('click');
    await flushPromises();
    const rulesPopover = wrapper.find('[data-testid="fc-rules-popover"]');
    expect(rulesPopover.exists()).toBe(true);

    await rulesPopover.find('[data-testid="chk-fc-normalize-unicode"]').setValue(false);
    await rulesPopover.find('[data-testid="chk-fc-ignore-structure"]').setValue(true);
    await rulesPopover.find('[data-testid="select-fc-archive-mode"]').setValue('documentText');
    await rulesPopover.find('[data-testid="input-fc-align-left"]').setValue('*.ts');
    await rulesPopover.find('[data-testid="input-fc-align-right"]').setValue('*.js');
    await rulesPopover.find('[data-testid="btn-fc-add-align-override"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.compareFolders).toHaveBeenLastCalledWith(
      '/archives/left.zip',
      '/archives/right.zip',
      expect.objectContaining({
        alignmentOverrides: [{ leftPattern: '*.ts', rightPattern: '*.js', enabled: true }],
        normalizeUnicodeFilenames: false,
        ignoreFolderStructure: true,
        archiveCompareMode: 'documentText',
      }),
      expect.objectContaining({ jobId: expect.any(String) }),
    );
  });
});

// ---------------------------------------------------------------------------
// 14. RemoteConnectModal.vue (v1.9.0: SMB, SVN, SSH/AWS Import, Dir Browser, Cloud OAuth)
// ---------------------------------------------------------------------------
describe('RemoteConnectModal.vue (v1.9.0)', () => {
  it('supports SMB & SVN selection, SSH/AWS imports, remote directory browsing, and cloud OAuth login', async () => {
    const savedProfile: RemoteProfile = {
      id: 'prof-sftp-1',
      name: 'Staging SFTP',
      protocol: 'sftp',
      host: 'staging.internal',
      port: 22,
      username: 'deploy',
      basePath: '/srv',
      bucket: '',
      region: '',
      useTls: true,
      pathStyle: true,
      privateKeyPath: '',
      hostFingerprint: '',
      hasSecret: true,
    };
    const sshHint: SshConfigHint = {
      hostAlias: 'prod-web',
      hostname: '10.0.0.42',
      user: 'ops',
      port: 2222,
      identityFile: '~/.ssh/id_prod',
      proxyJump: 'bastion.internal',
    };
    const knownHosts: KnownHostEntry[] = [
      {
        hostPattern: '10.0.0.42',
        port: 2222,
        keyType: 'ssh-ed25519',
        fingerprintSha256: 'SHA256:abcdef1234567890abcdef1234567890',
        isHashed: false,
      },
    ];
    const awsCreds: AwsProfileCredentials = {
      profile: 'prod-s3',
      accessKeyId: 'AKIAEXAMPLE123',
      secretAccessKey: 'SECRETKEY456',
      sessionToken: 'TOKEN789',
      region: 'ap-northeast-1',
      endpointUrl: 'https://s3.ap-northeast-1.amazonaws.com',
    };
    const remoteEntries: RemoteEntry[] = [
      { relPath: 'releases', isDir: true, size: 0, modifiedMs: 1700000000000 },
      { relPath: 'README.md', isDir: false, size: 1024, modifiedMs: 1700000000000 },
    ];
    const oauthTokens: CloudOAuthTokenSet = {
      accessToken: 'oauth-access-token-xyz',
      refreshToken: 'oauth-refresh-token-abc',
      expiresAtMs: Date.now() + 3600_000,
      tokenType: 'Bearer',
      scope: 'files.readwrite',
    };

    ipcMocks.listRemoteProfiles.mockResolvedValue([savedProfile]);
    ipcMocks.parseSshConfig.mockResolvedValue(sshHint);
    ipcMocks.importSshKnownHosts.mockResolvedValue(knownHosts);
    ipcMocks.loadAwsProfile.mockResolvedValue(awsCreds);
    ipcMocks.listRemoteDir.mockResolvedValue(remoteEntries);
    ipcMocks.startCloudOAuthLogin.mockResolvedValue(oauthTokens);

    const wrapper = trackMount(
      mount(RemoteConnectModal, {
        props: { open: true },
      }),
    );
    await flushPromises();

    // 1. SFTP parseSshConfig & importSshKnownHosts
    const sshBar = wrapper.find('[data-testid="sftp-import-bar"]');
    expect(sshBar.exists()).toBe(true);
    await sshBar.find('input').setValue('prod-web');
    await sshBar.find('[data-testid="btn-import-ssh-config"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.parseSshConfig).toHaveBeenCalledWith('prod-web');
    expect(sshBar.text()).toContain('ProxyJump: bastion.internal');

    await sshBar.find('[data-testid="btn-import-known-hosts"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.importSshKnownHosts).toHaveBeenCalledTimes(1);
    expect(sshBar.find('select').exists()).toBe(true);

    // 2. Remote directory browser drawer via listRemoteDir
    await wrapper.find('[data-testid="btn-browse-remote-prof-sftp-1"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.listRemoteDir).toHaveBeenCalledWith('prof-sftp-1', '', 1);
    const dirBrowser = wrapper.find('[data-testid="remote-dir-browser"]');
    expect(dirBrowser.exists()).toBe(true);
    expect(dirBrowser.text()).toContain('releases');
    expect(dirBrowser.text()).toContain('README.md');

    // 3. SMB & SVN protocol selection
    const protoSelect = wrapper.find('[data-testid="remote-protocol-select"]');
    const portInput = wrapper.find('.cd-rem-form input[type="number"]');
    await protoSelect.setValue('smb');
    await flushPromises();
    expect((portInput.element as HTMLInputElement).value).toBe('445');
    expect(wrapper.find('.cd-rem-form input[placeholder="shared"]').exists()).toBe(true);

    await protoSelect.setValue('svn');
    await flushPromises();
    expect((portInput.element as HTMLInputElement).value).toBe('3690');
    expect(wrapper.find('.cd-rem-hint').text()).toContain('SVN');

    // 4. S3 AWS Profile import
    await protoSelect.setValue('s3');
    await flushPromises();
    const awsBar = wrapper.find('[data-testid="aws-import-bar"]');
    expect(awsBar.exists()).toBe(true);
    await awsBar.find('input').setValue('prod-s3');
    await awsBar.find('[data-testid="btn-load-aws-profile"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.loadAwsProfile).toHaveBeenCalledWith('prod-s3');

    // 5. Cloud drive OAuth 2.0 login (OneDrive)
    await protoSelect.setValue('oneDrive');
    await flushPromises();
    await wrapper.find('[data-testid="remote-oauth-client-id"]').setValue('onedrive-client-99');
    await wrapper.find('[data-testid="btn-cloud-oauth-login"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.startCloudOAuthLogin).toHaveBeenCalledWith(
      expect.objectContaining({
        provider: 'oneDrive',
        clientId: 'onedrive-client-99',
      }),
    );
    expect(
      (wrapper.find('[data-testid="remote-cloud-access-token"]').element as HTMLInputElement).value,
    ).toBe('oauth-access-token-xyz');
    expect(
      (wrapper.find('[data-testid="remote-cloud-refresh-token"]').element as HTMLInputElement).value,
    ).toBe('oauth-refresh-token-abc');
  });
});

// ---------------------------------------------------------------------------
// 15. Modals.vue (v1.9.0: Audit Log Table, Converters, .bak Toggle, Keybindings & Diff Palette)
// ---------------------------------------------------------------------------
describe('Modals.vue Preferences (v1.9.0)', () => {
  it('verifies .bak toggle, Diff Palette, Custom Keybindings, File Format Converters preview, and Audit Log table', async () => {
    const win = window as AugmentedWindow;
    win.__TAURI_INTERNALS__ = {};

    const basePrefs: AppPreferences = {
      locale: 'en',
      theme: 'light',
      fontSize: 13,
      tabSize: 4,
      showLineNumbers: true,
      showWhitespace: false,
      wordWrap: false,
      confirmBeforeDelete: true,
      timestampToleranceSecs: 2,
      createBakOnSave: false,
      customKeybindings: {},
      diffPalette: {},
    };
    const appInfo: AppInfoDto = {
      version: '1.9.0',
      platform: 'windows',
      arch: 'x86_64',
      workspaceDir: 'C:\\workspace',
      distributionChannel: 'direct',
    };
    const convResult: ConvertedFileResult = {
      ruleId: 'builtin-ipynb',
      ruleName: 'Jupyter Notebook (.ipynb)',
      content: '# %% [markdown]\n# Report\nprint("hello")',
      suggestedLanguage: 'python',
      truncated: false,
      elapsedMs: 12,
    };
    const auditEntries: AuditLogEntry[] = [
      {
        seq: 1,
        timestamp: '2026-12-28T10:00:00Z',
        osUser: 'dev',
        action: 'folder_sync',
        outcome: 'ok',
        targets: ['C:\\src', 'C:\\dst'],
        detail: 'synced 3 files',
        prevHash: '0000',
        entryHash: 'a1b2c3d4e5f67890abcd',
      },
      {
        seq: 2,
        timestamp: '2026-12-28T10:05:00Z',
        osUser: 'dev',
        action: 'reg_edit',
        outcome: 'denied',
        targets: ['HKEY_LOCAL_MACHINE\\Software'],
        detail: 'blocked non-HKCU write',
        prevHash: 'a1b2c3d4e5f67890abcd',
        entryHash: '99887766554433221100',
      },
    ];

    ipcMocks.pickFile.mockResolvedValue('C:\\notebooks\\analysis.ipynb');
    ipcMocks.previewExternalConversion.mockResolvedValue(convResult);
    ipcMocks.getAuditLog.mockResolvedValue(auditEntries);

    const wrapper = trackMount(
      mount(Modals, {
        props: {
          modal: 'preferences',
          preferences: basePrefs,
          appInfo,
          saveDraft: { kind: 'textCompare', leftPath: '', rightPath: '' },
        },
      }),
    );
    await flushPromises();

    // Tab 1 (General): .bak toggle & Diff Color Palette
    const bakCheckbox = wrapper.find('[data-testid="pref-create-bak-on-save"]');
    expect(bakCheckbox.exists()).toBe(true);
    await bakCheckbox.setValue(true);

    const palettePanel = wrapper.find('[data-testid="diff-palette-panel"]');
    expect(palettePanel.exists()).toBe(true);
    const addedColorInput = palettePanel.find('[data-testid="palette-color-addedBg"]');
    await addedColorInput.setValue('#d1fae5');
    expect(palettePanel.text()).toContain('#d1fae5');

    // Tab 2 (Advanced): Custom Keybindings Remapper & File Format Converters preview
    await wrapper.find('[data-testid="pref-tab-advanced"]').trigger('click');
    await flushPromises();

    const kbPanel = wrapper.find('[data-testid="keybindings-remapper"]');
    expect(kbPanel.exists()).toBe(true);
    const nextDiffBtn = kbPanel.find('[data-testid="kb-record-nextDiff"]');
    expect(nextDiffBtn.text()).toBe('F7');
    await nextDiffBtn.trigger('click');
    await nextDiffBtn.trigger('keydown', { key: 'n', altKey: true });
    await flushPromises();
    expect(nextDiffBtn.text()).toBe('Alt+N');

    const convPanel = wrapper.find('[data-testid="file-converters-panel"]');
    expect(convPanel.exists()).toBe(true);
    await convPanel.find('[data-testid="btn-converter-test-any"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.previewExternalConversion).toHaveBeenCalledWith('C:\\notebooks\\analysis.ipynb', null);
    const previewBox = wrapper.find('[data-testid="converter-preview-result"]');
    expect(previewBox.exists()).toBe(true);
    expect(previewBox.text()).toContain('Jupyter Notebook (.ipynb)');
    expect(previewBox.text()).toContain('print("hello")');

    // Tab 3 (Updates & Security): Audit Log viewer table
    await wrapper.find('[data-testid="pref-tab-updates"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.getAuditLog).toHaveBeenCalledWith(100);
    const auditTable = wrapper.find('[data-testid="audit-log-table"]');
    expect(auditTable.exists()).toBe(true);
    expect(auditTable.findAll('tbody tr').length).toBe(2);
    expect(auditTable.text()).toContain('folder_sync');
    expect(auditTable.text()).toContain('a1b2c3d4e5f6');

    // Search filter narrows Audit Log rows
    await wrapper.find('[data-testid="audit-log-search"]').setValue('reg_edit');
    await flushPromises();
    expect(auditTable.findAll('tbody tr').length).toBe(1);
    expect(auditTable.text()).toContain('reg_edit');

    // Changing limit selector re-fetches getAuditLog(50)
    await wrapper.find('[data-testid="audit-log-limit"]').setValue('50');
    await flushPromises();
    expect(ipcMocks.getAuditLog).toHaveBeenLastCalledWith(50);

    // Save preferences emits createBakOnSave, customKeybindings, and diffPalette
    const saveBtn = wrapper.find('.modal-prefs .modal-footer button.btn.primary');
    await saveBtn.trigger('click');
    await flushPromises();
    const emitted = wrapper.emitted('save-preferences');
    expect(emitted).toBeTruthy();
    const savedPrefs = emitted![0][0] as AppPreferences;
    expect(savedPrefs.createBakOnSave).toBe(true);
    expect(savedPrefs.customKeybindings?.nextDiff).toBe('Alt+N');
    expect(savedPrefs.diffPalette?.addedBg).toBe('#d1fae5');
  });
});

// ---------------------------------------------------------------------------
// 16. App.vue (v1.9.0 Floating Seat Periodic Heartbeat Timer)
// ---------------------------------------------------------------------------
describe('App.vue Floating Seat Heartbeat (v1.9.0)', () => {
  it('fires heartbeatFloatingSeat periodically every 180s while a floating seat lease is active', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    const win = window as AugmentedWindow;
    win.__TAURI_INTERNALS__ = {};

    const now = Date.now();
    const initialLease: SeatLeaseState = {
      leaseId: 'lease-v19-001',
      licenseId: 'CD-ENT-2026',
      deviceId: 'dev-01',
      deviceName: 'Workstation-01',
      mode: 'floating',
      issuedAt: now,
      lastHeartbeatAt: now,
      expiresAt: now + 30 * 60 * 1000,
      heartbeatIntervalSec: 180,
      seatsTotal: 25,
      seatsUsed: 4,
    };
    const renewedLease: SeatLeaseState = {
      ...initialLease,
      lastHeartbeatAt: now + 180_000,
      expiresAt: now + 33 * 60 * 1000,
    };
    const licenseStub: LicenseStatusDto = {
      state: 'active',
      edition: 'enterprise',
      commercial: true,
      verifiedBySignature: true,
      licenseId: 'CD-ENT-2026',
      licensee: 'Enterprise QA',
      email: 'qa@example.com',
      seats: 25,
      issuedAt: now,
      expiresAt: 0,
      maintenanceUntil: 0,
      features: ['floating'],
      orderId: null,
      notes: null,
      source: 'file',
      sourcePath: null,
      error: null,
    };
    const storeStub: SessionStoreData = {
      sessions: [],
      recents: [],
      workspaces: [],
      folderFilterPresets: [],
      preferences: {
        locale: 'en',
        theme: 'light',
        fontSize: 13,
        tabSize: 4,
        showLineNumbers: true,
        showWhitespace: false,
        wordWrap: false,
        confirmBeforeDelete: true,
        timestampToleranceSecs: 2,
        checkUpdates: false,
        restoreLastTabs: false,
        allowAnonymousTelemetry: false,
      },
    };

    ipcMocks.getAppInfo.mockResolvedValue({
      version: '1.9.0',
      platform: 'windows',
      arch: 'x86_64',
      workspaceDir: 'C:\\workspace',
      distributionChannel: 'direct',
    });
    ipcMocks.loadSessionStore.mockResolvedValue(storeStub);
    ipcMocks.getLicenseStatus.mockResolvedValue(licenseStub);
    ipcMocks.getEnterprisePolicy.mockResolvedValue({
      active: true,
      sourcePath: 'C:\\policy.json',
      organizationName: 'QA Corp',
      disableUpdateChecks: false,
      disablePermanentDelete: false,
      requireCommercialLicense: false,
      enableAuditLog: false,
      auditLogPath: null,
      maxTextFileMb: null,
      updateEndpointUrl: null,
      floatingLicenseUrl: 'https://license.internal.example',
      lockedFields: [],
    });
    ipcMocks.getSeatLeaseStatus.mockResolvedValue(initialLease);
    ipcMocks.heartbeatFloatingSeat.mockResolvedValue(renewedLease);

    const wrapper = trackMount(mount(App));
    // Wait for async onMounted initialization (dynamic Tauri imports + rAF reveal + getSeatLeaseStatus)
    for (let i = 0; i < 15 && ipcMocks.getSeatLeaseStatus.mock.calls.length === 0; i++) {
      await flushPromises();
      await new Promise((r) => setTimeout(r, 20));
    }
    await flushPromises();

    expect(ipcMocks.getSeatLeaseStatus).toHaveBeenCalledTimes(1);
    expect(ipcMocks.heartbeatFloatingSeat).not.toHaveBeenCalled();

    // Advance 180s -> first floating seat heartbeat fires
    await vi.advanceTimersByTimeAsync(180_000);
    await flushPromises();
    expect(ipcMocks.heartbeatFloatingSeat).toHaveBeenCalledTimes(1);
    expect(ipcMocks.heartbeatFloatingSeat).toHaveBeenCalledWith('https://license.internal.example');

    // Advance another 180s -> second periodic heartbeat fires
    await vi.advanceTimersByTimeAsync(180_000);
    await flushPromises();
    expect(ipcMocks.heartbeatFloatingSeat).toHaveBeenCalledTimes(2);

    wrapper.unmount();
  });
});

// ---------------------------------------------------------------------------
// 17. TextMergeView.vue (v1.10.0: Structured 3-Way Semantic Merge Popover)
// ---------------------------------------------------------------------------
describe('TextMergeView.vue Structured 3-Way Semantic Merge (v1.10.0)', () => {
  it('opens structured merge popover, selects format, runs mergeThreeWayStructured, renders conflicts, and applies merged output', async () => {
    const leftJson = '{\n  "service": "order-engine-cn",\n  "maxConnections": 250\n}\n';
    const baseJson = '{\n  "service": "order-engine",\n  "maxConnections": 100\n}\n';
    const rightJson = '{\n  "service": "order-engine",\n  "maxConnections": 500,\n  "logLevel": "warn"\n}\n';
    const lineMergeRes: ThreeWayMergeResult = {
      hunks: [
        {
          id: 0,
          kind: 'conflict',
          resolution: 'unresolved',
          baseStart: 1,
          leftStart: 1,
          rightStart: 1,
          baseLines: baseJson.trimEnd().split('\n'),
          leftLines: leftJson.trimEnd().split('\n'),
          rightLines: rightJson.trimEnd().split('\n'),
          mergedLines: baseJson.trimEnd().split('\n'),
        },
      ],
      mergedText: baseJson,
      conflictCount: 1,
      autoMergedCount: 0,
    };
    const structuredRes: StructuredMergeResult = {
      format: 'json',
      mergedText: '{\n  "service": "order-engine-cn",\n  "maxConnections": 250,\n  "logLevel": "warn"\n}',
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

    ipcMocks.mergeThreeWayEx.mockResolvedValue(lineMergeRes);
    ipcMocks.mergeThreeWayStructured.mockResolvedValue(structuredRes);

    const wrapper = trackMount(
      mount(TextMergeView, {
        props: {
          leftPath: '',
          basePath: '',
          rightPath: '',
          outputPath: '/workspace/config.json',
          initialLeftText: leftJson,
          initialBaseText: baseJson,
          initialRightText: rightJson,
        },
      }),
    );
    await flushPromises();

    // Open Structured Merge popover and select JSON format
    const toggleBtn = wrapper.find('[data-testid="btn-structured-merge"]');
    expect(toggleBtn.exists()).toBe(true);
    await toggleBtn.trigger('click');
    await flushPromises();

    const popover = wrapper.find('[data-testid="structured-merge-popover"]');
    expect(popover.exists()).toBe(true);
    const fmtSelect = popover.find('[data-testid="select-structured-format"]');
    expect(fmtSelect.exists()).toBe(true);
    await fmtSelect.setValue('json');

    await popover.find('[data-testid="btn-run-structured-merge"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.mergeThreeWayStructured).toHaveBeenCalledWith(
      leftJson,
      baseJson,
      rightJson,
      'json',
      '/workspace/config.json',
    );

    // Banner and conflict list render structured path details
    const banner = wrapper.find('[data-testid="structured-merge-banner"]');
    expect(banner.exists()).toBe(true);
    expect(banner.find('[data-testid="structured-merge-format"]').text()).toBe('JSON');
    expect(banner.find('[data-testid="structured-merge-automerged"]').text()).toContain('2');
    expect(banner.find('[data-testid="structured-merge-conflicts-count"]').text()).toContain('1');

    const conflictItems = banner.findAll('[data-testid="structured-conflict-item"]');
    expect(conflictItems.length).toBe(1);
    expect(conflictItems[0].text()).toContain('$.maxConnections');
    expect(conflictItems[0].text()).toContain('Concurrent modification on scalar value');
    expect(conflictItems[0].text()).toContain('100');
    expect(conflictItems[0].text()).toContain('250');
    expect(conflictItems[0].text()).toContain('500');

    // Apply structured merge output into the merged output editor
    const applyBtn = banner.find('[data-testid="btn-apply-structured-merge"]');
    expect(applyBtn.exists()).toBe(true);
    await applyBtn.trigger('click');
    await flushPromises();

    const outputTextarea = wrapper.find('textarea.mo-editor');
    expect(outputTextarea.exists()).toBe(true);
    expect((outputTextarea.element as HTMLTextAreaElement).value).toBe(structuredRes.mergedText);
  });
});

// ---------------------------------------------------------------------------
// 18. PdfVisualComparePane.vue (v1.10.0: Built-in Vector Rasterizer Badge)
// ---------------------------------------------------------------------------
describe('PdfVisualComparePane.vue Renderer Badge (v1.10.0)', () => {
  it('renders localized Built-in Vector Rasterizer badge for builtin-vector-fallback renderer', async () => {
    const tinyPng =
      'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
    const docInfo: PdfDocumentInfo = {
      path: '/docs/spec_v1.pdf',
      pageCount: 2,
      isEncrypted: false,
      pdfVersion: '1.7',
      pages: [
        {
          pageIndex: 0,
          pageNumber: 1,
          widthPt: 612,
          heightPt: 792,
          rotation: 0,
          hasTextLayer: true,
          textCharCount: 120,
          imageCount: 0,
        },
      ],
    };
    const visualDiff: PdfPageVisualDiff = {
      pageIndex: 0,
      leftPageCount: 2,
      rightPageCount: 2,
      renderer: 'builtin-vector-fallback',
      left: {
        pageIndex: 0,
        pageNumber: 1,
        widthPx: 612,
        heightPx: 792,
        widthPt: 612,
        heightPt: 792,
        dpi: 144,
        mimeType: 'image/png',
        dataUrl: tinyPng,
        backend: 'builtinVectorFallback',
        renderer: 'builtin-vector-fallback',
        hasTextLayer: true,
        imageCount: 0,
        textPreview: 'Spec v1',
        contentSha256: 'aaa',
      },
      right: {
        pageIndex: 0,
        pageNumber: 1,
        widthPx: 612,
        heightPx: 792,
        widthPt: 612,
        heightPt: 792,
        dpi: 144,
        mimeType: 'image/png',
        dataUrl: tinyPng,
        backend: 'builtinVectorFallback',
        renderer: 'builtin-vector-fallback',
        hasTextLayer: true,
        imageCount: 0,
        textPreview: 'Spec v2',
        contentSha256: 'bbb',
      },
      dimensionsMatch: true,
      visualIdentical: false,
      textIdentical: false,
      textChangeRatio: 0.15,
      leftTextSummary: 'Spec v1',
      rightTextSummary: 'Spec v2',
      summary: 'Page 1 differs',
    };

    ipcMocks.inspectPdfDocument.mockResolvedValue(docInfo);
    ipcMocks.comparePdfVisualPage.mockResolvedValue(visualDiff);

    const wrapper = trackMount(
      mount(PdfVisualComparePane, {
        props: {
          leftPath: '/docs/spec_v1.pdf',
          rightPath: '/docs/spec_v2.pdf',
        },
      }),
    );
    await flushPromises();

    const badge = wrapper.find('[data-testid="pdf-renderer-badge"]');
    expect(badge.exists()).toBe(true);
    expect(badge.classes()).toContain('is-fallback');
    expect(badge.text()).toContain('Built-in Vector Rasterizer');

    // Verify localized Chinese label as well
    await ensureLocaleLoaded('zh-CN');
    activeLocale.value = 'zh-CN';
    await flushPromises();
    expect(badge.text()).toContain('内置矢量光栅引擎');
    activeLocale.value = 'en';
  });
});

// ---------------------------------------------------------------------------
// 19. FolderCompareView.vue (v1.10.0: xattr/ADS Rules & Badge, .tar / .7z Write-Back)
// ---------------------------------------------------------------------------
describe('FolderCompareView.vue xattr/ADS & .tar/.7z Archive Write-Back (v1.10.0)', () => {
  const baseStore: SessionStoreData = {
    sessions: [],
    recents: [],
    folderFilterPresets: [],
    preferences: {
      locale: 'en',
      theme: 'light',
      fontSize: 13,
      tabSize: 4,
      showLineNumbers: true,
      showWhitespace: false,
      wordWrap: false,
      confirmBeforeDelete: false,
      timestampToleranceSecs: 2,
      permanentDelete: false,
    },
  };

  it('forwards compareExtendedAttrs via FolderRulesPopover chk-fc-compare-xattr and renders folder-xattr-diff-badge on xattr diff rows', async () => {
    const cmpRes: FolderCompareResult = {
      leftRoot: '/workspace/left-xattr',
      rightRoot: '/workspace/right-xattr',
      leftIsArchive: false,
      rightIsArchive: false,
      entries: [
        {
          relPath: 'signed.bin',
          name: 'signed.bin',
          parentRel: '',
          depth: 0,
          isDir: false,
          isArchive: false,
          status: 'diff',
          extendedAttrDiff: true,
          leftExtendedAttrs: ['com.apple.quarantine', 'user.owner=alice'],
          rightExtendedAttrs: ['user.owner=bob'],
          left: {
            fullPath: '/workspace/left-xattr/signed.bin',
            size: 1024,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: false,
          },
          right: {
            fullPath: '/workspace/right-xattr/signed.bin',
            size: 1024,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: false,
          },
        },
        {
          relPath: 'plain.txt',
          name: 'plain.txt',
          parentRel: '',
          depth: 0,
          isDir: false,
          isArchive: false,
          status: 'same',
          extendedAttrDiff: false,
          left: {
            fullPath: '/workspace/left-xattr/plain.txt',
            size: 64,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: false,
          },
          right: {
            fullPath: '/workspace/right-xattr/plain.txt',
            size: 64,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: false,
          },
        },
      ],
      stats: {
        totalItems: 2,
        sameFiles: 1,
        diffFiles: 1,
        leftNewerFiles: 0,
        rightNewerFiles: 0,
        leftOrphanFiles: 0,
        rightOrphanFiles: 0,
        totalLeftBytes: 1088,
        totalRightBytes: 1088,
        elapsedMs: 2,
      },
    };

    ipcMocks.loadSessionStore.mockResolvedValue(baseStore);
    ipcMocks.compareFolders.mockResolvedValue(cmpRes);

    const wrapper = trackMount(
      mount(FolderCompareView, {
        props: {
          leftPath: '/workspace/left-xattr',
          rightPath: '/workspace/right-xattr',
        },
      }),
    );
    await flushPromises();

    // xattr/ADS badge renders ONLY on the row with extendedAttrDiff: true
    const xattrRow = wrapper.find('tr.fc-row[data-rel="signed.bin"]');
    const plainRow = wrapper.find('tr.fc-row[data-rel="plain.txt"]');
    expect(xattrRow.find('[data-testid="folder-xattr-diff-badge"]').exists()).toBe(true);
    expect(xattrRow.find('[data-testid="folder-xattr-diff-badge"]').text()).toContain('xattr/ADS');
    expect(plainRow.find('[data-testid="folder-xattr-diff-badge"]').exists()).toBe(false);

    // Open FolderRulesPopover and toggle chk-fc-compare-xattr -> forwards compareExtendedAttrs: true
    await wrapper.find('[data-testid="btn-fc-rules-panel"]').trigger('click');
    await flushPromises();
    const xattrChk = wrapper.find('[data-testid="chk-fc-compare-xattr"]');
    expect(xattrChk.exists()).toBe(true);
    await xattrChk.setValue(true);
    await flushPromises();

    expect(ipcMocks.compareFolders).toHaveBeenLastCalledWith(
      '/workspace/left-xattr',
      '/workspace/right-xattr',
      expect.objectContaining({ compareExtendedAttrs: true }),
      expect.objectContaining({ jobId: expect.any(String) }),
    );
  });

  it.each([
    { ext: 'tar', leftRoot: '/archives/src.tar', rightRoot: '/archives/dst.tar' },
    { ext: '7z', leftRoot: '/archives/src.7z', rightRoot: '/archives/dst.7z' },
  ])('executes .$ext archive batch write-back via applyArchiveBatchOps', async ({ leftRoot, rightRoot }) => {
    const win = window as AugmentedWindow;
    win.__TAURI_INTERNALS__ = {};

    const archiveCmp: FolderCompareResult = {
      leftRoot,
      rightRoot,
      leftIsArchive: true,
      rightIsArchive: true,
      entries: [
        {
          relPath: 'pkg/manifest.json',
          name: 'manifest.json',
          parentRel: 'pkg',
          depth: 0,
          isDir: false,
          isArchive: false,
          status: 'leftOrphan',
          left: {
            fullPath: `${leftRoot}!/pkg/manifest.json`,
            size: 180,
            modifiedMs: 1700000000000,
            isDir: false,
            isArchiveEntry: true,
          },
          right: null,
        },
      ],
      stats: {
        totalItems: 1,
        sameFiles: 0,
        diffFiles: 0,
        leftNewerFiles: 0,
        rightNewerFiles: 0,
        leftOrphanFiles: 1,
        rightOrphanFiles: 0,
        totalLeftBytes: 180,
        totalRightBytes: 0,
        elapsedMs: 2,
      },
    };
    const report: ZipMutationReport = {
      archivePath: rightRoot,
      entriesWritten: 1,
      entriesUpdated: 0,
      entriesAdded: 1,
      entriesDeleted: 0,
      entriesRenamed: 0,
      entriesPreserved: 2,
      totalEntries: 3,
      archiveSizeBytes: 1024,
    };

    ipcMocks.loadSessionStore.mockResolvedValue(baseStore);
    ipcMocks.compareFolders.mockResolvedValue(archiveCmp);
    ipcMocks.applyArchiveBatchOps.mockResolvedValue(report);

    const wrapper = trackMount(
      mount(FolderCompareView, {
        props: {
          leftPath: leftRoot,
          rightPath: rightRoot,
        },
      }),
    );
    await flushPromises();

    await wrapper.find('tr.fc-row[data-rel="pkg/manifest.json"]').trigger('click');
    await flushPromises();

    const writeBtn = wrapper.find('[data-testid="btn-archive-write-lr"]');
    expect(writeBtn.exists()).toBe(true);
    expect(writeBtn.attributes('disabled')).toBeUndefined();
    await writeBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.applyArchiveBatchOps).toHaveBeenCalledWith(rightRoot, [
      {
        kind: 'copyFromArchive',
        srcArchivePath: leftRoot,
        srcEntryRel: 'pkg/manifest.json',
        srcPassword: null,
        dstEntryRel: 'pkg/manifest.json',
      },
    ]);
  });
});

// ---------------------------------------------------------------------------
// 20. GitCompareView.vue + GitBranchSyncBar.vue (v1.10.0 Full Git Workbench Ops)
// ---------------------------------------------------------------------------
describe('GitCompareView.vue + GitBranchSyncBar.vue (v1.10.0)', () => {
  it('wires all 10 branch, remote sync, merge, abort, cherry-pick, and conflict resolve IPC operations', async () => {
    const win = window as AugmentedWindow;
    win.__TAURI_INTERNALS__ = {};

    const actionOk: GitActionResult = {
      ok: true,
      summary: 'Operation completed',
      stdout: '',
      stderr: '',
      hasConflicts: false,
    };
    const repoInfo: GitRepoInfo = {
      repoRoot: '/repo/cleardiff',
      currentBranch: 'main',
      headShortSha: 'abc1234',
      isDirty: true,
      localBranches: ['main', 'feature/v110', 'obsolete-branch'],
      remoteBranches: ['origin/main', 'upstream/main'],
      tags: ['v1.10.0'],
      commits: [
        {
          hash: 'abc1234567890',
          shortHash: 'abc1234',
          author: 'Dev',
          date: '2026-12-29',
          subject: 'feat: v1.10.0 git sync bar',
        },
      ],
      stashes: [],
      conflictFiles: ['config/release.json'],
    };
    const cmpRes: GitCompareResult = {
      repoRoot: '/repo/cleardiff',
      leftRef: 'HEAD',
      rightRef: '__WORKING_TREE__',
      files: [
        {
          path: 'config/release.json',
          status: 'modified',
          additions: 1,
          deletions: 1,
          isBinary: false,
        },
      ],
      commits: repoInfo.commits,
      stats: {
        totalFiles: 1,
        added: 0,
        modified: 1,
        deleted: 0,
        renamed: 0,
        typeChanged: 0,
        totalAdditions: 1,
        totalDeletions: 1,
      },
    };
    const statusEntries: GitStatusEntry[] = [
      {
        path: 'config/release.json',
        indexStatus: 'U',
        worktreeStatus: 'U',
        isStaged: false,
        hasUnstaged: true,
        isUntracked: false,
        isConflicted: true,
      },
    ];
    const cleanDoc: TextFileDocument = {
      path: 'config/release.json',
      fileName: 'release.json',
      content: '{"version":"1.10.0"}\n',
      encoding: 'UTF-8',
      hasBom: false,
      lineEnding: 'LF',
      byteSize: 21,
      lineCount: 1,
      language: 'json',
      isBinary: false,
      readOnly: false,
    };
    const diffRes: TextDiffResult = {
      rows: [],
      hunks: [],
      stats: {
        totalRows: 0,
        sameLines: 0,
        unimportantLines: 0,
        changedLines: 0,
        leftOnlyLines: 0,
        rightOnlyLines: 0,
        totalHunks: 0,
      },
    };

    ipcMocks.inspectGitRepo.mockResolvedValue(repoInfo);
    ipcMocks.compareGitRefs.mockResolvedValue(cmpRes);
    ipcMocks.compareGitRefsMergeBase.mockResolvedValue(cmpRes);
    ipcMocks.getGitStatusEntries.mockResolvedValue(statusEntries);
    ipcMocks.gitListSubmodules.mockResolvedValue([]);
    ipcMocks.readGitFileContent.mockResolvedValue(cleanDoc);
    ipcMocks.diffTexts.mockResolvedValue(diffRes);
    ipcMocks.gitSwitchBranch.mockResolvedValue(actionOk);
    ipcMocks.gitCreateBranch.mockResolvedValue(actionOk);
    ipcMocks.gitDeleteBranch.mockResolvedValue(actionOk);
    ipcMocks.gitFetchRemote.mockResolvedValue(actionOk);
    ipcMocks.gitPullRemote.mockResolvedValue(actionOk);
    ipcMocks.gitPushRemote.mockResolvedValue(actionOk);
    ipcMocks.gitMergeBranch.mockResolvedValue(actionOk);
    ipcMocks.gitAbortMerge.mockResolvedValue(actionOk);
    ipcMocks.gitCherryPick.mockResolvedValue(actionOk);
    ipcMocks.gitMarkConflictResolved.mockResolvedValue(actionOk);

    const wrapper = trackMount(
      mount(GitCompareView, {
        props: {
          leftPath: '/repo/cleardiff',
          rightPath: 'HEAD..__WORKING_TREE__',
        },
      }),
    );
    await flushPromises();

    const bar = wrapper.find('[data-testid="git-branch-sync-bar"]');
    expect(bar.exists()).toBe(true);

    // 1. gitSwitchBranch
    await bar.find('[data-testid="select-git-branch"]').setValue('feature/v110');
    await flushPromises();
    expect(ipcMocks.gitSwitchBranch).toHaveBeenCalledWith('/repo/cleardiff', 'feature/v110');

    // 2. gitCreateBranch
    await bar.find('[data-testid="btn-git-create-branch-toggle"]').trigger('click');
    await flushPromises();
    await bar.find('[data-testid="input-git-new-branch"]').setValue('feature/release-110');
    await bar.find('[data-testid="input-git-start-point"]').setValue('main');
    await bar.find('[data-testid="btn-git-create-branch-submit"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitCreateBranch).toHaveBeenCalledWith(
      '/repo/cleardiff',
      'feature/release-110',
      'main',
      true,
    );

    // 3. gitDeleteBranch (with appConfirm approval)
    await bar.find('[data-testid="btn-git-delete-branch-toggle"]').trigger('click');
    await flushPromises();
    await bar.find('[data-testid="select-git-delete-branch"]').setValue('obsolete-branch');
    await bar.find('[data-testid="chk-git-delete-force"]').setValue(true);
    await bar.find('[data-testid="btn-git-delete-branch-submit"]').trigger('click');
    await flushPromises();
    expect(activeAppDialog.value?.kind).toBe('confirm');
    resolveActiveAppDialog(true);
    await flushPromises();
    expect(ipcMocks.gitDeleteBranch).toHaveBeenCalledWith('/repo/cleardiff', 'obsolete-branch', true);

    // 4-6. gitFetchRemote, gitPullRemote, gitPushRemote with sync options
    await bar.find('[data-testid="btn-git-sync-opts-toggle"]').trigger('click');
    await flushPromises();
    await bar.find('[data-testid="input-git-remote-name"]').setValue('upstream');
    await bar.find('[data-testid="chk-git-fetch-prune"]').setValue(true);
    await bar.find('[data-testid="chk-git-pull-rebase"]').setValue(true);
    await bar.find('[data-testid="chk-git-push-upstream"]').setValue(true);

    await bar.find('[data-testid="btn-git-fetch"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitFetchRemote).toHaveBeenCalledWith('/repo/cleardiff', 'upstream', true);

    await bar.find('[data-testid="btn-git-pull"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitPullRemote).toHaveBeenCalledWith('/repo/cleardiff', 'upstream', null, true);

    await bar.find('[data-testid="btn-git-push"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitPushRemote).toHaveBeenCalledWith('/repo/cleardiff', 'upstream', null, true);

    // 7. gitMergeBranch
    await bar.find('[data-testid="btn-git-merge-toggle"]').trigger('click');
    await flushPromises();
    await bar.find('[data-testid="select-git-merge-target"]').setValue('feature/v110');
    await bar.find('[data-testid="chk-git-merge-noff"]').setValue(true);
    await bar.find('[data-testid="btn-git-merge-submit"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitMergeBranch).toHaveBeenCalledWith('/repo/cleardiff', 'feature/v110', true);

    // 8. gitAbortMerge (with appConfirm approval)
    const abortBtn = bar.find('[data-testid="btn-git-abort-merge"]');
    expect(abortBtn.exists()).toBe(true);
    await abortBtn.trigger('click');
    await flushPromises();
    expect(activeAppDialog.value?.kind).toBe('confirm');
    resolveActiveAppDialog(true);
    await flushPromises();
    expect(ipcMocks.gitAbortMerge).toHaveBeenCalledWith('/repo/cleardiff');

    // 9. gitMarkConflictResolved
    const markBtn = wrapper.find('[data-testid="btn-git-mark-resolved"]');
    expect(markBtn.exists()).toBe(true);
    await markBtn.trigger('click');
    await flushPromises();
    expect(ipcMocks.gitMarkConflictResolved).toHaveBeenCalledWith(
      '/repo/cleardiff',
      'config/release.json',
    );

    // 10. gitCherryPick from Commits tab (with appConfirm approval)
    await wrapper.findAll('.git-stab')[1].trigger('click');
    await flushPromises();
    const cherryBtn = wrapper.find('[data-testid="btn-git-cherry-pick"]');
    expect(cherryBtn.exists()).toBe(true);
    await cherryBtn.trigger('click');
    await flushPromises();
    expect(activeAppDialog.value?.kind).toBe('confirm');
    resolveActiveAppDialog(true);
    await flushPromises();
    expect(ipcMocks.gitCherryPick).toHaveBeenCalledWith('/repo/cleardiff', 'abc1234567890');
  });
});

// ---------------------------------------------------------------------------
// 21. Modals.vue + EnterprisePolicyPanel + ConvertersKeybindingsPanel (v1.10.0)
// ---------------------------------------------------------------------------
describe('Modals.vue EnterprisePolicyPanel & Custom PDF Renderer Path (v1.10.0)', () => {
  it('saves Offline Enterprise Policy via setEnterpriseOfflinePolicy and persists Custom PDF Visual Renderer Path', async () => {
    const win = window as AugmentedWindow;
    win.__TAURI_INTERNALS__ = {};

    const basePrefs: AppPreferences = {
      locale: 'en',
      theme: 'light',
      fontSize: 13,
      tabSize: 4,
      showLineNumbers: true,
      showWhitespace: false,
      wordWrap: false,
      confirmBeforeDelete: true,
      timestampToleranceSecs: 2,
      pdfRendererPath: '',
    };
    const appInfo: AppInfoDto = {
      version: '1.10.0',
      platform: 'windows',
      arch: 'x86_64',
      workspaceDir: 'C:\\workspace',
      distributionChannel: 'direct',
    };

    ipcMocks.pickFile.mockResolvedValue('/usr/local/bin/mutool');

    const wrapper = trackMount(
      mount(Modals, {
        props: {
          modal: 'preferences',
          preferences: basePrefs,
          appInfo,
          saveDraft: { kind: 'textCompare', leftPath: '', rightPath: '' },
        },
      }),
    );
    await flushPromises();

    // Tab 2 (Advanced): ConvertersKeybindingsPanel Custom PDF Visual Renderer Path
    await wrapper.find('[data-testid="pref-tab-advanced"]').trigger('click');
    await flushPromises();

    const pdfPathInput = wrapper.find('[data-testid="input-pdf-renderer-path"]');
    expect(pdfPathInput.exists()).toBe(true);
    await pdfPathInput.setValue('/usr/bin/pdftoppm');
    expect((pdfPathInput.element as HTMLInputElement).value).toBe('/usr/bin/pdftoppm');

    // Browse button delegates to pickFile and updates input-pdf-renderer-path
    await wrapper.find('[data-testid="btn-pick-pdf-renderer"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.pickFile).toHaveBeenCalledTimes(1);
    expect((pdfPathInput.element as HTMLInputElement).value).toBe('/usr/local/bin/mutool');

    // Tab 3 (Updates & Security): EnterprisePolicyPanel Offline Enterprise Policy Configurator
    await wrapper.find('[data-testid="pref-tab-updates"]').trigger('click');
    await flushPromises();

    const policyEditor = wrapper.find('[data-testid="enterprise-policy-editor"]');
    expect(policyEditor.exists()).toBe(true);
    await policyEditor.find('[data-testid="policy-org-name"]').setValue('ClearDiff SecOps');
    await policyEditor.find('[data-testid="policy-max-file-size-mb"]').setValue('128');
    await policyEditor
      .find('[data-testid="policy-floating-license-url"]')
      .setValue('https://license.corp.internal');
    await policyEditor.find('[data-testid="policy-disable-auto-update"]').setValue(true);
    await policyEditor.find('[data-testid="policy-lock-checkUpdates"]').setValue(true);

    await policyEditor.find('[data-testid="btn-save-enterprise-policy"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.setEnterpriseOfflinePolicy).toHaveBeenCalledWith(true);

    const savedDraftRaw = localStorage.getItem('cleardiff.enterpriseOfflinePolicyDraft.v1');
    expect(savedDraftRaw).toBeTruthy();
    const savedDraft = JSON.parse(savedDraftRaw!) as {
      organizationName: string;
      maxFileSizeMb: number;
      disableAutoUpdate: boolean;
      lockedFields: string[];
    };
    expect(savedDraft.organizationName).toBe('ClearDiff SecOps');
    expect(savedDraft.maxFileSizeMb).toBe(128);
    expect(savedDraft.disableAutoUpdate).toBe(true);
    expect(savedDraft.lockedFields).toContain('checkUpdates');

    // Save preferences emits pdfRendererPath
    await wrapper.find('.modal-prefs .modal-footer button.btn.primary').trigger('click');
    await flushPromises();
    const emitted = wrapper.emitted('save-preferences');
    expect(emitted).toBeTruthy();
    expect((emitted![0][0] as AppPreferences).pdfRendererPath).toBe('/usr/local/bin/mutool');
  });
});

// ---------------------------------------------------------------------------
// 22. RemoteConnectModal.vue (v1.10.0: SFTP ProxyJump/ssh-agent & HarmonyOS Unlock)
// ---------------------------------------------------------------------------
describe('RemoteConnectModal.vue ProxyJump, ssh-agent & HarmonyOS Unlock (v1.10.0)', () => {
  it('auto-fills ProxyJump from SSH config and persists sshProxyJump & sshUseAgent across save and selection', async () => {
    const existingSftp: RemoteProfile = {
      id: 'prof-bastion',
      name: 'Bastion SFTP',
      protocol: 'sftp',
      host: '10.1.0.8',
      port: 22,
      username: 'ops',
      basePath: '/var/app',
      bucket: '',
      region: '',
      useTls: true,
      pathStyle: true,
      privateKeyPath: '~/.ssh/id_ed25519',
      hostFingerprint: '',
      hasSecret: true,
      sshProxyJump: 'admin@jump.internal:2200',
      sshUseAgent: true,
    };
    const sshHint: SshConfigHint = {
      hostAlias: 'edge-node',
      hostname: '10.2.0.9',
      user: 'deploy',
      port: 2222,
      identityFile: '~/.ssh/id_edge',
      proxyJump: 'bastion@gw.corp:22',
    };

    ipcMocks.listRemoteProfiles.mockResolvedValue([existingSftp]);
    ipcMocks.parseSshConfig.mockResolvedValue(sshHint);
    ipcMocks.saveRemoteProfile.mockImplementation(async (profile: RemoteProfile) => ({
      ...profile,
      id: profile.id || 'prof-saved-110',
      hasSecret: true,
    }));

    const wrapper = trackMount(
      mount(RemoteConnectModal, {
        props: { open: true },
      }),
    );
    await flushPromises();

    // Auto-fill ProxyJump via SSH config import
    const sshBar = wrapper.find('[data-testid="sftp-import-bar"]');
    await sshBar.find('input').setValue('edge-node');
    await sshBar.find('[data-testid="btn-import-ssh-config"]').trigger('click');
    await flushPromises();

    const proxyJumpInput = wrapper.find('[data-testid="input-sftp-proxy-jump"]');
    const sshAgentChk = wrapper.find('[data-testid="chk-sftp-use-agent"]');
    expect((proxyJumpInput.element as HTMLInputElement).value).toBe('bastion@gw.corp:22');
    expect((sshAgentChk.element as HTMLInputElement).checked).toBe(false);

    // Update ProxyJump (multi-hop) + enable ssh-agent and submit save
    await proxyJumpInput.setValue('jump1@b1.corp:22, jump2@b2.corp:2222');
    await sshAgentChk.setValue(true);
    await wrapper.find('form.cd-rem-form').trigger('submit.prevent');
    await flushPromises();

    expect(ipcMocks.saveRemoteProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        protocol: 'sftp',
        host: '10.2.0.9',
        port: 2222,
        sshProxyJump: 'jump1@b1.corp:22, jump2@b2.corp:2222',
        sshUseAgent: true,
      }),
      expect.any(Object),
    );

    // Clicking saved Bastion SFTP profile restores persisted sshProxyJump & sshUseAgent
    await wrapper.find('.cd-rem-item').trigger('click');
    await flushPromises();
    expect((proxyJumpInput.element as HTMLInputElement).value).toBe('admin@jump.internal:2200');
    expect((sshAgentChk.element as HTMLInputElement).checked).toBe(true);
  });

  it('unlocks WebDAV & Cloud Drive profiles in HarmonyOS runtime while marking socket protocols desktop-only', async () => {
    const win = window as AugmentedWindow;
    delete win.__TAURI_INTERNALS__;
    win.__CLEARDIFF_HARMONY__ = {
      getPlatform: () => 'harmonyos-pc',
      getAppVersion: () => '1.10.0',
    };

    const testOk: RemoteTestResult = {
      ok: true,
      protocol: 'webdav',
      summary: 'WebDAV reachable',
      sampleEntries: 3,
    };
    ipcMocks.listRemoteProfiles.mockResolvedValue([]);
    ipcMocks.testRemoteProfile.mockResolvedValue(testOk);
    ipcMocks.saveRemoteProfile.mockImplementation(async (profile: RemoteProfile) => ({
      ...profile,
      id: 'harm-webdav-1',
      hasSecret: true,
    }));

    const wrapper = trackMount(
      mount(RemoteConnectModal, {
        props: { open: true },
      }),
    );
    await flushPromises();

    const protoSelect = wrapper.find('[data-testid="remote-protocol-select"]');
    const footerBtns = wrapper.findAll('.cd-rem-footer button');
    const testBtn = footerBtns[0];
    const saveBtn = footerBtns[1];

    // HarmonyOS defaults to WebDAV with Test & Save unlocked
    expect((protoSelect.element as HTMLSelectElement).value).toBe('webdav');
    expect(wrapper.find('[data-testid="harmony-desktop-only-hint"]').exists()).toBe(false);
    expect(testBtn.attributes('disabled')).toBeUndefined();
    expect(saveBtn.attributes('disabled')).toBeUndefined();

    // Test & Save work on WebDAV in HarmonyOS
    await wrapper.find('.cd-rem-form input[placeholder="Prod SFTP / Aliyun OSS"]').setValue('Harmony WebDAV');
    await wrapper.find('.cd-rem-form input[placeholder="https://dav.example.com"]').setValue('https://dav.corp.example');
    await testBtn.trigger('click');
    await flushPromises();
    expect(ipcMocks.testRemoteProfile).toHaveBeenCalledWith(
      expect.objectContaining({ protocol: 'webdav', host: 'https://dav.corp.example' }),
      expect.any(Object),
    );
    await wrapper.find('form.cd-rem-form').trigger('submit.prevent');
    await flushPromises();
    expect(ipcMocks.saveRemoteProfile).toHaveBeenCalledWith(
      expect.objectContaining({ protocol: 'webdav', name: 'Harmony WebDAV' }),
      expect.any(Object),
    );

    // Switching to Cloud Drive (OneDrive) stays unlocked and shows Harmony token guidance
    await protoSelect.setValue('oneDrive');
    await flushPromises();
    expect(wrapper.find('[data-testid="harmony-cloud-token-hint"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="harmony-desktop-only-hint"]').exists()).toBe(false);
    expect(testBtn.attributes('disabled')).toBeUndefined();
    expect(saveBtn.attributes('disabled')).toBeUndefined();

    // Switching to SFTP (desktop-only socket) shows desktop-only notice and disables Test & Save
    await protoSelect.setValue('sftp');
    await flushPromises();
    expect(wrapper.find('[data-testid="harmony-desktop-only-hint"]').exists()).toBe(true);
    expect(testBtn.attributes('disabled')).toBeDefined();
    expect(saveBtn.attributes('disabled')).toBeDefined();
  });
});

// ---------------------------------------------------------------------------
// 24. TextRulesPopover.vue (v1.11.0 Grammar Importance & Code Structure Preset)
// ---------------------------------------------------------------------------
describe('TextRulesPopover.vue (v1.11.0)', () => {
  function makeBaseDiffOptions(overrides: Partial<ExtendedDiffOptions> = {}): ExtendedDiffOptions {
    return {
      ignoreCase: false,
      whitespace: 'exact',
      ignoreBlankLines: false,
      ignoreLineEndings: false,
      ignoreComments: false,
      unimportantRegexes: [],
      algorithm: 'myers',
      computeInline: true,
      wordLevelInline: false,
      ignoreNumbers: false,
      detectMoved: false,
      movedMinLines: 3,
      ignoreStrings: false,
      ignoreKeywords: false,
      ignoreIdentifiers: false,
      ...overrides,
    };
  }

  it('toggles ignoreStrings, ignoreKeywords, ignoreIdentifiers and Code Structure Preset cleanly', async () => {
    const wrapper = trackMount(
      mount(TextRulesPopover, {
        props: {
          mode: 'rules',
          diffOptions: makeBaseDiffOptions(),
        },
      }),
    );

    const chkStrings = wrapper.find('[data-testid="chk-ignore-strings"]');
    const chkKeywords = wrapper.find('[data-testid="chk-ignore-keywords"]');
    const chkIdentifiers = wrapper.find('[data-testid="chk-ignore-identifiers"]');
    const presetBtn = wrapper.find('[data-testid="btn-code-structure-preset"]');

    expect(chkStrings.exists()).toBe(true);
    expect(chkKeywords.exists()).toBe(true);
    expect(chkIdentifiers.exists()).toBe(true);
    expect(presetBtn.exists()).toBe(true);
    expect(presetBtn.attributes('aria-pressed')).toBe('false');

    // Individual grammar importance checkboxes
    await chkStrings.setValue(true);
    await chkKeywords.setValue(true);
    await chkIdentifiers.setValue(true);

    const emittedOpts = wrapper.emitted('update:diffOptions');
    expect(emittedOpts).toBeTruthy();
    expect((emittedOpts![0][0] as ExtendedDiffOptions).ignoreStrings).toBe(true);
    expect((emittedOpts![1][0] as ExtendedDiffOptions).ignoreKeywords).toBe(true);
    expect((emittedOpts![2][0] as ExtendedDiffOptions).ignoreIdentifiers).toBe(true);

    // Code Structure Preset enables ignoreComments + ignoreStrings + ignoreIdentifiers and clears ignoreKeywords
    await presetBtn.trigger('click');
    const afterEnable = wrapper.emitted('update:diffOptions')!.at(-1)![0] as ExtendedDiffOptions;
    expect(afterEnable.ignoreComments).toBe(true);
    expect(afterEnable.ignoreStrings).toBe(true);
    expect(afterEnable.ignoreIdentifiers).toBe(true);
    expect(afterEnable.ignoreKeywords).toBe(false);

    // Passing active preset state reflects aria-pressed=true, and clicking again turns it off
    await wrapper.setProps({ diffOptions: afterEnable });
    expect(presetBtn.attributes('aria-pressed')).toBe('true');

    await presetBtn.trigger('click');
    const afterDisable = wrapper.emitted('update:diffOptions')!.at(-1)![0] as ExtendedDiffOptions;
    expect(afterDisable.ignoreComments).toBe(false);
    expect(afterDisable.ignoreStrings).toBe(false);
    expect(afterDisable.ignoreIdentifiers).toBe(false);
    expect(afterDisable.ignoreKeywords).toBe(false);
    expect(wrapper.emitted('rule-change')?.length).toBe(5);
  });
});

// ---------------------------------------------------------------------------
// 25. MarkdownDiffPreview.vue (v1.11.0 Safe AST Renderer & Zero-XSS Guard)
// ---------------------------------------------------------------------------
describe('MarkdownDiffPreview.vue (v1.11.0)', () => {
  it('renders headings, tables, code blocks & lists safely while neutralizing <script>, <img> and javascript: links', async () => {
    const leftMd = [
      '# Release Notes v1.10',
      '',
      'Intro with **bold**, *italic*, and `inlineCode()`.',
      '',
      '- [x] Ready item',
      '- [ ] Pending item',
      '',
      '| Metric | Value |',
      '| --- | ---: |',
      '| Latency | 24ms |',
      '',
      '```ts',
      'const ok = true;',
      '```',
      '',
      'Safe link: [Docs](https://fwpt.cn/docs)',
      'Evil script: <script>alert(1)</script> and <img src=x onerror=alert(1)>',
      'Evil link: [Click XSS](javascript:alert(1)) and [Data XSS](data:text/html,<script>alert(2)</script>)',
    ].join('\n');

    const rightMd = [
      '# Release Notes v1.11',
      '',
      'Intro with **bold**, *italic*, and `inlineCode()`.',
      '',
      '- [x] Ready item',
      '- [x] Completed item',
      '',
      '| Metric | Value |',
      '| --- | ---: |',
      '| Latency | 12ms |',
      '',
      '```ts',
      'const ok = true;',
      '```',
      '',
      '> Newly added summary quote',
    ].join('\n');

    const wrapper = trackMount(
      mount(MarkdownDiffPreview, {
        props: {
          leftText: leftMd,
          rightText: rightMd,
          leftTitle: 'notes-v110.md',
          rightTitle: 'notes-v111.md',
        },
      }),
    );

    expect(wrapper.find('[data-testid="markdown-diff-preview"]').exists()).toBe(true);
    const leftPane = wrapper.find('[data-testid="md-pane-left"]');
    const rightPane = wrapper.find('[data-testid="md-pane-right"]');

    // Semantic HTML blocks rendered cleanly
    expect(leftPane.find('h1.md-heading').text()).toContain('Release Notes v1.10');
    expect(rightPane.find('h1.md-heading').text()).toContain('Release Notes v1.11');
    expect(leftPane.find('table.md-table').exists()).toBe(true);
    expect(leftPane.find('table.md-table').text()).toContain('24ms');
    expect(rightPane.find('table.md-table').text()).toContain('12ms');
    expect(leftPane.find('pre.md-pre code').text()).toContain('const ok = true;');
    expect(leftPane.findAll('ul.md-list li').length).toBe(2);
    expect(rightPane.find('blockquote.md-quote').text()).toContain('Newly added summary quote');

    // Safe https link preserved with noopener noreferrer
    const links = leftPane.findAll('a.md-link');
    expect(links.length).toBe(1);
    expect(links[0].attributes('href')).toBe('https://fwpt.cn/docs');
    expect(links[0].attributes('rel')).toContain('noopener');

    // Zero-XSS assertions: ZERO <script>, ZERO <img>, ZERO javascript:/data: hrefs, ZERO inline event handlers
    expect(wrapper.element.querySelectorAll('script').length).toBe(0);
    expect(wrapper.element.querySelectorAll('img').length).toBe(0);
    const allAnchors = Array.from(wrapper.element.querySelectorAll('a'));
    for (const a of allAnchors) {
      const href = (a.getAttribute('href') || '').trim().toLowerCase();
      expect(href.startsWith('http://') || href.startsWith('https://')).toBe(true);
      expect(href.startsWith('javascript:')).toBe(false);
      expect(href.startsWith('data:')).toBe(false);
    }
    expect(wrapper.element.querySelectorAll('[onerror],[onclick],[onload]').length).toBe(0);
    // Raw script text is rendered harmlessly as escaped text
    expect(leftPane.text()).toContain('<script>alert(1)</script>');
    expect(leftPane.text()).toContain('Click XSS');

    // Diffs Only toggle hides equal blocks (e.g. unchanged code block)
    const totalLeftCardsBefore = leftPane.findAll('article.md-block-card').length;
    await wrapper.find('[data-testid="btn-md-diffs-only"]').trigger('click');
    const totalLeftCardsAfter = leftPane.findAll('article.md-block-card').length;
    expect(totalLeftCardsAfter).toBeLessThan(totalLeftCardsBefore);

    // Jump-to-line & close events
    await leftPane.find('button.md-line-jump').trigger('click');
    expect(wrapper.emitted('jump-line')?.[0]).toEqual(['left', 1]);
    await wrapper.find('[data-testid="btn-md-preview-close"]').trigger('click');
    expect(wrapper.emitted('close')).toBeTruthy();
  });
});

// ---------------------------------------------------------------------------
// 26. FolderInsightsModal.vue (v1.11.0 Duplicates, Size Breakdown & Largest)
// ---------------------------------------------------------------------------
describe('FolderInsightsModal.vue (v1.11.0)', () => {
  it('renders Duplicates, Size Breakdown, and Largest Files tabs from mocked analyzeFolderInsights', async () => {
    const mockReport: FolderInsightsReport = {
      totalFiles: 12,
      totalBytes: 245760,
      leftBytes: 143360,
      rightBytes: 102400,
      totalDuplicateFiles: 2,
      totalWastedBytes: 40960,
      duplicateGroups: [
        {
          sha256: 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
          sizeBytes: 20480,
          wastedBytes: 40960,
          entries: [
            {
              side: 'left',
              relPath: 'assets/logo-copy-1.png',
              fullPath: '/ws/left/assets/logo-copy-1.png',
              modifiedMs: 1700000000000,
            },
            {
              side: 'right',
              relPath: 'assets/logo-copy-2.png',
              fullPath: '/ws/right/assets/logo-copy-2.png',
              modifiedMs: 1700000001000,
            },
          ],
        },
      ],
      extensionBreakdown: [
        { extension: '.png', fileCount: 5, totalBytes: 163840, percent: 66.7 },
        { extension: '.ts', fileCount: 7, totalBytes: 81920, percent: 33.3 },
      ],
      largestDirs: [
        { side: 'left', relPath: 'assets', fileCount: 5, totalBytes: 122880 },
        { side: 'right', relPath: 'src', fileCount: 7, totalBytes: 81920 },
      ],
      largestFiles: [
        { side: 'left', relPath: 'assets/hero-banner.png', fullPath: '/ws/left/assets/hero-banner.png', sizeBytes: 98304 },
        { side: 'right', relPath: 'src/bundle.ts', fullPath: '/ws/right/src/bundle.ts', sizeBytes: 65536 },
      ],
    };

    ipcMocks.analyzeFolderInsights.mockResolvedValue(mockReport);
    ipcMocks.deletePath.mockResolvedValue(undefined);

    const wrapper = trackMount(
      mount(FolderInsightsModal, {
        props: {
          open: true,
          leftPath: '/ws/left',
          rightPath: '/ws/right',
          confirmBeforeDelete: false,
        },
      }),
    );
    await flushPromises();

    expect(ipcMocks.analyzeFolderInsights).toHaveBeenCalledWith(
      '/ws/left',
      '/ws/right',
      null,
      expect.objectContaining({ signal: expect.any(AbortSignal) }),
    );

    // Tab 1: Duplicates (default active, first 3 groups auto-expanded)
    const dupPane = wrapper.find('[data-testid="fi-pane-duplicates"]');
    expect(dupPane.exists()).toBe(true);
    expect(dupPane.findAll('[data-testid="fi-dup-group"]').length).toBe(1);
    expect(dupPane.text()).toContain('e3b0c44298fc');
    expect(dupPane.text()).toContain('assets/logo-copy-1.png');
    expect(dupPane.text()).toContain('assets/logo-copy-2.png');

    // Tab 2: Size Breakdown
    await wrapper.find('[data-testid="tab-fi-breakdown"]').trigger('click');
    const breakdownPane = wrapper.find('[data-testid="fi-pane-breakdown"]');
    expect(breakdownPane.exists()).toBe(true);
    expect(breakdownPane.text()).toContain('.png');
    expect(breakdownPane.text()).toContain('66.7%');
    expect(breakdownPane.text()).toContain('.ts');
    expect(breakdownPane.text()).toContain('assets');

    // Tab 3: Largest Files + Locate button emits jump-to & close
    await wrapper.find('[data-testid="tab-fi-largest"]').trigger('click');
    const largestPane = wrapper.find('[data-testid="fi-pane-largest"]');
    expect(largestPane.exists()).toBe(true);
    expect(largestPane.text()).toContain('assets/hero-banner.png');
    expect(largestPane.text()).toContain('src/bundle.ts');

    await largestPane.find('tbody button').trigger('click');
    expect(wrapper.emitted('jump-to')?.[0]).toEqual(['assets/hero-banner.png']);
    expect(wrapper.emitted('close')).toBeTruthy();
  });
});

// ---------------------------------------------------------------------------
// 27. BatchScriptModal.vue (v1.11.0 Templates, Dry-Run & Structured Logs)
// ---------------------------------------------------------------------------
describe('BatchScriptModal.vue (v1.11.0)', () => {
  it('populates templates, defaults Dry-Run to true, executes runBatchScript, and renders structured logs & errors', async () => {
    const okRes: BatchScriptRunResult = {
      ok: true,
      exitCode: 1,
      executedSteps: 5,
      logs: [
        'Loaded left=/ws/left right=/ws/right',
        '[DRY-RUN] sync mirror-lr planned 3 copies',
      ],
      errors: [],
    };
    const errRes: BatchScriptRunResult = {
      ok: false,
      exitCode: 2,
      executedSteps: 2,
      logs: ['Loaded left=/ws/left right=/ws/right'],
      errors: ['script line 3: unknown directive "invalid-cmd"'],
    };

    ipcMocks.runBatchScript.mockResolvedValueOnce(okRes).mockResolvedValueOnce(errRes);

    const wrapper = trackMount(
      mount(BatchScriptModal, {
        props: {
          open: true,
          leftPath: '/ws/left',
          rightPath: '/ws/right',
        },
      }),
    );
    await flushPromises();

    // Dry-run defaults to true
    const dryChk = wrapper.find('[data-testid="chk-batch-dry-run"]');
    expect((dryChk.element as HTMLInputElement).checked).toBe(true);

    // Template button populates script editor
    const textarea = wrapper.find('[data-testid="textarea-batch-script"]');
    await wrapper.find('[data-testid="btn-bs-tpl-folder-html"]').trigger('click');
    expect((textarea.element as HTMLTextAreaElement).value).toContain('folder-diff-report.html');

    await wrapper.find('[data-testid="btn-bs-tpl-redline-doc"]').trigger('click');
    expect((textarea.element as HTMLTextAreaElement).value).toContain('redline-report.html');

    await wrapper.find('[data-testid="btn-bs-tpl-snapshot-backup"]').trigger('click');
    expect((textarea.element as HTMLTextAreaElement).value).toContain('baseline-snapshot.cdsnap');

    // Run Script (Dry-Run = true)
    await wrapper.find('[data-testid="btn-batch-run"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.runBatchScript).toHaveBeenNthCalledWith(
      1,
      expect.stringContaining('baseline-snapshot.cdsnap'),
      ['/ws/left', '/ws/right'],
      true,
    );
    expect(wrapper.find('[data-testid="bs-status-pill"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="bs-logs-block"]').text()).toContain('[DRY-RUN] sync mirror-lr');
    expect(wrapper.find('[data-testid="bs-errors-block"]').exists()).toBe(false);
    expect(wrapper.emitted('executed')?.[0]).toEqual([okRes, true]);

    // Switch off Dry-Run and trigger error result
    await dryChk.setValue(false);
    await textarea.setValue('load "%1" "%2"\ninvalid-cmd');
    await wrapper.find('[data-testid="btn-batch-run"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.runBatchScript).toHaveBeenNthCalledWith(
      2,
      'load "%1" "%2"\ninvalid-cmd',
      ['/ws/left', '/ws/right'],
      false,
    );
    expect(wrapper.find('[data-testid="bs-errors-block"]').text()).toContain('unknown directive "invalid-cmd"');
    expect(wrapper.emitted('executed')?.[1]).toEqual([errRes, false]);
  });
});

// ---------------------------------------------------------------------------
// 28. TableCompareView.vue (v1.11.0 Fixed-Widths, Column Summaries & 3-Way Merge)
// ---------------------------------------------------------------------------
describe('TableCompareView.vue (v1.11.0)', () => {
  it('supports Fixed-Widths input, collapsible Column Summaries bar, and 3-Way Table Merge conflict resolution + export', async () => {
    const tableRes: TableCompareResult = {
      headers: ['SKU', 'Revenue', 'Margin'],
      leftSheets: [],
      rightSheets: [],
      alignedByHeader: true,
      rows: [
        {
          rowIndex: 0,
          leftRowNo: 1,
          rightRowNo: 1,
          status: 'diff',
          keyLabel: 'SKU-1',
          cells: [
            { left: 'SKU-1', right: 'SKU-1', equal: true },
            { left: '100', right: '150', equal: false },
            { left: '20', right: '25', equal: false },
          ],
        },
      ],
      stats: {
        totalRows: 1,
        sameRows: 0,
        diffRows: 1,
        leftOnlyRows: 0,
        rightOnlyRows: 0,
        diffCells: 2,
      },
      columnSummaries: [
        {
          colIndex: 1,
          name: 'Revenue',
          leftNonEmpty: 1,
          rightNonEmpty: 1,
          leftNumericCount: 1,
          rightNumericCount: 1,
          leftSum: 100,
          rightSum: 150,
          sumDelta: 50,
          leftAvg: 100,
          rightAvg: 150,
          leftMin: 100,
          rightMin: 150,
          leftMax: 100,
          rightMax: 150,
        },
      ],
    };

    const mergeRes: TableMergeResult = {
      headers: ['SKU', 'Revenue'],
      rows: [
        {
          rowIndex: 0,
          baseRowNo: 1,
          leftRowNo: 1,
          rightRowNo: 1,
          keyLabel: 'SKU-1',
          kind: 'conflict',
          conflictCount: 1,
          includeInOutput: true,
          cells: [
            { base: 'SKU-1', left: 'SKU-1', right: 'SKU-1', merged: 'SKU-1', status: 'equal', conflict: false },
            { base: '100', left: '120', right: '180', merged: '120', status: 'conflict', conflict: true },
          ],
        },
      ],
      mergedRows: [['SKU-1', '120']],
      summary: {
        totalRows: 1,
        equalRows: 0,
        autoLeftRows: 0,
        autoRightRows: 0,
        autoBothSameRows: 0,
        addedLeftRows: 0,
        addedRightRows: 0,
        deletedLeftRows: 0,
        deletedRightRows: 0,
        conflictRows: 1,
        conflictCells: 1,
        outputRows: 1,
      },
      baseSheets: [],
      leftSheets: [],
      rightSheets: [],
    };

    ipcMocks.compareTableFiles.mockResolvedValue(tableRes);
    ipcMocks.mergeTablesThreeWay.mockResolvedValue(mergeRes);
    ipcMocks.saveFileDialog.mockResolvedValue('/out/merged.csv');
    ipcMocks.exportMergedTable.mockResolvedValue(1);

    const wrapper = trackMount(
      mount(TableCompareView, {
        props: {
          leftPath: '/data/sales_v1.csv',
          rightPath: '/data/sales_v2.csv',
        },
      }),
    );
    await flushPromises();

    // Column Summaries collapsible bar renders & toggles cleanly
    const sumBar = wrapper.find('[data-testid="table-column-summary-bar"]');
    expect(sumBar.exists()).toBe(true);
    expect(wrapper.find('[data-testid="col-summary-card-1"]').text()).toContain('Revenue');
    expect(wrapper.find('[data-testid="col-summary-card-1"]').text()).toContain('+50');

    await wrapper.find('[data-testid="btn-table-col-summary-collapse"]').trigger('click');
    expect(wrapper.find('[data-testid="col-summary-card-1"]').exists()).toBe(false);
    await wrapper.find('[data-testid="btn-table-col-summary"]').trigger('click');
    expect(wrapper.find('[data-testid="col-summary-card-1"]').exists()).toBe(true);

    // Fixed-Widths input forwards parsed integer widths array to compareTableFiles
    const fwInput = wrapper.find('[data-testid="input-table-fixed-widths"]');
    await fwInput.setValue('10, 12, 20');
    await fwInput.trigger('change');
    await flushPromises();
    expect(ipcMocks.compareTableFiles).toHaveBeenLastCalledWith(
      '/data/sales_v1.csv',
      '/data/sales_v2.csv',
      expect.objectContaining({ fixedWidths: [10, 12, 20] }),
    );

    // Switch to 3-Way Table Merge mode
    await wrapper.find('[data-testid="btn-table-mode-merge3"]').trigger('click');
    const baseInput = wrapper.find('[data-testid="input-table-base-path"]');
    expect(baseInput.exists()).toBe(true);
    await baseInput.setValue('/data/sales_base.csv');
    await wrapper.find('[data-testid="btn-table-run-merge3"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.mergeTablesThreeWay).toHaveBeenCalledWith(
      '/data/sales_base.csv',
      '/data/sales_v1.csv',
      '/data/sales_v2.csv',
      expect.objectContaining({ fixedWidths: [10, 12, 20] }),
    );
    expect(wrapper.find('[data-testid="table-merge-grid"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="table-merge-conflicts-pill"]').text()).toContain('1 / 1');

    // Resolve conflict cell with Use Right -> unresolved count drops to 0 / 1
    await wrapper.find('[data-testid="btn-merge-use-right"]').trigger('click');
    expect(wrapper.find('[data-testid="table-merge-conflicts-pill"]').text()).toContain('0 / 1');

    // Export merged table -> calls saveFileDialog & exportMergedTable with resolved cell value '180'
    await wrapper.find('[data-testid="btn-table-export-merged"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.saveFileDialog).toHaveBeenCalled();
    expect(ipcMocks.exportMergedTable).toHaveBeenCalledWith(
      '/out/merged.csv',
      ['SKU', 'Revenue'],
      [['SKU-1', '180']],
      null,
    );
  });
});

// ---------------------------------------------------------------------------
// 29. PictureCompareView.vue (v1.11.0 SSIM/PSNR, HTML Report & 3-Way Compare)
// ---------------------------------------------------------------------------
describe('PictureCompareView.vue (v1.11.0)', () => {
  it('displays SSIM & PSNR badges, exports HTML report, and toggles 3-Way Compare with pair switching', async () => {
    const tinyPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
    const makeImgRes = (lPath: string, rPath: string, ssim: number, psnrDb: number): ImageCompareResult => ({
      left: {
        path: lPath,
        width: 120,
        height: 80,
        format: 'PNG',
        colorType: 'Rgba8',
        fileSize: 2048,
        sha256: 'aaa',
        dataUrl: tinyPng,
      },
      right: {
        path: rPath,
        width: 120,
        height: 80,
        format: 'PNG',
        colorType: 'Rgba8',
        fileSize: 2100,
        sha256: 'bbb',
        dataUrl: tinyPng,
      },
      diffDataUrl: tinyPng,
      stats: {
        totalPixels: 9600,
        mismatchedPixels: 32,
        mismatchPercent: 0.33,
        maxChannelDelta: 12,
        identical: false,
        sameDimensions: true,
        diffBbox: null,
        ssim,
        psnrDb,
      },
    });

    ipcMocks.compareImagesEx.mockImplementation(async (l: string, r: string) =>
      makeImgRes(l, r, l.includes('base') ? 0.9912 : 0.9754, l.includes('base') ? 41.25 : 35.8),
    );
    ipcMocks.compareImageMetadata.mockResolvedValue(null);
    ipcMocks.exportImageDiffHtml.mockResolvedValue('<!doctype html><html><body>Image Report</body></html>');
    ipcMocks.saveExportReport.mockResolvedValue('/reports/image-diff.html');

    const wrapper = trackMount(
      mount(PictureCompareView, {
        props: {
          leftPath: '/img/left.png',
          rightPath: '/img/right.png',
        },
      }),
    );
    await flushPromises();

    // SSIM & PSNR quality metric badges
    const ssimBadge = wrapper.find('[data-testid="pic-ssim-badge"]');
    const psnrBadge = wrapper.find('[data-testid="pic-psnr-badge"]');
    expect(ssimBadge.exists()).toBe(true);
    expect(psnrBadge.exists()).toBe(true);
    expect(ssimBadge.text()).toContain('0.9754');
    expect(psnrBadge.text()).toContain('35.80 dB');

    // Export HTML Report button
    await wrapper.find('[data-testid="btn-pic-export-html"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.exportImageDiffHtml).toHaveBeenCalledTimes(1);
    expect(ipcMocks.saveExportReport).toHaveBeenCalledWith(
      expect.stringMatching(/^cleardiff-image-diff-\d+\.html$/),
      '<!doctype html><html><body>Image Report</body></html>',
      'HTML Report',
      ['html'],
    );

    // Toggle 3-Way Compare mode, enter base path, and switch diff pairs
    const threeWayBtn = wrapper.find('[data-testid="btn-pic-three-way"]');
    await threeWayBtn.trigger('click');
    await flushPromises();
    expect(threeWayBtn.attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="pic-three-way-pair-bar"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="pic-three-way-grid"]').exists()).toBe(true);

    const baseInput = wrapper.find('[data-testid="input-pic-base-path"]');
    await baseInput.setValue('/img/base.png');
    await wrapper.find('[data-testid="btn-pic-pair-base-left"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.compareImagesEx).toHaveBeenCalledWith(
      '/img/base.png',
      '/img/left.png',
      expect.any(Object),
    );
    expect(wrapper.find('[data-testid="pic-ssim-badge"]').text()).toContain('0.9912');
    expect(wrapper.find('[data-testid="pic-psnr-badge"]').text()).toContain('41.25 dB');
  });
});

// ---------------------------------------------------------------------------
// 30. HexAnalysisDrawer.vue (v1.11.0 Checksums, Entropy & Strings + Offset Jump)
// ---------------------------------------------------------------------------
describe('HexAnalysisDrawer.vue (v1.11.0)', () => {
  it('renders Checksums, Entropy SVG bars, and Readable Strings tabs and emits jump-offset', async () => {
    const leftChk: HexChecksumReport = {
      path: '/bin/a.bin',
      startOffset: 0,
      byteLen: 1024,
      crc32: 'deadbeef',
      md5: '0123456789abcdef0123456789abcdef',
      sha1: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
      sha256: '1111111111111111111111111111111111111111111111111111111111111111',
    };
    const rightChk: HexChecksumReport = {
      path: '/bin/b.bin',
      startOffset: 0,
      byteLen: 1024,
      crc32: 'cafebabe',
      md5: 'fedcba9876543210fedcba9876543210',
      sha1: 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
      sha256: '2222222222222222222222222222222222222222222222222222222222222222',
    };
    const entropyRes: HexEntropyProfile = {
      leftSize: 1024,
      rightSize: 1024,
      leftOverallEntropy: 4.25,
      rightOverallEntropy: 7.82,
      bins: [
        { index: 0, startOffset: 0, length: 512, leftEntropy: 3.1, rightEntropy: 7.75 },
        { index: 1, startOffset: 512, length: 512, leftEntropy: 5.4, rightEntropy: 7.88 },
      ],
    };
    const stringsRes: HexStringsCompareResult = {
      totalLeft: 2,
      totalRight: 2,
      equalCount: 1,
      leftOnlyCount: 1,
      rightOnlyCount: 1,
      truncated: false,
      items: [
        {
          value: 'ClearDiffHeader',
          encoding: 'ASCII',
          status: 'equal',
          leftOffset: 0x10,
          rightOffset: 0x10,
          leftCount: 1,
          rightCount: 1,
        },
        {
          value: 'LegacyTokenV1',
          encoding: 'ASCII',
          status: 'leftOnly',
          leftOffset: 0x40,
          rightOffset: null,
          leftCount: 1,
          rightCount: 0,
        },
        {
          value: 'ModernTokenV2',
          encoding: 'UTF-16LE',
          status: 'rightOnly',
          leftOffset: null,
          rightOffset: 0x80,
          leftCount: 0,
          rightCount: 1,
        },
      ],
    };

    ipcMocks.computeHexChecksums
      .mockResolvedValueOnce(leftChk)
      .mockResolvedValueOnce(rightChk)
      .mockResolvedValueOnce({ ...leftChk, startOffset: 32, byteLen: 16 })
      .mockResolvedValueOnce({ ...rightChk, startOffset: 32, byteLen: 16 });
    ipcMocks.computeHexEntropyProfile.mockResolvedValue(entropyRes);
    ipcMocks.extractAndCompareHexStrings.mockResolvedValue(stringsRes);

    const wrapper = trackMount(
      mount(HexAnalysisDrawer, {
        props: {
          leftPath: '/bin/a.bin',
          rightPath: '/bin/b.bin',
          selectionOffset: 32,
          selectionLength: 16,
          selectionSide: 'left',
        },
      }),
    );
    await flushPromises();

    // Tab 1: Checksums (full file + selection scope)
    expect(ipcMocks.computeHexChecksums).toHaveBeenCalledWith('/bin/a.bin', 0, null);
    expect(ipcMocks.computeHexChecksums).toHaveBeenCalledWith('/bin/b.bin', 0, null);
    const chkPanel = wrapper.find('[data-testid="had-panel-checksums"]');
    expect(chkPanel.text()).toContain('DEADBEEF');
    expect(chkPanel.text()).toContain('CAFEBABE');

    await wrapper.find('[data-testid="had-chk-scope-selection"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.computeHexChecksums).toHaveBeenCalledWith('/bin/a.bin', 32, 16);

    // Tab 2: Entropy Profile + clicking an entropy bin emits jump-offset
    await wrapper.find('[data-testid="had-tab-entropy"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.computeHexEntropyProfile).toHaveBeenCalledWith('/bin/a.bin', '/bin/b.bin', 64);
    const entPanel = wrapper.find('[data-testid="had-panel-entropy"]');
    expect(entPanel.text()).toContain('4.25');
    expect(entPanel.text()).toContain('7.82');
    const entBins = entPanel.findAll('.ent-bin-group');
    expect(entBins.length).toBe(2);
    await entBins[1].trigger('click');
    expect(wrapper.emitted('jump-offset')?.[0]).toEqual([512, 'left', 64]);

    // Tab 3: Readable Strings + clicking an offset link emits jump-offset
    await wrapper.find('[data-testid="had-tab-strings"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.extractAndCompareHexStrings).toHaveBeenCalledWith('/bin/a.bin', '/bin/b.bin', 4, true, 2000);
    const strPanel = wrapper.find('[data-testid="had-panel-strings"]');
    expect(strPanel.text()).toContain('ClearDiffHeader');
    expect(strPanel.text()).toContain('LegacyTokenV1');
    expect(strPanel.text()).toContain('ModernTokenV2');

    // Click right offset link of ModernTokenV2 (UTF-16LE, 13 chars -> 26 bytes)
    const offLinks = strPanel.findAll('button.had-off-link');
    const lastOffLink = offLinks.at(-1)!;
    expect(lastOffLink.text()).toBe('0x00000080');
    await lastOffLink.trigger('click');
    expect(wrapper.emitted('jump-offset')?.[1]).toEqual([0x80, 'right', 26]);
  });
});

// ---------------------------------------------------------------------------
// 31. GitCommitGraph.vue (v1.11.0 Multi-Lane DAG SVG & Pair Compare)
// ---------------------------------------------------------------------------
describe('GitCommitGraph.vue (v1.11.0)', () => {
  it('renders multi-lane DAG SVG with merge commit parents & refs and emits compare-pair for 2 commits', async () => {
    const commits: GitCommitInfo[] = [
      {
        hash: 'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111',
        shortHash: 'aaaa111',
        author: 'Alice',
        date: '2026-12-30T10:00:00Z',
        subject: 'Merge pull request #42 from feature/graph',
        parents: [
          'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222',
          'cccc3333cccc3333cccc3333cccc3333cccc3333',
        ],
        refs: ['HEAD -> main', 'tag: v1.11.0', 'origin/main'],
      },
      {
        hash: 'cccc3333cccc3333cccc3333cccc3333cccc3333',
        shortHash: 'cccc333',
        author: 'Bob',
        date: '2026-12-29T18:00:00Z',
        subject: 'feat(git): add multi-lane commit topology SVG',
        parents: ['bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222'],
        refs: ['develop'],
      },
      {
        hash: 'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222',
        shortHash: 'bbbb222',
        author: 'Alice',
        date: '2026-12-28T09:00:00Z',
        subject: 'chore: initial release baseline',
        parents: [],
        refs: [],
      },
    ];

    const wrapper = trackMount(
      mount(GitCommitGraph, {
        props: {
          commits,
          selectedBase: 'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222',
          selectedTarget: 'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111',
        },
      }),
    );

    const rows = wrapper.findAll('[data-testid="gcg-commit-row"]');
    expect(rows.length).toBe(3);

    // Multi-lane SVG rails & merge node rendering
    const firstRow = rows[0];
    expect(firstRow.find('svg.gcg-svg').exists()).toBe(true);
    // Merge commit forks into 2 parent edge paths + dual ring circles
    expect(firstRow.findAll('svg.gcg-svg path').length).toBeGreaterThanOrEqual(2);
    expect(firstRow.findAll('svg.gcg-svg circle').length).toBeGreaterThanOrEqual(2);
    expect(firstRow.find('.gcg-merge-badge').exists()).toBe(true);

    // Ref pills rendered with proper kinds
    expect(firstRow.find('.gcg-ref-pill.ref-head').text()).toBe('HEAD -> main');
    expect(firstRow.find('.gcg-ref-pill.ref-tag').text()).toBe('tag: v1.11.0');
    expect(firstRow.find('.gcg-ref-pill.ref-remote').text()).toBe('origin/main');
    expect(rows[1].find('.gcg-ref-pill.ref-branch').text()).toBe('develop');

    // Setting Base on row 1 (cccc333) and Target on row 0 (aaaa111) emits compare-pair
    await rows[1].find('[data-testid="btn-gcg-set-base"]').trigger('click');
    expect(wrapper.emitted('compare-pair')?.[0]).toEqual([
      'cccc3333cccc3333cccc3333cccc3333cccc3333',
      'aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111',
    ]);

    // Click row 2 + Shift-Click row 1 also emits compare-pair
    await rows[2].trigger('click');
    expect(wrapper.emitted('select-commit')?.[0]?.[0]).toEqual(commits[2]);
    await rows[1].trigger('click', { shiftKey: true });
    expect(wrapper.emitted('compare-pair')?.at(-1)).toEqual([
      'bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222',
      'cccc3333cccc3333cccc3333cccc3333cccc3333',
    ]);

    // Author filter narrows rows cleanly
    await wrapper.find('[data-testid="select-gcg-author"]').setValue('Bob');
    expect(wrapper.findAll('[data-testid="gcg-commit-row"]').length).toBe(1);
    expect(wrapper.find('[data-testid="gcg-commit-row"]').text()).toContain('cccc333');
  });
});

// ---------------------------------------------------------------------------
// 32. ReviewCommentsDrawer.vue & TextFindReplaceBar.vue (v1.12.0)
// ---------------------------------------------------------------------------
describe('ReviewCommentsDrawer.vue & TextFindReplaceBar.vue (v1.12.0)', () => {
  it('ReviewCommentsDrawer supports adding, filtering open/resolved, toggling resolve, jumping, and deleting comments', async () => {
    const comments: DiffReviewComment[] = [
      {
        id: 'c-open-1',
        side: 'left',
        lineNo: 12,
        author: 'Alice',
        body: 'Verify null guard before dereference',
        status: 'open',
        createdAt: '2027-01-02T09:15:00Z',
      },
      {
        id: 'c-res-2',
        side: 'right',
        lineNo: 28,
        author: 'Bob',
        body: 'Updated retry backoff to 300ms',
        status: 'resolved',
        createdAt: '2027-01-02T09:30:00Z',
      },
    ];

    const wrapper = trackMount(
      mount(ReviewCommentsDrawer, {
        props: {
          comments,
          activeLeftLine: 15,
          activeRightLine: 22,
        },
      }),
    );

    expect(wrapper.find('[data-testid="rc-open-count"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="rc-resolved-count"]').text()).toContain('1');
    expect(wrapper.findAll('.rc-card').length).toBe(2);

    // Filter: Open only -> Resolved only -> All
    await wrapper.find('[data-testid="btn-rc-filter-open"]').trigger('click');
    expect(wrapper.findAll('.rc-card').length).toBe(1);
    expect(wrapper.find('[data-testid="rc-item-c-open-1"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="rc-item-c-res-2"]').exists()).toBe(false);

    await wrapper.find('[data-testid="btn-rc-filter-resolved"]').trigger('click');
    expect(wrapper.findAll('.rc-card').length).toBe(1);
    expect(wrapper.find('[data-testid="rc-item-c-res-2"]').exists()).toBe(true);

    await wrapper.find('[data-testid="btn-rc-filter-all"]').trigger('click');
    expect(wrapper.findAll('.rc-card').length).toBe(2);

    // Add a new comment
    await wrapper.find('[data-testid="select-rc-side"]').setValue('left');
    await wrapper.find('[data-testid="input-rc-line"]').setValue('42');
    await wrapper.find('[data-testid="input-rc-author"]').setValue('Carol');
    await wrapper.find('[data-testid="input-rc-body"]').setValue('Please document timeout contract');
    await wrapper.find('form.rc-composer').trigger('submit');

    expect(wrapper.emitted('add')?.[0]).toEqual([
      {
        side: 'left',
        lineNo: 42,
        author: 'Carol',
        body: 'Please document timeout contract',
      },
    ]);
    expect((wrapper.find('[data-testid="input-rc-body"]').element as HTMLTextAreaElement).value).toBe('');

    // Toggle resolve, jump, delete, close
    await wrapper.find('[data-testid="btn-rc-toggle-c-open-1"]').trigger('click');
    expect(wrapper.emitted('toggle-status')?.[0]).toEqual(['c-open-1']);

    await wrapper.find('[data-testid="btn-rc-jump-c-res-2"]').trigger('click');
    expect(wrapper.emitted('jump')?.[0]).toEqual(['right', 28]);

    await wrapper.find('[data-testid="btn-rc-delete-c-open-1"]').trigger('click');
    expect(wrapper.emitted('delete')?.[0]).toEqual(['c-open-1']);

    await wrapper.find('[data-testid="btn-rc-close"]').trigger('click');
    expect(wrapper.emitted('close')).toHaveLength(1);
  });

  it('TextFindReplaceBar emits find/step/flag/replace/replace-all events and disables replace on regex error', async () => {
    const wrapper = trackMount(
      mount(TextFindReplaceBar, {
        props: {
          findQuery: 'timeout',
          replaceQuery: 'deadline',
          replaceTargetSide: 'left',
          findCaseSensitive: false,
          findWholeWord: false,
          findRegex: false,
          debouncedFindQuery: 'timeout',
          findRegexError: null,
          totalMatchCount: 4,
          matchedRowCount: 3,
          findMatchCounterText: '1 / 4',
          computing: false,
          isSingleFileMode: false,
        },
      }),
    );

    expect(wrapper.find('[data-testid="find-match-counter"]').text()).toBe('1 / 4');

    const findInput = wrapper.find('[data-testid="find-query-input"]');
    await findInput.setValue('retry');
    expect(wrapper.emitted('update:findQuery')?.[0]).toEqual(['retry']);

    await findInput.trigger('keydown', { key: 'Enter' });
    await findInput.trigger('keydown', { key: 'Enter', shiftKey: true });
    await wrapper.find('[data-testid="btn-find-next"]').trigger('click');
    await wrapper.find('[data-testid="btn-find-prev"]').trigger('click');
    expect(wrapper.emitted('find-step')).toEqual([[1], [-1], [1], [-1]]);

    await wrapper.find('[data-testid="btn-find-case"]').trigger('click');
    await wrapper.find('[data-testid="btn-find-whole-word"]').trigger('click');
    await wrapper.find('[data-testid="btn-find-regex"]').trigger('click');
    expect(wrapper.emitted('update:findCaseSensitive')?.[0]).toEqual([true]);
    expect(wrapper.emitted('update:findWholeWord')?.[0]).toEqual([true]);
    expect(wrapper.emitted('update:findRegex')?.[0]).toEqual([true]);

    await wrapper.find('[data-testid="replace-query-input"]').setValue('maxWait');
    expect(wrapper.emitted('update:replaceQuery')?.[0]).toEqual(['maxWait']);

    await wrapper.find('[data-testid="select-replace-side"]').setValue('right');
    expect(wrapper.emitted('update:replaceTargetSide')?.[0]).toEqual(['right']);

    await wrapper.find('[data-testid="btn-replace-one"]').trigger('click');
    await wrapper.find('[data-testid="btn-replace-next"]').trigger('click');
    expect(wrapper.emitted('replace-current')).toEqual([[false], [true]]);

    await wrapper.find('[data-testid="btn-replace-all-left"]').trigger('click');
    await wrapper.find('[data-testid="btn-replace-all-right"]').trigger('click');
    expect(wrapper.emitted('replace-all')).toEqual([['left'], ['right']]);

    await wrapper.setProps({ findRegexError: 'Invalid regex group' });
    expect(wrapper.find('[data-testid="btn-replace-one"]').attributes('disabled')).toBeDefined();
    expect(wrapper.find('[data-testid="btn-replace-all-left"]').attributes('disabled')).toBeDefined();
    expect(wrapper.find('[data-testid="find-match-counter"]').classes()).toContain('red');

    await wrapper.find('[data-testid="btn-find-close"]').trigger('click');
    expect(wrapper.emitted('close')).toHaveLength(1);
  });
});

// ---------------------------------------------------------------------------
// 33. TextMergeView.vue (v1.12.0 Word-Level Auto-Merge & SVG Bezier Ribbons)
// ---------------------------------------------------------------------------
describe('TextMergeView.vue (v1.12.0)', () => {
  it('supports Word-Level Auto-Merge toggle, word-merged pill badges, and SVG Bezier ribbons toggle', async () => {
    const wordMergedResult: ThreeWayMergeResult = {
      hunks: [
        {
          id: 0,
          kind: 'equal',
          baseStart: 1,
          leftStart: 1,
          rightStart: 1,
          baseLines: ['const cfg = {'],
          leftLines: ['const cfg = {'],
          rightLines: ['const cfg = {'],
          mergedLines: ['const cfg = {'],
          resolution: 'auto',
          wordAutoMerged: false,
        },
        {
          id: 1,
          kind: 'bothSame',
          baseStart: 2,
          leftStart: 2,
          rightStart: 2,
          baseLines: ['  host: "old", port: 8080,'],
          leftLines: ['  host: "prod", port: 8080,'],
          rightLines: ['  host: "old", port: 9090,'],
          mergedLines: ['  host: "prod", port: 9090,'],
          resolution: 'auto',
          wordAutoMerged: true,
        },
      ],
      mergedText: 'const cfg = {\n  host: "prod", port: 9090,',
      conflictCount: 0,
      autoMergedCount: 1,
    };

    const conflictResult: ThreeWayMergeResult = {
      hunks: [
        wordMergedResult.hunks[0],
        {
          ...wordMergedResult.hunks[1],
          kind: 'conflict',
          resolution: 'unresolved',
          wordAutoMerged: false,
        },
      ],
      mergedText: 'const cfg = {\n<<<<<<< LEFT\n  host: "prod", port: 8080,\n=======\n  host: "old", port: 9090,\n>>>>>>> RIGHT',
      conflictCount: 1,
      autoMergedCount: 0,
    };

    ipcMocks.mergeThreeWayEx.mockImplementation(
      async (_l: string, _b: string, _r: string, opts?: { autoResolveWordLevel?: boolean }) =>
        opts?.autoResolveWordLevel ? wordMergedResult : conflictResult,
    );

    const wrapper = trackMount(
      mount(TextMergeView, {
        props: {
          leftPath: '',
          basePath: '',
          rightPath: '',
          initialBaseText: 'const cfg = {\n  host: "old", port: 8080,',
          initialLeftText: 'const cfg = {\n  host: "prod", port: 8080,',
          initialRightText: 'const cfg = {\n  host: "old", port: 9090,',
        },
      }),
    );
    await flushPromises();

    // Word-level auto-merge checkbox toggles autoResolveWordLevel in mergeThreeWayEx
    const wordChk = wrapper.find('[data-testid="chk-tm-word-auto-merge"]');
    expect(wordChk.exists()).toBe(true);
    if (!(wordChk.element as HTMLInputElement).checked) {
      await wordChk.setValue(true);
      await flushPromises();
    }

    expect(ipcMocks.mergeThreeWayEx).toHaveBeenLastCalledWith(
      expect.any(String),
      expect.any(String),
      expect.any(String),
      expect.objectContaining({ autoResolveWordLevel: true }),
    );
    expect(wrapper.find('[data-testid="stat-tm-word-merged-count"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="stat-tm-word-merged-count"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="badge-tm-word-merged"]').exists()).toBe(true);

    // Turning off word-level auto-merge drops word-merged badges & passes autoResolveWordLevel: false
    await wordChk.setValue(false);
    await flushPromises();
    expect(ipcMocks.mergeThreeWayEx).toHaveBeenLastCalledWith(
      expect.any(String),
      expect.any(String),
      expect.any(String),
      expect.objectContaining({ autoResolveWordLevel: false }),
    );
    expect(wrapper.find('[data-testid="stat-tm-word-merged-count"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="badge-tm-word-merged"]').exists()).toBe(false);

    // SVG Bezier ribbons exist by default and toggle cleanly
    const ribbonsBtn = wrapper.find('[data-testid="btn-tm-toggle-ribbons"]');
    expect(wrapper.find('[data-testid="tm-bezier-ribbons"]').exists()).toBe(true);
    expect(ribbonsBtn.attributes('aria-pressed')).toBe('true');

    await ribbonsBtn.trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="tm-bezier-ribbons"]').exists()).toBe(false);
    expect(ribbonsBtn.attributes('aria-pressed')).toBe('false');

    await ribbonsBtn.trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="tm-bezier-ribbons"]').exists()).toBe(true);
  });
});

// ---------------------------------------------------------------------------
// 34. ChecksumManifestModal.vue (v1.12.0 Generate & Verify Tabs)
// ---------------------------------------------------------------------------
describe('ChecksumManifestModal.vue (v1.12.0)', () => {
  it('generates SHA-256/MD5/CRC32 manifests and verifies OK/Mismatch/Missing entries in Verify tab', async () => {
    const makeGen = (algo: 'sha256' | 'md5' | 'crc32'): ChecksumManifestResult => ({
      root: '/ws/left',
      algorithm: algo,
      fileCount: 3,
      totalBytes: 4096,
      truncated: false,
      manifestText:
        algo === 'sha256'
          ? 'aaaa1111aaaa1111  app.bin\nbbbb2222bbbb2222  config.json\ncccc3333cccc3333  readme.txt'
          : algo === 'md5'
            ? '0123456789abcdef0123456789abcdef  app.bin'
            : 'DEADBEEF  app.bin',
      entries: [
        { relPath: 'app.bin', hash: 'aaaa1111aaaa1111', size: 2048 },
        { relPath: 'config.json', hash: 'bbbb2222bbbb2222', size: 1024 },
        { relPath: 'readme.txt', hash: 'cccc3333cccc3333', size: 1024 },
      ],
    });

    const verifyReport: ChecksumVerifyReport = {
      root: '/ws/right',
      total: 3,
      okCount: 1,
      mismatchCount: 1,
      missingCount: 1,
      errorCount: 0,
      items: [
        {
          relPath: 'app.bin',
          expected: 'aaaa1111aaaa1111',
          actual: 'aaaa1111aaaa1111',
          status: 'ok',
        },
        {
          relPath: 'config.json',
          expected: 'bbbb2222bbbb2222',
          actual: 'ffffffff99999999',
          status: 'mismatch',
        },
        {
          relPath: 'readme.txt',
          expected: 'cccc3333cccc3333',
          actual: null,
          status: 'missing',
          message: 'File not found',
        },
      ],
    };

    ipcMocks.generateChecksumManifest.mockImplementation(
      async (_root: string, algo: 'sha256' | 'md5' | 'crc32') => makeGen(algo),
    );
    ipcMocks.verifyChecksumManifest.mockResolvedValue(verifyReport);
    ipcMocks.saveExportReport.mockResolvedValue('/out/SHA256SUMS.txt');

    const wrapper = trackMount(
      mount(ChecksumManifestModal, {
        props: {
          open: true,
          leftPath: '/ws/left',
          rightPath: '/ws/right',
        },
      }),
    );
    await flushPromises();

    // Generate for SHA-256, MD5, and CRC32
    const algoSelect = wrapper.find('[data-testid="select-cm-algo"]');
    await wrapper.find('[data-testid="btn-cm-generate"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.generateChecksumManifest).toHaveBeenCalledWith('/ws/left', 'sha256');
    expect((wrapper.find('[data-testid="textarea-cm-generated"]').element as HTMLTextAreaElement).value).toContain('app.bin');

    await algoSelect.setValue('md5');
    await wrapper.find('[data-testid="btn-cm-generate"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.generateChecksumManifest).toHaveBeenCalledWith('/ws/left', 'md5');

    await algoSelect.setValue('crc32');
    await wrapper.find('[data-testid="btn-cm-generate"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.generateChecksumManifest).toHaveBeenCalledWith('/ws/left', 'crc32');

    // Back to SHA-256, test Copy + Save + Send to Verify
    await algoSelect.setValue('sha256');
    await wrapper.find('[data-testid="btn-cm-generate"]').trigger('click');
    await flushPromises();
    await wrapper.find('[data-testid="btn-cm-copy"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenCalledWith(expect.stringContaining('app.bin'));

    await wrapper.find('[data-testid="btn-cm-save"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.saveExportReport).toHaveBeenCalledWith(
      'SHA256SUMS.txt',
      expect.stringContaining('app.bin'),
      expect.any(String),
      ['sha256', 'txt'],
    );

    // Send generated manifest directly to Verify tab (auto-targets opposite right folder)
    await wrapper.find('[data-testid="btn-cm-send-to-verify"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="tab-cm-verify"]').attributes('aria-selected')).toBe('true');

    await wrapper.find('[data-testid="btn-cm-verify"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.verifyChecksumManifest).toHaveBeenCalledWith('/ws/right', expect.stringContaining('config.json'));

    const table = wrapper.find('[data-testid="cm-verify-table"]');
    expect(table.findAll('tbody tr').length).toBe(3);
    expect(wrapper.find('[data-testid="pill-cm-ok"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="pill-cm-mismatch"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="pill-cm-missing"]').text()).toContain('1');

    // Filter to Mismatch only -> Missing only -> All
    await wrapper.find('[data-testid="pill-cm-mismatch"]').trigger('click');
    expect(table.findAll('tbody tr').length).toBe(1);
    expect(table.text()).toContain('config.json');

    await wrapper.find('[data-testid="pill-cm-missing"]').trigger('click');
    expect(table.findAll('tbody tr').length).toBe(1);
    expect(table.text()).toContain('readme.txt');

    await wrapper.find('[data-testid="pill-cm-all"]').trigger('click');
    expect(table.findAll('tbody tr').length).toBe(3);
  });
});

// ---------------------------------------------------------------------------
// 35. RealtimeSyncBar.vue & FolderSyncView.vue (v1.12.0)
// ---------------------------------------------------------------------------
describe('RealtimeSyncBar.vue & FolderSyncView.vue (v1.12.0)', () => {
  it('RealtimeSyncBar toggles real-time watch, receives live events, and runs scheduled sync countdown', async () => {
    vi.useFakeTimers();
    let capturedListener: ((payload: RealtimeSyncEventPayload) => void) | null = null;
    ipcMocks.onRealtimeSyncEvent.mockImplementation(
      async (cb: (payload: RealtimeSyncEventPayload) => void) => {
        capturedListener = cb;
        return () => {
          capturedListener = null;
        };
      },
    );

    const wrapper = trackMount(
      mount(RealtimeSyncBar, {
        props: {
          leftRoot: '/sync/left',
          rightRoot: '/sync/right',
          preset: 'twoWayUpdate',
          syncOptions: { permanentDelete: false, useStatefulTwoWayDb: true },
          useStatefulTwoWayDb: true,
        },
      }),
    );
    await flushPromises();

    // Start Real-Time Auto-Sync watch
    const rtBtn = wrapper.find('[data-testid="btn-sync-realtime-toggle"]');
    await rtBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.startRealtimeSyncWatch).toHaveBeenCalledTimes(1);
    const watchIdArg = ipcMocks.startRealtimeSyncWatch.mock.calls[0][0] as string;
    expect(ipcMocks.startRealtimeSyncWatch).toHaveBeenCalledWith(
      watchIdArg,
      '/sync/left',
      '/sync/right',
      'twoWayUpdate',
      2000,
      expect.objectContaining({ useStatefulTwoWayDb: true }),
      true,
    );
    expect(rtBtn.attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="rt-sync-pulse"]').classes()).toContain('is-watching');

    // Emit a live sync event -> shows latest pill & log drawer
    capturedListener?.({
      watchId: watchIdArg,
      leftRoot: '/sync/left',
      rightRoot: '/sync/right',
      status: 'synced',
      copiedFiles: 2,
      deletedItems: 1,
      skippedItems: 0,
      bytesTransferred: 2048,
      conflictCount: 0,
      errors: [],
      timestampMs: Date.now(),
    });
    await flushPromises();
    expect(wrapper.emitted('realtime-synced')).toHaveLength(1);
    await wrapper.find('[data-testid="btn-sync-realtime-log"]').trigger('click');
    expect(wrapper.find('[data-testid="rt-sync-event-log"]').text()).toContain('2');

    // Stop Real-Time Auto-Sync watch
    await rtBtn.trigger('click');
    await flushPromises();
    expect(ipcMocks.stopRealtimeSyncWatch).toHaveBeenCalledWith(watchIdArg);
    expect(rtBtn.attributes('aria-pressed')).toBe('false');

    // Scheduled Sync selector -> 60s countdown ticks down and triggers sync
    const schedSel = wrapper.find('[data-testid="select-sync-schedule"]');
    await schedSel.setValue('60');
    await flushPromises();
    expect(wrapper.find('[data-testid="rt-sync-countdown"]').text()).toContain('01:00');

    await vi.advanceTimersByTimeAsync(15_000);
    expect(wrapper.find('[data-testid="rt-sync-countdown"]').text()).toContain('00:45');

    await vi.advanceTimersByTimeAsync(45_000);
    expect(wrapper.emitted('trigger-sync')).toHaveLength(1);
    expect(wrapper.find('[data-testid="rt-sync-countdown"]').text()).toContain('#1');
  });

  it('FolderSyncView forwards stateful 2-way DB, Windows attributes, speed limit, and concurrency to plan/execute IPC', async () => {
    const syncPlan: SyncPlan = {
      leftRoot: '/sync/left',
      rightRoot: '/sync/right',
      preset: 'twoWayUpdate',
      items: [
        {
          relPath: 'report.txt',
          isDir: false,
          action: 'copyLeftToRight',
          reason: 'Left newer',
          leftSize: 1024,
          rightSize: 512,
          enabled: true,
        },
      ],
      copyToRightCount: 1,
      copyToLeftCount: 0,
      deleteLeftCount: 0,
      deleteRightCount: 0,
      conflictCount: 0,
      totalBytesToCopy: 1024,
    };
    const execReport: SyncExecutionReport = {
      copiedFiles: 1,
      createdDirs: 0,
      deletedItems: 0,
      skippedItems: 0,
      bytesTransferred: 1024,
      errors: [],
    };
    ipcMocks.loadSessionStore.mockResolvedValue({
      sessions: [],
      recents: [],
      workspaces: [],
      folderFilterPresets: [],
      preferences: {
        confirmBeforeDelete: false,
        permanentDelete: false,
        timestampToleranceSecs: 2,
      },
    });
    ipcMocks.planFolderSync.mockResolvedValue(syncPlan);
    ipcMocks.executeFolderSync.mockResolvedValue(execReport);

    const wrapper = trackMount(
      mount(FolderSyncView, {
        props: {
          leftPath: '/sync/left',
          rightPath: '/sync/right',
          confirmBeforeDelete: false,
        },
      }),
    );
    await flushPromises();

    expect(wrapper.find('[data-testid="realtime-sync-bar"]').exists()).toBe(true);

    // Enable stateful 2-way DB tracking
    await wrapper.find('[data-testid="chk-sync-stateful-db"]').setValue(true);
    await flushPromises();
    expect(ipcMocks.planFolderSync).toHaveBeenLastCalledWith(
      '/sync/left',
      '/sync/right',
      expect.any(String),
      expect.any(Object),
      true,
    );

    // Enable Windows RHSA attributes sync
    await wrapper.find('[data-testid="chk-sync-win-attrs"]').setValue(true);
    await flushPromises();
    expect(ipcMocks.planFolderSync).toHaveBeenLastCalledWith(
      '/sync/left',
      '/sync/right',
      expect.any(String),
      expect.objectContaining({ compareWinAttributes: true }),
      true,
    );

    // Configure bandwidth throttling (10 MB/s) & parallel copy concurrency (4)
    const mbpsIn = wrapper.find('[data-testid="input-sync-max-mbps"]');
    await mbpsIn.setValue('10');
    await mbpsIn.trigger('change');
    const parallelSel = wrapper.find('[data-testid="select-sync-parallel"]');
    await parallelSel.setValue('4');
    await flushPromises();

    // Execute Sync Now and assert all 4 new options pass cleanly to executeFolderSync
    const runBtn = wrapper.find('.session-toolbar button.btn.primary');
    await runBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.executeFolderSync).toHaveBeenCalledWith(
      '/sync/left',
      '/sync/right',
      syncPlan.items,
      expect.objectContaining({
        useStatefulTwoWayDb: true,
        syncWinAttributes: true,
        maxBytesPerSec: 10 * 1024 * 1024,
        maxParallelJobs: 4,
      }),
    );
  });
});

// ---------------------------------------------------------------------------
// 36. SqliteSchemaModal.vue (v1.12.0 DDL Diff & Migration SQL Switcher)
// ---------------------------------------------------------------------------
describe('SqliteSchemaModal.vue (v1.12.0)', () => {
  it('lists DDL diff objects with column deltas and switches Left->Right / Right->Left migration SQL', async () => {
    const schemaDiff: SqliteSchemaDiffResult = {
      leftPath: '/db/v1.sqlite',
      rightPath: '/db/v2.sqlite',
      equalCount: 1,
      modifiedCount: 1,
      leftOnlyCount: 1,
      rightOnlyCount: 1,
      items: [
        {
          objType: 'table',
          name: 'orders',
          tblName: 'orders',
          status: 'modified',
          leftSql: 'CREATE TABLE orders (id INT PRIMARY KEY, total REAL);',
          rightSql: 'CREATE TABLE orders (id INT PRIMARY KEY, total REAL, currency TEXT);',
          addedColumns: ['currency'],
          removedColumns: [],
        },
        {
          objType: 'index',
          name: 'idx_orders_currency',
          tblName: 'orders',
          status: 'rightOnly',
          leftSql: null,
          rightSql: 'CREATE INDEX idx_orders_currency ON orders(currency);',
          addedColumns: [],
          removedColumns: [],
        },
        {
          objType: 'view',
          name: 'v_legacy',
          tblName: 'v_legacy',
          status: 'leftOnly',
          leftSql: 'CREATE VIEW v_legacy AS SELECT * FROM orders;',
          rightSql: null,
          addedColumns: [],
          removedColumns: [],
        },
        {
          objType: 'table',
          name: 'users',
          tblName: 'users',
          status: 'equal',
          leftSql: 'CREATE TABLE users (id INT PRIMARY KEY);',
          rightSql: 'CREATE TABLE users (id INT PRIMARY KEY);',
          addedColumns: [],
          removedColumns: [],
        },
      ],
      migrationSqlLr: 'ALTER TABLE orders ADD COLUMN currency TEXT;\nCREATE INDEX idx_orders_currency ON orders(currency);',
      migrationSqlRl: 'DROP INDEX idx_orders_currency;\nCREATE VIEW v_legacy AS SELECT * FROM orders;',
    };

    ipcMocks.compareSqliteSchemas.mockResolvedValue(schemaDiff);
    ipcMocks.saveExportReport.mockResolvedValue('/out/schema-migration.sql');

    const wrapper = trackMount(
      mount(SqliteSchemaModal, {
        props: {
          open: true,
          leftPath: '/db/v1.sqlite',
          rightPath: '/db/v2.sqlite',
        },
      }),
    );
    await flushPromises();

    expect(ipcMocks.compareSqliteSchemas).toHaveBeenCalledWith('/db/v1.sqlite', '/db/v2.sqlite');
    expect(wrapper.find('[data-testid="sqlite-pill-modified"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="sqlite-obj-orders"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="sqlite-obj-idx_orders_currency"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="sqlite-ddl-preview"]').text()).toContain('currency TEXT');

    // Filter by object type (index)
    await wrapper.find('[data-testid="select-sqlite-obj-type"]').setValue('index');
    expect(wrapper.findAll('.ssm-obj-item').length).toBe(1);
    expect(wrapper.find('[data-testid="sqlite-obj-idx_orders_currency"]').exists()).toBe(true);
    await wrapper.find('[data-testid="select-sqlite-obj-type"]').setValue('all');

    // Switch to Migration SQL tab & toggle Left->Right vs Right->Left
    await wrapper.find('[data-testid="tab-sqlite-migration-sql"]').trigger('click');
    const codePre = wrapper.find('[data-testid="sqlite-migration-sql-code"]');
    expect(codePre.text()).toContain('ALTER TABLE orders ADD COLUMN currency TEXT;');

    await wrapper.find('[data-testid="btn-sqlite-mig-rl"]').trigger('click');
    expect(codePre.text()).toContain('DROP INDEX idx_orders_currency;');

    await wrapper.find('[data-testid="btn-sqlite-mig-lr"]').trigger('click');
    expect(codePre.text()).toContain('ALTER TABLE orders ADD COLUMN currency TEXT;');

    // Copy & Save SQL
    await wrapper.find('[data-testid="btn-sqlite-mig-copy"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenCalledWith(schemaDiff.migrationSqlLr);

    await wrapper.find('[data-testid="btn-sqlite-mig-save"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.saveExportReport).toHaveBeenCalledWith(
      expect.stringMatching(/^schema-migration-left-to-right-\d+\.sql$/),
      schemaDiff.migrationSqlLr,
      'SQL Script',
      ['sql'],
    );
  });
});

// ---------------------------------------------------------------------------
// 37. TableCompareView.vue (v1.12.0 Filter Expr, Group-By Pivot, Norm Dates/Currency)
// ---------------------------------------------------------------------------
describe('TableCompareView.vue (v1.12.0)', () => {
  it('evaluates live filter expressions with error reporting, opens Group-By Pivot drawer, and forwards Normalize Dates/Currency', async () => {
    const tableRes: TableCompareResult = {
      headers: ['Region', 'Amount', 'Date'],
      leftSheets: [],
      rightSheets: [],
      alignedByHeader: true,
      rows: [
        {
          rowIndex: 0,
          leftRowNo: 1,
          rightRowNo: 1,
          status: 'diff',
          keyLabel: 'APAC',
          cells: [
            { left: 'APAC', right: 'APAC', equal: true },
            { left: '150', right: '200', equal: false },
            { left: '2027-01-01', right: '2027/1/1', equal: false },
          ],
        },
        {
          rowIndex: 1,
          leftRowNo: 2,
          rightRowNo: 2,
          status: 'equal',
          keyLabel: 'EMEA',
          cells: [
            { left: 'EMEA', right: 'EMEA', equal: true },
            { left: '50', right: '50', equal: true },
            { left: '2027-01-02', right: '2027-01-02', equal: true },
          ],
        },
      ],
      stats: {
        totalRows: 2,
        sameRows: 1,
        diffRows: 1,
        leftOnlyRows: 0,
        rightOnlyRows: 0,
        diffCells: 2,
      },
    };

    const groupByRes: TableGroupByResult = {
      groupCol: 0,
      groupColName: 'Region',
      valueCol: 1,
      valueColName: 'Amount',
      totalGroups: 2,
      truncated: false,
      groups: [
        {
          key: 'APAC',
          leftCount: 1,
          rightCount: 1,
          countDelta: 0,
          leftSum: 150,
          rightSum: 200,
          sumDelta: 50,
          leftAvg: 150,
          rightAvg: 200,
        },
        {
          key: 'EMEA',
          leftCount: 1,
          rightCount: 1,
          countDelta: 0,
          leftSum: 50,
          rightSum: 50,
          sumDelta: 0,
          leftAvg: 50,
          rightAvg: 50,
        },
      ],
    };

    ipcMocks.compareTableFiles.mockResolvedValue(tableRes);
    ipcMocks.computeTableGroupBy.mockResolvedValue(groupByRes);

    const wrapper = trackMount(
      mount(TableCompareView, {
        props: {
          leftPath: '/data/orders_left.csv',
          rightPath: '/data/orders_right.csv',
        },
      }),
    );
    await flushPromises();

    // Live filter expression: "$2 > 100" filters down to 1 / 2 rows
    const exprIn = wrapper.find('[data-testid="input-table-filter-expr"]');
    await exprIn.setValue('$2 > 100');
    await flushPromises();
    expect(wrapper.find('[data-testid="table-filter-expr-error"]').exists()).toBe(false);
    expect(wrapper.find('[data-testid="table-filter-expr-count"]').text()).toContain('1 / 2');

    // Invalid filter expression surfaces error indicator
    await exprIn.setValue('$2 >>>');
    await flushPromises();
    expect(wrapper.find('[data-testid="table-filter-expr-error"]').exists()).toBe(true);
    expect(exprIn.classes()).toContain('is-invalid');

    // Clear filter expression button
    await wrapper.find('[data-testid="btn-table-filter-expr-clear"]').trigger('click');
    await flushPromises();
    expect((exprIn.element as HTMLInputElement).value).toBe('');
    expect(wrapper.find('[data-testid="table-filter-expr-error"]').exists()).toBe(false);

    // Group-By Pivot drawer opens & computes groups
    await wrapper.find('[data-testid="btn-table-group-by"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.computeTableGroupBy).toHaveBeenCalledTimes(1);
    const pivotPanel = wrapper.find('[data-testid="table-group-by-panel"]');
    expect(pivotPanel.exists()).toBe(true);
    expect(pivotPanel.text()).toContain('APAC');
    expect(pivotPanel.text()).toContain('+50');

    await wrapper.find('[data-testid="select-group-by-val-col"]').setValue('1');
    await wrapper.find('[data-testid="btn-group-by-compute"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.computeTableGroupBy).toHaveBeenLastCalledWith(tableRes, 0, 1);

    // Normalize Dates & Normalize Currency checkboxes forward options to compareTableFiles
    await wrapper.find('[data-testid="chk-table-norm-dates"]').setValue(true);
    await flushPromises();
    expect(ipcMocks.compareTableFiles).toHaveBeenLastCalledWith(
      '/data/orders_left.csv',
      '/data/orders_right.csv',
      expect.objectContaining({ normalizeDates: true }),
    );

    await wrapper.find('[data-testid="chk-table-norm-currency"]').setValue(true);
    await flushPromises();
    expect(ipcMocks.compareTableFiles).toHaveBeenLastCalledWith(
      '/data/orders_left.csv',
      '/data/orders_right.csv',
      expect.objectContaining({ normalizeDates: true, normalizeCurrency: true }),
    );
  });
});

// ---------------------------------------------------------------------------
// 38. AudioWaveformPane.vue & PictureCompareView.vue (v1.12.0)
// ---------------------------------------------------------------------------
describe('AudioWaveformPane.vue & PictureCompareView.vue (v1.12.0)', () => {
  it('AudioWaveformPane renders dual SVG waveform envelopes, correlation/dBFS badges, and clickable diff regions', async () => {
    const audioRes: AudioWaveformCompareResult = {
      left: {
        path: '/audio/mix_v1.wav',
        format: 'WAV PCM',
        sampleRate: 48000,
        channels: 2,
        bitsPerSample: 24,
        durationSecs: 4.5,
        peakDbfs: -1.25,
        rmsDbfs: -14.2,
        totalSamples: 216000,
      },
      right: {
        path: '/audio/mix_v2.wav',
        format: 'WAV PCM',
        sampleRate: 48000,
        channels: 2,
        bitsPerSample: 24,
        durationSecs: 4.5,
        peakDbfs: -0.8,
        rmsDbfs: -13.1,
        totalSamples: 216000,
      },
      correlation: 0.9412,
      rmsDeltaDb: 1.1,
      identical: false,
      bins: [
        { index: 0, startSec: 0, endSec: 1.5, leftPeak: 0.6, rightPeak: 0.62, leftRms: 0.35, rightRms: 0.36, diffScore: 0.03 },
        { index: 1, startSec: 1.5, endSec: 3.0, leftPeak: 0.4, rightPeak: 0.85, leftRms: 0.22, rightRms: 0.54, diffScore: 0.45 },
        { index: 2, startSec: 3.0, endSec: 4.5, leftPeak: 0.5, rightPeak: 0.51, leftRms: 0.3, rightRms: 0.31, diffScore: 0.02 },
      ],
      diffRegions: [
        { startSec: 1.5, endSec: 3.0, peakDelta: 0.45 },
      ],
    };

    ipcMocks.compareAudioWaveforms.mockResolvedValue(audioRes);

    const wrapper = trackMount(
      mount(AudioWaveformPane, {
        props: {
          leftPath: '/audio/mix_v1.wav',
          rightPath: '/audio/mix_v2.wav',
        },
      }),
    );
    await flushPromises();

    expect(ipcMocks.compareAudioWaveforms).toHaveBeenCalledWith('/audio/mix_v1.wav', '/audio/mix_v2.wav', 160);
    const svg = wrapper.find('[data-testid="audio-waveform-svg"]');
    expect(svg.exists()).toBe(true);
    expect(svg.find('.awp-poly-left-peak').exists()).toBe(true);
    expect(svg.find('.awp-poly-left-rms').exists()).toBe(true);
    expect(svg.find('.awp-poly-right-peak').exists()).toBe(true);
    expect(svg.find('.awp-poly-right-rms').exists()).toBe(true);

    expect(wrapper.find('[data-testid="audio-correlation-badge"]').text()).toContain('94.12%');
    expect(wrapper.find('[data-testid="audio-rms-delta-badge"]').text()).toContain('+1.10 dB');
    expect(wrapper.text()).toContain('-14.20 dBFS');
    expect(wrapper.text()).toContain('-13.10 dBFS');

    const regBtn = wrapper.find('[data-testid="audio-diff-region-0"]');
    expect(regBtn.exists()).toBe(true);
    expect(regBtn.classes()).toContain('active');
    await regBtn.trigger('click');
    expect(regBtn.classes()).not.toContain('active');
  });

  it('PictureCompareView renders ICC/Bit-Depth badges, toggles ROI Crop & Pixel Ruler, and exports 3-Way Composite modal', async () => {
    const tinyPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
    const cmpRes: ImageCompareResult = {
      left: {
        path: '/img/a.png',
        width: 400,
        height: 300,
        format: 'PNG',
        colorType: 'Rgba16',
        fileSize: 8192,
        sha256: 'aaa',
        dataUrl: tinyPng,
        bitDepth: 16,
        iccProfile: 'Display P3',
      },
      right: {
        path: '/img/b.png',
        width: 400,
        height: 300,
        format: 'PNG',
        colorType: 'Rgba8',
        fileSize: 4096,
        sha256: 'bbb',
        dataUrl: tinyPng,
        bitDepth: 8,
        iccProfile: 'sRGB',
      },
      diffDataUrl: tinyPng,
      stats: {
        totalPixels: 120000,
        mismatchedPixels: 64,
        mismatchPercent: 0.05,
        maxChannelDelta: 14,
        identical: false,
        sameDimensions: true,
        diffBbox: { x: 10, y: 20, width: 80, height: 60 },
        ssim: 0.992,
        psnrDb: 38.5,
      },
    };

    ipcMocks.compareImagesEx.mockResolvedValue(cmpRes);
    ipcMocks.compareImageMetadata.mockResolvedValue(null);
    ipcMocks.saveFileDialog.mockResolvedValue('/out/composite.png');
    ipcMocks.composeThreeWayImageMerge.mockResolvedValue({
      path: '/out/composite.png',
      width: 400,
      height: 300,
      format: 'PNG',
      colorType: 'Rgba8',
      fileSize: 5120,
      sha256: 'ccc',
      dataUrl: tinyPng,
    });

    const wrapper = trackMount(
      mount(PictureCompareView, {
        props: {
          leftPath: '/img/a.png',
          rightPath: '/img/b.png',
        },
      }),
    );
    await flushPromises();

    // ICC Profile & Bit-Depth badges
    expect(wrapper.find('[data-testid="pic-bitdepth-badge"]').text()).toContain('L:16-bit / R:8-bit');
    expect(wrapper.find('[data-testid="pic-icc-badge"]').text()).toContain('Display P3');
    expect(wrapper.find('[data-testid="pic-icc-badge"]').text()).toContain('sRGB');

    // ROI Crop toggle + Apply + Reset
    await wrapper.find('[data-testid="btn-pic-roi-mode"]').trigger('click');
    expect(wrapper.find('[data-testid="pic-roi-bar"]').exists()).toBe(true);
    await wrapper.find('[data-testid="input-pic-roi-x"]').setValue(10);
    await wrapper.find('[data-testid="input-pic-roi-y"]').setValue(20);
    await wrapper.find('[data-testid="input-pic-roi-w"]').setValue(120);
    await wrapper.find('[data-testid="input-pic-roi-h"]').setValue(90);
    await wrapper.find('[data-testid="btn-pic-roi-apply"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.compareImagesEx).toHaveBeenLastCalledWith(
      '/img/a.png',
      '/img/b.png',
      expect.objectContaining({
        roi: { x: 10, y: 20, width: 120, height: 90 },
      }),
    );
    expect(wrapper.find('[data-testid="pic-roi-active-pill"]').text()).toContain('120×90');

    // Pixel Ruler toggle
    const rulerBtn = wrapper.find('[data-testid="btn-pic-ruler"]');
    await rulerBtn.trigger('click');
    expect(rulerBtn.attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="pic-ruler-readout"]').exists()).toBe(true);

    // 3-Way Composite Export Modal
    await wrapper.find('[data-testid="btn-pic-three-way"]').trigger('click');
    await wrapper.find('[data-testid="input-pic-base-path"]').setValue('/img/base.png');
    await wrapper.find('[data-testid="btn-pic-3way-compose"]').trigger('click');
    await flushPromises();

    const modal = wrapper.find('[data-testid="pic-3way-compose-modal"]');
    expect(modal.exists()).toBe(true);
    await modal.find('[data-testid="select-pic-compose-default"]').setValue('left');
    await modal.find('[data-testid="btn-pic-compose-add-region"]').trigger('click');
    await modal.find('[data-testid="btn-pic-compose-submit"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.composeThreeWayImageMerge).toHaveBeenCalledWith(
      '/img/base.png',
      '/img/a.png',
      '/img/b.png',
      'left',
      expect.arrayContaining([expect.objectContaining({ width: 80, height: 60 })]),
      '/out/composite.png',
    );
  });
});

// ---------------------------------------------------------------------------
// 39. HexCompareView.vue & HexAnalysisDrawer.vue (v1.12.0)
// ---------------------------------------------------------------------------
describe('HexCompareView.vue & HexAnalysisDrawer.vue (v1.12.0)', () => {
  it('HexCompareView supports 3-Way Hex Merge, IPS/BPS Binary Patch modal, and Offset Bookmarks', async () => {
    const scanSummary: HexScanSummary = {
      leftSize: 32,
      rightSize: 32,
      maxSize: 32,
      diffBytes: 2,
      diffRanges: [{ startOffset: 2, length: 2 }],
      truncatedRanges: false,
    };
    const pageRes: HexPageResult = {
      offset: 0,
      pageSize: 32,
      leftSize: 32,
      rightSize: 32,
      leftBytes: Array.from({ length: 32 }, (_, i) => i),
      rightBytes: Array.from({ length: 32 }, (_, i) => (i === 2 ? 0xaa : i === 3 ? 0xbb : i)),
    };
    const threeWayPage: HexThreeWayPage = {
      offset: 0,
      pageSize: 16,
      baseSize: 16,
      leftSize: 16,
      rightSize: 16,
      baseBytes: Array.from({ length: 16 }, () => 0x00),
      leftBytes: Array.from({ length: 16 }, (_, i) => (i === 0 ? 0x11 : i === 2 ? 0x22 : 0x00)),
      rightBytes: Array.from({ length: 16 }, (_, i) => (i === 1 ? 0x33 : i === 2 ? 0x44 : 0x00)),
      mergedBytes: Array.from({ length: 16 }, (_, i) => (i === 0 ? 0x11 : i === 1 ? 0x33 : i === 2 ? 0x22 : 0x00)),
      statuses: Array.from({ length: 16 }, (_, i) =>
        i === 0 ? 'autoLeft' : i === 1 ? 'autoRight' : i === 2 ? 'conflict' : 'equal',
      ),
      conflictOffsets: [2],
    };
    const mergeReport: HexThreeWayMergeReport = {
      outputPath: '/out/merged.bin',
      outputSize: 16,
      equalBytes: 13,
      autoLeftBytes: 1,
      autoRightBytes: 1,
      conflictBytes: 1,
      sha256: '1234567890abcdef1234567890abcdef',
    };
    const patchExportRep: BinaryPatchReport = {
      format: 'bps',
      patchPath: '/out/diff.bps',
      sourceSize: 32,
      targetSize: 32,
      patchSize: 24,
      hunkCount: 1,
      sourceCrc32: '11111111',
      targetCrc32: '22222222',
      patchCrc32: '33333333',
      patchSha256: 'abcdef0123456789',
    };
    const patchApplyRep: BinaryPatchApplyReport = {
      format: 'bps',
      outputPath: '/out/patched.bin',
      sourceSize: 32,
      outputSize: 32,
      appliedHunks: 1,
      crcVerified: true,
      outputCrc32: '22222222',
      outputSha256: '9876543210fedcba',
    };

    ipcMocks.scanHexDiff.mockResolvedValue(scanSummary);
    ipcMocks.readHexPage.mockResolvedValue(pageRes);
    ipcMocks.readHexThreeWayPage.mockResolvedValue(threeWayPage);
    ipcMocks.mergeHexThreeWay.mockResolvedValue(mergeReport);
    ipcMocks.exportBinaryPatch.mockResolvedValue(patchExportRep);
    ipcMocks.applyBinaryPatch.mockResolvedValue(patchApplyRep);
    ipcMocks.saveFileDialog
      .mockResolvedValueOnce('/out/merged.bin')
      .mockResolvedValueOnce('/out/diff.bps')
      .mockResolvedValueOnce('/out/patched.bin');

    const wrapper = trackMount(
      mount(HexCompareView, {
        props: {
          leftPath: '/hex/left.bin',
          rightPath: '/hex/right.bin',
        },
      }),
    );
    await flushPromises();

    // Offset Bookmarks popover -> add labeled bookmark
    await wrapper.find('[data-testid="btn-hex-bookmark"]').trigger('click');
    expect(wrapper.find('[data-testid="hex-bookmark-popover"]').exists()).toBe(true);
    await wrapper.find('[data-testid="input-hex-bookmark-label"]').setValue('HeaderMagic');
    await wrapper.find('[data-testid="btn-hex-bookmark-add"]').trigger('click');
    await flushPromises();
    expect(wrapper.text()).toContain('HeaderMagic');

    // 3-Way Hex Merge mode -> load 3-way page, resolve conflict cell override, export merged binary
    await wrapper.find('[data-testid="btn-hex-three-way"]').trigger('click');
    expect(wrapper.find('[data-testid="hex-three-way-bar"]').exists()).toBe(true);
    await wrapper.find('[data-testid="input-hex-base-path"]').setValue('/hex/base.bin');
    await wrapper.find('[data-testid="btn-hex-load-three-way"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.readHexThreeWayPage).toHaveBeenCalledWith('/hex/base.bin', '/hex/left.bin', '/hex/right.bin', 0, expect.any(Number));
    expect(wrapper.find('[data-testid="hex-three-way-grid"]').exists()).toBe(true);

    const conflictCell = wrapper.find('[data-testid="hex-tw-conflict-cell"]');
    expect(conflictCell.exists()).toBe(true);
    await conflictCell.trigger('click');
    expect(wrapper.find('[data-testid="hex-tw-override-popover"]').exists()).toBe(true);
    await wrapper.find('[data-testid="btn-hex-tw-pick-right"]').trigger('click');
    await flushPromises();

    await wrapper.find('[data-testid="select-hex-three-way-policy"]').setValue('right');
    await wrapper.find('[data-testid="btn-hex-export-three-way"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.mergeHexThreeWay).toHaveBeenCalledWith(
      '/hex/base.bin',
      '/hex/left.bin',
      '/hex/right.bin',
      '/out/merged.bin',
      'right',
      [{ offset: 2, value: 0x44 }],
    );

    // IPS/BPS Binary Patch Modal -> export & apply
    await wrapper.find('[data-testid="btn-hex-binary-patch"]').trigger('click');
    const patchModal = wrapper.find('[data-testid="hex-binary-patch-modal"]');
    expect(patchModal.exists()).toBe(true);

    await patchModal.find('[data-testid="select-hex-patch-format"]').setValue('bps');
    await patchModal.find('[data-testid="btn-hex-export-patch"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.exportBinaryPatch).toHaveBeenCalledWith('/hex/left.bin', '/hex/right.bin', '/out/diff.bps', 'bps');
    expect(patchModal.text()).toContain('33333333');

    await patchModal.find('[data-testid="input-hex-apply-patch-path"]').setValue('/out/diff.bps');
    await patchModal.find('[data-testid="btn-hex-apply-patch"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.applyBinaryPatch).toHaveBeenCalledWith('/hex/left.bin', '/out/diff.bps', '/out/patched.bin');
    expect(patchModal.text()).toContain('22222222');
  });

  it('HexAnalysisDrawer supports Custom Template JSON parsing and multi-arch Disassembly (x86_64/wasm/arm64)', async () => {
    const templateReport: BinaryStructureReport = {
      formatName: 'Sample Header Spec',
      fileSize: 64,
      nodes: [
        {
          name: 'magic',
          offset: 0,
          length: 4,
          valueDisplay: 'CDIF',
          fieldType: 'ascii',
          children: [],
        },
        {
          name: 'version',
          offset: 4,
          length: 2,
          valueDisplay: '12',
          fieldType: 'u16',
          children: [],
        },
      ],
    };

    const disasmMap: Record<string, DisasmInstruction[]> = {
      x86_64: [{ offset: 0, bytesHex: '90', mnemonic: 'nop', operands: '' }],
      wasm: [{ offset: 0, bytesHex: '20 00', mnemonic: 'local.get', operands: '0' }],
      arm64: [{ offset: 0, bytesHex: 'C0 03 5F D6', mnemonic: 'ret', operands: '' }],
    };

    ipcMocks.computeHexChecksums.mockResolvedValue({
      path: '/bin/a.bin',
      startOffset: 0,
      byteLen: 64,
      crc32: '11111111',
      md5: 'a'.repeat(32),
      sha1: 'b'.repeat(40),
      sha256: 'c'.repeat(64),
    });
    ipcMocks.parseBinaryCustomTemplate.mockResolvedValue(templateReport);
    ipcMocks.readHexPage.mockResolvedValue({
      offset: 0,
      pageSize: 64,
      leftSize: 64,
      rightSize: 64,
      leftBytes: [0x90, 0xc3, 0x20, 0x00, 0xc0, 0x03, 0x5f, 0xd6],
      rightBytes: [0x90, 0xc3, 0x20, 0x00, 0xc0, 0x03, 0x5f, 0xd6],
    });
    ipcMocks.disassembleHexSlice.mockImplementation(
      async (_bytes: number[], arch: string) => disasmMap[arch] ?? [],
    );

    const wrapper = trackMount(
      mount(HexAnalysisDrawer, {
        props: {
          leftPath: '/bin/a.bin',
          rightPath: '/bin/b.bin',
          selectionOffset: 0,
          selectionLength: 8,
          selectionSide: 'left',
        },
      }),
    );
    await flushPromises();

    // Custom Template tab
    await wrapper.find('[data-testid="tab-hex-custom-template"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.parseBinaryCustomTemplate).toHaveBeenCalledWith('/bin/a.bin', expect.stringContaining('Sample Header Spec'));
    const tree = wrapper.find('[data-testid="hex-custom-template-tree"]');
    expect(tree.text()).toContain('magic');
    expect(tree.text()).toContain('CDIF');

    await tree.find('.had-tpl-row').trigger('click');
    expect(wrapper.emitted('jump-offset')?.[0]).toEqual([0, 'left', 4]);

    // Disassembly tab across x86_64, wasm, and arm64
    await wrapper.find('[data-testid="tab-hex-disasm"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.disassembleHexSlice).toHaveBeenCalledWith(expect.any(Array), 'x86_64', 0, 256);
    expect(wrapper.find('[data-testid="hex-disasm-table"]').text()).toContain('nop');

    const archSel = wrapper.find('[data-testid="select-hex-disasm-arch"]');
    await archSel.setValue('wasm');
    await flushPromises();
    expect(ipcMocks.disassembleHexSlice).toHaveBeenCalledWith(expect.any(Array), 'wasm', 0, 256);
    expect(wrapper.find('[data-testid="hex-disasm-table"]').text()).toContain('local.get');

    await archSel.setValue('arm64');
    await flushPromises();
    expect(ipcMocks.disassembleHexSlice).toHaveBeenCalledWith(expect.any(Array), 'arm64', 0, 256);
    expect(wrapper.find('[data-testid="hex-disasm-table"]').text()).toContain('ret');
  });
});

// ---------------------------------------------------------------------------
// 40. GitAdvancedModal.vue (v1.12.0 — 5 Tabs: Amend, Rebase, Reflog, Worktrees, PR & SVN)
// ---------------------------------------------------------------------------
describe('GitAdvancedModal.vue (v1.12.0)', () => {
  it('exercises all 5 tabs: Amend, Interactive Rebase, Reflog, Worktrees, and PR & SVN', async () => {
    const okAction: GitActionResult = { ok: true, summary: 'Done', stdout: 'ok', stderr: '', hasConflicts: false };
    const rebaseSteps: GitRebaseStep[] = [
      { action: 'pick', hash: 'aaaa1111aaaa1111', subject: 'feat: step 1' },
      { action: 'pick', hash: 'bbbb2222bbbb2222', subject: 'fix: step 2' },
    ];
    const reflogEntries: GitReflogEntry[] = [
      { hash: 'cccc3333cccc3333', shortHash: 'cccc333', selector: 'HEAD@{0}', action: 'commit', message: 'feat: latest', date: '2027-01-02' },
    ];
    const worktrees: GitWorktreeEntry[] = [
      { path: '/repos/demo', head: 'cccc3333cccc3333', branch: 'main', bare: false, detached: false, locked: false },
      { path: '/repos/demo-hotfix', head: 'dddd4444dddd4444', branch: 'hotfix', bare: false, detached: false, locked: false },
    ];
    const prPatch: PrDiffPatchResult = {
      target: {
        provider: 'git',
        host: 'code.example.com',
        repository: 'team/app',
        number: 88,
        canonicalUrl: 'https://code.example.com/team/app/pull/88',
        diffUrl: 'https://code.example.com/team/app/pull/88.diff',
      },
      diffText: 'diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-old\n+new\n',
      byteLen: 84,
      fileCount: 1,
    };
    const svnLogs: SvnLogEntry[] = [
      { revision: 42, author: 'alice', date: '2027-01-02T10:00:00Z', message: 'Update config', changedPaths: ['/trunk/app.ini'] },
    ];
    const svnBlameLines: SvnBlameLine[] = [
      { lineNo: 1, revision: 42, author: 'alice', text: 'mode=prod' },
    ];

    ipcMocks.gitCommitAmend.mockResolvedValue(okAction);
    ipcMocks.gitRebaseTodoPreview.mockResolvedValue(rebaseSteps);
    ipcMocks.gitRunInteractiveRebase.mockResolvedValue(okAction);
    ipcMocks.gitListReflog.mockResolvedValue(reflogEntries);
    ipcMocks.gitListWorktrees.mockResolvedValue(worktrees);
    ipcMocks.fetchPrDiffPatch.mockResolvedValue(prPatch);
    ipcMocks.svnLog.mockResolvedValue(svnLogs);
    ipcMocks.svnDiff.mockResolvedValue('--- a/app.ini\n+++ b/app.ini\n@@ -1 +1 @@\n-dev\n+prod\n');
    ipcMocks.svnBlame.mockResolvedValue(svnBlameLines);

    const wrapper = trackMount(
      mount(GitAdvancedModal, {
        props: {
          repoPath: '/repos/demo',
          currentBranch: 'main',
          latestCommitSubject: 'chore: initial',
        },
      }),
    );
    await flushPromises();

    // Tab 1: Amend
    await wrapper.find('[data-testid="input-git-amend-message"]').setValue('feat: amended subject');
    await wrapper.find('[data-testid="btn-git-run-amend"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitCommitAmend).toHaveBeenCalledWith('/repos/demo', 'feat: amended subject', false);
    expect(wrapper.emitted('repo-mutated')).toHaveLength(1);

    // Tab 2: Interactive Rebase
    await wrapper.find('[data-testid="tab-git-adv-rebase"]').trigger('click');
    await wrapper.find('[data-testid="btn-git-rebase-load"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitRebaseTodoPreview).toHaveBeenCalledWith('/repos/demo', 'HEAD~5');
    expect(wrapper.find('[data-testid="git-rebase-steps-list"]').exists()).toBe(true);
    await wrapper.findAll('[data-testid="select-git-rebase-action"]')[1].setValue('squash');
    await wrapper.find('[data-testid="btn-git-rebase-run"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitRunInteractiveRebase).toHaveBeenCalledWith(
      '/repos/demo',
      'HEAD~5',
      expect.arrayContaining([expect.objectContaining({ action: 'squash', hash: 'bbbb2222bbbb2222' })]),
    );

    // Tab 3: Reflog
    await wrapper.find('[data-testid="tab-git-adv-reflog"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitListReflog).toHaveBeenCalledWith('/repos/demo', 60);
    await wrapper.find('[data-testid="btn-git-reflog-diff"]').trigger('click');
    expect(wrapper.emitted('diff-refs')?.[0]).toEqual(['cccc333', 'HEAD']);

    // Tab 4: Worktrees
    await wrapper.find('[data-testid="tab-git-adv-worktrees"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitListWorktrees).toHaveBeenCalledWith('/repos/demo');
    const switchBtns = wrapper.findAll('[data-testid="btn-git-switch-worktree"]');
    expect(switchBtns[0].attributes('disabled')).toBeDefined();
    expect(switchBtns[1].attributes('disabled')).toBeUndefined();
    await switchBtns[1].trigger('click');
    expect(wrapper.emitted('switch-worktree')?.[0]).toEqual(['/repos/demo-hotfix']);

    // Tab 5: PR & SVN
    await wrapper.find('[data-testid="tab-git-adv-pr-svn"]').trigger('click');
    await wrapper.find('[data-testid="input-git-pr-url"]').setValue('https://code.example.com/team/app/pull/88');
    await wrapper.find('[data-testid="btn-git-fetch-pr"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.fetchPrDiffPatch).toHaveBeenCalledWith('https://code.example.com/team/app/pull/88', null);
    expect(wrapper.find('[data-testid="git-pr-summary"]').exists()).toBe(true);
    await wrapper.find('[data-testid="btn-git-open-pr-patch"]').trigger('click');
    expect(wrapper.emitted('open-patch')?.[0]?.[0]).toBe(prPatch.diffText);

    await wrapper.find('[data-testid="input-svn-target"]').setValue('/svn/working-copy');
    await wrapper.find('[data-testid="btn-svn-log"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="svn-log-table"]').text()).toContain('r42');

    await wrapper.find('[data-testid="btn-svn-diff"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="svn-diff-preview"]').text()).toContain('+prod');

    await wrapper.find('[data-testid="btn-svn-blame"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="svn-blame-table"]').text()).toContain('mode=prod');
  });
});

// ---------------------------------------------------------------------------
// 41. App.vue (v1.12.0 Dual-Session Split Workbench & Tear-Off Detach Tab)
// ---------------------------------------------------------------------------
describe('App.vue (v1.12.0 Split Workbench & Tear-Off Detach)', () => {
  it('toggles Dual-Session Split Workbench with pane swap/close and detaches active tab via openDetachedSessionWindow', async () => {
    ipcMocks.loadSessionStore.mockResolvedValue({
      sessions: [],
      recents: [],
      workspaces: [],
      folderFilterPresets: [],
      preferences: {
        locale: 'en',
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
        autoRefresh: false,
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
    } as unknown as SessionStoreData);
    ipcMocks.getLicenseStatus.mockResolvedValue({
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
    } as LicenseStatusDto);

    const wrapper = trackMount(mount(App));
    await flushPromises();

    // Open two non-home session tabs from HomeView cards (Folder Compare & Text Compare)
    const homeCards = wrapper.findAll('.session-grid .session-card');
    expect(homeCards.length).toBeGreaterThanOrEqual(4);
    await homeCards[0].trigger('click');
    await flushPromises();
    await wrapper.find('.wb-brand').trigger('click');
    await flushPromises();
    await wrapper.findAll('.session-grid .session-card')[3].trigger('click');
    await flushPromises();

    // Split Workbench button appears once >= 2 non-home tabs are open
    const splitToggleBtn = wrapper.find('[data-testid="btn-toggle-split-workbench"]');
    expect(splitToggleBtn.exists()).toBe(true);
    await splitToggleBtn.trigger('click');
    await flushPromises();

    expect(splitToggleBtn.attributes('aria-pressed')).toBe('true');
    expect(wrapper.find('[data-testid="split-workbench-bar"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="split-pane-primary"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="split-pane-secondary"]').exists()).toBe(true);

    // Swap split panes & close split view
    const selectSecondary = wrapper.find('[data-testid="select-split-secondary-tab"]');
    const beforeSecondary = (selectSecondary.element as HTMLSelectElement).value;
    await wrapper.find('[data-testid="btn-split-swap"]').trigger('click');
    await flushPromises();
    const afterSecondary = (wrapper.find('[data-testid="select-split-secondary-tab"]').element as HTMLSelectElement).value;
    expect(afterSecondary).not.toBe(beforeSecondary);

    await wrapper.find('[data-testid="btn-split-close"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="split-workbench-bar"]').exists()).toBe(false);

    // Tear-Off Detach Tab button calls openDetachedSessionWindow and removes tab from main window
    const tabsBefore = wrapper.findAll('.wb-tab').length;
    const detachBtn = wrapper.find('[data-testid="btn-detach-tab"]');
    expect(detachBtn.exists()).toBe(true);
    await detachBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.openDetachedSessionWindow).toHaveBeenCalledTimes(1);
    expect(ipcMocks.openDetachedSessionWindow).toHaveBeenCalledWith(
      expect.stringContaining('"kind"'),
      expect.any(String),
    );
    expect(wrapper.findAll('.wb-tab').length).toBe(tabsBefore - 1);
  });
});

// ---------------------------------------------------------------------------
// 42. CrossFormatCompareModal.vue (v1.13.0)
// ---------------------------------------------------------------------------
describe('CrossFormatCompareModal.vue (v1.13.0)', () => {
  it('compares YAML vs JSON, filters via summary pills and search, copies paths, and switches to Canonical tab', async () => {
    const mockRes: CrossFormatCompareResult = {
      leftFormat: 'yaml',
      rightFormat: 'json',
      canonicalLeft: '{\n  "host": "db.local",\n  "port": 5432,\n  "legacy": true\n}',
      canonicalRight: '{\n  "host": "db.prod",\n  "port": "5432",\n  "tls": true\n}',
      equalCount: 1,
      addedCount: 1,
      removedCount: 1,
      modifiedCount: 1,
      typeChangedCount: 1,
      entries: [
        { path: '$.app', kind: 'equal', leftValue: '"cleardiff"', rightValue: '"cleardiff"', leftType: 'string', rightType: 'string' },
        { path: '$.host', kind: 'modified', leftValue: '"db.local"', rightValue: '"db.prod"', leftType: 'string', rightType: 'string' },
        { path: '$.port', kind: 'typeChanged', leftValue: '5432', rightValue: '"5432"', leftType: 'number', rightType: 'string' },
        { path: '$.legacy', kind: 'removed', leftValue: 'true', rightValue: null, leftType: 'boolean', rightType: null },
        { path: '$.tls', kind: 'added', leftValue: null, rightValue: 'true', leftType: null, rightType: 'boolean' },
      ],
      textDiff: {
        rows: [],
        stats: { totalRows: 0, equalRows: 0, changedRows: 0, leftOnlyRows: 0, rightOnlyRows: 0, diffBlocks: 0 },
      },
    };
    ipcMocks.compareCrossFormatConfigs.mockResolvedValue(mockRes);

    const wrapper = trackMount(
      mount(CrossFormatCompareModal, {
        props: {
          open: true,
          leftText: 'app: cleardiff\nhost: db.local\nport: 5432\nlegacy: true\n',
          rightText: '{"app":"cleardiff","host":"db.prod","port":"5432","tls":true}',
          leftPath: '/cfg/config.yaml',
          rightPath: '/cfg/config.json',
        },
      }),
    );
    await flushPromises();

    expect(ipcMocks.compareCrossFormatConfigs).toHaveBeenCalledWith(
      expect.stringContaining('host: db.local'),
      expect.stringContaining('"host":"db.prod"'),
      'auto',
      'auto',
      '/cfg/config.yaml',
      '/cfg/config.json',
    );
    expect(wrapper.find('[data-testid="crossfmt-detected-formats"]').text()).toContain('YAML ↔ JSON');

    // Summary pills reflect counts and filter table on click
    expect(wrapper.find('[data-testid="pill-crossfmt-added"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="pill-crossfmt-removed"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="pill-crossfmt-modified"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="pill-crossfmt-type-changed"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="pill-crossfmt-equal"]').text()).toContain('1');
    expect(wrapper.findAll('[data-testid="crossfmt-entry-row"]')).toHaveLength(5);

    await wrapper.find('[data-testid="pill-crossfmt-type-changed"]').trigger('click');
    expect(wrapper.findAll('[data-testid="crossfmt-entry-row"]')).toHaveLength(1);
    expect(wrapper.find('[data-testid="crossfmt-entries-table"]').text()).toContain('$.port');

    // Click pill again to reset to all, then search
    await wrapper.find('[data-testid="pill-crossfmt-type-changed"]').trigger('click');
    expect(wrapper.findAll('[data-testid="crossfmt-entry-row"]')).toHaveLength(5);
    await wrapper.find('[data-testid="input-crossfmt-search"]').setValue('db.prod');
    expect(wrapper.findAll('[data-testid="crossfmt-entry-row"]')).toHaveLength(1);
    await wrapper.find('.cf-path-btn').trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenCalledWith('$.host');

    // Switching explicit format selector re-invokes IPC
    await wrapper.find('[data-testid="select-crossfmt-left"]').setValue('yaml');
    await wrapper.find('[data-testid="select-crossfmt-right"]').setValue('json');
    await flushPromises();
    expect(ipcMocks.compareCrossFormatConfigs).toHaveBeenLastCalledWith(
      expect.any(String),
      expect.any(String),
      'yaml',
      'json',
      '/cfg/config.yaml',
      '/cfg/config.json',
    );

    // Canonical tab & copy canonical Left/Right
    await wrapper.find('[data-testid="tab-crossfmt-canonical"]').trigger('click');
    expect(wrapper.find('[data-testid="crossfmt-canonical-view"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="crossfmt-canonical-left"]').text()).toContain('"db.local"');
    expect(wrapper.find('[data-testid="crossfmt-canonical-right"]').text()).toContain('"db.prod"');

    await wrapper.find('[data-testid="btn-crossfmt-copy-left"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenLastCalledWith(mockRes.canonicalLeft);

    await wrapper.find('[data-testid="btn-crossfmt-copy-right"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenLastCalledWith(mockRes.canonicalRight);
  });
});

// ---------------------------------------------------------------------------
// 43. DocStructureModal.vue & OfficeVisualDiffModal.vue (v1.13.0)
// ---------------------------------------------------------------------------
describe('DocStructureModal.vue & OfficeVisualDiffModal.vue (v1.13.0)', () => {
  it('DocStructureModal displays core metric deltas, headings diff + full outline, links diff, and media hash diff', async () => {
    const structCmp: DocumentStructureCompare = {
      left: {
        path: '/docs/spec_v1.docx',
        format: 'docx',
        wordCount: 1200,
        charCount: 6800,
        lineCount: 140,
        paragraphCount: 45,
        pageCount: 6,
        tableCount: 2,
        imageCount: 3,
        commentCount: 1,
        author: 'Alice',
        title: 'API Spec v1',
        headings: [
          { level: 1, text: 'Overview' },
          { level: 2, text: 'Legacy Auth' },
        ],
        hyperlinks: ['https://old.fwpt.cn/docs'],
        imageHashes: ['sha256:1111aaaa2222bbbb3333cccc4444dddd5555eeee'],
      },
      right: {
        path: '/docs/spec_v2.docx',
        format: 'docx',
        wordCount: 1450,
        charCount: 7900,
        lineCount: 165,
        paragraphCount: 52,
        pageCount: 7,
        tableCount: 3,
        imageCount: 4,
        commentCount: 2,
        author: 'Bob',
        title: 'API Spec v2',
        headings: [
          { level: 1, text: 'Overview' },
          { level: 2, text: 'Token Auth' },
        ],
        hyperlinks: ['https://fwpt.cn/cleardiff-docs.html'],
        imageHashes: ['sha256:9999ffff8888eeee7777dddd6666cccc5555bbbb'],
      },
      metrics: [
        { key: 'wordCount', leftValue: '1200', rightValue: '1450', changed: true },
        { key: 'pageCount', leftValue: '6', rightValue: '7', changed: true },
      ],
      addedHeadings: [{ level: 2, text: 'Token Auth' }],
      removedHeadings: [{ level: 2, text: 'Legacy Auth' }],
      addedLinks: ['https://fwpt.cn/cleardiff-docs.html'],
      removedLinks: ['https://old.fwpt.cn/docs'],
      addedImages: ['sha256:9999ffff8888eeee7777dddd6666cccc5555bbbb'],
      removedImages: ['sha256:1111aaaa2222bbbb3333cccc4444dddd5555eeee'],
    };
    ipcMocks.compareDocumentStructures.mockResolvedValue(structCmp);

    const wrapper = trackMount(
      mount(DocStructureModal, {
        props: {
          open: true,
          leftPath: '/docs/spec_v1.docx',
          rightPath: '/docs/spec_v2.docx',
        },
      }),
    );
    await flushPromises();

    expect(ipcMocks.compareDocumentStructures).toHaveBeenCalledWith('/docs/spec_v1.docx', '/docs/spec_v2.docx');
    expect(wrapper.find('[data-testid="doc-metric-wordCount"]').text()).toContain('+250');
    expect(wrapper.find('[data-testid="doc-metric-pageCount"]').text()).toContain('+1');
    expect(wrapper.find('[data-testid="doc-metric-tableCount"]').text()).toContain('+1');
    expect(wrapper.find('[data-testid="doc-metric-imageCount"]').text()).toContain('+1');
    expect(wrapper.find('[data-testid="doc-metric-commentCount"]').text()).toContain('+1');

    // Headings diff & full outline toggle
    expect(wrapper.find('[data-testid="doc-heading-removed"]').text()).toContain('Legacy Auth');
    expect(wrapper.find('[data-testid="doc-heading-added"]').text()).toContain('Token Auth');
    await wrapper.find('[data-testid="btn-doc-struct-toggle-outline"]').trigger('click');
    expect(wrapper.find('.ds-full-outline-grid').exists()).toBe(true);
    expect(wrapper.find('.ds-full-outline-grid').text()).toContain('Overview');

    // Links & Media diff + clipboard copy
    expect(wrapper.find('[data-testid="doc-link-removed"]').text()).toContain('https://old.fwpt.cn/docs');
    expect(wrapper.find('[data-testid="doc-link-added"]').text()).toContain('https://fwpt.cn/cleardiff-docs.html');
    expect(wrapper.find('[data-testid="doc-media-removed"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="doc-media-added"]').exists()).toBe(true);

    await wrapper.find('[data-testid="doc-link-added"] button').trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenCalledWith('https://fwpt.cn/cleardiff-docs.html');

    await wrapper.find('[data-testid="btn-doc-struct-close"]').trigger('click');
    expect(wrapper.emitted('close')).toHaveLength(1);
  });

  it('OfficeVisualDiffModal distinguishes LibreOffice PDF vs Built-in Card badge and navigates pages & overlay', async () => {
    const tinyPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
    const makePage = (pageIndex: number, renderer: string): OfficeVisualPageCompare => ({
      pageIndex,
      leftTotalPages: 3,
      rightTotalPages: 3,
      width: 800,
      height: 1120,
      left: { pageIndex, totalPages: 3, width: 800, height: 1120, dataUrl: tinyPng, renderer },
      right: { pageIndex, totalPages: 3, width: 800, height: 1120, dataUrl: tinyPng, renderer },
      diffOverlayDataUrl: tinyPng,
      mismatchPixels: pageIndex === 0 ? 420 : 0,
      totalPixels: 896000,
      mismatchPercent: pageIndex === 0 ? 2.45 : 0,
      visualIdentical: pageIndex !== 0,
      renderer,
      summary: `Page ${pageIndex + 1} summary`,
    });

    ipcMocks.compareOfficePagesVisual
      .mockResolvedValueOnce(makePage(0, 'libreoffice-pdf'))
      .mockResolvedValueOnce(makePage(1, 'builtin-card'))
      .mockResolvedValueOnce(makePage(0, 'libreoffice-pdf'));

    const wrapper = trackMount(
      mount(OfficeVisualDiffModal, {
        props: {
          open: true,
          leftPath: '/docs/deck_v1.pptx',
          rightPath: '/docs/deck_v2.pptx',
        },
      }),
    );
    await flushPromises();

    // Page 1: LibreOffice PDF green badge
    expect(ipcMocks.compareOfficePagesVisual).toHaveBeenCalledWith('/docs/deck_v1.pptx', '/docs/deck_v2.pptx', 0);
    expect(wrapper.find('[data-testid="office-visual-page-label"]').text()).toBe('1 / 3');
    const badge1 = wrapper.find('[data-testid="office-visual-renderer-badge"]');
    expect(badge1.text()).toBe('LibreOffice PDF');
    expect(badge1.classes()).toContain('tone-green');
    expect(wrapper.find('[data-testid="office-visual-mismatch-pill"]').text()).toContain('2.45%');

    // Toggle Diff Overlay
    await wrapper.find('[data-testid="btn-office-visual-overlay"]').trigger('click');
    expect(wrapper.find('.ov-overlay-wrap').exists()).toBe(true);
    await wrapper.find('[data-testid="btn-office-visual-overlay"]').trigger('click');
    expect(wrapper.find('.ov-side-grid').exists()).toBe(true);

    // Navigate to Page 2 -> Built-in Visual Card blue badge
    await wrapper.find('[data-testid="btn-office-visual-next"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.compareOfficePagesVisual).toHaveBeenLastCalledWith('/docs/deck_v1.pptx', '/docs/deck_v2.pptx', 1);
    expect(wrapper.find('[data-testid="office-visual-page-label"]').text()).toBe('2 / 3');
    const badge2 = wrapper.find('[data-testid="office-visual-renderer-badge"]');
    expect(badge2.text()).toContain('Built-in Visual Card');
    expect(badge2.classes()).toContain('tone-blue');

    // Navigate back to Page 1
    await wrapper.find('[data-testid="btn-office-visual-prev"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="office-visual-page-label"]').text()).toBe('1 / 3');
  });
});

// ---------------------------------------------------------------------------
// 44. TextFindReplaceBar.vue & TextMergeView.vue (v1.13.0)
// ---------------------------------------------------------------------------
describe('TextFindReplaceBar.vue & TextMergeView.vue (v1.13.0)', () => {
  it('TextFindReplaceBar renders capture-group ($1/$2) preview strip, sample rows, and emits replace-all on Apply', async () => {
    const mockCaptureRes: RegexReplaceResult = {
      text: 'const user_id = 1;\nconst order_id = 2;',
      replacementCount: 2,
      previewSamples: [
        [1, 'const id_user = 1;', 'const user_id = 1;'],
        [2, 'const id_order = 2;', 'const order_id = 2;'],
      ],
    };
    ipcMocks.replaceTextWithCaptures.mockResolvedValue(mockCaptureRes);

    const wrapper = trackMount(
      mount(TextFindReplaceBar, {
        props: {
          findQuery: 'id_(\\w+)',
          replaceQuery: '$1_id',
          replaceTargetSide: 'left',
          findCaseSensitive: true,
          findWholeWord: false,
          findRegex: true,
          debouncedFindQuery: 'id_(\\w+)',
          findRegexError: null,
          totalMatchCount: 2,
          matchedRowCount: 2,
          findMatchCounterText: '1 / 2',
          computing: false,
          isSingleFileMode: false,
          leftText: 'const id_user = 1;\nconst id_order = 2;',
          rightText: 'const other = 3;',
        },
      }),
    );

    const previewBtn = wrapper.find('[data-testid="btn-find-capture-preview"]');
    expect(previewBtn.exists()).toBe(true);
    await previewBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.replaceTextWithCaptures).toHaveBeenCalledWith(
      'const id_user = 1;\nconst id_order = 2;',
      'id_(\\w+)',
      '$1_id',
      true,
      true,
      false,
      false,
    );
    expect(wrapper.find('[data-testid="find-capture-preview-strip"]').exists()).toBe(true);
    expect(wrapper.find('[data-testid="find-capture-total"]').text()).toContain('2');
    const rows = wrapper.findAll('[data-testid="find-capture-sample-row"]');
    expect(rows).toHaveLength(2);
    expect(rows[0].text()).toContain('const id_user = 1;');
    expect(rows[0].text()).toContain('const user_id = 1;');

    await wrapper.find('[data-testid="btn-find-capture-apply"]').trigger('click');
    expect(wrapper.emitted('replace-all')?.[0]).toEqual(['left']);
  });

  it('TextMergeView filters with Only Conflicts toggle and configures Regex Auto-Resolve rules with badge', async () => {
    const withConflict: ThreeWayMergeResult = {
      hunks: [
        {
          id: 0,
          kind: 'equal',
          baseStart: 1,
          leftStart: 1,
          rightStart: 1,
          baseLines: ['name = "demo"'],
          leftLines: ['name = "demo"'],
          rightLines: ['name = "demo"'],
          mergedLines: ['name = "demo"'],
          resolution: 'auto',
        },
        {
          id: 1,
          kind: 'conflict',
          baseStart: 2,
          leftStart: 2,
          rightStart: 2,
          baseLines: ['version = "1.0.0"'],
          leftLines: ['version = "1.1.0"'],
          rightLines: ['version = "1.2.0"'],
          mergedLines: ['<<<<<<< LEFT', 'version = "1.1.0"', '=======', 'version = "1.2.0"', '>>>>>>> RIGHT'],
          resolution: 'unresolved',
        },
      ],
      mergedText: 'name = "demo"\n<<<<<<< LEFT\nversion = "1.1.0"\n=======\nversion = "1.2.0"\n>>>>>>> RIGHT',
      conflictCount: 1,
      autoMergedCount: 0,
    };

    const withRegexResolved: ThreeWayMergeResult = {
      hunks: [
        withConflict.hunks[0],
        {
          id: 1,
          kind: 'rightChanged',
          baseStart: 2,
          leftStart: 2,
          rightStart: 2,
          baseLines: ['version = "1.0.0"'],
          leftLines: ['version = "1.1.0"'],
          rightLines: ['version = "1.2.0"'],
          mergedLines: ['version = "1.2.0"'],
          resolution: 'takeRight',
          regexAutoResolved: true,
        },
      ],
      mergedText: 'name = "demo"\nversion = "1.2.0"',
      conflictCount: 0,
      autoMergedCount: 1,
    };

    ipcMocks.mergeThreeWayEx.mockImplementation(
      async (
        _l: string,
        _b: string,
        _r: string,
        opts?: { regexAutoResolveRules?: Array<{ pattern: string; prefer: string }> },
      ) => ((opts?.regexAutoResolveRules?.length ?? 0) > 0 ? withRegexResolved : withConflict),
    );

    const wrapper = trackMount(
      mount(TextMergeView, {
        props: {
          leftPath: '',
          basePath: '',
          rightPath: '',
          initialBaseText: 'name = "demo"\nversion = "1.0.0"',
          initialLeftText: 'name = "demo"\nversion = "1.1.0"',
          initialRightText: 'name = "demo"\nversion = "1.2.0"',
        },
      }),
    );
    await flushPromises();

    // Initially renders 2 hunks (equal + conflict)
    expect(wrapper.findAll('.merge-hunk-block')).toHaveLength(2);

    // Toggle Only Conflicts -> filters down to just the 1 unresolved conflict hunk
    const onlyConflictsChk = wrapper.find('[data-testid="chk-tm-only-conflicts"]');
    await onlyConflictsChk.setValue(true);
    await flushPromises();
    expect(wrapper.findAll('.merge-hunk-block')).toHaveLength(1);
    expect(wrapper.findAll('.merge-hunk-block.mk-conflict')).toHaveLength(1);

    // Open Regex Auto-Resolve popover & add a rule preferring Right
    await wrapper.find('[data-testid="btn-tm-regex-rules"]').trigger('click');
    const pop = wrapper.find('[data-testid="tm-regex-rules-popover"]');
    expect(pop.exists()).toBe(true);

    await pop.find('[data-testid="input-tm-regex-pattern"]').setValue('^version\\s*=');
    await pop.find('[data-testid="select-tm-regex-prefer"]').setValue('right');
    await pop.find('[data-testid="chk-tm-regex-ci"]').setValue(true);
    await pop.find('[data-testid="btn-tm-regex-add"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.mergeThreeWayEx).toHaveBeenLastCalledWith(
      expect.any(String),
      expect.any(String),
      expect.any(String),
      expect.objectContaining({
        regexAutoResolveRules: [
          expect.objectContaining({ pattern: '^version\\s*=', prefer: 'right', caseInsensitive: true }),
        ],
      }),
    );
    expect(pop.findAll('[data-testid="tm-regex-rule-item"]')).toHaveLength(1);
    expect(wrapper.find('[data-testid="stat-tm-regex-resolved-count"]').text()).toContain('1');

    // Because Only Conflicts is active and 0 conflicts remain, empty-state banner renders
    expect(wrapper.find('[data-testid="tm-only-conflicts-empty"]').exists()).toBe(true);
    await wrapper.find('[data-testid="btn-tm-show-all-hunks"]').trigger('click');
    await flushPromises();

    // Showing all hunks displays the Regex-Resolved badge on the resolved hunk
    expect(wrapper.find('[data-testid="badge-tm-regex-resolved"]').exists()).toBe(true);

    // Clear rules restores unresolved conflict
    await pop.find('[data-testid="btn-tm-regex-clear"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="stat-tm-regex-resolved-count"]').exists()).toBe(false);
  });
});

// ---------------------------------------------------------------------------
// 45. FolderRulesPopover.vue, FolderCompareView.vue, ImageGalleryModal.vue & FolderSyncView.vue (v1.13.0)
// ---------------------------------------------------------------------------
describe('FolderRulesPopover, ImageGalleryModal & FolderSyncView (v1.13.0)', () => {
  it('FolderRulesPopover renders chk-fc-respect-gitignore and emits update:respectGitignore + rule-changed', async () => {
    const wrapper = trackMount(
      mount(FolderRulesPopover, {
        props: {
          open: true,
          activeRuleBadgeCount: 1,
          normalizeUnicodeFilenames: false,
          ignoreFolderStructure: false,
          compareExtendedAttrs: false,
          compareWinAttributes: false,
          respectGitignore: false,
          ignoreDstOneHour: false,
          timezoneOffsetHours: 0,
          archiveCompareMode: 'expand',
          contentIncludeKeyword: '',
          contentExcludeKeyword: '',
          contentKeywordCaseSensitive: false,
          alignmentOverrides: [],
          manualAlignments: [],
          ignoredRelPaths: [],
          canCompare: true,
        },
      }),
    );

    const chk = wrapper.find('[data-testid="chk-fc-respect-gitignore"]');
    expect(chk.exists()).toBe(true);
    expect((chk.element as HTMLInputElement).checked).toBe(false);

    await chk.setValue(true);
    expect(wrapper.emitted('update:respectGitignore')?.[0]).toEqual([true]);
    expect(wrapper.emitted('rule-changed')).toHaveLength(1);
  });

  it('FolderCompareView copies Markdown & JSON folder diff summaries to clipboard', async () => {
    const cmpRes: FolderCompareResult = {
      leftRoot: '/ws/a',
      rightRoot: '/ws/b',
      leftIsArchive: false,
      rightIsArchive: false,
      entries: [
        {
          relPath: 'src/app.ts',
          name: 'app.ts',
          parentRel: 'src',
          depth: 1,
          isDir: false,
          status: 'different',
          left: { fullPath: '/ws/a/src/app.ts', size: 120, modifiedMs: 1700000000000, isDir: false, readonly: false },
          right: { fullPath: '/ws/b/src/app.ts', size: 150, modifiedMs: 1700000010000, isDir: false, readonly: false },
        },
      ],
      stats: {
        totalItems: 1,
        sameFiles: 0,
        differentFiles: 1,
        leftOnlyFiles: 0,
        rightOnlyFiles: 0,
        totalLeftBytes: 120,
        totalRightBytes: 150,
        elapsedMs: 4,
      },
    };
    ipcMocks.compareFolders.mockResolvedValue(cmpRes);
    ipcMocks.exportFolderDiffMarkdown.mockResolvedValue('| Path | Status |\n|---|---|\n| src/app.ts | different |');
    ipcMocks.exportFolderDiffJsonSummary.mockResolvedValue('{"differentFiles":1}');

    const wrapper = trackMount(
      mount(FolderCompareView, {
        props: {
          leftPath: '/ws/a',
          rightPath: '/ws/b',
        },
      }),
    );
    await flushPromises();

    await wrapper.find('[data-testid="btn-fc-copy-md"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.exportFolderDiffMarkdown).toHaveBeenCalledTimes(1);
    expect(ipcMocks.writeClipboardText).toHaveBeenCalledWith(expect.stringContaining('src/app.ts'));

    await wrapper.find('[data-testid="btn-fc-copy-json"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.exportFolderDiffJsonSummary).toHaveBeenCalledTimes(1);
    expect(ipcMocks.writeClipboardText).toHaveBeenLastCalledWith('{"differentFiles":1}');
  });

  it('ImageGalleryModal displays summary cards, filters by status, exports HTML, and emits open-image-diff', async () => {
    const tinyPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
    const report: ImageGalleryReport = {
      leftDir: '/shots/v1',
      rightDir: '/shots/v2',
      totalItems: 3,
      identicalCount: 1,
      differentCount: 1,
      leftOnlyCount: 1,
      rightOnlyCount: 0,
      errorCount: 0,
      truncated: false,
      avgSsim: 0.9412,
      items: [
        {
          relPath: 'hero.png',
          leftPath: '/shots/v1/hero.png',
          rightPath: '/shots/v2/hero.png',
          status: 'different',
          leftWidth: 640,
          leftHeight: 360,
          rightWidth: 640,
          rightHeight: 360,
          mismatchPercent: 4.25,
          ssim: 0.8824,
          psnrDb: 28.4,
          leftThumbUrl: tinyPng,
          rightThumbUrl: tinyPng,
          diffThumbUrl: tinyPng,
          error: null,
        },
        {
          relPath: 'legacy_icon.png',
          leftPath: '/shots/v1/legacy_icon.png',
          rightPath: null,
          status: 'leftOnly',
          leftWidth: 64,
          leftHeight: 64,
          rightWidth: null,
          rightHeight: null,
          mismatchPercent: 0,
          ssim: null,
          psnrDb: null,
          leftThumbUrl: tinyPng,
          rightThumbUrl: null,
          diffThumbUrl: null,
          error: null,
        },
        {
          relPath: 'logo.png',
          leftPath: '/shots/v1/logo.png',
          rightPath: '/shots/v2/logo.png',
          status: 'identical',
          leftWidth: 128,
          leftHeight: 128,
          rightWidth: 128,
          rightHeight: 128,
          mismatchPercent: 0,
          ssim: 1.0,
          psnrDb: Infinity,
          leftThumbUrl: tinyPng,
          rightThumbUrl: tinyPng,
          diffThumbUrl: null,
          error: null,
        },
      ],
    };
    ipcMocks.compareImageFoldersGallery.mockResolvedValue(report);
    ipcMocks.exportImageGalleryHtml.mockResolvedValue('<!doctype html><html><body>Gallery</body></html>');
    ipcMocks.saveExportReport.mockResolvedValue('/out/gallery.html');

    const wrapper = trackMount(
      mount(ImageGalleryModal, {
        props: {
          open: true,
          leftPath: '/shots/v1',
          rightPath: '/shots/v2',
        },
      }),
    );
    await flushPromises();

    expect(ipcMocks.compareImageFoldersGallery).toHaveBeenCalledWith('/shots/v1', '/shots/v2', 0, false);
    expect(wrapper.find('[data-testid="gallery-stat-total"]').text()).toContain('3');
    expect(wrapper.find('[data-testid="gallery-stat-different"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="gallery-stat-identical"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="gallery-stat-orphans"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="gallery-stat-avg-ssim"]').text()).toContain('0.9412');
    expect(wrapper.findAll('[data-testid="gallery-item-card"]')).toHaveLength(3);

    // Status filter pills
    await wrapper.find('[data-testid="filter-gallery-different"]').trigger('click');
    expect(wrapper.findAll('[data-testid="gallery-item-card"]')).toHaveLength(1);
    expect(wrapper.find('[data-testid="gallery-grid"]').text()).toContain('hero.png');

    await wrapper.find('[data-testid="filter-gallery-orphans"]').trigger('click');
    expect(wrapper.findAll('[data-testid="gallery-item-card"]')).toHaveLength(1);
    expect(wrapper.find('[data-testid="gallery-grid"]').text()).toContain('legacy_icon.png');

    await wrapper.find('[data-testid="filter-gallery-identical"]').trigger('click');
    expect(wrapper.findAll('[data-testid="gallery-item-card"]')).toHaveLength(1);
    expect(wrapper.find('[data-testid="gallery-grid"]').text()).toContain('logo.png');

    await wrapper.find('[data-testid="filter-gallery-all"]').trigger('click');
    expect(wrapper.findAll('[data-testid="gallery-item-card"]')).toHaveLength(3);

    // Open Image Diff emit
    await wrapper.findAll('[data-testid="btn-gallery-open-diff"]')[0].trigger('click');
    expect(wrapper.emitted('open-image-diff')?.[0]).toEqual([
      '/shots/v1/hero.png',
      '/shots/v2/hero.png',
      'hero.png',
    ]);

    // Export HTML report
    await wrapper.find('[data-testid="btn-gallery-export-html"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.exportImageGalleryHtml).toHaveBeenCalledWith(report, expect.any(String));
    expect(ipcMocks.saveExportReport).toHaveBeenCalledWith(
      expect.stringMatching(/^image-gallery-report-\d+\.html$/),
      '<!doctype html><html><body>Gallery</body></html>',
      'HTML Report',
      ['html'],
    );
  });

  it('FolderSyncView forwards conflictPolicy="renameBoth" and displays conflictCopiesCreated pill', async () => {
    const syncPlan: SyncPlan = {
      leftRoot: '/sync/a',
      rightRoot: '/sync/b',
      preset: 'twoWayUpdate',
      items: [
        {
          relPath: 'notes.md',
          isDir: false,
          action: 'conflict',
          reason: 'Modified on both sides',
          size: 2048,
          enabled: true,
        },
      ],
      copyToRightCount: 0,
      copyToLeftCount: 0,
      deleteLeftCount: 0,
      deleteRightCount: 0,
      conflictCount: 1,
      totalTransferBytes: 2048,
    };
    const execReport: SyncExecutionReport = {
      copiedFiles: 2,
      deletedItems: 0,
      skippedItems: 0,
      bytesTransferred: 4096,
      conflictCopiesCreated: 2,
      errors: [],
    };
    ipcMocks.loadSessionStore.mockResolvedValue({
      sessions: [],
      recents: [],
      workspaces: [],
      folderFilterPresets: [],
      preferences: {
        confirmBeforeDelete: false,
        permanentDelete: false,
        timestampToleranceSecs: 2,
      },
    });
    ipcMocks.planFolderSync.mockResolvedValue(syncPlan);
    ipcMocks.executeFolderSync.mockResolvedValue(execReport);

    const wrapper = trackMount(
      mount(FolderSyncView, {
        props: {
          leftPath: '/sync/a',
          rightPath: '/sync/b',
          confirmBeforeDelete: false,
        },
      }),
    );
    await flushPromises();

    const policySelect = wrapper.find('[data-testid="select-sync-conflict-policy"]');
    expect(policySelect.exists()).toBe(true);
    await policySelect.setValue('renameBoth');
    await flushPromises();

    const runBtn = wrapper.find('.session-toolbar button.btn.primary');
    expect(runBtn.attributes('disabled')).toBeUndefined();
    await runBtn.trigger('click');
    await flushPromises();

    expect(ipcMocks.executeFolderSync).toHaveBeenCalledWith(
      '/sync/a',
      '/sync/b',
      syncPlan.items,
      expect.objectContaining({ conflictPolicy: 'renameBoth' }),
    );
    const copiesPill = wrapper.find('[data-testid="sync-conflict-copies-pill"]');
    expect(copiesPill.exists()).toBe(true);
    expect(copiesPill.text()).toContain('2');
  });
});

// ---------------------------------------------------------------------------
// 46. LiveDbConnectModal.vue (v1.13.0)
// ---------------------------------------------------------------------------
describe('LiveDbConnectModal.vue (v1.13.0)', () => {
  it('switches PostgreSQL/MySQL auto-ports, tests & lists tables, runs Schema Diff + Migration SQL, and emits Table Data Diff', async () => {
    const connStatus: LiveDbConnectionStatus = {
      connected: true,
      kind: 'postgres',
      serverVersion: 'PostgreSQL 16.3',
      database: 'app_prod',
      schema: 'public',
      latencyMs: 12,
      tableCount: 2,
    };
    const leftTables: LiveDbTableInfo[] = [
      {
        schema: 'public',
        name: 'orders',
        rowEstimate: 500,
        columns: [
          { name: 'id', dataType: 'bigint', nullable: false, defaultValue: null, isPrimaryKey: true, ordinalPosition: 1 },
          { name: 'amount', dataType: 'numeric', nullable: false, defaultValue: '0', isPrimaryKey: false, ordinalPosition: 2 },
        ],
      },
    ];
    const rightTables: LiveDbTableInfo[] = [
      {
        schema: 'public',
        name: 'orders',
        rowEstimate: 520,
        columns: [
          { name: 'id', dataType: 'bigint', nullable: false, defaultValue: null, isPrimaryKey: true, ordinalPosition: 1 },
          { name: 'amount', dataType: 'numeric', nullable: false, defaultValue: '0', isPrimaryKey: false, ordinalPosition: 2 },
          { name: 'currency', dataType: 'text', nullable: true, defaultValue: "'USD'", isPrimaryKey: false, ordinalPosition: 3 },
        ],
      },
    ];
    const schemaDiff: LiveDbSchemaDiffResult = {
      leftLabel: 'postgres://127.0.0.1:5432/app_prod',
      rightLabel: 'postgres://127.0.0.1:5432/app_stage',
      leftKind: 'postgres',
      rightKind: 'postgres',
      equalCount: 1,
      modifiedCount: 1,
      leftOnlyCount: 0,
      rightOnlyCount: 1,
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
        {
          schema: 'public',
          name: 'audit_events',
          status: 'rightOnly',
          leftDdl: null,
          rightDdl: 'CREATE TABLE public.audit_events (id bigint PRIMARY KEY);',
          addedColumns: [],
          removedColumns: [],
          modifiedColumns: [],
        },
      ],
      migrationSqlLr: 'ALTER TABLE public.orders ADD COLUMN currency text;',
      migrationSqlRl: 'ALTER TABLE public.orders DROP COLUMN currency;',
    };
    const tableRes: TableCompareResult = {
      headers: ['id', 'amount'],
      leftSheets: ['public.orders'],
      rightSheets: ['public.orders'],
      rows: [
        {
          rowIndex: 0,
          leftRowNo: 1,
          rightRowNo: 1,
          status: 'diff',
          keyLabel: '101',
          cells: [
            { left: '101', right: '101', equal: true },
            { left: '99.00', right: '129.00', equal: false },
          ],
        },
      ],
      stats: { totalRows: 1, sameRows: 0, diffRows: 1, leftOnlyRows: 0, rightOnlyRows: 0, diffCells: 1 },
    };

    ipcMocks.testLiveDbConnection.mockResolvedValue(connStatus);
    ipcMocks.listLiveDbTables.mockResolvedValueOnce(leftTables).mockResolvedValueOnce(rightTables);
    ipcMocks.compareLiveDbSchemas.mockResolvedValue(schemaDiff);
    ipcMocks.compareLiveDbTables.mockResolvedValue(tableRes);
    ipcMocks.saveExportReport.mockResolvedValue('/out/migration.sql');

    const wrapper = trackMount(
      mount(LiveDbConnectModal, {
        props: { open: true },
      }),
    );

    // PostgreSQL -> MySQL auto-port (5432 -> 3306) & username switch (postgres -> root), then back
    const leftPort = wrapper.find('[data-testid="input-livedb-left-port"]');
    const leftUser = wrapper.find('[data-testid="input-livedb-left-user"]');
    expect((leftPort.element as HTMLInputElement).value).toBe('5432');
    expect((leftUser.element as HTMLInputElement).value).toBe('postgres');

    await wrapper.find('[data-testid="select-livedb-left-kind"]').setValue('mysql');
    expect((leftPort.element as HTMLInputElement).value).toBe('3306');
    expect((leftUser.element as HTMLInputElement).value).toBe('root');

    await wrapper.find('[data-testid="select-livedb-left-kind"]').setValue('postgres');
    expect((leftPort.element as HTMLInputElement).value).toBe('5432');
    expect((leftUser.element as HTMLInputElement).value).toBe('postgres');

    // Fill databases, copy L -> R, Test Connection & List Tables
    await wrapper.find('[data-testid="input-livedb-left-database"]').setValue('app_prod');
    await wrapper.find('[data-testid="input-livedb-left-password"]').setValue('secret');
    await wrapper.find('[data-testid="btn-livedb-copy-lr"]').trigger('click');
    expect((wrapper.find('[data-testid="input-livedb-right-database"]').element as HTMLInputElement).value).toBe('app_prod');
    expect((wrapper.find('[data-testid="input-livedb-right-password"]').element as HTMLInputElement).value).toBe('');
    await wrapper.find('[data-testid="input-livedb-right-database"]').setValue('app_stage');

    await wrapper.find('[data-testid="btn-livedb-left-test"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.testLiveDbConnection).toHaveBeenCalledWith(
      expect.objectContaining({ kind: 'postgres', port: 5432, database: 'app_prod', password: 'secret' }),
    );
    expect(wrapper.find('[data-testid="livedb-left-status"]').text()).toContain('PostgreSQL 16.3');

    await wrapper.find('[data-testid="btn-livedb-left-tables"]').trigger('click');
    await wrapper.find('[data-testid="btn-livedb-right-tables"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.listLiveDbTables).toHaveBeenCalledTimes(2);

    // Schema Diff + Migration SQL direction toggle + Copy + Save .sql
    await wrapper.find('[data-testid="btn-livedb-compare-schemas"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.compareLiveDbSchemas).toHaveBeenCalledTimes(1);
    expect(wrapper.find('[data-testid="livedb-pill-modified"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="livedb-pill-right-only"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="livedb-ddl-preview"]').text()).toContain('CREATE TABLE public.orders');
    expect(wrapper.find('[data-testid="livedb-migration-sql-code"]').text()).toContain('ADD COLUMN currency');

    await wrapper.find('[data-testid="btn-livedb-mig-rl"]').trigger('click');
    expect(wrapper.find('[data-testid="livedb-migration-sql-code"]').text()).toContain('DROP COLUMN currency');

    await wrapper.find('[data-testid="btn-livedb-mig-copy"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenCalledWith(schemaDiff.migrationSqlRl);

    await wrapper.find('[data-testid="btn-livedb-mig-save"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.saveExportReport).toHaveBeenCalledWith(
      expect.stringMatching(/^livedb-migration-right-to-left-\d+\.sql$/),
      schemaDiff.migrationSqlRl,
      'SQL Script',
      ['sql'],
    );

    // Table Data Diff tab -> Compare Table Data -> emits apply-table-result
    await wrapper.find('[data-testid="tab-livedb-data"]').trigger('click');
    expect(wrapper.find('[data-testid="livedb-data-pane"]').exists()).toBe(true);
    await wrapper.find('[data-testid="btn-livedb-compare-tables"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.compareLiveDbTables).toHaveBeenCalledWith(
      expect.objectContaining({ database: 'app_prod' }),
      expect.objectContaining({ database: 'app_stage' }),
      'public.orders',
      'public.orders',
      null,
    );
    const emitted = wrapper.emitted('apply-table-result')?.[0]?.[0] as {
      result: TableCompareResult;
      leftTable: string;
      rightTable: string;
    };
    expect(emitted.result.stats.diffRows).toBe(1);
    expect(emitted.leftTable).toBe('public.orders');
    expect(emitted.rightTable).toBe('public.orders');
  });
});

// ---------------------------------------------------------------------------
// 47. VideoComparePane.vue & PictureCompareView.vue (v1.13.0)
// ---------------------------------------------------------------------------
describe('VideoComparePane.vue & PictureCompareView.vue (v1.13.0)', () => {
  it('VideoComparePane supports Play/Pause, step prev/next frame, metadata table, and Compare Current Frame', async () => {
    let drawCallIdx = 0;
    const stubGetContext = vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockImplementation(((contextId: string) => {
      if (contextId !== '2d') return null;
      return {
        drawImage: vi.fn(),
        getImageData: (_x: number, _y: number, w: number, h: number) => {
          const data = new Uint8ClampedArray(w * h * 4);
          const isRight = drawCallIdx++ % 2 === 1;
          for (let i = 0; i < w * h; i++) {
            data[i * 4] = isRight && i === 0 ? 240 : 40;
            data[i * 4 + 1] = 80;
            data[i * 4 + 2] = 120;
            data[i * 4 + 3] = 255;
          }
          return { data, width: w, height: h } as ImageData;
        },
        createImageData: (w: number, h: number) => ({
          data: new Uint8ClampedArray(w * h * 4),
          width: w,
          height: h,
        }),
        putImageData: vi.fn(),
      } as unknown as CanvasRenderingContext2D;
    }) as typeof HTMLCanvasElement.prototype.getContext);

    try {
      const wrapper = trackMount(
        mount(VideoComparePane, {
          props: {
            leftPath: 'blob:http://localhost/clip_a.mp4',
            rightPath: 'blob:http://localhost/clip_b.mp4',
          },
        }),
      );

      const leftVid = wrapper.find('[data-testid="video-player-left"]').element as HTMLVideoElement;
      const rightVid = wrapper.find('[data-testid="video-player-right"]').element as HTMLVideoElement;

      const leftPlay = vi.fn().mockResolvedValue(undefined);
      const rightPlay = vi.fn().mockResolvedValue(undefined);
      const leftPause = vi.fn();
      const rightPause = vi.fn();

      Object.defineProperties(leftVid, {
        videoWidth: { configurable: true, value: 4 },
        videoHeight: { configurable: true, value: 4 },
        duration: { configurable: true, value: 10 },
        play: { configurable: true, value: leftPlay },
        pause: { configurable: true, value: leftPause },
      });
      Object.defineProperties(rightVid, {
        videoWidth: { configurable: true, value: 4 },
        videoHeight: { configurable: true, value: 4 },
        duration: { configurable: true, value: 12 },
        play: { configurable: true, value: rightPlay },
        pause: { configurable: true, value: rightPause },
      });

      await wrapper.find('[data-testid="video-player-left"]').trigger('loadedmetadata');
      await wrapper.find('[data-testid="video-player-right"]').trigger('loadedmetadata');
      await flushPromises();

      // Metadata table renders dimensions & differing duration
      const metaTable = wrapper.find('[data-testid="video-meta-table"]');
      expect(metaTable.text()).toContain('4 × 4');
      expect(metaTable.text()).toContain('00:10.000');
      expect(metaTable.text()).toContain('00:12.000');

      // Play / Pause toggle
      const playBtn = wrapper.find('[data-testid="btn-video-play-toggle"]');
      await playBtn.trigger('click');
      await flushPromises();
      expect(leftPlay).toHaveBeenCalledTimes(1);
      expect(rightPlay).toHaveBeenCalledTimes(1);

      await playBtn.trigger('click');
      await flushPromises();
      expect(leftPause).toHaveBeenCalled();
      expect(rightPause).toHaveBeenCalled();

      // Step +1 frame & -1 frame
      await wrapper.find('[data-testid="btn-video-step-next"]').trigger('click');
      expect(wrapper.find('[data-testid="video-current-frame"]').text()).toBe('#1');
      await wrapper.find('[data-testid="btn-video-step-next"]').trigger('click');
      expect(wrapper.find('[data-testid="video-current-frame"]').text()).toBe('#2');
      await wrapper.find('[data-testid="btn-video-step-prev"]').trigger('click');
      expect(wrapper.find('[data-testid="video-current-frame"]').text()).toBe('#1');

      // Compare Current Frame -> renders diff overlay canvas + mismatch / SSIM / PSNR badges
      await wrapper.find('[data-testid="btn-video-diff-frame"]').trigger('click');
      await flushPromises();
      expect(wrapper.find('[data-testid="video-frame-diff-panel"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="video-diff-canvas"]').exists()).toBe(true);
      expect(wrapper.find('[data-testid="video-diff-mismatch-badge"]').text()).toContain('6.25%');
      expect(wrapper.find('[data-testid="video-diff-ssim-badge"]').text()).toContain('SSIM:');
      expect(wrapper.find('[data-testid="video-diff-psnr-badge"]').text()).toContain('PSNR:');
    } finally {
      stubGetContext.mockRestore();
    }
  });

  it('PictureCompareView switches Color-Blindness filter selector and toggles Video Compare pane', async () => {
    const tinyPng = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
    ipcMocks.compareImagesEx.mockResolvedValue({
      left: { path: '/img/a.png', width: 64, height: 64, format: 'PNG', colorType: 'Rgba8', fileSize: 512, sha256: 'a', dataUrl: tinyPng },
      right: { path: '/img/b.png', width: 64, height: 64, format: 'PNG', colorType: 'Rgba8', fileSize: 512, sha256: 'b', dataUrl: tinyPng },
      diffDataUrl: tinyPng,
      stats: { totalPixels: 4096, mismatchedPixels: 0, mismatchPercent: 0, maxChannelDelta: 0, identical: true, sameDimensions: true, diffBbox: null },
    } as ImageCompareResult);
    ipcMocks.compareImageMetadata.mockResolvedValue({
      left: { path: '/img/a.png', format: 'PNG', width: 64, height: 64, colorType: 'Rgba8', bitsPerPixel: 32, hasAlpha: true, fileSize: 512, sha256: 'a', exif: [] },
      right: { path: '/img/b.png', format: 'PNG', width: 64, height: 64, colorType: 'Rgba8', bitsPerPixel: 32, hasAlpha: true, fileSize: 512, sha256: 'b', exif: [] },
      rows: [],
      differingRows: 0,
    } as ImageMetadataCompare);

    const wrapper = trackMount(
      mount(PictureCompareView, {
        props: {
          leftPath: '/img/a.png',
          rightPath: '/img/b.png',
        },
      }),
    );
    await flushPromises();

    // Hidden inline SVG color-blindness filter definitions exist
    expect(wrapper.find('#cd-cb-protanopia').exists()).toBe(true);
    expect(wrapper.find('#cd-cb-deuteranopia').exists()).toBe(true);
    expect(wrapper.find('#cd-cb-tritanopia').exists()).toBe(true);
    expect(wrapper.find('#cd-cb-achromatopsia').exists()).toBe(true);

    const cbSelect = wrapper.find('[data-testid="select-pic-colorblind"]');
    expect(cbSelect.exists()).toBe(true);
    await cbSelect.setValue('deuteranopia');
    await flushPromises();

    expect(wrapper.find('[data-testid="pic-colorblind-badge"]').exists()).toBe(true);
    const stageImg = wrapper.find('img.stage-img');
    expect(stageImg.attributes('style')).toContain('url(#cd-cb-deuteranopia)');

    await cbSelect.setValue('none');
    await flushPromises();
    expect(wrapper.find('[data-testid="pic-colorblind-badge"]').exists()).toBe(false);

    // Toggle Video Compare pane cleanly
    const videoBtn = wrapper.find('[data-testid="btn-pic-video-compare"]');
    await videoBtn.trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="video-compare-pane"]').exists()).toBe(true);
    expect(cbSelect.attributes('disabled')).toBeDefined();
  });
});

// ---------------------------------------------------------------------------
// 48. HexCompareView.vue & HexAnalysisDrawer.vue (v1.13.0)
// ---------------------------------------------------------------------------
describe('HexCompareView.vue & HexAnalysisDrawer.vue (v1.13.0)', () => {
  it('HexCompareView shifts Left/Right byte offsets independently and searches Wildcard Hex & Regex ASCII patterns', async () => {
    const scanSummary: HexScanSummary = {
      leftSize: 64,
      rightSize: 64,
      maxSize: 64,
      diffBytes: 4,
      diffRanges: [{ startOffset: 0, length: 4 }],
      truncatedRanges: false,
    };
    const pageRes: HexPageResult = {
      offset: 0,
      pageSize: 64,
      leftSize: 64,
      rightSize: 64,
      leftBytes: Array.from({ length: 64 }, (_, i) => i),
      rightBytes: Array.from({ length: 64 }, (_, i) => i),
    };
    const dualSlice: HexDualSlice = {
      leftOffset: 4,
      rightOffset: 8,
      leftSize: 64,
      rightSize: 64,
      leftBytes: Array.from({ length: 60 }, (_, i) => i + 4),
      rightBytes: Array.from({ length: 56 }, (_, i) => i + 8),
    };
    const wildcardRes: HexPatternSearchResult = {
      totalMatches: 2,
      truncated: false,
      scannedBytes: 64,
      matches: [
        { offset: 16, matchedHex: '48 8B C3 40', previewAscii: 'H..@' },
        { offset: 32, matchedHex: '48 8B FF 4F', previewAscii: 'H..O' },
      ],
    };
    const regexRes: HexPatternSearchResult = {
      totalMatches: 1,
      truncated: false,
      scannedBytes: 64,
      matches: [{ offset: 24, matchedHex: '48 54 54 50 2F 31 2E 31', previewAscii: 'HTTP/1.1' }],
    };

    ipcMocks.scanHexDiff.mockResolvedValue(scanSummary);
    ipcMocks.readHexPage.mockResolvedValue(pageRes);
    ipcMocks.readHexDualSlice.mockResolvedValue(dualSlice);
    ipcMocks.findHexWildcardPattern.mockResolvedValue(wildcardRes);
    ipcMocks.findHexRegexAscii.mockResolvedValue(regexRes);

    const wrapper = trackMount(
      mount(HexCompareView, {
        props: {
          leftPath: '/hex/pkt_a.bin',
          rightPath: '/hex/pkt_b.bin',
        },
      }),
    );
    await flushPromises();

    // Left / Right manual byte offset shift -> calls readHexDualSlice with shifted offsets
    const leftShift = wrapper.find('[data-testid="input-hex-left-shift"]');
    const rightShift = wrapper.find('[data-testid="input-hex-right-shift"]');
    await leftShift.setValue('4');
    await rightShift.setValue('8');
    await rightShift.trigger('keydown', { key: 'Enter' });
    await flushPromises();

    expect(ipcMocks.readHexDualSlice).toHaveBeenLastCalledWith(
      '/hex/pkt_a.bin',
      4,
      expect.any(Number),
      '/hex/pkt_b.bin',
      8,
      expect.any(Number),
    );

    const resetBtn = wrapper.find('[data-testid="btn-hex-reset-shift"]');
    expect(resetBtn.attributes('disabled')).toBeUndefined();
    await resetBtn.trigger('click');
    await flushPromises();
    expect((leftShift.element as HTMLInputElement).value).toBe('0');
    expect((rightShift.element as HTMLInputElement).value).toBe('0');

    // Wildcard Hex search mode
    const modeSel = wrapper.find('[data-testid="select-hex-find-mode"]');
    await modeSel.setValue('wildcard');
    const findInput = wrapper.find('input[placeholder="48 8B ?? 4?"]');
    await findInput.setValue('48 8B ?? 4?');
    await wrapper.find('[data-testid="btn-hex-find"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.findHexWildcardPattern).toHaveBeenCalledWith('/hex/pkt_a.bin', '48 8B ?? 4?', 0, 200);
    expect(wrapper.find('[data-testid="hex-pattern-matches-bar"]').exists()).toBe(true);
    expect(wrapper.findAll('[data-testid="hex-pattern-match-chip"]')).toHaveLength(2);

    // Regex ASCII search mode + Aa case-sensitivity toggle
    await modeSel.setValue('regexAscii');
    const regexCaseBtn = wrapper.find('[data-testid="btn-hex-regex-case"]');
    expect(regexCaseBtn.exists()).toBe(true);
    await regexCaseBtn.trigger('click');
    const regexInput = wrapper.find('input[placeholder*="HTTP/"]');
    await regexInput.setValue('HTTP/[0-9]\\.[0-9]');
    await wrapper.find('[data-testid="btn-hex-find"]').trigger('click');
    await flushPromises();

    expect(ipcMocks.findHexRegexAscii).toHaveBeenCalledWith('/hex/pkt_a.bin', 'HTTP/[0-9]\\.[0-9]', false, 0, 200);
    expect(wrapper.findAll('[data-testid="hex-pattern-match-chip"]')).toHaveLength(1);
  });

  it('HexAnalysisDrawer Tab 6 flips bits, decodes f16/FILETIME/GUID/RGB565/IPv4/IPv6/LEB128, and exports code snippets', async () => {
    // 16 crafted bytes decoding cleanly to all extended data types:
    // Bytes 0..1 = 0x00, 0x3C -> LE float16 = 1.0, bitfield lead byte = 0x00
    // Bytes 0..7 -> valid Windows FILETIME & Unix timestamps
    // Bytes 0..15 -> IPv4, IPv6, GUID, RGB565, RGBA8888, ULEB128, SLEB128
    const sample16 = [
      0x00, 0x3c, 0x80, 0x65, 0x10, 0x20, 0x30, 0x01,
      0x20, 0x01, 0x0d, 0xb8, 0x00, 0x00, 0x00, 0x01,
    ];
    ipcMocks.computeHexChecksums.mockResolvedValue({
      path: '/bin/a.bin',
      startOffset: 0,
      byteLen: 16,
      crc32: '01020304',
      md5: 'a'.repeat(32),
      sha1: 'b'.repeat(40),
      sha256: 'c'.repeat(64),
    });

    const wrapper = trackMount(
      mount(HexAnalysisDrawer, {
        props: {
          leftPath: '/bin/a.bin',
          rightPath: '/bin/b.bin',
          selectionOffset: 16,
          selectionLength: 4,
          selectionSide: 'left',
          activeBytes: sample16,
          selectionBytes: sample16.slice(0, 4),
          littleEndian: true,
        },
      }),
    );
    await flushPromises();

    // Open Tab 6 Extended Inspector
    await wrapper.find('[data-testid="tab-hex-ext-inspector"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="had-panel-ext-inspector"]').exists()).toBe(true);

    // Decoded extended inspector fields
    expect(wrapper.find('[data-testid="hex-ext-field-float16"]').text()).toContain('1');
    expect(wrapper.find('[data-testid="hex-ext-field-rgb565"]').text()).toContain('#');
    expect(wrapper.find('[data-testid="hex-ext-field-rgba8888"]').text()).toContain('#003C8065');
    expect(wrapper.find('[data-testid="hex-ext-field-ipv4"]').text()).toContain('0.60.128.101');
    expect(wrapper.find('[data-testid="hex-ext-field-ipv6"]').text()).toContain(':');
    expect(wrapper.find('[data-testid="hex-ext-field-guid"]').text()).toMatch(/[0-9a-f-]{36}/i);
    expect(wrapper.find('[data-testid="hex-ext-field-filetime"]').text()).toContain('UTC');
    expect(wrapper.find('[data-testid="hex-ext-field-uleb128"]').text()).toContain('0');
    expect(wrapper.find('[data-testid="hex-ext-field-sleb128"]').text()).toContain('0');

    // Click bit-flip switch b7 (0x00 -> 0x80) and verify patch-byte emit
    await wrapper.find('[data-testid="btn-hex-bit-7"]').trigger('click');
    expect(wrapper.emitted('patch-byte')?.[0]).toEqual(['left', 16, 0x80]);

    // Endian toggle emits update:little-endian
    await wrapper.find('[data-testid="btn-hex-ext-endian"]').trigger('click');
    expect(wrapper.emitted('update:little-endian')?.[0]).toEqual([false]);

    // Code Snippet export across formats + variable name + copy
    await wrapper.find('[data-testid="input-hex-code-varname"]').setValue('pkt_hdr');
    expect(wrapper.find('[data-testid="hex-code-snippet-preview"]').text()).toContain('pkt_hdr');
    expect(wrapper.find('[data-testid="hex-code-snippet-preview"]').text()).toContain('0x00');

    await wrapper.find('[data-testid="select-hex-code-format"]').setValue('rust_slice');
    expect(wrapper.find('[data-testid="hex-code-snippet-preview"]').text()).toContain('let pkt_hdr: &[u8]');

    await wrapper.find('[data-testid="select-hex-code-format"]').setValue('python_bytes');
    expect(wrapper.find('[data-testid="hex-code-snippet-preview"]').text()).toContain('b"\\x00\\x3c\\x80\\x65"');

    await wrapper.find('[data-testid="select-hex-code-format"]').setValue('hexdump');
    expect(wrapper.find('[data-testid="hex-code-snippet-preview"]').text()).toContain('00 3C 80 65');

    await wrapper.find('[data-testid="select-hex-code-format"]').setValue('base64');
    expect(wrapper.find('[data-testid="hex-code-snippet-preview"]').text().trim()).toBe('ADyAZQ==');

    await wrapper.find('[data-testid="btn-hex-copy-code-snippet"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenCalledWith('ADyAZQ==');
  });
});

// ---------------------------------------------------------------------------
// 49. GitBisectTagModal.vue & GitPatchPreviewModal.vue (v1.13.0)
// ---------------------------------------------------------------------------
describe('GitBisectTagModal.vue & GitPatchPreviewModal.vue (v1.13.0)', () => {
  it('GitBisectTagModal exercises Bisect, Tags (create/push/delete), and Format-Patch/AM tabs', async () => {
    const idleStatus: GitBisectStatus = {
      active: false,
      currentHash: null,
      currentSubject: null,
      badRef: null,
      goodRefs: [],
      remainingSteps: null,
      culpritHash: null,
      logSummary: '',
    };
    const activeStatus: GitBisectStatus = {
      active: true,
      currentHash: 'abcdef1234567890',
      currentSubject: 'refactor: parser pipeline',
      badRef: 'HEAD',
      goodRefs: ['v1.12.0'],
      remainingSteps: 2,
      culpritHash: null,
      logSummary: 'Bisecting: 3 revisions left to test',
    };
    const culpritStatus: GitBisectStatus = {
      ...activeStatus,
      remainingSteps: 0,
      culpritHash: 'deadbeef1234567890abcdef1234567890abcdef',
      logSummary: 'deadbeef1234567890 is the first bad commit',
    };
    const tagList: GitTagInfo[] = [
      { name: 'v1.12.0', hash: '1122334455667788', isAnnotated: true, date: '2026-12-28', message: 'Release v1.12.0' },
      { name: 'beta-1', hash: '9988776655443322', isAnnotated: false, date: '2026-12-29', message: '' },
    ];
    const okAction: GitActionResult = { ok: true, summary: 'Done', stdout: 'ok', stderr: '', hasConflicts: false };

    ipcMocks.gitBisectStatus.mockResolvedValueOnce(idleStatus).mockResolvedValueOnce(idleStatus);
    ipcMocks.gitBisectStart.mockResolvedValue(activeStatus);
    ipcMocks.gitBisectMark.mockResolvedValue(culpritStatus);
    ipcMocks.gitBisectReset.mockResolvedValue(okAction);
    ipcMocks.gitListTags.mockResolvedValue(tagList);
    ipcMocks.gitCreateTag.mockResolvedValue(okAction);
    ipcMocks.gitPushTag.mockResolvedValue(okAction);
    ipcMocks.gitDeleteTag.mockResolvedValue(okAction);
    ipcMocks.gitFormatPatch.mockResolvedValue(['/patches/0001-feat-a.patch', '/patches/0002-fix-b.patch']);
    ipcMocks.gitAmPatch.mockResolvedValue(okAction);
    ipcMocks.gitAmAbort.mockResolvedValue(okAction);

    const wrapper = trackMount(
      mount(GitBisectTagModal, {
        props: {
          repoPath: '/repos/demo',
          currentBranch: 'main',
          remoteBranches: ['origin/main'],
        },
      }),
    );
    await flushPromises();

    // Tab 1: Bisect start -> mark bad (culprit found) -> reset
    expect(ipcMocks.gitBisectStatus).toHaveBeenCalledWith('/repos/demo');
    await wrapper.find('[data-testid="input-git-bisect-good"]').setValue('v1.12.0');
    await wrapper.find('[data-testid="btn-git-bisect-start"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitBisectStart).toHaveBeenCalledWith('/repos/demo', 'HEAD', 'v1.12.0');
    expect(wrapper.find('[data-testid="git-bisect-remaining-steps"]').text()).toContain('2');

    await wrapper.find('[data-testid="btn-git-bisect-bad"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitBisectMark).toHaveBeenCalledWith('/repos/demo', 'bad');
    expect(wrapper.find('[data-testid="git-bisect-culprit-banner"]').text()).toContain('deadbeef1234');

    await wrapper.find('[data-testid="btn-git-bisect-reset"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitBisectReset).toHaveBeenCalledWith('/repos/demo');

    // Tab 2: Tags -> list, create, push, confirmed delete
    await wrapper.find('[data-testid="tab-git-tags"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitListTags).toHaveBeenCalledWith('/repos/demo', 200);
    expect(wrapper.find('[data-testid="git-tags-table"]').text()).toContain('v1.12.0');

    await wrapper.find('[data-testid="input-git-tag-name"]').setValue('v1.13.0');
    await wrapper.find('[data-testid="input-git-tag-target"]').setValue('HEAD');
    await wrapper.find('[data-testid="input-git-tag-message"]').setValue('Release v1.13.0');
    await wrapper.find('[data-testid="btn-git-tag-create"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitCreateTag).toHaveBeenCalledWith('/repos/demo', 'v1.13.0', 'HEAD', 'Release v1.13.0');

    await wrapper.findAll('[data-testid="btn-git-tag-push"]')[0].trigger('click');
    await flushPromises();
    expect(ipcMocks.gitPushTag).toHaveBeenCalledWith('/repos/demo', 'origin', 'v1.12.0');

    await wrapper.findAll('[data-testid="btn-git-tag-delete"]')[0].trigger('click');
    expect(activeAppDialog.value).not.toBeNull();
    resolveActiveAppDialog(true);
    await flushPromises();
    expect(ipcMocks.gitDeleteTag).toHaveBeenCalledWith('/repos/demo', 'v1.12.0');

    // Tab 3: Format-Patch & AM
    await wrapper.find('[data-testid="tab-git-patches"]').trigger('click');
    await wrapper.find('[data-testid="input-git-format-patch-range"]').setValue('HEAD~2..HEAD');
    await wrapper.find('[data-testid="input-git-format-patch-dir"]').setValue('/patches');
    await wrapper.find('[data-testid="btn-git-format-patch-run"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitFormatPatch).toHaveBeenCalledWith('/repos/demo', 'HEAD~2..HEAD', '/patches');
    expect(wrapper.find('[data-testid="git-format-patch-files"]').text()).toContain('0001-feat-a.patch');

    await wrapper.find('[data-testid="input-git-am-path"]').setValue('/patches/0001-feat-a.patch');
    await wrapper.find('[data-testid="btn-git-am-apply"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitAmPatch).toHaveBeenCalledWith('/repos/demo', '/patches/0001-feat-a.patch');

    await wrapper.find('[data-testid="btn-git-am-abort"]').trigger('click');
    await flushPromises();
    expect(ipcMocks.gitAmAbort).toHaveBeenCalledWith('/repos/demo');
  });

  it('GitPatchPreviewModal switches multi-file hunks, copies patch, exports .patch, and emits close', async () => {
    const samplePatch = [
      'diff --git a/src/alpha.ts b/src/alpha.ts',
      '--- a/src/alpha.ts',
      '+++ b/src/alpha.ts',
      '@@ -1,2 +1,2 @@',
      '-export const a = 1;',
      '+export const a = 2;',
      'diff --git a/src/beta.ts b/src/beta.ts',
      '--- a/src/beta.ts',
      '+++ b/src/beta.ts',
      '@@ -1,1 +1,2 @@',
      ' export const b = 1;',
      '+export const c = 3;',
      '',
    ].join('\n');
    ipcMocks.saveExportReport.mockResolvedValue('/out/review-diff.patch');

    const wrapper = trackMount(
      mount(GitPatchPreviewModal, {
        props: {
          title: 'PR #128 Review Diff',
          patchText: samplePatch,
        },
      }),
    );

    expect(wrapper.find('[data-testid="git-external-patch-modal"]').exists()).toBe(true);
    const fileBtns = wrapper.findAll('.git-patch-file-btn');
    expect(fileBtns).toHaveLength(2);
    expect(wrapper.find('.git-patch-content').text()).toContain('export const a = 2;');

    await fileBtns[1].trigger('click');
    expect(wrapper.find('.git-patch-content').text()).toContain('export const c = 3;');

    const footerBtns = wrapper.findAll('.modal-footer button');
    await footerBtns[0].trigger('click');
    await flushPromises();
    expect(ipcMocks.writeClipboardText).toHaveBeenCalledWith(samplePatch);

    await footerBtns[1].trigger('click');
    await flushPromises();
    expect(ipcMocks.saveExportReport).toHaveBeenCalledWith('review-diff.patch', samplePatch, 'Unified Patch', ['patch', 'diff']);

    await footerBtns[2].trigger('click');
    expect(wrapper.emitted('close')).toHaveLength(1);
  });
});

// ---------------------------------------------------------------------------
// 50. App.vue (v1.13.0 Compare Two Open Tabs & Expanded Ctrl+K Command Palette)
// ---------------------------------------------------------------------------
describe('App.vue (v1.13.0 Compare Two Open Tabs & Command Palette)', () => {
  it('opens Compare Two Open Tabs modal, swaps Tab A/B, launches fresh comparison tab, and filters expanded Ctrl+K palette', async () => {
    ipcMocks.loadSessionStore.mockResolvedValue({
      sessions: [],
      recents: [],
      workspaces: [],
      folderFilterPresets: [],
      preferences: {
        locale: 'en',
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
        autoRefresh: false,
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
    } as unknown as SessionStoreData);
    ipcMocks.getLicenseStatus.mockResolvedValue({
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
    } as LicenseStatusDto);

    const wrapper = trackMount(mount(App));
    await flushPromises();

    // Open two non-home tabs (Text Compare & Text Edit) so Compare Two Tabs appears
    await wrapper.findAll('.session-grid .session-card')[3].trigger('click');
    await flushPromises();
    await wrapper.find('.wb-brand').trigger('click');
    await flushPromises();
    await wrapper.findAll('.session-grid .session-card')[4].trigger('click');
    await flushPromises();

    const compareTabsBtn = wrapper.find('[data-testid="btn-compare-two-tabs"]');
    expect(compareTabsBtn.exists()).toBe(true);
    await compareTabsBtn.trigger('click');
    await flushPromises();

    const modal = wrapper.find('[data-testid="compare-two-tabs-modal"]');
    expect(modal.exists()).toBe(true);
    expect(modal.find('[data-testid="compare-tabs-target-kind"]').text()).toContain('Text Compare');

    const selA = modal.find('[data-testid="select-compare-tab-a"]');
    const selB = modal.find('[data-testid="select-compare-tab-b"]');
    const initA = (selA.element as HTMLSelectElement).value;
    const initB = (selB.element as HTMLSelectElement).value;
    expect(initA).not.toBe(initB);

    await modal.find('[data-testid="btn-compare-tabs-swap"]').trigger('click');
    expect((selA.element as HTMLSelectElement).value).toBe(initB);
    expect((selB.element as HTMLSelectElement).value).toBe(initA);

    const tabsBefore = wrapper.findAll('.wb-tab').length;
    await modal.find('[data-testid="btn-compare-tabs-confirm"]').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="compare-two-tabs-modal"]').exists()).toBe(false);
    expect(wrapper.findAll('.wb-tab').length).toBe(tabsBefore + 1);

    // Open expanded Ctrl+K Command Palette and verify v1.11-v1.13 power actions
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', ctrlKey: true, bubbles: true }));
    await flushPromises();
    const palette = wrapper.find('[data-testid="command-palette-modal"]');
    expect(palette.exists()).toBe(true);
    const allCmdIds = palette
      .findAll('.cmd-item')
      .map((el) => el.attributes('data-cmd-id'))
      .filter(Boolean);
    expect(allCmdIds).toContain('action:compareTwoTabs');
    expect(allCmdIds).toContain('action:toggleSplitWorkbench');
    expect(allCmdIds).toContain('action:detachActiveTab');
    expect(allCmdIds).toContain('new:tableCompare');
    expect(allCmdIds).toContain('new:pictureCompare');
    expect(allCmdIds).toContain('new:hexCompare');
    expect(allCmdIds).toContain('new:registryCompare');
    expect(allCmdIds).toContain('new:patchApply');

    // Fuzzy-filter palette to "Parquet" and verify tableCompare surfaces first
    await palette.find('[data-testid="input-command-palette"]').setValue('Parquet');
    await flushPromises();
    expect(palette.find('.cmd-item').attributes('data-cmd-id')).toBe('new:tableCompare');

    // Fuzzy-filter palette to "Compare Two" and launch modal from palette
    await palette.find('[data-testid="input-command-palette"]').setValue('Compare Two');
    await flushPromises();
    expect(palette.find('.cmd-item').attributes('data-cmd-id')).toBe('action:compareTwoTabs');
    await palette.find('.cmd-item').trigger('click');
    await flushPromises();
    expect(wrapper.find('[data-testid="compare-two-tabs-modal"]').exists()).toBe(true);
  });
});

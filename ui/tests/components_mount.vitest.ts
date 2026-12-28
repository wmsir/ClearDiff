import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { mount, flushPromises, type VueWrapper } from '@vue/test-utils';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  BinaryStructureReport,
  DirectoryPatchResult,
  FolderMergeExecutionResult,
  FolderMergePlan,
  GitCommitResult,
  GitCompareResult,
  GitRepoInfo,
  GitStatusEntry,
  HexAlignedScan,
  HexDualSlice,
  HexEditResult,
  HexPageResult,
  HexScanSummary,
  ImageCompareResult,
  ImageMetadataCompare,
  PatchApplyResult,
  SessionStoreData,
  SheetDiffSummary,
  SyncExecutionReport,
  SyncPlan,
  TableCompareResult,
  TableEditResult,
  TextDiffResult,
  TextFileDocument,
  ThreeWayMergeResult,
  UnifiedPatch,
} from '../src/api/types';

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
}));

vi.mock('../src/api/ipc', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../src/api/ipc')>();
  return {
    ...actual,
    ...ipcMocks,
  };
});

import PictureCompareView from '../src/components/PictureCompareView.vue';
import HexCompareView from '../src/components/HexCompareView.vue';
import TableCompareView from '../src/components/TableCompareView.vue';
import TextCompareView from '../src/components/TextCompareView.vue';
import TextMergeView from '../src/components/TextMergeView.vue';
import PatchApplyView from '../src/components/PatchApplyView.vue';
import FolderSyncView from '../src/components/FolderSyncView.vue';
import FolderMergeView from '../src/components/FolderMergeView.vue';
import GitCompareView from '../src/components/GitCompareView.vue';
import LicenseCheckoutModal from '../src/components/LicenseCheckoutModal.vue';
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
});

afterEach(() => {
  while (mountedWrappers.length > 0) {
    mountedWrappers.pop()?.unmount();
  }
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
});

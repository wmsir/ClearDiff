export type SessionKind =
  | 'folderCompare'
  | 'folderSync'
  | 'textCompare'
  | 'textMerge'
  | 'tableCompare'
  | 'hexCompare'
  | 'pictureCompare'
  | 'gitCompare';

export interface SavedSession {
  id: string;
  name: string;
  kind: SessionKind;
  folder: string;
  leftPath: string;
  rightPath: string;
  basePath?: string | null;
  outputPath?: string | null;
  pinned: boolean;
  notes: string;
  updatedAt: string;
  optionsJson?: Record<string, unknown> | null;
}

export interface RecentComparison {
  id: string;
  kind: SessionKind;
  leftPath: string;
  rightPath: string;
  basePath?: string | null;
  openedAt: string;
}

export interface AppPreferences {
  locale: 'zh-CN' | 'en-US';
  theme: 'dark' | 'light' | 'eyecare';
  fontSize: number;
  tabSize: number;
  showLineNumbers: boolean;
  showWhitespace: boolean;
  wordWrap: boolean;
  confirmBeforeDelete: boolean;
  timestampToleranceSecs: number;
}

export interface SessionStoreData {
  sessions: SavedSession[];
  recents: RecentComparison[];
  preferences: AppPreferences;
}

export interface AppInfoDto {
  version: string;
  platform: string;
  arch: string;
  workspaceDir: string;
}

export interface CliLaunchArgs {
  kind: SessionKind;
  leftPath: string;
  rightPath: string;
  basePath?: string | null;
  outputPath?: string | null;
}

export interface DemoPathsDto {
  folderLeft: string;
  folderRight: string;
  textLeft: string;
  textRight: string;
  mergeLeft: string;
  mergeBase: string;
  mergeRight: string;
  mergeOutput: string;
  tableLeft: string;
  tableRight: string;
  hexLeft: string;
  hexRight: string;
  imageLeft: string;
  imageRight: string;
  gitRepo: string;
}

export interface TextFileDocument {
  path: string;
  fileName: string;
  content: string;
  encoding: string;
  hasBom: boolean;
  lineEnding: string;
  byteSize: number;
  lineCount: number;
  language: string;
  isBinary: boolean;
  readOnly: boolean;
  modifiedMs?: number | null;
}

export interface TextFileStats {
  path: string;
  byteSize: number;
  lineCount: number;
  encoding: string;
  hasBom: boolean;
  lineEnding: string;
}

export type WhitespaceRule =
  | 'exact'
  | 'ignoreLeading'
  | 'ignoreTrailing'
  | 'ignoreChanges'
  | 'ignoreAll';

export type DiffAlgorithmKind = 'myers' | 'patience';

export interface TextDiffOptions {
  ignoreCase: boolean;
  whitespace: WhitespaceRule;
  ignoreBlankLines: boolean;
  ignoreLineEndings: boolean;
  ignoreComments: boolean;
  unimportantRegexes: string[];
  algorithm: DiffAlgorithmKind;
  computeInline: boolean;
  wordLevelInline?: boolean;
  ignoreNumbers?: boolean;
}

export type DiffRowKind = 'equal' | 'unimportant' | 'changed' | 'leftOnly' | 'rightOnly';

export interface InlineSpan {
  text: string;
  changed: boolean;
}

export interface AlignedDiffRow {
  rowIndex: number;
  kind: DiffRowKind;
  hunkId?: number | null;
  leftLineNo?: number | null;
  rightLineNo?: number | null;
  leftText?: string | null;
  rightText?: string | null;
  leftSpans?: InlineSpan[] | null;
  rightSpans?: InlineSpan[] | null;
}

export interface DiffHunkSummary {
  id: number;
  startRow: number;
  endRow: number;
  leftStartLine: number;
  leftLineCount: number;
  rightStartLine: number;
  rightLineCount: number;
  kind: DiffRowKind;
}

export interface TextDiffStats {
  totalRows: number;
  sameLines: number;
  unimportantLines: number;
  changedLines: number;
  leftOnlyLines: number;
  rightOnlyLines: number;
  totalHunks: number;
}

export interface TextDiffResult {
  rows: AlignedDiffRow[];
  hunks: DiffHunkSummary[];
  stats: TextDiffStats;
}

export type MergeHunkKind = 'equal' | 'leftChanged' | 'rightChanged' | 'bothSame' | 'conflict';
export type MergeResolution =
  | 'autoMerged'
  | 'unresolved'
  | 'takeLeft'
  | 'takeRight'
  | 'takeBase'
  | 'takeLeftRight'
  | 'takeRightLeft';

export interface MergeHunk {
  id: number;
  kind: MergeHunkKind;
  resolution: MergeResolution;
  baseStart: number;
  leftStart: number;
  rightStart: number;
  baseLines: string[];
  leftLines: string[];
  rightLines: string[];
  mergedLines: string[];
}

export interface ThreeWayMergeResult {
  hunks: MergeHunk[];
  mergedText: string;
  conflictCount: number;
  autoMergedCount: number;
}

export type CompareCriteria = 'timestampSize' | 'binary' | 'crc32' | 'sha256' | 'rulesBased';

export interface FolderCompareOptions {
  criteria: CompareCriteria;
  timestampToleranceSecs: number;
  includeMasks: string[];
  excludeMasks: string[];
  ignoreEmptyDirs: boolean;
  followSymlinks: boolean;
  maxDepth?: number | null;
  textRules: TextDiffOptions;
}

export type FolderDiffStatus =
  | 'same'
  | 'diff'
  | 'leftNewer'
  | 'rightNewer'
  | 'leftOrphan'
  | 'rightOrphan'
  | 'error';

export interface SideFileMeta {
  fullPath: string;
  size: number;
  modifiedMs: number;
  isDir: boolean;
  isArchiveEntry: boolean;
  crc32?: number | null;
}

export interface FolderEntryNode {
  relPath: string;
  name: string;
  parentRel: string;
  depth: number;
  isDir: boolean;
  isArchive: boolean;
  status: FolderDiffStatus;
  left?: SideFileMeta | null;
  right?: SideFileMeta | null;
  detail?: string | null;
}

export interface FolderCompareStats {
  totalItems: number;
  sameFiles: number;
  diffFiles: number;
  leftNewerFiles: number;
  rightNewerFiles: number;
  leftOrphanFiles: number;
  rightOrphanFiles: number;
  totalLeftBytes: number;
  totalRightBytes: number;
  elapsedMs: number;
}

export interface FolderCompareResult {
  leftRoot: string;
  rightRoot: string;
  leftIsArchive: boolean;
  rightIsArchive: boolean;
  entries: FolderEntryNode[];
  stats: FolderCompareStats;
}

export type SyncPreset =
  | 'updateLeftToRight'
  | 'updateRightToLeft'
  | 'mirrorLeftToRight'
  | 'mirrorRightToLeft'
  | 'twoWayUpdate';

export type SyncActionKind =
  | 'copyLeftToRight'
  | 'copyRightToLeft'
  | 'deleteLeft'
  | 'deleteRight'
  | 'conflict'
  | 'skip';

export interface SyncActionItem {
  relPath: string;
  isDir: boolean;
  action: SyncActionKind;
  enabled: boolean;
  size: number;
  reason: string;
}

export interface SyncPlan {
  preset: SyncPreset;
  leftRoot: string;
  rightRoot: string;
  items: SyncActionItem[];
  copyToRightCount: number;
  copyToLeftCount: number;
  deleteLeftCount: number;
  deleteRightCount: number;
  conflictCount: number;
  totalTransferBytes: number;
}

export interface SyncExecutionReport {
  copiedFiles: number;
  deletedItems: number;
  skippedItems: number;
  bytesTransferred: number;
  errors: string[];
}

export interface TableCompareOptions {
  delimiter?: string | null;
  hasHeader: boolean;
  keyColumns: number[];
  ignoreCase: boolean;
  ignoreWhitespace: boolean;
  numericTolerance?: number | null;
  leftSheet?: string | null;
  rightSheet?: string | null;
}

export type TableRowStatus = 'same' | 'diff' | 'leftOnly' | 'rightOnly';

export interface TableCellDiff {
  left?: string | null;
  right?: string | null;
  equal: boolean;
}

export interface TableAlignedRow {
  rowIndex: number;
  leftRowNo?: number | null;
  rightRowNo?: number | null;
  status: TableRowStatus;
  keyLabel?: string | null;
  cells: TableCellDiff[];
}

export interface TableCompareStats {
  totalRows: number;
  sameRows: number;
  diffRows: number;
  leftOnlyRows: number;
  rightOnlyRows: number;
  diffCells: number;
}

export interface TableCompareResult {
  headers: string[];
  leftSheets: string[];
  rightSheets: string[];
  activeLeftSheet?: string | null;
  activeRightSheet?: string | null;
  rows: TableAlignedRow[];
  stats: TableCompareStats;
}

export interface HexDiffRange {
  startOffset: number;
  length: number;
}

export interface HexScanSummary {
  leftSize: number;
  rightSize: number;
  maxSize: number;
  diffBytes: number;
  diffRanges: HexDiffRange[];
  truncatedRanges: boolean;
}

export interface HexPageResult {
  offset: number;
  pageSize: number;
  leftSize: number;
  rightSize: number;
  leftBytes: number[];
  rightBytes: number[];
}

export interface HexBytePatch {
  offset: number;
  value: number;
}

export interface ImageMetaDto {
  path: string;
  width: number;
  height: number;
  format: string;
  colorType: string;
  fileSize: number;
  sha256: string;
  dataUrl: string;
}

export interface ImageDiffStats {
  totalPixels: number;
  mismatchedPixels: number;
  mismatchPercent: number;
  maxChannelDelta: number;
  identical: boolean;
  sameDimensions: boolean;
}

export interface ImageCompareResult {
  left: ImageMetaDto;
  right: ImageMetaDto;
  diffDataUrl: string;
  stats: ImageDiffStats;
}

export interface DuplicateGroup {
  sha256: string;
  size: number;
  paths: string[];
}

export type GitFileStatus = 'added' | 'modified' | 'deleted' | 'renamed' | 'typeChanged';

export interface GitCommitInfo {
  hash: string;
  shortHash: string;
  author: string;
  date: string;
  subject: string;
}

export interface GitStashInfo {
  reference: string;
  branch: string;
  subject: string;
  date: string;
}

export interface GitBlameLine {
  lineNo: number;
  hash: string;
  shortHash: string;
  author: string;
  date: string;
  summary: string;
}

export interface GitConflictStages {
  relPath: string;
  workingPath: string;
  baseContent: string;
  oursContent: string;
  theirsContent: string;
}

export interface GitRepoInfo {
  repoRoot: string;
  currentBranch: string;
  headShortSha: string;
  isDirty: boolean;
  localBranches: string[];
  remoteBranches: string[];
  tags: string[];
  commits: GitCommitInfo[];
  stashes?: GitStashInfo[];
  conflictFiles?: string[];
}

export interface GitChangedFile {
  path: string;
  oldPath?: string | null;
  status: GitFileStatus;
  additions: number;
  deletions: number;
  isBinary: boolean;
}

export interface GitCompareStats {
  totalFiles: number;
  added: number;
  modified: number;
  deleted: number;
  renamed: number;
  typeChanged: number;
  totalAdditions: number;
  totalDeletions: number;
}

export interface GitCompareResult {
  repoRoot: string;
  leftRef: string;
  rightRef: string;
  files: GitChangedFile[];
  commits: GitCommitInfo[];
  stats: GitCompareStats;
}

export interface WorkbenchTab {
  id: string;
  title: string;
  kind: SessionKind | 'home';
  leftPath: string;
  rightPath: string;
  basePath?: string;
  outputPath?: string;
  dirty?: boolean;
  sessionId?: string;
  initialLeftText?: string;
  initialBaseText?: string;
  initialRightText?: string;
  initialLeftLabel?: string;
  initialRightLabel?: string;
}

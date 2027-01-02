export type SessionKind =
  | 'folderCompare'
  | 'folderSync'
  | 'folderMerge'
  | 'textCompare'
  | 'textMerge'
  | 'patchApply'
  | 'tableCompare'
  | 'hexCompare'
  | 'pictureCompare'
  | 'gitCompare'
  | 'registryCompare'
  | 'textEdit';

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

export type AppLocaleCode =
  | 'en'
  | 'zh-CN'
  | 'zh-TW'
  | 'de'
  | 'ja'
  | 'hi'
  | 'fr'
  | 'ru'
  | 'it'
  | 'pt'
  | 'ko'
  | 'es'
  | 'tr'
  | 'id'
  | 'nl'
  | 'ar'
  | 'vi';

export interface DiffColorPalette {
  addedBg?: string | null;
  removedBg?: string | null;
  modifiedBg?: string | null;
  unimportantBg?: string | null;
  conflictBg?: string | null;
}

export interface AlignmentOverridePref {
  leftPattern: string;
  rightPattern: string;
  enabled: boolean;
}

export interface FileFormatConversionRule {
  id: string;
  name: string;
  extensions: string[];
  builtin?: string | null;
  command: string;
  args: string[];
  timeoutSecs: number;
  enabled: boolean;
}

export interface ConvertedFileResult {
  ruleId: string;
  ruleName: string;
  content: string;
  suggestedLanguage: string;
  truncated: boolean;
  elapsedMs: number;
}

export interface AppPreferences {
  locale: 'auto' | AppLocaleCode;
  theme: 'auto' | 'dark' | 'light' | 'eyecare';
  fontSize: number;
  tabSize: number;
  showLineNumbers: boolean;
  showWhitespace: boolean;
  wordWrap: boolean;
  confirmBeforeDelete: boolean;
  timestampToleranceSecs: number;
  editorFontFamily?: string;
  checkUpdates?: boolean;
  updateChannel?: 'stable' | 'beta';
  desktopPrivacyAck?: boolean;
  autoRefresh?: boolean;
  viewDefaults?: Record<string, Record<string, unknown>>;
  skippedUpdateVersion?: string;
  permanentDelete?: boolean;
  enableAuditLog?: boolean;
  maxTextFileMb?: number;
  allowAnonymousTelemetry?: boolean;
  onlineLicenseRevocationCheck?: boolean;
  restoreLastTabs?: boolean;
  reduceMotion?: boolean;
  createBakOnSave?: boolean;
  customKeybindings?: Record<string, string>;
  diffPalette?: DiffColorPalette;
  fileFormatConverters?: FileFormatConversionRule[];
  alignmentOverrides?: AlignmentOverridePref[];
  pdfRendererPath?: string | null;
}

export type LicenseEdition = 'noncommercial' | 'proYearly' | 'proLifetime' | 'team' | 'enterprise';
export type LicenseState = 'noncommercial' | 'active' | 'expired' | 'revoked' | 'invalid';

export interface LargeTextFileMeta {
  path: string;
  fileName: string;
  byteSize: number;
  totalLines: number;
  totalWindows: number;
  linesPerWindow: number;
  encoding: string;
  hasBom: boolean;
  lineEnding: string;
  language: string;
  isBinary: boolean;
  modifiedMs: number | null;
}

export interface LargeTextWindowPair {
  leftMeta: LargeTextFileMeta;
  rightMeta: LargeTextFileMeta;
  windowIndex: number;
  totalWindows: number;
  linesPerWindow: number;
  leftStartLine: number;
  rightStartLine: number;
  resyncDeltaLines?: number;
  leftContent: string;
  rightContent: string;
  hasMoreLeft: boolean;
  hasMoreRight: boolean;
}

export interface LargeTextSearchMatch {
  lineNumber: number;
  windowIndex: number;
  byteOffset: number;
  column: number;
  matchLen: number;
  linePreview: string;
}

export interface LargeTextSearchResult {
  path: string;
  query: string;
  matches: LargeTextSearchMatch[];
  scannedLines: number;
  totalMatchesFound: number;
  truncated: boolean;
  nextStartLine: number | null;
}

export interface LargeTextLineEdit {
  startLine: number;
  endLine: number;
  newLines: string[];
}

export interface LargeTextEditSummary {
  path: string;
  editsApplied: number;
  linesRemoved: number;
  linesInserted: number;
  newByteSize: number;
  newTotalLines: number;
}

export interface LargeTextPatchSummary {
  outputPath: string;
  hunksWritten: number;
  linesAdded: number;
  linesRemoved: number;
  windowsCompared: number;
  differingWindows: number;
  bytesWritten: number;
}

export type RemoteProtocol =
  | 'ftp'
  | 'ftps'
  | 'sftp'
  | 'webdav'
  | 's3'
  | 'oneDrive'
  | 'dropbox'
  | 'googleDrive'
  | 'aliyunDrive'
  | 'baiduNetdisk'
  | 'smb'
  | 'svn';

export interface RemoteProfile {
  id: string;
  name: string;
  protocol: RemoteProtocol;
  host: string;
  port: number;
  username: string;
  basePath: string;
  bucket: string;
  region: string;
  useTls: boolean;
  pathStyle: boolean;
  privateKeyPath: string;
  hostFingerprint?: string;
  hasSecret: boolean;
  driveId?: string;
  apiEndpoint?: string;
  oauthClientId?: string;
  sshProxyJump?: string;
  sshUseAgent?: boolean;
}

export interface RemoteRangeChunk {
  bytes: number[];
  totalSize: number | null;
  eof: boolean;
}

export interface RemoteSecret {
  password: string;
  privateKeyPassphrase: string;
  sessionToken: string;
  accessToken?: string;
  refreshToken?: string;
  tokenExpiresAtMs?: number | null;
  oauthClientId?: string;
  oauthClientSecret?: string;
  oauthTokenEndpoint?: string;
}

export interface CloudOAuthStartRequest {
  provider: RemoteProtocol;
  clientId: string;
  clientSecret?: string | null;
  scopes?: string[];
  timeoutSecs?: number | null;
  authorizeEndpointOverride?: string | null;
  tokenEndpointOverride?: string | null;
  callbackPath?: string | null;
}

export interface CloudOAuthTokenSet {
  accessToken: string;
  refreshToken?: string | null;
  expiresAtMs?: number | null;
  tokenType: string;
  scope?: string | null;
}

export interface RemoteTestResult {
  ok: boolean;
  protocol: RemoteProtocol;
  summary: string;
  sampleEntries: number;
}

export interface RemoteEntry {
  relPath: string;
  isDir: boolean;
  size: number;
  modifiedMs: number;
}

export interface KnownHostEntry {
  hostPattern: string;
  port?: number | null;
  keyType: string;
  fingerprintSha256: string;
  isHashed: boolean;
}

export interface SshConfigHint {
  hostAlias: string;
  hostname?: string | null;
  user?: string | null;
  port?: number | null;
  identityFile?: string | null;
  proxyJump?: string | null;
}

export interface AwsProfileCredentials {
  profile: string;
  accessKeyId: string;
  secretAccessKey: string;
  sessionToken?: string | null;
  region?: string | null;
  endpointUrl?: string | null;
}

export type RemoteSyncDirection =
  | 'leftToRight'
  | 'rightToLeft'
  | 'mirrorLeftToRight'
  | 'bidirectional';

export type RemoteSyncOpKind =
  | 'copyLeftToRight'
  | 'copyRightToLeft'
  | 'deleteRight'
  | 'createDirLeft'
  | 'createDirRight'
  | 'skipCompleted'
  | 'conflict';

export interface RemoteSyncPlanItem {
  relPath: string;
  isDir: boolean;
  op: RemoteSyncOpKind;
  size: number;
  reason: string;
}

export interface RemoteToRemoteSyncResult {
  transferId: string;
  direction: RemoteSyncDirection;
  dryRun: boolean;
  plannedItems: RemoteSyncPlanItem[];
  filesTransferred: number;
  filesSkippedResumed: number;
  filesDeleted: number;
  dirsCreated: number;
  conflicts: number;
  bytesTransferred: number;
  checkpointPath: string | null;
  errors: string[];
}

export interface LicenseStatusDto {
  state: LicenseState;
  edition: LicenseEdition;
  commercial: boolean;
  verifiedBySignature: boolean;
  licenseId: string | null;
  licensee: string | null;
  email: string | null;
  seats: number;
  issuedAt: number;
  expiresAt: number;
  maintenanceUntil: number;
  features: string[];
  orderId: string | null;
  notes: string | null;
  source: string;
  sourcePath: string | null;
  error: string | null;
}

export interface EffectivePolicyDto {
  active: boolean;
  sourcePath: string | null;
  organizationName: string | null;
  disableUpdateChecks: boolean;
  disablePermanentDelete: boolean;
  requireCommercialLicense: boolean;
  enableAuditLog: boolean;
  auditLogPath: string | null;
  maxTextFileMb: number | null;
  updateEndpointUrl: string | null;
  floatingLicenseUrl?: string | null;
  enforceOnlineSeatCheck?: boolean;
  crlCheckIntervalHours?: number | null;
  disableCloudDrives?: boolean;
  disableOcr?: boolean;
  lockedFields: string[];
}

export interface AuditLogEntry {
  seq: number;
  timestamp: string;
  osUser: string;
  action: string;
  outcome: string;
  targets: string[];
  detail: string;
  prevHash: string;
  entryHash: string;
}

export interface AuditVerifyReport {
  path: string;
  totalEntries: number;
  intact: boolean;
  brokenAtSeq: number | null;
}

export interface ExternalImportSummaryDto {
  sourceFormat: string;
  importedSessions: number;
  importedPresets: number;
  warnings: string[];
  store: SessionStoreData;
}

export interface IdeIntegrationSnippetDto {
  id: string;
  toolName: string;
  diffCommand: string;
  mergeCommand: string;
  notesZh: string;
  notesEn: string;
}

export interface FolderFilterPreset {
  name: string;
  includeMasks: string[];
  excludeMasks: string[];
  updatedAt: string;
}

export interface WorkspaceTabSpec {
  kind: SessionKind;
  title: string;
  leftPath: string;
  rightPath: string;
  basePath?: string | null;
  outputPath?: string | null;
}

export interface SavedWorkspace {
  id: string;
  name: string;
  tabs: WorkspaceTabSpec[];
  updatedAt: string;
}

export interface SessionStoreData {
  sessions: SavedSession[];
  recents: RecentComparison[];
  preferences: AppPreferences;
  folderFilterPresets?: FolderFilterPreset[];
  workspaces?: SavedWorkspace[];
}

export interface AppInfoDto {
  version: string;
  platform: string;
  arch: string;
  workspaceDir: string;
  portable?: boolean;
  distributionChannel?: 'direct' | 'macAppStore' | 'harmonyos' | 'web';
}

export interface ShellMenuStatus {
  supported: boolean;
  registered: boolean;
  platform: string;
  detail: string;
  savedLeftPath?: string | null;
}

export interface CliLaunchArgs {
  kind: SessionKind;
  leftPath: string;
  rightPath: string;
  basePath?: string | null;
  outputPath?: string | null;
}

export interface LicenseImportIntent {
  path: string;
  valid: boolean;
  state: string;
  edition?: string | null;
  licensee?: string | null;
  seats: number;
  error?: string | null;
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

export interface TextReadOptions {
  encodingOverride?: string | null;
  pdfPassword?: string | null;
  archivePassword?: string | null;
  includeCommentsAndHeaders?: boolean;
  includeFormatting?: boolean;
  includeMediaManifest?: boolean;
  enableOcrFallback?: boolean;
  ocrLanguage?: string | null;
  ocrBinaryPath?: string | null;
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
  /** `docx` / `pdf` / `pptx` / `odt` / `odp` / `rtf` or converter rule id when extracted. */
  sourceFormat?: string;
  extractionNote?: string;
  /** Present when the file was converted via a built-in or external file format converter (B10). */
  convertedByRule?: string | null;
}

export type TextFileDto = TextFileDocument;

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

export type DiffAlgorithmKind = 'myers' | 'patience' | 'histogram';

export interface ReplacementRule {
  leftPattern: string;
  rightPattern: string;
  isRegex?: boolean;
  caseSensitive?: boolean;
}

export interface DelimitedIgnoreRule {
  start: string;
  end: string;
  caseInsensitive?: boolean;
  multiline?: boolean;
}

export interface TextDiffOptions {
  ignoreCase: boolean;
  whitespace: WhitespaceRule;
  ignoreBlankLines: boolean;
  ignoreLineEndings: boolean;
  ignoreComments: boolean;
  unimportantRegexes: string[];
  replacements?: ReplacementRule[];
  algorithm: DiffAlgorithmKind;
  computeInline: boolean;
  wordLevelInline?: boolean;
  ignoreNumbers?: boolean;
  detectMoved?: boolean;
  movedMinLines?: number;
  ignoreColumns?: [number, number][];
  ignoreDelimited?: DelimitedIgnoreRule[];
  ignoredLeftLines?: number[];
  ignoredRightLines?: number[];
  ignoreStrings?: boolean;
  ignoreKeywords?: boolean;
  ignoreIdentifiers?: boolean;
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
  leftMovedId?: number | null;
  rightMovedId?: number | null;
  manuallyIgnored?: boolean;
}

export interface LineDetailChar {
  ch: string | null;
  codepoint: number | null;
  utf8Hex: string;
  changed: boolean;
  invisibleTag: string | null;
}

export interface LineDetailByte {
  byte: number | null;
  hex: string;
  ascii: string;
  changed: boolean;
}

export interface LineDetailAlignment {
  leftChars: LineDetailChar[];
  rightChars: LineDetailChar[];
  leftHexBytes: LineDetailByte[];
  rightHexBytes: LineDetailByte[];
  invisibleWarnings: string[];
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
  movedId?: number | null;
}

export interface MovedBlock {
  id: number;
  leftStartLine: number;
  rightStartLine: number;
  lineCount: number;
  leftStartRow: number;
  leftEndRow: number;
  rightStartRow: number;
  rightEndRow: number;
}

export interface TextDiffStats {
  totalRows: number;
  sameLines: number;
  unimportantLines: number;
  changedLines: number;
  leftOnlyLines: number;
  rightOnlyLines: number;
  totalHunks: number;
  movedLines?: number;
}

export interface TextDiffResult {
  rows: AlignedDiffRow[];
  hunks: DiffHunkSummary[];
  stats: TextDiffStats;
  movedBlocks?: MovedBlock[];
  approximate?: boolean;
}

export type PatchLineKind = 'context' | 'add' | 'remove';

export interface PatchLine {
  kind: PatchLineKind;
  text: string;
  noNewline: boolean;
}

export interface PatchHunk {
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  section: string;
  lines: PatchLine[];
}

export interface FilePatch {
  oldPath: string;
  newPath: string;
  isNewFile: boolean;
  isDeletedFile: boolean;
  header: string[];
  hunks: PatchHunk[];
}

export interface UnifiedPatch {
  files: FilePatch[];
}

export interface PatchApplyOptions {
  fuzz?: number;
  maxOffset?: number | null;
  ignoreWhitespace?: boolean;
  reverse?: boolean;
}

export interface AppliedHunk {
  index: number;
  oldStart: number;
  appliedAt: number;
  offset: number;
  fuzz: number;
  outputStart: number;
  outputCount: number;
}

export type RejectedHunkReason = 'contextMismatch' | 'alreadyApplied' | 'outOfRange';

export interface RejectedHunk {
  index: number;
  oldStart: number;
  reason: RejectedHunkReason;
  message: string;
  hunkText: string;
}

export interface PatchApplyResult {
  output: string;
  appliedHunks: AppliedHunk[];
  rejectedHunks: RejectedHunk[];
  totalHunks: number;
  maxOffset: number;
  maxFuzz: number;
  clean: boolean;
  endsWithNewline: boolean;
}

export type DirectoryPatchAction = 'create' | 'modify' | 'delete' | 'rename';

export interface DirectoryPatchFileStatus {
  path: string;
  oldPath?: string | null;
  action: DirectoryPatchAction;
  appliedHunks: number;
  rejectedHunks: number;
  clean: boolean;
  message?: string | null;
}

export interface DirectoryPatchResult {
  rootDir: string;
  dryRun: boolean;
  reverse: boolean;
  clean: boolean;
  applied: boolean;
  rolledBack: boolean;
  filesTotal: number;
  filesSucceeded: number;
  filesFailed: number;
  files: DirectoryPatchFileStatus[];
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
  wordAutoMerged?: boolean;
  regexAutoResolved?: boolean;
}

export interface ThreeWayAlignmentAnchor {
  baseLine?: number | null;
  leftLine?: number | null;
  rightLine?: number | null;
}

export interface MergeOptions {
  ignoreCase: boolean;
  ignoreWhitespace: boolean;
  manualAnchors?: ThreeWayAlignmentAnchor[];
  autoResolveWordLevel?: boolean;
  regexAutoResolveRules?: MergeRegexRule[];
}

export type ThreeWayMergeOptions = MergeOptions;

export interface ThreeWayMergeResult {
  hunks: MergeHunk[];
  mergedText: string;
  conflictCount: number;
  autoMergedCount: number;
}

export type StructuredFormat = 'auto' | 'json' | 'yaml' | 'xml' | 'toml';

export interface StructuredMergeConflict {
  path: string;
  baseValue: string | null;
  leftValue: string | null;
  rightValue: string | null;
  reason: string;
}

export interface StructuredMergeResult {
  format: string;
  mergedText: string;
  autoMergedPaths: number;
  conflictCount: number;
  conflicts: StructuredMergeConflict[];
  usedStructuredEngine: boolean;
}

export type TwoWayMergeHunkKind = 'equal' | 'leftOnly' | 'rightOnly' | 'modified';
export type TwoWayMergeChoice =
  | 'autoEqual'
  | 'unresolved'
  | 'left'
  | 'right'
  | 'bothLeftFirst'
  | 'bothRightFirst'
  | 'neither'
  | 'custom';

export interface TwoWayMergeHunk {
  id: number;
  kind: TwoWayMergeHunkKind;
  choice: TwoWayMergeChoice;
  leftStart: number;
  rightStart: number;
  leftLines: string[];
  rightLines: string[];
  mergedLines: string[];
}

export interface TwoWayMergeResult {
  hunks: TwoWayMergeHunk[];
  mergedText: string;
  equalHunkCount: number;
  diffHunkCount: number;
  unresolvedCount: number;
}

export interface PatchVisualRow {
  kind: DiffRowKind;
  oldLineNo: number | null;
  newLineNo: number | null;
  oldText: string | null;
  newText: string | null;
  oldSpans?: InlineSpan[] | null;
  newSpans?: InlineSpan[] | null;
  oldNoNewline?: boolean;
  newNoNewline?: boolean;
}

export interface PatchVisualHunk {
  index: number;
  header: string;
  section: string;
  oldStart: number;
  oldCount: number;
  newStart: number;
  newCount: number;
  addedLines: number;
  removedLines: number;
  rows: PatchVisualRow[];
}

export type PatchVisualFileStatus = 'added' | 'deleted' | 'modified' | 'renamed';

export interface PatchVisualFile {
  oldPath: string;
  newPath: string;
  status: PatchVisualFileStatus | string;
  isBinary: boolean;
  addedLines: number;
  removedLines: number;
  header: string[];
  hunks: PatchVisualHunk[];
}

export interface PatchVisualPreview {
  totalFiles: number;
  totalAddedLines: number;
  totalRemovedLines: number;
  files: PatchVisualFile[];
}

export type CompareCriteria = 'timestampSize' | 'binary' | 'crc32' | 'sha256' | 'rulesBased';

export interface AlignmentOverrideRule {
  leftPattern: string;
  rightPattern: string;
  enabled: boolean;
}

export interface ManualAlignmentPair {
  leftRel: string;
  rightRel: string;
}

export type ArchiveCompareMode = 'expand' | 'binary' | 'documentText';

export interface FolderCompareOptions {
  criteria: CompareCriteria;
  timestampToleranceSecs: number;
  includeMasks: string[];
  excludeMasks: string[];
  ignoreEmptyDirs: boolean;
  followSymlinks: boolean;
  maxDepth?: number | null;
  textRules: TextDiffOptions;
  detectRenames?: boolean;
  minSizeBytes?: number | null;
  maxSizeBytes?: number | null;
  modifiedAfterMs?: number | null;
  modifiedBeforeMs?: number | null;
  comparePermissions?: boolean;
  compareExtendedAttrs?: boolean;
  compareSymlinks?: boolean;
  archivePassword?: string | null;
  alignmentOverrides?: AlignmentOverrideRule[];
  manualAlignments?: ManualAlignmentPair[];
  normalizeUnicodeFilenames?: boolean;
  ignoreFolderStructure?: boolean;
  contentIncludeKeyword?: string | null;
  contentExcludeKeyword?: string | null;
  contentKeywordCaseSensitive?: boolean;
  archiveCompareMode?: ArchiveCompareMode;
  ignoredRelPaths?: string[];
  ignoreDstOneHour?: boolean;
  timezoneOffsetHours?: number;
  compareWinAttributes?: boolean;
  respectGitignore?: boolean;
}

export interface CopyToFolderReport {
  targetRoot: string;
  copiedFiles: number;
  bytesCopied: number;
  errors: string[];
}

export type BatchRenameCase = 'keep' | 'lower' | 'upper';

export interface BatchRenameOptions {
  find: string;
  replace: string;
  useRegex: boolean;
  caseSensitive: boolean;
  prefix: string;
  suffix: string;
  caseMode: BatchRenameCase;
  startIndex: number;
  dryRun: boolean;
}

export interface BatchRenameItem {
  relPath: string;
  oldName: string;
  newName: string;
  changed: boolean;
  conflict?: string | null;
}

export interface BatchRenameReport {
  items: BatchRenameItem[];
  renamedCount: number;
  conflictCount: number;
  dryRun: boolean;
  errors: string[];
}

export type FolderDiffStatus =
  | 'same'
  | 'diff'
  | 'leftNewer'
  | 'rightNewer'
  | 'leftOrphan'
  | 'rightOrphan'
  | 'renamed'
  | 'error';

export interface SideFileMeta {
  fullPath: string;
  size: number;
  modifiedMs: number;
  isDir: boolean;
  isArchiveEntry: boolean;
  crc32?: number | null;
  isExecutable?: boolean | null;
  posixMode?: number | null;
  symlinkTarget?: string | null;
  winAttributes?: number | null;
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
  pairedRelPath?: string | null;
  contentDiff?: boolean;
  diffChildCount?: number;
  metadataDiffNote?: string | null;
  alignedRightRelPath?: string | null;
  manuallyAligned?: boolean;
  manuallyIgnored?: boolean;
  duplicateNameGroup?: string | null;
  extendedAttrDiff?: boolean;
  leftExtendedAttrs?: string[];
  rightExtendedAttrs?: string[];
  winAttrDiff?: boolean;
}

export interface LinkedHtmlReportResult {
  indexHtmlPath: string;
  filesDirPath: string;
  generatedFileReports: number;
  skippedBinaryOrLarge: number;
  skippedOverCap: number;
  totalEntries: number;
}

export type ZipBatchOp =
  | { kind: 'writeBytes'; entryRel: string; bytes: number[] }
  | { kind: 'copyFromLocal'; srcPath: string; entryRel: string }
  | {
      kind: 'copyFromArchive';
      srcArchivePath: string;
      srcEntryRel: string;
      srcPassword?: string | null;
      dstEntryRel: string;
    }
  | { kind: 'delete'; entryRel: string }
  | { kind: 'rename'; oldRel: string; newRel: string }
  | { kind: 'createDir'; entryRel: string };

export interface ZipMutationReport {
  archivePath: string;
  entriesWritten: number;
  entriesUpdated: number;
  entriesAdded: number;
  entriesDeleted: number;
  entriesRenamed: number;
  entriesPreserved: number;
  totalEntries: number;
  archiveSizeBytes: number;
  backupPath?: string | null;
}

export type RegValueType =
  | 'string'
  | 'expandString'
  | 'dword'
  | 'qword'
  | 'multiString'
  | 'binary'
  | 'none'
  | 'deleteMarker';

export interface RegValueEntry {
  name: string;
  valueType: RegValueType;
  dataDisplay: string;
  rawHex: string;
}

export interface RegKeyNode {
  keyPath: string;
  deleted: boolean;
  values: Record<string, RegValueEntry>;
}

export interface RegDocument {
  header: string;
  keys: Record<string, RegKeyNode>;
}

export type RegDiffStatus = 'equal' | 'modified' | 'leftOnly' | 'rightOnly';

export interface RegValueDiffRow {
  keyPath: string;
  valueName: string;
  status: RegDiffStatus;
  left: RegValueEntry | null;
  right: RegValueEntry | null;
}

export interface RegCompareResult {
  leftSource: string;
  rightSource: string;
  leftIsLive: boolean;
  rightIsLive: boolean;
  totalKeys: number;
  diffKeys: number;
  equalValues: number;
  modifiedValues: number;
  leftOnlyValues: number;
  rightOnlyValues: number;
  rows: RegValueDiffRow[];
  keyPaths: string[];
}

export interface RegEditOp {
  keyPath: string;
  valueName?: string | null;
  valueType?: RegValueType | null;
  dataDisplay?: string | null;
  deleteValue?: boolean;
  deleteKey?: boolean;
}

export interface NestedArchiveEntry {
  relPath: string;
  fullVirtualPath: string;
  isDir: boolean;
  isNestedArchive: boolean;
  size: number;
  modifiedMs: number;
  crc32?: number | null;
}

export interface FolderCompareStats {
  totalItems: number;
  sameFiles: number;
  diffFiles: number;
  contentDiffFiles?: number;
  leftNewerFiles: number;
  rightNewerFiles: number;
  leftOrphanFiles: number;
  rightOrphanFiles: number;
  renamedFiles?: number;
  totalLeftBytes: number;
  totalRightBytes: number;
  elapsedMs: number;
}

export type FolderMergeStatus =
  | 'unchanged'
  | 'changedLeft'
  | 'changedRight'
  | 'changedBothSame'
  | 'conflict'
  | 'addedLeft'
  | 'addedRight'
  | 'addedBothSame'
  | 'deletedLeft'
  | 'deletedRight'
  | 'deletedBoth';

export type FolderMergeAction =
  | 'takeLeft'
  | 'takeRight'
  | 'takeBase'
  | 'delete'
  | 'mergeText'
  | 'unresolved'
  | 'skip';

export interface FolderMergeEntry {
  relPath: string;
  name: string;
  parentRel: string;
  depth: number;
  isDir: boolean;
  status: FolderMergeStatus;
  action: FolderMergeAction;
  left?: SideFileMeta | null;
  base?: SideFileMeta | null;
  right?: SideFileMeta | null;
  isText: boolean;
  autoMergeable?: boolean | null;
  detail?: string | null;
}

export interface FolderMergeStats {
  totalFiles: number;
  unchanged: number;
  changedLeft: number;
  changedRight: number;
  changedBothSame: number;
  conflicts: number;
  addedLeft: number;
  addedRight: number;
  addedBothSame: number;
  deletedLeft: number;
  deletedRight: number;
  deletedBoth: number;
  autoMergeableConflicts: number;
  elapsedMs: number;
}

export interface FolderMergePlan {
  leftRoot: string;
  baseRoot: string;
  rightRoot: string;
  entries: FolderMergeEntry[];
  stats: FolderMergeStats;
  permanentDelete: boolean;
  truncated?: boolean;
}

export interface FolderMergeConflict {
  relPath: string;
  reason: string;
  leftPath?: string | null;
  basePath?: string | null;
  rightPath?: string | null;
  outputPath: string;
  isText: boolean;
}

export interface FolderMergeReport {
  outputRoot: string;
  writtenFiles: number;
  autoMergedFiles: number;
  deletedItems: number;
  createdDirs: number;
  skippedItems: number;
  bytesWritten: number;
  conflicts: FolderMergeConflict[];
  errors: string[];
}

export type FolderMergeExecutionResult = FolderMergeReport;

export interface FolderCompareResult {
  leftRoot: string;
  rightRoot: string;
  leftIsArchive: boolean;
  rightIsArchive: boolean;
  entries: FolderEntryNode[];
  stats: FolderCompareStats;
  truncated?: boolean;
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
  truncated?: boolean;
}

export interface SyncOptions {
  permanentDelete?: boolean;
  backupDir?: string | null;
  syncPermissions?: boolean;
  verifyAfterCopy?: boolean;
  maxBytesPerSec?: number | null;
  maxParallelJobs?: number | null;
  syncWinAttributes?: boolean;
  useStatefulTwoWayDb?: boolean;
  conflictPolicy?: SyncConflictPolicy;
}

export interface SyncExecutionReport {
  copiedFiles: number;
  deletedItems: number;
  skippedItems: number;
  bytesTransferred: number;
  backedUpCount?: number;
  verifiedFiles?: number;
  verificationFailures?: number;
  conflictCopiesCreated?: number;
  errors: string[];
}

export type SyncExecutionResult = SyncExecutionReport;

export type TableColumnType = 'auto' | 'text' | 'number' | 'date';

export interface TableColumnRule {
  colIndex: number;
  colType: TableColumnType;
  numericTolerance?: number | null;
  ignoreCase?: boolean | null;
  hidden?: boolean;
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
  alignByHeader?: boolean;
  ignoredColumns?: number[];
  columnRules?: TableColumnRule[];
  columnOrder?: number[];
  compareFormulas?: boolean;
  sortBeforeCompare?: boolean;
  fixedWidths?: number[];
  normalizeDates?: boolean;
  normalizeCurrency?: boolean;
  sortSpecs?: TableSortSpec[];
}

export interface TableColumnInfo {
  name: string;
  leftIndex?: number | null;
  rightIndex?: number | null;
  ignored: boolean;
  isKey: boolean;
  hidden?: boolean;
  colType?: TableColumnType;
  diffCells?: number;
}

export interface TableCellEdit {
  rowNo: number;
  column: number;
  value: string;
}

export type SheetDiffStatus = 'equal' | 'modified' | 'leftOnly' | 'rightOnly';

export interface SheetDiffSummary {
  sheetName: string;
  status: SheetDiffStatus | string;
  diffRows: number;
  leftRows: number;
  rightRows: number;
}

export type TableStructuralEdit =
  | { kind: 'updateCell'; row: number; col: number; value: string }
  | { kind: 'insertRow'; atRow: number; values?: string[] }
  | { kind: 'deleteRow'; row: number }
  | { kind: 'insertCol'; atCol: number; header?: string; values?: string[] }
  | { kind: 'deleteCol'; col: number };

export interface TableEditResult {
  path: string;
  sheetName: string | null;
  appliedEdits: number;
  rowCount: number;
  colCount: number;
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

export interface TableColumnSummary {
  colIndex: number;
  name: string;
  leftNonEmpty: number;
  rightNonEmpty: number;
  leftNumericCount: number;
  rightNumericCount: number;
  leftSum: number | null;
  rightSum: number | null;
  sumDelta: number | null;
  leftAvg: number | null;
  rightAvg: number | null;
  leftMin: number | null;
  rightMin: number | null;
  leftMax: number | null;
  rightMax: number | null;
}

export interface TableCompareResult {
  headers: string[];
  leftSheets: string[];
  rightSheets: string[];
  activeLeftSheet?: string | null;
  activeRightSheet?: string | null;
  rows: TableAlignedRow[];
  stats: TableCompareStats;
  columns?: TableColumnInfo[];
  alignedByHeader?: boolean;
  columnSummaries?: TableColumnSummary[];
}

export type TableMergeRowKind =
  | 'equal'
  | 'autoLeft'
  | 'autoRight'
  | 'autoBothSame'
  | 'conflict'
  | 'addedLeft'
  | 'addedRight'
  | 'deletedLeft'
  | 'deletedRight';

export interface TableMergeCell {
  base: string | null;
  left: string | null;
  right: string | null;
  merged: string;
  status: TableMergeRowKind;
  conflict: boolean;
}

export interface TableMergeRow {
  rowIndex: number;
  baseRowNo: number | null;
  leftRowNo: number | null;
  rightRowNo: number | null;
  keyLabel: string | null;
  kind: TableMergeRowKind;
  conflictCount: number;
  includeInOutput: boolean;
  cells: TableMergeCell[];
}

export interface TableMergeSummary {
  totalRows: number;
  equalRows: number;
  autoLeftRows: number;
  autoRightRows: number;
  autoBothSameRows: number;
  addedLeftRows: number;
  addedRightRows: number;
  deletedLeftRows: number;
  deletedRightRows: number;
  conflictRows: number;
  conflictCells: number;
  outputRows: number;
}

export interface TableMergeResult {
  headers: string[];
  rows: TableMergeRow[];
  mergedRows: string[][];
  summary: TableMergeSummary;
  baseSheets: string[];
  leftSheets: string[];
  rightSheets: string[];
  activeBaseSheet?: string | null;
  activeLeftSheet?: string | null;
  activeRightSheet?: string | null;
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

export type HexEditOp =
  | { kind: 'replace'; offset: number; bytes: number[] }
  | { kind: 'insert'; offset: number; bytes: number[] }
  | { kind: 'delete'; offset: number; length: number };

export interface HexEditResult {
  path: string;
  oldSize: number;
  newSize: number;
  appliedOps: number;
  sha256: string;
}

export type HexSearchMode = 'hex' | 'ascii' | 'utf8';

export interface HexReplaceReport {
  replacedCount: number;
  firstOffset: number | null;
  oldSize: number;
  newSize: number;
  sha256: string;
}

export interface HexDiffOnlyRow {
  offset: number;
  leftBytes: number[];
  rightBytes: number[];
  hasDiff: boolean;
  skippedEqualRows: number;
  gapStartOffset: number;
}

export interface HexDiffOnlyPage {
  bytesPerRow: number;
  contextRows: number;
  pageIndex: number;
  maxRowsPerPage: number;
  leftSize: number;
  rightSize: number;
  scannedBytes: number;
  truncatedScan: boolean;
  totalDiffRows: number;
  totalVisibleRows: number;
  totalPages: number;
  trailingSkippedEqualRows: number;
  trailingGapStartOffset: number;
  rows: HexDiffOnlyRow[];
}

export interface BinaryFieldNode {
  name: string;
  offset: number;
  length: number;
  valueDisplay: string;
  fieldType: string;
  children: BinaryFieldNode[];
}

export interface BinaryStructureReport {
  formatName: string;
  fileSize: number;
  nodes: BinaryFieldNode[];
}

export interface HexScanOptions {
  signal?: AbortSignal;
  jobId?: string;
  pageSize?: number;
  maxScanBytes?: number;
  onProgress?: (scannedBytes: number, totalBytes: number) => void;
}

export interface HexAlignedScanOptions extends HexResyncOptions, HexScanOptions {}

export interface HexDualSlice {
  leftOffset: number;
  rightOffset: number;
  leftSize: number;
  rightSize: number;
  leftBytes: number[];
  rightBytes: number[];
}

export interface HexResyncOptions {
  window?: number;
  minMatch?: number;
}

export type HexSegmentKind = 'equal' | 'replace' | 'insert' | 'delete';

export interface HexAlignSegment {
  kind: HexSegmentKind;
  leftOffset: number;
  leftLen: number;
  rightOffset: number;
  rightLen: number;
}

export interface HexAlignedScan {
  leftSize: number;
  rightSize: number;
  segments: HexAlignSegment[];
  diffSegments: number;
  leftDiffBytes: number;
  rightDiffBytes: number;
  resyncPoints: number;
  truncated: boolean;
}

export interface DiffBoundingBox {
  x: number;
  y: number;
  width: number;
  height: number;
  pixelCount: number;
}

export interface ExifTagDto {
  key: string;
  name: string;
  group: string;
  value: string;
}

export interface ImageMetadataDto {
  path: string;
  format: string;
  width: number;
  height: number;
  colorType: string;
  bitsPerPixel: number;
  hasAlpha: boolean;
  fileSize: number;
  sha256: string;
  exif: ExifTagDto[];
  exifOrientation?: number | null;
}

export interface MetadataRow {
  key: string;
  group: string;
  label: string;
  left: string | null;
  right: string | null;
  differs: boolean;
}

export interface ImageMetadataCompare {
  left: ImageMetadataDto;
  right: ImageMetadataDto;
  rows: MetadataRow[];
  differingRows: number;
}

export type ImageMetadataCompareResult = ImageMetadataCompare;

export interface SvgDiffStats {
  leftElements: number;
  rightElements: number;
  leftLines: number;
  rightLines: number;
  addedLines: number;
  removedLines: number;
  identicalMarkup: boolean;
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
  exifOrientation?: number | null;
  iccProfile?: string | null;
  bitDepth?: number | null;
}

export interface ImageDiffStats {
  totalPixels: number;
  mismatchedPixels: number;
  mismatchPercent: number;
  maxChannelDelta: number;
  identical: boolean;
  sameDimensions: boolean;
  diffBbox?: DiffBoundingBox | null;
  svgDiffStats?: SvgDiffStats | null;
  ignoredReplacedPixels?: number;
  ssim?: number | null;
  psnrDb?: number | null;
}

export type ImageDiffMode = 'highlight' | 'heatmap' | 'grayscale';

export interface ColorReplacementPair {
  leftHex: string;
  rightHex: string;
  tolerance?: number;
}

export interface ImageCompareOptions {
  tolerance: number;
  ignoreAlpha: boolean;
  offsetX: number;
  offsetY: number;
  perceptual: boolean;
  diffMode: ImageDiffMode;
  includeSources?: boolean;
  frameIndex?: number | null;
  replacedColors?: ColorReplacementPair[];
  roi?: ImageRoiRect | null;
  rightRoi?: ImageRoiRect | null;
}

export interface ImageAlignResult {
  offsetX: number;
  offsetY: number;
  mismatchScore: number;
}

export interface FileInfoSummary {
  path: string;
  category: string;
  format: string;
  fileSize: number;
  sha256: string;
  fields: [string, string][];
}

export interface FileInfoCompare {
  left: FileInfoSummary;
  right: FileInfoSummary;
  rows: MetadataRow[];
  differingRows: number;
}

export interface ImageCompareResult {
  left: ImageMetaDto;
  right: ImageMetaDto;
  diffDataUrl: string;
  stats: ImageDiffStats;
  leftFrameCount?: number;
  rightFrameCount?: number;
  activeFrameIndex?: number;
}

export interface DuplicateGroup {
  sha256: string;
  size: number;
  paths: string[];
}

export interface DuplicateFileEntry {
  side: 'left' | 'right';
  relPath: string;
  fullPath: string;
  modifiedMs: number;
}

export interface DuplicateFileGroup {
  sha256: string;
  sizeBytes: number;
  wastedBytes: number;
  entries: DuplicateFileEntry[];
}

export interface ExtensionSizeStat {
  extension: string;
  fileCount: number;
  totalBytes: number;
  percent: number;
}

export interface LargestFileEntry {
  side: 'left' | 'right';
  relPath: string;
  fullPath: string;
  sizeBytes: number;
}

export interface LargestDirEntry {
  side: 'left' | 'right';
  relPath: string;
  fileCount: number;
  totalBytes: number;
}

export interface FolderInsightsReport {
  totalFiles: number;
  totalBytes: number;
  leftBytes: number;
  rightBytes: number;
  duplicateGroups: DuplicateFileGroup[];
  totalDuplicateFiles: number;
  totalWastedBytes: number;
  extensionBreakdown: ExtensionSizeStat[];
  largestFiles: LargestFileEntry[];
  largestDirs: LargestDirEntry[];
  truncated?: boolean;
}

export interface CopyStructureReport {
  createdDirs: number;
  existingDirs: number;
  skippedSymlinks: number;
}

export interface BatchScriptRunResult {
  ok: boolean;
  exitCode: number;
  executedSteps: number;
  logs: string[];
  errors: string[];
}

export interface HexChecksumReport {
  path: string;
  startOffset: number;
  byteLen: number;
  crc32: string;
  md5: string;
  sha1: string;
  sha256: string;
}

export interface HexEntropyBin {
  index: number;
  startOffset: number;
  length: number;
  leftEntropy: number | null;
  rightEntropy: number | null;
}

export interface HexEntropyProfile {
  leftSize: number;
  rightSize: number;
  leftOverallEntropy: number;
  rightOverallEntropy: number;
  bins: HexEntropyBin[];
}

export type HexStringStatus = 'equal' | 'leftOnly' | 'rightOnly';

export interface HexExtractedString {
  value: string;
  encoding: string;
  status: HexStringStatus;
  leftOffset: number | null;
  rightOffset: number | null;
  leftCount: number;
  rightCount: number;
}

export interface HexStringsCompareResult {
  totalLeft: number;
  totalRight: number;
  equalCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
  truncated: boolean;
  items: HexExtractedString[];
}

export type HexTextEncoding = 'ascii' | 'utf8' | 'utf16le' | 'gbk' | 'ebcdic';

export type GitFileStatus = 'added' | 'modified' | 'deleted' | 'renamed' | 'typeChanged';

export interface GitCommitInfo {
  hash: string;
  shortHash: string;
  author: string;
  date: string;
  subject: string;
  parents?: string[];
  refs?: string[];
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

export interface GitCommitResult {
  hash: string;
  shortHash: string;
  branch: string;
  summary: string;
  amended: boolean;
}

export interface GitActionResult {
  ok: boolean;
  summary: string;
  stdout: string;
  stderr: string;
  hasConflicts: boolean;
}

export interface GitSubmoduleStatus {
  path: string;
  commitHash: string;
  describe?: string | null;
  status: 'clean' | 'uninitialized' | 'modified' | 'conflict' | string;
}

export interface GitChangedFile {
  path: string;
  oldPath?: string | null;
  status: GitFileStatus;
  additions: number;
  deletions: number;
  isBinary: boolean;
  isLfsPointer?: boolean;
  lfsOid?: string | null;
  lfsSize?: number | null;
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

export interface GitStatusEntry {
  path: string;
  oldPath?: string | null;
  indexStatus: string;
  worktreeStatus: string;
  isStaged: boolean;
  hasUnstaged: boolean;
  isUntracked: boolean;
  isConflicted: boolean;
}

export interface GitCompareResult {
  repoRoot: string;
  leftRef: string;
  rightRef: string;
  files: GitChangedFile[];
  commits: GitCommitInfo[];
  stats: GitCompareStats;
  mergeBase?: string | null;
  requestedLeftRef?: string | null;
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
  statusText?: string;
  sessionId?: string;
  refreshNonce?: number;
  refreshPaths?: string[];
  initialLeftText?: string;
  initialBaseText?: string;
  initialRightText?: string;
  initialLeftLabel?: string;
  initialRightLabel?: string;
}

export type OcrEngineKind = 'custom' | 'tesseract' | 'windowsWinRt' | 'macOsVision' | 'unavailable';

export interface OcrEngineInfo {
  available: boolean;
  kind: OcrEngineKind;
  engineName: string;
  binaryPath: string | null;
  version: string | null;
  detail: string;
}

export interface OcrPageText {
  pageIndex: number;
  text: string;
  elapsedMs: number;
}

export interface OcrResult {
  engine: OcrEngineInfo;
  text: string;
  pages: OcrPageText[];
  totalPages: number;
  truncatedByPageLimit: boolean;
  elapsedMs: number;
}

export interface PdfPageInfo {
  pageIndex: number;
  pageNumber: number;
  widthPt: number;
  heightPt: number;
  rotation: number;
  hasTextLayer: boolean;
  textCharCount: number;
  imageCount: number;
}

export interface PdfDocumentInfo {
  path: string;
  pageCount: number;
  isEncrypted: boolean;
  pdfVersion: string;
  pages: PdfPageInfo[];
}

export type PdfRenderBackend =
  | 'pdftoppm'
  | 'mutool'
  | 'ghostscript'
  | 'macOsQuickLook'
  | 'custom'
  | 'builtinVectorFallback';

export interface RenderedPdfPage {
  pageIndex: number;
  pageNumber: number;
  widthPx: number;
  heightPx: number;
  widthPt: number;
  heightPt: number;
  dpi: number;
  mimeType: string;
  dataUrl: string;
  backend: PdfRenderBackend;
  renderer?: string;
  hasTextLayer: boolean;
  imageCount: number;
  textPreview: string;
  contentSha256: string;
}

export interface PdfPageVisualDiff {
  pageIndex: number;
  leftPageCount: number;
  rightPageCount: number;
  left: RenderedPdfPage | null;
  right: RenderedPdfPage | null;
  renderer?: string;
  dimensionsMatch: boolean;
  visualIdentical: boolean;
  textIdentical: boolean;
  textChangeRatio: number;
  leftTextSummary: string;
  rightTextSummary: string;
  summary: string;
}

export interface ArchiveWriteSummary {
  archivePath: string;
  entriesWritten: number;
  entriesUpdated: number;
  entriesAdded: number;
  entriesDeleted: number;
  entriesPreserved: number;
  totalEntries: number;
  archiveSizeBytes: number;
}

export type PortableDeviceProtocol = 'mtp' | 'ptp' | 'usb';

export interface PortableDeviceInfo {
  id: string;
  name: string;
  mountPath: string;
  protocol: PortableDeviceProtocol | string;
  writable: boolean;
  freeBytes: number | null;
  totalBytes: number | null;
}

export type SeatLeaseMode = 'fixed' | 'floating';

export interface SeatLeaseState {
  leaseId: string;
  licenseId: string;
  deviceId: string;
  deviceName: string;
  mode: SeatLeaseMode;
  issuedAt: number;
  lastHeartbeatAt: number;
  expiresAt: number;
  heartbeatIntervalSec: number;
  seatsTotal: number;
  seatsUsed: number;
  leaseToken?: string | null;
  signatureHex?: string | null;
}

export interface SignedCrlPayload {
  version: number;
  generatedAt: number;
  revokedLicenseIds: string[];
  signatureHex: string;
}

export type StoreKitProductType = 'autoRenewable' | 'nonConsumable';

export interface StoreKitProduct {
  productId: string;
  displayName: string;
  description: string;
  displayPrice: string;
  currencyCode: string;
  productType: StoreKitProductType | string;
  isAvailable: boolean;
}

export type StoreKitPurchaseStatus =
  | 'purchased'
  | 'restored'
  | 'pending'
  | 'cancelled'
  | 'store_unavailable'
  | 'not_mas_build'
  | 'invalid_product'
  | 'error';

export interface StoreKitPurchaseResult {
  ok: boolean;
  isMasBuild: boolean;
  status: StoreKitPurchaseStatus | string;
  productId: string;
  transactionId?: string | null;
  originalTransactionId?: string | null;
  jwsRepresentation?: string | null;
  expiresAt?: number | null;
  error?: string | null;
}

export type StoreKitEntitlementState =
  | 'active'
  | 'not_purchased'
  | 'store_unavailable'
  | 'not_mas_build';

export interface StoreKitEntitlementStatus {
  isMasBuild: boolean;
  storeAvailable: boolean;
  receiptPresent: boolean;
  receiptValidFormat: boolean;
  receiptSha256?: string | null;
  entitled: boolean;
  isLifetime: boolean;
  activeProductId?: string | null;
  originalTransactionId?: string | null;
  expiresAt?: number | null;
  status: StoreKitEntitlementState | string;
  products: StoreKitProduct[];
  message?: string | null;
}

export interface IdeVcsToolStatus {
  id: string;
  name: string;
  supported: boolean;
  installed: boolean;
  registered: boolean;
  configPaths: string[];
  backupPaths: string[];
  detail: string;
}

export interface IdeVcsIntegrationReport {
  platform: string;
  executablePath: string | null;
  tools: IdeVcsToolStatus[];
}

export interface HuaweiIapStatusDto {
  enabled: boolean;
  status: string;
  proYearlyId: string;
  proLifetimeId: string;
  message: string;
}

export interface HuaweiIapProduct {
  productId: string;
  productType: number;
  name: string;
  description: string;
  localPrice: string;
  currency: string;
  isAvailable: boolean;
}

export interface HuaweiIapQueryResult {
  ok: boolean;
  enabled: boolean;
  status: string;
  products: HuaweiIapProduct[];
  message: string;
}

export interface HuaweiIapPurchaseResult {
  ok: boolean;
  enabled: boolean;
  status: string;
  productId: string;
  purchaseToken: string;
  purchaseOrderId: string;
  jwsPurchaseOrder: string;
  jwsSubscriptionStatus: string;
  message: string;
}

export interface HuaweiIapRestoreResult {
  ok: boolean;
  enabled: boolean;
  status: string;
  restoredProductIds: string[];
  jwsReceipts: string[];
  message: string;
}

// ============================================================================
// ClearDiff v1.12.0 DTOs
// ============================================================================

export interface DiffReviewComment {
  id: string;
  side: string;
  lineNo: number;
  author: string;
  body: string;
  status: string;
  createdAt: string;
}

export type ReportReviewComment = DiffReviewComment;

export interface OfficeVisualPageResult {
  pageIndex: number;
  totalPages: number;
  width: number;
  height: number;
  dataUrl: string;
  renderer: string;
}

export interface OfficeVisualPageCompare {
  pageIndex: number;
  leftTotalPages: number;
  rightTotalPages: number;
  width: number;
  height: number;
  left: OfficeVisualPageResult | null;
  right: OfficeVisualPageResult | null;
  diffOverlayDataUrl: string;
  mismatchPixels: number;
  totalPixels: number;
  mismatchPercent: number;
  visualIdentical: boolean;
  renderer: string;
  summary: string;
}

export interface LargeTextReplaceReport {
  path: string;
  query: string;
  replacement: string;
  replacementsMade: number;
  linesModified: number;
  linesScanned: number;
  truncated: boolean;
  newByteSize: number;
  backupPath: string | null;
}

export interface LargeInlineSpan {
  kind: 'equal' | 'delete' | 'insert' | string;
  text: string;
  startChar: number;
  endChar: number;
}

export type LargeThreeWayRowStatus =
  | 'equal'
  | 'leftChanged'
  | 'rightChanged'
  | 'bothSame'
  | 'conflict';

export interface LargeThreeWayRow {
  rowIndex: number;
  baseLineNo: number | null;
  leftLineNo: number | null;
  rightLineNo: number | null;
  baseText: string;
  leftText: string;
  rightText: string;
  status: LargeThreeWayRowStatus;
  isConflict: boolean;
  leftInlineSpans: LargeInlineSpan[];
  rightInlineSpans: LargeInlineSpan[];
}

export interface LargeTextThreeWayWindow {
  baseMeta: LargeTextFileMeta;
  leftMeta: LargeTextFileMeta;
  rightMeta: LargeTextFileMeta;
  windowIndex: number;
  totalWindows: number;
  linesPerWindow: number;
  baseStartLine: number;
  leftStartLine: number;
  rightStartLine: number;
  leftResyncDelta: number;
  rightResyncDelta: number;
  baseLines: string[];
  leftLines: string[];
  rightLines: string[];
  rows: LargeThreeWayRow[];
  conflictCount: number;
  leftChangeCount: number;
  rightChangeCount: number;
  bothSameCount: number;
  hasMoreBase: boolean;
  hasMoreLeft: boolean;
  hasMoreRight: boolean;
}

export interface RealtimeSyncEventPayload {
  watchId: string;
  leftRoot: string;
  rightRoot: string;
  status: 'idle' | 'synced' | 'error' | string;
  copiedFiles: number;
  deletedItems: number;
  skippedItems: number;
  bytesTransferred: number;
  conflictCount: number;
  errors: string[];
  timestampMs: number;
}

export type ChecksumManifestAlgorithm = 'sha256' | 'md5' | 'crc32';

export interface ChecksumManifestEntry {
  relPath: string;
  hash: string;
  size: number;
}

export interface ChecksumManifestResult {
  root: string;
  algorithm: ChecksumManifestAlgorithm | string;
  fileCount: number;
  totalBytes: number;
  truncated: boolean;
  manifestText: string;
  entries: ChecksumManifestEntry[];
}

export interface ChecksumVerifyItem {
  relPath: string;
  expected: string;
  actual?: string | null;
  status: 'ok' | 'mismatch' | 'missing' | 'error' | string;
  message?: string | null;
}

export interface ChecksumVerifyReport {
  root: string;
  total: number;
  okCount: number;
  mismatchCount: number;
  missingCount: number;
  errorCount: number;
  items: ChecksumVerifyItem[];
}

export type SqliteSchemaDiffKind = 'equal' | 'modified' | 'leftOnly' | 'rightOnly';

export interface SqliteSchemaDiffItem {
  objType: string;
  name: string;
  tblName: string;
  status: SqliteSchemaDiffKind;
  leftSql: string | null;
  rightSql: string | null;
  addedColumns: string[];
  removedColumns: string[];
}

export interface SqliteSchemaDiffResult {
  leftPath: string;
  rightPath: string;
  equalCount: number;
  modifiedCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
  items: SqliteSchemaDiffItem[];
  migrationSqlLr: string;
  migrationSqlRl: string;
}

export interface TableSortSpec {
  colIndex: number;
  descending?: boolean;
}

export interface TableGroupByEntry {
  key: string;
  leftCount: number;
  rightCount: number;
  countDelta: number;
  leftSum: number | null;
  rightSum: number | null;
  sumDelta: number | null;
  leftAvg: number | null;
  rightAvg: number | null;
}

export interface TableGroupByResult {
  groupCol: number;
  groupColName: string;
  valueCol: number | null;
  valueColName: string | null;
  totalGroups: number;
  truncated: boolean;
  groups: TableGroupByEntry[];
}

export interface ImageRoiRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface ImageCompositeRegion {
  x: number;
  y: number;
  width: number;
  height: number;
  source: 'base' | 'left' | 'right' | string;
}

export interface AudioWaveformMeta {
  path: string;
  format: string;
  sampleRate: number;
  channels: number;
  bitsPerSample: number;
  durationSecs: number;
  peakDbfs: number;
  rmsDbfs: number;
  totalSamples: number;
}

export interface AudioWaveformBin {
  index: number;
  startSec: number;
  endSec: number;
  leftPeak: number;
  rightPeak: number;
  leftRms: number;
  rightRms: number;
  diffScore: number;
}

export interface AudioDiffRegion {
  startSec: number;
  endSec: number;
  peakDelta: number;
}

export interface AudioWaveformCompareResult {
  left: AudioWaveformMeta;
  right: AudioWaveformMeta;
  correlation: number;
  rmsDeltaDb: number;
  identical: boolean;
  bins: AudioWaveformBin[];
  diffRegions: AudioDiffRegion[];
}

export type HexThreeWayByteStatus =
  | 'equal'
  | 'autoLeft'
  | 'autoRight'
  | 'autoBothSame'
  | 'conflict';

export interface HexThreeWayPage {
  offset: number;
  pageSize: number;
  baseSize: number;
  leftSize: number;
  rightSize: number;
  baseBytes: number[];
  leftBytes: number[];
  rightBytes: number[];
  mergedBytes: number[];
  statuses: HexThreeWayByteStatus[];
  conflictOffsets: number[];
}

export interface HexThreeWayMergeReport {
  outputPath: string;
  outputSize: number;
  equalBytes: number;
  autoLeftBytes: number;
  autoRightBytes: number;
  conflictBytes: number;
  sha256: string;
}

export type BinaryPatchFormat = 'ips' | 'bps';

export interface BinaryPatchReport {
  format: BinaryPatchFormat | string;
  patchPath: string;
  sourceSize: number;
  targetSize: number;
  patchSize: number;
  hunkCount: number;
  sourceCrc32: string;
  targetCrc32: string;
  patchCrc32: string;
  patchSha256: string;
}

export interface BinaryPatchApplyReport {
  format: BinaryPatchFormat | string;
  outputPath: string;
  sourceSize: number;
  outputSize: number;
  appliedHunks: number;
  crcVerified: boolean;
  outputCrc32: string;
  outputSha256: string;
}

export type DisasmArch = 'x86_64' | 'wasm' | 'arm64';

export interface DisasmInstruction {
  offset: number;
  bytesHex: string;
  mnemonic: string;
  operands: string;
}

export interface GitReflogEntry {
  hash: string;
  shortHash: string;
  selector: string;
  action: string;
  message: string;
  date: string;
}

export interface GitWorktreeEntry {
  path: string;
  head: string;
  branch?: string | null;
  bare: boolean;
  detached: boolean;
  locked: boolean;
}

export interface GitRebaseStep {
  action: 'pick' | 'reword' | 'squash' | 'fixup' | 'drop' | string;
  hash: string;
  subject: string;
}

export interface PrDiffUrlTarget {
  provider: string;
  host: string;
  repository: string;
  number: number;
  canonicalUrl: string;
  diffUrl: string;
}

export interface PrDiffPatchResult {
  target: PrDiffUrlTarget;
  diffText: string;
  byteLen: number;
  fileCount: number;
}

export interface SvnLogEntry {
  revision: number;
  author: string;
  date: string;
  message: string;
  changedPaths: string[];
}

export interface SvnBlameLine {
  lineNo: number;
  revision: number;
  author: string;
  text: string;
}

// ============================================================================
// ClearDiff v1.13.0 DTOs
// ============================================================================

export type LiveDbKind = 'postgres' | 'mysql';

export interface LiveDbConfig {
  kind: LiveDbKind;
  host: string;
  port: number;
  database: string;
  username: string;
  password?: string;
  schema?: string | null;
  timeoutSecs?: number | null;
  maxRows?: number | null;
}

export interface LiveDbColumnInfo {
  name: string;
  dataType: string;
  nullable: boolean;
  defaultValue: string | null;
  isPrimaryKey: boolean;
  ordinalPosition: number;
}

export interface LiveDbTableInfo {
  schema: string;
  name: string;
  rowEstimate: number;
  columns: LiveDbColumnInfo[];
}

export interface LiveDbConnectionStatus {
  connected: boolean;
  kind: LiveDbKind;
  serverVersion: string;
  database: string;
  schema: string;
  latencyMs: number;
  tableCount: number;
}

export type LiveDbSchemaDiffKind = 'equal' | 'modified' | 'leftOnly' | 'rightOnly';

export interface LiveDbSchemaDiffItem {
  schema: string;
  name: string;
  status: LiveDbSchemaDiffKind;
  leftDdl: string | null;
  rightDdl: string | null;
  addedColumns: string[];
  removedColumns: string[];
  modifiedColumns: string[];
}

export interface LiveDbSchemaDiffResult {
  leftLabel: string;
  rightLabel: string;
  leftKind: LiveDbKind;
  rightKind: LiveDbKind;
  equalCount: number;
  modifiedCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
  items: LiveDbSchemaDiffItem[];
  migrationSqlLr: string;
  migrationSqlRl: string;
}

export interface DocumentHeading {
  level: number;
  text: string;
}

export interface DocumentStructureInfo {
  path: string;
  format: string;
  wordCount: number;
  charCount: number;
  lineCount: number;
  paragraphCount: number;
  pageCount: number;
  tableCount: number;
  imageCount: number;
  commentCount: number;
  author: string | null;
  title: string | null;
  headings: DocumentHeading[];
  hyperlinks: string[];
  imageHashes: string[];
}

export interface DocumentMetricDiff {
  key: string;
  leftValue: string;
  rightValue: string;
  changed: boolean;
}

export interface DocumentStructureCompare {
  left: DocumentStructureInfo;
  right: DocumentStructureInfo;
  metrics: DocumentMetricDiff[];
  addedHeadings: DocumentHeading[];
  removedHeadings: DocumentHeading[];
  addedLinks: string[];
  removedLinks: string[];
  addedImages: string[];
  removedImages: string[];
}

export type CrossFormatChangeKind = 'equal' | 'added' | 'removed' | 'modified' | 'typeChanged';

export interface CrossFormatDiffEntry {
  path: string;
  kind: CrossFormatChangeKind;
  leftValue: string | null;
  rightValue: string | null;
  leftType: string | null;
  rightType: string | null;
}

export interface CrossFormatCompareResult {
  leftFormat: string;
  rightFormat: string;
  canonicalLeft: string;
  canonicalRight: string;
  equalCount: number;
  addedCount: number;
  removedCount: number;
  modifiedCount: number;
  typeChangedCount: number;
  entries: CrossFormatDiffEntry[];
  textDiff: TextDiffResult;
}

export interface MergeRegexRule {
  pattern: string;
  prefer: 'left' | 'right' | 'base';
  caseInsensitive?: boolean;
}

export interface RegexReplaceResult {
  text: string;
  replacementCount: number;
  previewSamples: [number, string, string][];
}

export type SyncConflictPolicy = 'skip' | 'keepNewer' | 'keepLarger' | 'renameBoth';

export type ImageGalleryItemStatus =
  | 'identical'
  | 'different'
  | 'leftOnly'
  | 'rightOnly'
  | 'error';

export interface ImageGalleryItem {
  relPath: string;
  leftPath?: string | null;
  rightPath?: string | null;
  status: ImageGalleryItemStatus;
  leftWidth?: number | null;
  leftHeight?: number | null;
  rightWidth?: number | null;
  rightHeight?: number | null;
  mismatchPercent: number;
  ssim?: number | null;
  psnrDb?: number | null;
  leftThumbUrl?: string | null;
  rightThumbUrl?: string | null;
  diffThumbUrl?: string | null;
  error?: string | null;
}

export interface ImageGalleryReport {
  leftDir: string;
  rightDir: string;
  totalItems: number;
  identicalCount: number;
  differentCount: number;
  leftOnlyCount: number;
  rightOnlyCount: number;
  errorCount: number;
  truncated: boolean;
  avgSsim?: number | null;
  items: ImageGalleryItem[];
}

export interface HexWildcardMatch {
  offset: number;
  matchedHex: string;
  previewAscii: string;
}

export interface HexPatternSearchResult {
  totalMatches: number;
  truncated: boolean;
  scannedBytes: number;
  matches: HexWildcardMatch[];
}

export interface HexExtendedInspector {
  byteCount: number;
  bitfield: [boolean, boolean, boolean, boolean, boolean, boolean, boolean, boolean];
  float16: number | null;
  unixTs32Utc: string | null;
  unixTs64Utc: string | null;
  winFiletimeUtc: string | null;
  rgb565Hex: string | null;
  rgba8888Hex: string | null;
  ipv4: string | null;
  ipv6: string | null;
  guidUuid: string | null;
  uleb128: string | null;
  sleb128: string | null;
}

export type HexCodeSnippetFormat =
  | 'c_array'
  | 'rust_slice'
  | 'python_bytes'
  | 'base64'
  | 'hexdump';

export interface GitBisectStatus {
  active: boolean;
  currentHash: string | null;
  currentSubject: string | null;
  badRef: string | null;
  goodRefs: string[];
  remainingSteps: number | null;
  culpritHash: string | null;
  logSummary: string;
}

export interface GitTagInfo {
  name: string;
  hash: string;
  isAnnotated: boolean;
  date: string;
  message: string;
}

export type {
  SemanticChangeKind,
  SemanticDiffEntry,
  SemanticDiffResult,
  SemanticDiffSummary,
  SemanticLanguage,
  SemanticLineRange,
  SemanticSymbol,
  SemanticSymbolKind,
} from '../utils/semanticDiff';

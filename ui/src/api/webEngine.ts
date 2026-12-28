/**
 * Browser & offline engine entry point.
 *
 * Re-exports the modularized webEngine submodules with 100% backward
 * compatibility for every existing caller and test suite.
 */

export { detectLanguage } from '../utils/format';

export {
  FOLDER_DETAIL_UNREADABLE,
  cancelScanJobWeb,
  detectSessionKindWeb,
  downloadOrSaveReportWeb,
  getActiveScanJobIdsWeb,
  getHarmonyBridge,
  getWebDemoPaths,
  harmonyCancelScan,
  harmonyIsScanCancelled,
  harmonyMoveToTrash,
  harmonyReadClipboardText,
  harmonyReadFileChunk,
  harmonyResetScanCancel,
  harmonyWriteFileChunk,
  isHarmonyCancelError,
  loadStoreWeb,
  registerScanJobWeb,
  saveStoreWeb,
  type HarmonyBridgeApi,
  type HarmonyFileChunkBase64Dto,
  type HarmonyFileChunkResult,
  type RegisteredScanJob,
} from './webEngine/bridgeDemo';

export {
  StreamingSha256,
  copyPathWeb,
  createDirPathWeb,
  decodeTextWithEncoding,
  deletePathWeb,
  isProbablyBinary,
  readRawBytesWeb,
  readTextFileWeb,
  renamePathWeb,
  saveTextFileWeb,
  touchPathWeb,
  writeRawBytesWeb,
} from './webEngine/encodingBinary';

export {
  SNAPSHOT_FORMAT_WEB,
  SNAPSHOT_VERSION_WEB,
  computeCrc32Web,
  extractTarEntry,
  extractZip64Entry,
  gunzipBounded,
  isGzipTarPath,
  isOdsPath,
  isSnapshotPathWeb,
  isSupportedArchivePathWeb,
  isTarArchivePath,
  loadArchiveIndexWeb,
  loadFolderSnapshotWeb,
  normalizeArchiveRelPath,
  parseFolderSnapshotJson,
  parseOdsSheet,
  parseTarIndex,
  parseZip64Index,
  readAnyBytesWeb,
  readArchiveEntryBytesWeb,
  type FolderSnapshotEntryWeb,
  type FolderSnapshotWeb,
  type ParsedOdsSheet,
  type TarArchiveIndex,
  type TarEntryMeta,
  type UnifiedArchiveEntryMeta,
  type UnifiedArchiveIndex,
  type Zip64ArchiveIndex,
} from './webEngine/archiveXlsx';

export {
  computeTextDiffWeb,
  diffTextsWeb,
  exportTextHtmlWeb,
  exportUnifiedPatchWeb,
  findNextLargeTextDiffWindowWeb,
  formatStructuredTextWeb,
  mergeThreeWayWeb,
  readLargeTextWindowWeb,
  type DiffAlgorithmKindWeb,
  type TextDiffOptionsWeb,
  type TextReplacementRule,
} from './webEngine/textDiffAlgo';

export {
  batchRenameEntriesWeb,
  compareFoldersThreeWayWeb,
  compareFoldersWeb,
  copyEntriesToFolderWeb,
  createFolderSnapshotWeb,
  deletePathWithTrashWeb,
  executeFolderMergeWeb,
  executeFolderSyncWeb,
  exportFolderDiffCsvWeb,
  findDuplicateFilesWeb,
  planFolderSyncWeb,
  type BatchRenamePlanInput,
  type BatchRenamePlanItem,
  type FolderCompareRunHooks,
} from './webEngine/folderEngine';

export {
  compareTableFilesWeb,
  compareTableTextsWeb,
  exportTableDiffHtmlWeb,
  saveTableCellEditsWeb,
} from './webEngine/tableExport';

export {
  buildFileInfoCompareWeb,
  compareFileInfoWeb,
  compareImageMetadataWeb,
  compareImagesWeb,
  findHexPatternWeb,
  inspectBinaryStructureBytesWeb,
  inspectBinaryStructureWeb,
  inspectFileInfoBytesWeb,
  inspectFileInfoWeb,
  patchHexFileWeb,
  readHexPageWeb,
  readHexSliceWeb,
  scanHexAlignedWeb,
  scanHexDiffWeb,
  type BinaryFieldNode,
  type BinaryStructureReport,
  type HexAlignedScanExtended,
  type HexAlignedScanOptions,
  type HexScanOptions,
  type HexScanSummaryExtended,
} from './webEngine/mediaHex';

export {
  checkoutGitFileWeb,
  compareGitCommitWeb,
  compareGitRefsMergeBaseWeb,
  compareGitRefsWeb,
  configureGitExternalToolWeb,
  exportGitDiffHtmlWeb,
  exportGitDiffPatchWeb,
  findGitMergeBaseWeb,
  getGitFileBlameWeb,
  getGitFileHistoryWeb,
  getGitStatusEntriesWeb,
  inspectGitRepoWeb,
  readGitConflictStagesWeb,
  readGitFileContentWeb,
  searchGitCommitsWeb,
  stageGitFileWeb,
  unstageGitFileWeb,
} from './webEngine/gitDemo';

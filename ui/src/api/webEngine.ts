/**
 * Browser & offline engine entry point.
 *
 * Re-exports the modularized webEngine submodules with 100% backward
 * compatibility for every existing caller and test suite.
 */

export { detectLanguage } from '../utils/format';

export {
  FOLDER_DETAIL_UNREADABLE,
  detectSessionKindWeb,
  downloadOrSaveReportWeb,
  getHarmonyBridge,
  getWebDemoPaths,
  isHarmonyCancelError,
  loadStoreWeb,
  saveStoreWeb,
  type HarmonyBridgeApi,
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
  diffTextsWeb,
  exportTextHtmlWeb,
  exportUnifiedPatchWeb,
  formatStructuredTextWeb,
  mergeThreeWayWeb,
} from './webEngine/textDiffAlgo';

export {
  compareFoldersThreeWayWeb,
  compareFoldersWeb,
  executeFolderMergeWeb,
  executeFolderSyncWeb,
  exportFolderDiffCsvWeb,
  findDuplicateFilesWeb,
  planFolderSyncWeb,
  type FolderCompareRunHooks,
} from './webEngine/folderEngine';

export {
  compareTableFilesWeb,
  compareTableTextsWeb,
  exportTableDiffHtmlWeb,
  saveTableCellEditsWeb,
} from './webEngine/tableExport';

export {
  compareImageMetadataWeb,
  compareImagesWeb,
  findHexPatternWeb,
  patchHexFileWeb,
  readHexPageWeb,
  readHexSliceWeb,
  scanHexDiffWeb,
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

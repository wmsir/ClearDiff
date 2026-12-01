import { invoke } from '@tauri-apps/api/core';
import type {
  AppInfoDto,
  AppPreferences,
  CliLaunchArgs,
  DemoPathsDto,
  DuplicateGroup,
  FolderCompareOptions,
  FolderCompareResult,
  GitBlameLine,
  GitCommitInfo,
  GitCompareResult,
  GitConflictStages,
  GitRepoInfo,
  HexBytePatch,
  HexPageResult,
  HexScanSummary,
  ImageCompareResult,
  SavedSession,
  SessionKind,
  SessionStoreData,
  SyncActionItem,
  SyncExecutionReport,
  SyncPlan,
  SyncPreset,
  TableCompareOptions,
  TableCompareResult,
  TextDiffOptions,
  TextDiffResult,
  TextFileDocument,
  TextFileStats,
  ThreeWayMergeResult,
} from './types';
import {
  checkoutGitFileWeb,
  compareFoldersWeb,
  compareGitCommitWeb,
  compareGitRefsWeb,
  compareImagesWeb,
  compareTableTextsWeb,
  configureGitExternalToolWeb,
  detectSessionKindWeb,
  diffTextsWeb,
  downloadOrSaveReportWeb,
  executeFolderSyncWeb,
  exportFolderDiffCsvWeb,
  exportGitDiffHtmlWeb,
  exportGitDiffPatchWeb,
  exportTextHtmlWeb,
  exportUnifiedPatchWeb,
  findDuplicateFilesWeb,
  formatStructuredTextWeb,
  getGitFileBlameWeb,
  getGitFileHistoryWeb,
  getHarmonyBridge,
  getWebDemoPaths,
  inspectGitRepoWeb,
  loadStoreWeb,
  mergeThreeWayWeb,
  patchHexFileWeb,
  planFolderSyncWeb,
  readGitConflictStagesWeb,
  readGitFileContentWeb,
  readHexPageWeb,
  readTextFileWeb,
  saveStoreWeb,
  saveTextFileWeb,
  scanHexDiffWeb,
} from './webEngine';

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function isHarmonyRuntime(): boolean {
  return getHarmonyBridge() !== null;
}

export async function getAppInfo(): Promise<AppInfoDto> {
  if (isTauriRuntime()) {
    return invoke<AppInfoDto>('get_app_info_cmd');
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    return {
      version: harmony.getAppVersion() || '1.0.2',
      platform: 'harmonyos-pc',
      arch: 'arm64',
      workspaceDir: 'HarmonyOS Sandbox',
    };
  }
  return {
    version: '1.0.2',
    platform: 'web',
    arch: 'browser',
    workspaceDir: 'browser-storage',
  };
}

export async function getCliLaunchArgs(): Promise<CliLaunchArgs | null> {
  if (!isTauriRuntime()) return null;
  return invoke<CliLaunchArgs | null>('get_cli_launch_args_cmd');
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
    const uri = await harmony.pickFile(title || '选择文件');
    return uri || null;
  }
  return null;
}

export async function pickFolder(title?: string): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>('pick_folder_cmd', { title: title ?? null });
  }
  const harmony = getHarmonyBridge();
  if (harmony) {
    const uri = await harmony.pickFolder(title || '选择文件夹');
    return uri || null;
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
  return defaultName || 'report.html';
}

export async function revealInExplorer(path: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('reveal_in_explorer_cmd', { path });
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
  return detectSessionKindWeb(leftPath, rightPath, basePath ?? undefined);
}

export async function loadSessionStore(): Promise<SessionStoreData> {
  if (isTauriRuntime()) {
    return invoke<SessionStoreData>('load_session_store_cmd');
  }
  return loadStoreWeb();
}

export async function upsertSession(session: SavedSession): Promise<SavedSession> {
  if (isTauriRuntime()) {
    return invoke<SavedSession>('upsert_session_cmd', { session });
  }
  const store = loadStoreWeb();
  const next: SavedSession = {
    ...session,
    id: session.id || crypto.randomUUID(),
    updatedAt: new Date().toISOString(),
  };
  const idx = store.sessions.findIndex((s) => s.id === next.id);
  if (idx >= 0) store.sessions[idx] = next;
  else store.sessions.unshift(next);
  saveStoreWeb(store);
  return next;
}

export async function deleteSession(id: string): Promise<boolean> {
  if (isTauriRuntime()) {
    return invoke<boolean>('delete_session_cmd', { id });
  }
  const store = loadStoreWeb();
  const prev = store.sessions.length;
  store.sessions = store.sessions.filter((s) => s.id !== id);
  saveStoreWeb(store);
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
  const store = loadStoreWeb();
  store.recents = store.recents.filter(
    (r) => !(r.kind === kind && r.leftPath === leftPath && r.rightPath === rightPath),
  );
  store.recents.unshift({
    id: crypto.randomUUID(),
    kind,
    leftPath,
    rightPath,
    basePath: basePath ?? null,
    openedAt: new Date().toISOString(),
  });
  store.recents = store.recents.slice(0, 40);
  saveStoreWeb(store);
  return store;
}

export async function savePreferences(preferences: AppPreferences): Promise<AppPreferences> {
  if (isTauriRuntime()) {
    return invoke<AppPreferences>('save_preferences_cmd', { preferences });
  }
  const store = loadStoreWeb();
  store.preferences = preferences;
  saveStoreWeb(store);
  return preferences;
}

export async function ensureDemoWorkspace(): Promise<DemoPathsDto> {
  if (isTauriRuntime()) {
    return invoke<DemoPathsDto>('ensure_demo_workspace_cmd');
  }
  return getWebDemoPaths();
}

export async function readTextFile(
  path: string,
  encodingOverride?: string | null,
): Promise<TextFileDocument> {
  if (isTauriRuntime()) {
    return invoke<TextFileDocument>('read_text_file_cmd', {
      path,
      encodingOverride: encodingOverride ?? null,
    });
  }
  return readTextFileWeb(path);
}

export async function saveTextFile(
  path: string,
  content: string,
  encoding: string,
  lineEnding: string,
  withBom: boolean,
): Promise<TextFileStats> {
  if (isTauriRuntime()) {
    return invoke<TextFileStats>('save_text_file_cmd', {
      path,
      content,
      encoding,
      lineEnding,
      withBom,
    });
  }
  return saveTextFileWeb(path, content, encoding, lineEnding, withBom);
}

export async function diffTexts(
  left: string,
  right: string,
  options: TextDiffOptions,
): Promise<TextDiffResult> {
  if (isTauriRuntime()) {
    return invoke<TextDiffResult>('diff_texts_cmd', { left, right, options });
  }
  return diffTextsWeb(left, right, options);
}

export async function mergeThreeWay(
  left: string,
  base: string,
  right: string,
): Promise<ThreeWayMergeResult> {
  if (isTauriRuntime()) {
    return invoke<ThreeWayMergeResult>('merge_three_way_cmd', { left, base, right });
  }
  return mergeThreeWayWeb(left, base, right);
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
  return exportUnifiedPatchWeb(leftLabel, rightLabel, left, right);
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
    });
  }
  const diff = diffTextsWeb(left, right, options);
  return exportTextHtmlWeb(title, leftLabel, rightLabel, diff);
}

export async function compareFolders(
  leftRoot: string,
  rightRoot: string,
  options: FolderCompareOptions,
): Promise<FolderCompareResult> {
  if (isTauriRuntime()) {
    return invoke<FolderCompareResult>('compare_folders_cmd', { leftRoot, rightRoot, options });
  }
  return compareFoldersWeb(leftRoot, rightRoot, options);
}

export async function planFolderSync(
  leftRoot: string,
  rightRoot: string,
  preset: SyncPreset,
  options: FolderCompareOptions,
): Promise<SyncPlan> {
  if (isTauriRuntime()) {
    return invoke<SyncPlan>('plan_folder_sync_cmd', { leftRoot, rightRoot, preset, options });
  }
  return planFolderSyncWeb(leftRoot, rightRoot, preset, options);
}

export async function executeFolderSync(
  leftRoot: string,
  rightRoot: string,
  items: SyncActionItem[],
): Promise<SyncExecutionReport> {
  if (isTauriRuntime()) {
    return invoke<SyncExecutionReport>('execute_folder_sync_cmd', { leftRoot, rightRoot, items });
  }
  return executeFolderSyncWeb(leftRoot, rightRoot, items);
}

export async function copyPath(src: string, dst: string): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>('copy_path_cmd', { src, dst });
  }
  const harmony = getHarmonyBridge();
  if (harmony && !src.startsWith('demo://')) {
    await harmony.copyFile(src, dst);
    return 0;
  }
  const doc = await readTextFileWeb(src);
  await saveTextFileWeb(dst, doc.content, doc.encoding, doc.lineEnding, doc.hasBom);
  return doc.byteSize;
}

export async function deletePath(target: string): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('delete_path_cmd', { target });
    return;
  }
  const harmony = getHarmonyBridge();
  if (harmony && !target.startsWith('demo://')) {
    await harmony.deletePath(target);
  }
}

export async function touchPath(target: string, timestampMs?: number | null): Promise<void> {
  if (isTauriRuntime()) {
    await invoke('touch_path_cmd', { target, timestampMs: timestampMs ?? null });
  }
}

export async function exportFolderDiffHtml(
  title: string,
  result: FolderCompareResult,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_folder_diff_html_cmd', { title, result });
  }
  const rows = result.entries
    .map(
      (e) =>
        `<tr><td style="padding-left:${e.depth * 18 + 8}px">${e.isDir ? '📁' : '📄'} ${e.name}</td><td>${e.left?.size ?? ''}</td><td>${e.status}</td><td>${e.right?.size ?? ''}</td></tr>`,
    )
    .join('\n');
  return `<!DOCTYPE html><html lang="zh-CN"><head><meta charset="UTF-8"><title>${title}</title><style>body{background:#1e1f22;color:#dfe1e5;font-family:sans-serif;margin:0}table{width:100%;border-collapse:collapse}th,td{padding:6px 10px;border-bottom:1px solid #323438;text-align:left}</style></head><body><h2 style="padding:14px">${title}</h2><table><thead><tr><th>名称</th><th>左侧大小</th><th>状态</th><th>右侧大小</th></tr></thead><tbody>${rows}</tbody></table></body></html>`;
}

export async function compareTableFiles(
  leftPath: string,
  rightPath: string,
  options: TableCompareOptions,
): Promise<TableCompareResult> {
  if (isTauriRuntime()) {
    return invoke<TableCompareResult>('compare_table_files_cmd', {
      leftPath,
      rightPath,
      options,
    });
  }
  const [lDoc, rDoc] = await Promise.all([readTextFileWeb(leftPath), readTextFileWeb(rightPath)]);
  const isJson = leftPath.toLowerCase().endsWith('.json') || rightPath.toLowerCase().endsWith('.json');
  return compareTableTextsWeb(lDoc.content, rDoc.content, isJson, options);
}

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
  return compareTableTextsWeb(leftText, rightText, isJson, options);
}

export async function scanHexDiff(leftPath: string, rightPath: string): Promise<HexScanSummary> {
  if (isTauriRuntime()) {
    return invoke<HexScanSummary>('scan_hex_diff_cmd', { leftPath, rightPath });
  }
  return scanHexDiffWeb(leftPath, rightPath);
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
  return readHexPageWeb(leftPath, rightPath, offset, pageSize);
}

export async function findHexPattern(
  path: string,
  pattern: number[],
  startOffset: number,
): Promise<number | null> {
  if (isTauriRuntime()) {
    return invoke<number | null>('find_hex_pattern_cmd', { path, pattern, startOffset });
  }
  const page = await readHexPageWeb(path, path, startOffset, 1024 * 1024);
  const bytes = page.leftBytes;
  for (let i = 0; i <= bytes.length - pattern.length; i++) {
    let ok = true;
    for (let j = 0; j < pattern.length; j++) {
      if (bytes[i + j] !== pattern[j]) {
        ok = false;
        break;
      }
    }
    if (ok) return startOffset + i;
  }
  return null;
}

export async function patchHexFile(path: string, patches: HexBytePatch[]): Promise<number> {
  if (isTauriRuntime()) {
    return invoke<number>('patch_hex_file_cmd', { path, patches });
  }
  return patchHexFileWeb(path, patches);
}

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
  return compareImagesWeb(leftPath, rightPath, tolerance, ignoreAlpha);
}

export async function saveExportReport(
  defaultFileName: string,
  content: string,
  filterName = 'HTML Report',
  extensions = ['html'],
): Promise<string | null> {
  if (isTauriRuntime()) {
    const target = await saveFileDialog('导出对比报告 / Export Report', defaultFileName, filterName, extensions);
    if (!target) return null;
    return invoke<string>('write_report_file_cmd', { path: target, content });
  }
  const mime = extensions.includes('csv')
    ? 'text/csv'
    : extensions.includes('patch') || extensions.includes('diff')
      ? 'text/plain'
      : 'text/html';
  return downloadOrSaveReportWeb(defaultFileName, content, mime);
}

export async function formatStructuredText(
  text: string,
  kind: string,
  sortKeys = false,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('format_structured_text_cmd', { text, kind, sortKeys });
  }
  return formatStructuredTextWeb(text, kind, sortKeys);
}

export async function renamePath(src: string, newName: string): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('rename_path_cmd', { src, newName });
  }
  throw new Error('本地文件重命名需在桌面客户端中执行');
}

export async function createDirPath(parent: string, dirName: string): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('create_dir_path_cmd', { parent, dirName });
  }
  throw new Error('新建文件夹需在桌面客户端中执行');
}

export async function exportFolderDiffCsv(result: FolderCompareResult): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_folder_diff_csv_cmd', { result });
  }
  return exportFolderDiffCsvWeb(result);
}

export async function findDuplicateFiles(root: string): Promise<DuplicateGroup[]> {
  if (isTauriRuntime()) {
    return invoke<DuplicateGroup[]>('find_duplicate_files_cmd', { root });
  }
  return findDuplicateFilesWeb(root);
}

export async function inspectGitRepo(path: string): Promise<GitRepoInfo> {
  if (isTauriRuntime()) {
    return invoke<GitRepoInfo>('inspect_git_repo_cmd', { path });
  }
  return inspectGitRepoWeb(path);
}

export async function compareGitRefs(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): Promise<GitCompareResult> {
  if (isTauriRuntime()) {
    return invoke<GitCompareResult>('compare_git_refs_cmd', { repoRoot, leftRef, rightRef });
  }
  return compareGitRefsWeb(repoRoot, leftRef, rightRef);
}

export async function compareGitCommit(
  repoRoot: string,
  commitHash: string,
): Promise<GitCompareResult> {
  if (isTauriRuntime()) {
    return invoke<GitCompareResult>('compare_git_commit_cmd', { repoRoot, commitHash });
  }
  return compareGitCommitWeb(repoRoot, commitHash);
}

export async function readGitFileContent(
  repoRoot: string,
  gitRef: string,
  relPath: string,
): Promise<TextFileDocument> {
  if (isTauriRuntime()) {
    return invoke<TextFileDocument>('read_git_file_content_cmd', { repoRoot, gitRef, relPath });
  }
  return readGitFileContentWeb(repoRoot, gitRef, relPath);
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
  return getGitFileHistoryWeb(repoRoot, relPath, maxCount);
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
  return getGitFileBlameWeb(repoRoot, gitRef, relPath);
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
  return readGitConflictStagesWeb(repoRoot, relPath);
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
  checkoutGitFileWeb(repoRoot, sourceRef, relPath);
}

export async function exportGitDiffPatch(
  repoRoot: string,
  leftRef: string,
  rightRef: string,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_git_diff_patch_cmd', { repoRoot, leftRef, rightRef });
  }
  return exportGitDiffPatchWeb(repoRoot, leftRef, rightRef);
}

export async function exportGitDiffHtml(
  repoRoot: string,
  result: GitCompareResult,
): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('export_git_diff_html_cmd', { repoRoot, result });
  }
  return exportGitDiffHtmlWeb(repoRoot, result);
}

export async function configureGitExternalTool(exePath?: string | null): Promise<string> {
  if (isTauriRuntime()) {
    return invoke<string>('configure_git_external_tool_cmd', { exePath: exePath ?? null });
  }
  return configureGitExternalToolWeb(exePath);
}

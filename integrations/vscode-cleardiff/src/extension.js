'use strict';

const path = require('node:path');
const vscode = require('vscode');
const {
  resolveClearDiffBinary,
  writeSafeTempFile,
  cleanupTempFiles,
  extractGitHeadToTempFile,
  extractGitConflictStagesToTempFiles,
  launchClearDiff,
} = require('./launcher');

/** @type {Set<string>} */
const createdTempFiles = new Set();

/** @type {string | null} */
let selectedLeftPath = null;

/**
 * Extracts a local filesystem path from a VS Code URI or falls back to the
 * currently active text editor.
 *
 * @param {vscode.Uri | undefined} uri
 * @returns {string | null}
 */
function resolveLocalPath(uri) {
  const candidate = uri || (vscode.window.activeTextEditor && vscode.window.activeTextEditor.document.uri);
  if (!candidate || candidate.scheme !== 'file' || !candidate.fsPath) {
    return null;
  }
  return candidate.fsPath;
}

/**
 * Reads user configuration and resolves the ClearDiff binary path.
 * Shows an actionable notification if ClearDiff cannot be located.
 *
 * @returns {Promise<{ executablePath: string, extraArgs: string[] } | null>}
 */
async function resolveConfiguredLauncher() {
  const config = vscode.workspace.getConfiguration('cleardiff');
  const configuredPath = config.get('executablePath', '');
  const extraArgs = config.get('extraArgs', []);

  const result = resolveClearDiffBinary({ configuredPath });
  if (!result.found || !result.executablePath) {
    const action = await vscode.window.showErrorMessage(
      result.error || 'ClearDiff executable not found.',
      'Open Settings'
    );
    if (action === 'Open Settings') {
      await vscode.commands.executeCommand('workbench.action.openSettings', 'cleardiff.executablePath');
    }
    return null;
  }
  return {
    executablePath: result.executablePath,
    extraArgs: Array.isArray(extraArgs) ? extraArgs : [],
  };
}

/**
 * Launches ClearDiff with the supplied local paths and reports any launch error.
 *
 * @param {string[]} targetPaths
 */
async function openInClearDiff(targetPaths) {
  const resolved = await resolveConfiguredLauncher();
  if (!resolved) {
    return;
  }
  try {
    await launchClearDiff(resolved.executablePath, targetPaths, {
      extraArgs: resolved.extraArgs,
    });
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    await vscode.window.showErrorMessage(`Failed to launch ClearDiff: ${msg}`);
  }
}

/**
 * @param {vscode.ExtensionContext} context
 */
function activate(context) {
  const setSelectedContext = (hasSelection) =>
    vscode.commands.executeCommand('setContext', 'cleardiff.hasSelectedForCompare', Boolean(hasSelection));

  setSelectedContext(Boolean(selectedLeftPath));

  const selectForCompare = vscode.commands.registerCommand('cleardiff.selectForCompare', async (uri) => {
    const filePath = resolveLocalPath(uri);
    if (!filePath) {
      await vscode.window.showWarningMessage('Select a local file or folder first.');
      return;
    }
    selectedLeftPath = filePath;
    await setSelectedContext(true);
    vscode.window.setStatusBarMessage(
      `ClearDiff: Selected "${path.basename(filePath)}" as left side`,
      5000
    );
  });

  const compareWithSelected = vscode.commands.registerCommand('cleardiff.compareWithSelected', async (uri) => {
    if (!selectedLeftPath) {
      await vscode.window.showWarningMessage('Use "ClearDiff: Select for Compare" on a file or folder first.');
      return;
    }
    const rightPath = resolveLocalPath(uri);
    if (!rightPath) {
      await vscode.window.showWarningMessage('Select a local target file or folder to compare.');
      return;
    }
    await openInClearDiff([selectedLeftPath, rightPath]);
  });

  const compareSelectedPair = vscode.commands.registerCommand(
    'cleardiff.compareSelectedPair',
    async (uri, selectedUris) => {
      const list = Array.isArray(selectedUris) && selectedUris.length > 0
        ? selectedUris
        : (uri ? [uri] : []);
      const localPaths = list
        .filter((u) => u && u.scheme === 'file' && u.fsPath)
        .map((u) => u.fsPath);

      if (localPaths.length === 2 || localPaths.length === 3) {
        await openInClearDiff(localPaths);
        return;
      }

      if (localPaths.length === 1 && selectedLeftPath && selectedLeftPath !== localPaths[0]) {
        await openInClearDiff([selectedLeftPath, localPaths[0]]);
        return;
      }

      await vscode.window.showInformationMessage(
        'Select 2 files/folders (or 3 for 3-way merge) in the Explorer, or use "Select for Compare" first.'
      );
    }
  );

  const compareWithActiveEditor = vscode.commands.registerCommand(
    'cleardiff.compareWithActiveEditor',
    async (uri) => {
      const editorUri = vscode.window.activeTextEditor && vscode.window.activeTextEditor.document.uri;
      if (!editorUri || editorUri.scheme !== 'file' || !editorUri.fsPath) {
        await vscode.window.showWarningMessage('Open a saved local file in the active editor first.');
        return;
      }
      const otherPath = resolveLocalPath(uri);
      if (!otherPath) {
        await vscode.window.showWarningMessage('Select a local file to compare with the active editor.');
        return;
      }
      await openInClearDiff([otherPath, editorUri.fsPath]);
    }
  );

  const compareWithClipboard = vscode.commands.registerCommand(
    'cleardiff.compareWithClipboard',
    async (uri) => {
      const targetPath = resolveLocalPath(uri);
      if (!targetPath) {
        await vscode.window.showWarningMessage('Open or select a local file to compare with the clipboard.');
        return;
      }
      const clipboardText = await vscode.env.clipboard.readText();
      if (!clipboardText) {
        await vscode.window.showWarningMessage('Clipboard is empty.');
        return;
      }
      try {
        const tempPath = writeSafeTempFile({
          content: clipboardText,
          prefix: 'clipboard',
          referencePath: targetPath,
        });
        createdTempFiles.add(tempPath);
        await openInClearDiff([tempPath, targetPath]);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        await vscode.window.showErrorMessage(`Failed to prepare clipboard comparison: ${msg}`);
      }
    }
  );

  const compareWithGitHead = vscode.commands.registerCommand(
    'cleardiff.compareWithGitHead',
    async (uri) => {
      const targetPath = resolveLocalPath(uri);
      if (!targetPath) {
        await vscode.window.showWarningMessage('Open or select a local file inside a Git repository.');
        return;
      }
      try {
        const { tempPath } = await extractGitHeadToTempFile(targetPath);
        createdTempFiles.add(tempPath);
        await openInClearDiff([tempPath, targetPath]);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        await vscode.window.showErrorMessage(`Unable to compare with Git HEAD: ${msg}`);
      }
    }
  );

  const mergeConflict3Way = vscode.commands.registerCommand(
    'cleardiff.mergeConflict3Way',
    async (uri) => {
      // Support both Explorer/Editor URIs and SCM SourceControlResourceState objects
      const resolvedUri = (uri && uri.resourceUri) ? uri.resourceUri : uri;
      const targetPath = resolveLocalPath(resolvedUri);
      if (!targetPath) {
        await vscode.window.showWarningMessage('Open or select a conflicted local file inside a Git repository.');
        return;
      }
      try {
        const extracted = await extractGitConflictStagesToTempFiles(targetPath);
        for (const tempPath of extracted.tempFiles) {
          createdTempFiles.add(tempPath);
        }
        await openInClearDiff([
          extracted.oursPath,
          extracted.theirsPath,
          extracted.basePath,
          extracted.outputPath,
        ]);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        await vscode.window.showErrorMessage(`Unable to launch 3-way Git merge: ${msg}`);
      }
    }
  );

  const openSettings = vscode.commands.registerCommand('cleardiff.openSettings', async () => {
    await vscode.commands.executeCommand('workbench.action.openSettings', 'cleardiff');
  });

  context.subscriptions.push(
    selectForCompare,
    compareWithSelected,
    compareSelectedPair,
    compareWithActiveEditor,
    compareWithClipboard,
    compareWithGitHead,
    mergeConflict3Way,
    openSettings
  );
}

function deactivate() {
  cleanupTempFiles(createdTempFiles);
  createdTempFiles.clear();
  selectedLeftPath = null;
}

module.exports = {
  activate,
  deactivate,
};

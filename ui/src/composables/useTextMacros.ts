import { ref, type Ref } from 'vue';
import { localizeDisplayText, t } from '../i18n';
import { appPrompt } from './useAppDialog';
import {
  applyBuiltinTextMacroStep,
  useEditorMacros,
  type EditorMacro,
  type EditorMacroStep,
  type MacroStorageLike,
} from './useEditorMacros';
import type { ExtendedDiffHunk, ExtendedDiffRow } from '../utils/movedBlocks';

export interface UseTextMacrosDeps {
  leftText: Ref<string>;
  rightText: Ref<string>;
  leftDirty: Ref<boolean>;
  rightDirty: Ref<boolean>;
  leftLocked: Ref<boolean>;
  rightLocked: Ref<boolean>;
  computing: Ref<boolean>;
  getActiveRow: () => ExtendedDiffRow | null;
  getHunkById: () => Map<number, ExtendedDiffHunk>;
  jumpHunk: (step: 1 | -1) => void;
  copyHunk: (hunk: ExtendedDiffHunk, direction: 'lr' | 'rl') => void;
  copySingleLine: (row: ExtendedDiffRow, direction: 'lr' | 'rl') => void;
  toggleBookmark: (side: 'left' | 'right', line: number) => void;
  toggleBookmarkAtActiveRow: () => void;
  pushUndo: () => void;
  computeDiff: () => Promise<void>;
  notify: (msg: string, level?: 'info' | 'success' | 'error') => void;
  closePopover?: () => void;
  storage?: MacroStorageLike | null;
  storageKey?: string;
}

export interface TextMacrosController {
  isRecording: Ref<boolean>;
  isPlaying: Ref<boolean>;
  currentSteps: Ref<EditorMacroStep[]>;
  macros: Ref<EditorMacro[]>;
  recordStepIfActive: (step: EditorMacroStep) => void;
  startRecording: () => void;
  cancelRecording: () => void;
  stopAndSave: () => Promise<void>;
  playMacro: (name: string) => Promise<void>;
  deleteMacro: (name: string) => boolean;
}

/**
 * Encapsulates text-compare macro recording, naming, persistence, and step-by-step
 * playback across diff navigation, hunk/line copy, bookmarks, and text transforms.
 */
export function useTextMacros(deps: UseTextMacrosDeps): TextMacrosController {
  const editorMacros = useEditorMacros({
    storage: deps.storage,
    storageKey: deps.storageKey,
  });
  const isPlaying = ref(false);

  function recordStepIfActive(step: EditorMacroStep): void {
    if (!isPlaying.value && editorMacros.isRecording.value) {
      editorMacros.recordStep(step);
    }
  }

  function startRecording(): void {
    editorMacros.startRecording();
    deps.closePopover?.();
  }

  function cancelRecording(): void {
    editorMacros.cancelRecording();
  }

  async function stopAndSave(): Promise<void> {
    if (!editorMacros.isRecording.value) return;
    if (editorMacros.currentSteps.value.length === 0) {
      editorMacros.cancelRecording();
      return;
    }
    const entered = await appPrompt(t('text.proEditor.macroNamePrompt'), {
      title: t('text.proEditor.macros'),
      confirmText: t('confirm'),
    });
    if (entered && entered.trim()) {
      editorMacros.stopRecording(entered.trim());
    } else {
      editorMacros.cancelRecording();
    }
  }

  async function playMacro(name: string): Promise<void> {
    if (isPlaying.value || deps.computing.value) return;
    deps.closePopover?.();
    isPlaying.value = true;
    try {
      const result = await editorMacros.playMacro(name, async (step) => {
        switch (step.type) {
          case 'nextDiff':
            deps.jumpHunk(1);
            return true;
          case 'prevDiff':
            deps.jumpHunk(-1);
            return true;
          case 'copyLeftToRight': {
            const row = deps.getActiveRow();
            if (!row) return true;
            const hunk = row.hunkId != null ? deps.getHunkById().get(row.hunkId) : null;
            if (hunk) deps.copyHunk(hunk, 'lr');
            else deps.copySingleLine(row, 'lr');
            return true;
          }
          case 'copyRightToLeft': {
            const row = deps.getActiveRow();
            if (!row) return true;
            const hunk = row.hunkId != null ? deps.getHunkById().get(row.hunkId) : null;
            if (hunk) deps.copyHunk(hunk, 'rl');
            else deps.copySingleLine(row, 'rl');
            return true;
          }
          case 'toggleBookmark':
            if (step.side && typeof step.line === 'number') {
              deps.toggleBookmark(step.side, step.line);
            } else {
              deps.toggleBookmarkAtActiveRow();
            }
            return true;
          case 'trimTrailing':
          case 'sortLines':
          case 'replaceRegex':
          case 'transformLine': {
            const applyLeft = (!step.side || step.side === 'left') && !deps.leftLocked.value;
            const applyRight = (!step.side || step.side === 'right') && !deps.rightLocked.value;
            const nextLeft = applyLeft
              ? applyBuiltinTextMacroStep(deps.leftText.value, step)
              : deps.leftText.value;
            const nextRight = applyRight
              ? applyBuiltinTextMacroStep(deps.rightText.value, step)
              : deps.rightText.value;
            if (nextLeft !== deps.leftText.value || nextRight !== deps.rightText.value) {
              deps.pushUndo();
              if (nextLeft !== deps.leftText.value) {
                deps.leftText.value = nextLeft;
                deps.leftDirty.value = true;
              }
              if (nextRight !== deps.rightText.value) {
                deps.rightText.value = nextRight;
                deps.rightDirty.value = true;
              }
              await deps.computeDiff();
            }
            return true;
          }
        }
      });
      if (result.error) {
        deps.notify(localizeDisplayText(result.error), 'error');
      }
    } finally {
      isPlaying.value = false;
    }
  }

  function deleteMacro(name: string): boolean {
    return editorMacros.deleteMacro(name);
  }

  return {
    isRecording: editorMacros.isRecording,
    isPlaying,
    currentSteps: editorMacros.currentSteps,
    macros: editorMacros.macros,
    recordStepIfActive,
    startRecording,
    cancelRecording,
    stopAndSave,
    playMacro,
    deleteMacro,
  };
}

import { ref, type Ref } from 'vue';
import { compileSafeRegex } from '../utils/safeRegex';

export type EditorMacroActionType =
  | 'nextDiff'
  | 'prevDiff'
  | 'copyLeftToRight'
  | 'copyRightToLeft'
  | 'toggleBookmark'
  | 'replaceRegex'
  | 'trimTrailing'
  | 'sortLines'
  | 'transformLine';

export const BUILTIN_MACRO_ACTION_TYPES: readonly EditorMacroActionType[] = [
  'nextDiff',
  'prevDiff',
  'copyLeftToRight',
  'copyRightToLeft',
  'toggleBookmark',
  'replaceRegex',
  'trimTrailing',
  'sortLines',
  'transformLine',
] as const;

const VALID_ACTION_SET = new Set<string>(BUILTIN_MACRO_ACTION_TYPES);

export type LineTransformKind =
  | 'uppercase'
  | 'lowercase'
  | 'trim'
  | 'sortAsc'
  | 'sortDesc'
  | 'dedupe';

export interface EditorMacroStep {
  type: EditorMacroActionType;
  side?: 'left' | 'right';
  line?: number;
  pattern?: string;
  replacement?: string;
  flags?: string;
  transform?: LineTransformKind;
  caseInsensitive?: boolean;
  unique?: boolean;
  payload?: Record<string, unknown>;
}

export interface EditorMacro {
  id: string;
  name: string;
  steps: EditorMacroStep[];
  createdAt: number;
  updatedAt: number;
}

export interface MacroExecutionResult {
  macroName: string;
  executedSteps: number;
  stoppedEarly: boolean;
  error?: string;
}

export type MacroStepExecutor = (
  step: EditorMacroStep,
  index: number,
) => boolean | void | Promise<boolean | void>;

export interface MacroStorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface UseEditorMacrosOptions {
  storage?: MacroStorageLike | null;
  storageKey?: string;
}

export const MACRO_STORAGE_KEY = 'cleardiff.editorMacros.v1';
const MAX_MACRO_STEPS = 500;
const MAX_SAVED_MACROS = 50;
const MAX_REPEAT_COUNT = 1000;

function getDefaultStorage(): MacroStorageLike | null {
  try {
    if (typeof globalThis !== 'undefined' && 'localStorage' in globalThis && globalThis.localStorage) {
      return globalThis.localStorage;
    }
  } catch {
    // Restricted storage environment
  }
  return null;
}

function cloneStep(step: EditorMacroStep): EditorMacroStep {
  return {
    ...step,
    payload: step.payload ? { ...step.payload } : undefined,
  };
}

function isValidStep(raw: unknown): raw is EditorMacroStep {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return false;
  const obj = raw as Record<string, unknown>;
  return typeof obj.type === 'string' && VALID_ACTION_SET.has(obj.type);
}

/**
 * Pure text-buffer helper for executing built-in text transformation macro steps
 * (`replaceRegex`, `trimTrailing`, `sortLines`, `transformLine`).
 */
export function applyBuiltinTextMacroStep(text: string, step: EditorMacroStep): string {
  const eol = text.includes('\r\n') ? '\r\n' : '\n';
  const normalized = text.replace(/\r\n/g, '\n');

  switch (step.type) {
    case 'trimTrailing': {
      return normalized
        .split('\n')
        .map((line) => line.replace(/[ \t]+$/, ''))
        .join(eol);
    }
    case 'sortLines': {
      const ci = Boolean(step.caseInsensitive);
      const desc = step.transform === 'sortDesc';
      const lines = normalized.split('\n');
      lines.sort((a, b) => {
        const cmp = ci ? a.toLowerCase().localeCompare(b.toLowerCase()) : a.localeCompare(b);
        return desc ? -cmp : cmp;
      });
      if (step.unique || step.transform === 'dedupe') {
        const seen = new Set<string>();
        const deduped = lines.filter((line) => {
          const key = ci ? line.toLowerCase() : line;
          if (seen.has(key)) return false;
          seen.add(key);
          return true;
        });
        return deduped.join(eol);
      }
      return lines.join(eol);
    }
    case 'replaceRegex': {
      const pattern = step.pattern ?? '';
      if (!pattern) return text;
      const rawFlags = step.flags ?? 'g';
      const safeFlags = rawFlags.replace(/[^gimsu]/g, '') || 'g';
      const compiled = compileSafeRegex(pattern, safeFlags);
      if (!compiled) {
        throw new Error('正则表达式无效或复杂度过高 / Invalid or unsafe regular expression');
      }
      const replacement = step.replacement ?? '';
      return normalized.replace(compiled, replacement).replace(/\n/g, eol);
    }
    case 'transformLine': {
      const lines = normalized.split('\n');
      const applyTransform = (line: string): string => {
        switch (step.transform) {
          case 'uppercase':
            return line.toUpperCase();
          case 'lowercase':
            return line.toLowerCase();
          case 'trim':
            return line.trim();
          default:
            return line;
        }
      };
      if (typeof step.line === 'number' && Number.isInteger(step.line) && step.line >= 1) {
        const idx = step.line - 1;
        if (idx < lines.length) {
          lines[idx] = applyTransform(lines[idx]);
        }
        return lines.join(eol);
      }
      return lines.map(applyTransform).join(eol);
    }
    default:
      return text;
  }
}

export interface EditorMacrosApi {
  isRecording: Ref<boolean>;
  currentSteps: Ref<EditorMacroStep[]>;
  macros: Ref<EditorMacro[]>;
  startRecording(): void;
  cancelRecording(): void;
  recordStep(step: EditorMacroStep): boolean;
  stopRecording(name: string): EditorMacro | null;
  playMacro(
    name: string,
    executor: MacroStepExecutor,
    repeat?: number,
  ): Promise<MacroExecutionResult>;
  getMacro(name: string): EditorMacro | null;
  deleteMacro(name: string): boolean;
  renameMacro(oldName: string, newName: string): boolean;
  saveMacros(): boolean;
  loadMacros(): EditorMacro[];
}

export function useEditorMacros(options: UseEditorMacrosOptions = {}): EditorMacrosApi {
  const storage = options.storage !== undefined ? options.storage : getDefaultStorage();
  const storageKey = options.storageKey ?? MACRO_STORAGE_KEY;

  const isRecording = ref(false);
  const currentSteps = ref<EditorMacroStep[]>([]);
  const macros = ref<EditorMacro[]>([]);

  function loadMacros(): EditorMacro[] {
    if (!storage) return macros.value;
    try {
      const raw = storage.getItem(storageKey);
      if (!raw) {
        macros.value = [];
        return macros.value;
      }
      const parsed: unknown = JSON.parse(raw);
      if (!Array.isArray(parsed)) {
        macros.value = [];
        return macros.value;
      }
      const loaded: EditorMacro[] = [];
      for (const item of parsed) {
        if (!item || typeof item !== 'object' || Array.isArray(item)) continue;
        const obj = item as Record<string, unknown>;
        const name = typeof obj.name === 'string' ? obj.name.trim() : '';
        if (!name || !Array.isArray(obj.steps)) continue;
        const validSteps = obj.steps.filter(isValidStep).slice(0, MAX_MACRO_STEPS).map(cloneStep);
        if (validSteps.length === 0) continue;
        loaded.push({
          id: typeof obj.id === 'string' && obj.id ? obj.id : `macro_${loaded.length + 1}`,
          name,
          steps: validSteps,
          createdAt: typeof obj.createdAt === 'number' ? obj.createdAt : Date.now(),
          updatedAt: typeof obj.updatedAt === 'number' ? obj.updatedAt : Date.now(),
        });
        if (loaded.length >= MAX_SAVED_MACROS) break;
      }
      macros.value = loaded;
      return loaded;
    } catch {
      macros.value = [];
      return [];
    }
  }

  function saveMacros(): boolean {
    if (!storage) return false;
    try {
      const trimmed = macros.value.slice(0, MAX_SAVED_MACROS);
      if (trimmed.length === 0) {
        storage.removeItem(storageKey);
      } else {
        storage.setItem(storageKey, JSON.stringify(trimmed));
      }
      return true;
    } catch {
      return false;
    }
  }

  function startRecording(): void {
    currentSteps.value = [];
    isRecording.value = true;
  }

  function cancelRecording(): void {
    isRecording.value = false;
    currentSteps.value = [];
  }

  function recordStep(step: EditorMacroStep): boolean {
    if (!isRecording.value) return false;
    if (!isValidStep(step)) return false;
    if (currentSteps.value.length >= MAX_MACRO_STEPS) return false;
    currentSteps.value = [...currentSteps.value, cloneStep(step)];
    return true;
  }

  function stopRecording(name: string): EditorMacro | null {
    isRecording.value = false;
    const cleanName = name.trim();
    const recorded = currentSteps.value.map(cloneStep);
    currentSteps.value = [];
    if (!cleanName || recorded.length === 0) return null;

    const now = Date.now();
    const existingIdx = macros.value.findIndex((m) => m.name === cleanName);
    let saved: EditorMacro;
    if (existingIdx >= 0) {
      saved = {
        ...macros.value[existingIdx],
        steps: recorded,
        updatedAt: now,
      };
      const copy = [...macros.value];
      copy[existingIdx] = saved;
      macros.value = copy;
    } else {
      saved = {
        id: `macro_${now}_${Math.random().toString(36).slice(2, 8)}`,
        name: cleanName,
        steps: recorded,
        createdAt: now,
        updatedAt: now,
      };
      macros.value = [saved, ...macros.value].slice(0, MAX_SAVED_MACROS);
    }
    saveMacros();
    return saved;
  }

  function getMacro(name: string): EditorMacro | null {
    const clean = name.trim();
    return macros.value.find((m) => m.name === clean) ?? null;
  }

  async function playMacro(
    name: string,
    executor: MacroStepExecutor,
    repeat = 1,
  ): Promise<MacroExecutionResult> {
    const macro = getMacro(name);
    if (!macro) {
      return {
        macroName: name,
        executedSteps: 0,
        stoppedEarly: true,
        error: `未找到宏 / Macro not found: ${name}`,
      };
    }

    const times = Math.max(1, Math.min(MAX_REPEAT_COUNT, Math.floor(repeat)));
    let executedSteps = 0;

    try {
      for (let r = 0; r < times; r++) {
        for (let i = 0; i < macro.steps.length; i++) {
          const cont = await executor(cloneStep(macro.steps[i]), executedSteps);
          executedSteps++;
          if (cont === false) {
            return {
              macroName: macro.name,
              executedSteps,
              stoppedEarly: true,
            };
          }
        }
      }
      return {
        macroName: macro.name,
        executedSteps,
        stoppedEarly: false,
      };
    } catch (err) {
      return {
        macroName: macro.name,
        executedSteps,
        stoppedEarly: true,
        error: err instanceof Error ? err.message : String(err),
      };
    }
  }

  function deleteMacro(name: string): boolean {
    const clean = name.trim();
    const next = macros.value.filter((m) => m.name !== clean);
    if (next.length === macros.value.length) return false;
    macros.value = next;
    saveMacros();
    return true;
  }

  function renameMacro(oldName: string, newName: string): boolean {
    const from = oldName.trim();
    const to = newName.trim();
    if (!from || !to || from === to) return false;
    if (macros.value.some((m) => m.name === to)) return false;
    const idx = macros.value.findIndex((m) => m.name === from);
    if (idx < 0) return false;
    const copy = [...macros.value];
    copy[idx] = { ...copy[idx], name: to, updatedAt: Date.now() };
    macros.value = copy;
    saveMacros();
    return true;
  }

  loadMacros();

  return {
    isRecording,
    currentSteps,
    macros,
    startRecording,
    cancelRecording,
    recordStep,
    stopRecording,
    playMacro,
    getMacro,
    deleteMacro,
    renameMacro,
    saveMacros,
    loadMacros,
  };
}

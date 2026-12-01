import { ref } from 'vue';

export type AppDialogKind = 'confirm' | 'prompt' | 'alert';

export interface AppConfirmOptions {
  title?: string;
  confirmText?: string;
  cancelText?: string;
  danger?: boolean;
}

export interface AppPromptOptions {
  title?: string;
  defaultValue?: string;
  placeholder?: string;
  confirmText?: string;
  cancelText?: string;
  multiline?: boolean;
}

export interface AppAlertOptions {
  title?: string;
  confirmText?: string;
}

export interface ActiveAppDialog {
  id: number;
  kind: AppDialogKind;
  title?: string;
  message: string;
  confirmText?: string;
  cancelText?: string;
  danger?: boolean;
  defaultValue?: string;
  placeholder?: string;
  multiline?: boolean;
  resolve: (value: boolean | string | null | void) => void;
}

let nextDialogId = 1;
const queue: ActiveAppDialog[] = [];
export const activeAppDialog = ref<ActiveAppDialog | null>(null);

function pumpQueue() {
  if (activeAppDialog.value || queue.length === 0) return;
  activeAppDialog.value = queue.shift() ?? null;
}

export function resolveActiveAppDialog(value: boolean | string | null | void) {
  const current = activeAppDialog.value;
  if (!current) return;
  activeAppDialog.value = null;
  current.resolve(value);
  pumpQueue();
}

export function appConfirm(message: string, options: AppConfirmOptions = {}): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    queue.push({
      id: nextDialogId++,
      kind: 'confirm',
      title: options.title,
      message,
      confirmText: options.confirmText,
      cancelText: options.cancelText,
      danger: Boolean(options.danger),
      resolve: (v) => resolve(Boolean(v)),
    });
    pumpQueue();
  });
}

export function appPrompt(
  message: string,
  defaultValueOrOptions?: string | AppPromptOptions,
  extraOptions?: AppPromptOptions,
): Promise<string | null> {
  const opts: AppPromptOptions =
    typeof defaultValueOrOptions === 'string'
      ? { ...extraOptions, defaultValue: defaultValueOrOptions }
      : { ...(defaultValueOrOptions ?? {}), ...(extraOptions ?? {}) };

  return new Promise<string | null>((resolve) => {
    queue.push({
      id: nextDialogId++,
      kind: 'prompt',
      title: opts.title,
      message,
      defaultValue: opts.defaultValue ?? '',
      placeholder: opts.placeholder ?? '',
      confirmText: opts.confirmText,
      cancelText: opts.cancelText,
      multiline: Boolean(opts.multiline),
      resolve: (v) => resolve(typeof v === 'string' ? v : null),
    });
    pumpQueue();
  });
}

export function appAlert(message: string, options: AppAlertOptions = {}): Promise<void> {
  return new Promise<void>((resolve) => {
    queue.push({
      id: nextDialogId++,
      kind: 'alert',
      title: options.title,
      message,
      confirmText: options.confirmText,
      resolve: () => resolve(),
    });
    pumpQueue();
  });
}

import { onBeforeUnmount, ref, watch, type Ref } from 'vue';
import { isTauriRuntime, listPathCompletions } from '../api/ipc';

let datalistSeq = 0;

/**
 * Debounced, race-safe local filesystem path autocomplete backed by `list_path_completions_cmd`.
 * Returns a unique `<datalist>` id and reactive `suggestions` array.
 */
export function usePathAutocomplete(inputRef: Ref<string>, delayMs = 150) {
  const listId = `cd-path-dl-${++datalistSeq}`;
  const suggestions = ref<string[]>([]);
  let timer: number | null = null;
  let reqSeq = 0;

  watch(inputRef, (val) => {
    if (!isTauriRuntime()) return;
    if (timer !== null) {
      window.clearTimeout(timer);
      timer = null;
    }
    const trimmed = (val ?? '').trim();
    if (!trimmed || trimmed.length < 2) {
      suggestions.value = [];
      return;
    }
    const seq = ++reqSeq;
    timer = window.setTimeout(async () => {
      timer = null;
      const items = await listPathCompletions(trimmed).catch(() => []);
      if (seq === reqSeq) {
        suggestions.value = items;
      }
    }, delayMs);
  });

  onBeforeUnmount(() => {
    if (timer !== null) {
      window.clearTimeout(timer);
      timer = null;
    }
  });

  return { listId, suggestions };
}

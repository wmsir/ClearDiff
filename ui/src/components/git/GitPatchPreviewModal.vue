<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import { saveExportReport, writeClipboardText } from '../../api/ipc';
import { parseGitUnifiedDiff, type ParsedGitFileDiff } from '../../composables/useGitDiffHelpers';

const props = defineProps<{
  title: string;
  patchText: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const selectedIdx = ref(0);

const files = computed<ParsedGitFileDiff[]>(() => parseGitUnifiedDiff(props.patchText));

watch(
  () => props.patchText,
  () => {
    selectedIdx.value = 0;
  },
);

const selectedFile = computed<ParsedGitFileDiff | null>(() => {
  if (files.value.length === 0) return null;
  return files.value[Math.min(selectedIdx.value, files.value.length - 1)] ?? null;
});

function selectFile(idx: number) {
  selectedIdx.value = idx;
}

async function copyPatch() {
  if (!props.patchText) return;
  try {
    await writeClipboardText(props.patchText);
    emit('notify', tr('已复制完整补丁文本到剪贴板', 'Copied unified patch to clipboard'), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function exportPatch() {
  if (!props.patchText) return;
  try {
    const saved = await saveExportReport('review-diff.patch', props.patchText, 'Unified Patch', [
      'patch',
      'diff',
    ]);
    if (saved) {
      emit('notify', `${tr('已导出补丁文件', 'Exported patch file')}: ${saved}`, 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function onGlobalKeydown(ev: KeyboardEvent) {
  if (ev.key === 'Escape') {
    ev.stopPropagation();
    emit('close');
  }
}

onMounted(() => {
  window.addEventListener('keydown', onGlobalKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onGlobalKeydown);
});
</script>

<template>
  <div
    class="modal-backdrop"
    data-testid="git-external-patch-modal"
    @mousedown.self="emit('close')"
  >
    <div
      class="modal-card git-patch-modal"
      role="dialog"
      aria-modal="true"
      :aria-label="title"
    >
      <div class="modal-header">
        <div class="git-patch-head-left">
          <Icon name="patchApply" :size="15" />
          <strong class="git-patch-title" :title="title">{{ title }}</strong>
          <span class="stat-pill blue">{{ files.length }} {{ tr('文件', 'files') }}</span>
        </div>
        <button
          type="button"
          class="btn ghost sm"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>

      <div class="git-patch-body">
        <aside v-if="files.length > 0" class="git-patch-sidebar">
          <button
            v-for="(f, idx) in files"
            :key="`${f.newPath}-${idx}`"
            type="button"
            class="git-patch-file-btn"
            :class="{ active: selectedIdx === idx }"
            @click="selectFile(idx)"
          >
            <span class="mono git-patch-fname" :title="f.newPath">{{ f.newPath }}</span>
            <span class="git-patch-fstats mono">
              <span v-if="f.additions" class="git-s-add">+{{ f.additions }}</span>
              <span v-if="f.deletions" class="git-s-del">-{{ f.deletions }}</span>
            </span>
          </button>
        </aside>

        <div class="git-patch-content mono">
          <template v-if="selectedFile">
            <div class="git-patch-file-hdr">
              <strong>{{ selectedFile.oldPath }} → {{ selectedFile.newPath }}</strong>
              <span class="stat-pill green">+{{ selectedFile.additions }}</span>
              <span class="stat-pill red">-{{ selectedFile.deletions }}</span>
            </div>
            <div v-if="selectedFile.isBinary" class="git-patch-empty">
              {{ tr('该条目为二进制文件差异', 'Binary file diff') }}
            </div>
            <div
              v-for="(hunk, hIdx) in selectedFile.hunks"
              :key="`${hIdx}-${hunk.header}`"
              class="git-patch-hunk"
            >
              <div class="git-patch-hunk-hdr">{{ hunk.header }}</div>
              <div
                v-for="(ln, lIdx) in hunk.lines"
                :key="lIdx"
                class="git-patch-line"
                :class="`pl-${ln.kind}`"
              >
                <span class="git-pl-ln">{{ ln.oldLineNo ?? '' }}</span>
                <span class="git-pl-ln">{{ ln.newLineNo ?? '' }}</span>
                <span class="git-pl-sig">{{
                  ln.kind === 'add' ? '+' : ln.kind === 'remove' ? '-' : ' '
                }}</span>
                <span class="git-pl-txt">{{ ln.text }}</span>
              </div>
            </div>
          </template>
          <pre v-else class="git-patch-raw">{{ patchText }}</pre>
        </div>
      </div>

      <div class="modal-footer">
        <button type="button" class="btn" @click="copyPatch">
          <Icon name="copy" :size="13" /> {{ tr('复制补丁', 'Copy Patch') }}
        </button>
        <button type="button" class="btn" @click="exportPatch">
          <Icon name="export" :size="13" /> {{ tr('导出 .patch', 'Export .patch') }}
        </button>
        <div style="flex: 1" />
        <button type="button" class="btn primary" @click="emit('close')">
          {{ t('close') }}
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.git-patch-modal {
  width: min(980px, 94vw);
  height: min(82vh, 720px);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.git-patch-head-left {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  overflow: hidden;
}
.git-patch-title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-patch-body {
  flex: 1;
  min-height: 0;
  display: flex;
  overflow: hidden;
  background: var(--bg-panel);
}
.git-patch-sidebar {
  width: 260px;
  min-width: 200px;
  border-right: 1px solid var(--border);
  overflow-y: auto;
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
}
.git-patch-file-btn {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  width: 100%;
  padding: 6px 10px;
  border: none;
  border-bottom: 1px solid var(--border-subtle);
  background: transparent;
  color: var(--text-primary);
  font-size: 11.4px;
  cursor: pointer;
  text-align: left;
}
.git-patch-file-btn:hover {
  background: var(--bg-hover);
}
.git-patch-file-btn.active {
  background: var(--accent-soft);
  color: var(--accent-text);
  font-weight: 600;
}
.git-patch-fname {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.git-patch-fstats {
  display: inline-flex;
  gap: 4px;
  font-size: 10.8px;
  flex-shrink: 0;
}
.git-s-add {
  color: var(--diff-green);
}
.git-s-del {
  color: var(--diff-red);
}
.git-patch-content {
  flex: 1;
  min-width: 0;
  overflow: auto;
  padding: 10px 12px;
  font-size: 11.6px;
  line-height: 1.48;
}
.git-patch-file-hdr {
  display: flex;
  align-items: center;
  gap: 8px;
  padding-bottom: 8px;
  margin-bottom: 8px;
  border-bottom: 1px solid var(--border);
  flex-wrap: wrap;
}
.git-patch-empty {
  padding: 24px 12px;
  text-align: center;
  color: var(--text-muted);
  font-family: var(--font-sans);
  font-size: 12px;
}
.git-patch-hunk {
  margin-bottom: 10px;
  border: 1px solid var(--border-subtle);
  border-radius: 6px;
  overflow: hidden;
}
.git-patch-hunk-hdr {
  padding: 3px 8px;
  background: var(--bg-toolbar);
  color: var(--accent-text);
  border-bottom: 1px solid var(--border-subtle);
  font-size: 11.2px;
}
.git-patch-line {
  display: flex;
  align-items: baseline;
  white-space: pre;
  padding: 0 6px;
}
.git-patch-line.pl-add {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.git-patch-line.pl-remove {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.git-pl-ln {
  width: 38px;
  text-align: right;
  padding-right: 6px;
  color: var(--text-muted);
  user-select: none;
  flex-shrink: 0;
}
.git-pl-sig {
  width: 14px;
  flex-shrink: 0;
  font-weight: 700;
}
.git-pl-txt {
  flex: 1;
  min-width: 0;
}
.git-patch-raw {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-word;
}
.mono {
  font-family: var(--font-mono);
}
</style>

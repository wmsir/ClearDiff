<script setup lang="ts">
import { computed, onBeforeUnmount, watch } from 'vue';
import { t, tr } from '../i18n';
import { writeClipboardText } from '../api/ipc';
import type { SessionKind } from '../api/types';

export interface SessionCtxMenuState {
  x: number;
  y: number;
}

const props = defineProps<{
  menu: SessionCtxMenuState | null;
  leftPath: string;
  rightPath: string;
  basePath?: string;
  canSwap?: boolean;
  canOpenText?: boolean;
  canOpenHex?: boolean;
  canOpenFolder?: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'swap'): void;
  (e: 'open-tab', kind: SessionKind, leftPath: string, rightPath: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();



const posStyle = computed(() => {
  if (!props.menu) return {};
  const maxX = Math.max(8, (typeof window !== 'undefined' ? window.innerWidth : 1200) - 230);
  const maxY = Math.max(8, (typeof window !== 'undefined' ? window.innerHeight : 800) - 240);
  return {
    left: `${Math.min(props.menu.x, maxX)}px`,
    top: `${Math.min(props.menu.y, maxY)}px`,
  };
});

async function copyPath(path: string, label: string) {
  emit('close');
  const trimmed = path.trim();
  if (!trimmed) return;
  try {
    await writeClipboardText(trimmed);
    emit('notify', t('msg.session.copiedSidePath', { label }), 'info');
  } catch {
    emit('notify', tr('复制到剪贴板失败', 'Failed to copy to clipboard'), 'error');
  }
}

function handleSwap() {
  emit('close');
  emit('swap');
}

function handleOpen(kind: SessionKind) {
  emit('close');
  if (!props.leftPath.trim() && !props.rightPath.trim()) return;
  emit('open-tab', kind, props.leftPath.trim(), props.rightPath.trim());
}

function onGlobalClick() {
  if (props.menu) emit('close');
}

function onGlobalKey(e: KeyboardEvent) {
  if (e.key === 'Escape' && props.menu) emit('close');
}

let globalListenersAttached = false;

function attachGlobalListeners() {
  if (globalListenersAttached) return;
  window.addEventListener('click', onGlobalClick);
  window.addEventListener('keydown', onGlobalKey);
  globalListenersAttached = true;
}

function detachGlobalListeners() {
  if (!globalListenersAttached) return;
  window.removeEventListener('click', onGlobalClick);
  window.removeEventListener('keydown', onGlobalKey);
  globalListenersAttached = false;
}

watch(
  () => Boolean(props.menu),
  (open) => {
    if (open) attachGlobalListeners();
    else detachGlobalListeners();
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  detachGlobalListeners();
});
</script>

<template>
  <Teleport to="body">
    <div v-if="menu" class="scm-menu" :style="posStyle" role="menu" @click.stop @contextmenu.prevent>
      <button
        v-if="leftPath.trim()"
        type="button"
        class="scm-item"
        role="menuitem"
        @click="copyPath(leftPath, tr('左侧', 'left'))"
      >
        {{ tr('复制左侧路径', 'Copy Left Path') }}
      </button>
      <button
        v-if="basePath && basePath.trim()"
        type="button"
        class="scm-item"
        role="menuitem"
        @click="copyPath(basePath, tr('基准', 'base'))"
      >
        {{ tr('复制基准路径', 'Copy Base Path') }}
      </button>
      <button
        v-if="rightPath.trim()"
        type="button"
        class="scm-item"
        role="menuitem"
        @click="copyPath(rightPath, tr('右侧', 'right'))"
      >
        {{ tr('复制右侧路径', 'Copy Right Path') }}
      </button>
      <div v-if="canSwap && (leftPath.trim() || rightPath.trim())" class="scm-sep" />
      <button
        v-if="canSwap && (leftPath.trim() || rightPath.trim())"
        type="button"
        class="scm-item"
        role="menuitem"
        @click="handleSwap"
      >
        {{ tr('交换左右两侧', 'Swap Left & Right') }}
      </button>
      <div
        v-if="(canOpenText || canOpenHex || canOpenFolder) && leftPath.trim() && rightPath.trim()"
        class="scm-sep"
      />
      <button
        v-if="canOpenText && leftPath.trim() && rightPath.trim()"
        type="button"
        class="scm-item"
        role="menuitem"
        @click="handleOpen('textCompare')"
      >
        {{ tr('用文本对比打开', 'Open in Text Compare') }}
      </button>
      <button
        v-if="canOpenHex && leftPath.trim() && rightPath.trim()"
        type="button"
        class="scm-item"
        role="menuitem"
        @click="handleOpen('hexCompare')"
      >
        {{ tr('用十六进制对比打开', 'Open in Hex Compare') }}
      </button>
      <button
        v-if="canOpenFolder && leftPath.trim() && rightPath.trim()"
        type="button"
        class="scm-item"
        role="menuitem"
        @click="handleOpen('folderCompare')"
      >
        {{ tr('用文件夹对比打开', 'Open in Folder Compare') }}
      </button>
    </div>
  </Teleport>
</template>

<style scoped>
.scm-menu {
  position: fixed;
  z-index: 950;
  min-width: 196px;
  padding: 4px;
  border-radius: 8px;
  background: var(--bg-panel);
  border: 1px solid var(--border-strong);
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 2px;
}
:global(:root[data-theme='dark']) .scm-menu {
  background: var(--bg-elevated);
}
.scm-item {
  width: 100%;
  padding: 6px 10px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-primary);
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}
.scm-item:hover {
  background: var(--bg-hover);
}
.scm-sep {
  height: 1px;
  background: var(--border);
  margin: 3px 4px;
}
</style>

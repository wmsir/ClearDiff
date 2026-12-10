<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { activeLocale } from '../i18n';
import { activeAppDialog, resolveActiveAppDialog } from '../composables/useAppDialog';

const inputValue = ref('');
const cardRef = ref<HTMLElement | null>(null);
const inputRef = ref<HTMLInputElement | HTMLTextAreaElement | null>(null);
const cancelBtnRef = ref<HTMLButtonElement | null>(null);
const confirmBtnRef = ref<HTMLButtonElement | null>(null);

const isEn = computed(() => activeLocale.value === 'en-US');

const brandName = computed(() => (isEn.value ? 'ClearDiff' : '明镜比对 ClearDiff'));

const displaySubtitle = computed(() => {
  const dlg = activeAppDialog.value;
  if (!dlg) return '';
  if (dlg.title) return dlg.title;
  if (dlg.kind === 'prompt') return isEn.value ? 'Input' : '输入';
  if (dlg.kind === 'alert') return isEn.value ? 'Notice' : '提示';
  return dlg.danger ? (isEn.value ? 'Confirm Action' : '危险操作确认') : (isEn.value ? 'Confirm' : '确认操作');
});

const confirmLabel = computed(() => {
  const dlg = activeAppDialog.value;
  if (!dlg) return '';
  if (dlg.confirmText) return dlg.confirmText;
  if (dlg.kind === 'alert') return isEn.value ? 'OK' : '我知道了';
  return isEn.value ? 'Confirm' : '确定';
});

const cancelLabel = computed(() => {
  const dlg = activeAppDialog.value;
  if (!dlg) return '';
  return dlg.cancelText || (isEn.value ? 'Cancel' : '取消');
});

watch(
  activeAppDialog,
  async (dlg) => {
    if (!dlg) return;
    inputValue.value = dlg.defaultValue ?? '';
    await nextTick();
    if (dlg.kind === 'prompt' && inputRef.value) {
      inputRef.value.focus();
      if (!dlg.multiline && inputRef.value instanceof HTMLInputElement) {
        inputRef.value.select();
      }
    } else if (dlg.danger && dlg.kind !== 'alert' && cancelBtnRef.value) {
      cancelBtnRef.value.focus();
    } else if (confirmBtnRef.value) {
      confirmBtnRef.value.focus();
    }
  },
  { immediate: true },
);

function handleConfirm() {
  const dlg = activeAppDialog.value;
  if (!dlg) return;
  if (dlg.kind === 'prompt') {
    resolveActiveAppDialog(inputValue.value);
  } else if (dlg.kind === 'confirm') {
    resolveActiveAppDialog(true);
  } else {
    resolveActiveAppDialog(undefined);
  }
}

function handleCancel() {
  const dlg = activeAppDialog.value;
  if (!dlg) return;
  if (dlg.kind === 'prompt') {
    resolveActiveAppDialog(null);
  } else if (dlg.kind === 'confirm') {
    resolveActiveAppDialog(false);
  } else {
    resolveActiveAppDialog(undefined);
  }
}

function onKeyDown(ev: KeyboardEvent) {
  const dlg = activeAppDialog.value;
  if (!dlg) return;
  if (ev.key === 'Escape') {
    ev.preventDefault();
    ev.stopPropagation();
    handleCancel();
  } else if (ev.key === 'Tab' && cardRef.value) {
    const focusables = Array.from(
      cardRef.value.querySelectorAll<HTMLElement>(
        'button:not(:disabled), input:not(:disabled), textarea:not(:disabled), select:not(:disabled), [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.offsetParent !== null);
    if (focusables.length > 0) {
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const cur = document.activeElement as HTMLElement | null;
      if (ev.shiftKey) {
        if (!cur || cur === first || !cardRef.value.contains(cur)) {
          ev.preventDefault();
          last.focus();
        }
      } else if (!cur || cur === last || !cardRef.value.contains(cur)) {
        ev.preventDefault();
        first.focus();
      }
    }
  } else if (ev.key === 'Enter') {
    const activeEl = document.activeElement;
    if (activeEl && activeEl.tagName === 'BUTTON' && cardRef.value?.contains(activeEl)) {
      return;
    }
    if (dlg.kind === 'prompt' && dlg.multiline && !(ev.ctrlKey || ev.metaKey)) {
      return;
    }
    ev.preventDefault();
    ev.stopPropagation();
    handleConfirm();
  }
}

onMounted(() => window.addEventListener('keydown', onKeyDown, true));
onBeforeUnmount(() => window.removeEventListener('keydown', onKeyDown, true));
</script>

<template>
  <Teleport to="body">
    <div
      v-if="activeAppDialog"
      class="app-dialog-backdrop"
      role="presentation"
      @mousedown.self="handleCancel"
    >
      <div
        ref="cardRef"
        class="app-dialog-card"
        :class="{ danger: activeAppDialog.danger }"
        role="alertdialog"
        aria-modal="true"
        :aria-label="`${brandName} — ${displaySubtitle}`"
      >
        <div class="app-dialog-header">
          <div class="app-dialog-brand">
            <span class="app-dialog-logo" aria-hidden="true">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none">
                <rect x="2" y="3" width="9" height="18" rx="2" fill="currentColor" opacity="0.24" stroke="currentColor" stroke-width="1.8" />
                <rect x="13" y="3" width="9" height="18" rx="2" fill="currentColor" opacity="0.12" stroke="currentColor" stroke-width="1.8" />
                <path d="M5 9h3M5 13h3M16 9h3M16 15h3" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
              </svg>
            </span>
            <span class="app-dialog-brand-name">{{ brandName }}</span>
            <span class="app-dialog-sep">·</span>
            <span class="app-dialog-subtitle">{{ displaySubtitle }}</span>
          </div>
          <button
            class="btn icon-only ghost sm"
            :aria-label="cancelLabel"
            @click="handleCancel"
          >
            <Icon name="close" :size="14" />
          </button>
        </div>

        <div class="app-dialog-body">
          <p class="app-dialog-msg">{{ activeAppDialog.message }}</p>

          <template v-if="activeAppDialog.kind === 'prompt'">
            <textarea
              v-if="activeAppDialog.multiline"
              ref="inputRef"
              v-model="inputValue"
              class="input mono app-dialog-textarea"
              rows="6"
              :placeholder="activeAppDialog.placeholder || (isEn ? 'Paste text here (Ctrl+Enter to confirm)...' : '在此粘贴内容（Ctrl+Enter 确认）...')"
            />
            <input
              v-else
              ref="inputRef"
              v-model="inputValue"
              type="text"
              class="input app-dialog-input"
              :placeholder="activeAppDialog.placeholder"
            />
          </template>
        </div>

        <div class="app-dialog-footer">
          <button
            v-if="activeAppDialog.kind !== 'alert'"
            ref="cancelBtnRef"
            class="btn"
            @click="handleCancel"
          >
            {{ cancelLabel }}
          </button>
          <button
            ref="confirmBtnRef"
            class="btn"
            :class="activeAppDialog.danger ? 'danger' : 'primary'"
            @click="handleConfirm"
          >
            {{ confirmLabel }}
          </button>
        </div>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
.app-dialog-backdrop {
  position: fixed;
  inset: 0;
  z-index: 9999;
  background: rgba(15, 23, 42, 0.42);
  backdrop-filter: blur(2px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
}

.app-dialog-card {
  width: min(480px, 94vw);
  background: var(--bg-panel);
  color: var(--text-primary);
  border: 1px solid var(--border-strong);
  border-radius: 10px;
  box-shadow: 0 20px 54px rgba(15, 23, 42, 0.28);
  overflow: hidden;
  animation: app-dialog-pop 0.14s ease-out;
}

.app-dialog-card.danger .app-dialog-logo {
  color: var(--diff-red, #dc2626);
}

@keyframes app-dialog-pop {
  from {
    opacity: 0;
    transform: translateY(-6px) scale(0.98);
  }
  to {
    opacity: 1;
    transform: translateY(0) scale(1);
  }
}

.app-dialog-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-elevated);
  border-bottom: 1px solid var(--border);
}

.app-dialog-brand {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.app-dialog-logo {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--accent);
  flex-shrink: 0;
}

.app-dialog-brand-name {
  font-size: 13px;
  font-weight: 700;
  color: var(--text-primary);
  white-space: nowrap;
}

.app-dialog-sep {
  color: var(--text-muted);
}

.app-dialog-subtitle {
  font-size: 12px;
  font-weight: 500;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.app-dialog-body {
  padding: 16px 18px 14px;
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.app-dialog-msg {
  margin: 0;
  font-size: 13px;
  line-height: 1.6;
  color: var(--text-primary);
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 46vh;
  overflow-y: auto;
}

.app-dialog-input {
  width: 100%;
  height: 34px;
  font-size: 13px;
}

.app-dialog-textarea {
  width: 100%;
  resize: vertical;
  min-height: 110px;
  font-size: 12px;
  line-height: 1.5;
  padding: 8px 10px;
}

.app-dialog-footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding: 10px 16px 14px;
  border-top: 1px solid var(--border);
  background: var(--bg-surface);
}
</style>

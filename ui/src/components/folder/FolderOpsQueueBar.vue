<script setup lang="ts">
import { computed } from 'vue';
import { tr } from '../../i18n';

export interface FolderOpQueueState {
  active: boolean;
  paused: boolean;
  cancelled: boolean;
  title: string;
  currentLabel: string;
  completed: number;
  total: number;
  succeeded: number;
  errors: number;
}

const props = defineProps<{
  queue: FolderOpQueueState;
}>();

const emit = defineEmits<{
  (e: 'pause'): void;
  (e: 'resume'): void;
  (e: 'cancel'): void;
}>();

const progressPercent = computed(() =>
  Math.round((props.queue.completed / Math.max(1, props.queue.total)) * 100),
);
</script>

<template>
  <div
    v-if="queue.active"
    class="fc-op-queue-bar"
    data-testid="folder-op-queue-bar"
    role="status"
    aria-live="polite"
  >
    <div class="fc-oq-info">
      <strong>{{ queue.title }}</strong>
      <span class="mono">{{ queue.completed }} / {{ queue.total }}</span>
      <span v-if="queue.currentLabel" class="mono fc-oq-cur" :title="queue.currentLabel">
        {{ queue.currentLabel }}
      </span>
      <span v-if="queue.paused" class="stat-pill amber">{{ tr('已暂停', 'Paused') }}</span>
    </div>
    <div
      class="fc-oq-track"
      role="progressbar"
      :aria-valuenow="progressPercent"
      aria-valuemin="0"
      aria-valuemax="100"
      :aria-label="queue.title"
    >
      <div class="fc-oq-fill" :style="{ width: `${progressPercent}%` }" />
    </div>
    <div class="fc-oq-actions">
      <button
        v-if="!queue.paused"
        type="button"
        class="btn xs"
        data-testid="btn-oq-pause"
        @click="emit('pause')"
      >
        {{ tr('暂停', 'Pause') }}
      </button>
      <button
        v-else
        type="button"
        class="btn xs primary"
        data-testid="btn-oq-resume"
        @click="emit('resume')"
      >
        {{ tr('继续', 'Resume') }}
      </button>
      <button
        type="button"
        class="btn xs danger"
        data-testid="btn-oq-cancel"
        @click="emit('cancel')"
      >
        {{ tr('取消', 'Cancel') }}
      </button>
    </div>
  </div>
</template>

<style scoped>
.fc-op-queue-bar {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 12px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  font-size: 12px;
  flex-shrink: 0;
  flex-wrap: wrap;
}
.fc-oq-info {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.fc-oq-cur {
  max-width: 240px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-secondary);
  font-size: 11px;
}
.fc-oq-track {
  flex: 1;
  min-width: 120px;
  height: 7px;
  border-radius: 4px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
  overflow: hidden;
}
.fc-oq-fill {
  height: 100%;
  background: var(--accent);
  transition: width 0.15s ease;
}
.fc-oq-actions {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}
</style>

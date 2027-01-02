<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { tr } from '../../i18n';
import {
  isTauriRuntime,
  onRealtimeSyncEvent,
  startRealtimeSyncWatch,
  stopRealtimeSyncWatch,
} from '../../api/ipc';
import type {
  RealtimeSyncEventPayload,
  SyncOptions,
  SyncPreset,
} from '../../api/types';
import { formatBytes } from '../../utils/format';

const props = defineProps<{
  leftRoot: string;
  rightRoot: string;
  preset: SyncPreset;
  syncOptions: SyncOptions;
  useStatefulTwoWayDb: boolean;
  hasRemoteRoot?: boolean;
  busy?: boolean;
}>();

const emit = defineEmits<{
  (e: 'trigger-sync'): void;
  (e: 'realtime-synced', payload: RealtimeSyncEventPayload): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const MAX_EVENT_LOG = 30;
const watchId = `rt-sync-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;

const debounceSelectId = useId();
const scheduleSelectId = useId();

const debounceMs = ref<number>(2000);
const watching = ref(false);
const watchBusy = ref(false);
const lastStatus = ref<'idle' | 'synced' | 'error'>('idle');
const eventLog = ref<RealtimeSyncEventPayload[]>([]);
const logExpanded = ref(false);

const scheduleIntervalSecs = ref<number>(0);
const countdownSecs = ref<number>(0);
const scheduledRuns = ref<number>(0);

let disposed = false;
let unlistenRealtime: (() => void) | null = null;
let scheduleTimerId: number | null = null;
let nextRunAtMs = 0;

const hasRoots = computed(() => Boolean(props.leftRoot.trim() && props.rightRoot.trim()));
const canRealtimeWatch = computed(() => hasRoots.value && !props.hasRemoteRoot);
const isDesktop = computed(() => isTauriRuntime());
const latestEvent = computed<RealtimeSyncEventPayload | null>(() => eventLog.value[0] ?? null);

const pulseClass = computed(() => {
  if (watching.value && lastStatus.value === 'error') return 'is-error';
  if (watching.value) return 'is-watching';
  if (scheduleIntervalSecs.value > 0) return 'is-scheduled';
  return 'is-idle';
});

function formatCountdown(totalSecs: number): string {
  const safe = Math.max(0, Math.floor(totalSecs));
  const mins = Math.floor(safe / 60);
  const secs = safe % 60;
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

function formatClock(ms: number): string {
  const d = new Date(ms || Date.now());
  return [
    String(d.getHours()).padStart(2, '0'),
    String(d.getMinutes()).padStart(2, '0'),
    String(d.getSeconds()).padStart(2, '0'),
  ].join(':');
}

function statusBadgeLabel(status: string): string {
  if (status === 'synced') return tr('已同步', 'Synced');
  if (status === 'error') return tr('异常', 'Error');
  return tr('待命', 'Idle');
}

function statusBadgeClass(status: string): string {
  if (status === 'synced') return 'green';
  if (status === 'error') return 'red';
  return '';
}

function clearScheduleTimer() {
  if (scheduleTimerId !== null) {
    window.clearInterval(scheduleTimerId);
    scheduleTimerId = null;
  }
  nextRunAtMs = 0;
  countdownSecs.value = 0;
}

function startScheduleTimer(intervalSecs: number) {
  clearScheduleTimer();
  if (intervalSecs <= 0) return;
  nextRunAtMs = Date.now() + intervalSecs * 1000;
  countdownSecs.value = intervalSecs;
  scheduleTimerId = window.setInterval(() => {
    const remaining = Math.max(0, Math.ceil((nextRunAtMs - Date.now()) / 1000));
    if (remaining <= 0) {
      nextRunAtMs = Date.now() + intervalSecs * 1000;
      countdownSecs.value = intervalSecs;
      if (!props.busy && hasRoots.value) {
        scheduledRuns.value++;
        emit('trigger-sync');
      }
    } else {
      countdownSecs.value = remaining;
    }
  }, 1000);
}

watch(scheduleIntervalSecs, (secs) => {
  startScheduleTimer(secs);
});

async function stopWatchInternal(silent = false) {
  if (!watching.value) return;
  watchBusy.value = true;
  try {
    await stopRealtimeSyncWatch(watchId);
  } catch {
    // Best-effort cleanup
  } finally {
    watching.value = false;
    watchBusy.value = false;
  }
  if (!silent) {
    emit('notify', tr('已停止实时监控自动同步', 'Stopped real-time auto-sync watch'), 'info');
  }
}

async function startWatchInternal() {
  if (!hasRoots.value) {
    emit('notify', tr('请先选择左侧和右侧目录', 'Please select both left and right folders first'), 'info');
    return;
  }
  if (props.hasRemoteRoot) {
    emit(
      'notify',
      tr('实时监控自动同步仅支持本地文件夹', 'Real-time auto-sync watch supports local folders only'),
      'error',
    );
    return;
  }
  watchBusy.value = true;
  try {
    const started = await startRealtimeSyncWatch(
      watchId,
      props.leftRoot.trim(),
      props.rightRoot.trim(),
      props.preset,
      debounceMs.value,
      props.syncOptions,
      props.useStatefulTwoWayDb,
    );
    if (started) {
      watching.value = true;
      lastStatus.value = 'idle';
      emit('notify', tr('已开启实时监控自动同步', 'Real-time auto-sync watch started'), 'success');
    } else {
      watching.value = false;
      emit('notify', tr('未能启动实时监控自动同步', 'Failed to start real-time auto-sync watch'), 'error');
    }
  } catch (err) {
    watching.value = false;
    lastStatus.value = 'error';
    emit('notify', err instanceof Error ? err.message : String(err), 'error');
  } finally {
    watchBusy.value = false;
  }
}

async function toggleRealtimeWatch() {
  if (watchBusy.value) return;
  if (watching.value) {
    await stopWatchInternal(false);
  } else {
    await startWatchInternal();
  }
}

async function onDebounceChange() {
  if (!watching.value || watchBusy.value) return;
  await stopWatchInternal(true);
  await startWatchInternal();
}

watch(hasRoots, (valid) => {
  if (!valid && watching.value) {
    void stopWatchInternal(true);
  }
});

onMounted(() => {
  if (typeof onRealtimeSyncEvent !== 'function') return;
  void Promise.resolve(
    onRealtimeSyncEvent((payload) => {
      if (disposed || payload.watchId !== watchId) return;
      if (payload.status === 'error' || payload.errors.length > 0) {
        lastStatus.value = 'error';
      } else if (payload.status === 'synced') {
        lastStatus.value = 'synced';
      } else {
        lastStatus.value = 'idle';
      }
      eventLog.value = [payload, ...eventLog.value].slice(0, MAX_EVENT_LOG);
      if (payload.copiedFiles > 0 || payload.deletedItems > 0 || payload.errors.length > 0) {
        emit('realtime-synced', payload);
      }
    }),
  )
    .then((unlisten) => {
      if (typeof unlisten !== 'function') return;
      if (disposed) {
        unlisten();
      } else {
        unlistenRealtime = unlisten;
      }
    })
    .catch(() => {
      // Ignore if realtime event listener bridge is unavailable
    });
});

onBeforeUnmount(() => {
  disposed = true;
  clearScheduleTimer();
  if (unlistenRealtime) {
    unlistenRealtime();
    unlistenRealtime = null;
  }
  if (watching.value) {
    watching.value = false;
    void stopRealtimeSyncWatch(watchId);
  }
});
</script>

<template>
  <div class="rt-bar-wrap" data-testid="realtime-sync-bar">
    <div class="rt-bar">
      <!-- Real-Time Watch & Auto-Sync -->
      <div class="rt-group">
        <span
          class="rt-pulse-dot"
          :class="pulseClass"
          data-testid="rt-sync-pulse"
          aria-hidden="true"
        />
        <button
          type="button"
          class="btn sm"
          data-testid="btn-sync-realtime-toggle"
          :class="watching ? 'primary' : ''"
          :aria-pressed="watching"
          :disabled="watchBusy || (!watching && !canRealtimeWatch)"
          :title="
            !isDesktop
              ? tr('实时监控自动同步需要桌面客户端支持', 'Real-time folder auto-sync watch requires the desktop client')
              : props.hasRemoteRoot
                ? tr('实时监控仅支持本地文件夹', 'Real-time watch supports local folders only')
                : tr('监听两侧本地目录文件变更并自动防抖触发同步', 'Watch both local folders for file changes and auto-sync after debounce')
          "
          @click="toggleRealtimeWatch"
        >
          <Icon :name="watching ? 'check' : 'play'" :size="12" />
          {{
            watching
              ? tr('实时监控同步中', 'Real-Time Syncing')
              : tr('实时监控自动同步', 'Real-Time Auto-Sync')
          }}
        </button>

        <label :for="debounceSelectId" class="rt-label">
          {{ tr('防抖', 'Debounce') }}
        </label>
        <select
          :id="debounceSelectId"
          v-model.number="debounceMs"
          class="select rt-select"
          data-testid="select-sync-realtime-debounce"
          :disabled="watchBusy"
          @change="onDebounceChange"
        >
          <option :value="1000">1s</option>
          <option :value="2000">2s</option>
          <option :value="5000">5s</option>
        </select>

        <span
          v-if="latestEvent"
          class="stat-pill rt-latest-pill"
          :class="statusBadgeClass(latestEvent.status)"
          aria-live="polite"
        >
          {{ formatClock(latestEvent.timestampMs) }} · {{ statusBadgeLabel(latestEvent.status) }}
          <template v-if="latestEvent.copiedFiles > 0 || latestEvent.deletedItems > 0">
            (+{{ latestEvent.copiedFiles }} / -{{ latestEvent.deletedItems }})
          </template>
        </span>

        <button
          v-if="watching || eventLog.length > 0"
          type="button"
          class="btn sm ghost"
          data-testid="btn-sync-realtime-log"
          :aria-expanded="logExpanded"
          @click="logExpanded = !logExpanded"
        >
          {{ tr('事件日志', 'Events') }} ({{ eventLog.length }})
        </button>
      </div>

      <div class="rt-sep" aria-hidden="true" />

      <!-- Scheduled Timer Auto-Sync -->
      <div class="rt-group">
        <label :for="scheduleSelectId" class="rt-label">
          <Icon name="refresh" :size="12" />
          {{ tr('定时自动同步', 'Scheduled Sync') }}
        </label>
        <select
          :id="scheduleSelectId"
          v-model.number="scheduleIntervalSecs"
          class="select rt-select"
          data-testid="select-sync-schedule"
        >
          <option :value="0">{{ tr('关闭', 'Off') }}</option>
          <option :value="60">{{ tr('每 1 分钟', '1m') }}</option>
          <option :value="300">{{ tr('每 5 分钟', '5m') }}</option>
          <option :value="900">{{ tr('每 15 分钟', '15m') }}</option>
          <option :value="1800">{{ tr('每 30 分钟', '30m') }}</option>
        </select>

        <span
          v-if="scheduleIntervalSecs > 0"
          class="stat-pill blue mono"
          data-testid="rt-sync-countdown"
          aria-live="off"
        >
          {{ tr('下次执行', 'Next') }} {{ formatCountdown(countdownSecs) }}
          <template v-if="scheduledRuns > 0">
            · #{{ scheduledRuns }}
          </template>
        </span>
      </div>
    </div>

    <!-- Collapsible Real-Time Event Log -->
    <div v-if="logExpanded" class="rt-log-drawer" data-testid="rt-sync-event-log">
      <div class="rt-log-head">
        <span class="rt-log-title">{{ tr('实时同步事件日志', 'Real-Time Auto-Sync Event Log') }}</span>
        <button
          v-if="eventLog.length > 0"
          type="button"
          class="btn sm ghost"
          @click="eventLog = []"
        >
          {{ tr('清空', 'Clear') }}
        </button>
      </div>
      <div v-if="eventLog.length === 0" class="rt-log-empty">
        {{
          watching
            ? tr('监听运行中，文件变更后将在此显示同步事件...', 'Watcher active — sync events will appear here when files change...')
            : tr('暂无实时同步事件记录', 'No real-time sync events recorded yet')
        }}
      </div>
      <div v-else class="rt-log-list">
        <div
          v-for="(ev, idx) in eventLog"
          :key="`${ev.timestampMs}:${idx}`"
          class="rt-log-row mono"
        >
          <span class="rt-log-time">{{ formatClock(ev.timestampMs) }}</span>
          <span class="stat-pill" :class="statusBadgeClass(ev.status)">
            {{ statusBadgeLabel(ev.status) }}
          </span>
          <span class="rt-log-metrics">
            {{ tr('复制', 'Copied') }} {{ ev.copiedFiles }}
            · {{ tr('删除', 'Deleted') }} {{ ev.deletedItems }}
            · {{ formatBytes(ev.bytesTransferred) }}
            <template v-if="ev.conflictCount > 0">
              · {{ tr('冲突', 'Conflicts') }} {{ ev.conflictCount }}
            </template>
          </span>
          <span v-if="ev.errors.length > 0" class="rt-log-err" :title="ev.errors.join('\n')">
            {{ ev.errors[0] }}
          </span>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.rt-bar-wrap {
  display: flex;
  flex-direction: column;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.rt-bar {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 5px 12px;
  flex-wrap: wrap;
}
.rt-group {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.rt-sep {
  width: 1px;
  height: 16px;
  background: var(--border);
}
.rt-label {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
  white-space: nowrap;
}
.rt-select {
  height: 24px;
  font-size: 11.5px;
  padding: 0 6px;
}
.rt-pulse-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-muted);
  opacity: 0.55;
}
.rt-pulse-dot.is-watching {
  background: var(--diff-green);
  opacity: 1;
  box-shadow: 0 0 0 0 rgba(4, 108, 78, 0.55);
  animation: rt-pulse 1.8s ease-out infinite;
}
.rt-pulse-dot.is-scheduled {
  background: var(--accent);
  opacity: 0.9;
}
.rt-pulse-dot.is-error {
  background: var(--diff-red);
  opacity: 1;
}
@keyframes rt-pulse {
  0% {
    box-shadow: 0 0 0 0 rgba(4, 108, 78, 0.55);
  }
  70% {
    box-shadow: 0 0 0 6px rgba(4, 108, 78, 0);
  }
  100% {
    box-shadow: 0 0 0 0 rgba(4, 108, 78, 0);
  }
}
@media (prefers-reduced-motion: reduce) {
  .rt-pulse-dot.is-watching {
    animation: none;
  }
}
.rt-latest-pill {
  font-size: 11px;
}
.rt-log-drawer {
  border-top: 1px solid var(--border-subtle);
  background: var(--bg-panel);
  padding: 6px 12px 8px;
  display: flex;
  flex-direction: column;
  gap: 5px;
  max-height: 150px;
}
.rt-log-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.rt-log-title {
  font-size: 11.2px;
  font-weight: 700;
  color: var(--text-muted);
}
.rt-log-empty {
  font-size: 11.5px;
  color: var(--text-muted);
  padding: 4px 0;
}
.rt-log-list {
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.rt-log-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 3px 6px;
  border-radius: 4px;
  background: var(--bg-surface);
  font-size: 11.2px;
  flex-wrap: wrap;
}
.rt-log-time {
  color: var(--text-muted);
}
.rt-log-metrics {
  color: var(--text-secondary);
}
.rt-log-err {
  color: var(--diff-red);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 340px;
}
.mono {
  font-family: var(--font-mono);
}
</style>

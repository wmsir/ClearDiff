<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import { pickFolder, runBatchScript, writeClipboardText } from '../../api/ipc';
import type { BatchScriptRunResult } from '../../api/types';

const props = defineProps<{
  open: boolean;
  leftPath: string;
  rightPath: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'executed', result: BatchScriptRunResult, dryRun: boolean): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

interface ScriptTemplateSpec {
  id: string;
  title: string;
  desc: string;
  body: string;
}

const scriptTemplates = computed<ScriptTemplateSpec[]>(() => [
  {
    id: 'mirror-sync',
    title: tr('目录镜像同步（SHA-256 校验）', 'Mirror Sync + SHA-256 Verify'),
    desc: tr(
      '将 %1 镜像同步到 %2，启用夏令时容差与复制后哈希校验，并导出同步报告',
      'Mirror %1 to %2 with DST tolerance, post-copy SHA-256 verification, and HTML sync report',
    ),
    body: [
      '# Folder Mirror Sync with SHA-256 Verification',
      'criteria sha256',
      'ignore-dst on',
      'verify-copy on',
      'filter "-node_modules;-target;-.git"',
      'load "%1" "%2"',
      'sync mirror-lr',
      'sync-report "sync-report.html"',
    ].join('\n'),
  },
  {
    id: 'folder-html',
    title: tr('文件夹差异 HTML 报告', 'Folder Diff HTML Report'),
    desc: tr(
      '按内容比对 %1 与 %2 并输出独立 HTML 差异报告',
      'Compare %1 and %2 by content and export a standalone HTML diff report',
    ),
    body: [
      '# Folder Compare & HTML Diff Report',
      'criteria binary',
      'ignore-dst on',
      'filter "-node_modules;-dist;-.git"',
      'load "%1" "%2"',
      'report "folder-diff-report.html" kind=folder format=html',
    ].join('\n'),
  },
  {
    id: 'redline-doc',
    title: tr('文档红线修订报告', 'Redline Document Report'),
    desc: tr(
      '比对 %1 与 %2 两个文档并生成审阅级红线修订 HTML 报告',
      'Compare two documents (%1 vs %2) and generate a Redline HTML review report',
    ),
    body: [
      '# Document Redline Review HTML Report',
      'rules ignore-eol',
      'load "%1" "%2"',
      'redline-report "redline-report.html"',
    ].join('\n'),
  },
  {
    id: 'snapshot-backup',
    title: tr('目录快照基线备份', 'Snapshot Backup (.cdsnap)'),
    desc: tr(
      '为 %1 生成含 SHA-256 摘要的轻量目录快照文件以便日后离线对比',
      'Create a portable SHA-256 folder snapshot (.cdsnap) of %1 for offline baseline diffing',
    ),
    body: [
      '# Capture Portable Folder Snapshot Baseline',
      'criteria sha256',
      'filter "-node_modules;-target;-.git"',
      'load "%1" "%2"',
      'snapshot left "baseline-snapshot.cdsnap"',
    ].join('\n'),
  },
]);

const titleId = useId();
const activeTemplateId = ref<string>('mirror-sync');
const scriptText = ref<string>(scriptTemplates.value[0].body);
const arg1 = ref(props.leftPath);
const arg2 = ref(props.rightPath);
const dryRun = ref(true);
const running = ref(false);
const runResult = shallowRef<BatchScriptRunResult | null>(null);
const lastRunDry = ref(true);

const statusClass = computed(() => {
  const res = runResult.value;
  if (!res) return '';
  if (!res.ok || res.exitCode >= 2) return 'red';
  if (res.exitCode === 1) return 'amber';
  return 'green';
});

const statusText = computed(() => {
  const res = runResult.value;
  if (!res) return '';
  if (!res.ok || res.exitCode >= 2) return tr('执行失败', 'Failed');
  if (res.exitCode === 1) return tr('完成（存在差异）', 'Completed (Diffs Found)');
  return tr('执行成功（一致）', 'Success (Identical)');
});

function applyTemplate(tpl: ScriptTemplateSpec) {
  activeTemplateId.value = tpl.id;
  scriptText.value = tpl.body;
}

async function browseArg(which: 1 | 2) {
  const picked = await pickFolder(
    which === 1
      ? tr('选择参数 %1 目录', 'Select folder for %1')
      : tr('选择参数 %2 目录', 'Select folder for %2'),
  );
  if (!picked) return;
  if (which === 1) arg1.value = picked;
  else arg2.value = picked;
}

async function executeScript() {
  if (running.value || !scriptText.value.trim()) return;
  running.value = true;
  const isDry = dryRun.value;
  lastRunDry.value = isDry;
  try {
    const args = [arg1.value.trim(), arg2.value.trim()];
    const res = await runBatchScript(scriptText.value, args, isDry);
    runResult.value = res;
    emit('executed', res, isDry);
    if (!res.ok) {
      emit(
        'notify',
        tr('批处理脚本执行出错：', 'Batch script failed: ') + (res.errors[0] || String(res.exitCode)),
        'error',
      );
    } else {
      emit(
        'notify',
        (isDry
          ? tr('批处理脚本演练完成，执行步骤数：', 'Batch script dry-run completed, steps: ')
          : tr('批处理脚本执行完成，执行步骤数：', 'Batch script completed, steps: '))
          + String(res.executedSteps),
        'success',
      );
    }
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    runResult.value = {
      ok: false,
      exitCode: 2,
      executedSteps: 0,
      logs: [],
      errors: [msg],
    };
    emit('notify', msg, 'error');
  } finally {
    running.value = false;
  }
}

async function copyOutputLogs() {
  const res = runResult.value;
  if (!res) return;
  const lines: string[] = [
    `ExitCode: ${res.exitCode} | Steps: ${res.executedSteps} | DryRun: ${lastRunDry.value}`,
    ...res.logs,
    ...res.errors.map((e) => `ERROR: ${e}`),
  ];
  try {
    await writeClipboardText(lines.join('\n'));
    emit('notify', tr('已复制脚本执行日志', 'Copied script execution logs'), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function onKeyDown(ev: KeyboardEvent) {
  if (!props.open) return;
  if (ev.key === 'Escape' && !document.querySelector('.app-dialog-card')) {
    ev.stopPropagation();
    emit('close');
  }
}

watch(
  () => props.open,
  (isOpen) => {
    if (isOpen) {
      arg1.value = props.leftPath;
      arg2.value = props.rightPath;
      window.addEventListener('keydown', onKeyDown);
    } else {
      window.removeEventListener('keydown', onKeyDown);
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeyDown);
});
</script>

<template>
  <div
    v-if="open"
    class="bs-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="batch-script-modal"
    @click.self="emit('close')"
  >
    <div class="bs-card">
      <div class="bs-head">
        <div class="bs-title-wrap">
          <Icon name="play" :size="14" />
          <strong :id="titleId">{{ tr('批处理自动化脚本编辑器与运行器', 'Batch Script Editor & Runner') }}</strong>
        </div>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-bs-close"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>

      <div class="bs-body">
        <!-- Starter Templates -->
        <div class="bs-section">
          <div class="bs-section-label">{{ tr('一键脚本模板', 'Starter Script Templates') }}</div>
          <div class="bs-templates-grid">
            <button
              v-for="tpl in scriptTemplates"
              :key="tpl.id"
              type="button"
              class="bs-tpl-card"
              :class="{ active: activeTemplateId === tpl.id }"
              :data-testid="`btn-bs-tpl-${tpl.id}`"
              @click="applyTemplate(tpl)"
            >
              <span class="bs-tpl-title">{{ tpl.title }}</span>
              <span class="bs-tpl-desc">{{ tpl.desc }}</span>
            </button>
          </div>
        </div>

        <!-- %1 / %2 Arguments -->
        <div class="bs-args-grid">
          <div class="bs-arg-box">
            <span class="side-pill left">%1</span>
            <input
              v-model="arg1"
              class="input mono"
              data-testid="input-bs-arg1"
              :placeholder="tr('参数 %1（默认左侧路径）', 'Argument %1 (Left path)')"
            />
            <button
              type="button"
              class="btn sm"
              :title="tr('浏览目录', 'Browse folder')"
              @click="browseArg(1)"
            >
              {{ t('browse') }}
            </button>
          </div>
          <div class="bs-arg-box">
            <span class="side-pill right">%2</span>
            <input
              v-model="arg2"
              class="input mono"
              data-testid="input-bs-arg2"
              :placeholder="tr('参数 %2（默认右侧路径）', 'Argument %2 (Right path)')"
            />
            <button
              type="button"
              class="btn sm"
              :title="tr('浏览目录', 'Browse folder')"
              @click="browseArg(2)"
            >
              {{ t('browse') }}
            </button>
          </div>
        </div>

        <!-- Monospace Script Editor -->
        <div class="bs-section">
          <div class="bs-editor-head">
            <span class="bs-section-label">{{ tr('脚本内容（支持 # 注释与 %1 / %2 占位符）', 'Script Content (# comments and %1 / %2 arguments)') }}</span>
            <span class="bs-directives-hint mono">
              load · criteria · filter · ignore-dst · tz-offset · verify-copy · sync · sync-report · report · redline-report · snapshot · log
            </span>
          </div>
          <textarea
            v-model="scriptText"
            class="bs-textarea mono"
            data-testid="textarea-batch-script"
            rows="9"
            spellcheck="false"
            :placeholder="tr('输入批处理指令，或点击上方模板一键填充...', 'Enter script directives or pick a template above...')"
          />
        </div>

        <!-- Run Controls -->
        <div class="bs-controls">
          <label class="bs-dry-check">
            <input
              v-model="dryRun"
              type="checkbox"
              data-testid="chk-batch-dry-run"
            />
            <span>{{ tr('演练模式 (Dry-Run)', 'Dry-Run Mode') }}</span>
          </label>
          <span v-if="dryRun" class="stat-pill blue">
            {{ tr('安全演练：同步/合并仅预览不改动目标文件', 'Safe preview: sync/merge will not modify target files') }}
          </span>
          <span v-else class="stat-pill amber">
            {{ tr('实盘模式：将按脚本写入文件或执行同步', 'Live mode: script will perform actual file writes/sync') }}
          </span>
          <div style="flex: 1" />
          <button
            type="button"
            class="btn primary"
            data-testid="btn-batch-run"
            :disabled="running || !scriptText.trim()"
            @click="executeScript"
          >
            <Icon name="play" :size="12" />
            {{
              running
                ? tr('正在运行...', 'Running...')
                : dryRun
                  ? tr('演练运行脚本', 'Run Script (Dry-Run)')
                  : tr('运行脚本', 'Run Script')
            }}
          </button>
        </div>

        <!-- Structured Output Log Pane -->
        <div class="bs-output" data-testid="batch-script-output">
          <div class="bs-output-head">
            <span class="bs-section-label">{{ tr('执行日志输出', 'Execution Output') }}</span>
            <template v-if="runResult">
              <span class="stat-pill" :class="statusClass" data-testid="bs-status-pill">
                {{ statusText }}
              </span>
              <span class="stat-pill mono">
                {{ tr('退出码', 'Exit') }}: {{ runResult.exitCode }}
              </span>
              <span class="stat-pill mono">
                {{ tr('执行步骤', 'Steps') }}: {{ runResult.executedSteps }}
              </span>
              <span v-if="runResult.errors.length > 0" class="stat-pill red mono">
                {{ tr('错误', 'Errors') }}: {{ runResult.errors.length }}
              </span>
              <div style="flex: 1" />
              <button type="button" class="btn sm ghost" @click="copyOutputLogs">
                <Icon name="clipboard" :size="12" />
                {{ tr('复制日志', 'Copy Logs') }}
              </button>
              <button type="button" class="btn sm ghost" @click="runResult = null">
                {{ tr('清空', 'Clear') }}
              </button>
            </template>
          </div>

          <div class="bs-output-body">
            <div v-if="running" class="bs-output-empty">
              <span class="bs-spinner" aria-hidden="true" />
              <span>{{ tr('正在按序执行批处理指令...', 'Executing batch script directives...') }}</span>
            </div>
            <div v-else-if="!runResult" class="bs-output-empty">
              {{ tr('点击「运行脚本」后，此处将显示退出码、步骤日志与错误详情', 'Click "Run Script" to view exit status, executed steps, info logs, and errors here') }}
            </div>
            <template v-else>
              <div v-if="runResult.errors.length > 0" class="bs-err-block" data-testid="bs-errors-block">
                <div class="bs-block-title err">{{ tr('错误信息', 'Errors') }}</div>
                <div
                  v-for="(errLine, idx) in runResult.errors"
                  :key="`err-${idx}`"
                  class="bs-log-line err mono"
                >
                  <span class="bs-ln">!</span>
                  <span class="bs-msg">{{ errLine }}</span>
                </div>
              </div>

              <div v-if="runResult.logs.length > 0" class="bs-info-block" data-testid="bs-logs-block">
                <div class="bs-block-title">{{ tr('执行详情日志', 'Info Logs') }}</div>
                <div
                  v-for="(logLine, idx) in runResult.logs"
                  :key="`log-${idx}`"
                  class="bs-log-line mono"
                >
                  <span class="bs-ln">{{ String(idx + 1).padStart(2, '0') }}</span>
                  <span class="bs-msg">{{ logLine }}</span>
                </div>
              </div>

              <div
                v-if="runResult.logs.length === 0 && runResult.errors.length === 0"
                class="bs-output-empty"
              >
                {{ tr('脚本未包含可执行指令', 'No executable directives found in script') }}
              </div>
            </template>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.bs-overlay {
  position: fixed;
  inset: 0;
  z-index: 125;
  background: rgba(0, 0, 0, 0.56);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 12px;
  overscroll-behavior: contain;
}
.bs-card {
  width: min(920px, calc(100vw - 24px));
  max-height: min(86vh, calc(100vh - 24px));
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-width: 0;
}
.bs-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.bs-title-wrap {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.bs-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.bs-section {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}
.bs-section-label {
  font-size: 11.5px;
  font-weight: 700;
  color: var(--text-secondary);
}
.bs-templates-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 8px;
}
.bs-tpl-card {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 3px;
  padding: 8px 9px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  color: var(--text-primary);
  font-family: inherit;
  text-align: left;
  cursor: pointer;
  transition: border-color 0.13s ease, background 0.13s ease;
  min-width: 0;
}
.bs-tpl-card:hover {
  background: var(--bg-hover);
  border-color: var(--border-strong);
}
.bs-tpl-card.active {
  background: var(--accent-soft);
  border-color: var(--accent);
}
.bs-tpl-title {
  font-size: 11.8px;
  font-weight: 600;
  color: var(--text-primary);
  line-height: 1.3;
}
.bs-tpl-card.active .bs-tpl-title {
  color: var(--accent-text);
}
.bs-tpl-desc {
  font-size: 11px;
  color: var(--text-muted);
  line-height: 1.35;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
.bs-args-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 8px;
}
.bs-arg-box {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.bs-arg-box .input {
  flex: 1;
  min-width: 0;
}
.bs-editor-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.bs-directives-hint {
  font-size: 10.8px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
}
.bs-textarea {
  width: 100%;
  min-height: 144px;
  max-height: 240px;
  padding: 9px 10px;
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-input);
  color: var(--text-primary);
  font-size: 12px;
  line-height: 1.5;
  resize: vertical;
  outline: none;
}
.bs-textarea:focus {
  border-color: var(--accent);
  box-shadow: 0 0 0 2.5px var(--accent-soft);
}
.bs-controls {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding: 8px 10px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.bs-dry-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
  cursor: pointer;
  white-space: nowrap;
}
.bs-output {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-panel);
  display: flex;
  flex-direction: column;
  min-height: 140px;
  overflow: hidden;
}
.bs-output-head {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  padding: 7px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
}
.bs-output-body {
  padding: 8px 10px;
  max-height: 210px;
  overflow-y: auto;
  overflow-x: hidden;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.bs-output-empty {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 20px 10px;
  color: var(--text-muted);
  font-size: 12px;
  text-align: center;
}
.bs-spinner {
  width: 13px;
  height: 13px;
  border-radius: 50%;
  border: 2px solid var(--accent);
  border-top-color: transparent;
  animation: bs-spin 0.8s linear infinite;
}
@keyframes bs-spin {
  to {
    transform: rotate(360deg);
  }
}
.bs-err-block,
.bs-info-block {
  display: flex;
  flex-direction: column;
  gap: 3px;
}
.bs-block-title {
  font-size: 11px;
  font-weight: 700;
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.02em;
}
.bs-block-title.err {
  color: var(--diff-red);
}
.bs-log-line {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 4px 7px;
  border-radius: 4px;
  background: var(--bg-surface);
  color: var(--text-primary);
  font-size: 11.4px;
  line-height: 1.45;
  word-break: break-all;
}
.bs-log-line.err {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.bs-ln {
  color: var(--text-muted);
  flex-shrink: 0;
  min-width: 18px;
  text-align: right;
  user-select: none;
}
.bs-log-line.err .bs-ln {
  color: var(--diff-red);
  font-weight: 700;
}
.bs-msg {
  flex: 1;
  min-width: 0;
  white-space: pre-wrap;
}
.mono {
  font-family: var(--font-mono);
}
@media (max-width: 780px) {
  .bs-templates-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
  .bs-args-grid {
    grid-template-columns: 1fr;
  }
}
</style>

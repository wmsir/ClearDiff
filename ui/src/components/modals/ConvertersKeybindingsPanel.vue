<script lang="ts">
import type { FileFormatConversionRule } from '../../api/types';

export const DEFAULT_CONVERTER_PRESETS: FileFormatConversionRule[] = [
  {
    id: 'builtin-ipynb',
    name: 'Jupyter Notebook (.ipynb)',
    extensions: ['ipynb'],
    builtin: 'ipynb_code',
    command: '',
    args: [],
    timeoutSecs: 10,
    enabled: true,
  },
  {
    id: 'preset-plist',
    name: 'Property List (.plist -> XML)',
    extensions: ['plist'],
    builtin: null,
    command: 'plutil',
    args: ['-convert', 'xml1', '-o', '-', '{input}'],
    timeoutSecs: 10,
    enabled: false,
  },
  {
    id: 'preset-java-class',
    name: 'Java Class Disassembly (.class)',
    extensions: ['class'],
    builtin: null,
    command: 'javap',
    args: ['-c', '-p', '{input}'],
    timeoutSecs: 15,
    enabled: false,
  },
  {
    id: 'preset-sqlite',
    name: 'SQLite Schema & Dump (.sqlite/.db)',
    extensions: ['sqlite', 'db'],
    builtin: null,
    command: 'sqlite3',
    args: ['-readonly', '{input}', '.dump'],
    timeoutSecs: 20,
    enabled: false,
  },
  {
    id: 'preset-protobuf',
    name: 'Protobuf Wire Decode (.pb)',
    extensions: ['pb'],
    builtin: null,
    command: 'protoc',
    args: ['--decode_raw'],
    timeoutSecs: 10,
    enabled: false,
  },
];

export function cloneConverterRules(rules?: FileFormatConversionRule[] | null): FileFormatConversionRule[] {
  const source = Array.isArray(rules) && rules.length > 0 ? rules : DEFAULT_CONVERTER_PRESETS;
  return source.map((r) => ({
    id: r.id,
    name: r.name,
    extensions: [...(r.extensions ?? [])],
    builtin: r.builtin ?? null,
    command: r.command ?? '',
    args: [...(r.args ?? [])],
    timeoutSecs: Number(r.timeoutSecs) || 10,
    enabled: Boolean(r.enabled),
  }));
}
</script>

<script setup lang="ts">
import { computed, ref, shallowRef } from 'vue';
import Icon from '../Icon.vue';
import { localizeDisplayText, t, tr } from '../../i18n';
import { pickFile, previewExternalConversion } from '../../api/ipc';
import type { ConvertedFileResult } from '../../api/types';
import { basename } from '../../utils/format';
import { formatUserError } from '../../utils/errors';

const props = withDefaults(
  defineProps<{
    customKeybindings: Record<string, string>;
    fileFormatConverters: FileFormatConversionRule[];
    pdfRendererPath?: string;
    isHarmony?: boolean;
  }>(),
  {
    pdfRendererPath: '',
    isHarmony: false,
  },
);

const emit = defineEmits<{
  (e: 'update:customKeybindings', val: Record<string, string>): void;
  (e: 'update:fileFormatConverters', val: FileFormatConversionRule[]): void;
  (e: 'update:pdfRendererPath', val: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

// --- Custom Keybindings Remapper ---
interface KeybindingActionDef {
  id: string;
  defaultCombo: string;
  label: string;
}

const KEYBINDING_ACTIONS = computed<KeybindingActionDef[]>(() => [
  { id: 'nextDiff', defaultCombo: 'F7', label: tr('跳转到下一个差异', 'Next Difference') },
  { id: 'prevDiff', defaultCombo: 'Shift+F7', label: tr('跳转到上一个差异', 'Previous Difference') },
  { id: 'save', defaultCombo: 'Ctrl+S', label: tr('保存当前文件', 'Save Current File') },
  { id: 'find', defaultCombo: 'Ctrl+F', label: tr('查找内容', 'Find') },
  { id: 'swapSides', defaultCombo: 'Ctrl+Shift+S', label: tr('交换左右两侧', 'Swap Left & Right Sides') },
  { id: 'newTab', defaultCombo: 'Ctrl+T', label: tr('新建标签页 / 返回主页', 'New Tab / Home') },
  { id: 'closeTab', defaultCombo: 'Ctrl+W', label: tr('关闭当前标签页', 'Close Active Tab') },
  { id: 'commandPalette', defaultCombo: 'Ctrl+K', label: tr('打开命令面板', 'Open Command Palette') },
  { id: 'lineDetails', defaultCombo: 'Alt+D', label: tr('切换行详情标尺', 'Toggle Line Details Ruler') },
  { id: 'preferences', defaultCombo: 'Ctrl+,', label: tr('打开偏好设置', 'Open Preferences') },
]);

const recordingActionId = ref<string | null>(null);
const keybindingConflictMsg = ref('');

function effectiveKeybinding(actionId: string): string {
  const custom = props.customKeybindings?.[actionId];
  if (custom && custom.trim()) return custom.trim();
  return KEYBINDING_ACTIONS.value.find((a) => a.id === actionId)?.defaultCombo ?? '';
}

function normalizeKeyComboFromEvent(ev: KeyboardEvent): string | null {
  const rawKey = ev.key;
  if (
    rawKey === 'Control' ||
    rawKey === 'Shift' ||
    rawKey === 'Alt' ||
    rawKey === 'Meta' ||
    rawKey === 'Dead'
  ) {
    return null;
  }
  const parts: string[] = [];
  if (ev.ctrlKey || ev.metaKey) parts.push('Ctrl');
  if (ev.altKey) parts.push('Alt');
  if (ev.shiftKey) parts.push('Shift');

  let keyName = rawKey;
  if (keyName === ' ') keyName = 'Space';
  else if (keyName.length === 1) keyName = keyName.toUpperCase();
  parts.push(keyName);
  return parts.join('+');
}

function startRecordingKeybinding(actionId: string) {
  keybindingConflictMsg.value = '';
  recordingActionId.value = recordingActionId.value === actionId ? null : actionId;
}

function handleRecordKeydown(ev: KeyboardEvent, actionId: string) {
  if (recordingActionId.value !== actionId) return;
  ev.preventDefault();
  ev.stopPropagation();
  if (ev.key === 'Escape') {
    recordingActionId.value = null;
    keybindingConflictMsg.value = '';
    return;
  }
  const combo = normalizeKeyComboFromEvent(ev);
  if (!combo) return;

  const conflict = KEYBINDING_ACTIONS.value.find(
    (a) => a.id !== actionId && effectiveKeybinding(a.id).toLowerCase() === combo.toLowerCase(),
  );
  if (conflict) {
    keybindingConflictMsg.value = `${tr('快捷键冲突', 'Shortcut conflict')}: ${combo} (${conflict.label})`;
    return;
  }
  keybindingConflictMsg.value = '';
  const map = { ...(props.customKeybindings ?? {}) };
  const def = KEYBINDING_ACTIONS.value.find((a) => a.id === actionId)?.defaultCombo;
  if (def && combo.toLowerCase() === def.toLowerCase()) {
    delete map[actionId];
  } else {
    map[actionId] = combo;
  }
  emit('update:customKeybindings', map);
  recordingActionId.value = null;
}

function clearSingleKeybinding(actionId: string) {
  const map = { ...(props.customKeybindings ?? {}) };
  delete map[actionId];
  emit('update:customKeybindings', map);
  keybindingConflictMsg.value = '';
}

function resetAllKeybindings() {
  emit('update:customKeybindings', {});
  recordingActionId.value = null;
  keybindingConflictMsg.value = '';
}

// --- Custom PDF Visual Renderer Path ---
async function handlePickPdfRenderer() {
  try {
    const picked = await pickFile(
      tr('选择自定义 PDF 渲染器可执行文件', 'Select Custom PDF Visual Renderer Executable'),
    );
    if (picked) {
      emit('update:pdfRendererPath', picked);
    }
  } catch (err) {
    emit('notify', formatUserError(err), 'error');
  }
}

function handleClearPdfRenderer() {
  emit('update:pdfRendererPath', '');
}

// --- External File Format Converters ---
const converterEditorOpen = ref(false);
const converterEditingId = ref<string | null>(null);
const convFormName = ref('');
const convFormExtensions = ref('');
const convFormCommand = ref('');
const convFormArgs = ref('');
const convFormTimeout = ref(10);
const convFormEnabled = ref(true);

const convPreviewBusy = ref(false);
const convPreviewResult = shallowRef<ConvertedFileResult | null>(null);
const convPreviewFile = ref('');

function openNewConverterForm() {
  converterEditingId.value = null;
  convFormName.value = '';
  convFormExtensions.value = '';
  convFormCommand.value = '';
  convFormArgs.value = '{input}';
  convFormTimeout.value = 10;
  convFormEnabled.value = true;
  converterEditorOpen.value = true;
}

function openEditConverterForm(rule: FileFormatConversionRule) {
  converterEditingId.value = rule.id;
  convFormName.value = rule.name;
  convFormExtensions.value = rule.extensions.join(', ');
  convFormCommand.value = rule.command;
  convFormArgs.value = rule.args.join(' ');
  convFormTimeout.value = rule.timeoutSecs || 10;
  convFormEnabled.value = rule.enabled;
  converterEditorOpen.value = true;
}

function toggleConverterEnabled(id: string, enabled: boolean) {
  const next = (props.fileFormatConverters ?? []).map((r) =>
    r.id === id ? { ...r, enabled } : r,
  );
  emit('update:fileFormatConverters', next);
}

function saveConverterForm() {
  const name = convFormName.value.trim();
  const extensions = convFormExtensions.value
    .split(/[,\s;]+/)
    .map((s) => s.trim().replace(/^\./, '').toLowerCase())
    .filter(Boolean);
  if (!name || extensions.length === 0) {
    emit(
      'notify',
      tr('请填写转换器名称和至少一个文件扩展名', 'Please enter a converter name and at least one extension'),
      'error',
    );
    return;
  }
  const existing = (props.fileFormatConverters ?? []).find(
    (r) => r.id === converterEditingId.value,
  );
  const isBuiltin = Boolean(existing?.builtin);
  const command = isBuiltin ? '' : convFormCommand.value.trim();
  if (!isBuiltin && !command) {
    emit('notify', tr('请填写外部转换命令路径或名称', 'Please enter an external converter command'), 'error');
    return;
  }
  const args = isBuiltin
    ? []
    : convFormArgs.value
        .trim()
        .split(/\s+/)
        .filter(Boolean);
  const rule: FileFormatConversionRule = {
    id: existing?.id || `custom-${Date.now().toString(36)}`,
    name,
    extensions,
    builtin: existing?.builtin ?? null,
    command,
    args,
    timeoutSecs: Math.min(120, Math.max(2, Number(convFormTimeout.value) || 10)),
    enabled: convFormEnabled.value,
  };
  const list = [...(props.fileFormatConverters ?? [])];
  const idx = list.findIndex((r) => r.id === rule.id);
  if (idx >= 0) list[idx] = rule;
  else list.push(rule);
  emit('update:fileFormatConverters', list);
  converterEditorOpen.value = false;
}

function deleteConverterRule(id: string) {
  const next = (props.fileFormatConverters ?? []).filter(
    (r) => r.id !== id || Boolean(r.builtin),
  );
  emit('update:fileFormatConverters', next);
}

function resetConverterPresets() {
  emit('update:fileFormatConverters', cloneConverterRules(DEFAULT_CONVERTER_PRESETS));
  convPreviewResult.value = null;
}

async function handleTestConversion(rule?: FileFormatConversionRule) {
  if (convPreviewBusy.value) return;
  const exts = rule?.extensions?.length ? rule.extensions : undefined;
  const picked = await pickFile(
    tr('选择要测试转换的文件', 'Select File to Test Conversion'),
    rule?.name || tr('全部文件', 'All Files'),
    exts,
  );
  if (!picked) return;
  convPreviewBusy.value = true;
  convPreviewFile.value = picked;
  convPreviewResult.value = null;
  try {
    const res = await previewExternalConversion(picked, rule ?? null);
    if (!res) {
      emit('notify', tr('未匹配到可用的转换规则', 'No matching file format conversion rule found'), 'info');
      return;
    }
    convPreviewResult.value = res;
    emit(
      'notify',
      `${tr('转换预览成功', 'Conversion preview succeeded')}: ${res.ruleName} (${res.elapsedMs}ms)`,
      'success',
    );
  } catch (err) {
    emit('notify', localizeDisplayText(formatUserError(err)), 'error');
  } finally {
    convPreviewBusy.value = false;
  }
}
</script>

<template>
  <!-- Custom Keybindings Remapper -->
  <div class="pref-shell-card pref-wizard-card" data-testid="keybindings-remapper">
    <div class="pref-wizard-head">
      <div class="pref-shell-info">
        <div class="pref-shell-title">
          <span>{{ tr('自定义快捷键映射', 'Custom Keybindings') }}</span>
        </div>
        <div class="pref-shell-desc">
          {{
            tr(
              '点击任意快捷键按钮后直接按下新组合键即可录制，自动检测按键冲突（按 Esc 取消）。',
              'Click any shortcut badge and press a new key combination to record it with automatic conflict detection (Esc to cancel).',
            )
          }}
        </div>
      </div>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-keybindings-reset"
        @click="resetAllKeybindings"
      >
        <Icon name="refresh" :size="12" /> {{ tr('恢复默认快捷键', 'Reset Defaults') }}
      </button>
    </div>

    <div v-if="keybindingConflictMsg" class="dup-err" role="alert">
      {{ keybindingConflictMsg }}
    </div>

    <div class="pref-kb-table-wrap">
      <table class="pref-data-table">
        <thead>
          <tr>
            <th>{{ tr('功能操作', 'Action') }}</th>
            <th style="width: 190px">{{ tr('当前快捷键', 'Shortcut') }}</th>
            <th style="width: 72px; text-align: right">{{ tr('重置', 'Reset') }}</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="act in KEYBINDING_ACTIONS" :key="act.id">
            <td>{{ act.label }}</td>
            <td>
              <button
                type="button"
                class="btn sm mono pref-kb-btn"
                :class="{ active: recordingActionId === act.id }"
                :data-testid="`kb-record-${act.id}`"
                @click="startRecordingKeybinding(act.id)"
                @keydown="handleRecordKeydown($event, act.id)"
              >
                {{
                  recordingActionId === act.id
                    ? tr('请按下组合键...', 'Press keys...')
                    : effectiveKeybinding(act.id)
                }}
              </button>
            </td>
            <td style="text-align: right">
              <button
                v-if="customKeybindings?.[act.id]"
                type="button"
                class="btn ghost sm"
                :title="tr('恢复默认', 'Reset')"
                @click="clearSingleKeybinding(act.id)"
              >
                <Icon name="refresh" :size="11" />
              </button>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>

  <!-- Custom PDF Visual Renderer Path -->
  <div v-if="!isHarmony" class="pref-shell-card pref-wizard-card" data-testid="pdf-renderer-panel">
    <div class="pref-shell-info">
      <div class="pref-shell-title">
        <span>{{ tr('PDF 视觉渲染器路径', 'Custom PDF Visual Renderer Path') }}</span>
        <span class="stat-pill" :class="pdfRendererPath.trim() ? 'blue' : 'green'">
          {{
            pdfRendererPath.trim()
              ? tr('自定义渲染器', 'Custom Binary')
              : tr('内置矢量光栅化', 'Built-in Rasterizer')
          }}
        </span>
      </div>
      <div class="pref-shell-desc">
        {{
          tr(
            '可选指定本地 PDF 渲染工具可执行文件路径（如 pdftoppm、mutool 或 gs）；留空时将自动使用内置矢量光栅化引擎完成离线逐页视觉对比。',
            'Optional path to a local PDF rasterizer binary (e.g. pdftoppm, mutool, or gs). When blank, the built-in vector rasterizer runs automatically offline.',
          )
        }}
      </div>
    </div>
    <div class="pdf-renderer-row">
      <input
        :value="pdfRendererPath"
        class="input mono"
        style="flex: 1"
        data-testid="input-pdf-renderer-path"
        autocorrect="off"
        autocapitalize="none"
        spellcheck="false"
        :aria-label="tr('PDF 视觉渲染器路径', 'Custom PDF Visual Renderer Path')"
        :placeholder="tr('留空自动使用内置矢量光栅化引擎（如 /usr/bin/pdftoppm）', 'Leave blank for built-in vector rasterizer (e.g. /usr/bin/pdftoppm)')"
        @input="emit('update:pdfRendererPath', ($event.target as HTMLInputElement).value)"
      />
      <button
        type="button"
        class="btn sm"
        data-testid="btn-pick-pdf-renderer"
        @click="handlePickPdfRenderer"
      >
        <Icon name="folder" :size="12" />
        {{ t('browse') }}
      </button>
      <button
        type="button"
        class="btn sm ghost"
        data-testid="btn-clear-pdf-renderer"
        :disabled="!pdfRendererPath.trim()"
        @click="handleClearPdfRenderer"
      >
        {{ tr('清空', 'Clear') }}
      </button>
    </div>
  </div>

  <!-- External File Format Converters Pipeline -->
  <div class="pref-shell-card pref-wizard-card" data-testid="file-converters-panel">
    <div class="pref-wizard-head">
      <div class="pref-shell-info">
        <div class="pref-shell-title">
          <span>{{ tr('文件格式转换器', 'File Format Converters') }}</span>
        </div>
        <div class="pref-shell-desc">
          {{
            tr(
              '对比前自动将特定格式转换为可读文本（内置 .ipynb 解析器；桌面端可按需启用外部命令行工具，安全超时保护）。',
              'Automatically convert structured or binary formats to readable text before comparing (built-in .ipynb parser; optional external CLI rules on desktop).',
            )
          }}
        </div>
      </div>
      <div style="display: flex; gap: 6px; flex-wrap: wrap">
        <button
          type="button"
          class="btn sm primary"
          data-testid="btn-converter-add"
          @click="openNewConverterForm"
        >
          <Icon name="plus" :size="12" /> {{ tr('新增规则', 'Add Rule') }}
        </button>
        <button
          type="button"
          class="btn sm"
          :disabled="convPreviewBusy"
          data-testid="btn-converter-test-any"
          @click="handleTestConversion()"
        >
          {{ convPreviewBusy ? tr('转换中...', 'Converting...') : tr('测试转换预览', 'Test Conversion') }}
        </button>
        <button type="button" class="btn sm ghost" @click="resetConverterPresets">
          {{ tr('恢复预设', 'Restore Presets') }}
        </button>
      </div>
    </div>

    <div class="pref-wizard-list">
      <div
        v-for="rule in fileFormatConverters ?? []"
        :key="rule.id"
        class="pref-wizard-row"
      >
        <label class="form-check" style="margin-right: 4px">
          <input
            type="checkbox"
            :checked="rule.enabled"
            @change="toggleConverterEnabled(rule.id, ($event.target as HTMLInputElement).checked)"
          />
        </label>
        <div class="pref-wizard-tool">
          <div class="pref-wizard-tool-top">
            <strong>{{ rule.name }}</strong>
            <span class="stat-pill blue mono">.{{ rule.extensions.join(', .') }}</span>
            <span v-if="rule.builtin" class="stat-pill green">{{ tr('内置', 'Built-in') }}</span>
            <span v-else class="stat-pill mono">{{ rule.timeoutSecs }}s</span>
          </div>
          <div v-if="!rule.builtin" class="pref-wizard-detail mono">
            {{ rule.command }} {{ rule.args.join(' ') }}
          </div>
        </div>
        <div style="display: flex; gap: 4px; flex-shrink: 0">
          <button
            type="button"
            class="btn sm"
            :disabled="convPreviewBusy"
            @click="handleTestConversion(rule)"
          >
            {{ tr('测试转换预览', 'Test Conversion') }}
          </button>
          <button
            type="button"
            class="btn sm ghost"
            :title="tr('编辑规则', 'Edit Rule')"
            @click="openEditConverterForm(rule)"
          >
            <Icon name="edit" :size="12" />
          </button>
          <button
            v-if="!rule.builtin"
            type="button"
            class="btn sm ghost danger"
            :title="tr('删除规则', 'Delete Rule')"
            @click="deleteConverterRule(rule.id)"
          >
            <Icon name="trash" :size="12" />
          </button>
        </div>
      </div>
    </div>

    <!-- Inline Add/Edit Converter Rule Form -->
    <div v-if="converterEditorOpen" class="pref-conv-editor" data-testid="converter-rule-editor">
      <div class="pref-grid-2">
        <label class="form-row">
          <span>{{ tr('规则名称', 'Rule Name') }}</span>
          <input v-model="convFormName" class="input" placeholder="Custom Decoder (.dat)" />
        </label>
        <label class="form-row">
          <span>{{ tr('扩展名（逗号分隔）', 'Extensions (comma-separated)') }}</span>
          <input
            v-model="convFormExtensions"
            class="input mono"
            autocorrect="off"
            autocapitalize="none"
            spellcheck="false"
            placeholder="plist, pb, sqlite"
          />
        </label>
      </div>
      <div class="pref-grid-3">
        <label class="form-row">
          <span>{{ tr('命令', 'Command') }}</span>
          <input
            v-model="convFormCommand"
            class="input mono"
            autocorrect="off"
            autocapitalize="none"
            spellcheck="false"
            placeholder="sqlite3"
          />
        </label>
        <label class="form-row">
          <span>{{ tr('参数（可用 {input}）', 'Arguments ({input} placeholder)') }}</span>
          <input
            v-model="convFormArgs"
            class="input mono"
            autocorrect="off"
            autocapitalize="none"
            spellcheck="false"
            placeholder="-readonly {input} .dump"
          />
        </label>
        <label class="form-row">
          <span>{{ tr('超时 (秒)', 'Timeout (s)') }}</span>
          <input v-model.number="convFormTimeout" type="number" min="2" max="120" class="input" />
        </label>
      </div>
      <div style="display: flex; align-items: center; justify-content: space-between; gap: 8px">
        <label class="form-check">
          <input v-model="convFormEnabled" type="checkbox" />
          {{ tr('启用此转换规则', 'Enable this converter rule') }}
        </label>
        <div style="display: flex; gap: 6px">
          <button type="button" class="btn sm" @click="converterEditorOpen = false">
            {{ t('cancel') }}
          </button>
          <button type="button" class="btn sm primary" @click="saveConverterForm">
            {{ t('save') }}
          </button>
        </div>
      </div>
    </div>

    <!-- Test Conversion Preview Result -->
    <div v-if="convPreviewResult" class="pref-conv-preview" data-testid="converter-preview-result">
      <div class="pref-conv-preview-head">
        <span>
          <strong>{{ convPreviewResult.ruleName }}</strong>
          · <span class="mono">{{ basename(convPreviewFile) }}</span>
        </span>
        <div style="display: flex; gap: 6px; align-items: center">
          <span class="stat-pill blue mono">{{ convPreviewResult.suggestedLanguage }}</span>
          <span class="stat-pill mono">{{ convPreviewResult.elapsedMs }} ms</span>
          <span v-if="convPreviewResult.truncated" class="stat-pill amber">
            {{ tr('已截断预览', 'Truncated') }}
          </span>
          <button type="button" class="btn ghost sm" @click="convPreviewResult = null">
            <Icon name="close" :size="11" />
          </button>
        </div>
      </div>
      <pre class="pref-conv-preview-pre mono">{{ convPreviewResult.content.slice(0, 4000) }}</pre>
    </div>
  </div>
</template>

<style scoped>
.form-row {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 12px;
  font-weight: 600;
}
.form-check {
  display: flex;
  align-items: center;
  gap: 7px;
  font-size: 12.5px;
  cursor: pointer;
}
.pref-grid-2 {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
}
.pref-grid-3 {
  display: grid;
  grid-template-columns: 1fr 1fr 1fr;
  gap: 10px;
}
.dup-err {
  color: var(--diff-red);
  font-size: 12px;
  padding: 6px 10px;
  border-radius: 6px;
  background: var(--diff-red-bg);
}
.pref-shell-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.pref-shell-info {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.pref-shell-title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text-primary);
}
.pref-shell-desc {
  font-size: 11.5px;
  line-height: 1.45;
  color: var(--text-secondary);
}
.pref-wizard-card {
  flex-direction: column;
  align-items: stretch;
  gap: 8px;
}
.pref-wizard-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 10px;
}
.pref-wizard-list {
  display: flex;
  flex-direction: column;
  border-top: 1px solid var(--border-subtle);
  margin-top: 2px;
}
.pref-wizard-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 0;
  border-bottom: 1px solid var(--border-subtle);
  font-size: 12px;
}
.pref-wizard-row:last-child {
  border-bottom: none;
  padding-bottom: 0;
}
.pref-wizard-tool {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}
.pref-wizard-tool-top {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.pref-wizard-detail {
  font-size: 11px;
  color: var(--text-secondary);
  word-break: break-word;
}
.pref-kb-table-wrap {
  max-height: 240px;
  overflow: auto;
  border: 1px solid var(--border-subtle);
  border-radius: 6px;
  background: var(--bg-panel);
}
.pref-data-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.8px;
}
.pref-data-table thead th {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  padding: 6px 8px;
  text-align: left;
  font-size: 11.2px;
  font-weight: 700;
  color: var(--text-secondary);
}
.pref-data-table tbody td {
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  vertical-align: middle;
}
.pref-data-table tbody tr:last-child td {
  border-bottom: none;
}
.pref-kb-btn {
  min-width: 128px;
  justify-content: center;
}
.pdf-renderer-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.pref-conv-editor {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
}
.pref-conv-preview {
  border: 1px solid var(--border);
  border-radius: 6px;
  background: var(--bg-panel);
  overflow: hidden;
}
.pref-conv-preview-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 8px;
  border-bottom: 1px solid var(--border-subtle);
  background: var(--bg-elevated);
  font-size: 11.5px;
  flex-wrap: wrap;
}
.pref-conv-preview-pre {
  margin: 0;
  padding: 8px 10px;
  max-height: 180px;
  overflow: auto;
  font-size: 11.2px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
}
</style>

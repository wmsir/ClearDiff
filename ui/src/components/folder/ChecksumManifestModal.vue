<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import {
  generateChecksumManifest,
  pickFile,
  pickFolder,
  readTextFile,
  saveExportReport,
  verifyChecksumManifest,
  writeClipboardText,
} from '../../api/ipc';
import type {
  ChecksumManifestAlgorithm,
  ChecksumManifestResult,
  ChecksumVerifyItem,
  ChecksumVerifyReport,
} from '../../api/types';
import { formatBytes } from '../../utils/format';

const props = defineProps<{
  open: boolean;
  leftPath: string;
  rightPath: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

type ModalTab = 'generate' | 'verify';
type SideChoice = 'left' | 'right' | 'custom';
type VerifyStatusFilter = 'all' | 'ok' | 'mismatch' | 'missing' | 'error';

const titleId = useId();
const genTabId = useId();
const verifyTabId = useId();
const genPanelId = useId();
const verifyPanelId = useId();
const algoSelectId = useId();
const verifyInputId = useId();
const verifySearchId = useId();

const modalCardRef = ref<HTMLElement | null>(null);
const activeTab = ref<ModalTab>('generate');

// Generate Manifest state
const genSide = ref<SideChoice>('left');
const genCustomRoot = ref('');
const genAlgorithm = ref<ChecksumManifestAlgorithm>('sha256');
const genBusy = ref(false);
const genError = ref<string | null>(null);
const genResult = shallowRef<ChecksumManifestResult | null>(null);

// Verify Manifest state
const verifySide = ref<SideChoice>('left');
const verifyCustomRoot = ref('');
const verifyManifestText = ref('');
const verifyLoadedFileName = ref('');
const verifyBusy = ref(false);
const verifyError = ref<string | null>(null);
const verifyReport = shallowRef<ChecksumVerifyReport | null>(null);
const verifyFilter = ref<VerifyStatusFilter>('all');
const verifySearch = ref('');

let previousFocusEl: HTMLElement | null = null;
let genSeq = 0;
let verifySeq = 0;

const genTargetRoot = computed(() => {
  if (genSide.value === 'left') return props.leftPath.trim();
  if (genSide.value === 'right') return props.rightPath.trim();
  return genCustomRoot.value.trim();
});

const verifyTargetRoot = computed(() => {
  if (verifySide.value === 'left') return props.leftPath.trim();
  if (verifySide.value === 'right') return props.rightPath.trim();
  return verifyCustomRoot.value.trim();
});

const defaultManifestFilename = computed(() => {
  const algo = String(genResult.value?.algorithm || genAlgorithm.value).toLowerCase();
  if (algo === 'md5') return 'MD5SUMS.txt';
  if (algo === 'crc32') return 'CRC32SUMS.txt';
  return 'SHA256SUMS.txt';
});

const manifestLineCount = computed(() => {
  const text = genResult.value?.manifestText ?? '';
  if (!text.trim()) return 0;
  return text.split(/\r?\n/).filter((line) => line.trim().length > 0).length;
});

const filteredVerifyItems = computed<ChecksumVerifyItem[]>(() => {
  const items = verifyReport.value?.items ?? [];
  const status = verifyFilter.value;
  const query = verifySearch.value.trim().toLowerCase();
  return items.filter((item) => {
    if (status !== 'all' && item.status !== status) return false;
    if (!query) return true;
    return (
      item.relPath.toLowerCase().includes(query) ||
      item.expected.toLowerCase().includes(query) ||
      (item.actual ?? '').toLowerCase().includes(query) ||
      (item.message ?? '').toLowerCase().includes(query)
    );
  });
});

function normalizeSideDefaults() {
  const hasLeft = Boolean(props.leftPath.trim());
  const hasRight = Boolean(props.rightPath.trim());
  if (genSide.value === 'left' && !hasLeft && hasRight) {
    genSide.value = 'right';
  } else if (genSide.value === 'right' && !hasRight && hasLeft) {
    genSide.value = 'left';
  }
  if (verifySide.value === 'left' && !hasLeft && hasRight) {
    verifySide.value = 'right';
  } else if (verifySide.value === 'right' && !hasRight && hasLeft) {
    verifySide.value = 'left';
  }
}

async function browseCustomFolder(target: 'generate' | 'verify') {
  const picked = await pickFolder(
    target === 'generate'
      ? tr('选择要生成校验清单的目录', 'Select folder to generate checksum manifest')
      : tr('选择要核验校验清单的目标目录', 'Select target folder to verify checksum manifest'),
  );
  if (!picked) return;
  if (target === 'generate') {
    genCustomRoot.value = picked;
    genSide.value = 'custom';
  } else {
    verifyCustomRoot.value = picked;
    verifySide.value = 'custom';
  }
}

async function runGenerateManifest() {
  const root = genTargetRoot.value;
  if (!root || genBusy.value) return;
  const seq = ++genSeq;
  genBusy.value = true;
  genError.value = null;
  try {
    const res = await generateChecksumManifest(root, genAlgorithm.value);
    if (seq !== genSeq) return;
    genResult.value = res;
    emit(
      'notify',
      tr('已生成校验清单，共处理文件数：', 'Generated checksum manifest, files processed: ')
        + String(res.fileCount),
      'success',
    );
  } catch (err) {
    if (seq !== genSeq) return;
    const msg = err instanceof Error ? err.message : String(err);
    genError.value = msg;
    emit('notify', msg, 'error');
  } finally {
    if (seq === genSeq) genBusy.value = false;
  }
}

async function copyGeneratedManifest() {
  const text = genResult.value?.manifestText ?? '';
  if (!text) return;
  try {
    await writeClipboardText(text);
    emit('notify', tr('已复制校验清单到剪贴板', 'Copied checksum manifest to clipboard'), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function saveGeneratedManifest() {
  const text = genResult.value?.manifestText ?? '';
  if (!text) return;
  const algo = String(genResult.value?.algorithm || genAlgorithm.value).toLowerCase();
  const extensions =
    algo === 'md5'
      ? ['md5', 'txt']
      : algo === 'crc32'
        ? ['crc32', 'sfv', 'txt']
        : ['sha256', 'txt'];
  try {
    const saved = await saveExportReport(
      defaultManifestFilename.value,
      text,
      tr('校验清单文件', 'Checksum Manifest'),
      extensions,
    );
    if (saved) {
      emit('notify', tr('已保存校验清单：', 'Saved checksum manifest: ') + saved, 'success');
    }
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function sendGeneratedToVerify() {
  const text = genResult.value?.manifestText ?? '';
  if (!text) return;
  verifyManifestText.value = text;
  verifyLoadedFileName.value = defaultManifestFilename.value;
  verifyReport.value = null;
  verifyError.value = null;
  if (genSide.value === 'left' && props.rightPath.trim()) {
    verifySide.value = 'right';
  } else if (genSide.value === 'right' && props.leftPath.trim()) {
    verifySide.value = 'left';
  } else {
    verifySide.value = genSide.value;
    if (genSide.value === 'custom') verifyCustomRoot.value = genCustomRoot.value;
  }
  activeTab.value = 'verify';
}

async function loadManifestFromFile() {
  try {
    const picked = await pickFile(
      tr('选择校验清单文件 (.sha256 / .md5 / .txt)', 'Select Checksum Manifest (.sha256 / .md5 / .txt)'),
      tr('校验清单文件', 'Checksum Manifest Files'),
      ['sha256', 'md5', 'crc32', 'sfv', 'txt'],
    );
    if (!picked) return;
    const doc = await readTextFile(picked);
    verifyManifestText.value = doc.content;
    verifyLoadedFileName.value = doc.fileName || picked;
    verifyError.value = null;
    emit('notify', tr('已加载校验清单文件：', 'Loaded checksum manifest file: ') + verifyLoadedFileName.value, 'info');
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    verifyError.value = msg;
    emit('notify', msg, 'error');
  }
}

async function runVerifyManifest() {
  const root = verifyTargetRoot.value;
  const manifest = verifyManifestText.value.trim();
  if (!root || !manifest || verifyBusy.value) return;
  const seq = ++verifySeq;
  verifyBusy.value = true;
  verifyError.value = null;
  try {
    const report = await verifyChecksumManifest(root, verifyManifestText.value);
    if (seq !== verifySeq) return;
    verifyReport.value = report;
    verifyFilter.value = 'all';
    const failures = report.mismatchCount + report.missingCount + report.errorCount;
    if (failures === 0 && report.total > 0) {
      emit(
        'notify',
        tr('校验全部通过，匹配文件数：', 'All checksums verified OK, files matched: ') + String(report.okCount),
        'success',
      );
    } else if (report.total === 0) {
      emit('notify', tr('清单中未解析到有效的校验条目', 'No valid checksum entries found in manifest'), 'info');
    } else {
      emit(
        'notify',
        tr('校验完成，发现异常条目数：', 'Verification completed with issues: ') + String(failures),
        'error',
      );
    }
  } catch (err) {
    if (seq !== verifySeq) return;
    const msg = err instanceof Error ? err.message : String(err);
    verifyError.value = msg;
    emit('notify', msg, 'error');
  } finally {
    if (seq === verifySeq) verifyBusy.value = false;
  }
}

async function copyVerifySummary() {
  const rep = verifyReport.value;
  if (!rep) return;
  const lines: string[] = [
    `# ${tr('校验清单核验报告', 'Checksum Verification Report')}`,
    `${tr('目标目录', 'Target Folder')}: ${rep.root}`,
    `OK: ${rep.okCount} | Mismatch: ${rep.mismatchCount} | Missing: ${rep.missingCount} | Error: ${rep.errorCount} | Total: ${rep.total}`,
    '',
    ...rep.items.map(
      (it) =>
        `[${it.status.toUpperCase()}] ${it.relPath} | expected=${it.expected}${it.actual ? ` | actual=${it.actual}` : ''}${it.message ? ` | ${it.message}` : ''}`,
    ),
  ];
  try {
    await writeClipboardText(lines.join('\n'));
    emit('notify', tr('已复制核验报告摘要', 'Copied verification summary to clipboard'), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function statusBadgeText(status: ChecksumVerifyItem['status']): string {
  switch (status) {
    case 'ok':
      return tr('通过', 'OK');
    case 'mismatch':
      return tr('不匹配', 'Mismatch');
    case 'missing':
      return tr('缺失', 'Missing');
    default:
      return tr('错误', 'Error');
  }
}

function statusBadgeClass(status: ChecksumVerifyItem['status']): string {
  switch (status) {
    case 'ok':
      return 'green';
    case 'missing':
      return 'amber';
    default:
      return 'red';
  }
}

function shortHash(hash?: string | null): string {
  if (!hash) return '—';
  if (hash.length <= 18) return hash;
  return `${hash.slice(0, 12)}…${hash.slice(-6)}`;
}

function onTabKeyDown(ev: KeyboardEvent) {
  if (ev.key === 'ArrowRight' || ev.key === 'ArrowLeft') {
    ev.preventDefault();
    activeTab.value = activeTab.value === 'generate' ? 'verify' : 'generate';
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
      previousFocusEl = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      normalizeSideDefaults();
      window.addEventListener('keydown', onKeyDown);
      void nextTick(() => {
        modalCardRef.value?.focus();
      });
    } else {
      window.removeEventListener('keydown', onKeyDown);
      previousFocusEl?.focus?.();
      previousFocusEl = null;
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
    class="cm-overlay"
    role="dialog"
    aria-modal="true"
    :aria-labelledby="titleId"
    data-testid="checksum-manifest-modal"
    @click.self="emit('close')"
  >
    <div ref="modalCardRef" class="cm-card" tabindex="-1">
      <div class="cm-head">
        <div class="cm-title-wrap">
          <Icon name="check" :size="15" />
          <h1 :id="titleId" class="cm-title">{{ tr('校验清单生成与核验', 'Checksum Manifest Generator & Verifier') }}</h1>
        </div>
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-cm-close"
          :aria-label="t('close')"
          @click="emit('close')"
        >
          <Icon name="close" :size="13" />
        </button>
      </div>

      <div class="cm-tabs" role="tablist" :aria-label="tr('校验清单功能切换', 'Checksum manifest modes')" @keydown="onTabKeyDown">
        <button
          :id="genTabId"
          type="button"
          role="tab"
          class="cm-tab"
          data-testid="tab-cm-generate"
          :class="{ active: activeTab === 'generate' }"
          :aria-selected="activeTab === 'generate'"
          :aria-controls="genPanelId"
          :tabindex="activeTab === 'generate' ? 0 : -1"
          @click="activeTab = 'generate'"
        >
          <Icon name="file" :size="13" />
          {{ tr('生成校验清单', 'Generate Manifest') }}
          <span v-if="genResult" class="cm-tab-badge">{{ genResult.fileCount }}</span>
        </button>
        <button
          :id="verifyTabId"
          type="button"
          role="tab"
          class="cm-tab"
          data-testid="tab-cm-verify"
          :class="{ active: activeTab === 'verify' }"
          :aria-selected="activeTab === 'verify'"
          :aria-controls="verifyPanelId"
          :tabindex="activeTab === 'verify' ? 0 : -1"
          @click="activeTab = 'verify'"
        >
          <Icon name="check" :size="13" />
          {{ tr('核验校验清单', 'Verify Manifest') }}
          <span
            v-if="verifyReport"
            class="cm-tab-badge"
            :class="{
              ok: verifyReport.mismatchCount + verifyReport.missingCount + verifyReport.errorCount === 0 && verifyReport.total > 0,
              warn: verifyReport.mismatchCount + verifyReport.missingCount + verifyReport.errorCount > 0,
            }"
          >
            {{ verifyReport.okCount }}/{{ verifyReport.total }}
          </span>
        </button>
      </div>

      <div class="cm-body">
        <!-- Tab 1: Generate Manifest -->
        <div
          v-show="activeTab === 'generate'"
          :id="genPanelId"
          role="tabpanel"
          :aria-labelledby="genTabId"
          class="cm-pane"
          data-testid="cm-pane-generate"
        >
          <div class="cm-controls-card">
            <div class="cm-control-row">
              <span class="cm-field-label">{{ tr('目标目录', 'Source Folder') }}</span>
              <div class="cm-side-seg" role="group" :aria-label="tr('选择源目录', 'Select source folder')">
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-cm-gen-side-left"
                  :class="{ active: genSide === 'left' }"
                  :disabled="!leftPath.trim()"
                  @click="genSide = 'left'"
                >
                  {{ t('leftSide') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-cm-gen-side-right"
                  :class="{ active: genSide === 'right' }"
                  :disabled="!rightPath.trim()"
                  @click="genSide = 'right'"
                >
                  {{ t('rightSide') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-cm-gen-browse"
                  :class="{ active: genSide === 'custom' }"
                  @click="browseCustomFolder('generate')"
                >
                  <Icon name="folder" :size="12" />
                  {{ t('browse') }}
                </button>
              </div>
              <span class="cm-path-preview mono" :title="genTargetRoot || undefined">
                {{ genTargetRoot || tr('请先选择目录...', 'Select a folder first...') }}
              </span>
            </div>

            <div class="cm-control-row">
              <label :for="algoSelectId" class="cm-field-label">{{ tr('校验算法', 'Algorithm') }}</label>
              <select
                :id="algoSelectId"
                v-model="genAlgorithm"
                class="select cm-algo-select"
                data-testid="select-cm-algo"
              >
                <option value="sha256">SHA-256 (SHA256SUMS.txt)</option>
                <option value="md5">MD5 (MD5SUMS.txt)</option>
                <option value="crc32">CRC32 (CRC32SUMS.txt)</option>
              </select>
              <div style="flex: 1" />
              <button
                type="button"
                class="btn primary"
                data-testid="btn-cm-generate"
                :disabled="genBusy || !genTargetRoot"
                @click="runGenerateManifest"
              >
                <Icon name="play" :size="12" />
                {{ genBusy ? tr('正在计算...', 'Computing...') : tr('生成校验清单', 'Generate Manifest') }}
              </button>
            </div>
          </div>

          <div v-if="genError" class="cm-error-banner" role="alert">
            {{ genError }}
          </div>

          <div v-if="genBusy" class="cm-loading-box" role="status" aria-live="polite">
            <span class="cm-spinner" aria-hidden="true" />
            <span>{{ tr('正在扫描文件并计算校验摘要...', 'Scanning files and computing checksums...') }}</span>
          </div>

          <template v-else-if="genResult">
            <div class="cm-summary-strip" aria-live="polite">
              <span class="stat-pill blue mono">{{ String(genResult.algorithm).toUpperCase() }}</span>
              <span class="stat-pill">
                {{ tr('文件数', 'Files') }}: {{ genResult.fileCount }}
              </span>
              <span class="stat-pill mono">
                {{ tr('总大小', 'Total Size') }}: {{ formatBytes(genResult.totalBytes) }}
              </span>
              <span class="stat-pill mono">
                {{ defaultManifestFilename }} ({{ manifestLineCount }} {{ tr('行', 'lines') }})
              </span>
              <span v-if="genResult.truncated" class="stat-pill amber">
                {{ tr('结果已按文件上限截断', 'Truncated at file limit') }}
              </span>
              <div style="flex: 1" />
              <button
                type="button"
                class="btn sm"
                data-testid="btn-cm-send-to-verify"
                :disabled="!genResult.manifestText"
                :title="tr('将此清单带入核验标签页，快速核验对侧目录', 'Load this manifest into Verify tab to check against the opposite folder')"
                @click="sendGeneratedToVerify"
              >
                <Icon name="arrowRight" :size="12" />
                {{ tr('去核验', 'Verify Now') }}
              </button>
              <button
                type="button"
                class="btn sm"
                data-testid="btn-cm-copy"
                :disabled="!genResult.manifestText"
                @click="copyGeneratedManifest"
              >
                <Icon name="clipboard" :size="12" />
                {{ tr('复制', 'Copy') }}
              </button>
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-cm-save"
                :disabled="!genResult.manifestText"
                @click="saveGeneratedManifest"
              >
                <Icon name="download" :size="12" />
                {{ tr('保存清单', 'Save File') }}
              </button>
            </div>

            <textarea
              :value="genResult.manifestText"
              readonly
              spellcheck="false"
              rows="12"
              class="cm-textarea mono"
              data-testid="textarea-cm-generated"
              :aria-label="tr('生成的校验清单预览', 'Generated checksum manifest preview')"
            />
          </template>

          <div v-else class="cm-empty-box">
            <Icon name="file" :size="30" />
            <div class="cm-empty-title">{{ tr('一键生成标准校验清单', 'Generate Standard Checksum Manifest') }}</div>
            <div class="cm-empty-sub">
              {{
                tr(
                  '支持 SHA-256 / MD5 / CRC32，输出兼容常见校验工具的标准清单格式，可用于归档留证与跨端一致性核验',
                  'Supports SHA-256, MD5, and CRC32 in standard manifest format for release verification and integrity auditing',
                )
              }}
            </div>
          </div>
        </div>

        <!-- Tab 2: Verify Manifest -->
        <div
          v-show="activeTab === 'verify'"
          :id="verifyPanelId"
          role="tabpanel"
          :aria-labelledby="verifyTabId"
          class="cm-pane"
          data-testid="cm-pane-verify"
        >
          <div class="cm-controls-card">
            <div class="cm-control-row">
              <span class="cm-field-label">{{ tr('核验目录', 'Target Folder') }}</span>
              <div class="cm-side-seg" role="group" :aria-label="tr('选择核验目录', 'Select target folder')">
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-cm-verify-side-left"
                  :class="{ active: verifySide === 'left' }"
                  :disabled="!leftPath.trim()"
                  @click="verifySide = 'left'"
                >
                  {{ t('leftSide') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-cm-verify-side-right"
                  :class="{ active: verifySide === 'right' }"
                  :disabled="!rightPath.trim()"
                  @click="verifySide = 'right'"
                >
                  {{ t('rightSide') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-cm-verify-browse"
                  :class="{ active: verifySide === 'custom' }"
                  @click="browseCustomFolder('verify')"
                >
                  <Icon name="folder" :size="12" />
                  {{ t('browse') }}
                </button>
              </div>
              <span class="cm-path-preview mono" :title="verifyTargetRoot || undefined">
                {{ verifyTargetRoot || tr('请先选择目录...', 'Select a folder first...') }}
              </span>
            </div>

            <div class="cm-input-head">
              <label :for="verifyInputId" class="cm-field-label">
                {{ tr('校验清单内容', 'Manifest Text') }}
                <span v-if="verifyLoadedFileName" class="cm-loaded-name mono">({{ verifyLoadedFileName }})</span>
              </label>
              <div class="cm-input-actions">
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-cm-load-file"
                  @click="loadManifestFromFile"
                >
                  <Icon name="file" :size="12" />
                  {{ tr('加载清单文件 (.sha256/.md5/.txt)', 'Load Manifest File') }}
                </button>
                <button
                  v-if="verifyManifestText.trim()"
                  type="button"
                  class="btn sm ghost"
                  @click="verifyManifestText = ''; verifyLoadedFileName = ''; verifyReport = null"
                >
                  {{ tr('清空', 'Clear') }}
                </button>
                <button
                  type="button"
                  class="btn sm primary"
                  data-testid="btn-cm-verify"
                  :disabled="verifyBusy || !verifyTargetRoot || !verifyManifestText.trim()"
                  @click="runVerifyManifest"
                >
                  <Icon name="check" :size="12" />
                  {{ verifyBusy ? tr('核验中...', 'Verifying...') : tr('开始核验', 'Verify Manifest') }}
                </button>
              </div>
            </div>

            <textarea
              :id="verifyInputId"
              v-model="verifyManifestText"
              rows="5"
              spellcheck="false"
              class="cm-textarea cm-textarea-sm mono"
              data-testid="textarea-cm-verify-input"
              :placeholder="tr('在此粘贴校验清单文本（每行格式如：<哈希值>  <相对路径>），或点击上方按钮加载 .sha256 / .md5 / .txt 文件...', 'Paste manifest lines (e.g. <hash>  <relative/path>) or load a .sha256 / .md5 / .txt file above...')"
            />
          </div>

          <div v-if="verifyError" class="cm-error-banner" role="alert">
            {{ verifyError }}
          </div>

          <div v-if="verifyBusy" class="cm-loading-box" role="status" aria-live="polite">
            <span class="cm-spinner" aria-hidden="true" />
            <span>{{ tr('正在逐项核验目标目录文件完整性...', 'Verifying file integrity against manifest...') }}</span>
          </div>

          <template v-else-if="verifyReport">
            <div class="cm-verify-toolbar" aria-live="polite">
              <button
                type="button"
                class="stat-pill cm-filter-pill"
                data-testid="pill-cm-all"
                :class="{ 'is-active': verifyFilter === 'all' }"
                @click="verifyFilter = 'all'"
              >
                {{ tr('全部', 'All') }}: {{ verifyReport.total }}
              </button>
              <button
                type="button"
                class="stat-pill green cm-filter-pill"
                data-testid="pill-cm-ok"
                :class="{ 'is-active': verifyFilter === 'ok' }"
                @click="verifyFilter = verifyFilter === 'ok' ? 'all' : 'ok'"
              >
                {{ tr('通过', 'OK') }}: {{ verifyReport.okCount }}
              </button>
              <button
                type="button"
                class="stat-pill red cm-filter-pill"
                data-testid="pill-cm-mismatch"
                :class="{ 'is-active': verifyFilter === 'mismatch' }"
                @click="verifyFilter = verifyFilter === 'mismatch' ? 'all' : 'mismatch'"
              >
                {{ tr('不匹配', 'Mismatch') }}: {{ verifyReport.mismatchCount }}
              </button>
              <button
                type="button"
                class="stat-pill amber cm-filter-pill"
                data-testid="pill-cm-missing"
                :class="{ 'is-active': verifyFilter === 'missing' }"
                @click="verifyFilter = verifyFilter === 'missing' ? 'all' : 'missing'"
              >
                {{ tr('缺失', 'Missing') }}: {{ verifyReport.missingCount }}
              </button>
              <button
                type="button"
                class="stat-pill red cm-filter-pill"
                data-testid="pill-cm-error"
                :class="{ 'is-active': verifyFilter === 'error' }"
                @click="verifyFilter = verifyFilter === 'error' ? 'all' : 'error'"
              >
                {{ tr('错误', 'Error') }}: {{ verifyReport.errorCount }}
              </button>
              <div style="flex: 1" />
              <label :for="verifySearchId" class="sr-only">{{ tr('筛选路径或哈希', 'Filter path or hash') }}</label>
              <input
                :id="verifySearchId"
                v-model="verifySearch"
                class="input cm-search-input"
                data-testid="input-cm-verify-filter"
                :placeholder="tr('过滤路径或哈希...', 'Filter path or hash...')"
              />
              <button
                type="button"
                class="btn sm ghost"
                data-testid="btn-cm-copy-verify"
                @click="copyVerifySummary"
              >
                <Icon name="clipboard" :size="12" />
                {{ tr('复制结果', 'Copy Report') }}
              </button>
            </div>

            <div class="cm-table-wrap">
              <table class="cm-table" data-testid="cm-verify-table">
                <thead>
                  <tr>
                    <th scope="col" style="width: 92px">{{ tr('状态', 'Status') }}</th>
                    <th scope="col">{{ tr('相对路径', 'Relative Path') }}</th>
                    <th scope="col" style="width: 24%">{{ tr('期望摘要', 'Expected') }}</th>
                    <th scope="col" style="width: 26%">{{ tr('实际摘要 / 说明', 'Actual / Message') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-if="filteredVerifyItems.length === 0">
                    <td colspan="4" class="cm-table-empty">
                      {{ tr('当前筛选条件下暂无条目', 'No entries match the current filter') }}
                    </td>
                  </tr>
                  <tr
                    v-for="(item, idx) in filteredVerifyItems"
                    :key="`${item.relPath}:${idx}`"
                    :class="`row-${item.status}`"
                  >
                    <td>
                      <span class="stat-pill" :class="statusBadgeClass(item.status)">
                        {{ statusBadgeText(item.status) }}
                      </span>
                    </td>
                    <td class="mono cm-path-cell" :title="item.relPath">{{ item.relPath }}</td>
                    <td class="mono cm-hash-cell" :title="item.expected">{{ shortHash(item.expected) }}</td>
                    <td class="mono cm-hash-cell" :title="item.actual || item.message || undefined">
                      <template v-if="item.actual">{{ shortHash(item.actual) }}</template>
                      <span v-else-if="item.message" class="cm-msg-text">{{ item.message }}</span>
                      <span v-else>—</span>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </template>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.cm-overlay {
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
.cm-card {
  width: min(860px, calc(100vw - 24px));
  max-height: min(84vh, calc(100vh - 24px));
  background: var(--bg-panel);
  border: 1px solid var(--border);
  border-radius: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  min-width: 0;
  outline: none;
}
.cm-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 10px 14px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.cm-title-wrap {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.cm-title {
  margin: 0;
  font-size: 13.5px;
  font-weight: 700;
  color: var(--text-primary);
}
.cm-tabs {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 6px 14px 0;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  flex-shrink: 0;
}
.cm-tab {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 7px 12px;
  border: none;
  border-bottom: 2px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 12.2px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
}
.cm-tab:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
  border-radius: 6px 6px 0 0;
}
.cm-tab.active {
  color: var(--accent-text);
  border-bottom-color: var(--accent);
  font-weight: 600;
}
.cm-tab-badge {
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 11px;
  font-weight: 600;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.cm-tab-badge.ok {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.cm-tab-badge.warn {
  background: var(--diff-red-bg);
  color: var(--diff-red);
}
.cm-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.cm-pane {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
  flex: 1;
}
.cm-controls-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.cm-control-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
}
.cm-field-label {
  font-size: 11.8px;
  font-weight: 600;
  color: var(--text-secondary);
  white-space: nowrap;
}
.cm-side-seg {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.cm-path-preview {
  flex: 1;
  min-width: 140px;
  font-size: 11.4px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.cm-algo-select {
  min-width: 210px;
}
.cm-input-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.cm-loaded-name {
  font-weight: 400;
  color: var(--text-muted);
  margin-left: 4px;
}
.cm-input-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.cm-summary-strip,
.cm-verify-toolbar {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.cm-filter-pill {
  border: 1px solid transparent;
  cursor: pointer;
}
.cm-filter-pill.is-active {
  border-color: var(--accent);
  box-shadow: 0 0 0 1px var(--accent);
  font-weight: 700;
}
.cm-search-input {
  width: 170px;
}
.cm-textarea {
  width: 100%;
  min-height: 220px;
  max-height: 360px;
  padding: 9px 10px;
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-input);
  color: var(--text-primary);
  font-size: 11.6px;
  line-height: 1.5;
  resize: vertical;
  outline: none;
}
.cm-textarea-sm {
  min-height: 102px;
  max-height: 180px;
}
.cm-textarea:focus {
  border-color: var(--accent);
  box-shadow: 0 0 0 2.5px var(--accent-soft);
}
.cm-error-banner {
  padding: 8px 10px;
  border-radius: 6px;
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border: 1px solid var(--diff-red);
  font-size: 12px;
}
.cm-loading-box {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 10px;
  padding: 28px 12px;
  color: var(--text-secondary);
  font-size: 12.2px;
}
.cm-spinner {
  width: 15px;
  height: 15px;
  border-radius: 50%;
  border: 2px solid var(--accent);
  border-top-color: transparent;
  animation: cm-spin 0.8s linear infinite;
}
@keyframes cm-spin {
  to {
    transform: rotate(360deg);
  }
}
@media (prefers-reduced-motion: reduce) {
  .cm-spinner {
    animation: none;
  }
}
.cm-empty-box {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 36px 20px;
  color: var(--text-muted);
  text-align: center;
}
.cm-empty-title {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--text-primary);
}
.cm-empty-sub {
  max-width: 520px;
  font-size: 12px;
  line-height: 1.5;
}
.cm-table-wrap {
  border: 1px solid var(--border);
  border-radius: 7px;
  overflow: auto;
  max-height: 290px;
  background: var(--bg-panel);
}
.cm-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.8px;
  table-layout: fixed;
}
.cm-table th {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  text-align: left;
  padding: 6px 8px;
  border-bottom: 1px solid var(--border);
  font-weight: 600;
}
.cm-table td {
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.cm-table tr.row-mismatch,
.cm-table tr.row-error {
  background: var(--diff-red-bg);
}
.cm-table tr.row-missing {
  background: var(--diff-amber-bg);
}
.cm-table-empty {
  text-align: center;
  padding: 20px 8px;
  color: var(--text-muted);
}
.cm-path-cell {
  color: var(--text-primary);
}
.cm-hash-cell {
  color: var(--text-secondary);
  font-size: 11.2px;
}
.cm-msg-text {
  color: var(--diff-red);
}
.mono {
  font-family: var(--font-mono);
}
.sr-only {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  margin: -1px;
  overflow: hidden;
  clip-path: inset(50%);
  white-space: nowrap;
  border: 0;
}
</style>

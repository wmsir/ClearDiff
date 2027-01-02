<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import {
  gitAmAbort,
  gitAmPatch,
  gitBisectMark,
  gitBisectReset,
  gitBisectStart,
  gitBisectStatus,
  gitCreateTag,
  gitDeleteTag,
  gitFormatPatch,
  gitListTags,
  gitPushTag,
  pickFile,
  pickFolder,
  writeClipboardText,
} from '../../api/ipc';
import type { GitActionResult, GitBisectStatus, GitTagInfo } from '../../api/types';
import { appConfirm } from '../../composables/useAppDialog';

type BisectTagTab = 'bisect' | 'tags' | 'patches';

const props = withDefaults(
  defineProps<{
    repoPath: string;
    currentBranch?: string;
    remoteBranches?: string[];
    initialTab?: BisectTagTab;
  }>(),
  {
    currentBranch: '',
    remoteBranches: () => [],
    initialTab: 'bisect',
  },
);

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'repo-mutated'): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const uid = useId();
const TAB_ORDER: readonly BisectTagTab[] = ['bisect', 'tags', 'patches'];
const activeTab = ref<BisectTagTab>(props.initialTab);
const hasRepo = computed(() => Boolean(props.repoPath.trim()));

const availableRemotes = computed<string[]>(() => {
  const seen = new Set<string>();
  for (const rb of props.remoteBranches ?? []) {
    const slash = rb.indexOf('/');
    if (slash > 0) {
      seen.add(rb.slice(0, slash));
    }
  }
  if (seen.size === 0) seen.add('origin');
  return Array.from(seen);
});

function tabId(tab: BisectTagTab): string {
  return `${uid}-tab-${tab}`;
}

function onTabListKeydown(ev: KeyboardEvent) {
  const idx = TAB_ORDER.indexOf(activeTab.value);
  if (idx < 0) return;
  let nextIdx = -1;
  if (ev.key === 'ArrowRight') nextIdx = (idx + 1) % TAB_ORDER.length;
  else if (ev.key === 'ArrowLeft') nextIdx = (idx - 1 + TAB_ORDER.length) % TAB_ORDER.length;
  else if (ev.key === 'Home') nextIdx = 0;
  else if (ev.key === 'End') nextIdx = TAB_ORDER.length - 1;
  if (nextIdx >= 0) {
    ev.preventDefault();
    const next = TAB_ORDER[nextIdx];
    activeTab.value = next;
    document.getElementById(tabId(next))?.focus();
  }
}

function onGlobalKeydown(ev: KeyboardEvent) {
  if (ev.key === 'Escape') {
    ev.stopPropagation();
    emit('close');
  }
}

async function copyTextItem(label: string, text: string) {
  if (!text) return;
  try {
    await writeClipboardText(text);
    emit('notify', `${tr('已复制', 'Copied')} ${label}: ${text}`, 'info');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------------------------------------------------------------------------
// Tab 1: Git Bisect
// ---------------------------------------------------------------------------
const bisectStatus = shallowRef<GitBisectStatus | null>(null);
const bisectLoading = ref(false);
const bisectBusy = ref(false);
const bisectError = ref<string | null>(null);
const bisectBadRef = ref('HEAD');
const bisectGoodRef = ref('');
const bisectLastResult = shallowRef<GitActionResult | null>(null);
let bisectLoadedOnce = false;

async function refreshBisectStatus() {
  const root = props.repoPath.trim();
  if (!root || bisectLoading.value) return;
  bisectLoading.value = true;
  bisectError.value = null;
  try {
    bisectStatus.value = await gitBisectStatus(root);
    bisectLoadedOnce = true;
  } catch (err) {
    bisectError.value = String(err);
  } finally {
    bisectLoading.value = false;
  }
}

async function handleStartBisect() {
  const root = props.repoPath.trim();
  const bad = bisectBadRef.value.trim();
  const good = bisectGoodRef.value.trim();
  if (!root || !bad || !good || bisectBusy.value) return;
  bisectBusy.value = true;
  bisectError.value = null;
  bisectLastResult.value = null;
  try {
    const st = await gitBisectStart(root, bad, good);
    bisectStatus.value = st;
    emit(
      'notify',
      st.culpritHash
        ? `${tr('已定位问题提交', 'Culprit commit found')}: ${st.culpritHash.slice(0, 8)}`
        : tr('已启动 Git 二分排错', 'Started Git bisect session'),
      'success',
    );
    emit('repo-mutated');
  } catch (err) {
    bisectError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    bisectBusy.value = false;
  }
}

async function handleMarkBisect(action: 'good' | 'bad' | 'skip') {
  const root = props.repoPath.trim();
  if (!root || bisectBusy.value) return;
  bisectBusy.value = true;
  bisectError.value = null;
  bisectLastResult.value = null;
  try {
    const st = await gitBisectMark(root, action);
    bisectStatus.value = st;
    if (st.culpritHash) {
      emit(
        'notify',
        `${tr('二分排错完成，首个异常提交', 'Bisect finished — first bad commit')}: ${st.culpritHash.slice(0, 8)}`,
        'success',
      );
    } else {
      const label =
        action === 'good'
          ? tr('已标记为正常 (Good)', 'Marked commit as Good')
          : action === 'bad'
            ? tr('已标记为异常 (Bad)', 'Marked commit as Bad')
            : tr('已跳过当前提交 (Skip)', 'Skipped current commit');
      emit('notify', label, 'info');
    }
    emit('repo-mutated');
  } catch (err) {
    bisectError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    bisectBusy.value = false;
  }
}

async function handleResetBisect() {
  const root = props.repoPath.trim();
  if (!root || bisectBusy.value) return;
  bisectBusy.value = true;
  bisectError.value = null;
  try {
    const res = await gitBisectReset(root);
    bisectLastResult.value = res;
    emit(
      'notify',
      res.summary || tr('已重置并退出二分排错', 'Reset and exited Git bisect'),
      res.ok ? 'success' : 'error',
    );
    await refreshBisectStatus();
    emit('repo-mutated');
  } catch (err) {
    bisectError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    bisectBusy.value = false;
  }
}

// ---------------------------------------------------------------------------
// Tab 2: Git Tags
// ---------------------------------------------------------------------------
const tags = shallowRef<GitTagInfo[]>([]);
const tagsLoading = ref(false);
const tagsError = ref<string | null>(null);
const tagFilter = ref('');
const tagPushRemote = ref(availableRemotes.value[0] || 'origin');
const newTagName = ref('');
const newTagTarget = ref('');
const newTagMessage = ref('');
const tagCreateBusy = ref(false);
const tagActionBusyName = ref<string | null>(null);
let tagsLoadedOnce = false;

const filteredTags = computed<GitTagInfo[]>(() => {
  const q = tagFilter.value.trim().toLowerCase();
  if (!q) return tags.value;
  return tags.value.filter(
    (item) =>
      item.name.toLowerCase().includes(q) ||
      item.hash.toLowerCase().includes(q) ||
      item.message.toLowerCase().includes(q) ||
      item.date.toLowerCase().includes(q),
  );
});

async function loadTags() {
  const root = props.repoPath.trim();
  if (!root || tagsLoading.value) return;
  tagsLoading.value = true;
  tagsError.value = null;
  try {
    tags.value = await gitListTags(root, 200);
    tagsLoadedOnce = true;
  } catch (err) {
    tagsError.value = String(err);
    tags.value = [];
  } finally {
    tagsLoading.value = false;
  }
}

async function handleCreateTag() {
  const root = props.repoPath.trim();
  const name = newTagName.value.trim();
  if (!root || !name || tagCreateBusy.value) return;
  const target = newTagTarget.value.trim() || null;
  const message = newTagMessage.value.trim() || null;
  tagCreateBusy.value = true;
  tagsError.value = null;
  try {
    const res = await gitCreateTag(root, name, target, message);
    emit(
      'notify',
      res.summary || `${tr('已创建标签', 'Created tag')}: ${name}`,
      res.ok ? 'success' : 'error',
    );
    if (res.ok) {
      newTagName.value = '';
      newTagTarget.value = '';
      newTagMessage.value = '';
      await loadTags();
      emit('repo-mutated');
    }
  } catch (err) {
    tagsError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    tagCreateBusy.value = false;
  }
}

async function handlePushTag(tag: GitTagInfo) {
  const root = props.repoPath.trim();
  const remote = tagPushRemote.value.trim() || 'origin';
  if (!root || tagActionBusyName.value !== null) return;
  tagActionBusyName.value = tag.name;
  tagsError.value = null;
  try {
    const res = await gitPushTag(root, remote, tag.name);
    emit(
      'notify',
      res.summary || `${tr('已推送标签', 'Pushed tag')} ${tag.name} → ${remote}`,
      res.ok ? 'success' : 'error',
    );
  } catch (err) {
    tagsError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    tagActionBusyName.value = null;
  }
}

async function handleDeleteTag(tag: GitTagInfo) {
  const root = props.repoPath.trim();
  if (!root || tagActionBusyName.value !== null) return;
  const confirmed = await appConfirm(
    `${tr('确认永久删除本地标签', 'Permanently delete local tag')} "${tag.name}" (${tag.hash.slice(0, 8)})?`,
    {
      title: tr('删除标签确认', 'Confirm Delete Tag'),
      confirmText: tr('确认删除', 'Delete'),
      cancelText: t('cancel'),
      danger: true,
    },
  );
  if (!confirmed) return;
  tagActionBusyName.value = tag.name;
  tagsError.value = null;
  try {
    const res = await gitDeleteTag(root, tag.name);
    emit(
      'notify',
      res.summary || `${tr('已删除标签', 'Deleted tag')}: ${tag.name}`,
      res.ok ? 'success' : 'error',
    );
    if (res.ok) {
      await loadTags();
      emit('repo-mutated');
    }
  } catch (err) {
    tagsError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    tagActionBusyName.value = null;
  }
}

// ---------------------------------------------------------------------------
// Tab 3: Format-Patch & AM
// ---------------------------------------------------------------------------
const formatPatchRange = ref('HEAD~3..HEAD');
const formatPatchOutDir = ref('');
const formatPatchBusy = ref(false);
const formatPatchError = ref<string | null>(null);
const generatedPatchFiles = shallowRef<string[]>([]);

const amPatchPath = ref('');
const amBusy = ref(false);
const amError = ref<string | null>(null);
const amResult = shallowRef<GitActionResult | null>(null);

async function browseFormatPatchDir() {
  try {
    const dir = await pickFolder(
      tr('选择补丁序列输出目录', 'Select Patch Series Output Directory'),
    );
    if (dir) formatPatchOutDir.value = dir;
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function handleRunFormatPatch() {
  const root = props.repoPath.trim();
  const rangeSpec = formatPatchRange.value.trim();
  let outDir = formatPatchOutDir.value.trim();
  if (!root || !rangeSpec || formatPatchBusy.value) return;
  if (!outDir) {
    const picked = await pickFolder(
      tr('选择补丁序列输出目录', 'Select Patch Series Output Directory'),
    );
    if (!picked) return;
    formatPatchOutDir.value = picked;
    outDir = picked;
  }
  formatPatchBusy.value = true;
  formatPatchError.value = null;
  try {
    const files = await gitFormatPatch(root, rangeSpec, outDir);
    generatedPatchFiles.value = files;
    emit(
      'notify',
      `${tr('已导出邮件补丁序列，共生成文件数', 'Exported patch series, generated files')}: ${files.length}`,
      'success',
    );
  } catch (err) {
    formatPatchError.value = String(err);
    generatedPatchFiles.value = [];
    emit('notify', String(err), 'error');
  } finally {
    formatPatchBusy.value = false;
  }
}

async function browseAmPatchFile() {
  try {
    const picked = await pickFile(
      tr('选择要应用的 .patch 补丁文件', 'Select .patch File to Apply'),
      'Git Patch',
      ['patch', 'mbox', 'diff'],
    );
    if (picked) amPatchPath.value = picked;
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function handleRunAmPatch() {
  const root = props.repoPath.trim();
  const patchFile = amPatchPath.value.trim();
  if (!root || !patchFile || amBusy.value) return;
  amBusy.value = true;
  amError.value = null;
  amResult.value = null;
  try {
    const res = await gitAmPatch(root, patchFile);
    amResult.value = res;
    emit(
      'notify',
      res.summary ||
        (res.hasConflicts
          ? tr('应用补丁遇到冲突，可解决后继续或点击中止 AM', 'Patch application hit conflicts; resolve or click Abort AM')
          : tr('补丁已成功应用并生成提交', 'Patch applied and committed')),
      res.ok && !res.hasConflicts ? 'success' : 'error',
    );
    emit('repo-mutated');
  } catch (err) {
    amError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    amBusy.value = false;
  }
}

async function handleRunAmAbort() {
  const root = props.repoPath.trim();
  if (!root || amBusy.value) return;
  amBusy.value = true;
  amError.value = null;
  try {
    const res = await gitAmAbort(root);
    amResult.value = res;
    emit(
      'notify',
      res.summary || tr('已中止 git am 并恢复仓库状态', 'Aborted git am and restored repository'),
      res.ok ? 'success' : 'error',
    );
    emit('repo-mutated');
  } catch (err) {
    amError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    amBusy.value = false;
  }
}

watch(
  activeTab,
  (tab) => {
    if (!hasRepo.value) return;
    if (tab === 'bisect' && !bisectLoadedOnce) {
      void refreshBisectStatus();
    } else if (tab === 'tags' && !tagsLoadedOnce) {
      void loadTags();
    }
  },
  { immediate: true },
);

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
    data-testid="git-bisect-tag-modal"
    @mousedown.self="emit('close')"
  >
    <div
      class="modal-card gbt-card"
      role="dialog"
      aria-modal="true"
      :aria-label="tr('二分排错、标签管理与补丁序列', 'Bisect, Tags & Patch Series')"
    >
      <!-- Header -->
      <div class="modal-header gbt-header">
        <div class="gbt-head-title">
          <Icon name="gitBranch" :size="15" />
          <strong>{{ tr('二分排错、标签与补丁序列', 'Bisect, Tags & Patch Series') }}</strong>
          <span v-if="currentBranch" class="stat-pill blue mono">{{ currentBranch }}</span>
          <span v-if="bisectStatus?.active" class="stat-pill amber">
            {{ tr('二分进行中', 'Bisect Active') }}
          </span>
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

      <!-- Accessible 3-Tab Bar -->
      <div
        class="gbt-tablist"
        role="tablist"
        :aria-label="tr('二分与标签工具标签页', 'Bisect and tags tool tabs')"
        @keydown="onTabListKeydown"
      >
        <button
          :id="tabId('bisect')"
          type="button"
          role="tab"
          class="gbt-tab"
          data-testid="tab-git-bisect"
          :aria-selected="activeTab === 'bisect'"
          :tabindex="activeTab === 'bisect' ? 0 : -1"
          @click="activeTab = 'bisect'"
        >
          {{ tr('二分排错', 'Bisect') }}
          <span v-if="bisectStatus?.active" class="gbt-dot active" aria-hidden="true" />
        </button>
        <button
          :id="tabId('tags')"
          type="button"
          role="tab"
          class="gbt-tab"
          data-testid="tab-git-tags"
          :aria-selected="activeTab === 'tags'"
          :tabindex="activeTab === 'tags' ? 0 : -1"
          @click="activeTab = 'tags'"
        >
          {{ tr('标签管理', 'Tags') }}
          <span v-if="tags.length" class="gbt-cnt">{{ tags.length }}</span>
        </button>
        <button
          :id="tabId('patches')"
          type="button"
          role="tab"
          class="gbt-tab"
          data-testid="tab-git-patches"
          :aria-selected="activeTab === 'patches'"
          :tabindex="activeTab === 'patches' ? 0 : -1"
          @click="activeTab = 'patches'"
        >
          {{ tr('补丁序列', 'Format-Patch & AM') }}
        </button>
      </div>

      <!-- Body -->
      <div class="modal-body gbt-body">
        <div v-if="!hasRepo" class="gbt-empty">
          {{ tr('请先在主界面打开一个本地 Git 仓库后再使用二分排错、标签管理或补丁序列功能。', 'Please open a local Git repository first to use Bisect, Tags, or Patch Series.') }}
        </div>

        <template v-else>
          <!-- TAB 1: BISECT -->
          <div
            v-show="activeTab === 'bisect'"
            role="tabpanel"
            class="gbt-panel"
            :aria-labelledby="tabId('bisect')"
            data-testid="panel-git-bisect"
          >
            <!-- Status Overview Card -->
            <div class="gbt-section-card">
              <div class="gbt-sec-head">
                <div class="gbt-status-pills">
                  <span
                    class="stat-pill"
                    data-testid="git-bisect-status-pill"
                    :class="bisectStatus?.active ? 'amber' : 'green'"
                  >
                    {{
                      bisectStatus?.active
                        ? tr('二分排错进行中', 'Bisect Active')
                        : tr('未启动二分排错', 'Bisect Idle')
                    }}
                  </span>
                  <span
                    v-if="bisectStatus?.remainingSteps != null"
                    class="stat-pill blue mono"
                    data-testid="git-bisect-remaining-steps"
                  >
                    {{ tr('预计剩余步数', 'Remaining Steps') }}: {{ bisectStatus.remainingSteps }}
                  </span>
                  <span v-if="bisectStatus?.badRef" class="stat-pill red mono">
                    Bad: {{ bisectStatus.badRef.slice(0, 12) }}
                  </span>
                  <span
                    v-for="gr in (bisectStatus?.goodRefs ?? []).slice(0, 4)"
                    :key="gr"
                    class="stat-pill green mono"
                  >
                    Good: {{ gr.slice(0, 12) }}
                  </span>
                </div>
                <button
                  type="button"
                  class="btn xs"
                  :disabled="bisectLoading || bisectBusy"
                  @click="refreshBisectStatus"
                >
                  <Icon name="refresh" :size="11" />
                  {{ bisectLoading ? tr('查询中…', 'Loading…') : tr('刷新状态', 'Refresh') }}
                </button>
              </div>

              <!-- Current Checked-out Commit -->
              <div v-if="bisectStatus?.currentHash" class="gbt-current-commit">
                <span class="gbt-lbl">{{ tr('当前检测提交', 'Current Commit') }}:</span>
                <button
                  type="button"
                  class="gbt-hash-btn mono"
                  :title="tr('点击复制完整哈希', 'Click to copy full hash')"
                  @click="copyTextItem(tr('提交哈希', 'Commit Hash'), bisectStatus.currentHash!)"
                >
                  {{ bisectStatus.currentHash.slice(0, 10) }}
                </button>
                <span class="gbt-commit-subj" :title="bisectStatus.currentSubject || ''">
                  {{ bisectStatus.currentSubject || '—' }}
                </span>
              </div>

              <!-- Culprit Highlight Banner -->
              <div
                v-if="bisectStatus?.culpritHash"
                class="gbt-culprit-banner"
                data-testid="git-bisect-culprit-banner"
              >
                <div class="gbt-culprit-head">
                  <strong>⚠ {{ tr('已定位首个引入异常的提交 (Culprit)', 'First Bad Commit Located (Culprit)') }}</strong>
                  <button
                    type="button"
                    class="btn xs"
                    @click="copyTextItem(tr('异常提交哈希', 'Culprit Hash'), bisectStatus.culpritHash!)"
                  >
                    <Icon name="copy" :size="11" />
                    <span class="mono">{{ bisectStatus.culpritHash.slice(0, 12) }}</span>
                  </button>
                </div>
                <div class="gbt-culprit-desc mono">{{ bisectStatus.culpritHash }}</div>
              </div>
            </div>

            <!-- Start Bisect Form -->
            <div class="gbt-section-card">
              <div class="gbt-sec-head">
                <strong>{{ tr('启动新的二分排错会话', 'Start Bisect Session') }}</strong>
                <span class="gbt-hint">{{ tr('指定一个已知异常的 Bad 引用与已知正常的 Good 引用', 'Specify a known Bad ref and a known Good ref') }}</span>
              </div>
              <div class="gbt-form-row">
                <label class="gbt-field">
                  <span class="gbt-lbl">{{ tr('异常提交 (Bad Ref)', 'Bad Ref') }}</span>
                  <input
                    v-model="bisectBadRef"
                    class="input mono"
                    data-testid="input-git-bisect-bad"
                    placeholder="HEAD"
                    :disabled="bisectBusy"
                  />
                </label>
                <label class="gbt-field">
                  <span class="gbt-lbl">{{ tr('正常提交 (Good Ref)', 'Good Ref') }}</span>
                  <input
                    v-model="bisectGoodRef"
                    class="input mono"
                    data-testid="input-git-bisect-good"
                    placeholder="HEAD~10 / v1.0.0"
                    :disabled="bisectBusy"
                    @keydown.enter="handleStartBisect"
                  />
                </label>
                <button
                  type="button"
                  class="btn sm primary gbt-align-end"
                  data-testid="btn-git-bisect-start"
                  :disabled="bisectBusy || !bisectBadRef.trim() || !bisectGoodRef.trim()"
                  @click="handleStartBisect"
                >
                  <Icon name="play" :size="11" />
                  {{ bisectBusy ? tr('执行中…', 'Running…') : tr('开始二分', 'Start Bisect') }}
                </button>
              </div>
            </div>

            <!-- Mark Current Commit Controls -->
            <div class="gbt-section-card">
              <div class="gbt-sec-head">
                <strong>{{ tr('判定当前提交状态', 'Mark Current Revision') }}</strong>
                <span class="gbt-hint">{{ tr('验证当前工作区后点击 Good / Bad / Skip，完成后可 Reset 恢复原分支', 'Verify the checked-out commit then mark Good / Bad / Skip, or Reset to exit') }}</span>
              </div>
              <div class="gbt-bisect-actions">
                <button
                  type="button"
                  class="btn sm gbt-btn-good"
                  data-testid="btn-git-bisect-good"
                  :disabled="bisectBusy || !bisectStatus?.active"
                  @click="handleMarkBisect('good')"
                >
                  <Icon name="check" :size="12" />
                  {{ tr('正常 (Good)', 'Good') }}
                </button>
                <button
                  type="button"
                  class="btn sm gbt-btn-bad"
                  data-testid="btn-git-bisect-bad"
                  :disabled="bisectBusy || !bisectStatus?.active"
                  @click="handleMarkBisect('bad')"
                >
                  <Icon name="close" :size="12" />
                  {{ tr('异常 (Bad)', 'Bad') }}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  data-testid="btn-git-bisect-skip"
                  :disabled="bisectBusy || !bisectStatus?.active"
                  @click="handleMarkBisect('skip')"
                >
                  {{ tr('跳过 (Skip)', 'Skip') }}
                </button>
                <div style="flex: 1" />
                <button
                  type="button"
                  class="btn sm danger"
                  data-testid="btn-git-bisect-reset"
                  :disabled="bisectBusy || !bisectStatus?.active"
                  @click="handleResetBisect"
                >
                  {{ tr('重置退出 (Reset)', 'Reset') }}
                </button>
              </div>
            </div>

            <div v-if="bisectError" class="gbt-alert error">{{ bisectError }}</div>

            <div v-if="bisectLastResult" class="gbt-result-box" :class="bisectLastResult.ok ? 'ok' : 'error'">
              <strong>{{ bisectLastResult.summary }}</strong>
              <pre v-if="bisectLastResult.stdout || bisectLastResult.stderr" class="gbt-pre mono">{{
                (bisectLastResult.stdout || bisectLastResult.stderr).trim()
              }}</pre>
            </div>

            <div v-if="bisectStatus?.logSummary" class="gbt-result-box">
              <div class="gbt-sec-head">
                <strong>{{ tr('二分过程输出', 'Bisect Output') }}</strong>
              </div>
              <pre class="gbt-pre mono">{{ bisectStatus.logSummary.trim() }}</pre>
            </div>
          </div>

          <!-- TAB 2: TAGS -->
          <div
            v-show="activeTab === 'tags'"
            role="tabpanel"
            class="gbt-panel"
            :aria-labelledby="tabId('tags')"
            data-testid="panel-git-tags"
          >
            <!-- Create Tag Form -->
            <div class="gbt-section-card">
              <div class="gbt-sec-head">
                <strong>{{ tr('创建新标签', 'Create Tag') }}</strong>
                <span class="gbt-hint">{{ tr('填写附注说明创建附注标签，留空则创建轻量标签', 'Add annotation message for an annotated tag, or leave blank for lightweight') }}</span>
              </div>
              <div class="gbt-form-row">
                <label class="gbt-field" style="flex: 1 1 140px">
                  <span class="gbt-lbl">{{ tr('标签名称', 'Tag Name') }}</span>
                  <input
                    v-model="newTagName"
                    class="input mono"
                    data-testid="input-git-tag-name"
                    placeholder="v1.0.0"
                    :disabled="tagCreateBusy"
                  />
                </label>
                <label class="gbt-field" style="flex: 1 1 130px">
                  <span class="gbt-lbl">{{ tr('目标提交 (可选)', 'Target Ref (optional)') }}</span>
                  <input
                    v-model="newTagTarget"
                    class="input mono"
                    data-testid="input-git-tag-target"
                    placeholder="HEAD"
                    :disabled="tagCreateBusy"
                  />
                </label>
                <label class="gbt-field" style="flex: 2 1 200px">
                  <span class="gbt-lbl">{{ tr('附注说明 (可选)', 'Annotation Message (optional)') }}</span>
                  <input
                    v-model="newTagMessage"
                    class="input"
                    data-testid="input-git-tag-message"
                    :placeholder="tr('发布说明或里程碑备注...', 'Release notes or annotation...')"
                    :disabled="tagCreateBusy"
                    @keydown.enter="handleCreateTag"
                  />
                </label>
                <button
                  type="button"
                  class="btn sm primary gbt-align-end"
                  data-testid="btn-git-tag-create"
                  :disabled="tagCreateBusy || !newTagName.trim()"
                  @click="handleCreateTag"
                >
                  <Icon name="plus" :size="12" />
                  {{ tagCreateBusy ? tr('创建中…', 'Creating…') : tr('创建标签', 'Create Tag') }}
                </button>
              </div>
            </div>

            <!-- Tags Filter & Remote Bar -->
            <div class="gbt-toolbar-row">
              <input
                v-model="tagFilter"
                type="search"
                class="input"
                style="flex: 1; min-width: 160px"
                :placeholder="tr('搜索标签名、提交哈希或说明…', 'Filter tags by name, hash, or message…')"
              />
              <label class="gbt-inline-lbl">
                <span>{{ tr('推送目标远程', 'Push Remote') }}:</span>
                <input
                  v-model="tagPushRemote"
                  class="input mono"
                  style="width: 110px"
                  data-testid="input-git-tag-remote"
                  :list="`${uid}-remotes`"
                  placeholder="origin"
                />
                <datalist :id="`${uid}-remotes`">
                  <option v-for="rem in availableRemotes" :key="rem" :value="rem" />
                </datalist>
              </label>
              <button
                type="button"
                class="btn sm"
                :disabled="tagsLoading"
                @click="loadTags"
              >
                <Icon name="refresh" :size="12" />
                {{ tagsLoading ? tr('加载中…', 'Loading…') : tr('刷新', 'Refresh') }}
              </button>
            </div>

            <div v-if="tagsError" class="gbt-alert error">{{ tagsError }}</div>

            <div v-if="tagsLoading && tags.length === 0" class="gbt-empty">
              {{ tr('正在加载仓库标签列表…', 'Loading repository tags…') }}
            </div>
            <div v-else-if="filteredTags.length === 0" class="gbt-empty">
              {{ tr('当前仓库没有匹配的标签记录', 'No matching tags found in this repository') }}
            </div>
            <div v-else class="gbt-table-wrap">
              <table class="gbt-table" data-testid="git-tags-table">
                <thead>
                  <tr>
                    <th scope="col" style="width: 160px">{{ tr('标签名', 'Tag') }}</th>
                    <th scope="col" style="width: 96px">{{ tr('提交', 'Commit') }}</th>
                    <th scope="col" style="width: 94px">{{ tr('类型', 'Type') }}</th>
                    <th scope="col" style="width: 112px">{{ tr('日期', 'Date') }}</th>
                    <th scope="col">{{ tr('说明', 'Message') }}</th>
                    <th scope="col" style="width: 136px">{{ tr('操作', 'Actions') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="tag in filteredTags" :key="tag.name">
                    <td class="mono gbt-tag-name" :title="tag.name">{{ tag.name }}</td>
                    <td>
                      <button
                        type="button"
                        class="gbt-hash-btn mono"
                        :title="tr('点击复制完整提交哈希', 'Click to copy full commit hash')"
                        @click="copyTextItem(tag.name, tag.hash)"
                      >
                        {{ tag.hash.slice(0, 8) }}
                      </button>
                    </td>
                    <td>
                      <span
                        class="stat-pill"
                        :class="tag.isAnnotated ? 'blue' : ''"
                      >
                        {{ tag.isAnnotated ? tr('附注', 'Annotated') : tr('轻量', 'Lightweight') }}
                      </span>
                    </td>
                    <td class="mono gbt-date-cell">{{ tag.date || '—' }}</td>
                    <td class="gbt-ellipsis-cell" :title="tag.message">{{ tag.message || '—' }}</td>
                    <td>
                      <div class="gbt-row-actions">
                        <button
                          type="button"
                          class="btn xs"
                          data-testid="btn-git-tag-push"
                          :disabled="tagActionBusyName !== null"
                          :title="tr('推送该标签至远程仓库', 'Push tag to remote')"
                          @click="handlePushTag(tag)"
                        >
                          {{ tr('推送', 'Push') }}
                        </button>
                        <button
                          type="button"
                          class="btn xs danger"
                          data-testid="btn-git-tag-delete"
                          :disabled="tagActionBusyName !== null"
                          :title="tr('删除该本地标签', 'Delete local tag')"
                          @click="handleDeleteTag(tag)"
                        >
                          {{ tr('删除', 'Delete') }}
                        </button>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>

          <!-- TAB 3: FORMAT-PATCH & AM -->
          <div
            v-show="activeTab === 'patches'"
            role="tabpanel"
            class="gbt-panel"
            :aria-labelledby="tabId('patches')"
            data-testid="panel-git-patches"
          >
            <!-- Section 1: git format-patch -->
            <div class="gbt-section-card">
              <div class="gbt-sec-head">
                <strong>1. {{ tr('导出提交范围补丁序列 (format-patch)', 'Export Commit Range Patch Series (format-patch)') }}</strong>
                <span class="stat-pill blue mono">format-patch</span>
              </div>
              <div class="gbt-desc">
                {{ tr('按提交范围（如 HEAD~3..HEAD 或 main..feature）为每个提交生成独立的编号 .patch 邮件补丁文件。', 'Export each commit in a revision range (e.g. HEAD~3..HEAD or main..feature) as numbered .patch mailbox files.') }}
              </div>
              <div class="gbt-form-row">
                <label class="gbt-field" style="flex: 0 1 200px">
                  <span class="gbt-lbl">{{ tr('提交范围', 'Commit Range') }}</span>
                  <input
                    v-model="formatPatchRange"
                    class="input mono"
                    data-testid="input-git-format-patch-range"
                    placeholder="HEAD~3..HEAD"
                    :disabled="formatPatchBusy"
                  />
                </label>
                <label class="gbt-field" style="flex: 1 1 260px">
                  <span class="gbt-lbl">{{ tr('输出目录', 'Output Folder') }}</span>
                  <div class="gbt-input-group">
                    <input
                      v-model="formatPatchOutDir"
                      class="input mono"
                      style="flex: 1"
                      data-testid="input-git-format-patch-dir"
                      :placeholder="tr('选择导出目录…', 'Choose output directory…')"
                      :disabled="formatPatchBusy"
                    />
                    <button
                      type="button"
                      class="btn sm"
                      data-testid="btn-git-format-patch-browse"
                      :disabled="formatPatchBusy"
                      @click="browseFormatPatchDir"
                    >
                      <Icon name="folder" :size="12" />
                      {{ t('browse') }}
                    </button>
                  </div>
                </label>
                <button
                  type="button"
                  class="btn sm primary gbt-align-end"
                  data-testid="btn-git-format-patch-run"
                  :disabled="formatPatchBusy || !formatPatchRange.trim()"
                  @click="handleRunFormatPatch"
                >
                  <Icon name="export" :size="12" />
                  {{ formatPatchBusy ? tr('导出中…', 'Exporting…') : tr('导出补丁', 'Export Patches') }}
                </button>
              </div>

              <div v-if="formatPatchError" class="gbt-alert error">{{ formatPatchError }}</div>

              <div
                v-if="generatedPatchFiles.length > 0"
                class="gbt-patch-file-list"
                data-testid="git-format-patch-files"
              >
                <div class="gbt-sec-head">
                  <span class="stat-pill green">
                    {{ tr('已生成补丁文件', 'Generated Patches') }}: {{ generatedPatchFiles.length }}
                  </span>
                </div>
                <div
                  v-for="pFile in generatedPatchFiles"
                  :key="pFile"
                  class="gbt-patch-file-row"
                >
                  <span class="mono gbt-patch-path" :title="pFile">{{ pFile }}</span>
                  <button
                    type="button"
                    class="btn xs ghost"
                    :title="tr('复制文件路径', 'Copy file path')"
                    @click="copyTextItem(tr('补丁路径', 'Patch Path'), pFile)"
                  >
                    <Icon name="copy" :size="11" />
                  </button>
                  <button
                    type="button"
                    class="btn xs"
                    @click="amPatchPath = pFile"
                  >
                    {{ tr('填入 AM', 'Use in AM') }}
                  </button>
                </div>
              </div>
            </div>

            <!-- Section 2: git am -->
            <div class="gbt-section-card">
              <div class="gbt-sec-head">
                <strong>2. {{ tr('应用邮件补丁文件 (git am)', 'Apply Mailbox Patch (git am)') }}</strong>
                <span class="stat-pill purple mono">git am</span>
              </div>
              <div class="gbt-desc">
                {{ tr('将 .patch / .mbox 文件连同原作者信息与提交说明直接应用为本地提交；若发生冲突可一键中止恢复。', 'Apply a .patch / .mbox file preserving author metadata and commit message, or abort an in-progress am session.') }}
              </div>
              <div class="gbt-form-row">
                <div class="gbt-input-group" style="flex: 1">
                  <input
                    v-model="amPatchPath"
                    class="input mono"
                    style="flex: 1"
                    data-testid="input-git-am-path"
                    :placeholder="tr('选择 .patch 或 .mbox 文件路径…', 'Select .patch or .mbox file path…')"
                    :disabled="amBusy"
                  />
                  <button
                    type="button"
                    class="btn sm"
                    data-testid="btn-git-am-browse"
                    :disabled="amBusy"
                    @click="browseAmPatchFile"
                  >
                    <Icon name="file" :size="12" />
                    {{ t('browse') }}
                  </button>
                </div>
                <button
                  type="button"
                  class="btn sm primary"
                  data-testid="btn-git-am-apply"
                  :disabled="amBusy || !amPatchPath.trim()"
                  @click="handleRunAmPatch"
                >
                  <Icon name="check" :size="12" />
                  {{ amBusy ? tr('应用中…', 'Applying…') : tr('应用补丁', 'Apply Patch') }}
                </button>
                <button
                  type="button"
                  class="btn sm danger"
                  data-testid="btn-git-am-abort"
                  :disabled="amBusy"
                  @click="handleRunAmAbort"
                >
                  <Icon name="close" :size="12" />
                  {{ tr('中止 AM', 'Abort AM') }}
                </button>
              </div>

              <div v-if="amError" class="gbt-alert error">{{ amError }}</div>

              <div
                v-if="amResult"
                class="gbt-result-box"
                :class="amResult.ok && !amResult.hasConflicts ? 'ok' : 'error'"
              >
                <div class="gbt-sec-head">
                  <strong>{{ amResult.summary }}</strong>
                  <span v-if="amResult.hasConflicts" class="stat-pill red">
                    {{ tr('存在补丁冲突', 'Conflicts Detected') }}
                  </span>
                </div>
                <pre v-if="amResult.stdout || amResult.stderr" class="gbt-pre mono">{{
                  (amResult.stdout || amResult.stderr).trim()
                }}</pre>
              </div>
            </div>
          </div>
        </template>
      </div>

      <!-- Footer -->
      <div class="modal-footer">
        <span v-if="hasRepo" class="gbt-foot-repo mono" :title="repoPath">{{ repoPath }}</span>
        <div style="flex: 1" />
        <button type="button" class="btn primary" @click="emit('close')">
          {{ t('close') }}
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.gbt-card {
  width: min(900px, 94vw);
  max-width: 900px;
  max-height: 84vh;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.gbt-header {
  flex-shrink: 0;
}
.gbt-head-title {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex-wrap: wrap;
}
.gbt-tablist {
  display: flex;
  align-items: stretch;
  gap: 2px;
  padding: 0 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  overflow-x: auto;
  flex-shrink: 0;
}
.gbt-tab {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 34px;
  padding: 0 14px;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 12px;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
}
.gbt-tab:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
}
.gbt-tab[aria-selected='true'] {
  color: var(--accent-text);
}
.gbt-tab[aria-selected='true']::after {
  content: '';
  position: absolute;
  inset: auto 6px 0 6px;
  border-block-end: 2.5px solid var(--accent);
}
.gbt-cnt {
  padding: 0 5px;
  border-radius: 8px;
  font-size: 10.5px;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.gbt-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--diff-amber);
}
.gbt-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 14px 16px;
}
.gbt-panel {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.gbt-empty {
  padding: 28px 16px;
  text-align: center;
  font-size: 12.2px;
  color: var(--text-secondary);
  background: var(--bg-surface);
  border: 1px dashed var(--border);
  border-radius: 8px;
}
.gbt-section-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.gbt-sec-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12.2px;
}
.gbt-status-pills {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.gbt-hint {
  font-size: 11.2px;
  color: var(--text-muted);
}
.gbt-desc {
  font-size: 11.8px;
  color: var(--text-secondary);
  line-height: 1.5;
}
.gbt-current-commit {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 9px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  font-size: 12px;
  flex-wrap: wrap;
}
.gbt-commit-subj {
  flex: 1;
  min-width: 140px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-primary);
}
.gbt-culprit-banner {
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding: 9px 11px;
  border-radius: 7px;
  background: var(--diff-red-bg);
  border: 1px solid var(--diff-red);
  color: var(--diff-red);
}
.gbt-culprit-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12.2px;
}
.gbt-culprit-desc {
  font-size: 11.4px;
  color: var(--text-primary);
  word-break: break-all;
}
.gbt-form-row {
  display: flex;
  align-items: flex-end;
  gap: 8px;
  flex-wrap: wrap;
}
.gbt-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  flex: 1 1 180px;
  min-width: 140px;
}
.gbt-lbl {
  font-size: 11.4px;
  color: var(--text-secondary);
  font-weight: 500;
}
.gbt-align-end {
  flex-shrink: 0;
}
.gbt-input-group {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
}
.gbt-bisect-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.gbt-btn-good {
  color: var(--diff-green);
  border-color: var(--diff-green);
  background: var(--diff-green-bg);
}
.gbt-btn-good:hover:not(:disabled) {
  background: var(--diff-green);
  color: #ffffff;
}
.gbt-btn-bad {
  color: var(--diff-red);
  border-color: var(--diff-red);
  background: var(--diff-red-bg);
}
.gbt-btn-bad:hover:not(:disabled) {
  background: var(--diff-red);
  color: #ffffff;
}
.gbt-toolbar-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.gbt-inline-lbl {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 11.8px;
  color: var(--text-secondary);
  white-space: nowrap;
}
.gbt-table-wrap {
  max-height: 320px;
  overflow: auto;
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-panel);
}
.gbt-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.6px;
}
.gbt-table th,
.gbt-table td {
  padding: 6px 8px;
  border-bottom: 1px solid var(--border-subtle);
  text-align: left;
  vertical-align: middle;
}
.gbt-table thead th {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  border-bottom: 1px solid var(--border);
}
.gbt-tag-name {
  font-weight: 600;
  color: var(--text-primary);
  max-width: 180px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.gbt-hash-btn {
  border: none;
  background: var(--bg-elevated);
  color: var(--accent-text);
  border-radius: 4px;
  padding: 1px 6px;
  font-size: 11px;
  cursor: pointer;
}
.gbt-hash-btn:hover {
  filter: brightness(1.08);
}
.gbt-date-cell {
  color: var(--text-muted);
  white-space: nowrap;
}
.gbt-ellipsis-cell {
  max-width: 240px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.gbt-row-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}
.gbt-patch-file-list {
  display: flex;
  flex-direction: column;
  gap: 5px;
  max-height: 180px;
  overflow-y: auto;
  padding: 7px 8px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
}
.gbt-patch-file-row {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.4px;
}
.gbt-patch-path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-primary);
}
.gbt-alert {
  padding: 8px 10px;
  border-radius: 6px;
  font-size: 11.8px;
  word-break: break-word;
}
.gbt-alert.error {
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border: 1px solid color-mix(in srgb, var(--diff-red) 40%, transparent);
}
.gbt-result-box {
  padding: 8px 10px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 12px;
}
.gbt-result-box.ok {
  border-color: color-mix(in srgb, var(--diff-green) 45%, transparent);
  background: color-mix(in srgb, var(--diff-green-bg) 45%, var(--bg-surface));
}
.gbt-result-box.error {
  border-color: color-mix(in srgb, var(--diff-red) 45%, transparent);
  background: color-mix(in srgb, var(--diff-red-bg) 45%, var(--bg-surface));
}
.gbt-pre {
  margin: 0;
  padding: 8px 10px;
  border-radius: 5px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  font-size: 11.2px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 160px;
  overflow: auto;
}
.gbt-foot-repo {
  font-size: 11.2px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 68%;
}
.mono {
  font-family: var(--font-mono);
}
</style>

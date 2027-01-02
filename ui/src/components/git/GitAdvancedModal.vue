<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import {
  fetchPrDiffPatch,
  gitAbortRebase,
  gitCommitAmend,
  gitContinueRebase,
  gitListReflog,
  gitListWorktrees,
  gitRebaseTodoPreview,
  gitRunInteractiveRebase,
  pickFile,
  pickFolder,
  saveExportReport,
  svnBlame,
  svnDiff,
  svnLog,
  writeClipboardText,
} from '../../api/ipc';
import type {
  GitActionResult,
  GitRebaseStep,
  GitReflogEntry,
  GitWorktreeEntry,
  PrDiffPatchResult,
  SvnBlameLine,
  SvnLogEntry,
} from '../../api/types';
import { parseGitUnifiedDiff, type ParsedGitFileDiff } from '../../composables/useGitDiffHelpers';
import { formatBytes } from '../../utils/format';

type AdvTab = 'amend' | 'rebase' | 'reflog' | 'worktrees' | 'prSvn';
type SvnViewMode = 'log' | 'diff' | 'blame';

const props = defineProps<{
  repoPath: string;
  currentBranch?: string;
  latestCommitSubject?: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'repo-mutated'): void;
  (e: 'diff-refs', leftRef: string, rightRef: string): void;
  (e: 'switch-worktree', path: string): void;
  (e: 'open-patch', patchText: string, title: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const uid = useId();
const TAB_ORDER: readonly AdvTab[] = ['amend', 'rebase', 'reflog', 'worktrees', 'prSvn'];
const activeTab = ref<AdvTab>(props.repoPath.trim() ? 'amend' : 'prSvn');

const hasRepo = computed(() => Boolean(props.repoPath.trim()));

function tabId(tab: AdvTab): string {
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

onMounted(() => {
  window.addEventListener('keydown', onGlobalKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onGlobalKeydown);
});

function normalizePathForCompare(p: string): string {
  return p.trim().replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

// ---------------------------------------------------------------------------
// Tab 1: Commit Amend
// ---------------------------------------------------------------------------
const amendMessage = ref(props.latestCommitSubject || '');
const amendNoEdit = ref(false);
const amendBusy = ref(false);
const amendResult = shallowRef<GitActionResult | null>(null);
const amendError = ref<string | null>(null);

watch(
  () => props.latestCommitSubject,
  (subj) => {
    if (!amendMessage.value.trim() && subj) {
      amendMessage.value = subj;
    }
  },
);

async function runCommitAmend() {
  const root = props.repoPath.trim();
  if (!root || amendBusy.value) return;
  if (!amendNoEdit.value && !amendMessage.value.trim()) {
    amendError.value = tr('请输入新的提交信息，或勾选 --no-edit 保留原提交信息', 'Enter a commit message or enable --no-edit');
    return;
  }
  amendBusy.value = true;
  amendError.value = null;
  amendResult.value = null;
  try {
    const res = await gitCommitAmend(
      root,
      amendNoEdit.value ? null : amendMessage.value.trim(),
      amendNoEdit.value,
    );
    amendResult.value = res;
    emit(
      'notify',
      res.summary || tr('已完成最近一次提交的 Amend 修正', 'Amended latest commit'),
      res.ok ? 'success' : 'error',
    );
    if (res.ok) {
      emit('repo-mutated');
    }
  } catch (err) {
    amendError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    amendBusy.value = false;
  }
}

// ---------------------------------------------------------------------------
// Tab 2: Interactive Rebase
// ---------------------------------------------------------------------------
const rebaseOntoRef = ref('HEAD~5');
const rebaseSteps = ref<GitRebaseStep[]>([]);
const rebaseLoading = ref(false);
const rebaseRunning = ref(false);
const rebaseError = ref<string | null>(null);
const rebaseResult = shallowRef<GitActionResult | null>(null);

const REBASE_ACTIONS: readonly string[] = ['pick', 'reword', 'squash', 'fixup', 'drop'];

async function loadRebasePlan() {
  const root = props.repoPath.trim();
  const onto = rebaseOntoRef.value.trim();
  if (!root || !onto || rebaseLoading.value) return;
  rebaseLoading.value = true;
  rebaseError.value = null;
  rebaseResult.value = null;
  try {
    const plan = await gitRebaseTodoPreview(root, onto);
    rebaseSteps.value = plan.map((s) => ({ ...s }));
    if (plan.length === 0) {
      rebaseError.value = tr('指定基准与 HEAD 之间没有可重排的提交记录', 'No commits found between base ref and HEAD');
    }
  } catch (err) {
    rebaseError.value = String(err);
    rebaseSteps.value = [];
  } finally {
    rebaseLoading.value = false;
  }
}

function moveRebaseStep(idx: number, delta: -1 | 1) {
  const target = idx + delta;
  if (target < 0 || target >= rebaseSteps.value.length) return;
  const next = [...rebaseSteps.value];
  const [item] = next.splice(idx, 1);
  next.splice(target, 0, item);
  rebaseSteps.value = next;
}

async function executeInteractiveRebase() {
  const root = props.repoPath.trim();
  const onto = rebaseOntoRef.value.trim();
  if (!root || !onto || rebaseSteps.value.length === 0 || rebaseRunning.value) return;
  rebaseRunning.value = true;
  rebaseError.value = null;
  rebaseResult.value = null;
  try {
    const res = await gitRunInteractiveRebase(root, onto, rebaseSteps.value);
    rebaseResult.value = res;
    if (res.hasConflicts) {
      emit(
        'notify',
        tr('交互式变基遇到冲突：请先解决冲突，再点击「继续」或「中止」', 'Interactive rebase hit conflicts: resolve conflicts, then click Continue or Abort'),
        'error',
      );
    } else {
      emit(
        'notify',
        res.summary || tr('交互式变基已执行完成', 'Interactive rebase finished'),
        res.ok ? 'success' : 'error',
      );
    }
    emit('repo-mutated');
  } catch (err) {
    rebaseError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    rebaseRunning.value = false;
  }
}

async function handleRebaseContinue() {
  const root = props.repoPath.trim();
  if (!root || rebaseRunning.value) return;
  rebaseRunning.value = true;
  rebaseError.value = null;
  try {
    const res = await gitContinueRebase(root);
    rebaseResult.value = res;
    emit(
      'notify',
      res.summary || tr('已继续变基流程', 'Continued rebase'),
      res.ok && !res.hasConflicts ? 'success' : 'error',
    );
    emit('repo-mutated');
  } catch (err) {
    rebaseError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    rebaseRunning.value = false;
  }
}

async function handleRebaseAbort() {
  const root = props.repoPath.trim();
  if (!root || rebaseRunning.value) return;
  rebaseRunning.value = true;
  rebaseError.value = null;
  try {
    const res = await gitAbortRebase(root);
    rebaseResult.value = res;
    emit(
      'notify',
      res.summary || tr('已中止当前变基并恢复仓库状态', 'Aborted rebase and restored repository state'),
      res.ok ? 'success' : 'error',
    );
    emit('repo-mutated');
  } catch (err) {
    rebaseError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    rebaseRunning.value = false;
  }
}

// ---------------------------------------------------------------------------
// Tab 3: Reflog
// ---------------------------------------------------------------------------
const reflogEntries = shallowRef<GitReflogEntry[]>([]);
const reflogLoading = ref(false);
const reflogError = ref<string | null>(null);
const reflogFilter = ref('');
const reflogLoadedOnce = ref(false);

const filteredReflog = computed(() => {
  const q = reflogFilter.value.trim().toLowerCase();
  if (!q) return reflogEntries.value;
  return reflogEntries.value.filter(
    (e) =>
      e.selector.toLowerCase().includes(q) ||
      e.shortHash.toLowerCase().includes(q) ||
      e.action.toLowerCase().includes(q) ||
      e.message.toLowerCase().includes(q),
  );
});

async function loadReflog() {
  const root = props.repoPath.trim();
  if (!root || reflogLoading.value) return;
  reflogLoading.value = true;
  reflogError.value = null;
  try {
    reflogEntries.value = await gitListReflog(root, 60);
    reflogLoadedOnce.value = true;
  } catch (err) {
    reflogError.value = String(err);
    reflogEntries.value = [];
  } finally {
    reflogLoading.value = false;
  }
}

function diffReflogVsHead(entry: GitReflogEntry) {
  emit('diff-refs', entry.shortHash || entry.hash || entry.selector, 'HEAD');
}

async function copyShortHash(hash: string) {
  try {
    await writeClipboardText(hash);
    emit('notify', tr('已复制提交哈希', 'Copied commit hash') + `: ${hash}`, 'info');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// ---------------------------------------------------------------------------
// Tab 4: Worktrees
// ---------------------------------------------------------------------------
const worktrees = shallowRef<GitWorktreeEntry[]>([]);
const worktreesLoading = ref(false);
const worktreesError = ref<string | null>(null);
const worktreesLoadedOnce = ref(false);

async function loadWorktrees() {
  const root = props.repoPath.trim();
  if (!root || worktreesLoading.value) return;
  worktreesLoading.value = true;
  worktreesError.value = null;
  try {
    worktrees.value = await gitListWorktrees(root);
    worktreesLoadedOnce.value = true;
  } catch (err) {
    worktreesError.value = String(err);
    worktrees.value = [];
  } finally {
    worktreesLoading.value = false;
  }
}

function isCurrentWorktree(wt: GitWorktreeEntry): boolean {
  return normalizePathForCompare(wt.path) === normalizePathForCompare(props.repoPath);
}

watch(
  activeTab,
  (tab) => {
    if (tab === 'reflog' && hasRepo.value && !reflogLoadedOnce.value) {
      void loadReflog();
    } else if (tab === 'worktrees' && hasRepo.value && !worktreesLoadedOnce.value) {
      void loadWorktrees();
    }
  },
  { immediate: true },
);

// ---------------------------------------------------------------------------
// Tab 5: Online PR / MR Diff URL & SVN Workbench
// ---------------------------------------------------------------------------
const prUrl = ref('');
const prToken = ref('');
const prLoading = ref(false);
const prError = ref<string | null>(null);
const prResult = shallowRef<PrDiffPatchResult | null>(null);
const prParsedFiles = computed<ParsedGitFileDiff[]>(() =>
  prResult.value?.diffText ? parseGitUnifiedDiff(prResult.value.diffText) : [],
);

async function handleFetchPrDiff() {
  const url = prUrl.value.trim();
  if (!url || prLoading.value) return;
  prLoading.value = true;
  prError.value = null;
  try {
    const res = await fetchPrDiffPatch(url, prToken.value.trim() || null);
    prResult.value = res;
    emit(
      'notify',
      tr('已拉取在线评审补丁', 'Fetched pull request diff patch') +
        `: ${res.target.repository} #${res.target.number} (${res.fileCount} ${tr('个文件', 'files')}, ${formatBytes(res.byteLen)})`,
      'success',
    );
  } catch (err) {
    prError.value = String(err);
    prResult.value = null;
    emit('notify', String(err), 'error');
  } finally {
    prLoading.value = false;
  }
}

function openPrPatchInViewer() {
  if (!prResult.value) return;
  const title = `${tr('在线评审补丁', 'Pull Request Patch')}: ${prResult.value.target.repository} #${prResult.value.target.number}`;
  emit('open-patch', prResult.value.diffText, title);
}

async function exportPrPatchFile() {
  if (!prResult.value?.diffText) return;
  try {
    const num = prResult.value.target.number || 'review';
    const saved = await saveExportReport(`pr-${num}.patch`, prResult.value.diffText, 'Unified Patch', ['patch', 'diff']);
    if (saved) emit('notify', tr('已导出补丁文件', 'Exported patch file') + `: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function copyPrPatchText() {
  if (!prResult.value?.diffText) return;
  try {
    await writeClipboardText(prResult.value.diffText);
    emit('notify', tr('已复制在线评审补丁到剪贴板', 'Copied pull request patch to clipboard'), 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

// SVN Workbench
const svnTarget = ref('');
const svnRevFrom = ref('PREV');
const svnRevTo = ref('HEAD');
const svnActiveView = ref<SvnViewMode>('log');
const svnBusy = ref(false);
const svnError = ref<string | null>(null);
const svnLogEntries = shallowRef<SvnLogEntry[]>([]);
const svnDiffText = ref('');
const svnBlameLines = shallowRef<SvnBlameLine[]>([]);

const svnParsedFiles = computed<ParsedGitFileDiff[]>(() =>
  svnDiffText.value ? parseGitUnifiedDiff(svnDiffText.value) : [],
);

async function browseSvnFolder() {
  try {
    const picked = await pickFolder(tr('选择本地 SVN 工作副本目录', 'Select Local SVN Working Copy Folder'));
    if (picked) svnTarget.value = picked;
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function browseSvnFile() {
  try {
    const picked = await pickFile(tr('选择 SVN 追踪文件', 'Select SVN Tracked File'));
    if (picked) svnTarget.value = picked;
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

async function runSvnLog() {
  const target = svnTarget.value.trim();
  if (!target || svnBusy.value) return;
  svnBusy.value = true;
  svnError.value = null;
  svnActiveView.value = 'log';
  try {
    svnLogEntries.value = await svnLog(target, 50);
  } catch (err) {
    svnError.value = String(err);
    svnLogEntries.value = [];
  } finally {
    svnBusy.value = false;
  }
}

async function runSvnDiff(revFromOverride?: string, revToOverride?: string) {
  const target = svnTarget.value.trim();
  const rf = (revFromOverride ?? svnRevFrom.value).trim();
  const rt = (revToOverride ?? svnRevTo.value).trim();
  if (!target || !rf || !rt || svnBusy.value) return;
  svnRevFrom.value = rf;
  svnRevTo.value = rt;
  svnBusy.value = true;
  svnError.value = null;
  svnActiveView.value = 'diff';
  try {
    svnDiffText.value = await svnDiff(target, rf, rt);
  } catch (err) {
    svnError.value = String(err);
    svnDiffText.value = '';
  } finally {
    svnBusy.value = false;
  }
}

async function runSvnBlame() {
  const target = svnTarget.value.trim();
  if (!target || svnBusy.value) return;
  svnBusy.value = true;
  svnError.value = null;
  svnActiveView.value = 'blame';
  try {
    const rev = svnRevTo.value.trim() || null;
    svnBlameLines.value = await svnBlame(target, rev);
  } catch (err) {
    svnError.value = String(err);
    svnBlameLines.value = [];
  } finally {
    svnBusy.value = false;
  }
}

function openSvnDiffInViewer() {
  if (!svnDiffText.value.trim()) return;
  const title = `SVN Diff (${svnRevFrom.value} → ${svnRevTo.value})`;
  emit('open-patch', svnDiffText.value, title);
}

async function exportSvnDiffPatch() {
  if (!svnDiffText.value.trim()) return;
  try {
    const saved = await saveExportReport('svn-diff.patch', svnDiffText.value, 'Unified Patch', ['patch', 'diff']);
    if (saved) emit('notify', tr('已导出 SVN 补丁文件', 'Exported SVN diff patch') + `: ${saved}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}
</script>

<template>
  <div class="modal-backdrop" data-testid="git-advanced-modal" @mousedown.self="emit('close')">
    <div class="modal-card gam-card" role="dialog" aria-modal="true" :aria-label="tr('Git 进阶工作台', 'Git Advanced Workbench')">
      <!-- Header -->
      <div class="modal-header gam-header">
        <div class="gam-head-title">
          <Icon name="gitBranch" :size="15" />
          <strong>{{ tr('进阶工具 (Amend / Rebase / Reflog / Worktrees / 在线评审与 SVN)', 'Advanced Workbench (Amend / Rebase / Reflog / Worktrees / PR & SVN)') }}</strong>
          <span v-if="currentBranch" class="stat-pill blue mono">{{ currentBranch }}</span>
        </div>
        <button type="button" class="btn ghost sm" :aria-label="t('close')" @click="emit('close')">
          <Icon name="close" :size="13" />
        </button>
      </div>

      <!-- Accessible 5-Tab Bar -->
      <div
        class="gam-tablist"
        role="tablist"
        :aria-label="tr('进阶功能标签页', 'Advanced tool tabs')"
        @keydown="onTabListKeydown"
      >
        <button
          :id="tabId('amend')"
          type="button"
          role="tab"
          class="gam-tab"
          data-testid="tab-git-adv-amend"
          :aria-selected="activeTab === 'amend'"
          :tabindex="activeTab === 'amend' ? 0 : -1"
          @click="activeTab = 'amend'"
        >
          {{ tr('Amend 提交', 'Amend') }}
        </button>
        <button
          :id="tabId('rebase')"
          type="button"
          role="tab"
          class="gam-tab"
          data-testid="tab-git-adv-rebase"
          :aria-selected="activeTab === 'rebase'"
          :tabindex="activeTab === 'rebase' ? 0 : -1"
          @click="activeTab = 'rebase'"
        >
          {{ tr('交互式变基', 'Interactive Rebase') }}
        </button>
        <button
          :id="tabId('reflog')"
          type="button"
          role="tab"
          class="gam-tab"
          data-testid="tab-git-adv-reflog"
          :aria-selected="activeTab === 'reflog'"
          :tabindex="activeTab === 'reflog' ? 0 : -1"
          @click="activeTab = 'reflog'"
        >
          {{ tr('操作日志', 'Reflog') }}
          <span v-if="reflogEntries.length" class="gam-cnt">{{ reflogEntries.length }}</span>
        </button>
        <button
          :id="tabId('worktrees')"
          type="button"
          role="tab"
          class="gam-tab"
          data-testid="tab-git-adv-worktrees"
          :aria-selected="activeTab === 'worktrees'"
          :tabindex="activeTab === 'worktrees' ? 0 : -1"
          @click="activeTab = 'worktrees'"
        >
          {{ tr('工作树', 'Worktrees') }}
          <span v-if="worktrees.length" class="gam-cnt">{{ worktrees.length }}</span>
        </button>
        <button
          :id="tabId('prSvn')"
          type="button"
          role="tab"
          class="gam-tab"
          data-testid="tab-git-adv-pr-svn"
          :aria-selected="activeTab === 'prSvn'"
          :tabindex="activeTab === 'prSvn' ? 0 : -1"
          @click="activeTab = 'prSvn'"
        >
          {{ tr('在线评审与 SVN', 'PR & SVN') }}
        </button>
      </div>

      <!-- Body -->
      <div class="modal-body gam-body">
        <!-- TAB 1: AMEND -->
        <div
          v-show="activeTab === 'amend'"
          role="tabpanel"
          class="gam-panel"
          :aria-labelledby="tabId('amend')"
          data-testid="panel-git-adv-amend"
        >
          <div v-if="!hasRepo" class="gam-empty">
            {{ tr('请先在上方打开一个本地 Git 仓库后再执行 Amend 提交。', 'Please open a local Git repository first to amend the latest commit.') }}
          </div>
          <template v-else>
            <div class="gam-desc">
              {{ tr('将当前已暂存的修改合并到最近一次提交中，或直接修正最近一次提交的说明文案。', 'Fold currently staged changes into the latest commit, or revise the latest commit message.') }}
            </div>
            <label class="gam-check-row">
              <input v-model="amendNoEdit" type="checkbox" data-testid="chk-git-amend-no-edit" />
              <span>{{ tr('保留原提交信息 (--no-edit)', 'Keep existing commit message (--no-edit)') }}</span>
            </label>
            <textarea
              v-model="amendMessage"
              class="input mono gam-textarea"
              rows="5"
              data-testid="input-git-amend-message"
              :disabled="amendNoEdit || amendBusy"
              :placeholder="tr('输入修正后的提交信息...', 'Enter updated commit message...')"
            />
            <div class="gam-action-row">
              <button
                type="button"
                class="btn primary"
                data-testid="btn-git-run-amend"
                :disabled="amendBusy || (!amendNoEdit && !amendMessage.trim())"
                @click="runCommitAmend"
              >
                <Icon name="check" :size="13" />
                {{ amendBusy ? tr('提交中…', 'Amending…') : tr('执行 Amend 提交', 'Amend Last Commit') }}
              </button>
            </div>
            <div v-if="amendError" class="gam-alert error">{{ amendError }}</div>
            <div v-if="amendResult" class="gam-result-box" :class="amendResult.ok ? 'ok' : 'error'">
              <div class="gam-result-head">
                <strong>{{ amendResult.summary }}</strong>
              </div>
              <pre v-if="amendResult.stdout || amendResult.stderr" class="gam-pre mono">{{ (amendResult.stdout || amendResult.stderr).trim() }}</pre>
            </div>
          </template>
        </div>

        <!-- TAB 2: INTERACTIVE REBASE -->
        <div
          v-show="activeTab === 'rebase'"
          role="tabpanel"
          class="gam-panel"
          :aria-labelledby="tabId('rebase')"
          data-testid="panel-git-adv-rebase"
        >
          <div v-if="!hasRepo" class="gam-empty">
            {{ tr('请先打开一个本地 Git 仓库后再使用交互式变基。', 'Please open a local Git repository first to run interactive rebase.') }}
          </div>
          <template v-else>
            <div class="gam-toolbar-row">
              <label class="gam-lbl">{{ tr('基准引用 (ontoRef)', 'Base Ref (ontoRef)') }}:</label>
              <input
                v-model="rebaseOntoRef"
                class="input mono"
                style="width: 180px"
                data-testid="input-git-rebase-onto"
                placeholder="HEAD~5"
                @keydown.enter="loadRebasePlan"
              />
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-git-rebase-load"
                :disabled="rebaseLoading || !rebaseOntoRef.trim()"
                @click="loadRebasePlan"
              >
                <Icon name="refresh" :size="12" />
                {{ rebaseLoading ? tr('加载中…', 'Loading…') : tr('加载计划', 'Load Plan') }}
              </button>
              <div style="flex: 1" />
              <button
                type="button"
                class="btn sm"
                data-testid="btn-git-rebase-continue"
                :disabled="rebaseRunning"
                @click="handleRebaseContinue"
              >
                <Icon name="play" :size="11" />
                {{ tr('继续', 'Continue') }}
              </button>
              <button
                type="button"
                class="btn sm danger"
                data-testid="btn-git-rebase-abort"
                :disabled="rebaseRunning"
                @click="handleRebaseAbort"
              >
                <Icon name="close" :size="11" />
                {{ tr('中止', 'Abort') }}
              </button>
            </div>

            <div v-if="rebaseError" class="gam-alert error">{{ rebaseError }}</div>

            <div v-if="rebaseSteps.length === 0 && !rebaseLoading" class="gam-empty">
              {{ tr('输入目标基准（如 HEAD~5 或主分支名），点击「加载计划」预览并编辑变基步骤。', 'Enter a base ref (e.g. HEAD~5 or main) and click Load Plan to inspect and reorder commits.') }}
            </div>
            <div v-else-if="rebaseSteps.length > 0" class="gam-rebase-list" data-testid="git-rebase-steps-list">
              <div
                v-for="(step, idx) in rebaseSteps"
                :key="`${step.hash}-${idx}`"
                class="gam-rebase-row"
                :class="`act-${step.action}`"
              >
                <span class="mono gam-rb-idx">#{{ idx + 1 }}</span>
                <select
                  v-model="step.action"
                  class="select gam-rb-action mono"
                  data-testid="select-git-rebase-action"
                >
                  <option v-for="act in REBASE_ACTIONS" :key="act" :value="act">{{ act }}</option>
                </select>
                <span class="mono gam-sha-chip">{{ step.hash.slice(0, 8) }}</span>
                <input
                  v-if="step.action === 'reword'"
                  v-model="step.subject"
                  class="input gam-rb-subj-input"
                  :placeholder="tr('输入重写后的提交说明...', 'Updated commit subject...')"
                />
                <span v-else class="gam-rb-subj" :title="step.subject">{{ step.subject }}</span>
                <div class="gam-rb-order">
                  <button
                    type="button"
                    class="btn xs ghost"
                    data-testid="btn-git-rebase-up"
                    :disabled="idx === 0"
                    :title="tr('上移', 'Move Up')"
                    @click="moveRebaseStep(idx, -1)"
                  >
                    <Icon name="arrowUp" :size="11" />
                  </button>
                  <button
                    type="button"
                    class="btn xs ghost"
                    data-testid="btn-git-rebase-down"
                    :disabled="idx === rebaseSteps.length - 1"
                    :title="tr('下移', 'Move Down')"
                    @click="moveRebaseStep(idx, 1)"
                  >
                    <Icon name="arrowDown" :size="11" />
                  </button>
                </div>
              </div>
            </div>

            <div v-if="rebaseSteps.length > 0" class="gam-action-row">
              <button
                type="button"
                class="btn primary"
                data-testid="btn-git-rebase-run"
                :disabled="rebaseRunning"
                @click="executeInteractiveRebase"
              >
                <Icon name="play" :size="12" />
                {{ rebaseRunning ? tr('变基执行中…', 'Rebasing…') : tr('执行交互式变基', 'Run Interactive Rebase') }}
              </button>
            </div>

            <div v-if="rebaseResult" class="gam-result-box" :class="rebaseResult.ok && !rebaseResult.hasConflicts ? 'ok' : 'error'">
              <div class="gam-result-head">
                <strong>{{ rebaseResult.summary }}</strong>
                <span v-if="rebaseResult.hasConflicts" class="stat-pill red">
                  {{ tr('存在变基冲突', 'Conflicts Detected') }}
                </span>
              </div>
              <pre v-if="rebaseResult.stdout || rebaseResult.stderr" class="gam-pre mono">{{ (rebaseResult.stdout || rebaseResult.stderr).trim() }}</pre>
            </div>
          </template>
        </div>

        <!-- TAB 3: REFLOG -->
        <div
          v-show="activeTab === 'reflog'"
          role="tabpanel"
          class="gam-panel"
          :aria-labelledby="tabId('reflog')"
          data-testid="panel-git-adv-reflog"
        >
          <div v-if="!hasRepo" class="gam-empty">
            {{ tr('请先打开一个本地 Git 仓库以查看引用操作日志 (Reflog)。', 'Please open a local Git repository to view Reflog history.') }}
          </div>
          <template v-else>
            <div class="gam-toolbar-row">
              <input
                v-model="reflogFilter"
                type="search"
                class="input mono"
                style="flex: 1"
                :placeholder="tr('搜索 HEAD@{n}、哈希、操作类型或提交说明...', 'Filter by HEAD@{n}, hash, action, or message...')"
              />
              <button type="button" class="btn sm" :disabled="reflogLoading" @click="loadReflog">
                <Icon name="refresh" :size="12" />
                {{ t('refresh') }}
              </button>
            </div>
            <div v-if="reflogLoading" class="gam-empty">{{ tr('正在读取操作日志…', 'Loading reflog entries…') }}</div>
            <div v-else-if="reflogError" class="gam-alert error">{{ reflogError }}</div>
            <div v-else-if="filteredReflog.length === 0" class="gam-empty">
              {{ tr('暂无匹配的操作日志条目', 'No matching reflog entries found') }}
            </div>
            <div v-else class="gam-table-wrap">
              <table class="gam-table">
                <thead>
                  <tr>
                    <th style="width: 96px">{{ tr('引用指针', 'Selector') }}</th>
                    <th style="width: 82px">{{ tr('哈希', 'Hash') }}</th>
                    <th style="width: 112px">{{ tr('操作', 'Action') }}</th>
                    <th>{{ tr('说明', 'Message') }}</th>
                    <th style="width: 112px">{{ tr('时间', 'Date') }}</th>
                    <th style="width: 126px">{{ tr('操作', 'Compare') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="(entry, idx) in filteredReflog" :key="`${entry.selector}-${entry.hash}-${idx}`">
                    <td class="mono gam-sel-cell">{{ entry.selector }}</td>
                    <td>
                      <button
                        type="button"
                        class="gam-hash-btn mono"
                        :title="entry.hash"
                        @click="copyShortHash(entry.shortHash || entry.hash)"
                      >
                        {{ entry.shortHash }}
                      </button>
                    </td>
                    <td><span class="stat-pill blue">{{ entry.action }}</span></td>
                    <td class="gam-ellipsis-cell" :title="entry.message">{{ entry.message }}</td>
                    <td class="mono gam-date-cell">{{ entry.date }}</td>
                    <td>
                      <button
                        type="button"
                        class="btn xs primary"
                        data-testid="btn-git-reflog-diff"
                        @click="diffReflogVsHead(entry)"
                      >
                        {{ tr('与当前对比', 'Diff vs HEAD') }}
                      </button>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </template>
        </div>

        <!-- TAB 4: WORKTREES -->
        <div
          v-show="activeTab === 'worktrees'"
          role="tabpanel"
          class="gam-panel"
          :aria-labelledby="tabId('worktrees')"
          data-testid="panel-git-adv-worktrees"
        >
          <div v-if="!hasRepo" class="gam-empty">
            {{ tr('请先打开一个本地 Git 仓库以查看关联工作树列表。', 'Please open a local Git repository to inspect linked worktrees.') }}
          </div>
          <template v-else>
            <div class="gam-toolbar-row">
              <span class="gam-desc" style="margin: 0">
                {{ tr('查看当前仓库关联的全部 Git 工作树，点击即可一键切换工作区。', 'Inspect all linked worktrees for this repository and switch with one click.') }}
              </span>
              <div style="flex: 1" />
              <button type="button" class="btn sm" :disabled="worktreesLoading" @click="loadWorktrees">
                <Icon name="refresh" :size="12" />
                {{ t('refresh') }}
              </button>
            </div>
            <div v-if="worktreesLoading" class="gam-empty">{{ tr('正在扫描工作树列表…', 'Loading worktrees…') }}</div>
            <div v-else-if="worktreesError" class="gam-alert error">{{ worktreesError }}</div>
            <div v-else-if="worktrees.length === 0" class="gam-empty">
              {{ tr('未检测到可用工作树条目', 'No worktrees found') }}
            </div>
            <div v-else class="gam-wt-list">
              <div
                v-for="wt in worktrees"
                :key="wt.path"
                class="gam-wt-card"
                :class="{ current: isCurrentWorktree(wt) }"
              >
                <div class="gam-wt-info">
                  <div class="gam-wt-path mono" :title="wt.path">{{ wt.path }}</div>
                  <div class="gam-wt-badges">
                    <span v-if="wt.branch" class="stat-pill blue mono">
                      <Icon name="gitBranch" :size="10" /> {{ wt.branch }}
                    </span>
                    <span v-else-if="wt.bare" class="stat-pill mono">bare</span>
                    <span v-if="wt.head" class="stat-pill mono">{{ wt.head.slice(0, 8) }}</span>
                    <span v-if="wt.detached" class="stat-pill purple">{{ tr('游离 HEAD', 'Detached') }}</span>
                    <span v-if="wt.locked" class="stat-pill amber">{{ tr('已锁定', 'Locked') }}</span>
                    <span v-if="isCurrentWorktree(wt)" class="stat-pill green">{{ tr('当前工作树', 'Active') }}</span>
                  </div>
                </div>
                <button
                  type="button"
                  class="btn sm"
                  :class="{ primary: !isCurrentWorktree(wt) }"
                  data-testid="btn-git-switch-worktree"
                  :disabled="isCurrentWorktree(wt)"
                  @click="emit('switch-worktree', wt.path)"
                >
                  {{ isCurrentWorktree(wt) ? tr('当前所在', 'Current') : tr('切换工作树', 'Switch Worktree') }}
                </button>
              </div>
            </div>
          </template>
        </div>

        <!-- TAB 5: ONLINE PR DIFF URL & SVN WORKBENCH -->
        <div
          v-show="activeTab === 'prSvn'"
          role="tabpanel"
          class="gam-panel gam-pr-svn-grid"
          :aria-labelledby="tabId('prSvn')"
          data-testid="panel-git-adv-pr-svn"
        >
          <!-- Section A: Online Pull Request / Merge Request Diff -->
          <section class="gam-section-card">
            <div class="gam-sec-head">
              <strong>{{ tr('在线评审链接拉取 (Pull / Merge Request Diff)', 'Online Pull Request Diff URL') }}</strong>
              <span v-if="prResult" class="stat-pill green mono">
                {{ prResult.target.repository }} #{{ prResult.target.number }} · {{ prResult.fileCount }} {{ tr('文件', 'files') }} · {{ formatBytes(prResult.byteLen) }}
              </span>
            </div>
            <div class="gam-toolbar-row">
              <input
                v-model="prUrl"
                class="input mono"
                style="flex: 2; min-width: 220px"
                data-testid="input-git-pr-url"
                :aria-label="tr('在线评审链接', 'Pull Request URL')"
                :placeholder="tr('粘贴在线评审链接 (Pull / Merge Request URL)...', 'Paste online Pull / Merge Request URL...')"
                @keydown.enter="handleFetchPrDiff"
              />
              <input
                v-model="prToken"
                type="password"
                class="input mono"
                style="flex: 1; min-width: 140px"
                data-testid="input-git-pr-token"
                :placeholder="tr('可选访问令牌 (私有仓库)', 'Optional access token')"
              />
              <button
                type="button"
                class="btn sm primary"
                data-testid="btn-git-fetch-pr"
                :disabled="prLoading || !prUrl.trim()"
                @click="handleFetchPrDiff"
              >
                <Icon name="download" :size="12" />
                {{ prLoading ? tr('拉取中…', 'Fetching…') : tr('拉取评审补丁', 'Fetch PR Diff') }}
              </button>
            </div>

            <div v-if="prError" class="gam-alert error">{{ prError }}</div>

            <div v-if="prResult" class="gam-pr-summary" data-testid="git-pr-summary">
              <div class="gam-toolbar-row">
                <span class="gam-desc" style="margin: 0">
                  {{ tr('已解析变更文件清单：', 'Parsed changed files:') }} {{ prParsedFiles.length }}
                </span>
                <div style="flex: 1" />
                <button
                  type="button"
                  class="btn xs primary"
                  data-testid="btn-git-open-pr-patch"
                  @click="openPrPatchInViewer"
                >
                  <Icon name="textCompare" :size="11" />
                  {{ tr('在查看器中打开补丁', 'Open Patch in Viewer') }}
                </button>
                <button type="button" class="btn xs" @click="copyPrPatchText">
                  <Icon name="copy" :size="11" /> {{ tr('复制', 'Copy') }}
                </button>
                <button type="button" class="btn xs" @click="exportPrPatchFile">
                  <Icon name="export" :size="11" /> .patch
                </button>
              </div>
              <div v-if="prParsedFiles.length > 0" class="gam-file-chips">
                <div v-for="(f, idx) in prParsedFiles.slice(0, 40)" :key="`${f.newPath}-${idx}`" class="gam-file-row mono">
                  <span class="gam-file-path" :title="f.newPath">{{ f.newPath }}</span>
                  <span class="stat-pill green">+{{ f.additions }}</span>
                  <span class="stat-pill red">-{{ f.deletions }}</span>
                  <span class="stat-pill">{{ f.hunks.length }} hunks</span>
                </div>
              </div>
            </div>
          </section>

          <!-- Section B: SVN Workbench (Log / Diff / Blame) -->
          <section class="gam-section-card">
            <div class="gam-sec-head">
              <strong>{{ tr('SVN 版本工作台 (Log / Diff / Blame)', 'SVN Workbench (Log / Diff / Blame)') }}</strong>
              <span v-if="svnBusy" class="stat-pill blue">{{ tr('执行中…', 'Running…') }}</span>
            </div>
            <div class="gam-toolbar-row">
              <input
                v-model="svnTarget"
                class="input mono"
                style="flex: 1; min-width: 200px"
                data-testid="input-svn-target"
                :placeholder="tr('SVN 仓库 URL 或本地工作副本路径 / 文件路径...', 'SVN URL or local working copy path / file...')"
              />
              <button type="button" class="btn sm" :title="tr('选择本地目录', 'Browse folder')" @click="browseSvnFolder">
                <Icon name="folder" :size="12" />
              </button>
              <button type="button" class="btn sm" :title="tr('选择本地文件', 'Browse file')" @click="browseSvnFile">
                <Icon name="file" :size="12" />
              </button>
              <input
                v-model="svnRevFrom"
                class="input mono"
                style="width: 78px"
                data-testid="input-svn-rev-from"
                :title="tr('起始版本号', 'Revision From')"
                placeholder="PREV"
              />
              <span style="color: var(--text-muted)">→</span>
              <input
                v-model="svnRevTo"
                class="input mono"
                style="width: 78px"
                data-testid="input-svn-rev-to"
                :title="tr('目标版本号', 'Revision To')"
                placeholder="HEAD"
              />
            </div>

            <div class="gam-toolbar-row">
              <button
                type="button"
                class="btn sm"
                :class="{ active: svnActiveView === 'log' && svnLogEntries.length > 0 }"
                data-testid="btn-svn-log"
                :disabled="svnBusy || !svnTarget.trim()"
                @click="runSvnLog"
              >
                {{ tr('提交日志 (Log)', 'SVN Log') }}
              </button>
              <button
                type="button"
                class="btn sm"
                :class="{ active: svnActiveView === 'diff' && Boolean(svnDiffText) }"
                data-testid="btn-svn-diff"
                :disabled="svnBusy || !svnTarget.trim() || !svnRevFrom.trim() || !svnRevTo.trim()"
                @click="runSvnDiff()"
              >
                {{ tr('版本差异 (Diff)', 'SVN Diff') }}
              </button>
              <button
                type="button"
                class="btn sm"
                :class="{ active: svnActiveView === 'blame' && svnBlameLines.length > 0 }"
                data-testid="btn-svn-blame"
                :disabled="svnBusy || !svnTarget.trim()"
                @click="runSvnBlame"
              >
                {{ tr('逐行追溯 (Blame)', 'SVN Blame') }}
              </button>
              <div style="flex: 1" />
              <template v-if="svnActiveView === 'diff' && svnDiffText.trim()">
                <button type="button" class="btn xs primary" @click="openSvnDiffInViewer">
                  <Icon name="textCompare" :size="11" />
                  {{ tr('在查看器中打开', 'Open in Viewer') }}
                </button>
                <button type="button" class="btn xs" @click="exportSvnDiffPatch">
                  <Icon name="export" :size="11" /> .patch
                </button>
              </template>
            </div>

            <div v-if="svnError" class="gam-alert error">{{ svnError }}</div>

            <!-- SVN Log Table -->
            <div v-if="svnActiveView === 'log' && svnLogEntries.length > 0" class="gam-table-wrap gam-svn-out" data-testid="svn-log-table">
              <table class="gam-table">
                <thead>
                  <tr>
                    <th style="width: 72px">{{ tr('版本', 'Rev') }}</th>
                    <th style="width: 110px">{{ tr('作者', 'Author') }}</th>
                    <th style="width: 130px">{{ tr('时间', 'Date') }}</th>
                    <th>{{ tr('提交说明与变更路径', 'Message & Paths') }}</th>
                    <th style="width: 92px">{{ tr('操作', 'Diff') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="entry in svnLogEntries" :key="entry.revision">
                    <td class="mono gam-sel-cell">r{{ entry.revision }}</td>
                    <td>{{ entry.author }}</td>
                    <td class="mono gam-date-cell">{{ entry.date.slice(0, 19).replace('T', ' ') }}</td>
                    <td>
                      <div>{{ entry.message || '—' }}</div>
                      <div v-if="entry.changedPaths.length" class="gam-svn-paths mono">
                        {{ entry.changedPaths.slice(0, 4).join(' · ') }}
                        <template v-if="entry.changedPaths.length > 4"> (+{{ entry.changedPaths.length - 4 }})</template>
                      </div>
                    </td>
                    <td>
                      <button
                        type="button"
                        class="btn xs"
                        :disabled="entry.revision <= 1 || svnBusy"
                        @click="runSvnDiff(String(entry.revision - 1), String(entry.revision))"
                      >
                        {{ tr('查看差异', 'Diff') }}
                      </button>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>

            <!-- SVN Unified Diff Preview -->
            <div v-else-if="svnActiveView === 'diff' && svnDiffText" class="gam-svn-diff-wrap" data-testid="svn-diff-preview">
              <div v-if="svnParsedFiles.length > 0" class="gam-file-chips">
                <div v-for="(f, idx) in svnParsedFiles.slice(0, 20)" :key="`${f.newPath}-${idx}`" class="gam-file-row mono">
                  <span class="gam-file-path">{{ f.newPath }}</span>
                  <span class="stat-pill green">+{{ f.additions }}</span>
                  <span class="stat-pill red">-{{ f.deletions }}</span>
                </div>
              </div>
              <pre class="gam-pre mono gam-diff-pre">{{ svnDiffText.slice(0, 12000) }}<template v-if="svnDiffText.length > 12000">&#10;… ({{ tr('内容较长，请点击上方「在查看器中打开」浏览完整补丁', 'Truncated preview — click Open in Viewer for full patch') }})</template></pre>
            </div>

            <!-- SVN Line-by-Line Blame Table -->
            <div v-else-if="svnActiveView === 'blame' && svnBlameLines.length > 0" class="gam-table-wrap gam-svn-out" data-testid="svn-blame-table">
              <table class="gam-table mono">
                <thead>
                  <tr>
                    <th style="width: 56px">{{ tr('行号', 'Line') }}</th>
                    <th style="width: 74px">{{ tr('版本', 'Rev') }}</th>
                    <th style="width: 112px">{{ tr('作者', 'Author') }}</th>
                    <th>{{ tr('源码内容', 'Content') }}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr v-for="line in svnBlameLines.slice(0, 500)" :key="line.lineNo">
                    <td class="gam-date-cell">{{ line.lineNo }}</td>
                    <td class="gam-sel-cell">r{{ line.revision }}</td>
                    <td>{{ line.author }}</td>
                    <td class="gam-blame-code">{{ line.text }}</td>
                  </tr>
                </tbody>
              </table>
            </div>
          </section>
        </div>
      </div>

      <!-- Footer -->
      <div class="modal-footer">
        <span v-if="hasRepo" class="gam-foot-repo mono" :title="repoPath">{{ repoPath }}</span>
        <div style="flex: 1" />
        <button type="button" class="btn primary" @click="emit('close')">{{ t('close') }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.gam-card {
  width: min(920px, 94vw);
  max-width: 920px;
  max-height: 84vh;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
.gam-header {
  flex-shrink: 0;
}
.gam-head-title {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  font-size: 13px;
}
.gam-tablist {
  display: flex;
  align-items: stretch;
  gap: 2px;
  padding: 0 12px;
  background: var(--bg-surface);
  border-bottom: 1px solid var(--border);
  overflow-x: auto;
  flex-shrink: 0;
}
.gam-tab {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 34px;
  padding: 0 12px;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-family: inherit;
  font-size: 12px;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
}
.gam-tab:hover {
  color: var(--text-primary);
  background: var(--bg-hover);
}
.gam-tab[aria-selected='true'] {
  color: var(--accent-text);
  font-weight: 600;
}
.gam-tab[aria-selected='true']::after {
  content: '';
  position: absolute;
  inset: auto 6px 0 6px;
  border-bottom: 2.5px solid var(--accent);
}
.gam-cnt {
  padding: 0 5px;
  border-radius: 8px;
  font-size: 10.5px;
  background: var(--bg-elevated);
  color: var(--text-secondary);
}
.gam-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 14px 16px;
  min-height: 340px;
}
.gam-panel {
  display: flex;
  flex-direction: column;
  gap: 10px;
}
.gam-desc {
  font-size: 12px;
  color: var(--text-secondary);
  line-height: 1.5;
}
.gam-empty {
  padding: 28px 16px;
  text-align: center;
  font-size: 12.2px;
  color: var(--text-secondary);
  background: var(--bg-surface);
  border: 1px dashed var(--border);
  border-radius: 8px;
}
.gam-toolbar-row {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}
.gam-action-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
.gam-lbl {
  font-size: 12px;
  color: var(--text-secondary);
  font-weight: 500;
}
.gam-check-row {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-primary);
  cursor: pointer;
}
.gam-textarea {
  width: 100%;
  resize: vertical;
  min-height: 92px;
  padding: 8px 10px;
  font-size: 12px;
  line-height: 1.5;
}
.gam-alert {
  padding: 8px 10px;
  border-radius: 6px;
  font-size: 11.8px;
  word-break: break-word;
}
.gam-alert.error {
  background: var(--diff-red-bg);
  color: var(--diff-red);
  border: 1px solid color-mix(in srgb, var(--diff-red) 40%, transparent);
}
.gam-result-box {
  padding: 8px 10px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
  display: flex;
  flex-direction: column;
  gap: 6px;
  font-size: 12px;
}
.gam-result-box.ok {
  border-color: color-mix(in srgb, var(--diff-green) 45%, transparent);
  background: color-mix(in srgb, var(--diff-green-bg) 45%, var(--bg-surface));
}
.gam-result-box.error {
  border-color: color-mix(in srgb, var(--diff-red) 45%, transparent);
  background: color-mix(in srgb, var(--diff-red-bg) 45%, var(--bg-surface));
}
.gam-result-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.gam-pre {
  margin: 0;
  padding: 8px 10px;
  border-radius: 5px;
  background: var(--bg-panel);
  border: 1px solid var(--border-subtle);
  font-size: 11.2px;
  line-height: 1.45;
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 180px;
  overflow: auto;
}
.gam-diff-pre {
  max-height: 220px;
  white-space: pre;
  overflow: auto;
}

/* Interactive Rebase List */
.gam-rebase-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 280px;
  overflow-y: auto;
  padding-right: 2px;
}
.gam-rebase-row {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 5px 8px;
  border-radius: 6px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
  font-size: 11.8px;
}
.gam-rebase-row.act-drop {
  opacity: 0.62;
  background: color-mix(in srgb, var(--diff-red-bg) 40%, var(--bg-panel));
}
.gam-rebase-row.act-squash,
.gam-rebase-row.act-fixup {
  border-color: color-mix(in srgb, var(--diff-purple) 45%, var(--border));
}
.gam-rb-idx {
  width: 28px;
  color: var(--text-muted);
  flex-shrink: 0;
}
.gam-rb-action {
  width: 96px;
  height: 24px;
  font-size: 11.5px;
  flex-shrink: 0;
}
.gam-sha-chip {
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--bg-elevated);
  color: var(--accent-text);
  font-size: 11.2px;
  flex-shrink: 0;
}
.gam-rb-subj {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.gam-rb-subj-input {
  flex: 1;
  min-width: 140px;
  height: 24px;
  font-size: 11.5px;
}
.gam-rb-order {
  display: inline-flex;
  gap: 2px;
  flex-shrink: 0;
}

/* Tables (Reflog / SVN) */
.gam-table-wrap {
  max-height: 360px;
  overflow: auto;
  border: 1px solid var(--border);
  border-radius: 7px;
  background: var(--bg-panel);
}
.gam-svn-out {
  max-height: 240px;
}
.gam-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 11.6px;
}
.gam-table th,
.gam-table td {
  padding: 5px 8px;
  border-bottom: 1px solid var(--border-subtle);
  text-align: left;
  vertical-align: middle;
}
.gam-table thead th {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--bg-toolbar);
  color: var(--text-secondary);
  font-weight: 600;
  border-bottom: 1px solid var(--border);
}
.gam-sel-cell {
  color: var(--accent-text);
  font-weight: 600;
  white-space: nowrap;
}
.gam-date-cell {
  color: var(--text-muted);
  white-space: nowrap;
}
.gam-hash-btn {
  border: none;
  background: var(--bg-elevated);
  color: var(--text-primary);
  border-radius: 4px;
  padding: 1px 6px;
  font-size: 11px;
  cursor: pointer;
}
.gam-hash-btn:hover {
  color: var(--accent-text);
}
.gam-ellipsis-cell {
  max-width: 300px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.gam-blame-code {
  white-space: pre;
  font-size: 11.2px;
}

/* Worktrees */
.gam-wt-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.gam-wt-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-panel);
}
.gam-wt-card.current {
  border-color: var(--accent);
  background: color-mix(in srgb, var(--accent-soft) 35%, var(--bg-panel));
}
.gam-wt-info {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
}
.gam-wt-path {
  font-size: 12px;
  font-weight: 600;
  word-break: break-all;
}
.gam-wt-badges {
  display: flex;
  align-items: center;
  gap: 5px;
  flex-wrap: wrap;
}

/* PR & SVN Cards */
.gam-pr-svn-grid {
  gap: 12px;
}
.gam-section-card {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px solid var(--border);
  background: var(--bg-surface);
}
.gam-sec-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
  font-size: 12.2px;
}
.gam-pr-summary {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.gam-file-chips {
  display: flex;
  flex-direction: column;
  gap: 3px;
  max-height: 150px;
  overflow-y: auto;
  padding: 6px;
  border-radius: 6px;
  border: 1px solid var(--border-subtle);
  background: var(--bg-panel);
}
.gam-file-row {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.2px;
}
.gam-file-path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.gam-svn-paths {
  margin-top: 2px;
  font-size: 10.6px;
  color: var(--text-muted);
}
.gam-svn-diff-wrap {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.gam-foot-repo {
  font-size: 11.2px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 65%;
}
.mono {
  font-family: var(--font-mono);
}
</style>

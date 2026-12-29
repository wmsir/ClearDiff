<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue';
import Icon from '../Icon.vue';
import { t, tr } from '../../i18n';
import {
  gitAbortMerge,
  gitCreateBranch,
  gitDeleteBranch,
  gitFetchRemote,
  gitMergeBranch,
  gitPullRemote,
  gitPushRemote,
  gitSwitchBranch,
} from '../../api/ipc';
import type { GitActionResult, GitRepoInfo } from '../../api/types';
import { appConfirm } from '../../composables/useAppDialog';

const props = defineProps<{
  repoRoot: string;
  repoInfo: GitRepoInfo;
  conflictFiles: string[];
  hasUnsavedEdits?: boolean;
}>();

const emit = defineEmits<{
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
  (e: 'status', text: string): void;
  (e: 'repo-mutated', opts?: { clearDirty?: boolean }): void;
}>();

type ActivePopover = 'create' | 'delete' | 'syncOpts' | 'merge' | null;

const barRef = ref<HTMLElement | null>(null);
const startPointsListId = useId();
const remotesListId = useId();
const activePopover = ref<ActivePopover>(null);
const busyLabel = ref<string | null>(null);

// Create branch form state
const newBranchName = ref('');
const newBranchStartPoint = ref('');
const newBranchCheckout = ref(true);

// Delete branch form state
const deleteTargetBranch = ref('');
const deleteForce = ref(false);

// Remote sync options state
const remoteName = ref('origin');
const fetchPrune = ref(false);
const pullRebase = ref(false);
const pushSetUpstream = ref(false);

// Merge branch form state
const mergeTargetRef = ref('');
const mergeNoFf = ref(false);

const localBranches = computed<string[]>(() => {
  const list = props.repoInfo.localBranches ?? [];
  const cur = props.repoInfo.currentBranch;
  if (cur && !list.includes(cur)) {
    return [cur, ...list];
  }
  return list;
});

const deletableBranches = computed<string[]>(() =>
  (props.repoInfo.localBranches ?? []).filter((b) => b !== props.repoInfo.currentBranch),
);

const mergeCandidates = computed<string[]>(() => {
  const seen = new Set<string>();
  const items: string[] = [];
  const add = (refName: string) => {
    const clean = refName.trim();
    if (!clean || clean === props.repoInfo.currentBranch || seen.has(clean)) return;
    seen.add(clean);
    items.push(clean);
  };
  for (const b of props.repoInfo.localBranches ?? []) add(b);
  for (const rb of props.repoInfo.remoteBranches ?? []) add(rb);
  for (const tag of props.repoInfo.tags ?? []) add(tag);
  return items;
});

const startPointSuggestions = computed<string[]>(() => {
  const seen = new Set<string>(['HEAD']);
  const out = ['HEAD'];
  for (const b of props.repoInfo.localBranches ?? []) {
    if (!seen.has(b)) {
      seen.add(b);
      out.push(b);
    }
  }
  for (const rb of props.repoInfo.remoteBranches ?? []) {
    if (!seen.has(rb)) {
      seen.add(rb);
      out.push(rb);
    }
  }
  for (const tag of props.repoInfo.tags ?? []) {
    if (!seen.has(tag)) {
      seen.add(tag);
      out.push(tag);
    }
  }
  return out;
});

const detectedRemotes = computed<string[]>(() => {
  const set = new Set<string>();
  for (const rb of props.repoInfo.remoteBranches ?? []) {
    const slash = rb.indexOf('/');
    if (slash > 0) set.add(rb.slice(0, slash));
  }
  if (set.size === 0) set.add('origin');
  return Array.from(set);
});

const hasActiveSyncFlags = computed(
  () => fetchPrune.value || pullRebase.value || pushSetUpstream.value,
);

const isBusy = computed(() => busyLabel.value !== null);

watch(
  () => props.repoInfo,
  (info) => {
    const delList = (info.localBranches ?? []).filter((b) => b !== info.currentBranch);
    if (!deleteTargetBranch.value || !delList.includes(deleteTargetBranch.value)) {
      deleteTargetBranch.value = delList[0] ?? '';
    }
    const candidates = mergeCandidates.value;
    if (!mergeTargetRef.value || !candidates.includes(mergeTargetRef.value)) {
      mergeTargetRef.value = candidates[0] ?? '';
    }
    const remotes = detectedRemotes.value;
    if (remotes.length > 0 && !remoteName.value.trim()) {
      remoteName.value = remotes[0];
    }
  },
  { immediate: true },
);

function togglePopover(kind: Exclude<ActivePopover, null>) {
  activePopover.value = activePopover.value === kind ? null : kind;
}

function closePopovers() {
  activePopover.value = null;
}

function formatActionSummary(res: GitActionResult, fallback: string): string {
  const parts: string[] = [];
  if (res.summary && res.summary.trim()) {
    parts.push(res.summary.trim());
  }
  const appendOutput = (raw: string | undefined) => {
    const text = (raw || '').trim();
    if (!text) return;
    const compact = text
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean)
      .slice(0, 2)
      .join(' | ');
    if (!compact || parts.some((p) => p.includes(compact))) return;
    parts.push(compact.length > 160 ? `${compact.slice(0, 157)}...` : compact);
  };
  appendOutput(res.stdout);
  appendOutput(res.stderr);
  return parts.join(' — ') || fallback;
}

async function confirmDiscardIfNeeded(actionTitle: string): Promise<boolean> {
  if (!props.hasUnsavedEdits) return true;
  return appConfirm(
    tr(
      '当前工作区有未保存的编辑内容，继续此 Git 操作可能会覆盖或放弃这些修改，是否继续？',
      'You have unsaved edits in the working tree. Continuing this Git operation may discard them. Proceed?',
    ),
    { title: actionTitle, danger: true },
  );
}

async function runGitAction(
  label: string,
  fn: () => Promise<GitActionResult>,
  opts?: { clearDirty?: boolean; closePopoverOnSuccess?: boolean },
): Promise<boolean> {
  if (!props.repoRoot || isBusy.value) return false;
  busyLabel.value = label;
  emit('status', label + '...');
  try {
    const res = await fn();
    const toast = formatActionSummary(res, label);
    if (res.hasConflicts) {
      emit(
        'notify',
        tr('操作产生合并冲突，请解决冲突或中止合并：', 'Operation resulted in merge conflicts; resolve conflicts or abort merge: ')
          + toast,
        'error',
      );
    } else if (!res.ok) {
      emit('notify', toast, 'error');
    } else {
      emit('notify', toast, 'success');
      if (opts?.closePopoverOnSuccess) {
        closePopovers();
      }
    }
    emit('status', toast);
    emit('repo-mutated', { clearDirty: opts?.clearDirty });
    return Boolean(res.ok && !res.hasConflicts);
  } catch (err) {
    const msg = String(err);
    emit('notify', msg, 'error');
    emit('status', label + ': ' + msg);
    return false;
  } finally {
    busyLabel.value = null;
  }
}

async function onSwitchBranchSelect(ev: Event) {
  const select = ev.target as HTMLSelectElement;
  const target = select.value.trim();
  if (!target || target === props.repoInfo.currentBranch) return;
  const ok = await confirmDiscardIfNeeded(tr('切换分支', 'Switch Branch'));
  if (!ok) {
    select.value = props.repoInfo.currentBranch;
    return;
  }
  const succeeded = await runGitAction(
    tr('正在切换分支', 'Switching branch'),
    () => gitSwitchBranch(props.repoRoot, target),
    { clearDirty: true },
  );
  if (!succeeded) {
    select.value = props.repoInfo.currentBranch;
  }
}

async function handleCreateBranch() {
  const name = newBranchName.value.trim();
  if (!name) {
    emit('notify', tr('请输入新分支名称', 'Please enter a branch name'), 'info');
    return;
  }
  if (newBranchCheckout.value) {
    const ok = await confirmDiscardIfNeeded(tr('创建并切换分支', 'Create & Checkout Branch'));
    if (!ok) return;
  }
  const startPoint = newBranchStartPoint.value.trim() || null;
  const checkout = newBranchCheckout.value;
  const succeeded = await runGitAction(
    tr('正在创建分支', 'Creating branch'),
    () => gitCreateBranch(props.repoRoot, name, startPoint, checkout),
    { clearDirty: checkout, closePopoverOnSuccess: true },
  );
  if (succeeded) {
    newBranchName.value = '';
    newBranchStartPoint.value = '';
  }
}

async function handleDeleteBranch() {
  const target = deleteTargetBranch.value.trim();
  if (!target || target === props.repoInfo.currentBranch) return;
  const force = deleteForce.value;
  const confirmPrompt = force
    ? tr('确定强制删除本地分支（可能丢失未合并提交）？', 'Force delete local branch (unmerged commits may be lost)?')
      + `\n${target}`
    : tr('确定删除本地分支？', 'Delete local branch?') + `\n${target}`;
  const ok = await appConfirm(confirmPrompt, {
    title: tr('删除分支', 'Delete Branch'),
    confirmText: t('confirm'),
    cancelText: t('cancel'),
    danger: true,
  });
  if (!ok) return;
  const succeeded = await runGitAction(
    tr('正在删除分支', 'Deleting branch'),
    () => gitDeleteBranch(props.repoRoot, target, force),
    { closePopoverOnSuccess: true },
  );
  if (succeeded) {
    deleteForce.value = false;
  }
}

async function handleFetch() {
  const remote = remoteName.value.trim() || null;
  const prune = fetchPrune.value;
  await runGitAction(
    tr('正在从远程 Fetch', 'Fetching from remote'),
    () => gitFetchRemote(props.repoRoot, remote, prune),
  );
}

async function handlePull() {
  const ok = await confirmDiscardIfNeeded(tr('拉取远程更新 (Pull)', 'Pull Remote Changes'));
  if (!ok) return;
  const remote = remoteName.value.trim() || null;
  const rebase = pullRebase.value;
  await runGitAction(
    tr('正在 Pull 远程更新', 'Pulling from remote'),
    () => gitPullRemote(props.repoRoot, remote, null, rebase),
    { clearDirty: true },
  );
}

async function handlePush() {
  const remote = remoteName.value.trim() || null;
  const setUpstream = pushSetUpstream.value;
  await runGitAction(
    tr('正在 Push 到远程', 'Pushing to remote'),
    () => gitPushRemote(props.repoRoot, remote, null, setUpstream),
  );
}

async function handleMergeBranch() {
  const target = mergeTargetRef.value.trim();
  if (!target) {
    emit('notify', tr('请选择要合并的目标分支或引用', 'Please select a branch or ref to merge'), 'info');
    return;
  }
  const ok = await confirmDiscardIfNeeded(tr('合并分支', 'Merge Branch'));
  if (!ok) return;
  const noFf = mergeNoFf.value;
  await runGitAction(
    tr('正在合并分支', 'Merging branch'),
    () => gitMergeBranch(props.repoRoot, target, noFf),
    { clearDirty: true, closePopoverOnSuccess: true },
  );
}

async function handleAbortMerge() {
  const ok = await appConfirm(
    tr(
      '确定中止当前正在进行的合并？所有未完成的合并冲突修改将被回滚到合并前状态。',
      'Abort the in-progress merge? Uncommitted merge conflict changes will be rolled back to the pre-merge state.',
    ),
    {
      title: tr('中止合并', 'Abort Merge'),
      confirmText: tr('中止合并', 'Abort Merge'),
      cancelText: t('cancel'),
      danger: true,
    },
  );
  if (!ok) return;
  await runGitAction(
    tr('正在中止合并', 'Aborting merge'),
    () => gitAbortMerge(props.repoRoot),
    { clearDirty: true },
  );
}

function onDocClick(ev: MouseEvent) {
  if (!activePopover.value) return;
  const el = barRef.value;
  if (el && ev.target instanceof Node && el.contains(ev.target)) return;
  closePopovers();
}

function onDocKeyDown(ev: KeyboardEvent) {
  if (ev.key === 'Escape' && activePopover.value) {
    closePopovers();
  }
}

onMounted(() => {
  document.addEventListener('click', onDocClick);
  window.addEventListener('keydown', onDocKeyDown);
});

onBeforeUnmount(() => {
  document.removeEventListener('click', onDocClick);
  window.removeEventListener('keydown', onDocKeyDown);
});
</script>

<template>
  <div
    ref="barRef"
    class="git-branch-sync-bar"
    data-testid="git-branch-sync-bar"
    role="toolbar"
    :aria-label="tr('Git 分支、远程同步与合并工具栏', 'Git branch, remote sync and merge toolbar')"
  >
    <!-- Group 1: Branch Management -->
    <div class="git-bs-group" role="group" :aria-label="tr('分支管理', 'Branch management')">
      <span class="git-bs-label">
        <Icon name="gitBranch" :size="12" />
        {{ tr('分支', 'Branch') }}
      </span>
      <select
        class="select git-bs-select"
        data-testid="select-git-branch"
        :value="repoInfo.currentBranch"
        :disabled="isBusy || localBranches.length === 0"
        :aria-label="tr('切换当前本地分支', 'Switch active local branch')"
        :title="tr('选择本地分支以直接切换', 'Select a local branch to switch')"
        @change="onSwitchBranchSelect"
      >
        <option v-for="b in localBranches" :key="`sw-${b}`" :value="b">
          {{ b }}
        </option>
      </select>

      <!-- Create Branch Popover -->
      <div class="git-bs-pop-anchor">
        <button
          type="button"
          class="btn sm"
          data-testid="btn-git-create-branch-toggle"
          :class="{ active: activePopover === 'create' }"
          :disabled="isBusy"
          :aria-expanded="activePopover === 'create'"
          aria-haspopup="dialog"
          :title="tr('新建本地分支', 'Create a new local branch')"
          @click.stop="togglePopover('create')"
        >
          <Icon name="plus" :size="11" />
          {{ tr('新建分支', 'New') }}
        </button>

        <div
          v-if="activePopover === 'create'"
          class="git-bs-popover"
          data-testid="git-create-branch-popover"
          role="region"
          :aria-label="tr('新建分支', 'Create Branch')"
          @click.stop
        >
          <div class="git-bs-pop-title">{{ tr('新建本地分支', 'Create Local Branch') }}</div>
          <label class="git-bs-field">
            <span>{{ tr('分支名称', 'Branch Name') }}</span>
            <input
              v-model="newBranchName"
              class="input mono"
              data-testid="input-git-new-branch"
              placeholder="feature/my-branch"
              @keydown.enter="handleCreateBranch"
            />
          </label>
          <label class="git-bs-field">
            <span>{{ tr('起点引用（可选，默认当前 HEAD）', 'Start Point (optional, defaults to HEAD)') }}</span>
            <input
              v-model="newBranchStartPoint"
              class="input mono"
              :list="startPointsListId"
              data-testid="input-git-start-point"
              placeholder="HEAD"
              @keydown.enter="handleCreateBranch"
            />
            <datalist :id="startPointsListId">
              <option v-for="refOpt in startPointSuggestions" :key="`sp-${refOpt}`" :value="refOpt" />
            </datalist>
          </label>
          <label class="git-bs-check">
            <input
              v-model="newBranchCheckout"
              type="checkbox"
              data-testid="chk-git-create-checkout"
            />
            <span>{{ tr('创建后立即切换到新分支', 'Checkout new branch immediately') }}</span>
          </label>
          <div class="git-bs-pop-foot">
            <button type="button" class="btn xs ghost" @click="closePopovers">
              {{ t('cancel') }}
            </button>
            <button
              type="button"
              class="btn xs primary"
              data-testid="btn-git-create-branch-submit"
              :disabled="isBusy || !newBranchName.trim()"
              @click="handleCreateBranch"
            >
              {{ tr('创建', 'Create') }}
            </button>
          </div>
        </div>
      </div>

      <!-- Delete Branch Popover -->
      <div class="git-bs-pop-anchor">
        <button
          type="button"
          class="btn sm"
          data-testid="btn-git-delete-branch-toggle"
          :class="{ active: activePopover === 'delete' }"
          :disabled="isBusy || deletableBranches.length === 0"
          :aria-expanded="activePopover === 'delete'"
          aria-haspopup="dialog"
          :title="tr('删除其他本地分支', 'Delete another local branch')"
          @click.stop="togglePopover('delete')"
        >
          <Icon name="trash" :size="11" />
          {{ tr('删除', 'Delete') }}
        </button>

        <div
          v-if="activePopover === 'delete'"
          class="git-bs-popover"
          data-testid="git-delete-branch-popover"
          role="region"
          :aria-label="tr('删除本地分支', 'Delete Local Branch')"
          @click.stop
        >
          <div class="git-bs-pop-title">{{ tr('删除本地分支', 'Delete Local Branch') }}</div>
          <label class="git-bs-field">
            <span>{{ tr('选择要删除的分支', 'Target Branch') }}</span>
            <select
              v-model="deleteTargetBranch"
              class="select"
              data-testid="select-git-delete-branch"
            >
              <option v-for="b in deletableBranches" :key="`del-${b}`" :value="b">
                {{ b }}
              </option>
            </select>
          </label>
          <label class="git-bs-check">
            <input
              v-model="deleteForce"
              type="checkbox"
              data-testid="chk-git-delete-force"
            />
            <span>{{ tr('强制删除 (-D，忽略未合并检查)', 'Force delete (-D, ignore unmerged)') }}</span>
          </label>
          <div class="git-bs-pop-foot">
            <button type="button" class="btn xs ghost" @click="closePopovers">
              {{ t('cancel') }}
            </button>
            <button
              type="button"
              class="btn xs danger"
              data-testid="btn-git-delete-branch-submit"
              :disabled="isBusy || !deleteTargetBranch"
              @click="handleDeleteBranch"
            >
              {{ tr('删除分支', 'Delete Branch') }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <span class="git-bs-sep" role="separator" aria-orientation="vertical" />

    <!-- Group 2: Remote Sync -->
    <div class="git-bs-group" role="group" :aria-label="tr('远程同步', 'Remote sync')">
      <button
        type="button"
        class="btn sm"
        data-testid="btn-git-fetch"
        :disabled="isBusy"
        :title="
          fetchPrune
            ? tr('从远程拉取更新并清理已删除引用 (--prune)', 'Fetch remote refs with --prune')
            : tr('从远程拉取最新引用 (git fetch)', 'Fetch latest refs from remote (git fetch)')
        "
        @click="handleFetch"
      >
        <Icon name="refresh" :size="11" />
        {{ tr('Fetch', 'Fetch') }}<span v-if="fetchPrune" class="git-bs-flag-tag">--prune</span>
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-git-pull"
        :disabled="isBusy"
        :title="
          pullRebase
            ? tr('从远程拉取并以变基方式整合 (--rebase)', 'Pull remote changes with --rebase')
            : tr('从远程拉取并合并当前分支 (git pull)', 'Pull and merge from remote (git pull)')
        "
        @click="handlePull"
      >
        <Icon name="arrowDown" :size="11" />
        {{ tr('Pull', 'Pull') }}<span v-if="pullRebase" class="git-bs-flag-tag">--rebase</span>
      </button>
      <button
        type="button"
        class="btn sm"
        data-testid="btn-git-push"
        :disabled="isBusy"
        :title="
          pushSetUpstream
            ? tr('推送当前分支并关联上游分支 (-u)', 'Push current branch and set upstream (-u)')
            : tr('推送当前分支到远程 (git push)', 'Push current branch to remote (git push)')
        "
        @click="handlePush"
      >
        <Icon name="arrowUp" :size="11" />
        {{ tr('Push', 'Push') }}<span v-if="pushSetUpstream" class="git-bs-flag-tag">-u</span>
      </button>

      <!-- Sync Options Popover -->
      <div class="git-bs-pop-anchor">
        <button
          type="button"
          class="btn sm ghost"
          data-testid="btn-git-sync-opts-toggle"
          :class="{ active: activePopover === 'syncOpts' || hasActiveSyncFlags }"
          :disabled="isBusy"
          :aria-expanded="activePopover === 'syncOpts'"
          aria-haspopup="dialog"
          :aria-label="tr('远程同步选项', 'Remote sync options')"
          :title="tr('远程同步选项：Remote / Prune / Rebase / Set-Upstream', 'Sync options: Remote / Prune / Rebase / Set-Upstream')"
          @click.stop="togglePopover('syncOpts')"
        >
          <Icon name="sliders" :size="11" />
        </button>

        <div
          v-if="activePopover === 'syncOpts'"
          class="git-bs-popover align-right"
          data-testid="git-sync-opts-popover"
          role="region"
          :aria-label="tr('远程同步选项', 'Remote Sync Options')"
          @click.stop
        >
          <div class="git-bs-pop-title">{{ tr('远程同步选项', 'Remote Sync Options') }}</div>
          <label class="git-bs-field">
            <span>{{ tr('远程仓库名', 'Remote Name') }}</span>
            <input
              v-model="remoteName"
              class="input mono"
              :list="remotesListId"
              data-testid="input-git-remote-name"
              placeholder="origin"
            />
            <datalist :id="remotesListId">
              <option v-for="rem in detectedRemotes" :key="`rem-${rem}`" :value="rem" />
            </datalist>
          </label>
          <label class="git-bs-check">
            <input v-model="fetchPrune" type="checkbox" data-testid="chk-git-fetch-prune" />
            <span>{{ tr('Fetch 时清理失效远程引用 (--prune)', 'Prune stale remote refs on Fetch (--prune)') }}</span>
          </label>
          <label class="git-bs-check">
            <input v-model="pullRebase" type="checkbox" data-testid="chk-git-pull-rebase" />
            <span>{{ tr('Pull 时使用变基 (--rebase)', 'Rebase on Pull (--rebase)') }}</span>
          </label>
          <label class="git-bs-check">
            <input v-model="pushSetUpstream" type="checkbox" data-testid="chk-git-push-upstream" />
            <span>{{ tr('Push 时绑定上游分支 (-u)', 'Set upstream on Push (-u)') }}</span>
          </label>
        </div>
      </div>
    </div>

    <span class="git-bs-sep" role="separator" aria-orientation="vertical" />

    <!-- Group 3: Merge & Abort Merge -->
    <div class="git-bs-group" role="group" :aria-label="tr('分支合并与冲突控制', 'Merge and conflict controls')">
      <div class="git-bs-pop-anchor">
        <button
          type="button"
          class="btn sm"
          data-testid="btn-git-merge-toggle"
          :class="{ active: activePopover === 'merge' }"
          :disabled="isBusy || mergeCandidates.length === 0"
          :aria-expanded="activePopover === 'merge'"
          aria-haspopup="dialog"
          :title="tr('将指定分支或标签合并到当前分支', 'Merge another branch or tag into current branch')"
          @click.stop="togglePopover('merge')"
        >
          <Icon name="textMerge" :size="11" />
          {{ tr('合并分支', 'Merge') }}
        </button>

        <div
          v-if="activePopover === 'merge'"
          class="git-bs-popover align-right"
          data-testid="git-merge-popover"
          role="region"
          :aria-label="tr('合并分支到当前分支', 'Merge Branch into Current')"
          @click.stop
        >
          <div class="git-bs-pop-title">
            {{ tr('合并到当前分支：', 'Merge into ') }}<span class="mono">{{ repoInfo.currentBranch }}</span>
          </div>
          <label class="git-bs-field">
            <span>{{ tr('源分支 / 引用', 'Source Branch / Ref') }}</span>
            <select
              v-model="mergeTargetRef"
              class="select"
              data-testid="select-git-merge-target"
            >
              <option v-for="refOpt in mergeCandidates" :key="`mg-${refOpt}`" :value="refOpt">
                {{ refOpt }}
              </option>
            </select>
          </label>
          <label class="git-bs-check">
            <input v-model="mergeNoFf" type="checkbox" data-testid="chk-git-merge-noff" />
            <span>{{ tr('禁止快进，始终创建合并提交 (--no-ff)', 'Always create a merge commit (--no-ff)') }}</span>
          </label>
          <div class="git-bs-pop-foot">
            <button type="button" class="btn xs ghost" @click="closePopovers">
              {{ t('cancel') }}
            </button>
            <button
              type="button"
              class="btn xs primary"
              data-testid="btn-git-merge-submit"
              :disabled="isBusy || !mergeTargetRef"
              @click="handleMergeBranch"
            >
              {{ tr('执行合并', 'Merge') }}
            </button>
          </div>
        </div>
      </div>

      <button
        v-if="conflictFiles.length > 0"
        type="button"
        class="btn sm danger"
        data-testid="btn-git-abort-merge"
        :disabled="isBusy"
        :title="tr('中止正在进行的合并并回滚冲突状态', 'Abort in-progress merge and restore pre-merge state')"
        @click="handleAbortMerge"
      >
        <Icon name="close" :size="11" />
        {{ tr('中止合并', 'Abort Merge') }}
      </button>
    </div>

    <!-- Busy Spinner -->
    <div v-if="busyLabel" class="git-bs-busy" data-testid="git-bs-busy" role="status" aria-live="polite">
      <span class="git-bs-spinner" aria-hidden="true" />
      <span>{{ busyLabel }}...</span>
    </div>
  </div>
</template>

<style scoped>
.git-branch-sync-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 10px;
  background: var(--bg-toolbar);
  border-bottom: 1px solid var(--border-subtle);
  flex-shrink: 0;
  flex-wrap: wrap;
}
.git-bs-group {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
  min-width: 0;
}
.git-bs-label {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 11.5px;
  font-weight: 600;
  color: var(--text-secondary);
  white-space: nowrap;
}
.git-bs-select {
  height: 24px;
  min-width: 108px;
  max-width: 170px;
  font-size: 11.5px;
}
.git-bs-sep {
  width: 1px;
  height: 16px;
  background: var(--border);
  margin: 0 2px;
  flex-shrink: 0;
}
.git-bs-flag-tag {
  margin-left: 3px;
  padding: 0 4px;
  border-radius: 3px;
  background: var(--accent-soft);
  color: var(--accent);
  font-family: var(--font-mono);
  font-size: 10px;
  font-weight: 700;
}
.git-bs-pop-anchor {
  position: relative;
  display: inline-flex;
  align-items: center;
}
.git-bs-popover {
  position: absolute;
  top: calc(100% + 5px);
  left: 0;
  z-index: 910;
  width: min(300px, calc(100vw - 24px));
  background: var(--bg-toolbar);
  border: 1px solid var(--border);
  border-radius: 8px;
  padding: 10px;
  box-shadow: var(--shadow-modal);
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.git-bs-popover.align-right {
  left: auto;
  right: 0;
}
.git-bs-pop-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-primary);
}
.git-bs-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  font-size: 11.2px;
  color: var(--text-secondary);
}
.git-bs-field .input,
.git-bs-field .select {
  width: 100%;
  box-sizing: border-box;
}
.git-bs-check {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 11.5px;
  color: var(--text-secondary);
  cursor: pointer;
}
.git-bs-check input {
  margin: 0;
  accent-color: var(--accent);
}
.git-bs-pop-foot {
  display: flex;
  justify-content: flex-end;
  gap: 6px;
  padding-top: 4px;
  border-top: 1px solid var(--border-subtle);
}
.git-bs-busy {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
  font-size: 11.5px;
  color: var(--accent);
  font-weight: 500;
}
.git-bs-spinner {
  width: 12px;
  height: 12px;
  border-radius: 50%;
  border: 2px solid currentColor;
  border-top-color: transparent;
  animation: git-bs-spin 0.8s linear infinite;
  flex-shrink: 0;
}
@keyframes git-bs-spin {
  to {
    transform: rotate(360deg);
  }
}
.mono {
  font-family: var(--font-mono);
}
</style>

<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import Icon from './Icon.vue';
import { t } from '../i18n';
import { deletePath, findDuplicateFiles, pickFolder, revealInExplorer } from '../api/ipc';
import type { AppInfoDto, AppPreferences, DuplicateGroup, SessionKind } from '../api/types';
import { formatBytes } from '../utils/format';

export type ActiveModal =
  | null
  | 'palette'
  | 'saveSession'
  | 'preferences'
  | 'shortcuts'
  | 'about'
  | 'duplicates';

const props = defineProps<{
  modal: ActiveModal;
  preferences: AppPreferences;
  appInfo: AppInfoDto | null;
  saveDraft: { kind: SessionKind; leftPath: string; rightPath: string; basePath?: string };
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'run-command', cmdId: string): void;
  (e: 'save-session-confirm', name: string, folder: string, notes: string): void;
  (e: 'save-preferences', prefs: AppPreferences): void;
  (e: 'open-compare', leftPath: string, rightPath: string): void;
  (e: 'notify', msg: string, level?: 'info' | 'success' | 'error'): void;
}>();

const paletteQuery = ref('');
const sessionName = ref('');
const sessionFolder = ref('默认分组');
const sessionNotes = ref('');
const localPrefs = ref<AppPreferences>({ ...props.preferences });

const dupRootInput = ref('');
const dupScanning = ref(false);
const dupSearched = ref(false);
const dupGroups = ref<DuplicateGroup[]>([]);
const dupError = ref('');

watch(
  () => props.preferences,
  (next) => {
    localPrefs.value = { ...next };
  },
  { deep: true },
);

const COMMANDS = [
  { id: 'new:folderCompare', label: '新建：文件夹比较 (Folder Compare)', icon: 'folderCompare' },
  { id: 'new:folderSync', label: '新建：文件夹同步 (Folder Sync)', icon: 'folderSync' },
  { id: 'new:textCompare', label: '新建：文本比较 (Text Compare)', icon: 'textCompare' },
  { id: 'new:textMerge', label: '新建：三路文本合并 (3-Way Merge)', icon: 'textMerge' },
  { id: 'new:tableCompare', label: '新建：表格比较 (Table / Excel Compare)', icon: 'tableCompare' },
  { id: 'new:hexCompare', label: '新建：十六进制比较 (Hex Compare)', icon: 'hexCompare' },
  { id: 'new:pictureCompare', label: '新建：图片比较 (Picture Compare)', icon: 'pictureCompare' },
  { id: 'new:gitCompare', label: '新建：Git 分支 / 提交对比 (Git Compare)', icon: 'gitCompare' },
  { id: 'action:clipboardCompare', label: '剪贴板快速对比 (Clipboard Quick Compare · Ctrl+Shift+V)', icon: 'clipboard' },
  { id: 'modal:duplicates', label: '工具：重复文件查找器 (Duplicate File Finder · SHA-256)', icon: 'duplicate' },
  { id: 'demo:folderCompare', label: '体验示例：文件夹对比与同步', icon: 'sparkle' },
  { id: 'demo:textCompare', label: '体验示例：源码文本对比 (TypeScript)', icon: 'sparkle' },
  { id: 'demo:textMerge', label: '体验示例：三路合并冲突裁决 (JSON)', icon: 'sparkle' },
  { id: 'demo:tableCompare', label: '体验示例：表格主键对齐对比 (CSV)', icon: 'sparkle' },
  { id: 'demo:hexCompare', label: '体验示例：固件十六进制二进制对比', icon: 'sparkle' },
  { id: 'demo:pictureCompare', label: '体验示例：像素容差与卷帘图片对比', icon: 'sparkle' },
  { id: 'demo:gitCompare', label: '体验示例：Git 分支与工作区对比', icon: 'sparkle' },
  { id: 'theme:light', label: '切换主题：浅色商务 (Light · 默认)', icon: 'sun' },
  { id: 'theme:dark', label: '切换主题：深色极客 (Dark)', icon: 'sun' },
  { id: 'theme:eyecare', label: '切换主题：护眼豆沙绿 (Eyecare)', icon: 'sun' },
  { id: 'lang:toggle', label: '切换界面语言 (简体中文 / English)', icon: 'globe' },
];

const filteredCommands = computed(() => {
  const q = paletteQuery.value.trim().toLowerCase();
  if (!q) return COMMANDS;
  return COMMANDS.filter((c) => c.label.toLowerCase().includes(q));
});

const dupWastedBytes = computed(() =>
  dupGroups.value.reduce((acc, g) => acc + g.size * Math.max(0, g.paths.length - 1), 0),
);

async function browseDupFolder() {
  const picked = await pickFolder('选择要扫描重复文件的文件夹 / Select Folder');
  if (!picked) return;
  dupRootInput.value = picked;
  await scanDuplicates();
}

async function scanDuplicates() {
  const root = dupRootInput.value.trim();
  if (!root) return;
  dupScanning.value = true;
  dupError.value = '';
  dupSearched.value = false;
  try {
    dupGroups.value = await findDuplicateFiles(root);
    dupSearched.value = true;
  } catch (err) {
    dupError.value = String(err);
    emit('notify', String(err), 'error');
  } finally {
    dupScanning.value = false;
  }
}

async function removeDuplicateFile(groupSha: string, filePath: string) {
  const ok = window.confirm(`确定删除该重复文件副本吗？\n${filePath}`);
  if (!ok) return;
  try {
    await deletePath(filePath);
    dupGroups.value = dupGroups.value
      .map((g) => (g.sha256 === groupSha ? { ...g, paths: g.paths.filter((p) => p !== filePath) } : g))
      .filter((g) => g.paths.length >= 2);
    emit('notify', `已删除重复文件: ${filePath}`, 'success');
  } catch (err) {
    emit('notify', String(err), 'error');
  }
}

function submitSaveSession() {
  const finalName = sessionName.value.trim() || `${t(props.saveDraft.kind)} ${new Date().toLocaleTimeString()}`;
  emit('save-session-confirm', finalName, sessionFolder.value.trim() || '默认分组', sessionNotes.value.trim());
  sessionName.value = '';
  sessionNotes.value = '';
}
</script>

<template>
  <div v-if="modal" class="modal-backdrop" @click.self="emit('close')">
    <!-- Command Palette -->
    <div v-if="modal === 'palette'" class="modal-card">
      <div class="modal-header">
        <span><Icon name="search" :size="15" /> {{ t('commandPalette') }} (Ctrl+K)</span>
        <button class="btn ghost sm" @click="emit('close')"><Icon name="close" :size="14" /></button>
      </div>
      <div class="modal-body" style="padding: 12px">
        <input
          v-model="paletteQuery"
          class="input"
          style="width: 100%; height: 32px; margin-bottom: 10px"
          :placeholder="t('searchPlaceholder')"
          autofocus
        />
        <div class="cmd-list">
          <button
            v-for="c in filteredCommands"
            :key="c.id"
            class="cmd-item"
            @click="emit('run-command', c.id); emit('close')"
          >
            <Icon :name="c.icon" :size="14" />
            <span>{{ c.label }}</span>
          </button>
        </div>
      </div>
    </div>

    <!-- Save Session Modal -->
    <div v-else-if="modal === 'saveSession'" class="modal-card">
      <div class="modal-header">
        <span>{{ t('saveSession') }}</span>
        <button class="btn ghost sm" @click="emit('close')"><Icon name="close" :size="14" /></button>
      </div>
      <div class="modal-body form-stack">
        <label class="form-row">
          <span>会话名称</span>
          <input v-model="sessionName" class="input" placeholder="例如：生产配置对比" />
        </label>
        <label class="form-row">
          <span>所属分组</span>
          <input v-model="sessionFolder" class="input" />
        </label>
        <div class="form-meta mono">
          <div>左: {{ saveDraft.leftPath || '-' }}</div>
          <div>右: {{ saveDraft.rightPath || '-' }}</div>
          <div v-if="saveDraft.basePath">基准: {{ saveDraft.basePath }}</div>
        </div>
        <label class="form-row">
          <span>备注</span>
          <input v-model="sessionNotes" class="input" placeholder="可选备注信息..." />
        </label>
      </div>
      <div class="modal-footer">
        <button class="btn" @click="emit('close')">{{ t('cancel') }}</button>
        <button class="btn primary" @click="submitSaveSession">{{ t('save') }}</button>
      </div>
    </div>

    <!-- Preferences Modal -->
    <div v-else-if="modal === 'preferences'" class="modal-card">
      <div class="modal-header">
        <span>{{ t('preferences') }}</span>
        <button class="btn ghost sm" @click="emit('close')"><Icon name="close" :size="14" /></button>
      </div>
      <div class="modal-body form-stack">
        <label class="form-row">
          <span>界面语言</span>
          <select v-model="localPrefs.locale" class="select">
            <option value="zh-CN">简体中文</option>
            <option value="en-US">English</option>
          </select>
        </label>
        <label class="form-row">
          <span>外观主题</span>
          <select v-model="localPrefs.theme" class="select">
            <option value="light">{{ t('themeLight') }}</option>
            <option value="dark">{{ t('themeDark') }}</option>
            <option value="eyecare">{{ t('themeEyecare') }}</option>
          </select>
        </label>
        <label class="form-row">
          <span>代码对比字号 (px)</span>
          <input v-model.number="localPrefs.fontSize" type="number" min="11" max="22" class="input" />
        </label>
        <label class="form-row">
          <span>目录对比时间戳容差 (秒)</span>
          <input v-model.number="localPrefs.timestampToleranceSecs" type="number" min="0" max="60" class="input" />
        </label>
        <label class="form-check">
          <input v-model="localPrefs.showWhitespace" type="checkbox" /> 默认显示空白字符 (空格/制表符)
        </label>
        <label class="form-check">
          <input v-model="localPrefs.confirmBeforeDelete" type="checkbox" /> 删除或镜像清理前弹窗确认
        </label>
      </div>
      <div class="modal-footer">
        <button class="btn" @click="emit('close')">{{ t('cancel') }}</button>
        <button class="btn primary" @click="emit('save-preferences', localPrefs); emit('close')">{{ t('apply') }}</button>
      </div>
    </div>

    <!-- Shortcuts Modal -->
    <div v-else-if="modal === 'shortcuts'" class="modal-card">
      <div class="modal-header">
        <span>{{ t('shortcuts') }}</span>
        <button class="btn ghost sm" @click="emit('close')"><Icon name="close" :size="14" /></button>
      </div>
      <div class="modal-body">
        <table class="sc-table">
          <tbody>
            <tr><td><kbd>Ctrl/⌘ + K</kbd></td><td>打开命令面板（快速新建会话 / 加载示例 / 查重 / 切换主题）</td></tr>
            <tr><td><kbd>Ctrl/⌘ + Shift + V</kbd></td><td>剪贴板快速对比（读取剪贴板直接打开文本对比工作区）</td></tr>
            <tr><td><kbd>F7</kbd> / <kbd>Shift + F7</kbd></td><td>跳转到下一处 / 上一处差异块（Git 审查到末尾自动衔接下一文件）</td></tr>
            <tr><td><kbd>Alt + ←</kbd> / <kbd>Alt + →</kbd></td><td>Git 对比工作台中快速切换到上一个 / 下一个变更文件</td></tr>
            <tr><td><kbd>F2</kbd> / <kbd>Shift + F2</kbd></td><td>跳转到下一处 / 上一处行书签（<kbd>Ctrl + F2</kbd> 切换书签）</td></tr>
            <tr><td><kbd>Ctrl/⌘ + G</kbd></td><td>文本比较中快速跳转到指定行号</td></tr>
            <tr><td><kbd>Ctrl/⌘ + F</kbd></td><td>在文本比较 / Git 审查中打开查找栏</td></tr>
            <tr><td><kbd>Ctrl/⌘ + S</kbd></td><td>保存已修改的左侧 / 右侧 / Git 工作区文件</td></tr>
            <tr><td><kbd>Ctrl/⌘ + W</kbd></td><td>关闭当前对比标签页（macOS 防止误关窗口）</td></tr>
            <tr><td><kbd>拖拽至左/右半屏</kbd></td><td>拖入 1 项精准放入左侧或右侧；拖入 2 项立即并排对比；拖入 3 项开启三路合并</td></tr>
            <tr><td><kbd>F1</kbd></td><td>查看快捷键指南</td></tr>
          </tbody>
        </table>
      </div>
      <div class="modal-footer">
        <button class="btn primary" @click="emit('close')">{{ t('close') }}</button>
      </div>
    </div>

    <!-- Duplicate File Finder Modal -->
    <div v-else-if="modal === 'duplicates'" class="modal-card modal-wide">
      <div class="modal-header">
        <span><Icon name="duplicate" :size="15" /> {{ t('duplicateFinder') }}</span>
        <button class="btn ghost sm" @click="emit('close')"><Icon name="close" :size="14" /></button>
      </div>
      <div class="modal-body dup-body">
        <div class="dup-bar">
          <input
            v-model="dupRootInput"
            class="input mono"
            style="flex: 1"
            :placeholder="t('duplicateRootPlaceholder')"
            @keydown.enter="scanDuplicates"
          />
          <button class="btn" @click="browseDupFolder">
            <Icon name="folder" :size="13" /> {{ t('browse') }}
          </button>
          <button class="btn primary" :disabled="dupScanning || !dupRootInput.trim()" @click="scanDuplicates">
            <Icon name="search" :size="13" />
            {{ dupScanning ? t('duplicateScanning') : t('duplicateScan') }}
          </button>
        </div>

        <div v-if="dupError" class="dup-err">{{ dupError }}</div>

        <div v-if="dupSearched" class="dup-summary">
          <span class="stat-pill blue">{{ t('duplicateGroupsCount') }}: {{ dupGroups.length }}</span>
          <span class="stat-pill amber">{{ t('duplicateWastedSpace') }}: {{ formatBytes(dupWastedBytes) }}</span>
        </div>

        <div v-if="dupSearched && dupGroups.length === 0" class="dup-empty">
          <Icon name="check" :size="26" />
          <div>{{ t('duplicateNoResults') }}</div>
        </div>

        <div v-else-if="dupGroups.length > 0" class="dup-groups">
          <div v-for="group in dupGroups" :key="group.sha256" class="dup-group-card">
            <div class="dup-group-head">
              <div style="display: flex; align-items: center; gap: 8px; flex-wrap: wrap">
                <span class="stat-pill purple">{{ group.paths.length }} 份副本</span>
                <span class="stat-pill">{{ formatBytes(group.size) }} / 份</span>
                <span class="stat-pill amber">冗余 {{ formatBytes(group.size * (group.paths.length - 1)) }}</span>
                <span class="mono dup-sha" :title="group.sha256">SHA256: {{ group.sha256.slice(0, 12) }}</span>
              </div>
              <button
                v-if="group.paths.length >= 2"
                class="btn sm"
                @click="emit('open-compare', group.paths[0], group.paths[1]); emit('close')"
              >
                <Icon name="textCompare" :size="12" /> {{ t('duplicateOpenCompare') }}
              </button>
            </div>
            <div class="dup-paths">
              <div v-for="p in group.paths" :key="p" class="dup-path-row">
                <span class="mono dup-path-text" :title="p">{{ p }}</span>
                <div class="dup-path-actions">
                  <button class="btn ghost sm" :title="t('openInExplorer')" @click="revealInExplorer(p)">
                    <Icon name="folder" :size="12" />
                  </button>
                  <button
                    class="btn ghost sm danger"
                    :title="t('duplicateDeleteFile')"
                    @click="removeDuplicateFile(group.sha256, p)"
                  >
                    <Icon name="trash" :size="12" />
                  </button>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
      <div class="modal-footer">
        <button class="btn primary" @click="emit('close')">{{ t('close') }}</button>
      </div>
    </div>

    <!-- About Modal -->
    <div v-else-if="modal === 'about'" class="modal-card">
      <div class="modal-header">
        <span>{{ t('about') }}</span>
        <button class="btn ghost sm" @click="emit('close')"><Icon name="close" :size="14" /></button>
      </div>
      <div class="modal-body" style="line-height: 1.7">
        <h3 style="margin: 0 0 6px 0">明镜比对 ClearDiff v{{ appInfo?.version || '1.0.2' }}</h3>
        <p style="margin: 0 0 10px 0; color: var(--text-secondary)">
          基于 Rust + Tauri v2 + Vue 3 + HarmonyOS ArkTS 构建的商业级跨平台文件与目录对比合并工具，
          完整覆盖文件夹对比、文件夹同步、文本对比（SVG 贝塞尔曲线连接带、折叠未变更、并排/统一视图、JSON/XML 格式化与剪贴板快比）、
          三路文本合并、表格/Excel 对比、十六进制对比、图片对比、IntelliJ IDEA 级 Git 代码审查工作台（目录树、Blame、文件历史、Stash 与冲突解决）及 SHA-256 重复文件查找。
        </p>
        <div class="form-meta mono">
          <div>运行平台: {{ appInfo?.platform || 'desktop' }} ({{ appInfo?.arch || 'x64' }})</div>
          <div>工作空间: {{ appInfo?.workspaceDir || '-' }}</div>
          <div>命令行集成: ClearDiff &lt;left&gt; &lt;right&gt; [base] [output]</div>
        </div>
      </div>
      <div class="modal-footer">
        <button class="btn primary" @click="emit('close')">{{ t('close') }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.cmd-list {
  display: flex;
  flex-direction: column;
  gap: 3px;
  max-height: 360px;
  overflow-y: auto;
}
.cmd-item {
  display: flex;
  align-items: center;
  gap: 9px;
  padding: 8px 10px;
  border: none;
  background: transparent;
  color: var(--text-primary);
  border-radius: 6px;
  text-align: left;
  cursor: pointer;
  font-size: 12.5px;
}
.cmd-item:hover {
  background: var(--accent-soft);
  color: var(--accent);
}
.form-stack {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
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
}
.form-meta {
  background: var(--bg-surface);
  border: 1px solid var(--border);
  border-radius: 6px;
  padding: 8px 10px;
  font-size: 11.5px;
  color: var(--text-secondary);
  word-break: break-all;
}
.sc-table {
  width: 100%;
  border-collapse: collapse;
}
.sc-table td {
  padding: 7px 6px;
  border-bottom: 1px solid var(--border-subtle);
}
kbd {
  background: var(--bg-elevated);
  border: 1px solid var(--border);
  border-radius: 4px;
  padding: 2px 6px;
  font-family: var(--font-mono);
  font-size: 11px;
}
.modal-wide {
  width: 740px;
}
.dup-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
}
.dup-bar {
  display: flex;
  align-items: center;
  gap: 8px;
}
.dup-err {
  color: var(--diff-red);
  font-size: 12px;
  padding: 6px 10px;
  border-radius: 6px;
  background: var(--diff-red-bg);
}
.dup-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.dup-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 28px 12px;
  color: var(--text-secondary);
}
.dup-groups {
  display: flex;
  flex-direction: column;
  gap: 10px;
  max-height: 430px;
  overflow-y: auto;
}
.dup-group-card {
  border: 1px solid var(--border);
  border-radius: 8px;
  background: var(--bg-surface);
  overflow: hidden;
}
.dup-group-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 10px;
  background: var(--bg-elevated);
  border-bottom: 1px solid var(--border-subtle);
}
.dup-sha {
  font-size: 11px;
  color: var(--text-muted);
}
.dup-paths {
  display: flex;
  flex-direction: column;
}
.dup-path-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-subtle);
}
.dup-path-row:last-child {
  border-bottom: none;
}
.dup-path-text {
  font-size: 11.5px;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  flex: 1;
}
.dup-path-actions {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}
</style>

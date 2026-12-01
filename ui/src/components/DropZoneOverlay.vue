<script setup lang="ts">
import { computed } from 'vue';
import Icon from './Icon.vue';
import { activeLocale } from '../i18n';

export type DropOverlayMode = 'split' | 'dual' | 'merge';
export type DropSide = 'left' | 'right';

const props = defineProps<{
  visible: boolean;
  mode: DropOverlayMode;
  hoverSide: DropSide | null;
  itemNames: string[];
  itemCount: number;
  activeTabLabel: string;
  currentLeftName?: string;
  currentRightName?: string;
  isGitActive?: boolean;
}>();

const isEn = computed(() => activeLocale.value === 'en-US');

const primaryItemLabel = computed(() => {
  if (props.itemNames.length > 0) return props.itemNames[0];
  return isEn.value ? 'Dragged item' : '待放入的文件 / 文件夹';
});

const dualLeftPreview = computed(() => props.itemNames[0] || (isEn.value ? 'Item 1 (Left)' : '项目 1 (左侧)'));
const dualRightPreview = computed(() => props.itemNames[1] || (isEn.value ? 'Item 2 (Right)' : '项目 2 (右侧)'));

const mergePreviews = computed(() => [
  { tag: 'LEFT', name: props.itemNames[0] || (isEn.value ? 'File 1' : '文件 1'), cls: 'left' },
  { tag: 'BASE', name: props.itemNames[1] || (isEn.value ? 'File 2' : '文件 2'), cls: 'base' },
  { tag: 'RIGHT', name: props.itemNames[2] || (isEn.value ? 'File 3' : '文件 3'), cls: 'right' },
]);
</script>

<template>
  <Transition name="dz-fade">
    <div v-if="visible" class="dz-root" aria-hidden="true">
      <!-- Top Drag Context Banner -->
      <div class="dz-top-pill">
        <span class="dz-context-badge">{{ activeTabLabel }}</span>
        <span class="dz-divider">·</span>
        <span v-if="mode === 'split'" class="dz-filename" :title="primaryItemLabel">
          {{ isEn ? 'Dragging:' : '正在拖入：' }}<strong>{{ primaryItemLabel }}</strong>
        </span>
        <span v-else-if="mode === 'dual'" class="dz-filename">
          {{ isEn ? `Dragging ${Math.max(2, itemCount)} items` : `正在拖入 ${Math.max(2, itemCount)} 个项目` }}
        </span>
        <span v-else class="dz-filename">
          {{ isEn ? `Dragging ${Math.max(3, itemCount)} items` : `正在拖入 ${Math.max(3, itemCount)} 个文件` }}
        </span>
      </div>

      <!-- MODE 1: Split Left / Right Drop Targets (1 item) -->
      <div v-if="mode === 'split'" class="dz-split-grid">
        <!-- Left Half (Cobalt / Indigo Glow) -->
        <div class="dz-half dz-left" :class="{ active: hoverSide === 'left' }">
          <div class="dz-half-inner">
            <div class="dz-icon-ring left">
              <Icon name="arrowLeft" :size="28" />
            </div>
            <div class="dz-half-title">
              {{ isEn ? '◀ Drop to Left Side' : '◀ 放入左侧 (Left)' }}
            </div>
            <div class="dz-half-file" :title="primaryItemLabel">
              <Icon name="file" :size="14" />
              <span>{{ primaryItemLabel }}</span>
            </div>
            <div class="dz-half-hint">
              <template v-if="isGitActive">
                {{ isEn ? 'Drop a folder to switch Git repository' : '放入文件夹以切换当前 Git 仓库' }}
              </template>
              <template v-else-if="currentLeftName">
                {{ isEn ? `Replace Left: ${currentLeftName}` : `将替换当前左侧：${currentLeftName}` }}
              </template>
              <template v-else-if="currentRightName">
                {{ isEn ? `Compare with Right: ${currentRightName}` : `立即与右侧「${currentRightName}」开始对比` }}
              </template>
              <template v-else>
                {{ isEn ? 'Place as Left side source' : '作为左侧源文件载入对比视图' }}
              </template>
            </div>
          </div>
        </div>

        <!-- Right Half (Emerald / Teal Glow) -->
        <div class="dz-half dz-right" :class="{ active: hoverSide === 'right' }">
          <div class="dz-half-inner">
            <div class="dz-icon-ring right">
              <Icon name="arrowRight" :size="28" />
            </div>
            <div class="dz-half-title">
              {{ isEn ? 'Drop to Right Side ▶' : '放入右侧 (Right) ▶' }}
            </div>
            <div class="dz-half-file" :title="primaryItemLabel">
              <Icon name="file" :size="14" />
              <span>{{ primaryItemLabel }}</span>
            </div>
            <div class="dz-half-hint">
              <template v-if="isGitActive">
                {{ isEn ? 'Drop a folder to switch Git repository' : '放入文件夹以切换当前 Git 仓库' }}
              </template>
              <template v-else-if="currentRightName">
                {{ isEn ? `Replace Right: ${currentRightName}` : `将替换当前右侧：${currentRightName}` }}
              </template>
              <template v-else-if="currentLeftName">
                {{ isEn ? `Compare with Left: ${currentLeftName}` : `立即与左侧「${currentLeftName}」开始对比` }}
              </template>
              <template v-else>
                {{ isEn ? 'Place as Right side target' : '作为右侧目标文件载入对比视图' }}
              </template>
            </div>
          </div>
        </div>
      </div>

      <!-- MODE 2: Dual Instant Compare Badge (2 items) -->
      <div v-else-if="mode === 'dual'" class="dz-center-stage">
        <div class="dz-center-card dual">
          <div class="dz-center-icon dual">
            <Icon name="swap" :size="30" />
          </div>
          <div class="dz-center-title">
            {{ isEn ? 'Release to Compare 2 Items Side-by-Side (Left ⇄ Right)' : '释放以立即并排对比 2 个项目 (左 ⇄ 右)' }}
          </div>
          <div class="dz-pair-row">
            <div class="dz-pair-chip left" :title="dualLeftPreview">
              <span class="dz-chip-tag left">L</span>
              <span class="dz-chip-text">{{ dualLeftPreview }}</span>
            </div>
            <span class="dz-pair-arrow">⇄</span>
            <div class="dz-pair-chip right" :title="dualRightPreview">
              <span class="dz-chip-tag right">R</span>
              <span class="dz-chip-text">{{ dualRightPreview }}</span>
            </div>
          </div>
          <div class="dz-center-sub">
            {{ isEn ? 'Auto-detects text, folder, image, table, or binary compare mode' : '自动识别文本、文件夹、图片、表格或十六进制类型并立即展开对比' }}
          </div>
        </div>
      </div>

      <!-- MODE 3: 3-Way Merge Badge (3+ items) -->
      <div v-else class="dz-center-stage">
        <div class="dz-center-card merge">
          <div class="dz-center-icon merge">
            <Icon name="textMerge" :size="30" />
          </div>
          <div class="dz-center-title">
            {{ isEn ? 'Release to Open 3-Way Merge (Left / Base / Right)' : '释放以开启三路文本合并 (左 / 基准 / 右)' }}
          </div>
          <div class="dz-pair-row">
            <div v-for="item in mergePreviews" :key="item.tag" class="dz-pair-chip" :class="item.cls" :title="item.name">
              <span class="dz-chip-tag" :class="item.cls">{{ item.tag }}</span>
              <span class="dz-chip-text">{{ item.name }}</span>
            </div>
          </div>
          <div class="dz-center-sub">
            {{ isEn ? 'Populates Left, Base, and Right panes automatically' : '自动填入左侧、基准与右侧三路文件并计算合并结果' }}
          </div>
        </div>
      </div>
    </div>
  </Transition>
</template>

<style scoped>
.dz-fade-enter-active,
.dz-fade-leave-active {
  transition: opacity 0.14s ease;
}
.dz-fade-enter-from,
.dz-fade-leave-to {
  opacity: 0;
}

.dz-root {
  position: fixed;
  inset: 0;
  z-index: 950;
  pointer-events: none;
  display: flex;
  flex-direction: column;
  padding: 20px 24px 24px;
  gap: 16px;
  background: var(--dz-scrim);
  backdrop-filter: blur(6px);
}

.dz-top-pill {
  align-self: center;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 6px 16px;
  border-radius: 999px;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  box-shadow: var(--shadow-modal);
  color: var(--text-primary);
  font-size: 12.5px;
  max-width: min(760px, 90vw);
}
.dz-context-badge {
  font-size: 11px;
  font-weight: 700;
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--accent-soft);
  color: var(--accent);
  flex-shrink: 0;
}
.dz-divider {
  color: var(--text-muted);
}
.dz-filename {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-secondary);
}
.dz-filename strong {
  color: var(--text-primary);
  font-family: var(--font-mono);
  font-size: 12px;
}

/* Split Left / Right Drop Targets */
.dz-split-grid {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 18px;
}

.dz-half {
  border-radius: 16px;
  border: 2px dashed var(--border-strong);
  background: var(--dz-card-bg);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 28px;
  transition:
    transform 0.16s cubic-bezier(0.2, 0.8, 0.2, 1),
    border-color 0.16s ease,
    background 0.16s ease,
    box-shadow 0.16s ease;
}

.dz-half.dz-left.active {
  border-style: solid;
  border-color: var(--dz-left-accent);
  background: var(--dz-left-active-bg);
  box-shadow: var(--dz-left-active-shadow);
  transform: scale(1.008);
}

.dz-half.dz-right.active {
  border-style: solid;
  border-color: var(--dz-right-accent);
  background: var(--dz-right-active-bg);
  box-shadow: var(--dz-right-active-shadow);
  transform: scale(1.008);
}

.dz-half-inner {
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
  gap: 12px;
  max-width: 360px;
}

.dz-icon-ring {
  width: 64px;
  height: 64px;
  border-radius: 18px;
  display: flex;
  align-items: center;
  justify-content: center;
  transition: transform 0.16s ease, background 0.16s ease;
}
.dz-icon-ring.left {
  background: var(--dz-left-ring-bg);
  color: var(--dz-left-accent);
}
.dz-icon-ring.right {
  background: var(--dz-right-ring-bg);
  color: var(--dz-right-accent);
}
.dz-half.active .dz-icon-ring {
  transform: scale(1.08);
}

.dz-half-title {
  font-size: 18px;
  font-weight: 700;
  letter-spacing: -0.01em;
  color: var(--text-primary);
}
.dz-half.dz-left.active .dz-half-title {
  color: var(--dz-left-title);
}
.dz-half.dz-right.active .dz-half-title {
  color: var(--dz-right-title);
}

.dz-half-file {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  max-width: 100%;
  padding: 5px 12px;
  border-radius: 8px;
  background: var(--bg-panel);
  border: 1px solid var(--border);
  font-family: var(--font-mono);
  font-size: 12px;
  color: var(--text-primary);
}
.dz-half-file span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dz-half-hint {
  font-size: 12.5px;
  color: var(--text-secondary);
  line-height: 1.5;
}

/* Centered Dual & Merge Cards */
.dz-center-stage {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
}

.dz-center-card {
  width: min(620px, 90vw);
  padding: 34px 40px;
  border-radius: 18px;
  background: var(--bg-panel);
  border: 2px solid var(--accent);
  box-shadow:
    0 0 0 5px var(--accent-soft),
    var(--shadow-modal);
  display: flex;
  flex-direction: column;
  align-items: center;
  text-align: center;
  gap: 14px;
}
.dz-center-card.merge {
  border-color: var(--diff-purple);
  box-shadow:
    0 0 0 5px var(--diff-purple-bg),
    var(--shadow-modal);
}

.dz-center-icon {
  width: 62px;
  height: 62px;
  border-radius: 16px;
  display: flex;
  align-items: center;
  justify-content: center;
}
.dz-center-icon.dual {
  background: var(--accent-soft);
  color: var(--accent);
}
.dz-center-icon.merge {
  background: var(--diff-purple-bg);
  color: var(--diff-purple);
}

.dz-center-title {
  font-size: 17px;
  font-weight: 700;
  color: var(--text-primary);
}

.dz-pair-row {
  display: flex;
  align-items: center;
  justify-content: center;
  flex-wrap: wrap;
  gap: 10px;
  max-width: 100%;
}

.dz-pair-arrow {
  font-size: 16px;
  font-weight: 700;
  color: var(--accent);
}

.dz-pair-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 5px 11px;
  border-radius: 8px;
  background: var(--bg-surface);
  border: 1px solid var(--border);
  max-width: 240px;
}
.dz-chip-tag {
  font-size: 10px;
  font-weight: 700;
  padding: 1px 6px;
  border-radius: 4px;
  flex-shrink: 0;
}
.dz-chip-tag.left {
  background: var(--diff-blue-bg);
  color: var(--diff-blue);
}
.dz-chip-tag.base {
  background: var(--diff-amber-bg);
  color: var(--diff-amber);
}
.dz-chip-tag.right {
  background: var(--diff-green-bg);
  color: var(--diff-green);
}
.dz-chip-text {
  font-family: var(--font-mono);
  font-size: 12px;
  color: var(--text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.dz-center-sub {
  font-size: 12.5px;
  color: var(--text-secondary);
}
</style>

<script setup lang="ts">
defineProps<{
  name: string;
  size?: number;
}>();
</script>

<template>
  <svg
    :width="size || 15"
    :height="size || 15"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-width="1.9"
    stroke-linecap="round"
    stroke-linejoin="round"
    class="cd-icon"
    aria-hidden="true"
  >
    <template v-if="name === 'home'">
      <path d="M3 10.5L12 3l9 7.5" />
      <path d="M5 9.5V20h14V9.5" />
    </template>
    <template v-else-if="name === 'folder'">
      <path d="M3 6.5A2.5 2.5 0 0 1 5.5 4H10l2 2.5h6.5A2.5 2.5 0 0 1 21 9v8.5a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17.5v-11z" />
    </template>
    <template v-else-if="name === 'folderCompare'">
      <path d="M2 7a2 2 0 0 1 2-2h4l1.5 2H11v11H4a2 2 0 0 1-2-2V7z" />
      <path d="M13 7h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-7V7z" />
      <path d="M12 4v16" stroke-dasharray="2 2" />
    </template>
    <template v-else-if="name === 'folderSync'">
      <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v2" />
      <path d="M3 7v10a2 2 0 0 0 2 2h5" />
      <path d="M14 17h7m0 0-2.5-2.5M21 17l-2.5 2.5" />
      <path d="M21 13h-7m0 0 2.5-2.5M14 13l2.5 2.5" />
    </template>
    <template v-else-if="name === 'folderMerge'">
      <path d="M3 6.5A2 2 0 0 1 5 4.5h3.5l1.5 2H19a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-11z" />
      <path d="M8 10v2.5c0 2 4 2 4 4.5M16 10v2.5c0 2-4 2-4 4.5M12 9.5V17" />
    </template>
    <template v-else-if="name === 'patchApply'">
      <path d="M6 3h8l4 4v14H6z" />
      <path d="M14 3v4h4" />
      <path d="M9 12h6M12 9v6M9 17.5h6" />
    </template>
    <template v-else-if="name === 'textCompare'">
      <rect x="3" y="3" width="8" height="18" rx="1.5" />
      <rect x="13" y="3" width="8" height="18" rx="1.5" />
      <path d="M5.5 8h3M5.5 12h3M15.5 8h3M15.5 12h3M15.5 16h2" />
    </template>
    <template v-else-if="name === 'textMerge'">
      <circle cx="6" cy="5" r="2.2" />
      <circle cx="18" cy="5" r="2.2" />
      <circle cx="12" cy="19" r="2.2" />
      <path d="M6 7.5v2.5c0 3 6 3 6 6.5M18 7.5v2.5c0 3-6 3-6 6.5M12 5v11.5" />
    </template>
    <template v-else-if="name === 'tableCompare'">
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="M3 9.5h18M3 14.5h18M9.5 4v16M15 4v16" />
    </template>
    <template v-else-if="name === 'hexCompare'">
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="M7 9h2v6H7zM11.5 9l3 6m0-6-3 6M17 9v6" />
    </template>
    <template v-else-if="name === 'pictureCompare'">
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <circle cx="8.5" cy="9.5" r="1.5" />
      <path d="m21 16-5-5-4 4-2.5-2.5L3 19" />
    </template>
    <template v-else-if="name === 'gitCompare' || name === 'gitBranch'">
      <circle cx="6" cy="6" r="2.5" />
      <circle cx="18" cy="6" r="2.5" />
      <circle cx="6" cy="18" r="2.5" />
      <path d="M6 8.5v7M18 8.5v1a4.5 4.5 0 0 1-4.5 4.5H9.5" />
    </template>
    <template v-else-if="name === 'clipboard'">
      <rect x="8" y="2.5" width="8" height="3.5" rx="1" />
      <path d="M8 4H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2h-2" />
      <path d="M8 11h8M8 15h6" />
    </template>
    <template v-else-if="name === 'duplicate' || name === 'copy'">
      <rect x="8" y="8" width="12" height="12" rx="2" />
      <path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" />
    </template>
    <template v-else-if="name === 'file'">
      <path d="M6 3h8l4 4v14H6z" />
      <path d="M14 3v4h4" />
    </template>
    <template v-else-if="name === 'archive'">
      <rect x="4" y="3" width="16" height="18" rx="2" />
      <path d="M12 3v18M10 7h4M10 11h4M10 15h4" />
    </template>
    <template v-else-if="name === 'swap'">
      <path d="M7 16H3m0 0 3-3m-3 3 3 3M17 8h4m0 0-3-3m3 3-3 3M3 8h11M10 16h11" />
    </template>
    <template v-else-if="name === 'refresh'">
      <path d="M20 11a8 8 0 1 0 2 5.3" />
      <path d="M20 4v7h-7" />
    </template>
    <template v-else-if="name === 'save'">
      <path d="M5 3h11l3 3v15H5z" />
      <path d="M8 3v6h7V3M8 21v-7h8v7" />
    </template>
    <template v-else-if="name === 'arrowRight'">
      <path d="M5 12h14m-6-6 6 6-6 6" />
    </template>
    <template v-else-if="name === 'arrowLeft'">
      <path d="M19 12H5m6-6-6 6 6 6" />
    </template>
    <template v-else-if="name === 'arrowUp'">
      <path d="M12 19V5m-6 6 6-6 6 6" />
    </template>
    <template v-else-if="name === 'arrowDown'">
      <path d="M12 5v14m-6-6 6 6 6-6" />
    </template>
    <template v-else-if="name === 'search'">
      <circle cx="11" cy="11" r="7" />
      <path d="m20 20-3.5-3.5" />
    </template>
    <template v-else-if="name === 'settings'">
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
    </template>
    <template v-else-if="name === 'sliders'">
      <path d="M4 6h16M4 12h16M4 18h16" />
      <circle cx="9" cy="6" r="2" fill="currentColor" />
      <circle cx="15" cy="12" r="2" fill="currentColor" />
      <circle cx="11" cy="18" r="2" fill="currentColor" />
    </template>
    <template v-else-if="name === 'trash'">
      <path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3" />
    </template>
    <template v-else-if="name === 'download' || name === 'export'">
      <path d="M12 4v11m0 0-4-4m4 4 4-4M4 19h16" />
    </template>
    <template v-else-if="name === 'plus'">
      <path d="M12 5v14M5 12h14" />
    </template>
    <template v-else-if="name === 'close'">
      <path d="M6 6l12 12M18 6 6 18" />
    </template>
    <template v-else-if="name === 'play'">
      <polygon points="6 4 20 12 6 20 6 4" fill="currentColor" stroke="none" />
    </template>
    <template v-else-if="name === 'sparkle'">
      <path d="M12 3l2.2 6.8L21 12l-6.8 2.2L12 21l-2.2-6.8L3 12l6.8-2.2z" />
    </template>
    <template v-else-if="name === 'pin'">
      <path d="M12 17v5M9 3h6l-1 6 3 3v2H7v-2l3-3z" />
    </template>
    <template v-else-if="name === 'sun'">
      <circle cx="12" cy="12" r="4" />
      <path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
    </template>
    <template v-else-if="name === 'moon'">
      <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
    </template>
    <template v-else-if="name === 'leaf'">
      <path d="M11 20A7 7 0 0 1 9.8 6.1C15.5 5 17 4.48 19 2c1 2 2 4.18 2 8 0 5.5-4.78 10-10 10z" />
      <path d="M2 21c0-3 1.85-5.36 5.08-6C9.5 14.52 12 13 13 12" />
    </template>
    <template v-else-if="name === 'globe'">
      <circle cx="12" cy="12" r="9" />
      <path d="M3 12h18M12 3a13 13 0 0 1 0 18M12 3a13 13 0 0 0 0 18" />
    </template>
    <template v-else-if="name === 'chevronRight'">
      <path d="m9 6 6 6-6 6" />
    </template>
    <template v-else-if="name === 'chevronDown'">
      <path d="m6 9 6 6 6-6" />
    </template>
    <template v-else-if="name === 'check'">
      <path d="m5 13 4 4L19 7" />
    </template>
    <template v-else-if="name === 'edit'">
      <path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z" />
    </template>
    <template v-else-if="name === 'update'">
      <circle cx="12" cy="12" r="9" />
      <path d="M12 16V8m-3.5 3.5L12 8l3.5 3.5" />
    </template>
    <template v-else-if="name === 'externalLink'">
      <path d="M15 4h5v5M10 14 20 4M18 13v6a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
    </template>
    <template v-else-if="name === 'keyboard'">
      <rect x="2" y="5" width="20" height="14" rx="2" />
      <path d="M6 9h.01M10 9h.01M14 9h.01M18 9h.01M6 13h.01M10 13h.01M14 13h.01M18 13h.01M8 16h8" />
    </template>
    <template v-else>
      <circle cx="12" cy="12" r="8" />
    </template>
  </svg>
</template>

<style scoped>
.cd-icon {
  display: inline-block;
  flex-shrink: 0;
  vertical-align: middle;
}
</style>

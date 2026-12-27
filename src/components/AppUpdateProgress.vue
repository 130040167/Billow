<script setup lang="ts">
import { computed } from 'vue'
import { formatBytes } from '../lib/format'
import { tr } from '../lib/i18n'
import { useStore } from '../lib/store'

const update = useStore().appUpdate
const status = update.status
const percent = computed(() => update.total.value
  ? Math.min(100, Math.round(update.downloaded.value / update.total.value * 100)) : null)
const showProgress = computed(() => status.value === 'downloading' || status.value === 'installing')
const progressLabel = computed(() => {
  if (status.value === 'installing') return tr('正在安装…')
  if (update.total.value && percent.value !== null) {
    return `${formatBytes(update.downloaded.value)} / ${formatBytes(update.total.value)} (${percent.value}%)`
  }
  if (update.downloaded.value > 0) return formatBytes(update.downloaded.value)
  return tr('正在连接下载…')
})
</script>

<template>
  <div v-if="showProgress" class="update-progress" data-testid="app-update-progress">
    <div
      class="update-progress-track"
      role="progressbar"
      :aria-label="tr('更新下载进度')"
      aria-valuemin="0"
      aria-valuemax="100"
      :aria-valuenow="status === 'downloading' && percent !== null ? percent : undefined"
      :aria-valuetext="progressLabel"
    >
      <div
        class="update-progress-fill"
        :class="{ indeterminate: status === 'installing' || percent === null }"
        :style="status === 'downloading' && percent !== null ? { width: percent + '%' } : undefined"
      />
    </div>
    <span class="update-progress-text mono muted">{{ progressLabel }}</span>
  </div>
</template>

<style scoped>
.update-progress {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 0 var(--space-4) var(--space-3);
}
.update-progress-track {
  position: relative;
  height: 6px;
  border-radius: var(--radius-pill);
  background: var(--sunken);
  overflow: hidden;
}
.update-progress-fill {
  height: 100%;
  border-radius: var(--radius-pill);
  background: var(--accent);
  transition: width 160ms var(--ease);
}
.update-progress-fill.indeterminate {
  width: 38%;
  animation: update-progress-slide 1.2s ease-in-out infinite;
}
.update-progress-text {
  font-size: var(--text-xs);
  font-variant-numeric: tabular-nums;
}
@keyframes update-progress-slide {
  0% { transform: translateX(-100%); }
  100% { transform: translateX(300%); }
}
@media (prefers-reduced-motion: reduce) {
  .update-progress-fill { transition: none; }
  .update-progress-fill.indeterminate {
    width: 100%;
    opacity: 0.65;
    animation: none;
  }
}
</style>

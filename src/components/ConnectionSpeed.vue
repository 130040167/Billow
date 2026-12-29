<script setup lang="ts">
import { computed } from 'vue'
import { formatSpeed } from '../lib/format'
import { tr } from '../lib/i18n'

const props = defineProps<{ down: number; up: number; inline?: boolean }>()
const downText = computed(() => props.down >= 1 ? formatSpeed(props.down) : '')
const upText = computed(() => props.up >= 1 ? formatSpeed(props.up) : '')
const dual = computed(() => Boolean(downText.value && upText.value))
const label = computed(() => {
  if (dual.value) return tr('下载 {0} · 上传 {1}', { 0: downText.value, 1: upText.value })
  if (downText.value) return tr('下载 {0}', { 0: downText.value })
  if (upText.value) return tr('上传 {0}', { 0: upText.value })
  return tr('当前无活动传输')
})
</script>

<template>
  <span
    v-if="downText || upText"
    class="mono"
    :class="{ 'conn-speed-inline': inline, 'conn-speed-dual': dual && !inline }"
    :title="label"
    :aria-label="label"
    :data-testid="dual ? 'conn-speed-dual' : undefined"
  >
    <span v-if="downText" class="conn-rate-down">↓ {{ downText }}</span>
    <span v-if="upText" class="conn-rate-up">↑ {{ upText }}</span>
  </span>
  <span v-else-if="!inline" class="muted" :title="label">—</span>
</template>

<style scoped>
.conn-speed-dual {
  display: inline-flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 1px;
  line-height: 1.3;
  font-size: max(var(--font-min), 11px);
}
.conn-speed-inline {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex: none;
  white-space: nowrap;
}
.conn-rate-down {
  color: var(--data-down);
  font-weight: 570;
}
.conn-rate-up {
  color: var(--data-up);
}
</style>

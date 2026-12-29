<script setup lang="ts">
import { computed } from 'vue'
import { formatSpeed } from '../lib/format'
import { tr } from '../lib/i18n'

/** How fast a connection is right now, both ways together, which is also what the speed column sorts by. The two directions are in the tooltip. */
const props = defineProps<{ down: number; up: number }>()
const total = computed(() => props.down + props.up)
const label = computed(() => {
  const down = props.down >= 1 ? formatSpeed(props.down) : ''
  const up = props.up >= 1 ? formatSpeed(props.up) : ''
  if (down && up) return tr('下载 {0} · 上传 {1}', { 0: down, 1: up })
  if (down) return tr('下载 {0}', { 0: down })
  if (up) return tr('上传 {0}', { 0: up })
  return tr('当前无活动传输')
})
</script>

<template>
  <span class="conn-speed" :class="{ muted: total < 1 }" :title="label" :aria-label="label" role="img" data-testid="conn-speed">{{ total >= 1 ? formatSpeed(total) : '—' }}</span>
</template>

<style scoped>
.conn-speed {
  flex: none;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
</style>

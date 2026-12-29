<script setup lang="ts">
import { computed } from 'vue'
import type { LatencySpread } from '../lib/ui/visuals'

/** How a group's nodes are doing at a glance; the exact counts are in the group menu. */
const props = defineProps<{ spread: LatencySpread }>()
const parts = computed(() =>
  (['good', 'fair', 'poor', 'failed', 'untested'] as const)
    .map((tone) => ({ tone, count: props.spread[tone] }))
    .filter((part) => part.count > 0),
)
</script>

<template>
  <span class="latency-spread" aria-hidden="true" data-testid="latency-spread">
    <span v-for="part in parts" :key="part.tone" :class="part.tone" :style="{ flex: `${part.count} 1 0` }" />
  </span>
</template>

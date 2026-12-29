<script setup lang="ts">
import { computed } from 'vue'
import type { RecentResult } from './recent'

/** The last result of a tool on one line. An address too long for it loses its middle, never the time after it. */
const props = defineProps<{ recent: RecentResult }>()

/** Shown in full after the ellipsis: the end is what tells two addresses of one network apart. */
const TAIL = 7
const parts = computed(() => {
  const { address, text } = props.recent
  if (!address || address.length <= 2 * TAIL) return null
  return [address.slice(0, -TAIL), address.slice(-TAIL), text.slice(address.length)]
})
</script>

<template>
  <span class="tool-result" :class="{ split: parts }" :title="parts ? recent.address : undefined">
    <template v-if="parts"><span class="tool-result-head">{{ parts[0] }}</span><span>{{ parts[1] }}</span><span>{{ parts[2] }}</span></template>
    <template v-else>{{ recent.text }}</template>
  </span>
</template>

<style scoped>
.tool-result.split {
  display: inline-flex;
  min-width: 0;
  max-width: 100%;
  vertical-align: bottom;
}
.tool-result.split > span {
  flex: none;
  white-space: pre;
}
.tool-result.split > .tool-result-head {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>

<script setup lang="ts">
import type { NameParts } from '../lib/ui/nodeName'
import FlagText from './FlagText.vue'

defineProps<{ parts: NameParts }>()

// Most runs are ordinary text. Only regional-indicator pairs need FlagText's SVG assets.
const flagPair = /[\u{1f1e6}-\u{1f1ff}]{2}/u
</script>

<template>
  <span class="node-name-head">
    <slot />
    <template v-for="(part, index) in parts.head" :key="index">
      <mark v-if="part.hit"><FlagText :text="part.text" /></mark>
      <FlagText v-else-if="flagPair.test(part.text)" :text="part.text" />
      <template v-else>{{ part.text }}</template>
    </template>
  </span>
  <span v-if="parts.tail.length" class="node-name-tail">
    <template v-for="(part, index) in parts.tail" :key="index">
      <mark v-if="part.hit"><FlagText :text="part.text" /></mark>
      <FlagText v-else-if="flagPair.test(part.text)" :text="part.text" />
      <template v-else>{{ part.text }}</template>
    </template>
  </span>
  <span v-if="parts.omitted" class="sr-only">{{ parts.omitted }}</span>
</template>

<style scoped>
/* Preserve the line number as the head yields space to the tail. */
.node-name-head,
.node-name-tail {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: pre;
}
.node-name-tail {
  flex: none;
  max-width: 65%;
}
</style>

<script setup lang="ts">
import type { NameParts } from '../lib/ui/nodeName'
import FlagText from './FlagText.vue'

defineProps<{ parts: NameParts }>()
</script>

<template>
  <span class="node-name-head">
    <slot />
    <template v-for="(part, index) in parts.head" :key="index">
      <mark v-if="part.hit"><FlagText :text="part.text" /></mark><FlagText v-else :text="part.text" />
    </template>
  </span>
  <span v-if="parts.tail.length" class="node-name-tail">
    <template v-for="(part, index) in parts.tail" :key="index">
      <mark v-if="part.hit"><FlagText :text="part.text" /></mark><FlagText v-else :text="part.text" />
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

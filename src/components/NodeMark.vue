<script setup lang="ts">
import { computed } from 'vue'
import { nodeVisual } from '../lib/ui/visuals'
import Icon from './Icon.vue'
import RegionFlag from './RegionFlag.vue'

/** The flag of a server's region, or a glyph when the name carries none. Decorative: the name says the same. */
const props = withDefaults(defineProps<{ name: string; size?: number }>(), { size: 20 })
const visual = computed(() => nodeVisual(props.name))
</script>

<template>
  <span class="node-mark" aria-hidden="true">
    <RegionFlag v-if="visual.region" :region="visual.region" :size="size" />
    <span v-else class="node-mark-glyph" :class="`tone-${visual.tone}`" :style="{ width: `${size}px`, height: `${size}px` }">
      <Icon :name="visual.glyph" :size="Math.round(size * 0.64)" :stroke="2" />
    </span>
  </span>
</template>

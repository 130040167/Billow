<script setup lang="ts">
import { computed } from 'vue'
import { nodeVisual } from '../lib/ui/visuals'
import Icon from './Icon.vue'

/** Policy or server glyph (built-in actions keep their own icon; ordinary servers use a neutral globe). */
const props = withDefaults(defineProps<{ name: string; size?: number }>(), { size: 20 })
const visual = computed(() => nodeVisual(props.name))
const glyph = computed(() => (visual.value.region ? 'globe' : visual.value.glyph))
const tone = computed(() => (visual.value.region ? 'neutral' : visual.value.tone))
</script>

<template>
  <span class="node-mark" aria-hidden="true">
    <span class="node-mark-glyph" :class="`tone-${tone}`" :style="{ width: `${size}px`, height: `${size}px` }">
      <Icon :name="glyph" :size="Math.round(size * 0.64)" :stroke="2" />
    </span>
  </span>
</template>

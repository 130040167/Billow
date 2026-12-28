<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import Icon from './Icon.vue'

const props = withDefaults(
  defineProps<{
    /** Config `proxy-groups[].icon`; already limited to http(s) and image data. */
    icon?: string | null
    /** Kernel group type, used to pick the built-in fallback glyph. */
    type?: string
    size?: number
    /** Show the config's own image only: no glyph or gap while it loads or when it fails. */
    customOnly?: boolean
  }>(),
  { icon: null, type: '', size: 24, customOnly: false },
)

// A remote icon can fail at any time (offline, hot-link protection). One failure
// falls back for this URL; a new URL gets a fresh attempt so config updates swap (R33).
const broken = ref(false)
// Until the image actually paints, keep the glyph visible so a slow host never leaves a blank tile.
const ready = ref(false)
watch(
  () => props.icon,
  () => {
    broken.value = false
    ready.value = false
  },
)

function onLoad(event: Event) {
  const img = event.target as HTMLImageElement
  if (img.naturalWidth > 0) ready.value = true
  else broken.value = true
}

const source = computed(() => (props.icon && !broken.value ? props.icon : null))

/** The fallback still names the group kind instead of showing an empty box. */
function glyph(type: string): string {
  const key = type.trim().toLowerCase()
  if (key === 'select' || key === 'selector') return 'route'
  if (key === 'relay') return 'layers'
  if (key === 'url-test' || key === 'urltest') return 'url-test'
  if (key === 'fallback') return 'fallback'
  if (key === 'load-balance' || key === 'loadbalance') return 'load-balance'
  if (key === 'smart') return 'sparkles'
  return 'globe'
}

const fallback = computed(() => glyph(props.type))
const glyphSize = computed(() => Math.max(12, Math.round(props.size * 0.7)))
</script>

<template>
  <span v-if="source || !customOnly" class="group-icon" :class="{ pending: customOnly && !ready }" :style="{ width: `${size}px`, height: `${size}px` }" aria-hidden="true">
    <img
      v-if="source"
      :key="source"
      class="group-icon-img"
      :src="source"
      :width="size"
      :height="size"
      :class="{ ready }"
      :loading="customOnly ? 'eager' : 'lazy'"
      decoding="async"
      alt=""
      aria-hidden="true"
      @load="onLoad"
      @error="broken = true"
    />
    <Icon v-if="!customOnly && (!source || !ready)" :name="fallback" :size="glyphSize" />
  </span>
</template>

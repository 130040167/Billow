<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { BRAND_LOGOS, type BrandLogo } from '../lib/ui/brandLogos'
import { groupVisual } from '../lib/ui/visuals'
import Icon from './Icon.vue'
import RegionFlag from './RegionFlag.vue'

/** Icon tile of a proxy group: the config's own image, a known service's logo, or a sign for its purpose, region or type. */
const props = withDefaults(defineProps<{ name: string; type?: string; icon?: string | null; size?: number }>(), {
  type: '',
  icon: null,
  size: 36,
})
const visual = computed(() => groupVisual(props.name, props.type))
const logo = computed<BrandLogo | null>(() => (visual.value.brand ? BRAND_LOGOS[visual.value.brand] : null))

// A remote image may be slow or fail at any time; the built-in sign stays until it has painted.
const state = ref<'loading' | 'ready' | 'broken'>('loading')
watch(() => props.icon, () => { state.value = 'loading' })
function onLoad(event: Event) {
  state.value = (event.target as HTMLImageElement).naturalWidth > 0 ? 'ready' : 'broken'
}
const image = computed(() => (props.icon && state.value !== 'broken' ? props.icon : null))
</script>

<template>
  <span
    class="group-mark"
    :class="image && state === 'ready' ? 'custom' : logo ? 'brand-logo' : `tone-${visual.tone}`"
    :style="{ width: `${size}px`, height: `${size}px` }"
    aria-hidden="true"
  >
    <img v-if="image" :key="image" class="group-mark-img" :class="{ ready: state === 'ready' }" :src="image" decoding="async" alt="" @load="onLoad" @error="state = 'broken'" />
    <template v-if="!image || state !== 'ready'">
      <svg v-if="logo" viewBox="0 0 24 24" :width="Math.round(size * 0.56)" :height="Math.round(size * 0.56)" :fill="logo.color ?? 'currentColor'" :data-brand="visual.brand">
        <path :d="logo.path" />
      </svg>
      <RegionFlag v-else-if="visual.region" :region="visual.region" :size="Math.round(size * 0.6)" />
      <Icon v-else :name="visual.glyph" :size="Math.round(size * 0.5)" :stroke="1.9" />
    </template>
  </span>
</template>

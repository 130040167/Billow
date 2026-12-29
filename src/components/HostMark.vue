<script setup lang="ts">
import { computed } from 'vue'
import { BRAND_LOGOS, type BrandLogo } from '../lib/ui/brandLogos'
import { hostVisual } from '../lib/ui/visuals'

/** Tells destinations apart while scanning a list: the service's logo, else the site's first letter. Nothing is fetched. */
const props = withDefaults(defineProps<{ host: string; size?: number }>(), { size: 24 })
const visual = computed(() => hostVisual(props.host))
const logo = computed<BrandLogo | null>(() => (visual.value.brand ? BRAND_LOGOS[visual.value.brand] : null))
</script>

<template>
  <span class="host-mark" :class="logo ? 'brand-logo' : `tone-${visual.tone}`" :style="{ width: `${size}px`, height: `${size}px` }" aria-hidden="true">
    <svg v-if="logo" viewBox="0 0 24 24" :width="Math.round(size * 0.58)" :height="Math.round(size * 0.58)" :fill="logo.color ?? 'currentColor'" :data-brand="visual.brand">
      <path :d="logo.path" />
    </svg>
    <svg v-else viewBox="0 0 24 24" :width="size" :height="size"><text x="12" y="16.2" text-anchor="middle">{{ visual.letter }}</text></svg>
  </span>
</template>

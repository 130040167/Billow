<script setup lang="ts">
import { computed } from 'vue'
import { flagAssetUrl, splitFlagSegments } from '../lib/ui/flags'

const props = defineProps<{ text: string }>()
const segments = computed(() =>
  splitFlagSegments(props.text).map((segment) =>
    segment.type === 'flag'
      ? { ...segment, url: flagAssetUrl(segment.code) }
      : segment,
  ),
)
</script>

<template>
  <template v-for="(segment, index) in segments" :key="index">
    <span
      v-if="segment.type === 'flag' && segment.url"
      class="flag-emoji"
      role="img"
      :aria-label="segment.text"
      ><img class="flag-emoji-image" :src="segment.url" alt="" aria-hidden="true" /><span
        class="flag-emoji-text"
        aria-hidden="true"
        >{{ segment.text }}</span
      ></span
    ><template v-else>{{ segment.text }}</template>
  </template>
</template>

<style scoped>
.flag-emoji {
  display: inline-block;
  position: relative;
  width: 1.333em;
  height: 1em;
  line-height: 1em;
  vertical-align: -0.14em;
  border-radius: 1.5px;
  box-shadow: 0 0 0 0.5px rgb(0 0 0 / 0.14);
  flex: none;
  overflow: hidden;
}
.flag-emoji-image {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: contain;
}
.flag-emoji-text {
  position: absolute;
  width: 1px;
  height: 1px;
  padding: 0;
  margin: -1px;
  overflow: hidden;
  clip: rect(0, 0, 0, 0);
  white-space: nowrap;
  border: 0;
}
</style>
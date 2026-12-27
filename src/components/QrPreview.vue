<script setup lang="ts">
const props = defineProps<{ size: number; path: string; label: string }>()

// Keep modules on whole pixels on low-density displays. Avoid shrinking a
// dense code to a single pixel per module when there is room for more.
function previewPadding(side: number) {
  const scale = Math.floor((side - 12) / props.size)
  return scale < 2 ? '12px' : (side - scale * props.size) / 2 + 'px'
}
</script>

<template>
  <svg
    class="qr-preview"
    :style="{ '--qr-padding': previewPadding(224), '--qr-small-padding': previewPadding(196) }"
    :viewBox="'0 0 ' + size + ' ' + size"
    role="img"
    :aria-label="label"
    shape-rendering="crispEdges"
  >
    <rect width="100%" height="100%" fill="#ffffff" />
    <path :d="path" fill="#000000" />
  </svg>
</template>

<style scoped>
.qr-preview {
  display: block;
  width: min(224px, 100%);
  height: auto;
  aspect-ratio: 1;
  padding: 12px;
  border-radius: 12px;
  background: #fff;
}

@media (max-resolution: 1.25dppx) {
  .qr-preview {
    padding: var(--qr-padding);
  }
}

@media (max-height: 680px) {
  .qr-preview {
    width: min(196px, 100%);
  }
}

@media (max-height: 680px) and (max-resolution: 1.25dppx) {
  .qr-preview {
    padding: var(--qr-small-padding);
  }
}
</style>

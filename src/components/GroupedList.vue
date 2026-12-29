<script setup lang="ts">
import { useId } from 'vue'

/**
 * A rounded group of rows on the canvas, with an optional caption above and a
 * note below. Holds `ListRow`; hairlines between rows come from the group.
 */
defineProps<{
  title?: string
  footnote?: string
}>()

const headingId = useId()
</script>

<template>
  <section class="grouped-list" :aria-labelledby="title ? headingId : undefined">
    <header v-if="title || $slots.action" class="grouped-list-head">
      <h2 v-if="title" :id="headingId">{{ title }}</h2>
      <div v-if="$slots.action" class="grouped-list-action"><slot name="action" /></div>
    </header>
    <div class="grouped-list-body">
      <slot />
    </div>
    <p v-if="footnote || $slots.footnote" class="grouped-list-foot">
      <slot name="footnote">{{ footnote }}</slot>
    </p>
  </section>
</template>

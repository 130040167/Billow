<script setup lang="ts">
import { computed } from 'vue'
import { tr } from '../lib/i18n'
import Icon from './Icon.vue'

/** Phone toolbar button that shows or hides the filter row of a tool page. */
const props = defineProps<{
  open: boolean
  /** Id of the row it shows. */
  controls: string
  /** Names of the filters in effect, so a hidden row still says what it does. */
  active: readonly string[]
  /** Name of the filter that would list current problems; marked with a dot. */
  issue?: string
}>()
defineEmits<{ 'update:open': [value: boolean] }>()

const marked = computed(() => Boolean(props.issue) && !props.active.length)
const label = computed(() => [tr('筛选'), ...(marked.value ? [props.issue] : props.active)].join(' · '))
</script>

<template>
  <button
    type="button"
    class="btn ghost sm conn-filter-toggle"
    :class="{ active: open || active.length }"
    :aria-expanded="open"
    :aria-controls="open ? controls : undefined"
    :aria-label="label"
    :title="label"
    @click="$emit('update:open', !open)"
  >
    <Icon name="filter" :size="14" />
    {{ tr('筛选') }}
    <span v-if="active.length" class="proxy-quick-count mono" aria-hidden="true">{{ active.length }}</span>
    <span v-else-if="marked" class="menu-warn-dot" aria-hidden="true" />
  </button>
</template>

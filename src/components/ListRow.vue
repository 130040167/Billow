<script setup lang="ts">
import { ref } from 'vue'
import Icon from './Icon.vue'

/**
 * One row of a `GroupedList`: icon, title, one-line subtitle, value and trailing
 * actions. An actionable row (`nav` or `clickable`) holds one button that covers
 * the row; the actions are its siblings, so they keep their own click and focus.
 *
 * Slots: `leading` replaces the icon, `subtitle` and `value` take rich content,
 * `actions` always shows, `reveal` waits for hover or keyboard focus and always
 * shows on touch screens.
 */
withDefaults(
  defineProps<{
    title: string
    subtitle?: string
    value?: string
    icon?: string
    /** Opens something: a button with a chevron. */
    nav?: boolean
    /** Acts in place: a button without a chevron. */
    clickable?: boolean
    /** The current choice of the list: tinted, with a check mark. */
    selected?: boolean
    disabled?: boolean
    tone?: 'default' | 'danger'
  }>(),
  { tone: 'default' },
)
const emit = defineEmits<{ click: [event: MouseEvent] }>()

const hit = ref<HTMLElement | null>(null)
defineExpose({ focus: () => hit.value?.focus() })
</script>

<template>
  <div class="list-row" :class="{ selected, disabled, danger: tone === 'danger' }">
    <component
      :is="nav || clickable ? 'button' : 'div'"
      ref="hit"
      class="list-row-hit"
      :type="nav || clickable ? 'button' : undefined"
      :disabled="nav || clickable ? disabled : undefined"
      :aria-disabled="!(nav || clickable) && disabled ? 'true' : undefined"
      :aria-current="selected ? 'true' : undefined"
      v-on="nav || clickable ? { click: (event: MouseEvent) => emit('click', event) } : {}"
    >
      <slot name="leading">
        <span v-if="icon" class="list-row-icon" aria-hidden="true"><Icon :name="icon" :size="17" /></span>
      </slot>
      <span class="list-row-main">
        <span class="list-row-title" :title="title">{{ title }}</span>
        <span v-if="subtitle || $slots.subtitle" class="list-row-subtitle"><slot name="subtitle">{{ subtitle }}</slot></span>
      </span>
      <span v-if="value || $slots.value" class="list-row-value"><slot name="value">{{ value }}</slot></span>
      <Icon v-if="selected" name="check" :size="16" class="list-row-check" />
      <Icon v-if="nav" name="chevron-right" :size="16" class="list-row-chevron" />
    </component>
    <div v-if="$slots.actions || $slots.reveal" class="list-row-actions">
      <span v-if="$slots.reveal" class="list-row-reveal"><slot name="reveal" /></span>
      <slot name="actions" />
    </div>
  </div>
</template>

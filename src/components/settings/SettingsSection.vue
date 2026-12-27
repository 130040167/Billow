<script setup lang="ts">
import Icon from '../Icon.vue'
import { tr } from '../../lib/i18n'

/**
 * One group of settings rows: a quiet caption above a rounded card, in the
 * shape of the system settings apps. `collapsible` folds rarely used options
 * behind a single row; search opens the fold when it jumps inside.
 */
defineProps<{
  title?: string
  description?: string
  footnote?: string
  collapsible?: boolean
  /** Summary shown on the folded row, e.g. the options it hides. */
  summary?: string
  open?: boolean
  /** How many settings in this group differ from the defaults. */
  customCount?: number
  warning?: string
}>()
</script>

<template>
  <section class="sgroup">
    <header v-if="(title && !collapsible) || $slots.action" class="sgroup-head">
      <div class="grow min0">
        <h3 v-if="title && !collapsible">{{ title }}</h3>
        <p v-if="description && !collapsible" class="sgroup-desc">{{ description }}</p>
      </div>
      <slot name="action" />
    </header>
    <details
      v-if="collapsible"
      class="sgroup-card sgroup-fold"
      :class="{ customized: customCount, warning }"
      :open="open || undefined"
    >
      <summary class="srow srow-nav sgroup-fold-summary">
        <div class="srow-main">
          <span class="srow-title">
            {{ title || tr('高级设置') }}
            <span v-if="customCount" class="srow-badge">{{ tr('已自定义 {0} 项', { 0: customCount }) }}</span>
          </span>
          <span v-if="summary || warning" class="srow-desc">{{ warning || summary }}</span>
        </div>
        <span class="sgroup-fold-indicator" aria-hidden="true">
          <Icon name="chevron-right" :size="15" class="sgroup-fold-chevron" />
        </span>
      </summary>
      <slot />
    </details>
    <div v-else class="sgroup-card">
      <slot />
    </div>
    <p v-if="footnote || $slots.footnote" class="sgroup-foot">
      <slot name="footnote">{{ footnote }}</slot>
    </p>
  </section>
</template>

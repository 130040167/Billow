<script lang="ts">
export interface PageTab {
  id: string
  label: string
  /** Quiet figure after the label. */
  count?: string | number
  /** Something in this tab needs attention: shows a dot, the text is read out and shown on hover. */
  alert?: string
  /** Test id of the tab button; `page-tab-<id>` when absent. */
  testId?: string
}
</script>

<script setup lang="ts">
import { computed, inject, nextTick, ref, type Ref } from 'vue'
import { tr } from '../lib/i18n'
import Icon from './Icon.vue'
import ScrollTabs from './ScrollTabs.vue'

/**
 * Top of every page: title, in-page tabs, search and actions on one line, or
 * stacked on phones. Where the phone shell shows a back bar, that bar owns the
 * visible title and the actions move into it.
 *
 * `v-model:tab` and `v-model:search` are controlled, so a page can refuse a tab
 * change, e.g. to keep unsaved edits. Give the tab content `panelId` as its id
 * and `role="tabpanel"`.
 */
const props = defineProps<{
  title: string
  /** Shown when hovering the title. */
  titleHint?: string
  /** Fewer than two tabs show no tab bar. */
  tabs?: readonly PageTab[]
  tab?: string
  tabsLabel?: string
  panelId?: string
  /** Leave undefined for pages without search. */
  search?: string
  searchPlaceholder?: string
  searchLabel?: string
  searchTestId?: string
  /** Visible match count, e.g. "12 / 80". */
  searchCount?: string
}>()
const emit = defineEmits<{ 'update:tab': [id: string]; 'update:search': [value: string] }>()

const backBar = inject<Ref<boolean> | null>('mobileBackBar', null)
const backActions = inject<Ref<HTMLElement | null> | null>('mobileBackActions', null)
const inBackBar = computed(() => Boolean(backBar?.value))
const actionsHost = computed(() => (inBackBar.value ? (backActions?.value ?? null) : null))

const input = ref<HTMLInputElement | null>(null)
const buttons = ref<HTMLButtonElement[]>([])
const placeholder = computed(() => props.searchPlaceholder ?? tr('搜索'))

/** One tab stop for the whole bar; an unknown selection falls back to the first tab. */
const focusableId = computed(() => (props.tabs?.some((item) => item.id === props.tab) ? props.tab : props.tabs?.[0]?.id))

function select(id: string) {
  if (id !== props.tab) emit('update:tab', id)
}

function onTabKeydown(event: KeyboardEvent, index: number) {
  const count = props.tabs?.length ?? 0
  let next = -1
  if (event.key === 'ArrowRight') next = (index + 1) % count
  else if (event.key === 'ArrowLeft') next = (index - 1 + count) % count
  else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = count - 1
  const target = props.tabs?.[next]
  if (!target) return
  event.preventDefault()
  buttons.value.find((button) => button.dataset.tab === target.id)?.focus()
  select(target.id)
}

function clearSearch() {
  emit('update:search', '')
  void nextTick(() => input.value?.focus())
}
</script>

<template>
  <header class="page-header" :data-compact-bar="inBackBar ? 'true' : undefined">
    <h1 :class="{ 'sr-only': inBackBar }" :title="titleHint">{{ title }}</h1>
    <div v-if="tabs && tabs.length > 1" class="page-header-tabs">
      <ScrollTabs :active="tab ?? null" role="tablist" :aria-label="tabsLabel ?? title">
        <button
          v-for="(item, index) in tabs"
          :id="panelId ? `${panelId}-tab-${item.id}` : undefined"
          ref="buttons"
          :key="item.id"
          type="button"
          role="tab"
          class="page-header-tab"
          :class="{ active: item.id === tab }"
          :aria-selected="item.id === tab"
          :aria-controls="panelId && item.id === tab ? panelId : undefined"
          :tabindex="item.id === focusableId ? 0 : -1"
          :title="item.alert"
          :data-tab="item.id"
          :data-testid="item.testId ?? `page-tab-${item.id}`"
          @click="select(item.id)"
          @keydown="onTabKeydown($event, index)"
        >
          {{ item.label }}
          <span v-if="item.count !== undefined && item.count !== ''" class="page-header-tab-count">{{ item.count }}</span>
          <template v-if="item.alert">
            <span class="page-header-tab-alert" aria-hidden="true" />
            <span class="sr-only">{{ item.alert }}</span>
          </template>
        </button>
      </ScrollTabs>
    </div>
    <div v-if="search !== undefined || $slots.tools || $slots.actions" class="page-header-end">
      <div v-if="search !== undefined || $slots.tools" class="page-header-tools">
        <div v-if="search !== undefined" class="search" role="search" @click="input?.focus()">
          <Icon name="search" :size="15" />
          <input
            ref="input"
            type="search"
            :value="search"
            :placeholder="placeholder"
            :aria-label="searchLabel ?? placeholder"
            :data-testid="searchTestId"
            data-page-search
            autocomplete="off"
            spellcheck="false"
            @input="emit('update:search', ($event.target as HTMLInputElement).value)"
          />
          <span v-if="searchCount" class="page-header-count" aria-live="polite">{{ searchCount }}</span>
          <button v-if="search" type="button" class="icon-btn sm" :aria-label="tr('清除搜索')" @click.stop="clearSearch">
            <Icon name="x" :size="14" />
          </button>
        </div>
        <!-- Filters that belong next to the search field. -->
        <slot name="tools" />
      </div>
      <Teleport v-if="$slots.actions" :to="actionsHost ?? 'body'" :disabled="!actionsHost">
        <div class="page-header-actions">
          <slot name="actions" />
        </div>
      </Teleport>
    </div>
  </header>
</template>

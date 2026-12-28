<script setup lang="ts">
import { computed, inject, ref, type Ref } from 'vue'
import { tr } from '../lib/i18n'
import Icon from './Icon.vue'
import Menu, { type MenuInfo, type MenuItem } from './Menu.vue'

/**
 * Shared tool-page toolbar: search field (focusable with `/` through
 * `data-page-search`), match count, a filter slot (segmented control or
 * select) and one "···" menu for rarer actions. Keep at most two secondary
 * buttons and one primary button in the slots; everything else goes in the menu.
 */
const props = withDefaults(
  defineProps<{
    modelValue: string
    placeholder?: string
    searchLabel?: string
    hideSearch?: boolean
    /** Visible match count text, e.g. "12 / 80". */
    count?: string
    menuItems?: readonly MenuItem[]
    menuInfo?: readonly MenuInfo[]
    menuLabel?: string
    /** Move the menu next to the main action in the compact back bar. */
    menuInBackBar?: boolean
    /** Optional `data-testid` for the search input. */
    searchTestId?: string
  }>(),
  { menuItems: () => [] },
)
const emit = defineEmits<{ 'update:modelValue': [value: string]; select: [item: MenuItem] }>()

// The back bar mounts and unmounts as the window crosses the compact breakpoint.
// Teleport to its live element so a newly mounted bar never reuses an old target.
const backActions = inject<Ref<HTMLElement | null> | null>('mobileBackActions', null)
const menuHost = computed(() => props.menuInBackBar || props.hideSearch ? backActions?.value : null)
const menuOpen = ref(false)
const input = ref<HTMLInputElement | null>(null)
const anchor = ref<HTMLElement | null>(null)
const resolvedPlaceholder = computed(() => props.placeholder ?? tr('搜索'))
const resolvedMenuLabel = computed(() => props.menuLabel ?? tr('更多操作'))

function onInput(event: Event) {
  emit('update:modelValue', (event.target as HTMLInputElement).value)
}

function clear() {
  emit('update:modelValue', '')
}

function onSelect(item: MenuItem) {
  menuOpen.value = false
  emit('select', item)
}
</script>

<template>
  <div class="page-toolbar">
    <slot name="heading" />
    <div v-if="!hideSearch" class="search" role="search" :title="searchLabel" @click="input?.focus()">
      <Icon name="search" :size="15" />
      <input
        ref="input"
        type="search"
        :value="modelValue"
        :placeholder="resolvedPlaceholder"
        :aria-label="searchLabel ?? resolvedPlaceholder"
        :data-testid="searchTestId"
        data-page-search
        autocomplete="off"
        spellcheck="false"
        @input="onInput"
      />
      <span v-if="count" class="page-toolbar-count" aria-live="polite">{{ count }}</span>
      <button
        v-if="modelValue"
        type="button"
        class="icon-btn sm"
        :aria-label="tr('清除搜索')"
        @click="clear"
      >
        <Icon name="x" :size="14" />
      </button>
    </div>
    <Teleport v-if="$slots.headerActions" :to="backActions ?? 'body'" :disabled="!backActions">
      <slot name="headerActions" />
    </Teleport>
    <slot name="actions" />
    <Teleport v-if="menuItems.length" :to="menuHost ?? 'body'" :disabled="!menuHost">
      <div ref="anchor" class="menu-anchor">
        <button
          type="button"
          class="icon-btn menu-trigger"
          aria-haspopup="menu"
          :aria-expanded="menuOpen"
          :aria-label="resolvedMenuLabel"
          :title="resolvedMenuLabel"
          data-testid="page-toolbar-more"
          @click="menuOpen = !menuOpen"
        >
          <Icon name="more" :size="16" />
        </button>
        <Menu
          :open="menuOpen"
          :items="menuItems"
          :info="menuInfo"
          :label="resolvedMenuLabel"
          :anchor="anchor"
          @select="onSelect"
          @close="menuOpen = false"
        />
      </div>
    </Teleport>
    <div v-if="$slots.filters" class="page-toolbar-filters">
      <slot name="filters" />
    </div>
  </div>
</template>

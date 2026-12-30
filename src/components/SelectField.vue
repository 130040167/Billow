<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useId, watch } from 'vue'
import { tr } from '../lib/i18n'
import { nodeNameTails, splitNodeName } from '../lib/ui/nodeName'
import NodeNameParts from './NodeNameParts.vue'
import { useWindowedRows } from '../lib/ui/windowedRows'
import { registerLayer } from '../lib/ui/focus'
import GroupIcon from './GroupIcon.vue'
import GroupMark from './GroupMark.vue'
import Icon from './Icon.vue'
import Modal from './Modal.vue'

export interface SelectOption {
  value: string | number
  label: string
  /** Secondary text, e.g. a count or active node; shown as a subtle right-aligned pill. */
  hint?: string
  /** Extra search terms that are never displayed. */
  keywords?: string
  /** Built-in Icon name when the option has a semantic glyph. */
  icon?: string
  /** Optional proxy-group name for rich GroupMark rendering (remote icon + smart fallback). */
  groupName?: string
  /** Optional proxy-group remote/data icon URL (rendered via GroupIcon / GroupMark). */
  groupIcon?: string | null
  /** Optional proxy-group type for GroupIcon / GroupMark fallback glyph. */
  groupType?: string
}

defineOptions({ inheritAttrs: false })

const props = defineProps<{
  modelValue: string | number
  options: readonly SelectOption[]
  /** Accessible name and sheet title. */
  label: string
  /**
   * Phones get a bottom-sheet list; desktop gets a themed floating popover.
   */
  sheet?: boolean
  size?: 'sm'
  /** Keep distinguishing suffixes visible when selecting a proxy or Tailscale node. */
  nodeNames?: boolean
  /** A trailing jump menu keeps its short trigger label even when a value is selected. */
  triggerLabel?: string
  /** Keep search available even for a short list of long names. */
  searchPlaceholder?: string
}>()
const emit = defineEmits<{
  'update:modelValue': [value: string | number]
  choose: [value: string | number]
}>()

const SEARCH_THRESHOLD = 8
const open = ref(false)
const filterQuery = ref('')
const activeIndex = ref(0)
const flipAbove = ref(false)
const popoverStyle = ref<Record<string, string>>({})

const triggerRef = ref<HTMLButtonElement | null>(null)
const popoverRef = ref<HTMLDivElement | null>(null)
const listRef = ref<HTMLDivElement | null>(null)
const sheetListRef = ref<HTMLDivElement | null>(null)
const searchRef = ref<HTMLInputElement | null>(null)
const sheetSearchRef = ref<HTMLInputElement | null>(null)
const listId = useId()

let releaseLayer: (() => void) | null = null

const current = computed(() => props.options.find((option) => option.value === props.modelValue) ?? null)
const nodeTail = computed(() => nodeNameTails(props.options.map((option) => option.label)))
function nameParts(name: string, search = '') {
  return splitNodeName(name, nodeTail.value(name, props.sheet ? 6 : 9), search)
}

const searchable = computed(() => Boolean(props.searchPlaceholder) || props.options.length > SEARCH_THRESHOLD)
const visibleOptions = computed(() => {
  const needle = filterQuery.value.trim().toLowerCase()
  if (!needle) return props.options
  return props.options.filter(
    (option) =>
      option.label.toLowerCase().includes(needle) ||
      (option.hint?.toLowerCase().includes(needle) ?? false) ||
      (option.keywords?.toLowerCase().includes(needle) ?? false) ||
      String(option.value).toLowerCase().includes(needle),
  )
})

const optionList = computed(() => props.sheet ? sheetListRef.value : listRef.value)
const { rows: optionRows, enabled: windowed, before, after, reveal } = useWindowedRows(
  computed(() => open.value ? visibleOptions.value : []), optionList, {
    get height() { return props.sheet ? 48 : 34 },
    get gap() { return props.sheet ? 2 : 1 },
    get parent() { return props.sheet ? '.modal-body' : undefined },
  },
)

function optionId(index: number): string {
  return `${listId}-opt-${index}`
}

const activeOptionId = computed(() =>
  open.value && activeIndex.value >= 0 && activeIndex.value < visibleOptions.value.length
    ? optionId(activeIndex.value)
    : undefined,
)

function visibleScrollBand(el: HTMLElement): { top: number; bottom: number } {
  let top = 0
  let bottom = window.innerHeight || 768
  for (let node = el.parentElement; node && node !== document.body; node = node.parentElement) {
    const overflow = getComputedStyle(node).overflowY
    if (overflow === 'visible') continue
    const rect = node.getBoundingClientRect()
    if (rect.height <= 0) continue
    top = Math.max(top, rect.top)
    bottom = Math.min(bottom, rect.bottom)
  }
  return { top, bottom }
}

function updatePosition() {
  const trigger = triggerRef.value
  if (!trigger) return
  const rect = trigger.getBoundingClientRect()
  const vw = window.innerWidth || 1024
  const vh = window.innerHeight || 768
  const gap = 6
  const margin = 10
  const spaceBelow = Math.max(0, vh - rect.bottom - margin)
  const spaceAbove = Math.max(0, rect.top - margin)
  const placeAbove = spaceBelow < 280 && spaceAbove > spaceBelow
  flipAbove.value = placeAbove

  const minWidth = Math.min(vw - margin * 2, Math.max(Math.round(rect.width), props.triggerLabel ? 312 : 172))
  const maxWidth = Math.min(Math.max(minWidth, 380), vw - margin * 2)
  const anchor = props.triggerLabel ? rect.right - minWidth : rect.left
  const left = Math.max(margin, Math.min(Math.round(anchor), vw - minWidth - margin))
  const rawAvailable = Math.max(0, (placeAbove ? spaceAbove : spaceBelow) - gap)
  const availableSpace = Math.min(340, Math.max(88, rawAvailable))
  const chrome = searchable.value ? 48 : 12
  const listMaxHeight = Math.max(56, Math.min(280, availableSpace - chrome))

  popoverStyle.value = {
    ...(props.triggerLabel && { width: `${minWidth}px` }),
    minWidth: `${minWidth}px`,
    maxWidth: `${maxWidth}px`,
    maxHeight: `${Math.round(availableSpace)}px`,
    left: `${left}px`,
    ...(placeAbove
      ? { bottom: `${Math.round(vh - rect.top + gap)}px` }
      : { top: `${Math.round(rect.bottom + gap)}px` }),
    '--select-max-h': `${Math.round(listMaxHeight)}px`,
  }
}

function activeOptionElement(): HTMLElement | null {
  return document.getElementById(optionId(activeIndex.value))
}

async function scrollActiveIntoView() {
  if (!activeOptionElement() && windowed.value) {
    reveal(activeIndex.value)
    await nextTick()
  }
  activeOptionElement()?.scrollIntoView?.({ block: props.triggerLabel && props.sheet ? 'center' : 'nearest' })
}

function resolveSheetInitialFocus(): HTMLElement | null | undefined {
  const coarsePointer = typeof window !== 'undefined' && window.matchMedia?.('(pointer: coarse)').matches === true
  if (coarsePointer) return undefined
  if (searchable.value && sheetSearchRef.value) return sheetSearchRef.value
  return activeOptionElement() ?? undefined
}

async function focusSheetOption() {
  await scrollActiveIntoView()
  activeOptionElement()?.focus({ preventScroll: true })
}

function openPopover() {
  if (open.value) return
  filterQuery.value = ''
  const idx = props.options.findIndex((option) => option.value === props.modelValue)
  activeIndex.value = idx >= 0 ? idx : 0
  if (!props.sheet) updatePosition()
  open.value = true
}

function closePopover(restoreFocus = false) {
  if (!open.value) return
  open.value = false
  filterQuery.value = ''
  if (restoreFocus) {
    void nextTick(() => triggerRef.value?.focus({ preventScroll: true }))
  }
}

function toggle() {
  if (open.value) closePopover(true)
  else openPopover()
}

function choose(option: SelectOption) {
  const changed = option.value !== props.modelValue
  closePopover(true)
  if (changed) emit('update:modelValue', option.value)
  emit('choose', option.value)
}

function moveActive(delta: number) {
  const count = visibleOptions.value.length
  if (!count) return
  activeIndex.value = (activeIndex.value + delta + count) % count
  void nextTick(scrollActiveIntoView)
}

function onTriggerKeydown(event: KeyboardEvent) {
  if (props.sheet) return
  if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
    event.preventDefault()
    openPopover()
  }
}

function onPopoverKeydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return
  if (event.key === 'ArrowDown') {
    event.preventDefault()
    moveActive(1)
  } else if (event.key === 'ArrowUp') {
    event.preventDefault()
    moveActive(-1)
  } else if (event.key === 'Home' && event.target !== searchRef.value) {
    event.preventDefault()
    activeIndex.value = 0
    void nextTick(scrollActiveIntoView)
  } else if (event.key === 'End' && event.target !== searchRef.value) {
    event.preventDefault()
    activeIndex.value = Math.max(0, visibleOptions.value.length - 1)
    void nextTick(scrollActiveIntoView)
  } else if (event.key === 'Enter') {
    event.preventDefault()
    const picked = visibleOptions.value[activeIndex.value]
    if (picked) choose(picked)
  } else if (event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    closePopover(true)
  } else if (event.key === 'Tab') {
    event.preventDefault()
    event.stopPropagation()
    closePopover(true)
  }
}

function onSheetKeydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return
  const count = visibleOptions.value.length
  if (!count) return
  const inSearch = event.target === sheetSearchRef.value
  if (event.key === 'ArrowDown') {
    event.preventDefault()
    moveActive(1)
    if (!inSearch) void nextTick(focusSheetOption)
  } else if (event.key === 'ArrowUp') {
    event.preventDefault()
    moveActive(-1)
    if (!inSearch) void nextTick(focusSheetOption)
  } else if (event.key === 'Home' && !inSearch) {
    event.preventDefault()
    activeIndex.value = 0
    void nextTick(focusSheetOption)
  } else if (event.key === 'End' && !inSearch) {
    event.preventDefault()
    activeIndex.value = Math.max(0, count - 1)
    void nextTick(focusSheetOption)
  } else if (
    event.key === 'Enter' &&
    (inSearch || (event.target instanceof Element && event.target.matches('[role="option"]')))
  ) {
    event.preventDefault()
    const picked = visibleOptions.value[activeIndex.value]
    if (picked) choose(picked)
  }
}

function onOutsideMouseDown(event: Event) {
  const target = event.target
  if (!(target instanceof Node)) return
  if (popoverRef.value?.contains(target)) return
  if (triggerRef.value?.contains(target)) return
  closePopover(false)
}

function onViewportScroll(event: Event) {
  const target = event.target
  if (target instanceof Node && popoverRef.value?.contains(target)) return
  const trigger = triggerRef.value
  if (trigger && typeof window !== 'undefined') {
    const rect = trigger.getBoundingClientRect()
    if (rect.width > 0 || rect.height > 0) {
      const vw = window.innerWidth || 1024
      const band = visibleScrollBand(trigger)
      if (rect.bottom <= band.top || rect.top >= band.bottom || rect.right <= 0 || rect.left >= vw) {
        closePopover(false)
        return
      }
    }
  }
  updatePosition()
}

function attachDesktopListeners() {
  document.addEventListener('mousedown', onOutsideMouseDown)
  window.addEventListener('resize', updatePosition)
  window.addEventListener('scroll', onViewportScroll, true)
  releaseLayer = registerLayer(() => closePopover(true))
}

function detachDesktopListeners() {
  document.removeEventListener('mousedown', onOutsideMouseDown)
  window.removeEventListener('resize', updatePosition)
  window.removeEventListener('scroll', onViewportScroll, true)
  releaseLayer?.()
  releaseLayer = null
}

watch(filterQuery, () => {
  activeIndex.value = 0
  void nextTick(scrollActiveIntoView)
})

watch([open, () => props.sheet], ([isOpen, sheet], [, wasSheet]) => {
  if (sheet) {
    if (!wasSheet) detachDesktopListeners()
    if (isOpen) {
      void nextTick(scrollActiveIntoView)
    }
    return
  }
  if (isOpen) {
    attachDesktopListeners()
    void nextTick(() => {
      updatePosition()
      scrollActiveIntoView()
      if (searchable.value) {
        searchRef.value?.focus({ preventScroll: true })
      } else {
        popoverRef.value?.focus({ preventScroll: true })
      }
    })
  } else {
    detachDesktopListeners()
  }
})

onBeforeUnmount(detachDesktopListeners)
</script>

<template>
  <button
    ref="triggerRef"
    type="button"
    :role="sheet ? undefined : 'combobox'"
    class="input select-trigger"
    :class="[size, { open }]"
    :aria-haspopup="sheet ? 'dialog' : 'listbox'"
    :aria-expanded="open"
    :aria-controls="!sheet && open ? listId : undefined"
    :aria-activedescendant="sheet ? undefined : activeOptionId"
    :aria-label="triggerLabel ? label : `${label}：${current?.label ?? tr('未选择')}`"
    v-bind="$attrs"
    @click="toggle"
    @keydown="onTriggerKeydown"
  >
    <span v-if="triggerLabel" class="select-trigger-text">{{ triggerLabel }}</span>
    <template v-else>
      <GroupMark
        v-if="current?.groupName"
        :name="current.groupName"
        :icon="current.groupIcon"
        :type="current.groupType"
        :size="18"
        class="select-option-icon"
      />
      <GroupIcon
        v-else-if="current && (current.groupIcon !== undefined || current.groupType)"
        :icon="current.groupIcon"
        :type="current.groupType"
        :size="18"
        class="select-option-icon"
      />
      <Icon v-else-if="current?.icon" :name="current.icon" :size="15" class="select-option-glyph" />
      <span v-if="nodeNames && current" class="select-trigger-text select-node-label" :title="current.label">
        <NodeNameParts :parts="nameParts(current.label)" />
      </span>
      <span v-else class="select-trigger-text">{{ current?.label ?? tr('未选择') }}</span>
      <span v-if="current?.hint" class="select-trigger-hint mono">{{ current.hint }}</span>
    </template>
    <Icon name="chevron-down" :size="14" class="select-chevron" />
  </button>

  <template v-if="sheet">
    <Modal
      :open="open"
      :title="label"
      :detent="triggerLabel && options.length > SEARCH_THRESHOLD ? 'tall' : 'auto'"
      :initial-focus="resolveSheetInitialFocus"
      @close="closePopover(false)"
    >
      <div class="select-sheet-body" :class="{ 'jump-sheet': triggerLabel }" @keydown="onSheetKeydown">
        <div v-if="searchable" class="sheet-search">
          <div class="search">
            <Icon name="search" :size="15" />
            <input
              ref="sheetSearchRef"
              v-model="filterQuery"
              type="search"
              role="combobox"
              aria-autocomplete="list"
              :aria-expanded="open"
              :aria-controls="listId"
              :aria-activedescendant="activeOptionId"
              :placeholder="searchPlaceholder || tr('搜索选项…')"
              :aria-label="searchPlaceholder || tr('筛选选项')"
              data-testid="select-sheet-search"
            />
            <button
              v-if="filterQuery"
              type="button"
              class="icon-btn sm"
              :aria-label="tr('清空')"
              @click="filterQuery = ''"
            >
              <Icon name="x" :size="13" />
            </button>
          </div>
        </div>
        <div :id="listId" ref="sheetListRef" class="option-list" :class="{ windowed }" role="listbox" :aria-label="label">
          <div v-if="before" class="window-spacer" aria-hidden="true" :style="{ height: `${before}px` }" />
          <button
            v-for="{ item: option, index } in optionRows"
            :aria-posinset="index + 1"
            :aria-setsize="visibleOptions.length"
            :id="optionId(index)"
            :key="String(option.value)"
            type="button"
            role="option"
            class="option-row"
            :class="{ active: option.value === modelValue, focused: index === activeIndex }"
            :aria-selected="option.value === modelValue"
            :data-option-value="String(option.value)"
            @mouseenter="activeIndex = index"
            @focus="activeIndex = index"
            @click="choose(option)"
          >
            <GroupMark
              v-if="option.groupName"
              :name="option.groupName"
              :icon="option.groupIcon"
              :type="option.groupType"
              :size="20"
              class="select-option-icon"
            />
            <GroupIcon
              v-else-if="option.groupIcon !== undefined || option.groupType"
              :icon="option.groupIcon"
              :type="option.groupType"
              :size="20"
              class="select-option-icon"
            />
            <Icon v-else-if="option.icon" :name="option.icon" :size="16" class="select-option-glyph" />
            <span v-if="nodeNames" class="option-label select-node-label" :title="option.label">
              <NodeNameParts :parts="nameParts(option.label, filterQuery)" />
            </span>
            <span v-else class="option-label">{{ option.label }}</span>
            <span v-if="option.hint" class="option-hint" :title="option.hint">{{ option.hint }}</span>
            <Icon v-if="option.value === modelValue" name="check" :size="18" :stroke="2.4" class="option-check" />
          </button>
          <div v-if="after" class="window-spacer" aria-hidden="true" :style="{ height: `${after}px` }" />
          <p v-if="!visibleOptions.length" class="select-empty muted small">{{ tr('无匹配项') }}</p>
        </div>
      </div>
    </Modal>
  </template>

  <template v-else>
    <Teleport to="body">
      <div
        v-if="open"
        ref="popoverRef"
        class="select-popover"
        :class="{ above: flipAbove }"
        :style="popoverStyle"
        tabindex="-1"
        data-focus-portal
        data-testid="select-popover"
        @keydown="onPopoverKeydown"
      >
        <div v-if="searchable" class="select-search">
          <Icon name="search" :size="13" />
          <input
            ref="searchRef"
            v-model="filterQuery"
            type="search"
            role="combobox"
            aria-autocomplete="list"
            :aria-expanded="open"
            :aria-controls="listId"
            :aria-activedescendant="activeOptionId"
            :placeholder="searchPlaceholder || tr('搜索选项…')"
            :aria-label="searchPlaceholder || tr('筛选下拉选项')"
            data-testid="select-search"
          />
          <button
            v-if="filterQuery"
            type="button"
            class="icon-btn xs"
            :aria-label="tr('清空')"
            @click="filterQuery = ''; searchRef?.focus({ preventScroll: true })"
          >
            <Icon name="x" :size="12" />
          </button>
        </div>

        <div :id="listId" ref="listRef" class="select-options" :class="{ windowed }" role="listbox" :aria-label="label">
          <div v-if="before" class="window-spacer" aria-hidden="true" :style="{ height: `${before}px` }" />
          <button
            v-for="{ item: option, index } in optionRows"
            :aria-posinset="index + 1"
            :aria-setsize="visibleOptions.length"
            :id="optionId(index)"
            :key="String(option.value)"
            type="button"
            role="option"
            class="select-option"
            :class="{ selected: option.value === modelValue, focused: index === activeIndex }"
            :aria-selected="option.value === modelValue"
            :data-option-value="String(option.value)"
            @mouseenter="activeIndex = index"
            @click="choose(option)"
          >
            <Icon v-if="option.value === modelValue" name="check" :size="14" :stroke="2.5" class="select-option-check" />
            <span v-else class="select-option-check-slot" aria-hidden="true" />
            <GroupMark
              v-if="option.groupName"
              :name="option.groupName"
              :icon="option.groupIcon"
              :type="option.groupType"
              :size="18"
              class="select-option-icon"
            />
            <GroupIcon
              v-else-if="option.groupIcon !== undefined || option.groupType"
              :icon="option.groupIcon"
              :type="option.groupType"
              :size="18"
              class="select-option-icon"
            />
            <Icon v-else-if="option.icon" :name="option.icon" :size="15" class="select-option-glyph" />
            <span v-if="nodeNames" class="select-option-label select-node-label" :title="option.label">
              <NodeNameParts :parts="nameParts(option.label, filterQuery)" />
            </span>
            <span v-else class="select-option-label" :title="option.label">{{ option.label }}</span>
            <span v-if="option.hint" class="select-option-hint mono" :title="option.hint">{{ option.hint }}</span>
          </button>
          <div v-if="after" class="window-spacer" aria-hidden="true" :style="{ height: `${after}px` }" />
          <p v-if="!visibleOptions.length" class="select-empty muted small">{{ tr('无匹配项') }}</p>
        </div>
      </div>
    </Teleport>
  </template>
</template>

<style scoped>
.jump-sheet .sheet-search {
  position: sticky;
  z-index: 1;
  top: -8px;
  margin: -8px -16px 0;
  padding: 8px 16px;
  background: var(--overlay-surface);
}
.jump-sheet .option-row {
  scroll-margin-top: 56px;
}
.select-node-label {
  display: flex;
  min-width: 0;
}
</style>

<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, useId, watch } from 'vue'
import { tr } from '../lib/i18n'
import { layerDepth } from '../lib/ui/focus'
import Icon from './Icon.vue'
import Modal from './Modal.vue'

/**
 * Details of the selected item. Wide windows show a panel beside the list (put
 * both in `.detail-layout`); the list stays usable, so picking another row only
 * swaps the content. Phones show a bottom sheet.
 *
 * Escape closes it and focus goes back to the row it came from.
 */
const props = withDefaults(
  defineProps<{
    title: string
    subtitle?: string
    open?: boolean
    compact?: boolean
    /** Where focus returns when the row it came from is gone, e.g. scrolled out of a virtual list. */
    returnFocus?: () => HTMLElement | null | undefined
  }>(),
  { open: true },
)
const emit = defineEmits<{ close: [] }>()

const panel = ref<HTMLElement | null>(null)
const titleId = useId()
let origin: HTMLElement | null = null
let listening = false

function onFocusIn(event: FocusEvent) {
  const target = event.target
  // Menus and dialogs opened from the panel give focus back themselves.
  if (!(target instanceof HTMLElement) || panel.value?.contains(target) || layerDepth() > 0) return
  origin = target
}

function onKeydown(event: KeyboardEvent) {
  if (event.key !== 'Escape' || event.isComposing || event.defaultPrevented || layerDepth() > 0) return
  event.preventDefault()
  emit('close')
}

/** Called before the panel or the sheet takes the focus, so both know where it has to return. */
function remember() {
  const active = document.activeElement
  origin = active instanceof HTMLElement && active !== document.body ? active : null
}

/** Below the page header the panel starts lower than where it sticks, so its height follows its real top. */
function fit() {
  const el = panel.value
  if (el) el.style.setProperty('--detail-top', `${Math.max(0, Math.round(el.getBoundingClientRect().top))}px`)
}

function start() {
  if (listening) return
  listening = true
  document.addEventListener('focusin', onFocusIn)
  document.addEventListener('keydown', onKeydown)
  // Scroll events do not bubble; capturing catches the page scroller.
  document.addEventListener('scroll', fit, { capture: true, passive: true })
  window.addEventListener('resize', fit)
  void nextTick(() => {
    fit()
    panel.value?.focus({ preventScroll: true })
  })
}

/** Runs before the panel leaves the page, while it can still tell whether it holds the focus. */
function stop() {
  if (!listening) return
  listening = false
  document.removeEventListener('focusin', onFocusIn)
  document.removeEventListener('keydown', onKeydown)
  document.removeEventListener('scroll', fit, true)
  window.removeEventListener('resize', fit)
  const active = document.activeElement
  if (active && active !== document.body && !panel.value?.contains(active)) return
  const target = origin
  const restore = () => {
    const next = target?.isConnected ? target : props.returnFocus?.()
    next?.focus({ preventScroll: true })
  }
  // The sheet that takes over returns focus to whatever has it when it opens.
  if (props.open && props.compact) restore()
  else void nextTick(restore)
}

// The sheet manages its own focus and Escape.
watch(
  () => [props.open, props.compact] as const,
  ([open, compact], [wasOpen]) => {
    if (open && !wasOpen) remember()
    if (open && !compact) start()
    else stop()
  },
  { flush: 'pre' },
)
onMounted(() => {
  if (!props.open) return
  // A sheet that opens with the page has already taken the focus and returns it itself.
  if (!props.compact) {
    remember()
    start()
  }
})
onBeforeUnmount(stop)
</script>

<template>
  <Modal v-if="compact" :open="open" :title="title" :subtitle="subtitle" detent="medium" @close="emit('close')">
    <slot />
    <template v-if="$slots.footer" #footer><slot name="footer" /></template>
  </Modal>
  <aside v-else-if="open" ref="panel" class="detail-panel" tabindex="-1" :aria-labelledby="titleId" data-testid="detail-panel">
    <header class="detail-panel-head">
      <div class="min0">
        <h2 :id="titleId">{{ title }}</h2>
        <p v-if="subtitle">{{ subtitle }}</p>
      </div>
      <button type="button" class="icon-btn sm" :aria-label="tr('关闭')" data-testid="detail-panel-close" @click="emit('close')">
        <Icon name="x" :size="15" />
      </button>
    </header>
    <div class="detail-panel-body"><slot /></div>
    <footer v-if="$slots.footer" class="detail-panel-foot"><slot name="footer" /></footer>
  </aside>
</template>

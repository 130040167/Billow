<script lang="ts">
import { DENSITY_ROWS, PHONE_NODE_ROWS, densityRows } from '../lib/ui/density'

/**
 * Row geometry is the single source for both the windowing math and the CSS: every row
 * renders at exactly `--node-height`, so a virtualised group scrolls with the same stride
 * it paints. Card titles stay on one line regardless of the subscription's naming scheme.
 * Every size comes from src/lib/ui/density.ts; desktop rows track the active tier.
 */
export const NODE_ROW = {
  phoneList: PHONE_NODE_ROWS.list,
  phoneLong: PHONE_NODE_ROWS.long,
  phoneGrid: PHONE_NODE_ROWS.grid,
  desktopList: { height: DENSITY_ROWS.comfortable.nodeList, gap: 0 },
  desktopCard: DENSITY_ROWS.comfortable.nodeCard,
} as const
</script>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { NodeItem } from '../lib/types'

const props = defineProps<{
  nodes: NodeItem[]
  dense: boolean
  list?: boolean
  compact?: boolean
  longNames?: boolean
  deferOffscreen?: boolean
}>()
const root = ref<HTMLElement | null>(null)
const header = ref<HTMLElement | null>(null)
const columns = ref(1)
const top = ref(0)
const viewport = ref(600)
const geometry = computed(() => {
  if (props.compact) {
    if (props.dense) return NODE_ROW.phoneGrid
    return props.longNames ? NODE_ROW.phoneLong : NODE_ROW.phoneList
  }
  return props.list
    ? { height: densityRows.value.nodeList, gap: 0 }
    : densityRows.value.nodeCard
})
const stacked = computed(() => (props.compact ? props.dense || Boolean(props.longNames) : !props.list))
const gap = computed(() => geometry.value.gap)
const height = computed(() => geometry.value.height)
const stride = computed(() => height.value + gap.value)
// Small groups retain their natural wrapping and keyboard order.
const virtual = computed(() => props.nodes.length > 40)
/**
 * Off-screen grids wait as a sized placeholder until they scroll near the viewport, so
 * opening the page with many expanded groups only builds the cards that are visible.
 */
const PARK_MIN = 24
/** First paint only builds what is on screen; scrolling prepares grids a little ahead. */
const PARK_MOUNT_MARGIN = 120
const PARK_MARGIN = 600
// A page can restore dozens of small groups at once. Reserve space before any
// grid measures its position so later groups don't all appear to be on screen.
const parked = ref(typeof IntersectionObserver !== 'undefined' && props.nodes.length > 0 &&
  (props.deferOffscreen || props.nodes.length > PARK_MIN))
let parkObserver: IntersectionObserver | null = null
let parkSize: ResizeObserver | null = null
const rows = computed(() => Math.ceil(props.nodes.length / columns.value))
// Hold the full row height even while Vue replaces both spacers and the old
// window. Otherwise WebKit can clamp scrollTop to a transient shorter page.
const rowsHeight = computed(() => Math.max(0, rows.value * stride.value - gap.value))
const range = computed<{ start: number; end: number }>((previous) => {
  if (!virtual.value) return { start: 0, end: rows.value }
  const start = Math.min(Math.max(0, Math.floor(top.value / stride.value) - 3), Math.max(0, rows.value - 1))
  const end = Math.min(rows.value, Math.max(start + 1, Math.ceil((top.value + viewport.value) / stride.value) + 3))
  return previous && previous.start === start && previous.end === end ? previous : { start, end }
})
const visible = computed(() => virtual.value
  ? props.nodes.slice(range.value.start * columns.value, range.value.end * columns.value) : props.nodes)
const before = computed(() => Math.max(0, range.value.start * stride.value - gap.value))
const after = computed(() => Math.max(0, (rows.value - range.value.end) * stride.value - gap.value))
let scroller: HTMLElement | null = null
let observer: ResizeObserver | null = null
let frame: number | null = null
let disposed = false
let mounted = false
let origin = 0
let layoutDirty = true

function measure() {
  const el = root.value
  if (!virtual.value || !el || !scroller) return
  const style = getComputedStyle(el)
  columns.value = Math.max(1, style.gridTemplateColumns.split(' ').filter(Boolean).length)
  const contentTop = header.value ? header.value.getBoundingClientRect().bottom + gap.value
    : el.getBoundingClientRect().top + (parseFloat(style.paddingTop) || 0)
  origin = scroller.scrollTop + contentTop - scroller.getBoundingClientRect().top
  top.value = scroller.scrollTop - origin
  layoutDirty = false
  viewport.value = scroller.clientHeight || 600
}

// Scroll events already run before paint. Waiting for another animation frame
// can leave the spacer on screen for an entire fling or PageDown.
function syncScroll() {
  if (layoutDirty) measure()
  else if (scroller) top.value = scroller.scrollTop - origin
}

function invalidateLayout() {
  layoutDirty = true
  if (disposed || !virtual.value || frame !== null) return
  frame = requestAnimationFrame(() => {
    frame = null
    if (layoutDirty) measure()
  })
}

function unpark() {
  parkObserver?.disconnect()
  parkObserver = null
  parkSize?.disconnect()
  parkSize = null
  parked.value = false
  if (mounted) observe()
}

function measureParkedColumns() {
  const el = root.value
  if (!parked.value || !el) return
  const tracks = getComputedStyle(el).gridTemplateColumns.split(' ').filter(Boolean).length
  columns.value = Math.max(1, tracks)
}

/** Sized like the real grid (tracks resolve without items), or rendered now when already in view. */
function park() {
  const el = root.value
  if (!parked.value || !el) return
  const area = el.closest<HTMLElement>('.main')
  const view = area?.getBoundingClientRect()
  const rect = el.getBoundingClientRect()
  const viewTop = view?.top ?? 0
  const viewBottom = view ? view.top + (area!.clientHeight || view.height) : window.innerHeight
  const bottom = Number.isFinite(rect.bottom) ? rect.bottom : rect.top
  if (rect.top < viewBottom + PARK_MOUNT_MARGIN && bottom > viewTop - PARK_MOUNT_MARGIN) {
    unpark()
    return
  }
  measureParkedColumns()
  // The sidebar and window can both change the number of tracks before the
  // group is visible. Ignore height changes caused by our own spacer.
  if (typeof ResizeObserver !== 'undefined') {
    let width = rect.width
    parkSize = new ResizeObserver(([entry]) => {
      if (!entry || entry.contentRect.width === width) return
      width = entry.contentRect.width
      measureParkedColumns()
    })
    parkSize.observe(el)
  }
  parkObserver = new IntersectionObserver((entries) => {
    if (entries.some((entry) => entry.isIntersecting)) unpark()
  }, { root: area ?? null, rootMargin: `${PARK_MARGIN}px 0px` })
  parkObserver.observe(el)
}

async function reveal(name: string) {
  if (parked.value) {
    unpark()
    await nextTick()
  }
  const index = props.nodes.findIndex((node) => node.name === name)
  if (!virtual.value || index < 0 || !root.value || !scroller) return
  measure()
  const row = Math.floor(index / columns.value)
  scroller.scrollTop += row * stride.value - top.value - viewport.value / 2 + height.value / 2
  measure()
  await nextTick()
}

function resolveColumnCount(): number {
  if (props.list || (props.compact && !props.dense)) return 1
  const el = root.value
  if (el) {
    const raw = getComputedStyle(el).gridTemplateColumns?.trim() ?? ''
    if (raw && raw !== 'none' && !raw.includes('repeat(')) {
      const tracks = raw.split(/\s+/).filter(Boolean).length
      if (tracks >= 1) return tracks
    }
  }
  if (virtual.value) return Math.max(1, columns.value)
  return props.compact && props.dense ? 2 : 1
}

// Arrow keys traverse the grid across columns and rows (R3), while Tab across a
// window boundary reaches the next node instead of skipping unseen rows.
async function onKeydown(event: KeyboardEvent) {
  if (!root.value) return
  if (
    !event.altKey &&
    !event.ctrlKey &&
    !event.metaKey &&
    !event.isComposing &&
    (event.key === 'ArrowLeft' ||
      event.key === 'ArrowRight' ||
      event.key === 'ArrowUp' ||
      event.key === 'ArrowDown' ||
      event.key === 'Home' ||
      event.key === 'End')
  ) {
    const target = event.target as HTMLElement | null
    if (target?.closest('input, textarea, select')) return
    const currentRow = target?.closest<HTMLElement>('[data-node]')
    if (!currentRow) return
    const currentIndex = props.nodes.findIndex((item) => item.name === currentRow.dataset.node)
    if (currentIndex < 0) return
    const cols = resolveColumnCount()
    const last = props.nodes.length - 1
    let nextIndex = currentIndex
    if (event.key === 'ArrowRight') nextIndex = Math.min(last, currentIndex + 1)
    else if (event.key === 'ArrowLeft') nextIndex = Math.max(0, currentIndex - 1)
    else if (event.key === 'ArrowDown') {
      if (Math.floor(currentIndex / cols) < Math.floor(last / cols)) {
        nextIndex = Math.min(last, currentIndex + cols)
      }
    } else if (event.key === 'ArrowUp') {
      if (currentIndex >= cols) nextIndex = currentIndex - cols
    } else if (event.key === 'Home') {
      nextIndex = 0
    } else if (event.key === 'End') {
      nextIndex = last
    }
    event.preventDefault()
    if (nextIndex === currentIndex) return
    const nextNode = props.nodes[nextIndex]
    if (!nextNode) return
    const selector = `[data-node="${CSS.escape(nextNode.name)}"]`
    let row = root.value?.querySelector<HTMLElement>(selector) ?? null
    if (!row && virtual.value) {
      await reveal(nextNode.name)
      if (disposed) return
      row = root.value?.querySelector<HTMLElement>(selector) ?? null
    }
    const focusTarget = row?.querySelector<HTMLButtonElement>('.node-select:not(:disabled), button:not(:disabled)')
    if (focusTarget) {
      focusTarget.focus({ preventScroll: false })
      focusTarget.scrollIntoView?.({ block: 'nearest' })
    }
    return
  }

  if (!virtual.value || event.key !== 'Tab') return
  const buttons = [...root.value.querySelectorAll<HTMLButtonElement>('button:not(:disabled):not([tabindex="-1"])')]
  const backward = event.shiftKey
  if (event.target !== (backward ? buttons[0] : buttons[buttons.length - 1])) return
  const index = backward ? range.value.start * columns.value - 1 : range.value.end * columns.value
  const node = props.nodes[index]
  if (!node) return
  event.preventDefault()
  await reveal(node.name)
  if (disposed) return
  const row = root.value?.querySelector(`[data-node="${CSS.escape(node.name)}"]`)
  const targets = row?.querySelectorAll<HTMLButtonElement>('button:not(:disabled):not([tabindex="-1"])')
  if (targets?.length) targets[backward ? targets.length - 1 : 0]?.focus({ preventScroll: true })
}

function observe() {
  if (!virtual.value || parked.value || scroller) return
  scroller = root.value?.closest<HTMLElement>('.main') ?? null
  scroller?.addEventListener('scroll', syncScroll, { passive: true })
  window.addEventListener('resize', invalidateLayout)
  if (typeof ResizeObserver !== 'undefined' && scroller) {
    observer = new ResizeObserver(invalidateLayout)
    observer.observe(scroller)
    // Other groups expanding changes this grid's position without resizing it.
    const page = root.value?.closest('.page') ?? scroller.firstElementChild
    if (page) observer.observe(page)
    if (root.value) observer.observe(root.value)
    if (header.value) observer.observe(header.value)
  }
  measure()
}
function disconnect() {
  observer?.disconnect()
  observer = null
  scroller?.removeEventListener('scroll', syncScroll)
  scroller = null
  window.removeEventListener('resize', invalidateLayout)
  if (frame !== null) cancelAnimationFrame(frame)
  frame = null
}
onMounted(() => { mounted = true; park(); observe() })
watch(virtual, (enabled) => {
  if (!mounted) return
  if (enabled) observe()
  else disconnect()
}, { flush: 'post' })
watch([() => props.nodes, geometry], () => {
  if (parked.value) {
    if (!props.nodes.length || (!props.deferOffscreen && props.nodes.length <= PARK_MIN)) {
      unpark()
    } else {
      measureParkedColumns()
    }
  }
  if (!parked.value) invalidateLayout()
}, { flush: 'post' })
onBeforeUnmount(() => {
  disposed = true
  disconnect()
  parkObserver?.disconnect()
  parkSize?.disconnect()
})
defineExpose({ reveal })
</script>

<template>
  <div
    ref="root"
    class="nodes"
    :class="{ dense, list, stacked, 'long-names': longNames, 'windowed-nodes': virtual }"
    :style="{
      '--node-height': `${height}px`,
      '--node-gap': `${gap}px`,
      minHeight: virtual && !parked ? `${rowsHeight}px` : undefined,
    }"
    @keydown="onKeydown"
  >
    <div v-if="$slots.header" ref="header" class="node-grid-header"><slot name="header" /></div>
    <div v-if="parked" class="node-spacer" :style="{ height: `${rowsHeight}px` }" aria-hidden="true" data-testid="node-grid-parked" />
    <template v-else>
      <div v-if="range.start > 0" class="node-spacer" :style="{ height: `${before}px` }" aria-hidden="true" />
      <slot :nodes="visible" />
      <div v-if="range.end < rows" class="node-spacer" :style="{ height: `${after}px` }" aria-hidden="true" />
    </template>
  </div>
</template>

<style scoped>
.node-grid-header { grid-column: 1 / -1; display: grid; gap: inherit; }
.node-spacer { grid-column: 1 / -1; pointer-events: none; }
/* Rows always paint at the windowing height (no min-height drift between CSS and math). */
.nodes { gap: var(--node-gap); }
.nodes :deep(.node) { box-sizing: border-box; height: var(--node-height); min-height: 0; }
</style>

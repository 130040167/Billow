<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import EmptyState from './EmptyState.vue'
import HighlightText from './HighlightText.vue'
import Icon from './Icon.vue'
import LatencySparkline, { formatDelayHistoryTitle } from './LatencySparkline.vue'
import Menu, { type MenuItem } from './Menu.vue'
import Modal from './Modal.vue'
import Segmented from './Segmented.vue'
import {
  canPickNode,
  compareText,
  delayText,
  delayTone,
  isSmartGroup,
  groupTypeLabel,
  isInfoNode,
  protocolLabel,
  protocolSearchTerms,
  rowProtocol,
} from '../lib/format'
import { tr } from '../lib/i18n'
import { insecureReasonLabel } from '../lib/i18n/diagnostics'
import {
  buildFrozenNodeOrder,
  collectNodeRegions,
  matchesNodeRegion,
  nodeRegionLabel,
  sortProxyNodes,
  type NodeRegionCount,
  type NodeRegionId,
  type ProxyNodeSort,
} from '../lib/proxyFilters'
import { matchesTokens, splitQueryTokens } from '../lib/search'
import { nodeNameTails, splitNodeName, type NameParts } from '../lib/ui/nodeName'
import FlagText from './FlagText.vue'
import NodeNameParts from './NodeNameParts.vue'
import { useStore } from '../lib/store'
import { listContentTop, useVirtualList } from '../lib/ui/virtual'
import type { DelayKind, NodeDelaySample, NodeGroup, NodeItem } from '../lib/types'

const BUILTIN_POLICIES = new Set(['DIRECT', 'REJECT', 'REJECT-DROP', 'PASS', 'PASS-RULE', 'COMPATIBLE'])
const NON_PROTOCOL_TYPES = new Set([
  'direct',
  'reject',
  'reject-drop',
  'pass',
  'passrule',
  'selector',
  'url-test',
  'urltest',
  'fallback',
  'load-balance',
  'loadbalance',
  'smart',
  'relay',
  'compatible',
])
const MAX_PROTOCOL_FILTERS = 6
const PICKER_SORT_KEY = 'billow:node-picker-sort'
const PICKER_HIDE_FAILED_KEY = 'billow:node-picker-hide-failed'

type PickerSort = ProxyNodeSort
const SORT_OPTIONS: { id: PickerSort; label: string }[] = [
  { id: 'default', get label() { return tr('默认') } },
  { id: 'delay', get label() { return tr('延迟') } },
  { id: 'name', get label() { return tr('名称') } },
]

function readSortPref(): PickerSort {
  try {
    const raw = localStorage.getItem(PICKER_SORT_KEY)
    if (!raw) return 'default'
    const parsed = JSON.parse(raw)
    if (parsed === 'delay' || parsed === 'name') return parsed
    return 'default'
  } catch {
    return 'default'
  }
}

function writeSortPref(value: PickerSort) {
  try {
    localStorage.setItem(PICKER_SORT_KEY, JSON.stringify(value))
  } catch {
    // Storage unavailable; keep in-memory state.
  }
}

function readBoolPref(key: string, fallback: boolean): boolean {
  try {
    const raw = localStorage.getItem(key)
    if (raw === null) return fallback
    const parsed = JSON.parse(raw)
    return typeof parsed === 'boolean' ? parsed : fallback
  } catch {
    return fallback
  }
}

function writeBoolPref(key: string, value: boolean) {
  try {
    localStorage.setItem(key, JSON.stringify(value))
  } catch {
    // Storage unavailable; keep in-memory state.
  }
}

const props = withDefaults(
  defineProps<{
    open?: boolean
    group: NodeGroup | null
    compact?: boolean
  }>(),
  { open: true },
)
const emit = defineEmits<{ close: [] }>()

const store = useStore()
const snap = computed(() => store.snapshot.value)
const kernelRunning = computed(() => snap.value.kernel_running)
/** Backend capability: offline latency testing via a temporary probe kernel (desktop / Android). */
const offlineProbe = computed(() => snap.value.offline_node_test)
const canTest = computed(() => kernelRunning.value || offlineProbe.value)
const modalOpen = computed(() => props.open && Boolean(props.group))

const query = ref('')
const activeProtocol = ref<string | null>(null)
const activeRegion = ref<NodeRegionId | null>(null)
const favoritesOnly = ref(false)
const filtersOpen = ref(false)
const menuOpen = ref(false)
/** Phones: the node whose action sheet is open. */
const rowMenuNode = ref<NodeItem | null>(null)
const sortMode = ref<PickerSort>(readSortPref())
const hideFailed = ref<boolean>(readBoolPref(PICKER_HIDE_FAILED_KEY, false))
const switchingNode = ref<string | null>(null)
const unfixing = ref(false)
const failedNode = ref<{ name: string; reason: string } | null>(null)
const listEl = ref<HTMLElement | null>(null)
const rowHeight = ref(54)
let openScrollRaf: number | null = null

watch(sortMode, (value) => writeSortPref(value))
watch(hideFailed, (value) => writeBoolPref(PICKER_HIDE_FAILED_KEY, value))

watch(
  [() => props.open, () => props.group?.name] as const,
  ([isOpen], prev) => {
    if (isOpen || (prev && prev[1] !== props.group?.name)) {
      query.value = ''
      activeProtocol.value = null
      activeRegion.value = null
      favoritesOnly.value = false
      filtersOpen.value = false
      menuOpen.value = false
      rowMenuNode.value = null
      switchingNode.value = null
      unfixing.value = false
      failedNode.value = null
    }
  },
)

onBeforeUnmount(() => {
  if (openScrollRaf !== null && typeof cancelAnimationFrame === 'function') {
    cancelAnimationFrame(openScrollRaf)
    openScrollRaf = null
  }
})

/**
 * Long groups open with the active row in view. Scrolling (not focusing) keeps touch
 * screens from popping the keyboard or painting a focus ring (R4).
 */
watch(
  modalOpen,
  async (isOpen) => {
    if (!isOpen) return
    await nextTick()
    const group = props.group
    const activeName = group?.fixed || group?.now
    if (!activeName || query.value) return
    const run = () => {
      openScrollRaf = null
      const container = listEl.value
      const scroller = container?.closest<HTMLElement>('.modal-body')
      if (!container || !scroller) return
      const activeIndex = filteredNodes.value.findIndex((node) => node.name === activeName)
      if (activeIndex < 0) return
      if (windowed.value) {
        const listTop = listContentTop(container, scroller)
        const head = scroller.querySelector<HTMLElement>('.node-picker-head')
        const targetTop = Math.max(0, listTop + activeIndex * rowHeight.value - (scroller.clientHeight - (head?.offsetHeight ?? 0)) / 2)
        scroller.scrollTop = targetTop
        vlist.measure(scroller, listTop)
        return
      }
      const row = container.querySelector<HTMLElement>(
        `[data-picker-node="${CSS.escape(activeName)}"]`,
      )
      if (!row) return
      const head = scroller.querySelector<HTMLElement>('.node-picker-head')
      const view = scroller.getBoundingClientRect()
      const rect = row.getBoundingClientRect()
      const top = view.top + (head?.offsetHeight ?? 0)
      if (rect.top >= top && rect.bottom <= view.bottom) return
      row.scrollIntoView({ block: 'center' })
    }
    if (typeof requestAnimationFrame === 'function') {
      if (openScrollRaf !== null) cancelAnimationFrame(openScrollRaf)
      openScrollRaf = requestAnimationFrame(run)
    } else {
      run()
    }
  },
  { flush: 'post' },
)

const isSwitching = computed(
  () =>
    switchingNode.value !== null ||
    unfixing.value ||
    Boolean(props.group && store.busy[`select:${props.group.name}`]),
)
const offlineAutoGroup = computed(() => Boolean(props.group) && !kernelRunning.value && props.group!.kind !== 'manual')
const rowDisabled = computed(() => isSwitching.value || offlineAutoGroup.value)

const catalogByName = computed(() => store.nodeIndex.value.byName)

function nestedGroupOf(node: NodeItem): NodeGroup | null {
  return catalogByName.value.get(node.name) ?? null
}

function viaOf(node: NodeItem): string {
  const nested = nestedGroupOf(node)
  if (!nested || isSmartGroup(nested)) return ''
  const chain = store.nodeIndex.value.resolve(node.name)
  return chain[chain.length - 1] ?? nested.now
}

function tagLabel(node: NodeItem, tag: string): string {
  if (tag === 'chained') {
    return node.dialer_proxy ? tr('链式 · {0}', { 0: node.dialer_proxy }) : tr('链式')
  }
  return tag
}

const subtitle = computed(() => {
  const group = props.group
  if (!group) return ''
  return group.kind !== 'manual' && !group.fixed ? tr('点选后固定使用该节点，可随时恢复自动') : ''
})

function nodeState(node: NodeItem): { delay: number | null; failed: boolean; delayKind: DelayKind | null } {
  const live = store.testResults.value[node.name]
  return live
    ? { delay: live.delay, failed: live.failed, delayKind: live.delay_kind ?? null }
    : { delay: node.delay_ms, failed: node.failed, delayKind: node.delay_kind ?? null }
}

function isSelected(node: NodeItem): boolean {
  return node.selected || props.group?.now === node.name
}

const queryTokens = computed(() => splitQueryTokens(query.value))

const nameTail = computed(() => nodeNameTails(props.group?.nodes.map((node) => node.name) ?? []))

const failedNodeCount = computed(() => {
  const group = props.group
  if (!group) return 0
  let count = 0
  for (const node of group.nodes) {
    if (!node.selected && isInfoNode(node.name)) continue
    if (nodeState(node).failed) count += 1
  }
  return count
})

const groupFavorites = computed<ReadonlySet<string>>(() =>
  props.group ? store.groupFavorites(props.group.name) : new Set(),
)

const favoriteCount = computed(() => {
  const group = props.group
  if (!group || groupFavorites.value.size === 0) return 0
  let count = 0
  for (const node of group.nodes) {
    if (!node.selected && isInfoNode(node.name)) continue
    if (groupFavorites.value.has(node.name)) count += 1
  }
  return count
})

function isFilterableProxyNode(node: NodeItem): boolean {
  return (
    !nestedGroupOf(node) &&
    !BUILTIN_POLICIES.has(node.name.toUpperCase()) &&
    !isInfoNode(node.name)
  )
}

const filterableNodes = computed(() => props.group?.nodes.filter(isFilterableProxyNode) ?? [])

const protocolFilters = computed<{ label: string; count: number }[]>(() => {
  const group = props.group
  if (!group) return []
  const counts = new Map<string, number>()
  for (const node of filterableNodes.value) {
    const rawType = node.node_type.trim().toLowerCase()
    if (!rawType || NON_PROTOCOL_TYPES.has(rawType)) continue
    const label = protocolLabel(node.node_type).trim()
    if (label) counts.set(label, (counts.get(label) ?? 0) + 1)
  }
  return [...counts.entries()]
    .sort((a, b) => b[1] - a[1] || compareText(a[0], b[0]))
    .slice(0, MAX_PROTOCOL_FILTERS)
    .map(([label, count]) => ({ label, count }))
})

const regionFilters = computed<NodeRegionCount[]>(() =>
  collectNodeRegions(filterableNodes.value.map((node) => node.name)),
)

watch(protocolFilters, (items) => {
  if (activeProtocol.value && !items.some((item) => item.label === activeProtocol.value)) {
    activeProtocol.value = null
  }
})

watch(regionFilters, (items) => {
  if (activeRegion.value && !items.some((item) => item.id === activeRegion.value)) {
    activeRegion.value = null
  }
})

watch(favoriteCount, (count) => {
  if (count === 0 && favoritesOnly.value) {
    favoritesOnly.value = false
  }
})

function toggleProtocolFilter(label: string) {
  activeProtocol.value = activeProtocol.value === label ? null : label
}

function toggleRegionFilter(id: NodeRegionId) {
  activeRegion.value = activeRegion.value === id ? null : id
}

function toggleFavorite(node: NodeItem) {
  const group = props.group
  if (!group || isSwitching.value) return
  store.toggleFavoriteNode(group.name, node.name)
}

const hasActiveFilter = computed(
  () =>
    queryTokens.value.length > 0 ||
    Boolean(activeProtocol.value) ||
    Boolean(activeRegion.value) ||
    (favoritesOnly.value && favoriteCount.value > 0) ||
    (hideFailed.value && failedNodeCount.value > 0),
)

const activeFilters = computed<string[]>(() => {
  const labels: string[] = []
  if (activeRegion.value) labels.push(nodeRegionLabel(activeRegion.value))
  if (activeProtocol.value) labels.push(activeProtocol.value)
  if (favoritesOnly.value && favoriteCount.value > 0) labels.push(tr('仅看收藏'))
  if (hideFailed.value && failedNodeCount.value > 0) labels.push(tr('隐藏超时'))
  return labels
})
const displayTitle = computed(() =>
  activeFilters.value.length ? tr('显示选项，已筛选：{0}', { 0: activeFilters.value.join('、') }) : tr('显示选项'),
)

const filterToggle = ref<HTMLButtonElement | null>(null)

function clearFilters() {
  activeProtocol.value = null
  activeRegion.value = null
  favoritesOnly.value = false
  hideFailed.value = false
}

/** The button leaves with the filters it clears; the one beside it keeps the focus. */
function clearActiveFilters() {
  clearFilters()
  filterToggle.value?.focus({ preventScroll: true })
}

function resetFilters() {
  query.value = ''
  clearFilters()
}

function canTestNode(node: NodeItem): boolean {
  if (nestedGroupOf(node)) return false
  if (BUILTIN_POLICIES.has(node.name.toUpperCase()) || isInfoNode(node.name)) return false
  return true
}

/** Freeze delay sort order and hidden-failed set while a latency test runs so rows stay steady under pointer/touch (R3). */
const frozenOrder = ref<ReadonlyMap<string, number> | null>(null)
const frozenFailedNames = ref<ReadonlySet<string> | null>(null)

function captureFrozenTestState() {
  const group = props.group
  if (!group) return
  const currentOrder = sortProxyNodes(group.nodes, {
    sort: sortMode.value,
    favorites: groupFavorites.value,
    getDelayState: (node) => {
      const state = nodeState(node)
      return { delay_ms: state.delay, failed: state.failed }
    },
  })
  frozenOrder.value = buildFrozenNodeOrder(currentOrder)
  const failed = new Set<string>()
  for (const node of group.nodes) {
    if (nodeState(node).failed) failed.add(node.name)
  }
  frozenFailedNames.value = failed
}

watch(
  [() => store.testing.value, modalOpen, () => props.group?.name] as const,
  ([isTesting, isOpen]) => {
    if (isTesting && isOpen) {
      captureFrozenTestState()
    } else if (!isTesting) {
      frozenOrder.value = null
      frozenFailedNames.value = null
    }
  },
  { immediate: true },
)

watch(sortMode, (nextSort) => {
  if (store.testing.value && modalOpen.value && nextSort === 'delay') {
    captureFrozenTestState()
    return
  }
  if (frozenOrder.value) frozenOrder.value = null
})

watch(hideFailed, (next) => {
  if (!store.testing.value) return
  if (!next) {
    frozenFailedNames.value = null
    return
  }
  const failed = new Set<string>()
  for (const node of props.group?.nodes ?? []) {
    if (nodeState(node).failed) failed.add(node.name)
  }
  frozenFailedNames.value = failed
})

function isHiddenByFailed(node: NodeItem): boolean {
  if (node.selected) return false
  if (store.testing.value && frozenFailedNames.value) {
    return frozenFailedNames.value.has(node.name)
  }
  return nodeState(node).failed
}

const filteredResult = computed(() => {
  const group = props.group
  if (!group) return { nodes: [] as NodeItem[], hiddenFailedMatched: 0 }
  const tokens = queryTokens.value
  const protocol = activeProtocol.value
  const region = activeRegion.value
  const onlyFavorites = favoritesOnly.value && favoriteCount.value > 0
  const skipFailures = hideFailed.value && (failedNodeCount.value > 0 || (frozenFailedNames.value?.size ?? 0) > 0)
  const favs = groupFavorites.value
  let hiddenFailedMatched = 0
  const matched = group.nodes.filter((node) => {
    if (!tokens.length && !node.selected && isInfoNode(node.name)) return false
    if (protocol) {
      if (!isFilterableProxyNode(node) || protocolLabel(node.node_type).trim() !== protocol) {
        return false
      }
    }
    if (region) {
      if (!isFilterableProxyNode(node) || !matchesNodeRegion(node.name, region)) {
        return false
      }
    }
    if (onlyFavorites && !favs.has(node.name)) {
      return false
    }
    if (tokens.length) {
      const haystack = [
        node.name,
        node.provider_name ?? '',
        ...protocolSearchTerms(node.node_type),
        node.dialer_proxy ?? '',
        viaOf(node),
        ...node.tags,
        ...node.tags.map((tag) => tagLabel(node, tag)),
      ].join(' ')
      if (!matchesTokens(haystack, tokens)) return false
    }
    if (skipFailures && isHiddenByFailed(node)) {
      hiddenFailedMatched += 1
      return false
    }
    return true
  })
  if (sortMode.value === 'default' && !favs.size) return { nodes: matched, hiddenFailedMatched }
  const sorted = sortProxyNodes(matched, {
    sort: sortMode.value,
    favorites: favs,
    frozenOrder: frozenOrder.value,
    getDelayState: (node) => {
      const state = nodeState(node)
      return { delay_ms: state.delay, failed: state.failed }
    },
  })
  return { nodes: sorted, hiddenFailedMatched }
})

const filteredNodes = computed(() => filteredResult.value.nodes)
const hiddenFailedByFilterCount = computed(() => filteredResult.value.hiddenFailedMatched)

interface PickerRowModel {
  node: NodeItem
  index: number
  selected: boolean
  fixed: boolean
  favorited: boolean
  nameParts: NameParts
  nestedGroup: NodeGroup | null
  nestedLabel: string
  nestedSmart: boolean
  via: string
  protocol: string
  chain: string
  capabilities: string
  warning: string
  canTest: boolean
  delayLabel: string
  delayKind: DelayKind | null
  delayHistory: readonly NodeDelaySample[]
  delayHistoryTitle: string
  tone: string
  testing: boolean
}

const VIRTUAL_THRESHOLD = 40
const windowed = computed(() => filteredNodes.value.length > VIRTUAL_THRESHOLD)
const vlist = useVirtualList(computed(() => filteredNodes.value.length), () => rowHeight.value, 4)

// Slice before formatting names, tags and nested routes. Keep absolute indices
// for keyboard navigation and error labels even after the window moves.
const visibleRows = computed<PickerRowModel[]>(() => {
  const group = props.group
  if (!group) return []
  const favs = groupFavorites.value
  const pending = store.pendingTests.value
  const nodes = filteredNodes.value
  const { start, end } = windowed.value ? vlist.window.value : { start: 0, end: nodes.length }
  return nodes.slice(start, end).map((node, offset) => {
    const index = start + offset
    const nested = nestedGroupOf(node)
    const state = nodeState(node)
    const chain = node.dialer_proxy || node.tags.includes('chained') ? tagLabel(node, 'chained') : ''
    const capabilities = node.tags.filter((tag) => tag !== 'chained').join(' · ')
    const warning = store.app.value?.insecure_node_marks && node.insecure?.length
      ? tr('不安全：{0}', { 0: node.insecure.map(insecureReasonLabel).join('、') })
      : ''
    return {
      node,
      index,
      selected: isSelected(node),
      fixed: group.fixed === node.name,
      favorited: favs.has(node.name),
      nameParts: splitNodeName(node.name, nameTail.value(node.name, props.compact ? 6 : 10), query.value),
      nestedGroup: nested,
      nestedLabel: nested ? groupTypeLabel(nested) : '',
      nestedSmart: nested ? isSmartGroup(nested) : false,
      via: nested ? viaOf(node) : '',
      protocol: rowProtocol(node),
      chain,
      capabilities,
      warning,
      canTest: canTestNode(node),
      delayLabel: delayText(state.delay, state.failed),
      delayKind: state.failed ? null : state.delayKind,
      delayHistory: store.nodeDelaySamples(node.name),
      delayHistoryTitle: formatDelayHistoryTitle(store.nodeDelaySamples(node.name)),
      tone: delayTone(state.delay, state.failed),
      testing: pending.has(node.name),
    }
  })
})

let lastContentTop = 0
let activeScroller: HTMLElement | null = null

watch(
  [modalOpen, listEl, windowed, () => filteredNodes.value.length],
  ([isOpen, container, isWindowed], _, onCleanup) => {
    if (!isOpen || !container || !isWindowed) {
      activeScroller = null
      return
    }
    const scroller = container.closest<HTMLElement>('.modal-body')
    if (!scroller) return
    activeScroller = scroller
    const syncScroll = () => vlist.measure(scroller, lastContentTop)
    const measure = () => {
      const item = container.querySelector<HTMLElement>('.node-picker-item:not(.failed)')
      const measuredHeight = item?.offsetHeight
      if (measuredHeight && measuredHeight > 20) {
        rowHeight.value = Math.round(measuredHeight) + 2
      }
      lastContentTop = listContentTop(container, scroller)
      syncScroll()
    }
    measure()
    scroller.addEventListener('scroll', syncScroll, { passive: true })
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure)
    observer?.observe(scroller)
    const head = scroller.querySelector('.node-picker-head')
    if (head) observer?.observe(head)
    onCleanup(() => {
      observer?.disconnect()
      scroller.removeEventListener('scroll', syncScroll)
      if (activeScroller === scroller) activeScroller = null
    })
  },
  { flush: 'post' },
)

watch([query, activeProtocol, activeRegion, favoritesOnly, hideFailed, sortMode, () => props.group?.name], () => {
  vlist.reset(activeScroller)
})

const fastestCandidate = computed<{ node: NodeItem; delay: number } | null>(() => {
  const group = props.group
  if (!group || !canPickNode(group) || !kernelRunning.value) return null
  let best: { node: NodeItem; delay: number } | null = null
  for (const node of filterableNodes.value) {
    const state = nodeState(node)
    if (state.failed || state.delay == null || state.delay <= 0) continue
    if (!best || state.delay < best.delay) {
      best = { node, delay: state.delay }
    }
  }
  if (!best) return null
  if (group.kind === 'manual' ? isSelected(best.node) : group.fixed === best.node.name || (!group.fixed && isSelected(best.node))) {
    return null
  }
  return best
})

const testingGroup = computed(
  () => Boolean(props.group) && (store.activeTest.value?.group === props.group!.name || Boolean(store.busy[`test:${props.group!.name}`])),
)
const testDisabled = computed(() => !canTest.value || store.testing.value || isSwitching.value)
const unfixDisabled = computed(() => !kernelRunning.value || isSwitching.value)

function requestClose() {
  if (isSwitching.value) return
  emit('close')
}

function initialFocus(): HTMLElement | null | undefined {
  const group = props.group
  if (!group) return undefined
  if (typeof window !== 'undefined' && window.matchMedia?.('(pointer: coarse)').matches === true) {
    return undefined
  }
  const activeName = group.fixed || group.now || filteredNodes.value[0]?.name
  if (!activeName) return undefined
  return document.querySelector<HTMLElement>(`[data-picker-node="${CSS.escape(activeName)}"]`)
}

async function pickNode(node: NodeItem, fastestDelay?: number) {
  const group = props.group
  if (!group || !canPickNode(group) || isSwitching.value || offlineAutoGroup.value) return
  const alreadyNoop = group.kind === 'manual' ? isSelected(node) : group.fixed === node.name
  if (alreadyNoop) {
    failedNode.value = null
    emit('close')
    return
  }

  switchingNode.value = node.name
  failedNode.value = null
  const beforeFailure = snap.value.failure
  const beforeNodesError = snap.value.nodes_error
  try {
    const result = await store.selectNode(group.name, node.name)
    const afterGroup = result?.node_catalog.find((item) => item.name === group.name)
    const afterNode = afterGroup?.nodes.find((item) => item.name === node.name)
    const targetActive = Boolean(
      afterGroup &&
        (group.kind === 'manual'
          ? afterGroup.now === node.name || afterNode?.selected
          : afterGroup.fixed === node.name || afterGroup.now === node.name || afterNode?.selected),
    )
    const newErr =
      (result?.nodes_error && result.nodes_error !== beforeNodesError ? result.nodes_error : null) ||
      (result?.failure && result.failure !== beforeFailure ? result.failure : null)

    if (result && !newErr && targetActive) {
      failedNode.value = null
      if (fastestDelay != null) {
        store.toast(tr('已切至最快节点：{0} ({1})', { 0: node.name, 1: delayText(fastestDelay, false) }), 'success')
      }
      emit('close')
      return
    }
    const reason =
      newErr ||
      result?.nodes_error ||
      result?.failure ||
      result?.notice ||
      store.lastRunError.value ||
      tr('节点切换失败')
    failedNode.value = { name: node.name, reason }
  } finally {
    switchingNode.value = null
  }
}

function pickFastest() {
  const best = fastestCandidate.value
  if (!best) return
  void pickNode(best.node, best.delay)
}

async function unfix() {
  const group = props.group
  if (!group || !group.fixed || unfixDisabled.value) return
  unfixing.value = true
  failedNode.value = null
  const beforeFailure = snap.value.failure
  const beforeNodesError = snap.value.nodes_error
  try {
    const result = await store.unfixGroup(group.name)
    const afterGroup = result?.node_catalog.find((item) => item.name === group.name)
    const newErr =
      (result?.nodes_error && result.nodes_error !== beforeNodesError ? result.nodes_error : null) ||
      (result?.failure && result.failure !== beforeFailure ? result.failure : null)
    if (result && !newErr && !afterGroup?.fixed) {
      emit('close')
    }
  } finally {
    unfixing.value = false
  }
}

const menuItems = computed<MenuItem[]>(() => {
  const group = props.group
  if (!group) return []
  const items: MenuItem[] = []
  const best = fastestCandidate.value
  if (best) {
    items.push({
      id: 'fastest',
      label: tr('选最快'),
      icon: 'check',
      badge: delayText(best.delay, false),
      disabled: isSwitching.value,
      reason: tr('切换中'),
      testId: 'node-picker-fastest',
    })
  }
  if (failedNodeCount.value > 0) {
    const reason = !canTest.value ? tr('未连接') : store.testing.value ? tr('测速中') : isSwitching.value ? tr('切换中') : undefined
    items.push({
      id: 'retest-failed',
      label: tr('重测超时'),
      icon: 'refresh',
      badge: failedNodeCount.value,
      disabled: Boolean(reason),
      reason,
      testId: 'node-picker-retest-failed',
    })
  }
  items.push({
    id: 'open-proxies',
    label: tr('前往代理页'),
    icon: 'globe',
    disabled: isSwitching.value,
    reason: tr('切换中'),
    testId: 'node-picker-open-proxies',
  })
  return items
})

function onMenuSelect(item: MenuItem) {
  menuOpen.value = false
  if (item.id === 'fastest') pickFastest()
  else if (item.id === 'retest-failed' && props.group) void store.retestFailedNodes(props.group.name)
  else if (item.id === 'open-proxies') openInProxies()
}

/** Phones have no hover: one button per row opens what the desktop reveals in place. */
const rowMenuItems = computed<MenuItem[]>(() => {
  const node = rowMenuNode.value
  const group = props.group
  if (!node || !group) return []
  const items: MenuItem[] = []
  if (canTestNode(node)) {
    const reason = !canTest.value ? tr('未连接') : store.testing.value ? tr('测速中') : undefined
    items.push({ id: 'test', label: tr('测试延迟'), icon: 'zap', disabled: Boolean(reason), reason, testId: 'picker-row-test' })
  }
  items.push({
    id: 'favorite',
    label: groupFavorites.value.has(node.name) ? tr('取消收藏') : tr('收藏节点'),
    icon: 'star',
    testId: 'picker-row-favorite',
  })
  return items
})

function onRowMenuSelect(item: MenuItem) {
  const node = rowMenuNode.value
  rowMenuNode.value = null
  if (!node) return
  if (item.id === 'test') void store.testNode(node.name)
  else if (item.id === 'favorite') toggleFavorite(node)
}

function openInProxies() {
  const group = props.group
  if (!group || isSwitching.value) return
  emit('close')
  store.go('proxies', group.name)
}

function focusSearchInput() {
  document.querySelector<HTMLElement>('[data-testid="node-picker-search"]')?.focus({ preventScroll: true })
}

async function focusRowAt(targetIndex: number) {
  const total = filteredNodes.value.length
  if (total <= 0) return
  const clamped = Math.min(Math.max(0, targetIndex), total - 1)
  const target = filteredNodes.value[clamped]
  if (!target) return
  if (windowed.value) {
    const scroller = activeScroller ?? listEl.value?.closest<HTMLElement>('.modal-body') ?? null
    if (scroller) {
      const start = vlist.window.value.start
      const end = vlist.window.value.end
      if (clamped < start || clamped >= end) {
        scroller.scrollTop = Math.max(0, lastContentTop + clamped * rowHeight.value - scroller.clientHeight / 3)
        vlist.measure(scroller, lastContentTop)
        await nextTick()
      }
    }
  }
  const el = listEl.value?.querySelector<HTMLElement>(
    `[data-picker-node="${CSS.escape(target.name)}"]:not(:disabled)`,
  )
  if (el) {
    el.focus({ preventScroll: false })
    el.scrollIntoView?.({ block: 'nearest' })
  }
}

function onRowKeydown(event: KeyboardEvent, rowIndex: number) {
  if (event.key === 'ArrowDown') {
    event.preventDefault()
    void focusRowAt(rowIndex + 1)
    return
  }
  if (event.key === 'ArrowUp') {
    event.preventDefault()
    if (rowIndex <= 0) {
      focusSearchInput()
    } else {
      void focusRowAt(rowIndex - 1)
    }
    return
  }
  if (event.key === 'Home') {
    event.preventDefault()
    void focusRowAt(0)
    return
  }
  if (event.key === 'End') {
    event.preventDefault()
    void focusRowAt(filteredNodes.value.length - 1)
  }
}

function onSearchKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && query.value) {
    event.preventDefault()
    event.stopPropagation()
    query.value = ''
    return
  }
  if (event.key === 'ArrowDown') {
    if (filteredNodes.value.length > 0 && !offlineAutoGroup.value) {
      event.preventDefault()
      void focusRowAt(0)
    }
    return
  }
  if (event.key === 'Enter' && queryTokens.value.length > 0 && filteredNodes.value.length > 0) {
    event.preventDefault()
    if (filteredNodes.value.length === 1 && !rowDisabled.value) {
      void pickNode(filteredNodes.value[0]!)
      return
    }
    void focusRowAt(0)
  }
}
</script>

<template>
  <Modal
    :open="modalOpen"
    :title="group?.name ?? ''"
    :subtitle="subtitle"
    :detent="group && group.nodes.length >= 9 ? 'tall' : 'auto'"
    :before-close="() => !isSwitching"
    :initial-focus="initialFocus"
    @close="requestClose"
  >
    <div v-if="group" class="node-picker" data-testid="home-node-picker" :data-group="group.name">
      <div class="node-picker-head" data-testid="node-picker-head">
        <div class="node-picker-toolbar">
          <label class="search node-picker-search">
            <Icon name="search" :size="15" />
            <input
              v-model="query"
              type="search"
              :placeholder="compact ? tr('搜索') : tr('名称、来源或协议')"
              :aria-label="tr('搜索节点、来源、协议或标签')"
              :disabled="isSwitching"
              data-testid="node-picker-search"
              @keydown="onSearchKeydown"
            />
            <button
              v-if="query"
              type="button"
              class="icon-btn xs"
              :aria-label="tr('清空筛选')"
              data-testid="node-picker-search-clear"
              @click="query = ''"
            >
              <Icon name="x" :size="13" />
            </button>
          </label>

          <button
            v-if="testingGroup"
            type="button"
            class="btn ghost sm node-picker-tool"
            :title="tr('取消当前测速')"
            data-testid="node-picker-cancel-test"
            @click="store.cancelNodeTest()"
          >
            <Icon name="x" :size="14" />
            <span>{{ tr('取消') }}</span>
          </button>

          <button
            type="button"
            class="btn ghost sm node-picker-tool"
            :disabled="testDisabled"
            :aria-busy="testingGroup || undefined"
            :aria-label="testingGroup
              ? store.testProgress.value.total > 0
                ? tr('测速中 ({0}/{1})', { 0: store.testProgress.value.tested, 1: store.testProgress.value.total })
                : tr('测速中')
              : tr('测试该组延迟')"
            :title="canTest ? tr('测试该组延迟') : tr('连接后才能测速')"
            data-testid="node-picker-test"
            @click="store.testGroup(group.name)"
          >
            <span v-if="testingGroup" class="spinner xs" aria-hidden="true" />
            <Icon v-else name="zap" :size="14" />
            <span v-if="testingGroup && store.testProgress.value.total > 0" class="picker-number">
              {{ store.testProgress.value.tested }}/{{ store.testProgress.value.total }}
            </span>
            <span v-else>{{ tr('测速') }}</span>
          </button>

          <div class="node-picker-display" :class="{ filtered: activeFilters.length > 0 }">
            <button
              ref="filterToggle"
              type="button"
              class="icon-btn node-picker-touch"
              :class="{ active: filtersOpen }"
              :aria-expanded="filtersOpen"
              aria-controls="node-picker-display"
              :aria-label="displayTitle"
              :title="displayTitle"
              data-testid="node-picker-filter-toggle"
              @click="filtersOpen = !filtersOpen"
            >
              <Icon name="sliders" :size="16" />
            </button>
            <button
              v-if="activeFilters.length"
              type="button"
              class="node-picker-clear"
              :aria-label="tr('清除筛选：{0}', { 0: activeFilters.join('、') })"
              :title="tr('清除筛选：{0}', { 0: activeFilters.join('、') })"
              data-testid="node-picker-clear-active"
              @click="clearActiveFilters"
            >
              <span class="picker-number">{{ activeFilters.length }}</span>
              <Icon name="x" :size="13" />
            </button>
          </div>

          <div class="menu-anchor">
            <button
              type="button"
              class="icon-btn node-picker-touch menu-trigger"
              :aria-label="tr('更多操作')"
              :title="tr('更多操作')"
              aria-haspopup="menu"
              :aria-expanded="menuOpen"
              data-testid="node-picker-more"
              @click="menuOpen = !menuOpen"
            >
              <Icon name="more" :size="16" />
            </button>
            <Menu :open="menuOpen" :items="menuItems" :label="tr('更多操作')" @select="onMenuSelect" @close="menuOpen = false" />
          </div>
        </div>

        <div v-if="filtersOpen" id="node-picker-display" class="node-picker-filters" data-testid="node-picker-filters">
          <Segmented
            v-model="sortMode"
            :options="SORT_OPTIONS"
            size="sm"
            :label="tr('排序')"
            :disabled="isSwitching"
            data-testid="node-picker-sort"
          />
          <div v-if="favoriteCount > 0 || failedNodeCount > 0 || hideFailed || protocolFilters.length" class="node-picker-chip-row" role="group" :aria-label="tr('筛选')" data-testid="node-picker-protocol-filters">
            <button
              v-if="favoriteCount > 0"
              type="button"
              class="chip-btn node-picker-chip"
              :class="{ active: favoritesOnly }"
              :aria-pressed="favoritesOnly"
              :disabled="isSwitching"
              data-testid="node-picker-favorites-only"
              @click="favoritesOnly = !favoritesOnly"
            >
              <span>{{ tr('仅看收藏') }}</span>
              <span class="node-picker-chip-count">{{ favoriteCount }}</span>
            </button>
            <button
              v-if="failedNodeCount > 0 || hideFailed"
              type="button"
              class="chip-btn node-picker-chip"
              :class="{ active: hideFailed }"
              :aria-pressed="hideFailed"
              :disabled="isSwitching"
              data-testid="node-picker-hide-failed"
              @click="hideFailed = !hideFailed"
            >
              <span>{{ tr('隐藏超时') }}</span>
              <span v-if="failedNodeCount > 0" class="node-picker-chip-count">{{ failedNodeCount }}</span>
            </button>
            <button
              v-for="proto in protocolFilters"
              :key="proto.label"
              type="button"
              class="chip-btn node-picker-chip"
              :class="{ active: activeProtocol === proto.label }"
              :aria-pressed="activeProtocol === proto.label"
              :disabled="isSwitching"
              :data-testid="`picker-protocol-${proto.label}`"
              @click="toggleProtocolFilter(proto.label)"
            >
              <span>{{ proto.label }}</span>
              <span class="node-picker-chip-count">{{ proto.count }}</span>
            </button>
          </div>
          <div v-if="regionFilters.length" class="node-picker-chip-row" role="group" :aria-label="tr('按地区筛选')" data-testid="node-picker-region-filters">
            <button
              v-for="region in regionFilters"
              :key="region.id"
              type="button"
              class="chip-btn node-picker-chip"
              :class="{ active: activeRegion === region.id }"
              :aria-pressed="activeRegion === region.id"
              :disabled="isSwitching"
              :data-testid="`picker-region-${region.id}`"
              @click="toggleRegionFilter(region.id)"
            >
              <span>{{ nodeRegionLabel(region.id) }}</span>
              <span class="node-picker-chip-count">{{ region.count }}</span>
            </button>
          </div>
        </div>

        <p v-if="!kernelRunning && (offlineAutoGroup || !offlineProbe)" class="muted small node-picker-offline" data-testid="node-picker-offline-hint">
          {{ !offlineProbe
            ? (offlineAutoGroup ? tr('内核没有运行，连接后才能固定节点、测速或恢复自动。') : tr('未连接时无法测速或恢复自动，连接后可用。'))
            : tr('未连接时可测速；固定节点或恢复自动仍需连接。') }}
        </p>
      </div>

      <EmptyState
        v-if="!filteredNodes.length && hideFailed && hiddenFailedByFilterCount > 0"
        variant="no-match"
        compact
        :title="tr('匹配的 {0} 个节点均已超时', { 0: hiddenFailedByFilterCount })"
        :description="tr('当前开启了「隐藏超时」，可先显示超时节点或仅重测超时节点。')"
        data-testid="node-picker-empty"
      >
        <template #action>
          <button type="button" class="btn primary sm" data-testid="node-picker-show-failed" @click="hideFailed = false">
            {{ tr('显示超时节点') }}
          </button>
          <button type="button" class="btn ghost sm" data-testid="node-picker-clear-filter" @click="resetFilters">
            {{ tr('重置筛选') }}
          </button>
        </template>
      </EmptyState>
      <EmptyState
        v-else-if="!filteredNodes.length && hasActiveFilter"
        variant="no-match"
        compact
        data-testid="node-picker-empty"
      >
        <template #action>
          <button type="button" class="btn ghost sm" data-testid="node-picker-clear-filter" @click="resetFilters">
            {{ !queryTokens.length ? tr('重置筛选') : tr('清空筛选') }}
          </button>
        </template>
      </EmptyState>
      <EmptyState
        v-else-if="!filteredNodes.length"
        variant="no-data"
        compact
        :title="tr('没有可选节点')"
        :description="tr('当前代理组暂无可切换的节点。')"
        data-testid="node-picker-empty"
      />
      <div v-else ref="listEl" class="node-picker-list" data-testid="node-picker-list">
        <div
          v-if="windowed && vlist.offset.value"
          class="node-picker-spacer"
          :style="{ height: `${vlist.offset.value - 2}px` }"
          aria-hidden="true"
        />
        <div
          v-for="row in visibleRows"
          :key="row.node.name"
          class="node-picker-item"
          :class="{
            active: row.selected,
            favorited: row.favorited,
            switching: switchingNode === row.node.name,
            failed: failedNode?.name === row.node.name,
          }"
          :data-node-item="row.node.name"
        >
          <div class="node-picker-line">
            <button
              type="button"
              class="node-picker-row"
              :class="{ active: row.selected, switching: switchingNode === row.node.name }"
              :data-picker-node="row.node.name"
              :data-testid="`picker-node-${row.node.name}`"
              :disabled="offlineAutoGroup"
              :title="offlineAutoGroup ? tr('内核没有运行，连接后才能固定节点') : row.node.name"
              :aria-current="row.selected ? 'true' : undefined"
              :aria-busy="switchingNode === row.node.name || undefined"
              :aria-disabled="rowDisabled || undefined"
              :aria-describedby="failedNode?.name === row.node.name ? `picker-error-${row.index}` : undefined"
              @click="pickNode(row.node)"
              @keydown="onRowKeydown($event, row.index)"
            >
              <span class="node-picker-body">
                <span class="node-picker-title-row">
                  <span class="node-name node-picker-name">
                    <NodeNameParts :parts="row.nameParts" />
                  </span>
                  <span v-if="row.warning" class="node-picker-warning" role="img" :title="row.warning" :aria-label="row.warning">
                    <Icon name="alert" :size="13" />
                  </span>
                  <span v-if="row.fixed" class="plain-tag" data-testid="picker-row-fixed">{{ tr('已固定') }}</span>
                  <span v-else-if="row.selected" class="sr-only" data-testid="picker-current-tag">{{ tr('当前') }}</span>
                </span>
                <span v-if="row.nestedGroup" class="node-meta node-via" data-testid="picker-node-via">
                  <span class="node-type strategy">{{ row.nestedLabel }}</span>
                  <span class="node-via-target" :title="row.via || undefined">
                    <template v-if="row.nestedSmart">{{ tr('按站点选择出口') }}</template>
                    <template v-else-if="row.via">→ <FlagText :text="row.via" /></template>
                    <template v-else>{{ kernelRunning ? tr('→ 等待测速') : tr('→ 连接后显示') }}</template>
                  </span>
                </span>
                <span
                  v-else-if="row.node.provider_name || row.protocol || row.chain || row.capabilities"
                  class="node-meta"
                  :class="{ 'with-provider': row.node.provider_name }"
                  :title="[row.node.provider_name, row.protocol, row.capabilities, row.chain].filter(Boolean).join(' · ')"
                  data-testid="picker-node-meta"
                >
                  <span v-if="row.node.provider_name" class="node-provider">
                    <HighlightText :text="row.node.provider_name" :query="query" />
                  </span>
                  <span v-if="row.protocol" class="node-type">{{ row.protocol }}</span>
                  <span v-if="row.capabilities" class="sr-only">{{ row.capabilities }}</span>
                  <span v-if="row.chain" class="node-tag chained">{{ row.chain }}</span>
                </span>
              </span>

              <span
                v-if="switchingNode === row.node.name"
                class="node-picker-state pending"
                role="status"
                data-testid="node-picker-switching"
              >
                <span class="spinner xs" aria-hidden="true" />
                <span>{{ tr('切换中') }}</span>
              </span>
            </button>

            <LatencySparkline
              v-if="switchingNode !== row.node.name && row.delayHistory.length >= 2"
              class="node-picker-sparkline"
              :samples="row.delayHistory"
              compact
              :show-summary="!compact"
            />

            <button
              v-if="!compact && switchingNode !== row.node.name"
              type="button"
              class="icon-btn node-picker-fav"
              :class="{ active: row.favorited }"
              :disabled="isSwitching"
              :aria-pressed="row.favorited"
              :aria-label="row.favorited ? tr('取消收藏') : tr('收藏节点')"
              :title="row.favorited ? tr('取消收藏') : tr('收藏节点')"
              :data-testid="`picker-fav-node-${row.node.name}`"
              @click.stop="toggleFavorite(row.node)"
            >
              <Icon name="star" class="star-icon" :size="13" :stroke="2" :filled="row.favorited" />
            </button>

            <button
              v-if="switchingNode !== row.node.name && row.canTest && (!compact || row.testing || row.delayLabel)"
              type="button"
              class="delay node-picker-node-test"
              :class="[
                row.tone,
                { busy: row.testing, untested: !row.delayLabel },
              ]"
              :disabled="!canTest || store.testing.value || isSwitching"
              :aria-busy="row.testing || undefined"
              :aria-label="tr('测速 {0}', { 0: row.node.name })"
              :title="canTest
                ? [
                    row.delayKind === 'tcping' && row.delayLabel ? tr('TCPing 握手延迟：{0}', { 0: row.delayLabel }) : tr('测试延迟'),
                    row.delayHistoryTitle,
                  ].filter(Boolean).join(' · ')
                : tr('连接后才能测速')"
              :data-testid="`picker-test-node-${row.node.name}`"
              @click.stop="store.testNode(row.node.name)"
            >
              <template v-if="row.testing">
                <span class="spinner xs" aria-hidden="true" />
                <span class="sr-only">{{ tr('测速中') }}</span>
              </template>
              <template v-else-if="row.delayLabel">
                <span v-if="row.delayKind === 'tcping'" class="delay-kind" data-testid="picker-delay-kind-tcping">TCP</span>
                {{ row.delayLabel }}
              </template>
              <Icon v-else name="zap" :size="13" class="delay-zap" />
            </button>
            <span
              v-else-if="switchingNode !== row.node.name && row.delayLabel"
              class="delay node-picker-delay-static"
              :class="row.tone"
              :title="[
                row.delayKind === 'tcping' ? tr('TCPing 握手延迟：{0}', { 0: row.delayLabel }) : '',
                row.delayHistoryTitle,
              ].filter(Boolean).join(' · ') || undefined"
            >
              <span v-if="row.delayKind === 'tcping'" class="delay-kind">TCP</span>
              {{ row.delayLabel }}
            </span>
            <button
              v-if="compact && switchingNode !== row.node.name"
              type="button"
              class="icon-btn node-picker-touch node-picker-row-more"
              :disabled="isSwitching"
              :aria-label="row.node.name + ' · ' + tr('更多操作')"
              :title="tr('更多操作')"
              aria-haspopup="menu"
              :aria-expanded="rowMenuNode?.name === row.node.name"
              :data-testid="`picker-row-more-${row.node.name}`"
              @click.stop="rowMenuNode = row.node"
            >
              <Icon name="more" :size="15" />
            </button>
          </div>

          <div
            v-if="failedNode?.name === row.node.name"
            :id="`picker-error-${row.index}`"
            class="node-picker-error field-error small"
            role="alert"
            data-testid="node-picker-error"
          >
            <Icon name="alert" :size="14" />
            <span class="grow">{{ tr(failedNode.reason) }}</span>
            <button
              type="button"
              class="btn ghost sm"
              :disabled="isSwitching"
              data-testid="node-picker-retry"
              @click="pickNode(row.node)"
            >{{ tr('重试') }}</button>
          </div>
        </div>
        <div
          v-if="windowed && vlist.tail.value"
          class="node-picker-spacer"
          :style="{ height: `${vlist.tail.value - 2}px` }"
          aria-hidden="true"
        />
      </div>
      <Menu
        v-if="compact"
        :open="Boolean(rowMenuNode)"
        :items="rowMenuItems"
        :label="rowMenuNode ? rowMenuNode.name + ' · ' + tr('更多操作') : undefined"
        @select="onRowMenuSelect"
        @close="rowMenuNode = null"
      />
    </div>
    <template v-if="group?.fixed" #footer>
      <button
        type="button"
        class="btn ghost node-picker-unfix"
        :disabled="unfixDisabled"
        :aria-busy="unfixing || undefined"
        :title="kernelRunning ? tr('解除固定，由组策略重新选择节点') : tr('内核没有运行')"
        data-testid="node-picker-unfix"
        @click="unfix"
      >
        <span v-if="unfixing" class="spinner xs" aria-hidden="true" />
        {{ tr('恢复自动') }}
      </button>
    </template>
  </Modal>
</template>

<style scoped>
.node-picker-head {
  margin-top: 0;
  background: var(--overlay-surface);
}

/* Room for the ··· menu below the toolbar when a group has only a few nodes. */
.node-picker {
  min-height: 220px;
}

.node-picker-display {
  display: flex;
  flex: none;
  align-items: center;
  border-radius: var(--radius-control);
}

.node-picker-display .icon-btn {
  color: var(--text-2);
}

.node-picker-display .icon-btn.active,
.node-picker-display.filtered > button {
  color: var(--accent-ink);
}

.node-picker-display.filtered {
  background: var(--accent-soft);
}

.node-picker-display.filtered .icon-btn {
  background: transparent;
}

.node-picker-clear {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: var(--input-h);
  padding: 0 9px 0 2px;
  border-radius: var(--radius-control);
  font-size: var(--text-xs);
}

.node-picker-filters {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 10px;
  min-width: 0;
}

.node-picker-chip-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.node-picker-chip {
  flex: none;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 10px;
  font-size: var(--text-xs);
}

.node-picker-chip:focus-visible,
.node-picker-clear:focus-visible,
.node-picker-fav:focus-visible,
.node-picker-node-test:focus-visible {
  outline: 2px solid var(--accent-ring);
  outline-offset: 2px;
}

.picker-number,
.node-picker-chip-count {
  font-variant-numeric: tabular-nums;
}

.node-picker-chip-count {
  font-size: max(var(--font-min), 11px);
  opacity: 0.72;
}

.node-picker-warning {
  flex: none;
  display: inline-flex;
  color: var(--fair-ink);
}

.icon-btn.node-picker-fav {
  position: relative;
  flex: none;
  width: 28px;
  height: 28px;
  border-radius: 8px;
  color: var(--text-3);
}

.node-picker-fav:hover:not(:disabled),
.node-picker-fav.active {
  color: var(--accent-ink);
}

/* Row actions wait for hover or focus; screens without hover keep them visible. */
@media (hover: hover) {
  .node-picker-fav,
  .node-picker-node-test.untested:not(.busy) {
    opacity: 0;
    transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease);
  }

  .node-picker-item:is(:hover, :focus-within) :is(.node-picker-fav, .node-picker-node-test.untested) {
    opacity: 1;
  }
}

.node-picker-line {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}

.node-picker-line .node-picker-row {
  flex: 1 1 auto;
  min-width: 0;
  width: auto;
}

.node-picker-body .node-meta.with-provider {
  display: flex;
  align-items: center;
}

.node-meta.with-provider .chained {
  overflow: hidden;
  text-overflow: ellipsis;
}

.node-picker-node-test {
  position: relative;
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 50px;
  height: 26px;
  margin-right: 7px;
  padding: 0 9px;
  border-radius: var(--radius-control);
  background: transparent;
  font-size: max(var(--font-min), 11.5px);
  font-weight: 640;
  font-variant-numeric: tabular-nums;
}

.node-picker-node-test:hover:not(:disabled) {
  background: var(--hover);
  box-shadow: none;
}

.node-picker-node-test.untested {
  min-width: 32px;
  padding: 0 6px;
  color: var(--text-3);
}

.node-picker-node-test.untested:hover:not(:disabled) {
  color: var(--accent-ink);
}

.node-picker-node-test:disabled {
  opacity: 0.48;
  cursor: not-allowed;
}

.node-picker-delay-static {
  flex: none;
  margin-right: 10px;
}

.node-picker-sparkline {
  flex: none;
  margin-right: 4px;
}

.node-picker-row-more {
  flex: none;
  color: var(--text-3);
}

.node-picker .delay-kind {
  margin-right: 3px;
  font-size: max(var(--font-min), 10px);
  font-weight: 640;
  letter-spacing: 0.02em;
  opacity: 0.78;
}

.node-picker-spacer {
  flex: none;
  pointer-events: none;
}

:global(.node-picker .node-meta > .node-tag:first-child::before) {
  content: none;
  margin: 0;
}

:global(.compact .node-picker-toolbar .node-picker-search) {
  height: var(--touch-min);
}

:global(.compact .node-picker-toolbar .btn.node-picker-tool) {
  height: var(--touch-min);
}

:global(.compact .node-picker-toolbar .node-picker-clear) {
  height: var(--touch-min);
}

:global(.compact .node-picker .icon-btn.node-picker-touch) {
  width: var(--touch-min);
  height: var(--touch-min);
}

:global(.compact .node-picker-toolbar) {
  gap: 2px;
}

:global(.compact .node-picker-chip) {
  height: var(--touch-min);
  padding: 0 12px;
}

:global(.compact .node-picker-node-test) {
  margin-right: 0;
}

:global(.compact .node-picker-node-test) {
  min-height: 30px;
}

@media (hover: none), (max-width: 759px) {
  .icon-btn.node-picker-fav {
    width: var(--touch-min);
  }
  .node-picker-node-test:is(*, .untested) {
    min-width: var(--touch-min);
    min-height: 30px;
  }
  .node-picker-node-test::after {
    content: '';
    position: absolute;
    inset: -7px 0;
  }
}

@media (prefers-reduced-motion: reduce) {
  .node-picker-item,
  .node-picker-fav,
  .node-picker-node-test {
    transition: none;
  }
}
</style>

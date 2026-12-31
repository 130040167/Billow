<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, useId, watch } from 'vue'
import EmptyState from './EmptyState.vue'
import GroupMark from './GroupMark.vue'
import Icon from './Icon.vue'
import LatencySparkline, { formatDelayHistoryTitle } from './LatencySparkline.vue'
import Menu, { type MenuItem } from './Menu.vue'
import NodeNameParts from './NodeNameParts.vue'
import Segmented from './Segmented.vue'
import {
  canPickNode,
  delayText,
  delayTone,
  groupTypeLabel,
  isInfoNode,
  isSmartGroup,
  protocolSearchTerms,
  rowProtocol,
} from '../lib/format'
import { tr } from '../lib/i18n'
import { insecureReasonLabel } from '../lib/i18n/diagnostics'
import { buildFrozenNodeOrder, sortProxyNodes, type ProxyNodeSort } from '../lib/proxyFilters'
import { matchesTokens, splitQueryTokens } from '../lib/search'
import { useStore } from '../lib/store'
import type { DelayKind, NodeDelaySample, NodeGroup, NodeItem } from '../lib/types'
import { registerLayer } from '../lib/ui/focus'
import { nodeNameTails, splitNodeName, type NameParts } from '../lib/ui/nodeName'
import { listContentTop, useVirtualList } from '../lib/ui/virtual'

const BUILTIN_POLICIES = new Set(['DIRECT', 'REJECT', 'REJECT-DROP', 'PASS', 'PASS-RULE', 'COMPATIBLE'])
const PICKER_SORT_KEY = 'billow:node-picker-sort'
const PICKER_HIDE_FAILED_KEY = 'billow:node-picker-hide-failed'
const VIRTUAL_THRESHOLD = 40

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

export interface AnchorBox {
  top: number
  bottom: number
  left: number
  right: number
  width: number
  height: number
}

const props = withDefaults(
  defineProps<{
    open?: boolean
    group: NodeGroup | null
    anchor?: AnchorBox | null
  }>(),
  { open: true, anchor: null },
)
const emit = defineEmits<{ close: [] }>()

const store = useStore()
const snap = computed(() => store.snapshot.value)
const kernelRunning = computed(() => snap.value.kernel_running)
const offlineProbe = computed(() => snap.value.offline_node_test)
const canTest = computed(() => kernelRunning.value || offlineProbe.value)
const panelOpen = computed(() => props.open && Boolean(props.group))
const titleId = useId()

const panelEl = ref<HTMLElement | null>(null)
const scrollerEl = ref<HTMLElement | null>(null)
const listEl = ref<HTMLElement | null>(null)
const searchInputEl = ref<HTMLInputElement | null>(null)
const rowHeight = ref(46)

const query = ref('')
const sortMode = ref<PickerSort>(readSortPref())
const hideFailed = ref<boolean>(readBoolPref(PICKER_HIDE_FAILED_KEY, false))
const menuOpen = ref(false)
const switchingNode = ref<string | null>(null)
const unfixing = ref(false)
const failedNode = ref<{ name: string; reason: string } | null>(null)

watch(sortMode, (value) => writeSortPref(value))
watch(hideFailed, (value) => writeBoolPref(PICKER_HIDE_FAILED_KEY, value))

watch(
  [() => props.open, () => props.group?.name] as const,
  ([isOpen], prev) => {
    if (isOpen || (prev && prev[1] !== props.group?.name)) {
      query.value = ''
      menuOpen.value = false
      switchingNode.value = null
      unfixing.value = false
      failedNode.value = null
    }
  },
)

const isSwitching = computed(
  () =>
    switchingNode.value !== null ||
    unfixing.value ||
    Boolean(props.group && store.busy[`select:${props.group.name}`]),
)
const offlineAutoGroup = computed(() => Boolean(props.group) && !kernelRunning.value && props.group!.kind !== 'manual')
const rowDisabled = computed(() => isSwitching.value || offlineAutoGroup.value)
const pinned = computed(() => Boolean(props.group && store.isHomeGroupPinned(props.group.name)))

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

function nodeState(node: NodeItem): { delay: number | null; failed: boolean; delayKind: DelayKind | null } {
  const live = store.testResults.value[node.name]
  return live
    ? { delay: live.delay, failed: live.failed, delayKind: live.delay_kind ?? null }
    : { delay: node.delay_ms, failed: node.failed, delayKind: node.delay_kind ?? null }
}

function isSelected(node: NodeItem): boolean {
  return node.selected || props.group?.now === node.name
}

function canTestNode(node: NodeItem): boolean {
  if (nestedGroupOf(node)) return false
  if (BUILTIN_POLICIES.has(node.name.toUpperCase()) || isInfoNode(node.name)) return false
  return true
}

function isFilterableProxyNode(node: NodeItem): boolean {
  return (
    !nestedGroupOf(node) &&
    !BUILTIN_POLICIES.has(node.name.toUpperCase()) &&
    !isInfoNode(node.name)
  )
}

const filterableNodes = computed(() => props.group?.nodes.filter(isFilterableProxyNode) ?? [])
const groupFavorites = computed<ReadonlySet<string>>(() =>
  props.group ? store.groupFavorites(props.group.name) : new Set(),
)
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
  [() => store.testing.value, panelOpen, () => props.group?.name] as const,
  ([isTesting, isOpen]) => {
    if (isTesting && isOpen) captureFrozenTestState()
    else if (!isTesting) {
      frozenOrder.value = null
      frozenFailedNames.value = null
    }
  },
  { immediate: true },
)

function isHiddenByFailed(node: NodeItem): boolean {
  if (node.selected) return false
  if (store.testing.value && frozenFailedNames.value) return frozenFailedNames.value.has(node.name)
  return nodeState(node).failed
}

const filteredNodes = computed(() => {
  const group = props.group
  if (!group) return [] as NodeItem[]
  const tokens = queryTokens.value
  const skipFailures = hideFailed.value && (failedNodeCount.value > 0 || (frozenFailedNames.value?.size ?? 0) > 0)
  const favs = groupFavorites.value
  const matched = group.nodes.filter((node) => {
    if (!tokens.length && !node.selected && isInfoNode(node.name)) return false
    if (tokens.length) {
      const haystack = [
        node.name,
        node.provider_name ?? '',
        ...protocolSearchTerms(node.node_type),
        node.dialer_proxy ?? '',
        viaOf(node),
        ...node.tags,
      ].join(' ')
      if (!matchesTokens(haystack, tokens)) return false
    }
    if (skipFailures && isHiddenByFailed(node)) return false
    return true
  })
  if (sortMode.value === 'default' && !favs.size) return matched
  return sortProxyNodes(matched, {
    sort: sortMode.value,
    favorites: favs,
    frozenOrder: frozenOrder.value,
    getDelayState: (node) => {
      const state = nodeState(node)
      return { delay_ms: state.delay, failed: state.failed }
    },
  })
})

interface QuickRowModel {
  node: NodeItem
  selected: boolean
  fixed: boolean
  favorited: boolean
  nameParts: NameParts
  nestedLabel: string
  via: string
  protocol: string
  warning: string
  canTest: boolean
  delayLabel: string
  delayKind: DelayKind | null
  delayHistory: readonly NodeDelaySample[]
  delayHistoryTitle: string
  tone: string
  testing: boolean
}

const windowed = computed(() => filteredNodes.value.length > VIRTUAL_THRESHOLD)
const vlist = useVirtualList(computed(() => filteredNodes.value.length), () => rowHeight.value, 5)

const visibleRows = computed<QuickRowModel[]>(() => {
  const group = props.group
  if (!group) return []
  const favs = groupFavorites.value
  const pending = store.pendingTests.value
  const delayHistoryMap = store.nodeDelayHistory.value
  const nodes = filteredNodes.value
  const { start, end } = windowed.value ? vlist.window.value : { start: 0, end: nodes.length }
  return nodes.slice(start, end).map((node) => {
    const nested = nestedGroupOf(node)
    const state = nodeState(node)
    const delayHistory = delayHistoryMap[node.name] ?? []
    const warning = store.app.value?.insecure_node_marks && node.insecure?.length
      ? tr('不安全：{0}', { 0: node.insecure.map(insecureReasonLabel).join('、') })
      : ''
    return {
      node,
      selected: isSelected(node),
      fixed: group.fixed === node.name,
      favorited: favs.has(node.name),
      nameParts: splitNodeName(node.name, nameTail.value(node.name, 10), query.value),
      nestedLabel: nested ? groupTypeLabel(nested) : '',
      via: nested ? viaOf(node) : '',
      protocol: rowProtocol(node),
      warning,
      canTest: canTestNode(node),
      delayLabel: delayText(state.delay, state.failed),
      delayKind: state.failed ? null : state.delayKind,
      delayHistory,
      delayHistoryTitle: formatDelayHistoryTitle(delayHistory),
      tone: delayTone(state.delay, state.failed),
      testing: pending.has(node.name),
    }
  })
})

let lastContentTop = 0
watch(
  [panelOpen, listEl, scrollerEl, windowed, () => filteredNodes.value.length],
  ([isOpen, container, scroller, isWindowed], _, onCleanup) => {
    if (!isOpen || !container || !scroller || !isWindowed) return
    const syncScroll = () => vlist.measure(scroller, lastContentTop)
    const measure = () => {
      const item = container.querySelector<HTMLElement>('.quick-picker-item:not(.failed)')
      const measuredHeight = item?.offsetHeight
      if (measuredHeight && measuredHeight > 20) rowHeight.value = Math.round(measuredHeight) + 2
      lastContentTop = listContentTop(container, scroller)
      syncScroll()
    }
    measure()
    scroller.addEventListener('scroll', syncScroll, { passive: true })
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(measure)
    observer?.observe(scroller)
    onCleanup(() => {
      observer?.disconnect()
      scroller.removeEventListener('scroll', syncScroll)
    })
  },
  { flush: 'post' },
)

watch([query, hideFailed, sortMode, () => props.group?.name], () => {
  vlist.reset(scrollerEl.value)
})

const fastestCandidate = computed<{ node: NodeItem; delay: number } | null>(() => {
  const group = props.group
  if (!group || !canPickNode(group) || !kernelRunning.value) return null
  let best: { node: NodeItem; delay: number } | null = null
  for (const node of filterableNodes.value) {
    const state = nodeState(node)
    if (state.failed || state.delay == null || state.delay <= 0) continue
    if (!best || state.delay < best.delay) best = { node, delay: state.delay }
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
const subtitle = computed(() => {
  const group = props.group
  if (!group) return ''
  return group.kind !== 'manual' && !group.fixed ? tr('点选后固定使用该节点，可随时恢复自动') : ''
})

const panelStyle = computed((): Record<string, string> => {
  const width = 440
  const maxHeight = 520
  const margin = 16
  if (typeof window === 'undefined') {
    return { width: `${width}px`, maxHeight: `${maxHeight}px` }
  }
  const vw = window.innerWidth || 1280
  const vh = window.innerHeight || 800
  const clampedW = Math.min(width, Math.max(300, vw - margin * 2))
  const clampedH = Math.min(maxHeight, Math.max(280, vh - margin * 2))
  const anchor = props.anchor
  if (!anchor || (anchor.width === 0 && anchor.height === 0 && anchor.top === 0 && anchor.left === 0)) {
    const left = Math.max(margin, Math.round((vw - clampedW) / 2))
    const top = Math.max(margin, Math.round(Math.min(vh * 0.16, (vh - clampedH) / 2)))
    return {
      left: `${left}px`,
      top: `${top}px`,
      width: `${clampedW}px`,
      maxHeight: `${clampedH}px`,
    }
  }
  const left = Math.min(Math.max(margin, Math.round(anchor.left)), Math.max(margin, vw - clampedW - margin))
  const spaceBelow = vh - anchor.bottom - margin
  const spaceAbove = anchor.top - margin
  if (spaceBelow >= 300 || spaceBelow >= spaceAbove) {
    const top = Math.max(margin, Math.min(vh - margin - 240, Math.round(anchor.bottom + 8)))
    const availH = Math.min(clampedH, Math.max(160, vh - top - margin))
    return {
      left: `${left}px`,
      top: `${top}px`,
      width: `${clampedW}px`,
      maxHeight: `${availH}px`,
    }
  }
  const bottom = Math.min(
    Math.max(margin, Math.round(vh - anchor.top + 8)),
    Math.max(margin, vh - margin - 240),
  )
  const availH = Math.min(clampedH, Math.max(160, vh - bottom - margin))
  return {
    left: `${left}px`,
    bottom: `${bottom}px`,
    width: `${clampedW}px`,
    maxHeight: `${availH}px`,
  }
})

function requestClose() {
  if (isSwitching.value) return
  emit('close')
}

let releaseLayer: (() => void) | null = null
function onKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && !event.defaultPrevented && !menuOpen.value) {
    event.preventDefault()
    event.stopPropagation()
    requestClose()
  }
}

watch(
  panelOpen,
  async (isOpen) => {
    if (releaseLayer) {
      releaseLayer()
      releaseLayer = null
    }
    if (typeof document !== 'undefined') {
      document.removeEventListener('keydown', onKeydown, true)
    }
    if (!isOpen) return
    releaseLayer = registerLayer(requestClose)
    if (typeof document !== 'undefined') {
      document.addEventListener('keydown', onKeydown, true)
    }
    await nextTick()
    if (typeof window !== 'undefined' && !window.matchMedia?.('(pointer: coarse)').matches) {
      const group = props.group
      const activeName = group?.fixed || group?.now
      const activeEl = activeName
        ? panelEl.value?.querySelector<HTMLElement>(`[data-picker-node="${CSS.escape(activeName)}"]`)
        : null
      if (activeEl) activeEl.scrollIntoView?.({ block: 'nearest' })
      searchInputEl.value?.focus({ preventScroll: true })
    }
  },
  { immediate: true },
)

onBeforeUnmount(() => {
  if (releaseLayer) releaseLayer()
  if (typeof document !== 'undefined') {
    document.removeEventListener('keydown', onKeydown, true)
  }
})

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

function openInProxies() {
  const group = props.group
  if (!group || isSwitching.value) return
  emit('close')
  store.go('proxies', group.name)
}

function togglePin() {
  if (!props.group) return
  store.toggleHomePinnedGroup(props.group.name)
}

function testGroup() {
  if (!props.group || testDisabled.value) return
  void store.testGroup(props.group.name)
}

function testSingleNode(node: NodeItem) {
  if (!canTest.value || store.testing.value || isSwitching.value) return
  void store.testNode(node.name)
}

function toggleFavorite(node: NodeItem) {
  if (!props.group || isSwitching.value) return
  store.toggleFavoriteNode(props.group.name, node.name)
}

const sortOptions = computed(() => SORT_OPTIONS.map(({ id, label }) => ({ id, label })))

const menuItems = computed<MenuItem[]>(() => {
  const group = props.group
  if (!group) return []
  const items: MenuItem[] = []
  if (failedNodeCount.value > 0) {
    items.push({
      id: 'hide-failed',
      label: tr('隐藏超时'),
      checked: hideFailed.value,
      badge: failedNodeCount.value,
      testId: 'node-picker-hide-failed',
    })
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
  if (item.id === 'hide-failed') hideFailed.value = !hideFailed.value
  else if (item.id === 'retest-failed' && props.group) void store.retestFailedNodes(props.group.name)
  else if (item.id === 'open-proxies') openInProxies()
}
</script>

<template>
  <Teleport to="body">
    <div v-if="panelOpen && group" class="quick-picker-layer" @mousedown.self="requestClose">
      <section
        ref="panelEl"
        class="quick-picker"
        :style="panelStyle"
        role="dialog"
        aria-modal="false"
        :aria-labelledby="titleId"
        data-testid="home-node-picker"
        :data-group="group.name"
      >
        <header class="modal-head quick-picker-head">
          <div class="quick-picker-title-wrap min0">
            <GroupMark :name="group.name" :type="group.group_type" :icon="group.icon" :size="28" />
            <div class="min0">
              <h2 :id="titleId" class="quick-picker-title" :title="group.name">{{ group.name }}</h2>
              <p v-if="subtitle" class="muted small quick-picker-sub">{{ subtitle }}</p>
            </div>
          </div>
          <button type="button" class="icon-btn" :aria-label="tr('关闭')" @click="requestClose">
            <Icon name="x" :size="16" />
          </button>
        </header>

        <div class="quick-picker-toolbar">
          <label class="search quick-picker-search">
            <Icon name="search" :size="14" />
            <input
              ref="searchInputEl"
              v-model="query"
              type="search"
              :placeholder="tr('搜索节点')"
              :aria-label="tr('搜索节点')"
              :disabled="isSwitching"
              data-testid="home-picker-search"
            />
            <button
              v-if="query"
              type="button"
              class="icon-btn xs"
              :aria-label="tr('清空筛选')"
              data-testid="home-picker-search-clear"
              @click="query = ''"
            >
              <Icon name="x" :size="12" />
            </button>
          </label>

          <div class="quick-picker-actions">
            <div class="quick-picker-sort" data-testid="home-picker-sort">
              <Segmented
                :model-value="sortMode"
                :options="sortOptions"
                :label="tr('排序方式')"
                size="sm"
                :disabled="isSwitching"
                @update:model-value="(val) => { sortMode = val as PickerSort }"
              />
            </div>

            <div class="quick-picker-btns">
              <button
                v-if="fastestCandidate"
                type="button"
                class="btn sm quick-picker-fastest"
                :disabled="isSwitching"
                :title="tr('选最快：{0} ({1})', { 0: fastestCandidate.node.name, 1: delayText(fastestCandidate.delay, false) })"
                data-testid="node-picker-fastest"
                @click="pickFastest"
              >
                <Icon name="zap" :size="13" />
                <span>{{ tr('选最快') }}</span>
                <span class="mono quick-picker-fastest-ms">{{ delayText(fastestCandidate.delay, false) }}</span>
              </button>
              <button
                v-if="group.fixed"
                type="button"
                class="btn sm"
                :disabled="unfixDisabled"
                :title="kernelRunning ? tr('恢复自动优选') : tr('内核没有运行，连接后才能恢复自动')"
                data-testid="node-picker-unfix"
                @click="unfix"
              >
                <span v-if="unfixing" class="spinner xs" aria-hidden="true" />
                {{ tr('恢复自动') }}
              </button>
              <button
                type="button"
                class="icon-btn sm"
                :disabled="testDisabled"
                :aria-busy="testingGroup || undefined"
                :title="canTest ? tr('测试该组延迟') : tr('连接后才能测试延迟')"
                :aria-label="tr('测试该组延迟')"
                data-testid="node-picker-test"
                @click="testGroup"
              >
                <span v-if="testingGroup" class="spinner xs" aria-hidden="true" />
                <Icon v-else name="zap" :size="14" />
              </button>
              <button
                type="button"
                class="icon-btn sm group-pin-btn"
                :class="{ active: pinned }"
                :aria-pressed="pinned"
                :title="pinned ? tr('取消置顶') : tr('置顶')"
                :aria-label="pinned ? tr('取消置顶') : tr('置顶')"
                data-testid="home-picker-pin"
                @click="togglePin"
              >
                <Icon name="pin" :size="14" />
              </button>
              <div class="menu-anchor">
                <button
                  type="button"
                  class="icon-btn sm menu-trigger"
                  :aria-expanded="menuOpen"
                  aria-haspopup="menu"
                  :title="tr('更多操作')"
                  :aria-label="tr('更多操作')"
                  data-testid="node-picker-more"
                  @click="menuOpen = !menuOpen"
                >
                  <Icon name="more" :size="14" />
                </button>
                <Menu
                  :open="menuOpen"
                  :items="menuItems"
                  :label="tr('更多操作')"
                  @close="menuOpen = false"
                  @select="onMenuSelect"
                />
              </div>
            </div>
          </div>

          <p v-if="offlineAutoGroup" class="quick-picker-offline" data-testid="node-picker-offline-hint">
            {{ offlineProbe ? tr('未连接时可测速，但固定节点或恢复自动仍需连接') : tr('连接后才能固定节点或恢复自动') }}
          </p>
        </div>

        <div ref="scrollerEl" class="quick-picker-body">
          <EmptyState
            v-if="!filteredNodes.length"
            variant="no-match"
            compact
            :title="query ? tr('没有匹配的节点') : tr('暂无可用节点')"
          >
            <template v-if="query || hideFailed" #action>
              <button
                type="button"
                class="btn ghost sm"
                @click="query = ''; hideFailed = false"
              >{{ tr('清空筛选') }}</button>
            </template>
          </EmptyState>

          <div
            v-else
            ref="listEl"
            class="quick-picker-list"
            :style="windowed ? { paddingTop: `${vlist.offset.value}px`, paddingBottom: `${vlist.tail.value}px` } : undefined"
          >
            <div
              v-for="row in visibleRows"
              :key="row.node.name"
              class="quick-picker-item"
              :class="{
                active: row.selected,
                switching: switchingNode === row.node.name,
                failed: failedNode?.name === row.node.name,
              }"
              :data-node-item="row.node.name"
            >
              <div class="quick-picker-row-wrap">
                <button
                  type="button"
                  class="quick-picker-row"
                  :class="{ active: row.selected }"
                  :disabled="rowDisabled"
                  :aria-current="row.selected ? 'true' : undefined"
                  :aria-busy="switchingNode === row.node.name || undefined"
                  :title="offlineAutoGroup
                    ? tr('内核没有运行，连接后才能固定节点')
                    : [row.node.name, row.delayHistoryTitle].filter(Boolean).join(' · ')"
                  :data-picker-node="row.node.name"
                  :data-testid="`picker-node-${row.node.name}`"
                  @click="pickNode(row.node)"
                >
                  <span class="quick-picker-row-main">
                    <span class="quick-picker-name-line">
                      <NodeNameParts :parts="row.nameParts" />
                      <span v-if="row.fixed" class="plain-tag">{{ tr('已固定') }}</span>
                    </span>
                    <span
                      v-if="row.protocol || row.via || row.nestedLabel || row.warning || (switchingNode !== row.node.name && row.delayHistory.length >= 2)"
                      class="quick-picker-meta"
                    >
                      <span v-if="row.nestedLabel" class="quick-picker-meta-text">{{ row.nestedLabel }}</span>
                      <span v-if="row.via" class="quick-picker-meta-text">→ {{ row.via }}</span>
                      <span v-if="row.protocol" class="quick-picker-meta-text">{{ row.protocol }}</span>
                      <span v-if="row.warning" class="quick-picker-meta-text text-warn">{{ row.warning }}</span>
                      <LatencySparkline
                        v-if="switchingNode !== row.node.name && row.delayHistory.length >= 2"
                        class="quick-picker-sparkline"
                        :samples="row.delayHistory"
                        compact
                        show-summary
                      />
                    </span>
                  </span>
                  <span
                    v-if="switchingNode === row.node.name"
                    class="quick-picker-switching"
                    role="status"
                    data-testid="node-picker-switching"
                  >
                    <span class="spinner xs" aria-hidden="true" />
                    <span>{{ tr('切换中') }}</span>
                  </span>
                  <span v-else class="quick-picker-trailing">
                    <span
                      v-if="row.testing"
                      class="spinner xs"
                      aria-hidden="true"
                    />
                    <span
                      v-else-if="row.tone !== 'none'"
                      class="delay tabular quick-picker-delay"
                      :class="row.tone"
                      :title="[
                        row.delayKind === 'tcping' && row.delayLabel ? tr('TCPing 握手延迟：{0}', { 0: row.delayLabel }) : '',
                        row.delayHistoryTitle,
                      ].filter(Boolean).join(' · ') || undefined"
                    >
                      <span v-if="row.delayKind === 'tcping'" class="home-delay-kind">TCP</span>
                      {{ row.delayLabel }}
                    </span>
                    <Icon v-if="row.selected" name="check" :size="15" class="quick-picker-check" />
                  </span>
                </button>
                <span class="quick-picker-row-tools">
                  <button
                    v-if="row.canTest && canTest"
                    type="button"
                    class="icon-btn xs"
                    :disabled="store.testing.value || isSwitching"
                    :title="tr('测试延迟')"
                    :aria-label="tr('测试延迟')"
                    @click.stop="testSingleNode(row.node)"
                  >
                    <Icon name="zap" :size="12" />
                  </button>
                  <button
                    type="button"
                    class="icon-btn xs"
                    :class="{ 'is-fav': row.favorited }"
                    :aria-pressed="row.favorited"
                    :title="row.favorited ? tr('取消收藏') : tr('收藏节点')"
                    :aria-label="row.favorited ? tr('取消收藏') : tr('收藏节点')"
                    @click.stop="toggleFavorite(row.node)"
                  >
                    <Icon name="star" :size="12" :filled="row.favorited" />
                  </button>
                </span>
              </div>

              <div
                v-if="failedNode?.name === row.node.name"
                class="quick-picker-error field-error small"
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
          </div>
        </div>
      </section>
    </div>
  </Teleport>
</template>

<style scoped>
.quick-picker-layer {
  position: fixed;
  inset: 0;
  z-index: var(--z-popover);
  background: transparent;
}
.quick-picker {
  position: fixed;
  display: flex;
  flex-direction: column;
  min-width: 0;
  overflow: visible;
  border: 1px solid var(--card-border-subtle);
  border-radius: var(--radius-panel);
  background: var(--overlay-surface);
  box-shadow: var(--shadow-lg);
}
.quick-picker-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  overflow: hidden;
  padding: 12px 12px 10px 16px;
  border-bottom: 1px solid var(--separator);
  border-radius: calc(var(--radius-panel) - 1px) calc(var(--radius-panel) - 1px) 0 0;
}
.quick-picker-title-wrap {
  display: flex;
  align-items: center;
  gap: 10px;
  flex: 1 1 0;
}
.quick-picker-title {
  margin: 0;
  overflow: hidden;
  font-size: var(--type-title-3);
  font-weight: 640;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.quick-picker-sub {
  margin: 1px 0 0;
}
.quick-picker-toolbar {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 14px;
  border-bottom: 1px solid var(--separator);
  background: var(--overlay-surface);
}
.quick-picker-search {
  width: 100%;
  min-height: 32px;
}
.quick-picker-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.quick-picker-btns {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  margin-left: auto;
}
.quick-picker-fastest {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 28px;
  padding: 0 9px;
  font-size: var(--text-xs);
}
.quick-picker-fastest-ms {
  color: var(--good-ink);
  font-size: max(var(--font-min), 11px);
}
.quick-picker-offline {
  margin: 0;
  padding: 6px 10px;
  border-radius: var(--radius-xs);
  background: var(--fair-soft);
  color: var(--fair-ink);
  font-size: var(--text-xs);
  line-height: 1.4;
}
.quick-picker-body {
  flex: 1 1 auto;
  min-height: 120px;
  overflow-y: auto;
  padding: 6px 8px 8px;
  border-radius: 0 0 calc(var(--radius-panel) - 1px) calc(var(--radius-panel) - 1px);
}
.quick-picker-list {
  display: flex;
  flex-direction: column;
  gap: 2px;
}
.quick-picker-item {
  border-radius: var(--radius-control);
}
.quick-picker-item.failed {
  background: color-mix(in srgb, var(--poor-soft) 35%, var(--overlay-surface));
}
.quick-picker-row-wrap {
  position: relative;
  display: flex;
  align-items: center;
  gap: 2px;
}
.quick-picker-row {
  display: flex;
  flex: 1 1 0;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  min-width: 0;
  min-height: 44px;
  padding: 6px 10px;
  border-radius: var(--radius-control);
  text-align: left;
  transition: background var(--dur-fast) var(--ease);
}
.quick-picker-row:hover:not(:disabled) {
  background: var(--hover);
}
.quick-picker-row.active {
  background: var(--accent-soft);
}
.quick-picker-row:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}
.quick-picker-row-main {
  display: flex;
  flex: 1 1 0;
  flex-direction: column;
  gap: 1px;
  min-width: 0;
}
.quick-picker-name-line {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  font-size: var(--type-body);
  font-weight: 540;
}
.quick-picker-row.active .quick-picker-name-line {
  color: var(--accent-ink);
  font-weight: 620;
}
.quick-picker-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px 6px;
  min-width: 0;
  color: var(--text-3);
  font-size: var(--text-xs);
}
.quick-picker-meta-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.quick-picker-sparkline {
  flex: none;
}
.quick-picker-trailing {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 6px;
}
.quick-picker-delay {
  font-size: var(--text-xs);
  font-weight: 600;
}
.quick-picker-check {
  color: var(--accent-ink);
}
.quick-picker-switching {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  color: var(--text-2);
  font-size: var(--text-xs);
}
.quick-picker-row-tools {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 2px;
  padding-right: 4px;
  transition: opacity var(--dur-fast) var(--ease);
}
@media (hover: hover) {
  .quick-picker-row-tools {
    opacity: 0;
  }
  .quick-picker-row-wrap:is(:hover, :focus-within) .quick-picker-row-tools {
    opacity: 1;
  }
}
@media (hover: none) {
  .quick-picker-row-tools {
    opacity: 1;
    gap: 4px;
  }
  .quick-picker-row-tools > .icon-btn,
  .quick-picker-btns > .icon-btn,
  .quick-picker-btns > .menu-anchor > .icon-btn {
    position: relative;
    width: max(var(--icon-btn-sm), 40px);
    height: max(var(--icon-btn-sm), 40px);
  }
  .quick-picker-head > .icon-btn {
    position: relative;
  }
  .quick-picker-row-tools > .icon-btn::after,
  .quick-picker-btns > .icon-btn::after,
  .quick-picker-btns > .menu-anchor > .icon-btn::after,
  .quick-picker-head > .icon-btn::after {
    content: '';
    position: absolute;
    inset: min(0px, calc((100% - var(--touch-min)) / 2));
  }
  .quick-picker-btns {
    gap: 6px;
  }
  .quick-picker-fastest {
    position: relative;
    min-height: var(--control-h-sm);
  }
  .quick-picker-fastest::after {
    content: '';
    position: absolute;
    inset: min(0px, calc((100% - var(--touch-min)) / 2)) 0;
  }
}
.quick-picker-row-tools .is-fav {
  color: var(--fair-ink);
}
.quick-picker-error {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px 8px;
}
@media (prefers-reduced-motion: reduce) {
  .quick-picker-row,
  .quick-picker-row-tools {
    transition: none;
  }
}
</style>

<script setup lang="ts">import { locale, tr } from '../lib/i18n'

import { computed, defineAsyncComponent, defineComponent, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import ChainPath from '../components/ChainPath.vue'
import ContextMenu from '../components/ContextMenu.vue'
import EmptyState from '../components/EmptyState.vue'
import GroupIcon from '../components/GroupIcon.vue'
import HighlightText from '../components/HighlightText.vue'
import NodeNameParts from '../components/NodeNameParts.vue'
import { nodeNameLayout, splitNodeName, type NameParts } from '../lib/ui/nodeName'
import ProxyNodeGrid from '../components/ProxyNodeGrid.vue'
import Icon from '../components/Icon.vue'
import Menu, { type MenuItem } from '../components/Menu.vue'
import Modal from '../components/Modal.vue'
import Segmented from '../components/Segmented.vue'
import SelectField from '../components/SelectField.vue'
import { autoTypeLabel, canPickNode, compareText, delayText, delayTone, effectiveGroupDelay, formatRelative, groupStrategy, groupTypeLabel, isInfoNode, isSmartGroup, listedGroups, parseSubscriptionInfo, protocolLabel, protocolSearchTerms, rowProtocol, type SubscriptionInfo } from '../lib/format'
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
import { insecureReasonLabel } from '../lib/i18n/diagnostics'
import { useStore } from '../lib/store'
import type { DelayKind, Mode, NodeGroup, NodeItem, NodeTestMode } from '../lib/types'

const NodeShareModal = defineAsyncComponent(() => import('../components/NodeShareModal.vue'))

const props = defineProps<{ compact?: boolean }>()
const store = useStore()
const grids = new Map<string, InstanceType<typeof ProxyNodeGrid>>()
const snap = computed(() => store.snapshot.value)
const kernelRunning = computed(() => snap.value.kernel_running)
/** Backend capability: a temporary probe kernel can test latency while disconnected (desktop / Android). */
const offlineProbe = computed(() => snap.value.offline_node_test)
const canTest = computed(() => kernelRunning.value || offlineProbe.value)
const catalog = store.nodeCatalog
/** Config `hidden: true` groups stay out of every list; chains still resolve through `catalog` (R29). */
const listed = computed(() => listedGroups(catalog.value))
const allGroupsHidden = computed(() => catalog.value.length > 0 && listed.value.length === 0)
const showSmartHistory = computed(() => snap.value.running_engine === 'rust' && Boolean(snap.value.active_id) && catalog.value.some(isSmartGroup))
const mode = computed(() => snap.value.mode)
const modeListed = computed(() => {
  if (mode.value === 'global') {
    const globalGroup = listed.value.find((group) => group.name === 'GLOBAL')
    return globalGroup
      ? [globalGroup, ...listed.value.filter((group) => group.name !== 'GLOBAL')]
      : listed.value
  }
  return listed.value.filter((group) => group.name !== 'GLOBAL')
})
const busyKeys = computed(() => Object.keys(store.busy).join('\0'))

type Sort = ProxyNodeSort
const SORTS: { id: Sort; label: string }[] = [
  { id: 'default', get label() { return tr('默认') } },
  { id: 'delay', get label() { return tr('延迟') } },
  { id: 'name', get label() { return tr('名称') } },
]
const MODES: { id: Mode; label: string }[] = [
  { id: 'rule', get label() { return tr('规则') } },
  { id: 'global', get label() { return tr('全局') } },
  { id: 'direct', get label() { return tr('直连') } },
]
const TEST_MODE_OPTIONS: { id: NodeTestMode; label: string }[] = [
  { id: 'http', label: 'HTTP' },
  { id: 'tcping', label: 'TCPing' },
  { id: 'http_fallback_tcping', get label() { return tr('HTTP 回退 TCPing') } },
]
const TEST_URL_PRESETS = [
  { label: 'gstatic', url: 'https://www.gstatic.com/generate_204' },
  { label: 'Cloudflare', url: 'https://cp.cloudflare.com/generate_204' },
  { label: 'Apple', url: 'https://captive.apple.com/hotspot-detect.html' },
  { label: 'GitHub', url: 'https://api.github.com' },
] as const

const OPEN_KEY = 'proxy-open'

function readPref<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(`billow:${key}`)
    return raw == null ? fallback : (JSON.parse(raw) as T)
  } catch {
    return fallback
  }
}
function writePref(key: string, value: unknown) {
  try {
    localStorage.setItem(`billow:${key}`, JSON.stringify(value))
  } catch {
    /* storage unavailable */
  }
}

const query = ref('')
const toolbarEl = ref<HTMLElement | null>(null)
/**
 * Phones fold sort and filter options into a bottom sheet behind one button so the sticky
 * bar stays one row. A sheet is a transient layer, so it always starts closed.
 */
const optionsOpen = ref(false)
/** Desktop renders the filter options in place; this frame adds no markup around them. */
const InlineFrame = defineComponent({
  name: 'InlineFrame',
  inheritAttrs: false,
  setup(_, { slots }) {
    return () => slots.default?.()
  },
})
/** Escape folds the inline desktop drawer; the phone sheet closes through Modal's own trap. */
function onDrawerEscape(event: KeyboardEvent) {
  if (props.compact) return
  event.stopPropagation()
  event.preventDefault()
  filtersOpen.value = false
}
/** Desktop keeps the sticky bar a calm single row by default; sort & filter chips fold behind a persisted toggle. */
const filtersOpen = ref<boolean>(readPref<unknown>('proxy-filters-open', false) === true)
watch(filtersOpen, (value) => writePref('proxy-filters-open', value))
/** Open group headers stick under the toolbar; its height can change when options open. */
const toolbarHeight = ref(0)
let toolbarObserver: ResizeObserver | null = null
const sort = ref<Sort>(readPref('proxy-sort', 'default'))
type NodeView = 'card' | 'dense' | 'list'
function readView(): NodeView {
  const stored = readPref<string>('proxy-view', '')
  if (stored === 'card' || stored === 'dense' || stored === 'list') return stored
  // Earlier versions only stored the two-column toggle.
  return readPref('proxy-dense', false) ? 'dense' : 'card'
}
const view = ref<NodeView>(readView())
/** The retired desktop 紧凑 view reads as cards; phones still use it as their two-column grid. */
const desktopView = computed<NodeView>(() => (view.value === 'list' ? 'list' : 'card'))
const dense = computed(() => Boolean(props.compact) && view.value === 'dense')
/** Phones already list one node per row; there 列表 is simply their default view. */
const listView = computed(() => !props.compact && view.value === 'list')
/**
 * Auto groups (url-test, fallback, load-balance) are picked by the kernel and cannot be
 * switched by hand, so the page leaves them out by default; their current pick already
 * shows as an entry inside the manual groups. A deep link can still reveal one, and a
 * config with no manual group falls back to listing them (R13).
 */
const revealedAuto = ref<Set<string>>(new Set())
const showAutoGroups = ref<boolean>(readPref<unknown>('proxy-show-auto-groups', false) === true)
watch(showAutoGroups, (value) => writePref('proxy-show-auto-groups', value))
const hasManualGroups = computed(() => listed.value.some((group) => group.kind !== 'auto'))
const totalAutoGroupCount = computed(() => modeListed.value.filter((group) => group.kind === 'auto').length)
const hasAutoGroups = computed(() => hasManualGroups.value && totalAutoGroupCount.value > 0)
function autoHidden(group: NodeGroup): boolean {
  return (
    group.kind === 'auto' &&
    hasManualGroups.value &&
    !showAutoGroups.value &&
    !revealedAuto.value.has(group.name)
  )
}
function revealAuto(group: NodeGroup) {
  if (group.kind !== 'auto' || revealedAuto.value.has(group.name)) return
  revealedAuto.value = new Set([...revealedAuto.value, group.name])
}
/** Rows of manual groups show where their auto entries point; the memo key must follow those picks. */
const autoNowKey = computed(() =>
  catalog.value.filter((group) => group.kind === 'auto').map((group) => `${group.name}=${group.now}`).join('\0'),
)
const catalogByName = computed(() => store.nodeIndex.value.byName)

/** A manual group's entry that is itself an automatic group (自动选择, 故障转移, 智能…). */
function autoOf(node: NodeItem): NodeGroup | null {
  const group = catalogByName.value.get(node.name)
  return group && group.kind === 'auto' ? group : null
}

/** Where a group currently leads, ending at the server that carries the traffic. */
function groupHops(group: NodeGroup): string[] {
  const chain = store.nodeIndex.value.resolve(group.name)
  return chain.length ? chain : group.now ? [group.now] : []
}

/** The server an auto entry currently resolves to, following nested groups (R14). */
function viaOf(node: NodeItem): string {
  if (isSmartGroup(autoOf(node))) return ''
  const chain = store.nodeIndex.value.resolve(node.name)
  return chain[chain.length - 1] ?? ''
}

/** Fallback priority is the config order, independent of the current sort (R14). */
const ranks = new WeakMap<NodeItem[], Map<string, number>>()
function rankOf(group: NodeGroup, node: NodeItem): number {
  const nodes = catalogByName.value.get(group.name)?.nodes
  if (!nodes) return 0
  let order = ranks.get(nodes)
  if (!order) {
    order = new Map(nodes.map((item, i) => [item.name, i + 1]))
    ranks.set(nodes, order)
  }
  return order.get(node.name) ?? 0
}

/** Reveal a hidden automatic group and jump to it from the entry that uses it. */
function openAuto(name: string) {
  const group = catalogByName.value.get(name)
  if (!group) return
  revealAuto(group)
  void locate(name, 'smooth')
}

const hiddenAutoCount = computed(() => modeListed.value.filter((group) => autoHidden(group)).length)
/** Read once at setup so the first paint already has the right groups expanded (R26). */
const storedOpen = readOpen()
const open = ref<Set<string>>(storedOpen ?? defaultOpen())
// Only seed storage when there is a real default group; an empty catalog must not
// be remembered as the user's "everything collapsed" choice (R26).
if (!storedOpen && open.value.size > 0) persistOpen()

watch(sort, (value) => writePref('proxy-sort', value))
watch(view, (value) => writePref('proxy-view', value))

function readBoolPref(key: string, fallback: boolean): boolean {
  const value = readPref<unknown>(key, fallback)
  return typeof value === 'boolean' ? value : fallback
}

const needle = computed(() => query.value.trim().toLowerCase())
const queryTokens = computed(() => splitQueryTokens(query.value))
const hideFailed = ref<boolean>(readBoolPref('proxy-hide-failed', false))
watch(hideFailed, (value) => writePref('proxy-hide-failed', value))

/** Insecure node marks (R4): everything below stays inert while the preference is off. */
const insecureMarks = computed(() => Boolean(store.app.value?.insecure_node_marks))
const hideInsecure = ref<boolean>(readBoolPref('proxy-hide-insecure', false))
watch(hideInsecure, (value) => writePref('proxy-hide-insecure', value))
/** Per-node service checks (R1) are offered only while the probe listener is allowed. */
const nodeProbe = computed(() => Boolean(snap.value.settings?.node_probe))
/** Nodes hidden by the consecutive-timeout rule (R6) can be peeked at without restoring them. */
const showAutoHidden = ref(false)

function insecureOf(node: NodeItem): string[] {
  return insecureMarks.value ? (node.insecure ?? []) : []
}

function insecureTitle(node: NodeItem): string {
  return tr('不安全：{0}', { 0: insecureOf(node).map(insecureReasonLabel).join('、') })
}

function showInsecureReasons(node: NodeItem) {
  store.toast(`${node.name} · ${insecureTitle(node)}`, 'info')
}

interface QuickFilter {
  id: string
  label: string
  kind: 'udp' | 'chained' | 'protocol'
  count: number
}

const BUILTIN_POLICIES = new Set(['DIRECT', 'REJECT', 'REJECT-DROP', 'PASS', 'PASS-RULE', 'COMPATIBLE'])
const groupNamesSet = computed(() => new Set(catalog.value.map((group) => group.name)))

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
const MAX_PROTOCOL_QUICK_FILTERS = 4

const activeTag = ref<string | null>(null)
const activeRegion = ref<NodeRegionId | null>(null)
const favoritesOnly = ref(false)
const regionRowLabel = computed(() => (locale.value === 'en' ? 'Region' : '地区'))

function isUdpNode(node: NodeItem): boolean {
  return node.tags.some((tag) => tag.toUpperCase() === 'UDP')
}

function isChainedNode(node: NodeItem): boolean {
  return Boolean(node.dialer_proxy) || node.tags.some((tag) => tag === 'chained' || tag === '链式')
}

function isFilterableProxyNode(node: NodeItem): boolean {
  return (
    !groupNamesSet.value.has(node.name) &&
    !BUILTIN_POLICIES.has(node.name.toUpperCase()) &&
    !isInfoNode(node.name)
  )
}

// Shared groups often repeat the same servers. Classify each name just once
// for the protocol, region and status filters.
const distinctProxies = computed(() => {
  const nodes = new Map<string, NodeItem>()
  for (const group of modeListed.value) {
    if (autoHidden(group)) continue
    for (const node of group.nodes) {
      if (!nodes.has(node.name) && isFilterableProxyNode(node)) nodes.set(node.name, node)
    }
  }
  return nodes
})

const quickFilters = computed<QuickFilter[]>(() => {
  let udpCount = 0
  let chainedCount = 0
  const protocolCounts = new Map<string, number>()
  for (const node of distinctProxies.value.values()) {
    if (isUdpNode(node)) udpCount += 1
    if (isChainedNode(node)) chainedCount += 1
    const rawType = node.node_type.trim().toLowerCase()
    if (rawType && !NON_PROTOCOL_TYPES.has(rawType)) {
      const label = protocolLabel(node.node_type).trim()
      if (label) protocolCounts.set(label, (protocolCounts.get(label) ?? 0) + 1)
    }
  }

  const chips: QuickFilter[] = []
  if (udpCount > 0) chips.push({ id: 'tag:udp', label: 'UDP', kind: 'udp', count: udpCount })
  if (chainedCount > 0) chips.push({ id: 'tag:chained', label: tr('链式'), kind: 'chained', count: chainedCount })
  const topProtocols = [...protocolCounts.entries()]
    .sort((a, b) => b[1] - a[1] || compareText(a[0], b[0]))
    .slice(0, MAX_PROTOCOL_QUICK_FILTERS)
  for (const [label, count] of topProtocols) {
    chips.push({ id: `proto:${label}`, label, kind: 'protocol', count })
  }
  return chips
})

const regionFilters = computed<NodeRegionCount[]>(() =>
  collectNodeRegions(distinctProxies.value.keys(), { dedupe: false }),
)

const favoriteCount = computed(() => {
  const seen = new Set<string>()
  for (const group of modeListed.value) {
    if (autoHidden(group)) continue
    const favs = store.groupFavorites(group.name)
    if (favs.size === 0) continue
    for (const node of group.nodes) {
      if (favs.has(node.name)) seen.add(`${group.name}::${node.name}`)
    }
  }
  return seen.size
})

watch(quickFilters, (chips) => {
  if (activeTag.value && !chips.some((chip) => chip.id === activeTag.value)) {
    activeTag.value = null
  }
})

watch(regionFilters, (regions) => {
  if (activeRegion.value && !regions.some((region) => region.id === activeRegion.value)) {
    activeRegion.value = null
  }
})

watch(favoriteCount, (count) => {
  if (count === 0 && favoritesOnly.value) {
    favoritesOnly.value = false
  }
})

function toggleQuickTag(id: string) {
  activeTag.value = activeTag.value === id ? null : id
}

function toggleRegionFilter(id: NodeRegionId) {
  activeRegion.value = activeRegion.value === id ? null : id
}

function toggleNodeFavorite(groupName: string, nodeName: string) {
  store.toggleFavoriteNode(groupName, nodeName)
}

function matchesQuickTag(node: NodeItem): boolean {
  const selectedId = activeTag.value
  if (!selectedId) return true
  if (selectedId === 'tag:udp') return isUdpNode(node)
  if (selectedId === 'tag:chained') return isChainedNode(node)
  if (selectedId.startsWith('proto:')) {
    const target = selectedId.slice('proto:'.length)
    return protocolLabel(node.node_type).trim() === target
  }
  return true
}

const hasSearchOrTag = computed(() =>
  Boolean(needle.value || activeTag.value || activeRegion.value || (favoritesOnly.value && favoriteCount.value > 0)),
)
const hidingInsecure = computed(() => insecureMarks.value && hideInsecure.value && insecureNodeCount.value > 0)
const hasActiveFilter = computed(() =>
  Boolean(hasSearchOrTag.value || (hideFailed.value && failedNodeCount.value > 0) || hidingInsecure.value),
)
const activeQuickFilter = computed(() =>
  activeTag.value ? (quickFilters.value.find((chip) => chip.id === activeTag.value) ?? null) : null,
)
const activeRegionFilter = computed(() =>
  activeRegion.value ? (regionFilters.value.find((region) => region.id === activeRegion.value) ?? null) : null,
)
const drawerExpanded = computed(() => (props.compact ? optionsOpen.value : filtersOpen.value))
const hasHiddenSortCue = computed(() => !drawerExpanded.value && sort.value !== 'default')

function resetFilters() {
  query.value = ''
  activeTag.value = null
  activeRegion.value = null
  favoritesOnly.value = false
  hideFailed.value = false
  hideInsecure.value = false
}

type ViewGroup = NodeGroup & { info?: NodeItem[]; hiddenFailedCount?: number }

/** Info text without the provider's leading 【tag】 prefix. */
function infoText(name: string): string {
  return name.replace(/^\s*[【\[][^】\]]*[】\]]\s*/, '').trim() || name
}

const quotaCache = new Map<string, SubscriptionInfo>()
/** Subscription quota / expiry / reset parsed from a group's info nodes (R6); cached per text set. */
function quotaOf(info: readonly NodeItem[]): SubscriptionInfo {
  const texts = info.map((item) => infoText(item.name))
  const key = texts.join('\n')
  let parsed = quotaCache.get(key)
  if (!parsed) {
    parsed = parseSubscriptionInfo(texts)
    if (quotaCache.size > 64) quotaCache.clear()
    quotaCache.set(key, parsed)
  }
  return parsed
}

function quotaTagCount(info: SubscriptionInfo): number {
  return Number(Boolean(info.remaining)) + Number(Boolean(info.expire)) + Number(Boolean(info.resetDays)) + info.others.length
}

function resetText(days: number): string {
  if (days <= 0) return tr('今天重置')
  if (days === 1) return tr('明天重置')
  return tr('{0} 天后重置', { 0: days })
}

function percentText(value: number): string {
  if (value > 0 && value < 0.1) return '<0.1%'
  return `${value < 10 ? value.toFixed(1) : Math.round(value)}%`
}

function manifest(): NodeGroup[] {
  return listedGroups(store.nodeCatalog.value)
}

/** The group a first visit opens: the selected manual group, else the first manual one (R26). */
function currentManualGroup(): NodeGroup | null {
  const manual = manifest().filter(
    (group) => group.kind === 'manual' && (mode.value === 'global' || group.name !== 'GLOBAL'),
  )
  if (mode.value === 'global') {
    const globalGroup = manual.find((group) => group.name === 'GLOBAL')
    if (globalGroup) return globalGroup
  }
  return manual.find((group) => Boolean(group.now)) ?? manual[0] ?? null
}

function defaultOpen(): Set<string> {
  const group =
    currentManualGroup() ??
    modeListed.value.find((item) => !autoHidden(item)) ??
    modeListed.value[0] ??
    null
  return new Set(group ? [group.name] : [])
}

function persistOpen() {
  writePref(OPEN_KEY, [...open.value])
}

/**
 * Saved names only survive while their groups still exist. Missing or corrupt
 * storage returns null (fall back to the default expansion); a saved empty array
 * is a real "everything collapsed" state and stays empty (R26).
 */
function readOpen(): Set<string> | null {
  try {
    const raw = localStorage.getItem(`billow:${OPEN_KEY}`)
    if (raw == null) return null
    const parsed: unknown = JSON.parse(raw)
    if (!Array.isArray(parsed)) return null
    if (parsed.length === 0) return new Set()
    const names = parsed.filter((item): item is string => typeof item === 'string')
    // Non-string entries only: treat as corrupt rather than "all collapsed".
    if (names.length === 0) return null
    const known = new Set(manifest().map((group) => group.name))
    const valid = names.filter((name) => known.has(name))
    return valid.length ? new Set(valid) : null
  } catch {
    return null
  }
}

function toggle(name: string) {
  const wasOpen = open.value.has(name)
  const card = wasOpen ? document.querySelector(`[data-group-card="${CSS.escape(name)}"]`) : null
  const beforeTop = card instanceof HTMLElement ? card.getBoundingClientRect().top : null
  const barBottom = toolbarEl.value?.getBoundingClientRect().bottom ?? 0
  const next = new Set(open.value)
  if (wasOpen) next.delete(name)
  else {
    next.add(name)
    lastJump.value = name
  }
  open.value = next
  persistOpen()
  if (wasOpen && beforeTop != null && beforeTop < barBottom - 4) {
    void scrollToGroup(name, 'instant')
  }
}

/** Search matches multi-word tokens across node name, provider, dialer-proxy, and protocol/tags ("ss" exact, 3+ chars prefix like "real" → "reality"). */
function matches(node: NodeItem): boolean {
  if (!queryTokens.value.length) return true
  const nameLower = node.name.toLowerCase()
  if (nameLower.includes(needle.value)) return true
  const provider = node.provider_name?.toLowerCase()
  const dialerLower = node.dialer_proxy?.toLowerCase() ?? ''
  const labels = [...protocolSearchTerms(node.node_type), ...node.tags].map((label) => label.toLowerCase())
  return queryTokens.value.every(
    (token) =>
      nameLower.includes(token) || provider?.includes(token) ||
      (dialerLower.length > 0 && dialerLower.includes(token)) ||
      labels.some((label) => label === token || (token.length >= 3 && label.startsWith(token))),
  )
}

/** Full protocol and tag list for the tooltip. */
function metaTitle(node: NodeItem): string {
  const parts = [
    node.provider_name,
    rowProtocol(node),
    ...node.tags.map((tag) =>
      tag === 'chained'
        ? node.dialer_proxy
          ? tr('链式（前置：{0}）', { 0: dialerTargetLabel(node) })
          : tr('链式')
        : tag,
    ),
  ]
  if (node.dialer_proxy && !node.tags.includes('chained')) {
    parts.push(tr('链式（前置：{0}）', { 0: dialerTargetLabel(node) }))
  }
  return parts.filter(Boolean).join(' · ')
}

/** Rows without a protocol line carry the full list on the name instead. */
function nameTitle(node: NodeItem): string {
  if (autoOf(node)) return dense.value && viaOf(node) ? `${node.name} → ${viaOf(node)}` : node.name
  const meta = dense.value || !rowProtocol(node) ? metaTitle(node) : ''
  return meta ? `${node.name} · ${meta}` : node.name
}

function dialerTargetLabel(node: NodeItem): string {
  const dp = node.dialer_proxy
  if (!dp) return ''
  const group = catalogByName.value.get(dp)
  if (group) {
    const chain = store.nodeIndex.value.resolve(dp)
    const leaf = chain[chain.length - 1]
    return leaf ? `${dp} › ${leaf}` : dp
  }
  return dp
}

/** Freeze delay sort order and hidden-failed set during an active batch latency test so cards do not jump under the pointer (R3). */
const frozenOrders = ref<Map<string, ReadonlyMap<string, number>> | null>(null)
const frozenFailedNames = ref<ReadonlySet<string> | null>(null)

function captureFrozenTestState() {
  const orderMap = new Map<string, ReadonlyMap<string, number>>()
  const failedSet = new Set<string>()
  for (const group of modeListed.value) {
    const currentOrder = sortProxyNodes(group.nodes, {
      sort: sort.value,
      favorites: store.groupFavorites(group.name),
      getDelayState: (node) => {
        const state = nodeState(node)
        return { delay_ms: state.delay, failed: state.failed }
      },
    })
    orderMap.set(group.name, buildFrozenNodeOrder(currentOrder))
    for (const node of group.nodes) {
      if (nodeState(node).failed) failedSet.add(node.name)
    }
  }
  frozenOrders.value = orderMap
  frozenFailedNames.value = failedSet
}

watch(
  () => store.testing.value,
  (isTesting) => {
    if (isTesting) {
      captureFrozenTestState()
    } else {
      frozenOrders.value = null
      frozenFailedNames.value = null
    }
  },
  { immediate: true },
)

watch(sort, (nextSort) => {
  if (store.testing.value && nextSort === 'delay') {
    captureFrozenTestState()
    return
  }
  if (frozenOrders.value) frozenOrders.value = null
})

watch(hideFailed, (next) => {
  if (!store.testing.value) return
  if (!next) {
    frozenFailedNames.value = null
    return
  }
  const failedSet = new Set<string>()
  for (const group of modeListed.value) {
    for (const node of group.nodes) {
      if (nodeState(node).failed) failedSet.add(node.name)
    }
  }
  frozenFailedNames.value = failedSet
})

function isHiddenByFailed(node: NodeItem): boolean {
  if (node.selected) return false
  if (store.testing.value && frozenFailedNames.value) {
    return frozenFailedNames.value.has(node.name)
  }
  return nodeState(node).failed
}

function sorted(groupName: string, nodes: NodeItem[]): NodeItem[] {
  const favorites = store.groupFavorites(groupName)
  if (sort.value === 'default' && !favorites.size) return nodes
  return sortProxyNodes(nodes, {
    sort: sort.value,
    favorites,
    frozenOrder: frozenOrders.value?.get(groupName) ?? null,
    getDelayState: (node) => {
      const state = nodeState(node)
      return { delay_ms: state.delay, failed: state.failed }
    },
  })
}

const filteredGroupData = computed(() => {
  const source = modeListed.value
  let hiddenFailedMatched = 0
  const mapped = source
    .filter((group) => !autoHidden(group))
    .map((group): ViewGroup => {
      let nodes = group.nodes
      if (needle.value) nodes = nodes.filter(matches)
      if (activeTag.value) nodes = nodes.filter(matchesQuickTag)
      if (activeRegion.value) nodes = nodes.filter((node) => isFilterableProxyNode(node) && matchesNodeRegion(node.name, activeRegion.value))
      if (favoritesOnly.value && favoriteCount.value > 0) {
        const favs = store.groupFavorites(group.name)
        nodes = nodes.filter((node) => favs.has(node.name))
      }
      // View-only hiding (R4, R6): the selected node always stays in view.
      // Only replace the list when something was dropped, so memoised groups keep their identity.
      if (hidingInsecure.value) {
        const kept = nodes.filter((node) => node.selected || insecureOf(node).length === 0)
        if (kept.length !== nodes.length) nodes = kept
      }
      if (!showAutoHidden.value && autoHiddenCount.value > 0) {
        const kept = nodes.filter((node) => node.selected || !node.auto_hidden)
        if (kept.length !== nodes.length) nodes = kept
      }
      const beforeHideFailed = nodes.length
      if (hideFailed.value && (failedNodeCount.value > 0 || (frozenFailedNames.value?.size ?? 0) > 0)) {
        nodes = nodes.filter((node) => !isHiddenByFailed(node))
      }
      const hiddenFailedCount = beforeHideFailed - nodes.length
      if (hiddenFailedCount > 0) hiddenFailedMatched += hiddenFailedCount
      nodes = sorted(group.name, nodes)
      // Quota/expiry pseudo-nodes leave the grid unless selected or searched for (R11).
      const info = needle.value ? [] : nodes.filter((node) => !node.selected && isInfoNode(node.name))
      if (info.length) {
        const infoNodes = new Set(info)
        nodes = nodes.filter((node) => !infoNodes.has(node))
      }
      if (nodes === group.nodes && hiddenFailedCount === 0) return group
      return {
        ...group,
        nodes,
        ...(info.length ? { info } : {}),
        ...(hiddenFailedCount > 0 ? { hiddenFailedCount } : {}),
      }
    })
  const visible = mapped.filter(
    (group) =>
      !hasSearchOrTag.value ||
      group.nodes.length > 0 ||
      (!activeTag.value && !activeRegion.value && !favoritesOnly.value && matchesTokens(group.name, queryTokens.value)),
  )
  return { visible, hiddenFailedMatched }
})

const groups = computed(() => filteredGroupData.value.visible)
// Several sections can be expanded at once, but the strip marks just one destination.
const lastJump = ref('')
const currentJump = computed(() =>
  groups.value.find((group) => group.name === lastJump.value && isOpen(group.name))?.name ??
  groups.value.find((group) => isOpen(group.name))?.name ?? '',
)
const jumpOptions = computed(() => groups.value.map(({ name }) => ({ value: name, label: name })))
const groupLabels = computed(() => {
  const names = groups.value.map((group) => group.name)
  const { tail } = nodeNameLayout(names)
  return new Map(names.map((name) => [name, splitNodeName(name, tail(name, 6, 'card'))]))
})
const hiddenFailedByFilterCount = computed(() => filteredGroupData.value.hiddenFailedMatched)

/** Deduplicate identical subscription quota banners across groups sharing the same info pseudo-nodes (R4). */
const quotaShownGroups = computed(() => {
  const shown = new Set<string>()
  const seenKeys = new Set<string>()
  for (const group of groups.value) {
    if (!group.info?.length || !isOpen(group.name)) continue
    const key = group.info.map((item) => infoText(item.name)).join('\n')
    if (seenKeys.has(key)) continue
    seenKeys.add(key)
    shown.add(group.name)
  }
  return shown
})

const matchCount = computed(() =>
  hasSearchOrTag.value ? groups.value.reduce((total, group) => total + group.nodes.length, 0) : 0,
)

const allExpanded = computed(
  () => groups.value.length > 0 && groups.value.every((group) => open.value.has(group.name)),
)

function toggleAll() {
  const next = new Set(open.value)
  if (allExpanded.value) groups.value.forEach((group) => next.delete(group.name))
  else groups.value.forEach((group) => next.add(group.name))
  open.value = next
  persistOpen()
}

/** A running test streams results before the next snapshot; afterwards rows use the snapshot (R26, R10). */
function nodeState(node: NodeItem): { delay: number | null; failed: boolean; delayKind: DelayKind | null } {
  const result = store.testResults.value[node.name]
  return result
    ? { delay: result.delay, failed: result.failed, delayKind: result.delay_kind ?? null }
    : { delay: node.delay_ms, failed: node.failed, delayKind: node.delay_kind ?? null }
}

function nodeDelay(node: NodeItem): string {
  const state = nodeState(node)
  return delayText(state.delay, state.failed)
}

function nodeDelayKind(node: NodeItem): DelayKind | null {
  const state = nodeState(node)
  return state.failed || state.delay == null ? null : state.delayKind
}

function nodeTone(node: NodeItem): string {
  const state = nodeState(node)
  return delayTone(state.delay, state.failed)
}

function groupNowDelay(group: NodeGroup): string {
  const state = effectiveGroupDelay(group, store.nodeIndex.value, store.testResults.value)
  if (!state.target) return ''
  return delayText(state.delay, state.failed)
}

function groupNowDelayKind(group: NodeGroup): DelayKind | null {
  const state = effectiveGroupDelay(group, store.nodeIndex.value, store.testResults.value)
  if (!state.target || state.failed || state.delay == null) return null
  const live = store.testResults.value[state.target]
  if (live) return live.delay_kind ?? null
  const item = group.nodes.find((node) => node.name === state.target) ?? store.nodeIndex.value.measured.get(state.target)
  return item?.delay_kind ?? null
}

function groupNowTone(group: NodeGroup): string {
  const state = effectiveGroupDelay(group, store.nodeIndex.value, store.testResults.value)
  if (!state.target) return 'none'
  return delayTone(state.delay, state.failed)
}

function countDistinct(predicate: (node: NodeItem) => boolean): number {
  let count = 0
  for (const node of distinctProxies.value.values()) {
    if (predicate(node)) count += 1
  }
  return count
}

const failedNodeCount = computed(() => countDistinct((node) => nodeState(node).failed))
const insecureNodeCount = computed(() => (insecureMarks.value ? countDistinct((node) => insecureOf(node).length > 0) : 0))
/** Hidden by the timeout rule (R6); the backend never hides a selected node. */
const autoHiddenCount = computed(() => countDistinct((node) => Boolean(node.auto_hidden) && !node.selected))

watch(autoHiddenCount, (count) => {
  if (count === 0) showAutoHidden.value = false
})

function restoreAutoHiddenNodes() {
  const id = snap.value.active_id
  if (!id) return
  showAutoHidden.value = false
  void store.restoreAutoHidden(id)
}

/** Proxies of a group worth probing: no nested groups, built-ins or quota pseudo-nodes. */
function probeTargets(group: NodeGroup): string[] {
  return group.nodes.filter(isFilterableProxyNode).map((node) => node.name)
}

type PendingProbeAction =
  | { kind: 'probe'; nodes: string[]; label: string }
  | { kind: 'bandwidth'; node: string; label: string }
  | { kind: 'batch-bandwidth'; nodes: string[]; label: string }

const pendingProbeAction = ref<PendingProbeAction | null>(null)
const probeEnabling = ref(false)

function executeProbeAction(action: PendingProbeAction) {
  if (action.kind === 'probe') {
    store.openNetworkCheck('services', { nodes: action.nodes, label: action.label })
  } else if (action.kind === 'bandwidth') {
    store.openBandwidthTest({ node: action.node, label: action.label })
  } else {
    store.openBandwidthTest({ nodes: action.nodes, label: action.label, start: true })
  }
}

/** In-place node_probe enable prompt when triggering per-node/group probe or bandwidth test (R8). */
function runWithNodeProbe(action: PendingProbeAction) {
  if (nodeProbe.value) {
    executeProbeAction(action)
    return
  }
  pendingProbeAction.value = action
}

async function confirmEnableNodeProbe() {
  const action = pendingProbeAction.value
  if (!action || probeEnabling.value) return
  probeEnabling.value = true
  try {
    const ok = await store.ensureNodeProbe()
    if (ok) {
      pendingProbeAction.value = null
      executeProbeAction(action)
    }
  } finally {
    probeEnabling.value = false
  }
}

function probeNodes(nodes: string[], label: string) {
  if (!nodes.length) return
  runWithNodeProbe({ kind: 'probe', nodes, label })
}

function startNodeBandwidth(nodeName: string) {
  runWithNodeProbe({ kind: 'bandwidth', node: nodeName, label: nodeName })
}

function startGroupBatchBandwidth(group: NodeGroup) {
  const targets = probeTargets(group)
  if (!targets.length) return
  runWithNodeProbe({ kind: 'batch-bandwidth', nodes: targets, label: group.name })
}

/** Multi-select mode for launching a sequential batch bandwidth test queue (R10). */
const batchSelectMode = ref(false)
const batchSelected = ref<Set<string>>(new Set())

function toggleBatchNode(name: string) {
  const next = new Set(batchSelected.value)
  if (next.has(name)) next.delete(name)
  else next.add(name)
  batchSelected.value = next
}

function enterBatchBandwidthMode() {
  batchSelectMode.value = true
  batchSelected.value = new Set()
}

function selectCurrentGroupForBatch() {
  const preferred =
    groups.value.find((item) => isOpen(item.name) && probeTargets(item).length > 0) ??
    currentManualGroup() ??
    groups.value[0]
  if (!preferred) return
  const next = new Set(batchSelected.value)
  for (const name of probeTargets(preferred)) next.add(name)
  batchSelected.value = next
}

function clearBatchSelection() {
  batchSelected.value = new Set()
}

function cancelBatchBandwidth() {
  batchSelectMode.value = false
  batchSelected.value = new Set()
}

function startBatchBandwidth() {
  const nodes = [...batchSelected.value]
  if (!nodes.length) return
  batchSelectMode.value = false
  batchSelected.value = new Set()
  runWithNodeProbe({
    kind: 'batch-bandwidth',
    nodes,
    label: tr('批量带宽测速 ({0})', { 0: nodes.length }),
  })
}

/** Quick in-page latency test URL / mode editor (R3, R10). */
const testConfigOpen = ref(false)
const testConfigSaving = ref(false)
const testConfigUrl = ref('')
const testConfigMode = ref<NodeTestMode>('http')
const testConfigGroup = ref('')
const testConfigGroupUrl = ref('')
const testConfigGroupUrls = ref<Record<string, string>>({})

const testConfigSummary = computed(() => {
  const settings = snap.value.settings
  const modeVal = settings?.test_mode ?? 'http'
  if (modeVal === 'tcping') return 'TCPing'
  const rawUrl = (settings?.test_url || '').trim()
  if (!rawUrl) return 'HTTP'
  try {
    const host = new URL(rawUrl).hostname.replace(/^www\./, '')
    return modeVal === 'http_fallback_tcping' ? `${host} · TCP` : host
  } catch {
    return rawUrl.slice(0, 22)
  }
})

const testConfigTitle = computed(() => {
  const settings = snap.value.settings
  const modeVal = settings?.test_mode ?? 'http'
  const url = settings?.test_url || 'https://www.gstatic.com/generate_204'
  const modeLabel = modeVal === 'tcping' ? 'TCPing' : modeVal === 'http_fallback_tcping' ? tr('HTTP 失败自动回退 TCPing') : 'HTTP'
  return tr('测速配置：{0} · {1}', { 0: modeLabel, 1: url })
})

function openTestConfigModal(groupName?: string) {
  const settings = snap.value.settings
  testConfigUrl.value = settings?.test_url || 'https://www.gstatic.com/generate_204'
  testConfigMode.value = settings?.test_mode ?? 'http'
  testConfigGroupUrls.value = { ...(settings?.group_test_urls ?? {}) }
  const targetGroup = groupName ?? currentManualGroup()?.name ?? groups.value[0]?.name ?? ''
  testConfigGroup.value = targetGroup
  testConfigGroupUrl.value = targetGroup ? (testConfigGroupUrls.value[targetGroup] ?? '') : ''
  testConfigOpen.value = true
}

function onTestConfigGroupChange(nextGroup: string) {
  if (testConfigGroup.value) {
    const prevVal = testConfigGroupUrl.value.trim()
    if (prevVal) testConfigGroupUrls.value[testConfigGroup.value] = prevVal
    else delete testConfigGroupUrls.value[testConfigGroup.value]
  }
  testConfigGroup.value = nextGroup
  testConfigGroupUrl.value = nextGroup ? (testConfigGroupUrls.value[nextGroup] ?? '') : ''
}

async function saveTestConfig() {
  if (testConfigSaving.value) return
  const nextGroupUrls: Record<string, string> = { ...testConfigGroupUrls.value }
  if (testConfigGroup.value) {
    const groupVal = testConfigGroupUrl.value.trim()
    if (groupVal) nextGroupUrls[testConfigGroup.value] = groupVal
    else delete nextGroupUrls[testConfigGroup.value]
  }
  const url = testConfigUrl.value.trim() || 'https://www.gstatic.com/generate_204'
  testConfigSaving.value = true
  try {
    const res = await store.saveSettings({
      test_url: url,
      test_mode: testConfigMode.value,
      group_test_urls: nextGroupUrls,
    })
    if (res && !res.input_error) {
      testConfigOpen.value = false
    }
  } finally {
    testConfigSaving.value = false
  }
}

// Group headers are rendered even when their grid is folded. Keep node scans
// out of the render path (including the v-memo dependency list).
const groupStats = computed(() => {
  const results = store.testResults.value
  const times = store.testTimes.value
  const proxies = distinctProxies.value
  return new Map(groups.value.map((group) => {
    let latest = 0
    let longNames = false
    let failed = 0
    let ok = 0
    let best: { node: NodeItem; delay: number } | null = null
    for (const node of group.nodes) {
      // Phone rows with long names or a provider keep the controls below the title.
      if (node.name.length > 16 || node.provider_name) longNames = true
      const at = times[node.name]
      if (at && at > latest) latest = at
      if (!proxies.has(node.name)) continue
      const live = results[node.name]
      if (live ? live.failed : node.failed) {
        failed++
        continue
      }
      const delay = live ? live.delay : node.delay_ms
      if (delay == null) continue
      ok++
      if (group.kind === 'manual' && delay > 0 && (!best || delay < best.delay)) best = { node, delay }
    }
    // Retry operates on the original group even when filters hide failures.
    const original = catalogByName.value.get(group.name)
    let retry = failed
    if (original && original.nodes !== group.nodes) {
      retry = 0
      for (const node of original.nodes) {
        if (proxies.has(node.name) && (results[node.name]?.failed ?? node.failed)) retry++
      }
    }
    return [group.name, {
      latest: latest || null, retry, longNames,
      health: ok + failed > 0 ? { ok, tested: ok + failed } : null,
      best: best?.node.selected ? null : best,
    }]
  }))
})

function groupTestedAt(group: NodeGroup) {
  return groupStats.value.get(group.name)?.latest
}

function groupFailedCount(group: NodeGroup) {
  return groupStats.value.get(group.name)?.retry ?? 0
}

function groupHealthStats(group: NodeGroup) {
  return groupStats.value.get(group.name)?.health
}

function groupHealthText(group: NodeGroup): string {
  const stats = groupHealthStats(group)
  if (!stats) return ''
  return props.compact ? `${stats.ok}/${stats.tested}` : tr('可用 {0}/{1}', { 0: stats.ok, 1: stats.tested })
}

const nameLayouts = new WeakMap<NodeItem[], ReturnType<typeof nodeNameLayout>>()

/** Reuse the split/highlight work across overlapping windows for this search. */
const nameParts = computed(() => {
  const search = query.value
  const cache = new Map<string, NameParts>()
  return (group: NodeGroup, node: NodeItem) => {
    let layout = nameLayouts.get(group.nodes)
    if (!layout) nameLayouts.set(group.nodes, layout = nodeNameLayout(group.nodes.map((item) => item.name)))
    const title = dense.value && !search ? layout.compact(node.name) : node.name
    // In a two-column phone tile leave room for the region before the ellipsis.
    const cut = layout.tail(title, dense.value ? 4 : 10, listView.value ? 'default' : 'card')
    const key = `${title.length}:${cut}:${node.name}`
    const hit = cache.get(key)
    if (hit) return hit
    const parts = splitNodeName(title, cut, search)
    if (title !== node.name) parts.omitted = node.name.slice(title.length)
    if (cache.size >= 512) cache.clear()
    cache.set(key, parts)
    return parts
  }
})

/** Where an auto entry leads, or why that is not known yet. */
function viaText(node: NodeItem): string {
  if (isSmartGroup(autoOf(node))) return tr('按站点选择出口')
  const via = viaOf(node)
  if (via) return `→ ${via}`
  return kernelRunning.value ? tr('→ 等待测速') : tr('→ 连接后显示')
}

/** The name is laid out in two pieces; this keeps it whole for assistive technology. */
function nodeLabel(group: NodeGroup, node: NodeItem): string {
  const auto = autoOf(node)
  return [
    isSmartGroup(group) && node.selected ? tr('最近常用') : '',
    groupStrategy(group.group_type)?.ordered ? tr('优先级 {0}', { 0: rankOf(group, node) }) : '',
    node.name,
    auto ? `${groupTypeLabel(auto)} ${viaText(node)}` : metaTitle(node),
  ].filter(Boolean).join(', ')
}

function copyNodeName(node: NodeItem) {
  void store.copyText(node.name, tr('已复制节点名称：{0}', { 0: node.name }))
}

const ctxMenu = ref<{ x: number; y: number; items: MenuItem[]; group: NodeGroup; node: NodeItem | null } | null>(null)
const shareNodeName = ref<string | null>(null)
const mobileSheetTarget = ref<{ group: NodeGroup; node: NodeItem } | null>(null)

let longPressTimer: ReturnType<typeof setTimeout> | null = null
let suppressClickTimer: ReturnType<typeof setTimeout> | null = null
let longPressStart: { x: number; y: number } | null = null
let suppressNextSelectClick = false

function clearSuppressClickTimer() {
  if (suppressClickTimer !== null) {
    clearTimeout(suppressClickTimer)
    suppressClickTimer = null
  }
}

function clearLongPress(resetSuppress = false) {
  if (longPressTimer !== null) {
    clearTimeout(longPressTimer)
    longPressTimer = null
  }
  longPressStart = null
  if (resetSuppress) {
    clearSuppressClickTimer()
    suppressNextSelectClick = false
  }
}

function openNodeDetail(node: NodeItem) {
  shareNodeName.value = node.name
}

function openMobileNodeSheet(group: NodeGroup, node: NodeItem) {
  clearLongPress()
  mobileSheetTarget.value = { group, node }
}

function onNodePointerDown(event: PointerEvent, group: NodeGroup, node: NodeItem) {
  if (!isTouchOrCompact()) return
  if (event.button !== 0 && event.pointerType !== 'touch') return
  const target = event.target as HTMLElement | null
  if (target?.closest('.delay, .node-fav, .node-more, .node-open-auto, .node-insecure')) return
  clearLongPress(true)
  longPressStart = { x: event.clientX, y: event.clientY }
  longPressTimer = setTimeout(() => {
    longPressTimer = null
    longPressStart = null
    clearSuppressClickTimer()
    openMobileNodeSheet(group, node)
    suppressNextSelectClick = true
  }, 480)
}

function onNodePointerMove(event: PointerEvent) {
  if (!longPressStart || longPressTimer === null) return
  if (Math.hypot(event.clientX - longPressStart.x, event.clientY - longPressStart.y) > 10) {
    clearLongPress()
  }
}

function onNodePointerEnd() {
  clearLongPress()
  if (suppressNextSelectClick) {
    clearSuppressClickTimer()
    suppressClickTimer = setTimeout(() => {
      suppressClickTimer = null
      suppressNextSelectClick = false
    }, 350)
  }
}

function onNodeSelectClick(group: NodeGroup, node: NodeItem) {
  if (suppressNextSelectClick) {
    clearSuppressClickTimer()
    suppressNextSelectClick = false
    return
  }
  if (batchSelectMode.value) {
    if (isFilterableProxyNode(node)) toggleBatchNode(node.name)
    return
  }
  void pick(group, node)
}

function runMobileSheetAction(action: 'pick' | 'unfix' | 'test' | 'probe' | 'bandwidth' | 'detail' | 'favorite' | 'copy' | 'open-auto') {
  const target = mobileSheetTarget.value
  mobileSheetTarget.value = null
  if (!target) return
  const { group, node } = target
  if (action === 'pick') void pick(group, node)
  else if (action === 'unfix') void store.unfixGroup(group.name)
  else if (action === 'test') void store.testNode(node.name)
  else if (action === 'probe') probeNodes([node.name], node.name)
  else if (action === 'bandwidth') startNodeBandwidth(node.name)
  else if (action === 'detail') openNodeDetail(node)
  else if (action === 'favorite') toggleNodeFavorite(group.name, node.name)
  else if (action === 'copy') copyNodeName(node)
  else if (action === 'open-auto') openAuto(node.name)
}

/** Said at the entry; triggering when off offers an in-place one-click enable prompt (R8). */
const probeOffNote = computed(() => (kernelRunning.value && !nodeProbe.value ? tr('需开启节点探针') : undefined))

/** 检测服务可用性 (R1): needs a running kernel. */
function probeMenuItem(): MenuItem {
  return {
    id: 'probe',
    label: tr('检测服务可用性'),
    icon: 'globe',
    disabled: !kernelRunning.value,
    reason: !kernelRunning.value ? tr('未连接') : undefined,
    testId: 'probe-service',
  }
}

function groupMenuItems(group: NodeGroup): MenuItem[] {
  const targets = probeTargets(group)
  const items: MenuItem[] = []
  if (targets.length > 0) {
    items.push({
      id: 'batch-bandwidth',
      label: tr('该组批量带宽测速'),
      icon: 'url-test',
      disabled: !kernelRunning.value,
      reason: !kernelRunning.value ? tr('未连接') : undefined,
      groupLabel: probeOffNote.value,
      testId: `group-batch-bandwidth-${group.name}`,
    })
    items.push(probeMenuItem())
  }
  items.push({
    id: 'group-test-url',
    label: snap.value.settings?.group_test_urls?.[group.name] ? tr('修改该组测速 URL') : tr('自定义该组测速 URL'),
    icon: 'link',
    divider: targets.length > 0,
    testId: `group-test-url-${group.name}`,
  })
  return items
}

function openGroupContextMenu(event: MouseEvent, group: NodeGroup) {
  if (isTouchOrCompact() || !probeTargets(group).length) return
  event.preventDefault()
  ctxMenu.value = { x: event.clientX, y: event.clientY, items: groupMenuItems(group), group, node: null }
}

const openGroupMenuName = ref<string | null>(null)
function toggleGroupMoreMenu(name: string) {
  openGroupMenuName.value = openGroupMenuName.value === name ? null : name
}
function onGroupMoreSelect(group: NodeGroup, item: MenuItem) {
  openGroupMenuName.value = null
  if (item.id === 'probe') probeNodes(probeTargets(group), group.name)
  else if (item.id === 'batch-bandwidth') startGroupBatchBandwidth(group)
  else if (item.id === 'group-test-url') openTestConfigModal(group.name)
}

function isTouchOrCompact(): boolean {
  return (
    Boolean(props.compact) ||
    store.isAndroid.value ||
    store.isIos.value ||
    (typeof window !== 'undefined' && window.matchMedia?.('(pointer: coarse)').matches === true)
  )
}

function openNodeContextMenu(event: MouseEvent, group: NodeGroup, node: NodeItem) {
  event.preventDefault()
  if (isTouchOrCompact()) return
  openNodeMenu(event.clientX, event.clientY, group, node)
}

/** Shift+F10 or the menu key opens the same actions from any control of the row; macOS sends no contextmenu event. */
function onNodeKeydown(event: KeyboardEvent, group: NodeGroup, node: NodeItem) {
  if (event.key !== 'ContextMenu' && !(event.key === 'F10' && event.shiftKey)) return
  event.preventDefault()
  if (props.compact) {
    openMobileNodeSheet(group, node)
    return
  }
  const box = (event.currentTarget as HTMLElement).getBoundingClientRect()
  openNodeMenu(box.left + 16, box.bottom - 6, group, node)
}

function openNodeMenu(x: number, y: number, group: NodeGroup, node: NodeItem) {
  const items: MenuItem[] = []
  if (canPickNode(group)) {
    const isAuto = group.kind === 'auto'
    const busy = Boolean(store.busy[`select:${group.name}`])
    const alreadyPicked = isAuto ? group.fixed === node.name : node.selected
    const offlineAuto = isAuto && !kernelRunning.value
    items.push({
      id: 'pick',
      label: isAuto ? tr('固定此节点') : tr('选择此节点'),
      icon: 'check',
      disabled: alreadyPicked || offlineAuto || busy,
      reason: busy
        ? tr('切换中')
        : alreadyPicked
          ? (isAuto ? tr('已固定') : tr('当前已选'))
          : offlineAuto
            ? tr('未连接')
            : undefined,
    })
    if (isAuto && group.fixed === node.name) {
      items.push({
        id: 'unfix',
        label: tr('取消固定'),
        icon: 'x',
        disabled: offlineAuto || busy,
        reason: offlineAuto ? tr('未连接') : undefined,
      })
    }
  }
  const testBusy = store.testing.value || store.pendingTests.value.has(node.name)
  items.push({
    id: 'test',
    label: tr('测试延迟'),
    icon: 'zap',
    disabled: !canTest.value || testBusy,
    reason: !canTest.value ? tr('未连接') : testBusy ? tr('测速中') : undefined,
  })
  const favorited = store.isFavoriteNode(group.name, node.name)
  items.push({
    id: 'favorite',
    label: favorited ? tr('取消收藏') : tr('收藏节点'),
    icon: 'sparkles',
  })
  items.push({
    id: 'copy',
    label: tr('复制节点名称'),
    icon: 'copy',
  })
  const nestedAuto = autoOf(node)
  if (nestedAuto && !nestedAuto.hidden) {
    items.push({
      id: 'open-auto',
      label: tr('查看组策略与成员'),
      icon: 'chevron-right',
    })
  }
  if (isFilterableProxyNode(node)) {
    items.push({
      id: 'detail',
      label: tr('查看详情与分享'),
      icon: 'info',
      divider: true,
      testId: 'node-detail-share',
    })
    items.push({
      id: 'bandwidth',
      label: tr('带宽测速'),
      icon: 'url-test',
      disabled: !kernelRunning.value,
      reason: !kernelRunning.value ? tr('未连接') : undefined,
      // Heads this entry and the check below it.
      groupLabel: probeOffNote.value,
      testId: 'node-bandwidth-test',
    })
  }
  if (isFilterableProxyNode(node)) items.push(probeMenuItem())
  ctxMenu.value = { x, y, items, group, node }
}

function onNodeContextSelect(item: MenuItem) {
  const target = ctxMenu.value
  ctxMenu.value = null
  if (!target) return
  if (item.id === 'probe') {
    if (target.node) probeNodes([target.node.name], target.node.name)
    else probeNodes(probeTargets(target.group), target.group.name)
    return
  }
  if (item.id === 'batch-bandwidth') {
    startGroupBatchBandwidth(target.group)
    return
  }
  if (item.id === 'group-test-url') {
    openTestConfigModal(target.group.name)
    return
  }
  const node = target.node
  if (!node) return
  if (item.id === 'pick') pick(target.group, node)
  else if (item.id === 'unfix') void store.unfixGroup(target.group.name)
  else if (item.id === 'test') void store.testNode(node.name)
  else if (item.id === 'favorite') toggleNodeFavorite(target.group.name, node.name)
  else if (item.id === 'copy') copyNodeName(node)
  else if (item.id === 'open-auto') openAuto(node.name)
  else if (item.id === 'detail') openNodeDetail(node)
  else if (item.id === 'bandwidth') startNodeBandwidth(node.name)
}

const pendingSelectByGroup = ref<Record<string, string>>({})

function isGroupSwitching(groupName: string): boolean {
  return Boolean(pendingSelectByGroup.value[groupName] || store.busy[`select:${groupName}`])
}

function isNodeSwitching(groupName: string, nodeName: string): boolean {
  return pendingSelectByGroup.value[groupName] === nodeName
}

async function pick(group: NodeGroup, node: NodeItem) {
  if (!canPickNode(group)) return
  if (isGroupSwitching(group.name)) return
  // An auto group's current node can still be picked to fix it there (R28).
  if (node.selected && (group.kind === 'manual' || group.fixed === node.name)) return
  pendingSelectByGroup.value = { ...pendingSelectByGroup.value, [group.name]: node.name }
  try {
    await store.selectNode(group.name, node.name)
  } finally {
    if (pendingSelectByGroup.value[group.name] === node.name) {
      const next = { ...pendingSelectByGroup.value }
      delete next[group.name]
      pendingSelectByGroup.value = next
    }
  }
}

/** Lowest-latency tested proxy in a manual group, hidden if it is already selected. */
function fastestCandidate(group: NodeGroup) {
  return kernelRunning.value ? groupStats.value.get(group.name)?.best : null
}

async function pickFastest(group: NodeGroup) {
  const best = fastestCandidate(group)
  if (!best) return
  const res = await store.selectNode(group.name, best.node.name)
  if (res) {
    store.toast(tr('已切至最快节点：{0} ({1})', { 0: best.node.name, 1: delayText(best.delay, false) }), 'success')
  }
}

const testAllProgressPct = computed<number | null>(() => {
  if ((!store.busy.testAll && !store.busy.testFailed) || store.testProgress.value.total <= 0) return null
  return Math.min(100, Math.round((store.testProgress.value.tested / store.testProgress.value.total) * 100))
})

function groupTestProgressPct(name: string): number | null {
  if (store.activeTest.value?.group !== name || store.testProgress.value.total <= 0) return null
  return Math.min(100, Math.round((store.testProgress.value.tested / store.testProgress.value.total) * 100))
}

function nodeTitle(group: NodeGroup): string | undefined {
  if (group.kind === 'manual') return undefined
  if (group.pinnable) return kernelRunning.value ? tr('点选后固定使用该节点，可随时恢复自动') : tr('内核没有运行，连接后才能固定节点')
  return tr('{0} 组由内核自动择优，不可手动切换', { 0: groupTypeLabel(group) })
}

function isOpen(name: string) {
  return hasSearchOrTag.value || open.value.has(name)
}

/** Gap between the sticky toolbar and a located group header. */
const TOOLBAR_GAP = 12

/**
 * Landing on the page jumps straight to the group before the first paint; a long
 * smooth scroll through every card above it reads as lag, especially on phones.
 * Smooth scrolling is kept for moves within an already visible list.
 */
async function scrollToGroup(name: string | null, behavior: ScrollBehavior = 'instant') {
  if (!name) return
  if (isOpen(name)) lastJump.value = name
  await nextTick()
  const el = document.querySelector(`[data-group-card="${CSS.escape(name)}"]`)
  if (!(el instanceof HTMLElement)) return
  // On phones the scroller already reserves space for the safe area and a header.
  const toolbar = toolbarEl.value
  const scroller = toolbar?.closest('.main')
  const padding = scroller ? parseFloat(getComputedStyle(scroller).scrollPaddingTop) || 0 : 0
  const inset = toolbar ? parseFloat(getComputedStyle(toolbar).top) || 0 : 0
  const height = toolbar?.getBoundingClientRect().height ?? 0
  el.style.scrollMarginTop = `${Math.max(0, Math.ceil(height + inset - padding) + TOOLBAR_GAP)}px`
  el.scrollIntoView?.({ block: 'start', behavior })
  revealGroupPill(name)
}

/** The located ring is a short cue, not a lasting state: it fades and the request is cleared. */
const LOCATE_CUE_MS = 1600
let locateTimer: ReturnType<typeof setTimeout> | null = null
const locatedNodeKey = ref<string | null>(null)
let locateNodeTimer: ReturnType<typeof setTimeout> | null = null

function scheduleLocateClear(name: string) {
  if (locateTimer) clearTimeout(locateTimer)
  locateTimer = setTimeout(() => {
    locateTimer = null
    if (store.focusGroup.value === name) store.focusGroup.value = null
  }, LOCATE_CUE_MS)
}

const canLocateActive = computed(() => {
  if (mode.value === 'global') {
    const globalGroup = catalog.value.find((item) => item.name === 'GLOBAL')
    if (globalGroup?.now) return true
  }
  const preferred = currentManualGroup() ?? modeListed.value.find((item) => !autoHidden(item) && Boolean(item.now))
  return Boolean(preferred?.now)
})

async function locateActiveNode() {
  const preferred =
    mode.value === 'global'
      ? (catalog.value.find((item) => item.name === 'GLOBAL' && item.now) ??
        currentManualGroup() ??
        modeListed.value.find((item) => !autoHidden(item) && Boolean(item.now)))
      : (currentManualGroup() ?? modeListed.value.find((item) => !autoHidden(item) && Boolean(item.now)))
  if (!preferred || !preferred.now) return
  lastJump.value = preferred.name
  revealAuto(preferred)
  if (query.value) query.value = ''
  if (activeTag.value) activeTag.value = null
  if (activeRegion.value) activeRegion.value = null
  if (favoritesOnly.value) favoritesOnly.value = false
  if (!open.value.has(preferred.name)) {
    open.value = new Set([...open.value, preferred.name])
    persistOpen()
  }
  await nextTick()
  await grids.get(preferred.name)?.reveal(preferred.now)
  const groupCard = document.querySelector(`[data-group-card="${CSS.escape(preferred.name)}"]`)
  const nodeEl = groupCard?.querySelector(`[data-node="${CSS.escape(preferred.now)}"]`)
  const target = nodeEl instanceof HTMLElement ? nodeEl : groupCard instanceof HTMLElement ? groupCard : null
  if (target) {
    const barH = toolbarEl.value?.getBoundingClientRect().height ?? 0
    target.style.scrollMarginTop = `${Math.ceil(barH) + TOOLBAR_GAP + 52}px`
    target.scrollIntoView?.({ block: 'center', behavior: 'smooth' })
  }
  locatedNodeKey.value = `${preferred.name}::${preferred.now}`
  if (locateNodeTimer) clearTimeout(locateNodeTimer)
  locateNodeTimer = setTimeout(() => {
    locateNodeTimer = null
    locatedNodeKey.value = null
  }, LOCATE_CUE_MS)
}

/** Home deep links win: open the group, drop a filter that hides it, then scroll to it (R26). */
async function locate(name: string | null, behavior: ScrollBehavior = 'instant') {
  if (!name) return
  const group = manifest().find((item) => item.name === name)
  if (!group) return
  revealAuto(group)
  // A search or quick tag could hide the group or its nodes; the deep link wins.
  if (query.value) query.value = ''
  if (activeTag.value) activeTag.value = null
  if (activeRegion.value) activeRegion.value = null
  if (favoritesOnly.value) favoritesOnly.value = false
  if (!open.value.has(name)) {
    open.value = new Set([...open.value, name])
    persistOpen()
  }
  await scrollToGroup(name, behavior)
  scheduleLocateClear(name)
}

/**
 * Tapping the quick-jump pill bar opens and scrolls directly to that group while
 * keeping any active search/region/protocol/favorite filter intact (R4).
 * On phones, it focuses cleanly on that single group (unless "展开全部" is active).
 */
async function jumpToGroup(name: string, behavior: ScrollBehavior = 'smooth') {
  const group = manifest().find((item) => item.name === name)
  if (!group) return
  revealAuto(group)
  if (props.compact && !allExpanded.value) {
    open.value = new Set([name])
    persistOpen()
  } else if (!open.value.has(name)) {
    open.value = new Set([...open.value, name])
    persistOpen()
  }
  await scrollToGroup(name, behavior)
  scheduleLocateClear(name)
}

onMounted(() => {
  void (async () => {
    const target = store.focusGroup.value
    if (target) {
      await locate(target)
      if (
        typeof window !== 'undefined' &&
        window.matchMedia?.('(pointer: coarse)').matches !== true &&
        document.activeElement === document.body
      ) {
        const groupBtn = document.querySelector<HTMLElement>(
          `[data-group-card="${CSS.escape(target)}"] [data-testid^="group-toggle-"]`,
        )
        const returnBtn = document.querySelector<HTMLElement>('[data-testid="connection-return"]')
        ;(groupBtn ?? returnBtn)?.focus({ preventScroll: true })
      }
      return
    }
    if (mode.value === 'global' && modeListed.value.some((group) => group.name === 'GLOBAL') && !open.value.has('GLOBAL')) {
      open.value = new Set([...open.value, 'GLOBAL'])
      persistOpen()
    }
    // Only a first visit scrolls to the default group; a saved state stays where the user left it.
    // When that group already leads the list, scrolling would only hide the page head and its
    // 全部测速 action, so the page stays at the top.
    const fallback = currentManualGroup()?.name ?? null
    if (!storedOpen && fallback && groups.value[0]?.name !== fallback) await scrollToGroup(fallback)
  })()
})

watch(() => store.focusGroup.value, (name) => void locate(name, 'smooth'))

watch(
  modeListed,
  (list, prev) => {
    if (list.length > 0 && (!prev || prev.length === 0) && !storedOpen && open.value.size === 0) {
      const seeded = defaultOpen()
      if (seeded.size > 0) {
        open.value = seeded
        persistOpen()
      }
    }
  },
)

watch(
  [mode, () => modeListed.value.some((group) => group.name === 'GLOBAL')],
  ([nextMode, hasGlobal], [prevMode]) => {
    if (nextMode === 'global' && hasGlobal && prevMode !== 'global' && !open.value.has('GLOBAL')) {
      open.value = new Set([...open.value, 'GLOBAL'])
      persistOpen()
    }
  },
)

function measureToolbar() {
  toolbarHeight.value = Math.ceil(toolbarEl.value?.getBoundingClientRect().height ?? 0)
}

watch(toolbarEl, (element, previous) => {
  if (previous) toolbarObserver?.unobserve(previous)
  if (!element) {
    toolbarHeight.value = 0
    return
  }
  if (typeof ResizeObserver !== 'undefined') {
    toolbarObserver ??= new ResizeObserver(measureToolbar)
    toolbarObserver.observe(element)
  }
  measureToolbar()
})

onBeforeUnmount(() => {
  clearLongPress(true)
  toolbarObserver?.disconnect()
  toolbarObserver = null
  if (locateTimer) clearTimeout(locateTimer)
  locateTimer = null
  if (locateNodeTimer) clearTimeout(locateNodeTimer)
  locateNodeTimer = null
  // Leaving early must not keep the request alive for the next visit.
  if (store.focusGroup.value) store.focusGroup.value = null
})

const moreMenuOpen = ref(false)
const proxiesMoreItems = computed<MenuItem[]>(() => {
  const items: MenuItem[] = []
  if (props.compact && listed.value.length > 0) {
    items.push({
      id: 'locate',
      label: tr('定位当前选中节点'),
      icon: 'locate',
      disabled: !canLocateActive.value,
      reason: tr('未选择'),
      testId: 'locate-active-node',
    })
  }
  if (listed.value.length > 0) {
    items.push({
      id: 'batch-bandwidth',
      label: tr('批量带宽测速'),
      icon: 'url-test',
      disabled: !kernelRunning.value,
      reason: !kernelRunning.value ? tr('未连接') : undefined,
      testId: 'proxies-batch-bandwidth',
    })
  }
  if (canTest.value && failedNodeCount.value > 0) {
    items.push({
      id: 'retest-failed',
      label: tr('重测超时'),
      icon: 'refresh',
      badge: failedNodeCount.value,
      warn: true,
      disabled: store.testing.value,
      testId: 'retest-failed',
    })
  }
  if (props.compact && listed.value.length > 0) {
    items.push({
      id: 'test-config',
      label: tr('测速模式与 URL'),
      icon: 'link',
      testId: 'menu-test-config',
    })
  }
  // Phones have no right-click menus, so the group check sits here (R1).
  const probeGroup = props.compact ? currentManualGroup() : null
  if (probeGroup && probeTargets(probeGroup).length) {
    items.push({
      ...probeMenuItem(),
      groupLabel: probeOffNote.value,
      label: tr('检测「{0}」服务可用性', { 0: probeGroup.name }),
    })
  }
  if (showSmartHistory.value) {
    items.push({
      id: 'clear-smart-history',
      label: store.busy['flush:smart'] ? tr('清除中…') : tr('清除本配置 Smart 历史'),
      icon: 'trash',
      disabled: Boolean(store.busy['flush:smart']),
      testId: 'clear-smart-history',
    })
  }
  if (props.compact && listed.value.length > 0) {
    items.push({
      id: 'toggle-dense',
      label: tr('双列视图'),
      icon: 'grid',
      checked: dense.value,
      divider: true,
      testId: 'toggle-dense',
    })
    if (hasAutoGroups.value) {
      items.push({
        id: 'toggle-auto-groups',
        label: tr('显示自动策略组'),
        icon: 'cpu',
        badge: totalAutoGroupCount.value,
        checked: showAutoGroups.value,
        divider: true,
        testId: 'menu-toggle-auto-groups',
      })
    }
    items.push({
      id: 'toggle-all',
      label: allExpanded.value ? tr('收起全部') : tr('展开全部'),
      icon: allExpanded.value ? 'collapse-all' : 'expand-all',
      divider: !hasAutoGroups.value,
      testId: 'toggle-all',
    })
  }
  return items
})

function onProxiesMoreSelect(item: MenuItem) {
  moreMenuOpen.value = false
  if (item.id === 'probe') {
    const group = currentManualGroup()
    if (group) probeNodes(probeTargets(group), group.name)
  } else if (item.id === 'batch-bandwidth') enterBatchBandwidthMode()
  else if (item.id === 'test-config') openTestConfigModal()
  else if (item.id === 'locate') void locateActiveNode()
  else if (item.id === 'retest-failed') void store.retestFailedNodes()
  else if (item.id === 'clear-smart-history') void store.clearSmartHistory()
  else if (item.id === 'toggle-dense') view.value = dense.value ? 'card' : 'dense'
  else if (item.id === 'toggle-auto-groups') showAutoGroups.value = !showAutoGroups.value
  else if (item.id === 'toggle-all') toggleAll()
}

const groupPillsEl = ref<HTMLElement | null>(null)
const groupOverflow = ref(false)

// Scroll only this strip. scrollIntoView on a tab can undo the vertical group jump.
function revealGroupPill(name: string) {
  const bar = groupPillsEl.value
  if (!bar || !name || bar.scrollWidth <= bar.clientWidth) return
  const pill = bar.querySelector<HTMLElement>(`[data-testid="jump-group-${CSS.escape(name)}"]`)
  if (!pill) return
  const bounds = bar.getBoundingClientRect()
  const rect = pill.getBoundingClientRect()
  const inset = 22
  if (rect.left < bounds.left + inset || rect.right > bounds.right - inset) {
    bar.scrollLeft += (rect.left + rect.right - bounds.left - bounds.right) / 2
    updateScrollFade(bar)
  }
}

// Compare the entire strip against the space available without the button.
// Measuring only the reduced viewport would keep the button after a resize.
watch(groupPillsEl, (bar, _, cleanup) => {
  const row = bar?.parentElement
  const track = bar?.firstElementChild
  if (!bar || !row || !track) {
    groupOverflow.value = false
    return
  }
  const measure = () => {
    groupOverflow.value = track.scrollWidth > row.clientWidth + 2
    void nextTick(() => {
      updateScrollFade(bar)
      revealGroupPill(currentJump.value)
    })
  }
  measure()
  if (typeof ResizeObserver === 'undefined') return
  const observer = new ResizeObserver(measure)
  observer.observe(row)
  observer.observe(track)
  cleanup(() => observer.disconnect())
}, { flush: 'post' })

watch(currentJump, revealGroupPill, { flush: 'post' })

function onGroupKeydown(event: KeyboardEvent, index: number) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return
  const last = groups.value.length - 1
  const next = event.key === 'Home' ? 0 : event.key === 'End' ? last
    : event.key === 'ArrowRight' ? Math.min(last, index + 1)
    : event.key === 'ArrowLeft' ? Math.max(0, index - 1) : -1
  const target = groups.value[next]
  if (!target) return
  event.preventDefault()
  const button = groupPillsEl.value?.querySelector<HTMLElement>(`[data-testid="jump-group-${CSS.escape(target.name)}"]`)
  button?.focus({ preventScroll: true })
  revealGroupPill(target.name)
}
/** The horizontal chip row (group jump bar, tag or region filters) being mouse-dragged. */
const draggingRow = ref<HTMLElement | null>(null)
let pillsDragCleanup: (() => void) | null = null
let clickSuppressCleanup: (() => void) | null = null

function stopPillsDrag() {
  pillsDragCleanup?.()
  pillsDragCleanup = null
  draggingRow.value = null
}

/** Swallows the click the browser fires right after a drag ends on a chip. */
function suppressClickAfterDrag(row: HTMLElement) {
  clickSuppressCleanup?.()
  const onClick = (event: MouseEvent) => {
    if (!(event.target instanceof Node) || !row.contains(event.target)) return
    event.preventDefault()
    event.stopPropagation()
    clickSuppressCleanup?.()
  }
  const timer = setTimeout(() => clickSuppressCleanup?.(), 0)
  window.addEventListener('click', onClick, true)
  clickSuppressCleanup = () => {
    clearTimeout(timer)
    window.removeEventListener('click', onClick, true)
    clickSuppressCleanup = null
  }
}

/** Left-button drag scrolls any overflowing horizontal chip row. */
function onPillsMouseDown(event: MouseEvent) {
  if (event.button !== 0) return
  const el = event.currentTarget as HTMLElement | null
  if (!el || el.scrollWidth <= el.clientWidth) return
  stopPillsDrag()
  const startX = event.clientX
  const startScrollLeft = el.scrollLeft
  let moved = false

  const onMove = (moveEvent: MouseEvent) => {
    const dx = moveEvent.clientX - startX
    if (!moved && Math.abs(dx) >= 4) {
      moved = true
      draggingRow.value = el
    }
    if (moved) {
      el.scrollLeft = startScrollLeft - dx
      moveEvent.preventDefault()
      updateScrollFade(el)
    }
  }

  const onUp = () => {
    stopPillsDrag()
    if (moved) suppressClickAfterDrag(el)
  }

  window.addEventListener('mousemove', onMove)
  window.addEventListener('mouseup', onUp, { once: true })
  pillsDragCleanup = () => {
    window.removeEventListener('mousemove', onMove)
    window.removeEventListener('mouseup', onUp)
  }
}

function onHorizontalWheel(event: WheelEvent) {
  const el = event.currentTarget as HTMLElement | null
  if (event.ctrlKey || !el || el.scrollWidth <= el.clientWidth) return
  if (Math.abs(event.deltaY) > Math.abs(event.deltaX) && event.deltaY !== 0) {
    const before = el.scrollLeft
    el.scrollLeft += event.deltaY
    if (el.scrollLeft !== before) event.preventDefault()
    updateScrollFade(el)
  }
}

function updateScrollFade(el: HTMLElement | null) {
  if (!el) return
  const overflow = el.scrollWidth - el.clientWidth > 2
  if (!overflow) {
    el.dataset.fade = 'none'
    return
  }
  const atStart = el.scrollLeft <= 2
  const atEnd = el.scrollLeft + el.clientWidth >= el.scrollWidth - 2
  if (atStart && atEnd) el.dataset.fade = 'none'
  else if (atStart) el.dataset.fade = 'right'
  else if (atEnd) el.dataset.fade = 'left'
  else el.dataset.fade = 'both'
}

function onHorizontalScroll(event: Event) {
  updateScrollFade(event.currentTarget as HTMLElement | null)
}

const quickFiltersEl = ref<HTMLElement | null>(null)
const regionFiltersEl = ref<HTMLElement | null>(null)

function refreshAllFades() {
  updateScrollFade(groupPillsEl.value)
  updateScrollFade(quickFiltersEl.value)
  updateScrollFade(regionFiltersEl.value)
}

watch(
  [groupPillsEl, quickFiltersEl, regionFiltersEl, () => groups.value.length, () => quickFilters.value.length, () => regionFilters.value.length],
  () => {
    void nextTick(refreshAllFades)
  },
  { flush: 'post' },
)

onBeforeUnmount(() => {
  stopPillsDrag()
  clickSuppressCleanup?.()
})
</script>

<template>
  <div class="page proxies" :style="{ '--toolbar-h': `${toolbarHeight}px` }">
    <header class="page-head">
      <h1 :title="hiddenAutoCount ? tr('另有 {0} 个自动组由内核择优，未单独列出', { 0: hiddenAutoCount }) : undefined">
        {{ tr('代理') }}
        <span v-if="modeListed.length" class="sr-only">{{ tr('{0} 个代理组', { 0: modeListed.length - hiddenAutoCount }) }}</span>
      </h1>
      <div class="head-actions">
        <Segmented
          v-if="(snap.active_id || snap.custom_profile_active) && !compact"
          :model-value="snap.mode"
          :options="MODES"
          size="sm"
          :label="tr('出站模式')"
          :disabled="store.busy.mode"
          @update:model-value="store.setMode"
        />
        <span
          v-if="store.testing.value && store.testProgress.value.total > 0"
          class="test-progress small mono"
          data-testid="test-progress"
          aria-live="polite"
        >{{ tr('已测') }} {{ store.testProgress.value.tested }}/{{ store.testProgress.value.total }}</span>
        <span
          v-if="!kernelRunning && offlineProbe && snap.node_catalog.length"
          id="proxy-test-hint"
          class="test-hint sr-only"
          data-testid="test-hint"
        > {{ tr('未连接时测速会临时启动探测内核，完成后自动停止，不会建立连接。') }} </span>
        <button
          v-if="store.testing.value"
          type="button"
          class="btn ghost sm"
          :title="tr('取消当前测速')"
          data-testid="cancel-node-test"
          @click="store.cancelNodeTest()"
        >
          <Icon name="x" :size="14" />
          {{ compact ? tr('取消') : tr('取消测速') }}
        </button>
        <!-- Without groups there is nothing to test; the empty state below owns the next step.
             Disconnected, the connect bar's 「立即连接」 is the only primary action. -->
        <button
          v-else-if="canTest && snap.node_catalog.length"
          type="button"
          class="btn sm"
          :class="kernelRunning ? 'primary' : 'ghost'"
          :aria-describedby="!kernelRunning && offlineProbe ? 'proxy-test-hint' : undefined"
          :title="tr('测试全部节点延迟')"
          data-testid="test-all"
          @click="store.testAll()"
        >
          <Icon name="zap" :size="15" />
          {{ compact ? tr('测速') : tr('全部测速') }}
        </button>
        <div
          v-if="proxiesMoreItems.length > 0"
          class="menu-anchor"
          @keydown.esc.stop.prevent="moreMenuOpen = false"
        >
          <button
            type="button"
            class="icon-btn menu-trigger"
            :title="tr('更多操作')"
            :aria-label="tr('更多操作')"
            aria-haspopup="menu"
            :aria-expanded="moreMenuOpen"
            data-testid="proxies-more-trigger"
            @click="moreMenuOpen = !moreMenuOpen"
          >
            <Icon name="more" :size="15" />
            <span
              v-if="kernelRunning && failedNodeCount > 0"
              class="menu-trigger-badge warn mono"
              data-testid="proxies-more-failed-badge"
              aria-hidden="true"
            >{{ failedNodeCount }}</span>
          </button>
          <Menu
            :open="moreMenuOpen"
            :items="proxiesMoreItems"
            :label="tr('更多操作')"
            @select="onProxiesMoreSelect"
            @close="moreMenuOpen = false"
          />
        </div>
      </div>
    </header>

    <div
      v-if="compact && (snap.active_id || snap.custom_profile_active) && snap.node_catalog.length"
      class="proxies-mobile-mode"
      data-testid="proxies-mobile-mode"
    >
      <Segmented
        :model-value="snap.mode"
        :options="MODES"
        size="sm"
        :label="tr('出站模式')"
        :disabled="store.busy.mode"
        @update:model-value="store.setMode"
      />
    </div>

    <div
      v-if="!kernelRunning && snap.node_catalog.length"
      class="proxies-connect-bar"
      data-testid="proxies-connect-bar"
    >
      <span class="proxies-connect-text small">
        {{ !kernelRunning && !offlineProbe ? tr('当前未连接，连接后即可测速与实时生效') : tr('当前未连接，测速可用；连接后切换与固定节点才会实时生效') }}
      </span>
      <button
        type="button"
        class="btn primary sm"
        :disabled="store.connecting.value"
        data-testid="proxies-connect"
        @click="store.connect()"
      >
        <span v-if="store.connecting.value" class="spinner xs" />
        <Icon v-else name="power" :size="14" />
        {{ store.connecting.value ? tr('连接中') : tr('立即连接') }}
      </button>
    </div>

    <div
      v-if="snap.mode === 'direct' && snap.node_catalog.length"
      class="proxies-connect-bar direct-bar"
      data-testid="proxies-direct-bar"
    >
      <span class="proxies-connect-text small">
        <Icon name="zap" :size="15" /> {{ tr('当前为直连模式，选择的代理节点不会生效') }} </span>
      <button
        type="button"
        class="btn ghost sm"
        :disabled="Boolean(store.busy.mode)"
        data-testid="proxies-switch-rule"
        @click="store.setMode('rule')"
      > {{ tr('切回规则模式') }} </button>
    </div>

    <div v-if="listed.length" ref="toolbarEl" class="toolbar proxies-toolbar" data-testid="proxy-toolbar">
      <div class="search grow">
        <Icon name="search" :size="15" />
        <input v-model="query" type="search" :aria-label="tr('搜索节点、来源、协议或标签')" :placeholder="tr('名称、来源或协议')" data-testid="node-search" data-page-search />
        <span
          v-if="!compact && hasSearchOrTag && matchCount > 0"
          class="toolbar-count search-match-count small mono"
          data-testid="match-count"
          aria-live="polite"
        >{{ tr('匹配') }} {{ matchCount }} {{ tr('个节点') }}</span>
        <kbd v-if="!compact && !query" class="search-kbd" aria-hidden="true">/</kbd>
        <button v-if="query" type="button" class="icon-btn sm" :aria-label="tr('清空搜索')" data-testid="clear-search" @click="query = ''">
          <Icon name="x" :size="14" />
        </button>
      </div>
      <button
        v-if="!drawerExpanded && activeQuickFilter"
        type="button"
        class="chip-btn active proxy-active-filter-pill"
        :aria-label="tr('清除筛选：{0}', { 0: activeQuickFilter.label })"
        :title="tr('点击清除筛选')"
        data-testid="active-quick-filter-pill"
        @click="activeTag = null"
      >
        <span>{{ activeQuickFilter.label }}</span>
        <span class="proxy-quick-count">{{ activeQuickFilter.count }}</span>
        <Icon name="x" :size="12" />
      </button>
      <button
        v-if="!drawerExpanded && activeRegionFilter"
        type="button"
        class="chip-btn active proxy-active-filter-pill"
        :aria-label="tr('清除筛选：{0}', { 0: nodeRegionLabel(activeRegionFilter.id) })"
        :title="tr('点击清除筛选')"
        data-testid="active-region-filter-pill"
        @click="activeRegion = null"
      >
        <span>{{ nodeRegionLabel(activeRegionFilter.id) }}</span>
        <span class="proxy-quick-count">{{ activeRegionFilter.count }}</span>
        <Icon name="x" :size="12" />
      </button>
      <button
        v-if="!drawerExpanded && favoritesOnly && favoriteCount > 0"
        type="button"
        class="chip-btn active proxy-active-filter-pill"
        :aria-label="tr('清除筛选：{0}', { 0: tr('仅看收藏') })"
        :title="tr('点击清除筛选')"
        data-testid="active-favorites-filter-pill"
        @click="favoritesOnly = false"
      >
        <span>{{ tr('仅看收藏') }}</span>
        <span class="proxy-quick-count">{{ favoriteCount }}</span>
        <Icon name="x" :size="12" />
      </button>
      <button
        v-if="!drawerExpanded && hideFailed && failedNodeCount > 0"
        type="button"
        class="chip-btn active proxy-active-filter-pill"
        :aria-label="tr('显示超时节点')"
        :title="tr('显示超时节点')"
        data-testid="active-hide-failed-pill"
        @click="hideFailed = false"
      >
        <span>{{ tr('隐藏超时') }}</span>
        <span class="proxy-quick-count">{{ failedNodeCount }}</span>
        <Icon name="x" :size="12" />
      </button>
      <button
        v-if="!drawerExpanded && hidingInsecure"
        type="button"
        class="chip-btn active proxy-active-filter-pill"
        :aria-label="tr('显示不安全节点')"
        :title="tr('显示不安全节点')"
        data-testid="active-hide-insecure-pill"
        @click="hideInsecure = false"
      >
        <span>{{ tr('隐藏不安全节点') }}</span>
        <span class="proxy-quick-count">{{ insecureNodeCount }}</span>
        <Icon name="x" :size="12" />
      </button>
      <button
        v-if="!drawerExpanded && showAutoGroups && hasAutoGroups && compact"
        type="button"
        class="chip-btn active proxy-active-filter-pill"
        :aria-label="tr('显示自动策略组')"
        :title="tr('点击清除筛选')"
        data-testid="active-show-auto-groups-pill"
        @click="showAutoGroups = false"
      >
        <span>{{ tr('显示自动策略组') }}</span>
        <span class="proxy-quick-count">{{ totalAutoGroupCount }}</span>
        <Icon name="x" :size="12" />
      </button>
      <button
        v-if="!drawerExpanded && autoHiddenCount > 0"
        type="button"
        class="chip-btn proxy-active-filter-pill"
        :class="{ active: !showAutoHidden }"
        :title="tr('连续测速超时的节点已从视图隐藏，可在筛选中查看或恢复')"
        data-testid="active-auto-hidden-pill"
        @click="compact ? (optionsOpen = true) : (filtersOpen = true)"
      >
        <span>{{ tr('已自动隐藏 {0} 个', { 0: autoHiddenCount }) }}</span>
      </button>
      <div v-if="!compact" class="proxy-direct-tools" data-testid="proxy-direct-tools">
        <Segmented
          v-model="sort"
          :options="SORTS"
          size="sm"
          :label="tr('排序')"
          class="proxy-toolbar-sort"
          data-testid="proxy-sort"
        />
        <button
          v-if="hasAutoGroups"
          type="button"
          class="chip-btn proxy-auto-groups-chip"
          :class="{ active: showAutoGroups }"
          :aria-pressed="showAutoGroups"
          :title="showAutoGroups ? tr('隐藏自动策略组') : tr('显示 {0} 个自动策略组', { 0: totalAutoGroupCount })"
          data-testid="toolbar-toggle-auto-groups"
          @click="showAutoGroups = !showAutoGroups"
        >
          <Icon name="cpu" :size="12" />
          <span>{{ tr('自动组') }}</span>
          <span class="proxy-quick-count">{{ totalAutoGroupCount }}</span>
        </button>
        <button
          type="button"
          class="btn ghost sm tool-btn proxy-test-url-btn"
          :title="testConfigTitle"
          :aria-label="testConfigTitle"
          data-testid="proxy-test-url-btn"
          @click="openTestConfigModal()"
        >
          <Icon name="link" :size="13" />
          <span class="proxy-test-url-label">{{ testConfigSummary }}</span>
        </button>
        <button
          type="button"
          class="icon-btn sm tool-icon-btn"
          :disabled="!canLocateActive"
          :title="canLocateActive ? tr('定位当前选中节点') : tr('未选择')"
          :aria-label="tr('定位当前选中节点')"
          data-testid="locate-active-node"
          @click="locateActiveNode"
        >
          <Icon name="locate" :size="15" />
        </button>
        <button
          type="button"
          class="icon-btn sm tool-icon-btn"
          :title="allExpanded ? tr('收起全部') : tr('展开全部')"
          :aria-label="allExpanded ? tr('收起全部') : tr('展开全部')"
          data-testid="toggle-all"
          @click="toggleAll"
        >
          <Icon :name="allExpanded ? 'collapse-all' : 'expand-all'" :size="15" />
        </button>
        <div class="proxy-view-switch" role="radiogroup" :aria-label="tr('视图切换')" data-testid="proxy-view-switch">
          <button
            type="button"
            class="icon-btn sm proxy-view-btn"
            role="radio"
            :aria-checked="desktopView === 'card'"
            :class="{ active: desktopView === 'card' }"
            :title="tr('{0}视图', { 0: tr('卡片') })"
            :aria-label="tr('{0}视图', { 0: tr('卡片') })"
            data-testid="node-view-card"
            @click="view = 'card'"
          >
            <Icon name="grid" :size="14" />
          </button>
          <button
            type="button"
            class="icon-btn sm proxy-view-btn"
            role="radio"
            :aria-checked="desktopView === 'list'"
            :class="{ active: desktopView === 'list' }"
            :title="tr('{0}视图', { 0: tr('列表') })"
            :aria-label="tr('{0}视图', { 0: tr('列表') })"
            data-testid="node-view-list"
            @click="view = 'list'"
          >
            <Icon name="list" :size="14" />
          </button>
        </div>
      </div>
      <button
        v-if="compact"
        type="button"
        class="icon-btn options-btn menu-trigger"
        :class="{ active: optionsOpen }"
        :aria-expanded="optionsOpen"
        aria-controls="proxy-filter-drawer"
        :aria-label="tr('筛选')"
        :title="tr('筛选')"
        data-testid="toggle-options"
        @click="optionsOpen = !optionsOpen"
      >
        <Icon name="sliders" />
        <span v-if="hasHiddenSortCue" class="menu-trigger-dot accent" aria-hidden="true" />
      </button>
      <button
        v-else
        type="button"
        class="btn ghost sm tool-btn filter-drawer-toggle menu-trigger"
        :class="{ active: filtersOpen }"
        :aria-expanded="filtersOpen"
        :aria-pressed="filtersOpen"
        aria-controls="proxy-filter-drawer"
        :aria-label="filtersOpen ? tr('收起筛选') : tr('筛选')"
        :title="filtersOpen ? tr('收起筛选') : tr('筛选')"
        data-testid="toggle-proxy-filters"
        @click="filtersOpen = !filtersOpen"
      >
        <Icon name="filter" :size="14" />
        <span class="filter-toggle-label">{{ tr('筛选') }}</span>
      </button>
      <span v-if="compact && hasSearchOrTag && matchCount > 0" class="toolbar-count small" data-testid="match-count" aria-live="polite"> {{ tr('匹配') }} {{ matchCount }} {{ tr('个节点') }} </span>

      <!--
        Phones show the options in the shared Modal bottom sheet (drag handle, swipe-down,
        focus trap, Escape and system back); desktop keeps the same content inline.
      -->
      <component
        :is="compact ? Modal : InlineFrame"
        v-if="drawerExpanded"
        :title="tr('筛选')"
        :detent="compact ? 'medium' : undefined"
        @close="optionsOpen = false"
      >
      <div
        id="proxy-filter-drawer"
        class="proxy-filter-drawer"
        :class="{ sheet: compact }"
        data-testid="proxy-filter-drawer"
        @keydown.esc="onDrawerEscape"
      >
        <template v-if="compact">
          <div class="proxy-sheet-label">{{ tr('排序') }}</div>
          <div class="proxy-quick-row proxy-sort-row">
            <Segmented v-model="sort" :options="SORTS" size="sm" :label="tr('排序')" data-testid="proxy-sort" />
          </div>
        </template>

        <div
          v-if="quickFilters.length || favoriteCount > 0 || failedNodeCount > 0 || insecureNodeCount > 0 || autoHiddenCount > 0 || hasAutoGroups"
          class="proxy-quick-row"
        >
          <span class="drawer-row-label">{{ tr('标签') }}</span>
          <div
            ref="quickFiltersEl"
            class="proxy-quick-filters"
            :class="{ dragging: draggingRow !== null && draggingRow === quickFiltersEl }"
            role="group"
            :aria-label="tr('筛选')"
            data-testid="proxy-quick-filters"
            @mousedown="onPillsMouseDown"
            @wheel="onHorizontalWheel"
            @scroll.passive="onHorizontalScroll"
          >
            <button
              v-if="hasAutoGroups"
              type="button"
              class="chip-btn proxy-quick-chip show-auto-groups-chip"
              :class="{ active: showAutoGroups }"
              :aria-pressed="showAutoGroups"
              data-testid="toggle-show-auto-groups"
              @click="showAutoGroups = !showAutoGroups"
            >
              <span>{{ tr('显示自动策略组') }}</span>
              <span class="proxy-quick-count">{{ totalAutoGroupCount }}</span>
            </button>
            <button
              v-if="failedNodeCount > 0"
              type="button"
              class="chip-btn proxy-quick-chip hide-failed-chip"
              :class="{ active: hideFailed }"
              :aria-pressed="hideFailed"
              data-testid="hide-failed-nodes"
              @click="hideFailed = !hideFailed"
            >
              <span>{{ tr('隐藏超时') }}</span>
              <span class="proxy-quick-count">{{ failedNodeCount }}</span>
            </button>
            <button
              v-if="insecureNodeCount > 0"
              type="button"
              class="chip-btn proxy-quick-chip hide-insecure-chip"
              :class="{ active: hideInsecure }"
              :aria-pressed="hideInsecure"
              data-testid="hide-insecure-nodes"
              @click="hideInsecure = !hideInsecure"
            >
              <span>{{ tr('隐藏不安全节点') }}</span>
              <span class="proxy-quick-count">{{ insecureNodeCount }}</span>
            </button>
            <template v-if="autoHiddenCount > 0">
              <button
                type="button"
                class="chip-btn proxy-quick-chip auto-hidden-chip"
                :class="{ active: !showAutoHidden }"
                :aria-pressed="!showAutoHidden"
                :title="showAutoHidden ? tr('再次隐藏连续超时的节点') : tr('暂时显示自动隐藏的节点')"
                data-testid="auto-hidden-nodes"
                @click="showAutoHidden = !showAutoHidden"
              >
                <span>{{ tr('已自动隐藏 {0} 个', { 0: autoHiddenCount }) }}</span>
              </button>
              <button
                v-if="snap.active_id"
                type="button"
                class="btn ghost sm proxy-quick-reset"
                :disabled="Boolean(store.busy[`restoreHidden:${snap.active_id}`])"
                data-testid="restore-auto-hidden"
                @click="restoreAutoHiddenNodes"
              >
                <Icon name="refresh" :size="13" />
                {{ tr('恢复') }}
              </button>
            </template>
            <button
              v-if="favoriteCount > 0"
              type="button"
              class="chip-btn proxy-quick-chip proxy-fav-chip"
              :class="{ active: favoritesOnly }"
              :aria-pressed="favoritesOnly"
              data-testid="quick-filter-favorites"
              @click="favoritesOnly = !favoritesOnly"
            >
              <Icon name="star" class="star-icon" :size="12" :stroke="2" :filled="favoritesOnly" />
              <span>{{ tr('仅看收藏') }}</span>
              <span class="proxy-quick-count">{{ favoriteCount }}</span>
            </button>
            <button
              v-for="chip in quickFilters"
              :key="chip.id"
              type="button"
              class="chip-btn proxy-quick-chip"
              :class="{ active: activeTag === chip.id }"
              :aria-pressed="activeTag === chip.id"
              :data-testid="`quick-filter-${chip.id}`"
              @click="toggleQuickTag(chip.id)"
            >
              <span>{{ chip.label }}</span>
              <span class="proxy-quick-count">{{ chip.count }}</span>
            </button>
            <button
              v-if="hasActiveFilter"
              type="button"
              class="btn ghost sm proxy-quick-reset"
              data-testid="clear-proxy-quick-filters"
              @click="resetFilters"
            >
              <Icon name="x" :size="13" />
              {{ tr('重置筛选') }}
            </button>
          </div>
        </div>

        <div v-if="regionFilters.length" class="proxy-quick-row proxy-region-row">
          <span class="drawer-row-label">{{ regionRowLabel }}</span>
          <div
            ref="regionFiltersEl"
            class="proxy-quick-filters proxy-region-filters"
            :class="{ dragging: draggingRow !== null && draggingRow === regionFiltersEl }"
            role="group"
            :aria-label="tr('按地区筛选')"
            data-testid="proxy-region-filters"
            @mousedown="onPillsMouseDown"
            @wheel="onHorizontalWheel"
            @scroll.passive="onHorizontalScroll"
          >
            <button
              v-for="region in regionFilters"
              :key="region.id"
              type="button"
              class="chip-btn proxy-quick-chip proxy-region-chip"
              :class="{ active: activeRegion === region.id }"
              :aria-pressed="activeRegion === region.id"
              :data-testid="`region-filter-${region.id}`"
              @click="toggleRegionFilter(region.id)"
            >
              <span>{{ nodeRegionLabel(region.id) }}</span>
              <span class="proxy-quick-count">{{ region.count }}</span>
            </button>
            <button
              v-if="hasActiveFilter && !quickFilters.length && favoriteCount === 0 && failedNodeCount === 0 && insecureNodeCount === 0 && autoHiddenCount === 0"
              type="button"
              class="btn ghost sm proxy-quick-reset"
              data-testid="clear-proxy-quick-filters"
              @click="resetFilters"
            >
              <Icon name="x" :size="13" />
              {{ tr('重置筛选') }}
            </button>
          </div>
        </div>
      </div>
        <template v-if="compact" #footer>
          <button
            type="button"
            class="btn primary"
            data-testid="close-proxy-filters"
            @click="optionsOpen = false"
          >{{ tr('完成') }}</button>
        </template>
      </component>

      <div v-if="groups.length > 2 || (compact && hasAutoGroups)" class="proxy-group-nav-row proxy-group-nav-standalone">
        <nav
          v-if="groups.length > 2"
          ref="groupPillsEl"
          class="group-pills"
          :class="{ dragging: draggingRow !== null && draggingRow === groupPillsEl }"
          :aria-label="tr('代理组快速跳转')"
          data-testid="group-jump-bar"
          @mousedown="onPillsMouseDown"
          @wheel="onHorizontalWheel"
          @scroll.passive="onHorizontalScroll"
        >
          <div class="group-pills-track">
            <button
              v-for="(group, index) in groups"
              :key="group.name"
              type="button"
              class="group-pill"
              :class="{
                open: isOpen(group.name),
                focused: store.focusGroup.value === group.name,
                testing: store.activeTest.value?.group === group.name,
              }"
              :aria-busy="store.activeTest.value?.group === group.name || undefined"
              :aria-expanded="isOpen(group.name)"
              :aria-current="currentJump === group.name ? 'location' : undefined"
              :tabindex="!groupOverflow || (currentJump ? currentJump === group.name : index === 0) ? 0 : -1"
              @keydown="onGroupKeydown($event, index)"
              :title="group.name + ' · ' + tr('{0} 个节点', { 0: group.nodes.length })"
              :data-testid="`jump-group-${group.name}`"
              @click="jumpToGroup(group.name)"
            >
              <span class="group-pill-name"><NodeNameParts :parts="groupLabels.get(group.name)!" /></span>
              <span class="sr-only">{{ tr('{0} 个节点', { 0: group.nodes.length }) }}</span>
            </button>
          </div>
        </nav>
        <button
          v-if="compact && hasAutoGroups"
          type="button"
          class="chip-btn proxy-auto-groups-chip"
          :class="{ active: showAutoGroups }"
          :aria-pressed="showAutoGroups"
          data-testid="toolbar-toggle-auto-groups"
          @click="showAutoGroups = !showAutoGroups"
        >
          <span>{{ tr('自动组') }}</span>
          <span class="proxy-quick-count">{{ totalAutoGroupCount }}</span>
        </button>
        <SelectField
          v-if="groupOverflow"
          class="group-jump-all"
          data-testid="group-jump-all"
          :model-value="currentJump"
          :options="jumpOptions"
          :label="tr('全部分组')"
          :title="tr('{0} 个代理组', { 0: groups.length })"
          :trigger-label="tr('全部')"
          :search-placeholder="tr('搜索分组')"
          :sheet="compact"
          node-names
          @choose="jumpToGroup(String($event), 'instant')"
        />
      </div>
      <div v-if="testAllProgressPct != null" class="test-progress-track" aria-hidden="true">
        <span class="test-progress-fill" :style="{ width: `${testAllProgressPct}%` }" />
      </div>
    </div>

    <div
      v-if="batchSelectMode"
      class="proxies-connect-bar batch-bandwidth-bar"
      data-testid="batch-bandwidth-bar"
    >
      <span class="proxies-connect-text small">
        <Icon name="url-test" :size="14" />
        <span>{{ tr('点选节点加入批量带宽测速队列 · 已选 {0} 个', { 0: batchSelected.size }) }}</span>
      </span>
      <div class="batch-bandwidth-actions">
        <button
          type="button"
          class="btn ghost sm"
          data-testid="batch-select-current-group"
          @click="selectCurrentGroupForBatch"
        >{{ tr('选当前组') }}</button>
        <button
          v-if="batchSelected.size > 0"
          type="button"
          class="btn ghost sm"
          @click="clearBatchSelection"
        >{{ tr('清空') }}</button>
        <button
          type="button"
          class="btn primary sm"
          :disabled="batchSelected.size === 0 || !kernelRunning"
          data-testid="start-batch-bandwidth"
          @click="startBatchBandwidth"
        >{{ tr('开始测速') }}</button>
        <button
          type="button"
          class="btn ghost sm"
          data-testid="cancel-batch-bandwidth"
          @click="cancelBatchBandwidth"
        >{{ tr('取消') }}</button>
      </div>
    </div>

    <EmptyState
      v-if="!snap.node_catalog.length"
      variant="no-data"
      icon="globe"
      :title="snap.nodes_notice ? tr(snap.nodes_notice) : tr('没有代理组')"
      :description="tr('添加并启用一份配置后，这里会列出它的代理组与节点。')"
    >
      <template #action>
        <button type="button" class="btn primary sm" @click="store.go('profiles')">{{ tr('前往配置') }}</button>
      </template>
    </EmptyState>
    <EmptyState
      v-else-if="allGroupsHidden"
      variant="no-data"
      icon="globe"
      :title="tr('配置中的代理组均已隐藏')"
      :description="tr('这份配置把全部代理组标记为 hidden，如需在这里选择节点，请在配置中取消隐藏。')"
      data-testid="all-groups-hidden"
    />
    <EmptyState
      v-else-if="!groups.length && hideFailed && hiddenFailedByFilterCount > 0"
      compact
      variant="no-match"
      :title="tr('匹配的 {0} 个节点均已超时', { 0: hiddenFailedByFilterCount })"
      :description="tr('当前开启了「隐藏超时」，因此隐藏了全部匹配节点。你可以先显示超时节点，或仅重测超时节点。')"
      data-testid="no-match"
    >
      <template #action>
        <button
          type="button"
          class="btn primary sm"
          data-testid="show-failed-nodes-empty"
          @click="hideFailed = false"
        >{{ tr('显示超时节点') }}</button>
        <button
          v-if="canTest && !store.testing.value"
          type="button"
          class="btn ghost sm"
          data-testid="retest-failed-empty"
          @click="store.retestFailedNodes()"
        >{{ tr('重测超时') }}</button>
        <button
          type="button"
          class="btn ghost sm"
          data-testid="reset-proxy-filters"
          @click="resetFilters"
        >{{ tr('重置筛选') }}</button>
      </template>
    </EmptyState>
    <EmptyState
      v-else-if="!groups.length"
      compact
      variant="no-match"
      :title="tr('没有匹配的节点')"
      :description="tr('换一个关键词或筛选条件，或清空当前筛选。')"
      data-testid="no-match"
    >
      <template #action>
        <button
          type="button"
          class="btn ghost sm"
          data-testid="reset-proxy-filters"
          @click="resetFilters"
        >{{ (hideFailed || activeTag || activeRegion || favoritesOnly) && !needle ? tr('重置筛选') : tr('清空筛选') }}</button>
      </template>
    </EmptyState>

    <section
      v-for="(group, index) in groups"
      :key="group.name"
      v-memo="[group, autoNowKey, isOpen(group.name), view, compact, hideFailed, showAutoGroups, insecureMarks, nodeProbe, pendingSelectByGroup[group.name], quotaShownGroups.has(group.name), needle, activeTag, activeRegion, favoritesOnly, store.favoriteNodes.value, store.focusGroup.value, locatedNodeKey, kernelRunning, offlineProbe, store.testProgress.value, store.testResults.value, store.activeTest.value, store.pendingTests.value.size, groupStats.get(group.name), busyKeys, store.isHomeGroupPinned(group.name), batchSelectMode, batchSelected.size, openGroupMenuName === group.name, snap.settings?.group_test_urls?.[group.name]]"
      class="card group"
      :class="{ open: isOpen(group.name), located: store.focusGroup.value === group.name }"
      :data-group-card="group.name"
    >
      <header class="group-head" @contextmenu="openGroupContextMenu($event, group)">
        <button
          type="button"
          class="group-toggle"
          :aria-expanded="isOpen(group.name)"
          :aria-controls="`group-nodes-${index}`"
          :data-testid="`group-toggle-${group.name}`"
          @click="toggle(group.name)"
        >
          <span class="group-head-icon"><GroupIcon :icon="group.icon" :type="group.group_type" :size="22" /></span>
          <span class="group-title">
            <span class="group-name">
              <strong :title="group.name"><NodeNameParts :parts="groupLabels.get(group.name)!" /></strong>
              <span v-if="autoTypeLabel(group)" class="plain-tag group-kind" data-testid="group-kind">{{ autoTypeLabel(group) }}</span>
              <span
                v-if="group.fixed"
                class="plain-tag fixed-tag"
                :title="tr('已固定使用 {0}，恢复自动后由组策略选择', { 0: group.fixed })"
                :data-testid="`group-fixed-${group.name}`"
              >{{ tr('已固定') }}</span>
              <span
                v-if="isOpen(group.name) && groupHealthText(group)"
                class="group-health muted small mono"
                :title="groupTestedAt(group) ? tr('测速') + ' ' + formatRelative(groupTestedAt(group)!) : undefined"
              >{{ groupHealthText(group) }}</span>
            </span>
            <span class="group-now small">
              <span v-if="isSmartGroup(group) && group.now" class="muted">{{ tr('最近常用') }}</span>
              <ChainPath v-if="group.now" class="group-now-name" :hops="groupHops(group)" :groups="groupNamesSet" fold />
              <span v-else-if="group.kind === 'auto'" class="group-now-name">{{ isSmartGroup(group) && kernelRunning ? tr('尚无使用记录') : tr('连接后显示') }}</span>
              <span
                v-if="groupNowDelay(group)"
                class="group-delay mono"
                :class="groupNowTone(group)"
                :title="groupNowDelayKind(group) === 'tcping' ? tr('TCPing 握手延迟：{0}', { 0: groupNowDelay(group) }) : undefined"
              >
                <span v-if="groupNowDelayKind(group) === 'tcping'" class="delay-kind">TCP</span>
                {{ groupNowDelay(group) }}
              </span>
              <span v-if="store.activeTest.value?.group === group.name" class="small mono" data-testid="group-test-progress" aria-live="polite">{{ tr('已测') }} {{ store.testProgress.value.tested }}/{{ store.testProgress.value.total }}</span>
              <span v-else-if="groupTestedAt(group)" class="group-tested sr-only">{{ tr('测速') }} {{ formatRelative(groupTestedAt(group)!) }}</span>
            </span>
          </span>
        </button>
        <div
          v-if="isOpen(group.name) && ((canTest && groupFailedCount(group) > 0) || fastestCandidate(group) || group.fixed)"
          class="group-pill-actions"
          :data-testid="`group-pill-actions-${group.name}`"
        >
          <button
            v-if="canTest && groupFailedCount(group) > 0"
            type="button"
            class="btn ghost sm group-retest-failed"
            :disabled="store.testing.value"
            :title="tr('仅重测该组失败节点')"
            :aria-label="tr('仅重测该组失败节点')"
            :data-testid="`retest-failed-group-${group.name}`"
            @click="store.retestFailedNodes(group.name)"
          >
            <Icon name="refresh" :size="13" />
            <span class="group-retest-failed-label">{{ tr('重测失败') }}</span>
            <span class="mono">{{ groupFailedCount(group) }}</span>
          </button>
          <button
            v-if="fastestCandidate(group)"
            type="button"
            class="btn ghost sm group-fastest"
            :disabled="Boolean(store.busy[`select:${group.name}`])"
            :title="tr('切换至当前最快的节点：{0} ({1})', { 0: fastestCandidate(group)!.node.name, 1: delayText(fastestCandidate(group)!.delay, false) })"
            :data-testid="`pick-fastest-${group.name}`"
            @click="pickFastest(group)"
          >
            <Icon name="zap" :size="13" />
            <span class="group-fastest-label">{{ compact ? tr('最快') : tr('选最快') }}</span>
          </button>
          <button
            v-if="group.fixed"
            type="button"
            class="btn ghost sm group-unfix"
            :disabled="!kernelRunning || Boolean(store.busy[`select:${group.name}`])"
            :title="kernelRunning ? tr('解除固定，由组策略重新选择节点') : tr('内核没有运行')"
            :data-testid="`unfix-group-${group.name}`"
            @click="store.unfixGroup(group.name)"
          > {{ tr('恢复自动') }} </button>
        </div>
        <div class="group-head-controls">
          <!-- Pin the group to the top of Home's group list; on phones this is the only pin entry (R4). -->
          <button
            v-if="canPickNode(group) && !group.hidden"
            type="button"
            class="icon-btn group-pin"
            :class="{ active: store.isHomeGroupPinned(group.name) }"
            :aria-pressed="store.isHomeGroupPinned(group.name)"
            :aria-label="store.isHomeGroupPinned(group.name) ? tr('取消在首页置顶 {0}', { 0: group.name }) : tr('在首页置顶 {0}', { 0: group.name })"
            :title="store.isHomeGroupPinned(group.name) ? tr('取消在首页置顶') : tr('在首页置顶')"
            :data-testid="`proxies-pin-group-${group.name}`"
            @click="store.toggleHomePinnedGroup(group.name)"
          >
            <Icon name="pin" :size="15" />
          </button>
          <button
            type="button"
            class="icon-btn group-test"
            :aria-label="tr('测速 {0}', { 0: group.name })"
            :aria-describedby="!kernelRunning && offlineProbe ? 'proxy-test-hint' : undefined"
            :title="canTest ? tr('测试该组延迟') : tr('连接后才能测速')"
            :disabled="!canTest || store.testing.value"
            :aria-busy="store.activeTest.value?.group === group.name || undefined"
            :data-testid="`test-group-${group.name}`"
            @click="store.testGroup(group.name)"
          >
            <span v-if="store.busy[`test:${group.name}`]" class="spinner sm" />
            <Icon v-else name="zap" :size="16" />
          </button>
          <div
            v-if="isOpen(group.name)"
            class="menu-anchor group-more-anchor"
            @keydown.esc.stop.prevent="openGroupMenuName = null"
          >
            <button
              type="button"
              class="icon-btn group-more"
              :aria-label="tr('{0} 更多操作', { 0: group.name })"
              :title="tr('更多操作')"
              aria-haspopup="menu"
              :aria-expanded="openGroupMenuName === group.name"
              :data-testid="`group-more-${group.name}`"
              @click="toggleGroupMoreMenu(group.name)"
            >
              <Icon name="more" :size="14" />
            </button>
            <Menu
              :open="openGroupMenuName === group.name"
              :items="groupMenuItems(group)"
              :label="tr('{0} 更多操作', { 0: group.name })"
              @select="(item) => onGroupMoreSelect(group, item)"
              @close="openGroupMenuName = null"
            />
          </div>
          <span class="group-chevron" aria-hidden="true" @click="toggle(group.name)">
            <Icon name="chevron-down" class="chevron" :size="16" />
          </span>
        </div>
        <div v-if="groupTestProgressPct(group.name) != null" class="test-progress-track" aria-hidden="true">
          <span class="test-progress-fill" :style="{ width: `${groupTestProgressPct(group.name)}%` }" />
        </div>
      </header>

      <ProxyNodeGrid
        v-if="isOpen(group.name)"
        :id="`group-nodes-${index}`"
        :ref="(el) => { if (el) grids.set(group.name, el as InstanceType<typeof ProxyNodeGrid>); else grids.delete(group.name) }"
        :nodes="group.nodes"
        :long-names="groupStats.get(group.name)?.longNames"
        :dense="dense"
        :list="listView"
        :compact="compact"
      >
        <template v-if="groupStrategy(group.group_type) || (group.info?.length && quotaShownGroups.has(group.name))" #header>
          <p v-if="groupStrategy(group.group_type)" class="group-strategy small" data-testid="group-strategy">
            <Icon :name="groupStrategy(group.group_type)!.icon" :size="14" />
            <span>{{ groupStrategy(group.group_type)!.hint }}<template v-if="group.pinnable">{{ group.fixed ? tr('当前已固定为 {0}。', { 0: group.fixed }) : tr('点选节点可固定使用。') }}</template></span>
          </p>
          <div v-if="group.info?.length && quotaShownGroups.has(group.name)" class="group-quota small" data-testid="group-info">
            <div
              v-if="quotaOf(group.info).usage"
              class="group-quota-usage"
              :title="quotaOf(group.info).usage!.source"
              data-testid="group-quota-usage"
            >
              <div
                class="usage-bar"
                role="progressbar"
                aria-valuemin="0"
                aria-valuemax="100"
                :aria-valuenow="Math.round(quotaOf(group.info).usage!.percent)"
                :aria-label="tr('订阅流量用量')"
              >
                <span
                  :style="{ width: `${quotaOf(group.info).usage!.percent > 0 ? Math.max(quotaOf(group.info).usage!.percent, 1.5) : 0}%` }"
                  :class="{
                    danger: quotaOf(group.info).usage!.percent >= 98,
                    warn: quotaOf(group.info).usage!.percent > 85 && quotaOf(group.info).usage!.percent < 98,
                  }"
                />
              </div>
              <span class="group-quota-figure mono">{{ quotaOf(group.info).usage!.used }} / {{ quotaOf(group.info).usage!.total }}</span>
              <span class="group-quota-pct mono">{{ percentText(quotaOf(group.info).usage!.percent) }}</span>
            </div>
            <div v-if="quotaTagCount(quotaOf(group.info))" class="group-quota-tags">
              <span v-if="quotaOf(group.info).remaining" class="group-info-item" :title="quotaOf(group.info).remaining!.source">{{ tr('剩余 {0}', { 0: quotaOf(group.info).remaining!.value }) }}</span>
              <span v-if="quotaOf(group.info).expire" class="group-info-item" :title="quotaOf(group.info).expire!.source">{{ tr('到期 {0}', { 0: quotaOf(group.info).expire!.value }) }}</span>
              <span v-if="quotaOf(group.info).resetDays" class="group-info-item" :title="quotaOf(group.info).resetDays!.source">{{ resetText(quotaOf(group.info).resetDays!.value) }}</span>
              <span v-for="(text, textIndex) in quotaOf(group.info).others" :key="`${textIndex}:${text}`" class="group-info-item" :title="text">{{ text }}</span>
            </div>
          </div>
        </template>
        <template #default="{ nodes: visibleNodes }">
          <div
            v-if="!group.nodes.length && group.hiddenFailedCount"
            class="group-empty-filter small muted"
            data-testid="group-hidden-failed"
          >
            <span>{{ tr('当前已开启「隐藏超时」，已隐藏该组全部 {0} 个超时节点。', { 0: group.hiddenFailedCount }) }}</span>
            <button
              type="button"
              class="btn ghost sm"
              data-testid="show-failed-nodes"
              @click="hideFailed = false"
            >{{ tr('显示超时节点') }}</button>
          </div>
          <p v-else-if="!group.nodes.length" class="muted small">
            {{ hasSearchOrTag ? tr('没有匹配的节点') : kernelRunning ? tr('该组暂时没有可用节点，请检查资源页中的订阅源状态。') : tr('连接后加载订阅源节点。') }}
          </p>
          <div
            v-for="node in visibleNodes"
            :key="node.name"
            class="node"
            :class="{
              selected: node.selected,
              'batch-selected': batchSelectMode && batchSelected.has(node.name),
              switching: isNodeSwitching(group.name, node.name),
              favorited: store.isFavoriteNode(group.name, node.name),
              locked: !canPickNode(group),
              located: locatedNodeKey === `${group.name}::${node.name}`,
              'failed-node': nodeState(node).failed,
              'auto-hidden-node': Boolean(node.auto_hidden) && showAutoHidden,
            }"
            :data-node="node.name"
            @contextmenu.prevent="openNodeContextMenu($event, group, node)"
            @keydown="onNodeKeydown($event, group, node)"
            @pointerdown="onNodePointerDown($event, group, node)"
            @pointermove="onNodePointerMove"
            @pointerup="onNodePointerEnd"
            @pointercancel="onNodePointerEnd"
            @pointerleave="onNodePointerEnd"
          >
            <button
              type="button"
              class="node-select"
              :tabindex="canPickNode(group) ? undefined : -1"
              :aria-busy="isNodeSwitching(group.name, node.name) || undefined"
              :aria-disabled="(!canPickNode(group) || isGroupSwitching(group.name)) ? 'true' : undefined"
              :aria-pressed="canPickNode(group) ? node.selected : undefined"
              :aria-label="nodeLabel(group, node)"
              :title="nodeTitle(group)"
              aria-keyshortcuts="Shift+F10"
              :data-testid="`node-select-${node.name}`"
              @click="onNodeSelectClick(group, node)"
              @keydown.enter.prevent="onNodeSelectClick(group, node)"
              @keydown.space.prevent="onNodeSelectClick(group, node)"
            >
              <span class="node-name" :title="nameTitle(node)">
                <Icon v-if="node.selected && !isSmartGroup(group)" name="check" :size="14" :stroke="2.6" class="node-check" />
                <NodeNameParts :parts="nameParts(group, node)">
                  <span v-if="isSmartGroup(group) && node.selected" class="node-recent">{{ tr('最近常用') }}</span>
                  <span
                    v-if="groupStrategy(group.group_type)?.ordered"
                    class="node-rank mono"
                    :title="tr('优先级 {0}', { 0: rankOf(group, node) })"
                    data-testid="node-rank"
                  >{{ rankOf(group, node) }}</span>
                </NodeNameParts>
              </span>
              <!-- A phone tile gives its caption row to the delay or switching state. -->
              <template v-if="!dense || (!nodeDelay(node) && !store.pendingTests.value.has(node.name) && !isNodeSwitching(group.name, node.name))">
                <span v-if="autoOf(node)" class="node-meta node-via" data-testid="node-via">
                  <span class="node-via-target" :title="`${groupTypeLabel(autoOf(node)!)} ${viaText(node)}`">
                    <NodeNameParts v-if="viaOf(node)" :parts="splitNodeName(viaOf(node))">{{ '→ ' }}</NodeNameParts>
                    <template v-else>{{ viaText(node) }}</template>
                  </span>
                </span>
                <span v-else-if="node.provider_name || rowProtocol(node)" class="node-meta" :title="metaTitle(node)" data-testid="node-meta">
                  <span v-if="node.provider_name" class="node-provider">
                    <HighlightText :text="node.provider_name" :query="query" />
                  </span>
                  <span v-if="(!dense || !node.provider_name) && rowProtocol(node)" class="node-type">{{ rowProtocol(node) }}</span>
                </span>
              </template>
            </button>
            <button
              v-if="insecureOf(node).length"
              type="button"
              class="icon-btn xs node-insecure"
              :aria-label="insecureTitle(node)"
              :title="insecureTitle(node)"
              :data-testid="`node-insecure-${node.name}`"
              @click.stop="showInsecureReasons(node)"
            >
              <Icon name="alert" :size="12" />
            </button>
            <span
              v-if="isNodeSwitching(group.name, node.name)"
              class="node-switching-state"
              role="status"
              data-testid="node-switching"
            >
              <span class="spinner xs" aria-hidden="true" />
              <span>{{ tr('切换中') }}</span>
            </span>
            <!-- Phones show the star only for favourites; the node sheet toggles it. -->
            <button
              v-else-if="!compact || (store.isFavoriteNode(group.name, node.name) && !(dense && insecureOf(node).length))"
              type="button"
              class="icon-btn xs node-fav"
              :class="{ active: store.isFavoriteNode(group.name, node.name) }"
              :aria-pressed="store.isFavoriteNode(group.name, node.name)"
              :aria-label="store.isFavoriteNode(group.name, node.name) ? tr('取消收藏') : tr('收藏节点')"
              :title="store.isFavoriteNode(group.name, node.name) ? tr('取消收藏') : tr('收藏节点')"
              :data-testid="`fav-node-${node.name}`"
              @click.stop="toggleNodeFavorite(group.name, node.name)"
            >
              <Icon name="star" class="star-icon" :size="13" :stroke="2" :filled="store.isFavoriteNode(group.name, node.name)" />
            </button>
            <button
              v-if="!dense && !isNodeSwitching(group.name, node.name) && autoOf(node) && !autoOf(node)!.hidden"
              type="button"
              class="icon-btn sm node-open-auto"
              :aria-label="tr('查看{0}组 {1}', { 0: groupTypeLabel(autoOf(node)!), 1: node.name })"
              :title="tr('查看「{0}」的{1}策略与成员', { 0: node.name, 1: groupTypeLabel(autoOf(node)!) })"
              :data-testid="`open-auto-${node.name}`"
              @click="openAuto(node.name)"
            >
              <Icon name="chevron-right" :size="14" />
            </button>
            <!-- Phone rows keep one resident action (node-more): an untested node offers 测速 via long-press or the sheet. -->
            <button
              v-if="!isNodeSwitching(group.name, node.name) && (!compact || nodeDelay(node) || store.pendingTests.value.has(node.name))"
              type="button"
              class="delay"
              :class="[nodeTone(node), { busy: store.pendingTests.value.has(node.name), untested: !nodeDelay(node) }]"
              :aria-label="tr('测速 {0}', { 0: node.name })"
              :aria-describedby="!kernelRunning && offlineProbe ? 'proxy-test-hint' : undefined"
              :disabled="!canTest || store.testing.value"
              :aria-busy="store.pendingTests.value.has(node.name) || undefined"
              :title="canTest ? (nodeDelayKind(node) === 'tcping' && nodeDelay(node) ? tr('TCPing 握手延迟：{0}', { 0: nodeDelay(node) }) : tr('测试延迟')) : tr('连接后才能测速')"
              :data-testid="`test-node-${node.name}`"
              @click="store.testNode(node.name)"
            >
              <template v-if="store.pendingTests.value.has(node.name)"><span class="spinner xs" /><span class="sr-only">{{ tr('测速中') }}</span></template>
              <template v-else-if="nodeDelay(node)">
                <span v-if="nodeDelayKind(node) === 'tcping'" class="delay-kind" data-testid="delay-kind-tcping">TCP</span>
                {{ nodeDelay(node) }}
              </template>
              <Icon v-else name="zap" :size="13" class="delay-zap" />
            </button>
            <button
              v-if="compact && !isNodeSwitching(group.name, node.name)"
              type="button"
              class="icon-btn xs node-more"
              :aria-label="node.name + ' · ' + tr('更多操作')"
              :title="tr('更多操作')"
              :data-testid="`node-actions-${node.name}`"
              @click.stop="openMobileNodeSheet(group, node)"
            >
              <Icon name="more" :size="14" />
            </button>
          </div>
        </template>
      </ProxyNodeGrid>
    </section>

    <ContextMenu
      :open="Boolean(ctxMenu)"
      :x="ctxMenu?.x ?? 0"
      :y="ctxMenu?.y ?? 0"
      :items="ctxMenu?.items ?? []"
      :label="tr('节点操作')"
      @select="onNodeContextSelect"
      @close="ctxMenu = null"
    />

    <Modal
      :open="Boolean(mobileSheetTarget)"
      :title="mobileSheetTarget?.node.name ?? ''"
      :subtitle="mobileSheetTarget ? [mobileSheetTarget.group.name, mobileSheetTarget.node.provider_name, rowProtocol(mobileSheetTarget.node), nodeDelay(mobileSheetTarget.node)].filter(Boolean).join(' · ') : undefined"
      detent="auto"
      @close="mobileSheetTarget = null"
    >
      <div v-if="mobileSheetTarget" class="mobile-node-sheet" data-testid="mobile-node-sheet">
        <button
          v-if="canPickNode(mobileSheetTarget.group) && mobileSheetTarget.group.kind === 'auto' && mobileSheetTarget.group.fixed !== mobileSheetTarget.node.name"
          type="button"
          class="mobile-node-action"
          :disabled="!kernelRunning || isGroupSwitching(mobileSheetTarget.group.name)"
          data-testid="mobile-sheet-pin"
          @click="runMobileSheetAction('pick')"
        >
          <Icon name="pin" :size="16" />
          <span class="grow">{{ tr('固定到此节点') }}</span>
          <span v-if="!kernelRunning" class="muted small">{{ tr('未连接') }}</span>
        </button>
        <button
          v-if="canPickNode(mobileSheetTarget.group) && mobileSheetTarget.group.kind === 'auto' && mobileSheetTarget.group.fixed === mobileSheetTarget.node.name"
          type="button"
          class="mobile-node-action"
          :disabled="!kernelRunning || isGroupSwitching(mobileSheetTarget.group.name)"
          data-testid="mobile-sheet-unfix"
          @click="runMobileSheetAction('unfix')"
        >
          <Icon name="x" :size="16" />
          <span class="grow">{{ tr('取消固定') }}</span>
          <span v-if="!kernelRunning" class="muted small">{{ tr('未连接') }}</span>
        </button>
        <button
          type="button"
          class="mobile-node-action"
          :disabled="!canTest || store.testing.value || store.pendingTests.value.has(mobileSheetTarget.node.name)"
          data-testid="mobile-sheet-test"
          @click="runMobileSheetAction('test')"
        >
          <Icon name="zap" :size="16" />
          <span class="grow">{{ tr('单节点测速') }}</span>
          <span v-if="!canTest" class="muted small">{{ tr('未连接') }}</span>
        </button>
        <button
          v-if="isFilterableProxyNode(mobileSheetTarget.node)"
          type="button"
          class="mobile-node-action"
          :disabled="!kernelRunning"
          data-testid="mobile-sheet-probe"
          @click="runMobileSheetAction('probe')"
        >
          <Icon name="globe" :size="16" />
          <span class="grow">{{ tr('检测服务可用性') }}</span>
          <span v-if="!kernelRunning" class="muted small">{{ tr('未连接') }}</span>
          <span v-else-if="probeOffNote" class="muted small">{{ probeOffNote }}</span>
        </button>
        <button
          v-if="isFilterableProxyNode(mobileSheetTarget.node)"
          type="button"
          class="mobile-node-action"
          :disabled="!kernelRunning"
          data-testid="mobile-sheet-bandwidth"
          @click="runMobileSheetAction('bandwidth')"
        >
          <Icon name="url-test" :size="16" />
          <span class="grow">{{ tr('带宽测速') }}</span>
          <span v-if="!kernelRunning" class="muted small">{{ tr('未连接') }}</span>
          <span v-else-if="probeOffNote" class="muted small">{{ probeOffNote }}</span>
        </button>
        <button
          v-if="isFilterableProxyNode(mobileSheetTarget.node)"
          type="button"
          class="mobile-node-action"
          data-testid="mobile-sheet-detail"
          @click="runMobileSheetAction('detail')"
        >
          <Icon name="info" :size="16" />
          <span class="grow">{{ tr('查看详情与分享') }}</span>
        </button>
        <button
          v-if="autoOf(mobileSheetTarget.node) && !autoOf(mobileSheetTarget.node)!.hidden"
          type="button"
          class="mobile-node-action"
          data-testid="mobile-sheet-open-auto"
          @click="runMobileSheetAction('open-auto')"
        >
          <Icon name="chevron-right" :size="16" />
          <span class="grow">{{ tr('查看组策略与成员') }}</span>
        </button>
        <button
          type="button"
          class="mobile-node-action"
          data-testid="mobile-sheet-favorite"
          @click="runMobileSheetAction('favorite')"
        >
          <Icon name="star" :size="16" />
          <span class="grow">{{ store.isFavoriteNode(mobileSheetTarget.group.name, mobileSheetTarget.node.name) ? tr('取消收藏') : tr('收藏节点') }}</span>
        </button>
        <button
          type="button"
          class="mobile-node-action"
          data-testid="mobile-sheet-copy"
          @click="runMobileSheetAction('copy')"
        >
          <Icon name="copy" :size="16" />
          <span class="grow">{{ tr('复制节点名称') }}</span>
        </button>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" @click="mobileSheetTarget = null">{{ tr('关闭') }}</button>
      </template>
    </Modal>

    <Modal
      :open="Boolean(pendingProbeAction)"
      :title="tr('开启节点探针')"
      :subtitle="tr('启用后立即继续当前检测')"
      detent="auto"
      :before-close="() => !probeEnabling"
      @close="pendingProbeAction = null"
    >
      <div class="probe-enable-modal" data-testid="enable-node-probe-modal">
        <p class="small">
          {{ tr('按节点进行服务解锁检测或带宽测速需要先开启节点探针。开启后会在本地配置中注入探测监听并重载内核，不会改变你当前选中的代理节点。') }}
        </p>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" :disabled="probeEnabling" @click="pendingProbeAction = null">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn primary"
          :disabled="probeEnabling"
          :aria-busy="probeEnabling || undefined"
          data-testid="confirm-enable-node-probe"
          @click="confirmEnableNodeProbe"
        >
          <span v-if="probeEnabling" class="spinner xs" aria-hidden="true" />
          {{ tr('开启节点探针并继续') }}
        </button>
      </template>
    </Modal>

    <Modal
      :open="testConfigOpen"
      :title="tr('测速模式与 URL')"
      :subtitle="tr('在代理页直接调整延迟测速方式与测试地址')"
      detent="auto"
      :before-close="() => !testConfigSaving"
      @close="testConfigOpen = false"
    >
      <div class="proxy-test-config" data-testid="proxy-test-config-modal">
        <div class="field">
          <label>{{ tr('测速模式') }}</label>
          <Segmented
            v-model="testConfigMode"
            :options="TEST_MODE_OPTIONS"
            size="sm"
            :label="tr('测速模式')"
            data-testid="proxy-test-mode"
          />
        </div>
        <div class="field">
          <label for="proxy-test-url-input">{{ tr('全局测速 URL') }}</label>
          <input
            id="proxy-test-url-input"
            v-model="testConfigUrl"
            type="url"
            class="input mono"
            placeholder="https://www.gstatic.com/generate_204"
            data-testid="proxy-test-url-input"
          />
          <div class="proxy-url-presets">
            <button
              v-for="preset in TEST_URL_PRESETS"
              :key="preset.url"
              type="button"
              class="chip-btn"
              :class="{ active: testConfigUrl.trim() === preset.url }"
              @click="testConfigUrl = preset.url"
            >{{ preset.label }}</button>
          </div>
        </div>
        <div v-if="groups.length > 0" class="field">
          <label for="proxy-group-test-url-input">{{ tr('单组自定义测速 URL（可选）') }}</label>
          <div class="proxy-group-url-row">
            <select
              class="input proxy-group-url-select"
              :value="testConfigGroup"
              :aria-label="tr('选择代理组')"
              data-testid="proxy-group-test-url-select"
              @change="onTestConfigGroupChange(($event.target as HTMLSelectElement).value)"
            >
              <option v-for="item in modeListed" :key="item.name" :value="item.name">{{ item.name }}</option>
            </select>
            <input
              id="proxy-group-test-url-input"
              v-model="testConfigGroupUrl"
              type="url"
              class="input mono"
              :placeholder="tr('留空使用全局测速 URL')"
              data-testid="proxy-group-test-url-input"
            />
          </div>
        </div>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" :disabled="testConfigSaving" @click="testConfigOpen = false">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn primary"
          :disabled="testConfigSaving"
          :aria-busy="testConfigSaving || undefined"
          data-testid="proxy-test-config-save"
          @click="saveTestConfig"
        >
          <span v-if="testConfigSaving" class="spinner xs" aria-hidden="true" />
          {{ tr('保存') }}
        </button>
      </template>
    </Modal>

    <NodeShareModal
      v-if="shareNodeName"
      :open="Boolean(shareNodeName)"
      :node-name="shareNodeName"
      @close="shareNodeName = null"
    />
  </div>
</template>

<style>
/* ProxyNodeGrid owns row heights for both the list and the virtual grid. */
.page.proxies .page-head {
  flex-wrap: wrap;
}
.page.proxies .head-actions {
  flex: none;
  flex-wrap: nowrap;
  margin-left: auto;
}
.page.proxies .test-progress {
  color: var(--text-3);
  font-size: var(--type-caption);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.compact .page.proxies .head-actions .btn,
.compact .page.proxies .head-actions .menu-trigger {
  min-height: var(--touch-min);
  min-width: var(--touch-min);
}
.compact .page.proxies .head-actions .btn {
  padding-inline: 14px;
}

.page.proxies .proxies-mobile-mode {
  display: flex;
  align-items: center;
}
.page.proxies .proxies-mobile-mode .segmented {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  width: 100%;
}
.page.proxies .proxies-mobile-mode .segmented .segment {
  justify-content: center;
  min-width: 0;
}

/* Connection and routing exceptions stay next to their actions. */
.page.proxies .proxies-connect-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  min-height: 46px;
  padding: 4px 0;
}
.page.proxies .proxies-connect-bar.direct-bar .proxies-connect-text {
  color: var(--fair-ink);
}
.page.proxies .proxies-connect-text {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  color: var(--text-2);
  font-size: var(--type-footnote);
  /* Narrow screens: balanced lines instead of a one-word orphan (R11). */
  text-wrap: balance;
}
.page.proxies .proxies-connect-bar .btn {
  flex: none;
}
.page.proxies .proxies-connect-bar.direct-bar .proxies-connect-text .icon {
  flex: none;
  color: var(--fair-ink);
}

/* ───────────── Sticky toolbar: streamlined search + filter + jump bar ───────────── */
.page.proxies .proxies-toolbar {
  position: sticky;
  top: 0;
  z-index: 4;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 8px;
  min-width: 0;
  margin: 0 calc(var(--page-pad-x) * -1);
  padding: 6px var(--page-pad-x) 7px;
  /* Match the scrolling surface so the toolbar can cover rows beneath it. */
  background: var(--bg);
}
.shell.chrome-macos:not(.compact) .page.proxies .proxies-toolbar {
  padding-top: 12px;
}
.compact .page.proxies .proxies-toolbar {
  top: var(--safe-top);
  gap: 4px 8px;
  padding-block: 0;
  background: var(--bg);
}
.page.proxies .proxies-toolbar .search {
  display: flex;
  flex: 1 1 180px;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.page.proxies .proxies-toolbar .search input {
  flex: 1;
  min-width: 0;
}
.page.proxies .proxy-direct-tools {
  display: inline-flex;
  flex: none;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.page.proxies .proxy-direct-tools .tool-icon-btn {
  width: var(--control-h-sm);
  height: var(--control-h-sm);
  color: var(--text-2);
}
.page.proxies .proxy-direct-tools .tool-icon-btn:hover:not(:disabled) {
  color: var(--text);
}
.page.proxies .proxy-view-switch {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border-radius: var(--radius-control);
  background: var(--control-track);
}
.page.proxies .proxy-view-btn {
  width: calc(var(--control-h-sm) - 4px);
  height: calc(var(--control-h-sm) - 4px);
  border-radius: calc(var(--radius-control) - 2px);
  color: var(--text-3);
}
.page.proxies .proxy-view-btn.active {
  background: var(--surface);
  color: var(--accent-ink);
  box-shadow: var(--shadow-sm);
}
.page.proxies .proxy-test-url-btn {
  gap: 5px;
  max-width: 170px;
  height: var(--control-h-sm);
  padding-inline: 8px;
  color: var(--text-2);
  font-size: var(--type-caption);
}
.page.proxies .proxy-test-url-label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.page.proxies .proxy-auto-groups-chip {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  height: var(--segment-h-sm);
  padding: 0 9px;
  border-radius: var(--radius-control);
  font-size: var(--type-caption);
}
.page.proxies .batch-bandwidth-bar {
  padding: 8px 12px;
  border-radius: var(--radius-control);
  background: var(--accent-tint);
}
.page.proxies .batch-bandwidth-actions {
  display: inline-flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
}
.probe-enable-modal p {
  margin: 0;
  color: var(--text-2);
  line-height: 1.55;
}
.proxy-test-config {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.proxy-url-presets {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 6px;
}
.proxy-group-url-row {
  display: grid;
  grid-template-columns: minmax(120px, 160px) minmax(0, 1fr);
  gap: 8px;
}
@media (max-width: 560px) {
  .proxy-group-url-row {
    grid-template-columns: minmax(0, 1fr);
  }
}
.page.proxies .search-match-count {
  flex: none;
  color: var(--text-2);
  font-size: max(var(--font-min), 11px);
  font-variant-numeric: tabular-nums;
}
.page.proxies .toolbar-count {
  color: var(--text-3);
  font-size: var(--type-caption);
  white-space: nowrap;
}
.compact .page.proxies .toolbar-count {
  flex-basis: 100%;
  order: 3;
}

/* The filter button aligns visually with the search field on desktop and compact. */
.page.proxies .proxies-toolbar .filter-drawer-toggle,
.page.proxies .proxies-toolbar .options-btn {
  flex: none;
  gap: 6px;
  min-height: var(--control-h);
  min-width: var(--control-h);
}
.compact .page.proxies .proxies-toolbar .options-btn {
  order: 2;
  width: var(--touch-min);
  min-height: var(--touch-min);
  color: var(--text-2);
}
.page.proxies .proxies-toolbar .options-btn.active {
  background: var(--accent-soft);
  color: var(--accent-ink);
}
@media (max-width: 900px) {
  .page.proxies .proxies-toolbar .filter-drawer-toggle {
    width: var(--control-h);
    padding: 0;
  }
  .page.proxies .filter-toggle-label {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: -1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
}

/* Active filters stay visible (and removable) while the drawer is folded. */
.page.proxies .proxy-active-filter-pill {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  height: var(--segment-h-sm);
  padding: 0 9px 0 11px;
  border-radius: var(--radius-control);
  font-size: var(--type-caption);
}
.compact .page.proxies .proxy-active-filter-pill {
  order: 3;
  height: 36px;
}

/* ───────────── Filter drawer (desktop inline card, phone bottom sheet) ───────────── */
.page.proxies .proxy-filter-drawer {
  flex: 1 1 100%;
  order: 4;
  display: flex;
  flex-direction: column;
  gap: 8px;
  width: 100%;
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  padding-block: 8px;
}
/* Phone: the same options inside the shared Modal sheet (teleported out of .page.proxies). */
.proxy-filter-drawer.sheet {
  display: flex;
  flex-direction: column;
  gap: 14px;
  min-width: 0;
}
.proxy-filter-drawer.sheet .proxy-sheet-label,
.proxy-filter-drawer.sheet .drawer-row-label {
  color: var(--text-3);
  font-size: var(--type-caption);
  font-weight: 620;
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-row,
.page.proxies .proxy-group-nav-row {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  min-width: 0;
  max-width: 100%;
}
/* Phones stack each sheet section under its caption and wrap chips instead of scrolling. */
.proxy-filter-drawer.sheet .proxy-quick-row {
  flex-direction: column;
  align-items: stretch;
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-sort-row {
  gap: 8px;
}
.compact :is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-sort-row .segmented {
  width: 100%;
}
.compact :is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-sort-row .segmented .segment {
  flex: 1 1 0;
  justify-content: center;
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-filters {
  flex: 1 1 0;
  display: flex;
  align-items: center;
  gap: 6px;
  width: 0;
  min-width: 0;
  max-width: 100%;
  padding: 1px 0;
  overflow-x: auto;
  overscroll-behavior-x: contain;
  touch-action: pan-x;
  scrollbar-width: none;
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-filters::-webkit-scrollbar,
.page.proxies .group-pills::-webkit-scrollbar {
  display: none;
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-filters.dragging,
.page.proxies .group-pills.dragging,
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-filters.dragging *,
.page.proxies .group-pills.dragging * {
  cursor: grabbing;
  user-select: none;
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .drawer-row-label {
  flex: none;
  padding-right: 2px;
  color: var(--text-3);
  font-size: var(--type-caption);
  font-weight: 580;
  user-select: none;
}
.page.proxies .drawer-close-btn {
  flex: none;
  width: 26px;
  height: 26px;
  margin-left: auto;
  color: var(--text-3);
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-chip,
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-reset {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  height: var(--segment-h-sm);
  padding: 0 11px;
  border-radius: var(--radius-control);
  font-size: var(--type-caption);
}
.proxy-filter-drawer.sheet .proxy-quick-chip,
.proxy-filter-drawer.sheet .proxy-quick-reset {
  min-height: 40px;
  padding: 0 12px;
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-count {
  font-size: max(var(--font-min), 11px);
  font-variant-numeric: tabular-nums;
  opacity: 0.72;
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-fav-chip.active .star-icon {
  color: var(--fair-ink);
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-filters[data-fade='right'],
.page.proxies .group-pills[data-fade='right'] {
  mask-image: linear-gradient(to right, #000 calc(100% - 22px), transparent);
  -webkit-mask-image: linear-gradient(to right, #000 calc(100% - 22px), transparent);
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-filters[data-fade='left'],
.page.proxies .group-pills[data-fade='left'] {
  mask-image: linear-gradient(to left, #000 calc(100% - 22px), transparent);
  -webkit-mask-image: linear-gradient(to left, #000 calc(100% - 22px), transparent);
}
:is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-filters[data-fade='both'],
.page.proxies .group-pills[data-fade='both'] {
  mask-image: linear-gradient(to right, transparent, #000 18px, #000 calc(100% - 22px), transparent);
  -webkit-mask-image: linear-gradient(to right, transparent, #000 18px, #000 calc(100% - 22px), transparent);
}

/* Placed after the fade masks so the wrapped sheet chips never fade (also outranks them). */
.modal .proxy-filter-drawer.sheet .proxy-quick-filters {
  width: 100%;
  flex-wrap: wrap;
  overflow: visible;
  mask-image: none;
  -webkit-mask-image: none;
}

/* ───────────── Group jump bar (compact height to keep node cards prominent) ───────────── */
.page.proxies .proxy-group-nav-standalone {
  flex: 1 1 100%;
  order: 5;
  width: 100%;
}
.page.proxies .proxy-group-nav-row .group-pills {
  flex: 1 1 0;
  position: relative;
  display: flex;
  align-items: center;
  width: 0;
  min-width: 0;
  max-width: 100%;
  margin: 0;
  padding: 0;
  overflow-x: auto;
  overscroll-behavior-x: contain;
  touch-action: pan-x;
  scrollbar-width: none;
  user-select: none;
  -webkit-user-select: none;
}
.page.proxies .group-pills-track {
  display: flex;
  flex: none;
  align-items: center;
  gap: 4px;
  width: max-content;
}
.shell:not(.compact) .page.proxies .group-pills:not([data-fade='none']) {
  cursor: grab;
}
.page.proxies .group-jump-all {
  position: relative;
  flex: none;
  gap: 2px;
  height: var(--control-h);
  padding: 0 6px 0 10px;
  border: 0;
  background: transparent;
  box-shadow: none;
  color: var(--text-2);
  font-size: var(--type-secondary);
}
.page.proxies .group-jump-all::before {
  content: '';
  position: absolute;
  left: -4px;
  height: 16px;
  width: 1px;
  background: var(--separator);
}
.compact .page.proxies .group-jump-all {
  height: var(--touch-min);
}
.page.proxies .group-jump-all:hover {
  background: var(--hover);
  color: var(--text);
}
.page.proxies .group-jump-all.open {
  background: var(--accent-soft);
  color: var(--accent-ink);
}
/* Keep toolbar to at most two clean strips: search + direct tools, then group nav (R3). */
@container main (min-width: 1120px) {
  .page.proxies .proxies-toolbar .search {
    flex: 1 1 220px;
    max-width: 340px;
  }
}
.page.proxies .group-pill {
  display: inline-flex;
  flex: none;
  align-items: center;
  min-height: var(--control-h);
  padding: 0 10px;
  border-radius: var(--radius-control);
  color: var(--text-2);
  font-size: var(--type-secondary);
  font-weight: 500;
  white-space: nowrap;
  -webkit-tap-highlight-color: transparent;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.compact .page.proxies .group-pill {
  min-height: var(--touch-min);
  padding-inline: 8px;
}
.page.proxies .group-pill:hover {
  background: var(--hover);
  color: var(--text);
}
.page.proxies .group-pill[aria-current],
.page.proxies .group-pill.focused {
  color: var(--accent-ink);
  font-weight: 640;
}
.page.proxies .group-pill[aria-current] .group-pill-name {
  box-shadow: inset 0 -2px currentColor;
}
.page.proxies .group-pill.testing {
  color: var(--accent-ink);
}
.page.proxies .group-pill-name {
  display: flex;
  align-items: baseline;
  max-width: 160px;
  overflow: hidden;
  padding-block: 6px;
  text-overflow: ellipsis;
}

.page.proxies .test-progress-track {
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  height: 2px;
  overflow: hidden;
  background: var(--accent-soft);
  pointer-events: none;
}
.page.proxies .test-progress-fill {
  display: block;
  height: 100%;
  border-radius: 0 var(--radius-pill) var(--radius-pill) 0;
  background: var(--accent);
  transition: width var(--dur-base) var(--ease);
}

/* Frameless proxy groups: headers and node grids sit directly on the canvas (R1, R3). */
.page.proxies .group {
  padding: 0;
  border-radius: 0;
  background: transparent;
  overflow: visible;
}
.page.proxies .group.located {
  animation: proxy-locate 1.6s var(--ease) both;
}

.page.proxies .group-head {
  position: relative;
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 4px 0;
  background: transparent;
  border-bottom: 1px solid var(--separator);
}
.page.proxies .group-head-controls {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex: none;
}
.page.proxies .group-more {
  color: var(--text-3);
}
.page.proxies .delay-kind {
  margin-right: 3px;
  font-size: max(var(--font-min), 10px);
  font-weight: 640;
  letter-spacing: 0.02em;
  opacity: 0.78;
}
.page.proxies .group-toggle {
  display: flex;
  flex: 1;
  align-items: center;
  gap: 11px;
  min-width: 0;
  min-height: calc(46px - 2 * var(--tighten));
  padding: 4px 8px;
  border: 0;
  border-radius: var(--radius-control);
  background: transparent;
  color: inherit;
  text-align: left;
  transition: background var(--dur-fast) var(--ease);
}
/* Touch screens must not keep a sticky hover tint on the header. */
@media (hover: hover) {
  .page.proxies .group-toggle:hover {
    background: var(--hover);
  }
}
.page.proxies .group-toggle:active {
  background: var(--hover);
}
.page.proxies .group-head-icon {
  display: inline-grid;
  flex: none;
  place-items: center;
  width: 24px;
  height: 24px;
  color: var(--text-2);
}
.page.proxies .group.open .group-head-icon {
  color: var(--accent-ink);
}
.page.proxies .group-head-icon .group-icon {
  color: inherit;
}
.page.proxies .group-title {
  display: flex;
  flex: 1;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}
.page.proxies .group-name {
  display: flex;
  flex-wrap: nowrap;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.page.proxies .group-name strong {
  display: flex;
  align-items: baseline;
  min-width: 0;
  overflow: hidden;
  color: var(--text);
  font-size: var(--type-body);
  font-weight: 650;
  letter-spacing: -0.015em;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.page.proxies .group-health {
  flex: none;
  color: var(--text-3);
  font-size: var(--type-caption);
  font-variant-numeric: tabular-nums;
}
.page.proxies .group-now {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
  overflow: hidden;
  color: var(--text-2);
  font-size: var(--type-footnote);
  white-space: nowrap;
}
.page.proxies .group-now > .muted {
  flex: none;
  color: var(--text-3);
}
.page.proxies .group-now-name {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
/* Compact: .chain-box is the inline-size container so @container (max-width: 299px) folds exit-first. */
.page.proxies .group-now .chain-box {
  flex: 1 1 0;
  min-width: 0;
}
.page.proxies .group-now .chain-exit {
  color: var(--text-2);
  font-weight: 500;
}
/* Desktop: generous room for group name while keeping exit-first ChainPath and latency crisp. */
.shell:not(.compact) .page.proxies .group-title {
  flex-direction: row;
  align-items: center;
  gap: 14px;
}
.shell:not(.compact) .page.proxies .group-name {
  flex: 0 1 auto;
  max-width: 52%;
  overflow: hidden;
}
/* Desktop: .group-now owns inline-size containment so the 最近常用 cue sits beside the node name. */
.shell:not(.compact) .page.proxies .group-now {
  flex: 1 1 auto;
  justify-content: flex-end;
  container-type: inline-size;
}
.shell:not(.compact) .page.proxies .group-now .chain-box {
  display: inline-flex;
  flex: 0 1 auto;
  min-width: 0;
  max-width: 100%;
  container-type: normal;
}
.page.proxies .group-delay,
.page.proxies .node .delay {
  position: relative;
  display: inline-flex;
  flex: none;
  align-items: center;
  justify-content: center;
  min-width: 50px;
  height: 23px;
  padding: 0 6px;
  border: 0;
  border-radius: var(--radius-control);
  background: transparent;
  color: var(--text-3);
  font-family: var(--font);
  font-size: max(var(--font-min), 11.5px);
  font-weight: 650;
  font-variant-numeric: tabular-nums;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.page.proxies .group-delay {
  min-width: 0;
  height: 22px;
  padding: 0;
  font-size: max(var(--font-min), 11px);
}
.page.proxies :is(.group-delay, .node .delay).good {
  color: var(--good-ink);
}
.page.proxies :is(.group-delay, .node .delay).fair {
  color: var(--fair-ink);
}
.page.proxies :is(.group-delay, .node .delay):is(.poor, .fail) {
  color: var(--poor-ink);
}
.page.proxies .node .delay.untested {
  min-width: 30px;
  width: 30px;
  padding: 0;
}
.page.proxies .node button.delay:hover:not(:disabled) {
  background: var(--hover);
}
.page.proxies .node .delay.untested:hover:not(:disabled),
.page.proxies .node .delay.untested:focus-visible {
  background: var(--hover);
  color: var(--accent-ink);
}
.page.proxies .node .delay:disabled {
  cursor: default;
}
.page.proxies .node .delay.untested:disabled {
  opacity: 0.4;
}
/* Keep controls in the same place while hovering, tabbing or testing. */
@media (hover: hover) {
  .page.proxies .node .node-fav:not(.active),
  .page.proxies .node .delay.untested:not(.busy) {
    opacity: 0;
    transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
  }
  .page.proxies .node:is(:hover, :focus-within) .node-fav:not(.active),
  .page.proxies .node:is(:hover, :focus-within) .delay.untested:not(.busy) {
    opacity: 1;
  }
  .page.proxies .node:is(:hover, :focus-within) .delay.untested:not(.busy):disabled {
    opacity: 0.4;
  }
}

.page.proxies .group-pin,
.page.proxies .group-test,
.page.proxies .group-chevron {
  position: relative;
  display: inline-grid;
  flex: none;
  place-items: center;
  width: var(--icon-btn);
  height: var(--icon-btn);
  border-radius: var(--radius-control);
  color: var(--text-3);
}
.page.proxies .group-test:not(:disabled) {
  color: var(--accent-ink);
}
.page.proxies .group-pin {
  color: var(--text-3);
  opacity: 0.45;
  transition: opacity var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease);
}
.page.proxies .group-pin:hover,
.page.proxies .group-pin:focus-visible {
  opacity: 1;
  color: var(--text-2);
}
.page.proxies .group-pin.active {
  opacity: 1;
  color: var(--accent-ink);
}
@media (hover: hover) {
  .page.proxies .group-pin:not(.active) {
    opacity: 0;
  }
  .page.proxies .group-head:hover .group-pin:not(.active),
  .page.proxies .group-pin:focus-visible {
    opacity: 1;
  }
}
.page.proxies .group-chevron {
  width: 26px;
  cursor: pointer;
}
.page.proxies .group-head .chevron {
  color: var(--text-3);
  transition: transform var(--dur-base) var(--ease);
}
.page.proxies .group.open .group-head .chevron {
  transform: rotate(180deg);
}
/* Leave the full first line to the route when translated actions need more space. */
@container main (max-width: 899px) {
  .page.proxies .group-head:has(.group-pill-actions > :not(:only-child)) {
    display: flex;
    flex-wrap: wrap;
    row-gap: 2px;
  }
  .page.proxies .group-head:has(.group-pill-actions > :not(:only-child)) .group-pill-actions {
    flex: 1 1 100%;
    order: 3;
    justify-content: flex-end;
    flex-wrap: wrap;
  }
}
.page.proxies .group-pill-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex: none;
}
.page.proxies .group-fastest,
.page.proxies .group-unfix,
.page.proxies .group-retest-failed {
  position: relative;
  flex: none;
  gap: 4px;
  padding-inline: 8px;
  color: var(--accent-ink);
  font-size: var(--type-secondary);
  font-weight: 540;
}
.page.proxies .group-retest-failed {
  color: var(--fair-ink);
}
.compact .page.proxies .node-more {
  width: 28px;
  height: 28px;
  min-width: 28px;
  min-height: 28px;
  color: var(--text-3);
}
.compact .page.proxies .node-more::after {
  content: '';
  position: absolute;
  inset: -8px -2px;
}
.mobile-node-sheet {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.mobile-node-action {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  min-height: 44px;
  padding: 8px 12px;
  border: 0;
  border-radius: var(--radius-control);
  background: transparent;
  color: var(--text);
  font-size: 14px;
  text-align: left;
  cursor: pointer;
}
.mobile-node-action:hover:not(:disabled) {
  background: var(--hover);
}
.mobile-node-action:disabled {
  opacity: 0.5;
  cursor: default;
}
.compact .page.proxies .group-head {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 2px;
  padding: 4px 0;
}
.compact .page.proxies .group-toggle {
  flex: 1 1 0;
  width: auto;
  min-width: 0;
  gap: 10px;
  min-height: 54px;
  padding: 6px 4px;
}
.compact .page.proxies .group-head:has(.group-pill-actions) .group-toggle {
  min-height: 52px;
  padding-bottom: 4px;
}
.compact .page.proxies .group-title {
  gap: 2px;
}
.compact .page.proxies .group-name {
  min-height: 22px;
}
.compact .page.proxies .group-name:has(.fixed-tag) .group-health {
  display: none;
}
.compact .page.proxies .group-now {
  min-height: 22px;
  gap: 6px;
}
.compact .page.proxies .group-head-controls {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex: none;
}
.compact .page.proxies .group-pin,
.compact .page.proxies .group-test,
.compact .page.proxies .group-more,
.compact .page.proxies .group-chevron {
  position: relative;
  height: 32px;
  min-height: 32px;
}
.compact .page.proxies .group-chevron {
  width: 24px;
}
.compact .page.proxies .group-pin,
.compact .page.proxies .group-test,
.compact .page.proxies .group-more {
  width: 32px;
  min-width: 32px;
}
.compact .page.proxies .group-pin::after,
.compact .page.proxies .group-test::after {
  content: '';
  position: absolute;
  inset: -6px -2px -1px -2px;
}
.compact .page.proxies .group-pill-actions {
  flex: 1 1 100%;
  order: 3;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
  margin: 0 4px 2px 34px;
}
.compact .page.proxies .group-pill-actions :is(.group-retest-failed, .group-fastest, .group-unfix) {
  position: relative;
  min-height: 36px;
  padding-inline: 6px;
  font-size: var(--type-footnote);
  max-width: 100%;
  white-space: nowrap;
}
.compact .page.proxies .group-pill-actions :is(.group-retest-failed, .group-fastest, .group-unfix)::after {
  content: '';
  position: absolute;
  inset: -4px -2px;
}

/* ───────────── Nodes (strictly synced with ProxyNodeGrid NODE_ROW height) ───────────── */
.page.proxies .nodes {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(100%, var(--node-min)), 1fr));
  padding: 10px 0 4px;
  background: transparent;
}
/* Desktop adaptive 2 / 3 / 4 column grid aligned with .main content breakpoints (R3):
   <860px: 2 cols; 860-1199px: 3 cols (1280px expanded sidebar); >=1200px: 4 cols (1440px+ or 1280px collapsed). */
.shell:not(.compact) .page.proxies .nodes:not(.list) {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}
@container main (min-width: 860px) {
  .shell:not(.compact) .page.proxies .nodes:not(.list) {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}
@container main (min-width: 1200px) {
  .shell:not(.compact) .page.proxies .nodes:not(.list) {
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 268px), 1fr));
  }
}
.page.proxies .nodes.list,
.compact .page.proxies .nodes:not(.dense) {
  grid-template-columns: minmax(0, 1fr);
  padding: 0 0 4px;
}
.compact .page.proxies .nodes.dense {
  grid-template-columns: repeat(2, minmax(0, 1fr));
  padding: 8px 0;
}
.page.proxies .node-grid-header {
  padding-top: 2px;
}
.page.proxies .nodes.list > .node-grid-header,
.compact .page.proxies .nodes:not(.dense) > .node-grid-header {
  padding: 10px 4px 6px;
}

.page.proxies .node {
  position: relative;
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  padding: 0 var(--space-4);
  border: 1px solid var(--card-border);
  border-radius: var(--radius-control);
  background: var(--surface);
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease);
}
.page.proxies .node.locked {
  cursor: default;
}
@media (hover: hover) {
  .page.proxies .node:hover:not(.selected):not(.batch-selected):not(.locked) {
    --node-tint: var(--hover);
    background: var(--node-tint);
  }
}
.page.proxies .node.selected {
  --node-tint: var(--accent-tint);
  border-color: var(--accent-border);
  background: var(--node-tint);
}
.page.proxies .node.batch-selected {
  --node-tint: var(--accent-soft);
  border-color: var(--accent);
  background: var(--node-tint);
}
.page.proxies .node.located {
  animation: proxy-locate 1.6s var(--ease) both;
}
.page.proxies .node.failed-node:not(.selected) .node-name {
  color: var(--text-3);
}
.page.proxies .node.switching {
  background: var(--accent-soft);
}
.page.proxies .node.auto-hidden-node {
  opacity: 0.6;
}

/* List rows (phones, desktop 列表): flush rows with an inset hairline. */
.page.proxies .nodes.list .node,
.compact .page.proxies .nodes:not(.dense) .node {
  padding: 0 12px 0 16px;
  border: 0;
  border-radius: 0;
}
.page.proxies .nodes.list .node + .node,
.compact .page.proxies .nodes:not(.dense) .node + .node {
  box-shadow: inset 0 1px var(--separator);
}
.compact .page.proxies .nodes:not(.dense) .node:active:not(.locked) {
  background: var(--hover);
}

.page.proxies .node-select {
  display: flex;
  flex: 1;
  flex-direction: column;
  align-items: flex-start;
  justify-content: center;
  gap: 2px;
  align-self: stretch;
  min-width: 0;
  padding: 0;
  border: 0;
  background: transparent;
  color: inherit;
  text-align: left;
}
.page.proxies .node.locked .node-select {
  cursor: default;
}
.page.proxies .nodes.list .node-select {
  flex-direction: row;
  align-items: center;
  justify-content: flex-start;
  gap: 16px;
}
/* The head gives way first, so a name that does not fit loses its middle and keeps its number. */
.page.proxies .node-name {
  display: flex;
  align-items: baseline;
  max-width: 100%;
  overflow: hidden;
  color: var(--text);
  font-size: var(--type-body);
  font-weight: 540;
  line-height: 1.3;
  white-space: nowrap;
}
.page.proxies .node-name::before,
.page.proxies .node-name::after {
  content: none;
}
.page.proxies .node-name-tail {
  flex: none;
  max-width: 75%;
}
.compact .page.proxies .nodes:not(.dense) .node-name {
  font-size: var(--type-body);
  font-weight: 460;
}
.page.proxies .nodes.list .node-name {
  flex: 1 1 0;
  min-width: 0;
}
.page.proxies .node.selected .node-name {
  color: var(--accent-ink);
  font-weight: 640;
}
.page.proxies .node-check {
  display: inline-block;
  flex: none;
  margin-right: 5px;
  color: var(--accent);
  vertical-align: -2px;
}
.page.proxies .node-recent {
  margin-right: 6px;
  font-size: var(--type-caption);
}
.page.proxies .node-rank {
  margin-right: 6px;
  color: var(--text-3);
  font-size: max(var(--font-min), 10.5px);
  font-weight: 600;
}
.page.proxies .node.selected .node-rank {
  color: var(--accent-ink);
}
.page.proxies .node.failed-node .node-rank {
  color: var(--poor-ink);
}
.page.proxies .node-meta {
  display: flex;
  align-items: center;
  max-width: 100%;
  min-width: 0;
  overflow: hidden;
  color: var(--text-3);
  font-size: var(--type-caption);
  line-height: 1.3;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.page.proxies .nodes.list .node-meta {
  flex: 0 1 auto;
  max-width: 30%;
  text-align: right;
}
.page.proxies .node-meta .node-type {
  color: inherit;
  font-size: inherit;
  font-weight: inherit;
}
.page.proxies .node-via-target {
  display: flex;
  max-width: 100%;
  margin-left: 0;
  color: var(--text-2);
}

/* Row accessories: favourite star, insecure mark, nested-group link, switching state. */
.page.proxies .node-fav,
.page.proxies .node-insecure,
.page.proxies .node-open-auto {
  position: relative;
  flex: none;
  width: 26px;
  height: 26px;
  border-radius: 7px;
  color: var(--text-3);
}
.page.proxies .node-fav {
  transition: color var(--dur-fast) var(--ease), opacity var(--dur-fast) var(--ease);
}
.page.proxies .node-fav:hover,
.page.proxies .node-fav.active {
  color: var(--fair-ink);
}
.page.proxies .node-insecure {
  width: 24px;
  height: 24px;
  color: var(--fair-ink);
}
@media (hover: none) {
  .page.proxies .node-fav {
    opacity: 0.42;
  }
  .page.proxies .node-fav.active {
    opacity: 1;
  }
}
/* Compact mobile touch targets: comfortable >=44px effective tap hit areas without breaking row height. */
.compact .page.proxies .node-fav {
  width: 32px;
  height: 32px;
  min-width: 32px;
  min-height: 32px;
}
.compact .page.proxies .node-fav::after {
  content: '';
  position: absolute;
  inset: -6px -4px;
}
.compact .page.proxies .node-insecure {
  width: 28px;
  height: 28px;
  min-width: 28px;
  min-height: 28px;
}
.compact .page.proxies .node-insecure::after {
  content: '';
  position: absolute;
  inset: -8px -4px;
}
.compact .page.proxies .node-open-auto {
  width: 32px;
  height: 32px;
  min-width: 32px;
  min-height: 32px;
}
.compact .page.proxies .node-open-auto::after {
  content: '';
  position: absolute;
  inset: -6px -4px;
}
.compact .page.proxies .node .delay {
  min-height: 28px;
}
.compact .page.proxies .node .delay::after {
  content: '';
  position: absolute;
  inset: -8px -2px;
}
.page.proxies .node-switching-state {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  color: var(--text-2);
  font-size: max(var(--font-min), 11px);
  font-weight: 600;
}

/* Give the single-line title the full card width. The provider, protocol and
   controls share a second line so latency changes cannot shift the name. */
.page.proxies .nodes.stacked .node {
  --node-tools: 24px;
  align-items: flex-end;
  border-radius: var(--radius-control);
  padding-bottom: 10px;
}
.page.proxies .nodes.stacked .node-select {
  justify-content: flex-end;
  border-radius: inherit;
}
.page.proxies .nodes.stacked .node-select::before {
  content: '';
  position: absolute;
  inset: 0;
  border-radius: inherit;
}
.page.proxies .nodes.stacked .node-meta {
  position: relative;
  line-height: var(--node-tools);
}
.page.proxies .nodes.stacked .node-name {
  position: absolute;
  inset-inline: var(--space-4);
  top: 32%;
  transform: translateY(-50%);
  align-items: center;
  font-size: max(14px, var(--type-body));
  font-weight: 500;
}
.page.proxies .nodes.stacked .node.selected .node-name {
  font-weight: 610;
}
.page.proxies .nodes.stacked .node-check {
  order: 1;
  margin: 0 0 0 auto;
  box-sizing: content-box;
  padding-left: 6px;
}
.page.proxies .nodes.stacked .node-name-tail {
  max-width: 64%;
}
.page.proxies .nodes.stacked .node > :is(.node-fav, .delay, .node-insecure, .node-open-auto, .node-switching-state, .node-more) {
  height: var(--node-tools);
}
.page.proxies .nodes.stacked .delay:not(.untested) {
  padding-inline: 4px 0;
  min-width: 0;
  font-size: 12px;
  font-weight: 570;
}
.compact .page.proxies .nodes.stacked .node {
  --node-tools: 28px;
  padding-bottom: var(--space-2);
  border-radius: 0;
}
.compact .page.proxies .nodes.stacked .node-more::after {
  inset-inline: -4px -12px;
}
/* A measured delay replaces the caption in a two-column phone tile.
   Keep the primary target full-size even when all controls are present. */
.compact .page.proxies .nodes.dense .node {
  justify-content: flex-end;
  gap: 0;
  padding: 0 0 7px;
  border-radius: var(--radius-control);
}
.compact .page.proxies .nodes.dense .node-select {
  position: absolute;
  inset: 0;
  padding: 0 44px 7px 9px;
}
.compact .page.proxies .nodes.dense .node:has(.node-fav, .node-insecure) .node-select {
  padding-right: 88px;
}
.compact .page.proxies .nodes.dense .node-name {
  inset-inline: 9px;
  top: 25%;
  font-size: var(--type-secondary);
}
.compact .page.proxies .nodes.dense .node-name-tail {
  max-width: 48%;
}
.compact .page.proxies .nodes.dense .node-check {
  padding-left: 3px;
}
.compact .page.proxies .nodes.dense .node .delay {
  order: -1;
  z-index: 1;
  margin-right: auto;
  padding: 0 8px;
  font-size: var(--type-caption);
  white-space: nowrap;
}
.compact .page.proxies .nodes.dense .node:has(.node-fav, .node-insecure) .delay {
  padding-inline: 3px;
}
.compact .page.proxies .nodes.dense .node > :is(.delay, .node-more) {
  min-width: 44px;
}
.compact .page.proxies .nodes.dense .node > :is(.node-fav, .node-insecure) {
  flex: 0 1 44px;
  min-width: 26px;
  min-height: 28px;
  background: transparent;
}
.compact .page.proxies .nodes.dense .node > :is(.delay, .node-fav, .node-more, .node-insecure)::after {
  inset: -9px 0 -7px;
}
.compact .page.proxies .nodes.dense .node-switching-state {
  margin-inline: 9px;
}
.page.proxies .nodes.stacked .node-select:focus-visible::before {
  outline: 2px solid var(--accent-ring);
  outline-offset: -2px;
}
.page.proxies .nodes.stacked .node-select:focus-visible {
  outline: none;
}

/* ───────────── Group extras: strategy hint, quota, hidden-failed note ───────────── */
.page.proxies .group-strategy {
  grid-column: 1 / -1;
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  color: var(--text-3);
  font-size: var(--type-caption);
}
.page.proxies .group-strategy .icon {
  flex: none;
}
.page.proxies .group-quota {
  grid-column: 1 / -1;
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin: 0;
  padding: 4px 0;
  color: var(--text-3);
  font-size: var(--type-caption);
}
.page.proxies .group-quota-usage {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
.page.proxies .group-quota-usage .usage-bar {
  flex: 1 1 auto;
  min-width: 48px;
  height: 6px;
}
.page.proxies .group-quota-figure {
  flex: none;
  color: var(--text-2);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
.page.proxies .group-quota-pct {
  flex: none;
  min-width: 3.2em;
  text-align: right;
  font-variant-numeric: tabular-nums;
}
.page.proxies .group-quota-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  min-width: 0;
}
.page.proxies .group-quota .group-info-item {
  max-width: 100%;
  padding: 0;
  overflow: hidden;
  color: var(--text-2);
  text-overflow: ellipsis;
  white-space: nowrap;
}
.page.proxies .group-empty-filter {
  grid-column: 1 / -1;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 16px;
}

@keyframes proxy-locate {
  0%,
  45% {
    box-shadow: inset 0 0 0 2px var(--accent);
    background: color-mix(in srgb, var(--accent) 14%, var(--surface));
  }
}

@media (prefers-reduced-motion: reduce) {
  .page.proxies .group.located,
  .page.proxies .node.located {
    animation: none;
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  :is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-chip,
  :is(.page.proxies, .proxy-filter-drawer.sheet) .proxy-quick-reset,
  .page.proxies .node,
  .page.proxies .node .node-fav,
  .page.proxies .node .delay,
  .page.proxies .group-pill,
  .page.proxies .test-progress-fill,
  .page.proxies .group-head .chevron {
    transition: none;
  }
}
</style>

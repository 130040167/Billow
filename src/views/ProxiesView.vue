<script setup lang="ts">import { locale, tr } from '../lib/i18n'

import { computed, defineAsyncComponent, defineComponent, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import ChainPath from '../components/ChainPath.vue'
import ContextMenu from '../components/ContextMenu.vue'
import EmptyState from '../components/EmptyState.vue'
import GroupMark from '../components/GroupMark.vue'
import HighlightText from '../components/HighlightText.vue'
import NodeNameParts from '../components/NodeNameParts.vue'
import { nodeNameLayout, splitNodeName, type NameParts } from '../lib/ui/nodeName'
import ProxyNodeGrid from '../components/ProxyNodeGrid.vue'
import Icon from '../components/Icon.vue'
import Menu, { type MenuInfo, type MenuItem } from '../components/Menu.vue'
import Modal from '../components/Modal.vue'
import PageHeader from '../components/PageHeader.vue'
import Segmented from '../components/Segmented.vue'
import Toggle from '../components/Toggle.vue'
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
import type { LatencySpread as LatencySpreadCounts } from '../lib/ui/visuals'
import { registerLayer } from '../lib/ui/focus'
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

/** Last group looked at. Earlier versions stored every expanded group under `proxy-open`. */
const GROUP_KEY = 'proxy-group'
const LEGACY_OPEN_KEY = 'proxy-open'
const GLOBAL_GROUP = 'GLOBAL'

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
const pageEl = ref<HTMLElement | null>(null)
/**
 * Sorting, layout, test method and filters live in one 显示 menu: a popover next to its
 * button on desktop, the shared bottom sheet on phones. It is a transient layer, so it
 * always starts closed.
 */
const displayOpen = ref(false)
const displayAnchorEl = ref<HTMLElement | null>(null)
const displayTriggerEl = ref<HTMLButtonElement | null>(null)
const displayPanelEl = ref<HTMLElement | null>(null)
/** Stands in for a Modal where the content sits in the page itself. */
const InlineFrame = defineComponent({
  name: 'InlineFrame',
  inheritAttrs: false,
  setup(_, { slots }) {
    return () => slots.default?.()
  },
})
/** Whether the desktop menu lists the filters right away; the last choice is remembered. */
const filtersOpen = ref<boolean>(readPref<unknown>('proxy-filters-open', false) === true)
watch(filtersOpen, (value) => writePref('proxy-filters-open', value))
const filtersShown = ref(false)

function toggleDisplay() {
  if (displayOpen.value) {
    closeDisplay()
    return
  }
  // Whatever currently hides nodes must be visible as soon as the menu opens.
  filtersShown.value = filtersOpen.value || activeFilters.value.length > 0 || autoHiddenCount.value > 0
  displayOpen.value = true
}

function toggleFilters() {
  filtersShown.value = !filtersShown.value
  filtersOpen.value = filtersShown.value
}

function closeDisplay(restoreFocus = false) {
  if (!displayOpen.value) return
  displayOpen.value = false
  if (restoreFocus && !props.compact) displayTriggerEl.value?.focus({ preventScroll: true })
}

/** Escape closes the popover; the phone sheet closes through Modal's own trap. */
function onDisplayEscape(event: KeyboardEvent) {
  if (props.compact || !displayOpen.value) return
  event.stopPropagation()
  event.preventDefault()
  closeDisplay(true)
}

function onDisplayFocusOut(event: FocusEvent) {
  const next = event.relatedTarget
  if (props.compact || !(next instanceof Node) || displayAnchorEl.value?.contains(next)) return
  closeDisplay()
}

watch(displayPanelEl, (panel, _, cleanup) => {
  if (!panel || props.compact) return
  const onOutside = (event: MouseEvent) => {
    if (event.target instanceof Node && !displayAnchorEl.value?.contains(event.target)) closeDisplay()
  }
  document.addEventListener('mousedown', onOutside)
  const releaseLayer = registerLayer(() => closeDisplay(true))
  cleanup(() => {
    document.removeEventListener('mousedown', onOutside)
    releaseLayer()
  })
  const below = window.innerHeight - (displayTriggerEl.value?.getBoundingClientRect().bottom ?? 0) - 24
  panel.style.maxHeight = `${Math.max(200, Math.floor(below))}px`
  panel.focus({ preventScroll: true })
}, { flush: 'post' })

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
const viewOptions = computed<{ id: NodeView; label: string }[]>(() =>
  props.compact
    ? [{ id: 'card', label: tr('单列') }, { id: 'dense', label: tr('双列') }]
    : [{ id: 'card', label: tr('卡片') }, { id: 'list', label: tr('列表') }],
)
const viewChoice = computed<NodeView>(() => (props.compact ? (dense.value ? 'dense' : 'card') : desktopView.value))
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
const catalogByName = computed(() => store.nodeIndex.value.byName)

/** An entry that is itself a group: 自动选择, 故障转移, or another list to choose from. */
function entryGroup(node: NodeItem): NodeGroup | null {
  return catalogByName.value.get(node.name) ?? null
}

/** Where a group currently leads, ending at the server that carries the traffic. */
function groupHops(group: NodeGroup): string[] {
  const chain = store.nodeIndex.value.resolve(group.name)
  return chain.length ? chain : group.now ? [group.now] : []
}

/** The server such an entry currently resolves to, following nested groups (R14). */
function viaOf(node: NodeItem): string {
  if (isSmartGroup(entryGroup(node))) return ''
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

/** Open the group behind an entry, also while automatic groups are left out of the list. */
function openAuto(name: string) {
  const group = catalogByName.value.get(name)
  if (!group) return
  dropGroupLink()
  showGroup(name)
}

const hiddenAutoCount = computed(() => modeListed.value.filter((group) => autoHidden(group)).length)
/** The groups to choose from, in config order. */
const groupList = computed(() => modeListed.value.filter((group) => !autoHidden(group)))

/** Names to try in order: the last group looked at, then what older versions left expanded, newest first. */
const remembered = ref<string[]>([
  ...[readPref<unknown>(GROUP_KEY, null)],
  ...[readPref<unknown>(LEGACY_OPEN_KEY, [])].flat().reverse(),
].filter((name): name is string => typeof name === 'string'))
/** Global mode starts from its own group on every visit and leaves the remembered one alone. */
const globalChoice = ref(GLOBAL_GROUP)

/** The group whose nodes are shown. */
const currentGroup = computed<NodeGroup | null>(() => {
  const list = groupList.value
  const names = mode.value === 'global' ? [globalChoice.value] : remembered.value
  for (const name of names) {
    const group = list.find((item) => item.name === name)
    if (group) return group
  }
  const manual = list.filter((group) => group.kind === 'manual')
  return manual.find((group) => Boolean(group.now)) ?? manual[0] ?? list[0] ?? null
})

function setCurrentGroup(group: NodeGroup) {
  if (mode.value === 'global') {
    globalChoice.value = group.name
    return
  }
  remembered.value = [group.name, ...remembered.value.filter((name) => name !== group.name)]
  // An automatic group opened through a link is a detour, not where the next visit starts.
  if (group.kind !== 'auto' || showAutoGroups.value || !hasManualGroups.value) writePref(GROUP_KEY, group.name)
}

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

/** Text in the search field looks through every group; filters only thin out what is shown. */
const searching = computed(() => Boolean(needle.value))
const hidingInsecure = computed(() => insecureMarks.value && hideInsecure.value && insecureNodeCount.value > 0)
const activeQuickFilter = computed(() =>
  activeTag.value ? (quickFilters.value.find((chip) => chip.id === activeTag.value) ?? null) : null,
)
const activeRegionFilter = computed(() =>
  activeRegion.value ? (regionFilters.value.find((region) => region.id === activeRegion.value) ?? null) : null,
)
const activeFilters = computed<string[]>(() => {
  const labels: string[] = []
  if (activeRegionFilter.value) labels.push(nodeRegionLabel(activeRegionFilter.value.id))
  if (activeQuickFilter.value) labels.push(activeQuickFilter.value.label)
  if (favoritesOnly.value && favoriteCount.value > 0) labels.push(tr('仅看收藏'))
  if (hideFailed.value && failedNodeCount.value > 0) labels.push(tr('隐藏超时'))
  if (hidingInsecure.value) labels.push(tr('隐藏不安全节点'))
  return labels
})
const hasFilterOptions = computed(() =>
  quickFilters.value.length > 0 || regionFilters.value.length > 0 || favoriteCount.value > 0 ||
  failedNodeCount.value > 0 || insecureNodeCount.value > 0 || autoHiddenCount.value > 0,
)
const displayTitle = computed(() => {
  if (activeFilters.value.length) return tr('显示选项，已筛选：{0}', { 0: activeFilters.value.join('、') })
  if (autoHiddenCount.value > 0 && !showAutoHidden.value) return tr('显示选项，已自动隐藏 {0} 个节点', { 0: autoHiddenCount.value })
  return tr('显示选项')
})

function clearFilters() {
  activeTag.value = null
  activeRegion.value = null
  favoritesOnly.value = false
  hideFailed.value = false
  hideInsecure.value = false
}

/** Both clear buttons disappear with the filters they clear, so the focus moves on instead of dropping to the page. */
function clearFiltersFrom(target: 'panel' | 'trigger') {
  clearFilters()
  const next = target === 'panel' ? displayPanelEl.value : displayTriggerEl.value
  next?.focus({ preventScroll: true })
}

function resetFilters() {
  query.value = ''
  clearFilters()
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
  if (entryGroup(node)) return dense.value && viaOf(node) ? `${node.name} → ${viaOf(node)}` : node.name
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

/** A group reduced to what the search and the filters leave. */
function viewOf(group: NodeGroup): ViewGroup {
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
}

const views = computed<ViewGroup[]>(() =>
  searching.value ? groupList.value.map(viewOf) : currentGroup.value ? [viewOf(currentGroup.value)] : [],
)
/** What the node area shows: the current group, or every group with a match. */
const sections = computed(() =>
  searching.value
    ? views.value.filter((group) => group.nodes.length > 0 || (!activeFilters.value.length && matchesTokens(group.name, queryTokens.value)))
    : views.value,
)
const groupLabels = computed(() => {
  const names = groupList.value.map((group) => group.name)
  const { tail } = nodeNameLayout(names)
  return new Map(names.map((name) => [name, splitNodeName(name, tail(name, 6, 'card'))]))
})
const hiddenFailedByFilterCount = computed(() => views.value.reduce((total, group) => total + (group.hiddenFailedCount ?? 0), 0))
/** Why the node area is empty; a group without any nodes explains itself. */
const emptyReason = computed<'failed' | 'filtered' | null>(() => {
  if (searching.value ? sections.value.length > 0 : !currentGroup.value?.nodes.length || views.value[0]!.nodes.length > 0) return null
  if (hiddenFailedByFilterCount.value > 0) return 'failed'
  // A group of nothing but quota lines has no nodes to filter.
  return searching.value || activeFilters.value.length || autoHiddenCount.value > 0 ? 'filtered' : null
})

const matchCount = computed(() => (searching.value ? sections.value.reduce((total, group) => total + group.nodes.length, 0) : 0))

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

/** A bandwidth test costs real traffic, so 选当前组 / 选搜索结果 only ever adds nodes the page is showing. */
const batchCandidates = computed(() => new Set(batchSelectMode.value ? sections.value.flatMap(probeTargets) : []))
const batchEmptyReason = computed(() => {
  if (batchCandidates.value.size) return ''
  if (searching.value) return tr('搜索结果中没有可测速的节点')
  return currentGroup.value && probeTargets(currentGroup.value).length
    ? tr('当前筛选下没有可测速的节点')
    : tr('这个组没有可测速的节点')
})
/** Picks survive a change of group, search or filter; the bar says how many are out of sight. */
const batchStatus = computed(() => {
  const away = [...batchSelected.value].filter((name) => !batchCandidates.value.has(name)).length
  return away
    ? tr('点选节点加入批量带宽测速队列 · 已选 {0} 个，其中 {1} 个不在当前列表', { 0: batchSelected.value.size, 1: away })
    : tr('点选节点加入批量带宽测速队列 · 已选 {0} 个', { 0: batchSelected.value.size })
})

function selectShownForBatch() {
  batchSelected.value = new Set([...batchSelected.value, ...batchCandidates.value])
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
/** The per-group address is optional: folded unless one is set or a group menu asked for it. */
const testConfigGroupOpen = ref(false)

const testConfigSummary = computed(() => {
  const settings = snap.value.settings
  const modeVal = settings?.test_mode ?? 'http'
  if (modeVal === 'tcping') return 'TCPing'
  const label = modeVal === 'http_fallback_tcping' ? 'HTTP / TCPing' : 'HTTP'
  const rawUrl = (settings?.test_url || '').trim() || TEST_URL_PRESETS[0].url
  try {
    return `${label} · ${new URL(rawUrl).hostname.replace(/^www\./, '')}`
  } catch {
    return `${label} · ${rawUrl.slice(0, 22)}`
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
  const targetGroup = groupName ?? currentGroup.value?.name ?? ''
  testConfigGroup.value = targetGroup
  testConfigGroupUrl.value = targetGroup ? (testConfigGroupUrls.value[targetGroup] ?? '') : ''
  testConfigGroupOpen.value = Boolean(groupName) || Object.keys(testConfigGroupUrls.value).length > 0
  testConfigOpen.value = true
}

/** The menu hands over to the dialog, so closing the dialog returns to the menu button. */
async function openTestConfigFromDisplay() {
  closeDisplay(true)
  await nextTick()
  openTestConfigModal()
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

/** Room a name takes on one line, in half-width characters. */
function nameUnits(name: string): number {
  let units = 0
  for (const char of name) {
    const code = char.codePointAt(0)!
    units += code < 0x300 ? 1 : code >= 0x1f1e6 && code <= 0x1f1ff ? 1.5 : 2
  }
  return units
}
/** Names up to this wide fit beside the latency; one longer name gives every node in the group its own title line. */
const NAME_UNITS = { desktop: 16, phone: 26 }

/** Latency summary of a group as shown. Scans its nodes, so it stays out of the render path of long lists. */
function readStats(group: NodeGroup) {
  const results = store.testResults.value
  const times = store.testTimes.value
  const proxies = distinctProxies.value
  const room = props.compact ? NAME_UNITS.phone : NAME_UNITS.desktop
  let latest = 0
  let longNames = false
  let failed = 0
  let ok = 0
  let best: { node: NodeItem; delay: number } | null = null
  const spread: LatencySpreadCounts = { good: 0, fair: 0, poor: 0, failed: 0, untested: 0 }
  for (const node of group.nodes) {
    if (!longNames && nameUnits(node.name) > room) longNames = true
    const at = times[node.name]
    if (at && at > latest) latest = at
    if (!proxies.has(node.name)) continue
    const live = results[node.name]
    if (live ? live.failed : node.failed) {
      failed++
      spread.failed++
      continue
    }
    const delay = live ? live.delay : node.delay_ms
    if (delay == null) {
      spread.untested++
      continue
    }
    ok++
    const tone = delayTone(delay, false)
    if (tone === 'good' || tone === 'fair') spread[tone]++
    else spread.poor++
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
  return {
    latest: latest || null, retry, longNames, spread,
    health: ok + failed > 0 ? { ok, tested: ok + failed } : null,
    best: best?.node.selected ? null : best,
  }
}
const groupStats = computed(() => new Map(sections.value.map((group) => [group.name, readStats(group)])))
/** Menus also open on groups that are only in the list. */
function statsOf(group: NodeGroup) {
  return groupStats.value.get(group.name) ?? readStats(group)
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

/** Where an entry that is a group leads, or why that is not known yet. */
function viaText(node: NodeItem): string {
  if (isSmartGroup(entryGroup(node))) return tr('按站点选择出口')
  const via = viaOf(node)
  if (via) return `→ ${via}`
  if (entryGroup(node)?.kind === 'manual') return tr('未选择')
  return kernelRunning.value ? tr('→ 等待测速') : tr('→ 连接后显示')
}

/** The name is laid out in two pieces; this keeps it whole for assistive technology. */
function nodeLabel(group: NodeGroup, node: NodeItem): string {
  const entry = entryGroup(node)
  return [
    isSmartGroup(group) && node.selected ? tr('最近常用') : '',
    store.isFavoriteNode(group.name, node.name) ? tr('已收藏') : '',
    groupStrategy(group.group_type)?.ordered ? tr('优先级 {0}', { 0: rankOf(group, node) }) : '',
    node.name,
    entry ? [autoTypeLabel(entry), viaText(node)].filter(Boolean).join(' ') : metaTitle(node),
  ].filter(Boolean).join(', ')
}

function copyNodeName(node: NodeItem) {
  void store.copyText(node.name, tr('已复制节点名称：{0}', { 0: node.name }))
}

const ctxMenu = ref<{ x: number; y: number; items: MenuItem[]; info?: MenuInfo[]; group: NodeGroup; node: NodeItem | null } | null>(null)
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
  if (!touchInteractions.value) return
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
function probeMenuItem(reason = kernelRunning.value ? undefined : tr('未连接')): MenuItem {
  return {
    id: 'probe',
    label: tr('检测服务可用性'),
    icon: 'globe',
    disabled: Boolean(reason),
    reason,
    testId: 'probe-service',
  }
}

/** Group type, health and last test: facts that do not need a place in the header. */
function groupMenuInfo(group: NodeGroup): MenuInfo[] {
  const { health, latest, spread } = statsOf(group)
  const text = [
    autoTypeLabel(group),
    health ? tr('可用 {0}/{1}', { 0: health.ok, 1: health.tested }) : '',
    latest ? `${tr('测速')} ${formatRelative(latest)}` : '',
  ].filter(Boolean).join(' · ')
  const counts = ([['快', spread.good], ['中等', spread.fair], ['慢', spread.poor], ['超时', spread.failed], ['未测', spread.untested]] as const)
    .filter(([, count]) => count > 0)
    .map(([label, count]) => `${tr(label)} ${count}`)
    .join(' · ')
  return [
    ...(text ? [{ id: 'status', text }] : []),
    ...(health ? [{ id: 'spread', text: counts }] : []),
  ]
}

/**
 * `group` is the group as shown: bandwidth, service checks and 选最快 leave out what search and
 * filters hide. Latency tests go by the group's name and cover all of it.
 */
function groupMenuItems(group: NodeGroup): MenuItem[] {
  const original = catalogByName.value.get(group.name) ?? group
  const targets = probeTargets(group)
  const allTargets = probeTargets(original)
  const stats = statsOf(group)
  const failed = stats.retry
  const selecting = Boolean(store.busy[`select:${group.name}`])
  const offline = kernelRunning.value ? undefined : tr('未连接')
  const items: MenuItem[] = [{
    id: 'test',
    label: tr('测试该组延迟'),
    icon: 'zap',
    disabled: !canTest.value || store.testing.value,
    reason: !canTest.value ? tr('未连接') : store.testing.value ? tr('测速中') : undefined,
    testId: `group-menu-test-${group.name}`,
  }]
  if (failed > 0) {
    items.push({
      id: 'retest-failed',
      label: tr('重测失败'),
      icon: 'refresh',
      badge: failed,
      disabled: !canTest.value || store.testing.value,
      reason: !canTest.value ? tr('未连接') : store.testing.value ? tr('测速中') : undefined,
      testId: `retest-failed-group-${group.name}`,
    })
  }
  if (group.kind === 'manual' && canPickNode(group)) {
    const best = fastestCandidate(group)
    items.push({
      id: 'fastest',
      label: tr('选最快'),
      icon: 'check',
      badge: best ? delayText(best.delay, false) : undefined,
      disabled: !best || selecting,
      reason: offline ?? (selecting ? tr('切换中') : best ? undefined : stats.health?.ok ? tr('已是最快')
        : !targets.length && allTargets.length ? tr('没有显示的节点') : tr('尚未测速')),
      testId: `pick-fastest-${group.name}`,
    })
  }
  if (group.fixed) {
    items.push({
      id: 'unfix',
      label: tr('恢复自动'),
      icon: 'refresh',
      disabled: Boolean(offline) || selecting,
      reason: offline ?? (selecting ? tr('切换中') : undefined),
      testId: `unfix-group-${group.name}`,
    })
  }
  if (canPickNode(group) && !group.hidden) {
    items.push({
      id: 'pin',
      label: store.isHomeGroupPinned(group.name) ? tr('取消在首页置顶') : tr('在首页置顶'),
      icon: 'pin',
      divider: true,
      testId: `proxies-pin-group-${group.name}`,
    })
  }
  if (allTargets.length > 0) {
    const blocked = offline ?? (targets.length ? undefined : tr('没有显示的节点'))
    items.push({
      id: 'batch-bandwidth',
      label: tr('该组批量带宽测速'),
      icon: 'url-test',
      // How many of the group are left to test while the rest is hidden.
      badge: targets.length && targets.length < allTargets.length ? targets.length : undefined,
      disabled: Boolean(blocked),
      reason: blocked,
      groupLabel: probeOffNote.value,
      divider: true,
      testId: `group-batch-bandwidth-${group.name}`,
    })
    items.push(probeMenuItem(blocked))
  }
  items.push({
    id: 'group-test-url',
    label: snap.value.settings?.group_test_urls?.[group.name] ? tr('修改该组测速 URL') : tr('自定义该组测速 URL'),
    icon: 'link',
    testId: `group-test-url-${group.name}`,
  })
  return items
}

function openGroupContextMenu(event: MouseEvent, group: NodeGroup) {
  if (touchInteractions.value) return
  event.preventDefault()
  openGroupMenuAt(event.clientX, event.clientY, group)
}

function openGroupMenuAt(x: number, y: number, group: NodeGroup) {
  ctxMenu.value = { x, y, items: groupMenuItems(group), info: groupMenuInfo(group), group, node: null }
}

const openGroupMenuName = ref<string | null>(null)
function toggleGroupMoreMenu(name: string) {
  openGroupMenuName.value = openGroupMenuName.value === name ? null : name
}
function runGroupAction(group: NodeGroup, id: string) {
  if (id === 'test') void store.testGroup(group.name)
  else if (id === 'retest-failed') void store.retestFailedNodes(group.name)
  else if (id === 'fastest') void pickFastest(group)
  else if (id === 'unfix') void store.unfixGroup(group.name)
  else if (id === 'pin') store.toggleHomePinnedGroup(group.name)
  else if (id === 'probe') probeNodes(probeTargets(group), group.name)
  else if (id === 'batch-bandwidth') startGroupBatchBandwidth(group)
  else if (id === 'group-test-url') openTestConfigModal(group.name)
}
function onGroupMoreSelect(group: NodeGroup, item: MenuItem) {
  openGroupMenuName.value = null
  runGroupAction(group, item.id)
}

const isTouchDevice = computed(
  () =>
    store.isAndroid.value ||
    store.isIos.value ||
    (typeof window !== 'undefined' && window.matchMedia?.('(pointer: coarse)').matches === true),
)
const touchInteractions = computed(() => Boolean(props.compact) || isTouchDevice.value)

function openNodeContextMenu(event: MouseEvent, group: NodeGroup, node: NodeItem) {
  event.preventDefault()
  if (touchInteractions.value) return
  openNodeMenu(event.clientX, event.clientY, group, node)
}

/** Shift+F10 or the menu key opens the same actions from any control of the row; macOS sends no contextmenu event. */
function onNodeKeydown(event: KeyboardEvent, group: NodeGroup, node: NodeItem) {
  if (event.key !== 'ContextMenu' && !(event.key === 'F10' && event.shiftKey)) return
  event.preventDefault()
  if (touchInteractions.value) {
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
  const nested = entryGroup(node)
  if (nested && !nested.hidden) {
    items.push({
      id: 'open-auto',
      label: nested.kind === 'auto' ? tr('查看组策略与成员') : tr('打开这个代理组'),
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
  const node = target.node
  if (!node) {
    runGroupAction(target.group, item.id)
    return
  }
  if (item.id === 'pick') pick(target.group, node)
  else if (item.id === 'unfix') void store.unfixGroup(target.group.name)
  else if (item.id === 'test') void store.testNode(node.name)
  else if (item.id === 'favorite') toggleNodeFavorite(target.group.name, node.name)
  else if (item.id === 'copy') copyNodeName(node)
  else if (item.id === 'open-auto') openAuto(node.name)
  else if (item.id === 'detail') openNodeDetail(node)
  else if (item.id === 'bandwidth') startNodeBandwidth(node.name)
  else if (item.id === 'probe') probeNodes([node.name], node.name)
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
  return kernelRunning.value ? statsOf(group).best : null
}

async function pickFastest(group: NodeGroup) {
  const best = fastestCandidate(group)
  if (!best) return
  const res = await store.selectNode(group.name, best.node.name)
  if (res) {
    store.toast(tr('已切至最快节点：{0} ({1})', { 0: best.node.name, 1: delayText(best.delay, false) }), 'success')
  }
}

/** Progress of a running test, on the group being tested or, for a test of everything, on the one shown. */
function testProgressPct(name: string): number | null {
  const { tested, total } = store.testProgress.value
  const active = store.busy.testAll || store.busy.testFailed || store.activeTest.value?.group === name
  return active && total > 0 ? Math.min(100, Math.round((tested / total) * 100)) : null
}

function nodeTitle(group: NodeGroup): string | undefined {
  if (group.kind === 'manual') return undefined
  if (group.pinnable) return kernelRunning.value ? tr('点选后固定使用该节点，可随时恢复自动') : tr('内核没有运行，连接后才能固定节点')
  return tr('{0} 组由内核自动择优，不可手动切换', { 0: groupTypeLabel(group) })
}

/** Changing what is shown starts from its top. */
function resetScroll() {
  const main = pageEl.value?.closest('.main')
  if (main && main.scrollTop > 0) main.scrollTop = 0
}
watch(needle, resetScroll)

/** The located tint is a short cue, not a lasting state: it fades and the request is cleared. */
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

/** Once the user moves on from a linked group, a new link to the same group has to count as a change. */
function dropGroupLink() {
  if (store.focusGroup.value) store.focusGroup.value = null
}

const canLocateActive = computed(() => Boolean(currentGroup.value?.now))

/** Filters that could hide what the user asks to see; 隐藏超时 never hides the selected node. */
function showEverything() {
  query.value = ''
  activeTag.value = null
  activeRegion.value = null
  favoritesOnly.value = false
}

async function locateActiveNode() {
  const group = currentGroup.value
  if (!group?.now) return
  showEverything()
  await nextTick()
  await grids.get(group.name)?.reveal(group.now)
  const node = document.querySelector(`[data-group-card="${CSS.escape(group.name)}"] [data-node="${CSS.escape(group.now)}"]`)
  node?.scrollIntoView?.({ block: 'center', behavior: 'smooth' })
  locatedNodeKey.value = `${group.name}::${group.now}`
  if (locateNodeTimer) clearTimeout(locateNodeTimer)
  locateNodeTimer = setTimeout(() => {
    locateNodeTimer = null
    locatedNodeKey.value = null
  }, LOCATE_CUE_MS)
}

/** Links from other pages and from entries that are groups themselves: show the group with all its nodes. */
function showGroup(name: string): boolean {
  const group = listed.value.find((item) => item.name === name)
  if (!group) return false
  revealAuto(group)
  showEverything()
  setCurrentGroup(group)
  resetScroll()
  return true
}

/** Picking a group ends the search; the filters stay as they are. */
function chooseGroup(group: NodeGroup) {
  dropGroupLink()
  query.value = ''
  setCurrentGroup(group)
  groupPickerOpen.value = false
  resetScroll()
}

// Before the first paint, so a link never flashes the remembered group.
if (store.focusGroup.value) showGroup(store.focusGroup.value)

onMounted(() => {
  const target = store.focusGroup.value
  if (!target) return
  // The previous page's scroll position is still in place.
  resetScroll()
  scheduleLocateClear(target)
  if (window.matchMedia?.('(pointer: coarse)').matches === true || document.activeElement !== document.body) return
  const entry = pageEl.value?.querySelector<HTMLElement>('.group-item.selected > .list-row-hit, [data-testid="group-switch"]')
  ;(entry ?? document.querySelector<HTMLElement>('[data-testid="connection-return"]'))?.focus({ preventScroll: true })
})

watch(() => store.focusGroup.value, (name) => {
  if (name && showGroup(name)) scheduleLocateClear(name)
})

// Searching or filtering also leaves the linked view, which shows the whole group.
watch(() => Boolean(needle.value || activeTag.value || activeRegion.value || favoritesOnly.value), (narrowed) => {
  if (narrowed) dropGroupLink()
})

watch(mode, () => {
  dropGroupLink()
  globalChoice.value = GLOBAL_GROUP
  resetScroll()
})

/** Panel width from which the group list has its own column. Below it, the group's name opens the list. */
const SPLIT_MIN = 760
const narrow = ref(false)
const split = computed(() => !props.compact && !narrow.value)
function measurePage() {
  const width = pageEl.value?.clientWidth ?? 0
  narrow.value = width > 0 && width < SPLIT_MIN
}
let pageObserver: ResizeObserver | null = null
onMounted(() => {
  measurePage()
  if (typeof ResizeObserver === 'undefined' || !pageEl.value) return
  pageObserver = new ResizeObserver(measurePage)
  pageObserver.observe(pageEl.value)
})
onBeforeUnmount(() => pageObserver?.disconnect())

const groupPickerOpen = ref(false)
/** The list in the dialog can be long and has no page search beside it. */
const GROUP_FILTER_MIN = 9
const groupFilter = ref('')
const pickerGroups = computed(() => {
  const tokens = split.value ? [] : splitQueryTokens(groupFilter.value)
  return tokens.length ? groupList.value.filter((group) => matchesTokens(group.name, tokens)) : groupList.value
})
watch(split, () => { groupPickerOpen.value = false })
watch(groupPickerOpen, () => { groupFilter.value = '' })

/** One tab stop for the whole list; the arrow keys move inside it. */
const groupTabStop = computed(() =>
  (!searching.value && pickerGroups.value.find((group) => group.name === currentGroup.value?.name)?.name) || pickerGroups.value[0]?.name,
)
function onGroupKeydown(event: KeyboardEvent, group: NodeGroup, index: number) {
  const row = event.currentTarget as HTMLElement
  if (event.key === 'ContextMenu' || (event.key === 'F10' && event.shiftKey)) {
    event.preventDefault()
    if (touchInteractions.value) return
    const box = row.getBoundingClientRect()
    openGroupMenuAt(box.left + 16, box.bottom - 6, viewOf(group))
    return
  }
  if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return
  const last = pickerGroups.value.length - 1
  const next = event.key === 'Home' ? 0 : event.key === 'End' ? last
    : event.key === 'ArrowDown' ? Math.min(last, index + 1)
    : event.key === 'ArrowUp' ? Math.max(0, index - 1) : -1
  if (next < 0) return
  event.preventDefault()
  row.closest('.group-items')?.querySelectorAll<HTMLElement>('.list-row-hit')[next]?.focus()
}

/** Second line of a group in the list: the server in use, or why there is none. */
function groupNowText(group: NodeGroup): string {
  const hops = groupHops(group)
  if (hops.length) return hops[hops.length - 1]!
  if (group.kind !== 'auto') return tr('未选择')
  return isSmartGroup(group) && kernelRunning.value ? tr('尚无使用记录') : tr('连接后显示')
}

onBeforeUnmount(() => {
  clearLongPress(true)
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
  // Phones test the group they show from its own header.
  if (props.compact && canTest.value && listed.value.length > 0) {
    items.push({ id: 'test-all', label: tr('全部测速'), icon: 'zap', disabled: store.testing.value, testId: 'test-all' })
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
  if (showSmartHistory.value) {
    items.push({
      id: 'clear-smart-history',
      label: store.busy['flush:smart'] ? tr('清除中…') : tr('清除本配置 Smart 历史'),
      icon: 'trash',
      disabled: Boolean(store.busy['flush:smart']),
      testId: 'clear-smart-history',
    })
  }
  return items
})

function onProxiesMoreSelect(item: MenuItem) {
  moreMenuOpen.value = false
  if (item.id === 'test-all') void store.testAll()
  else if (item.id === 'batch-bandwidth') enterBatchBandwidthMode()
  else if (item.id === 'retest-failed') void store.retestFailedNodes()
  else if (item.id === 'clear-smart-history') void store.clearSmartHistory()
}

const modeShown = computed(() => Boolean(snap.value.active_id || snap.value.custom_profile_active) && snap.value.node_catalog.length > 0)

/** Node count of the current group; while filters hide some, how many of them are left. */
function groupCountText(group: ViewGroup): string {
  const total = (currentGroup.value?.nodes.length ?? 0) - (group.info?.length ?? 0)
  return group.nodes.length === total ? tr('{0} 个节点', { 0: total }) : tr('{0} / {1} 个节点', { 0: group.nodes.length, 1: total })
}

/** Facts under the group's name, for the groups that have any. */
function hasNotes(group: ViewGroup): boolean {
  return Boolean(group.fixed || group.info?.length || groupStrategy(group.group_type) || groupHops(group).length > 1)
}
</script>

<template>
  <div ref="pageEl" class="page proxies" :class="{ 'touch-device': isTouchDevice }">
    <PageHeader
      class="proxies-toolbar"
      data-testid="proxy-toolbar"
      :title="tr('代理')"
      :search="listed.length ? query : undefined"
      :search-placeholder="tr('搜索节点')"
      :search-label="tr('搜索节点、来源、协议或标签')"
      search-test-id="node-search"
      :search-count="matchCount ? String(matchCount) : undefined"
      @update:search="query = $event"
    >
      <template v-if="listed.length" #tools>
        <div
          ref="displayAnchorEl"
          class="menu-anchor proxy-display"
          :class="{ filtered: activeFilters.length > 0, open: displayOpen }"
          @keydown.esc="onDisplayEscape"
          @focusout="onDisplayFocusOut"
        >
          <button
            ref="displayTriggerEl"
            type="button"
            class="btn ghost options-btn menu-trigger"
            aria-haspopup="dialog"
            :aria-expanded="displayOpen"
            :aria-label="displayTitle"
            :title="displayTitle"
            :data-testid="compact ? 'toggle-options' : 'toggle-proxy-filters'"
            @click="toggleDisplay"
          >
            <Icon v-if="compact" name="sliders" :size="18" />
            <span v-else>{{ tr('显示') }}</span>
            <span v-if="activeFilters.length" class="proxy-filter-count mono" data-testid="active-filter-count">{{ activeFilters.length }}</span>
            <span v-else-if="autoHiddenCount > 0 && !showAutoHidden" class="menu-trigger-dot accent" data-testid="auto-hidden-cue" aria-hidden="true" />
            <Icon v-if="!compact && !activeFilters.length" name="chevron-down" class="chevron" :size="14" />
          </button>
          <button
            v-if="activeFilters.length"
            type="button"
            class="icon-btn proxy-clear-filters"
            :aria-label="tr('清除筛选：{0}', { 0: activeFilters.join('、') })"
            :title="tr('清除筛选：{0}', { 0: activeFilters.join('、') })"
            data-testid="clear-active-filters"
            @click="clearFiltersFrom('trigger')"
          >
            <Icon name="x" :size="14" />
          </button>

          <!-- Phones reuse the shared bottom sheet (swipe-down, focus trap, system back). -->
          <component
            :is="compact ? Modal : InlineFrame"
            v-if="displayOpen"
            :title="tr('显示')"
            detent="medium"
            @close="closeDisplay()"
          >
            <div
              id="proxy-filter-drawer"
              ref="displayPanelEl"
              class="proxy-filter-drawer"
              :class="compact ? 'sheet' : 'popover'"
              :role="compact ? undefined : 'dialog'"
              :aria-label="compact ? undefined : tr('显示选项')"
              tabindex="-1"
              data-testid="proxy-filter-drawer"
            >
              <div class="display-row">
                <span>{{ tr('排序') }}</span>
                <Segmented v-model="sort" :options="SORTS" size="sm" :label="tr('排序')" data-testid="proxy-sort" />
              </div>
              <div class="display-row">
                <span>{{ tr('视图') }}</span>
                <Segmented
                  :model-value="viewChoice"
                  :options="viewOptions"
                  size="sm"
                  :label="tr('视图')"
                  data-testid="proxy-view-switch"
                  @update:model-value="view = $event"
                />
              </div>
              <div v-if="hasAutoGroups" class="display-row">
                <span>{{ tr('显示自动策略组') }} <span class="proxy-quick-count">{{ totalAutoGroupCount }}</span></span>
                <Toggle v-model="showAutoGroups" :label="tr('显示自动策略组')" data-testid="toggle-show-auto-groups" />
              </div>
              <button
                type="button"
                class="display-row display-link"
                :title="testConfigTitle"
                data-testid="proxy-test-url-btn"
                @click="openTestConfigFromDisplay"
              >
                <span>{{ tr('测速方式') }}</span>
                <span class="display-value">{{ testConfigSummary }}</span>
                <Icon name="chevron-right" :size="14" />
              </button>

              <template v-if="hasFilterOptions">
                <div class="display-row display-filter-head">
                  <span v-if="compact">{{ tr('筛选') }}</span>
                  <button
                    v-else
                    type="button"
                    class="display-disclosure"
                    :aria-expanded="filtersShown"
                    aria-controls="proxy-display-filters"
                    data-testid="toggle-filter-section"
                    @click="toggleFilters"
                  >
                    <span>{{ tr('筛选') }}</span>
                    <Icon name="chevron-down" class="chevron" :size="14" />
                  </button>
                  <button
                    v-if="activeFilters.length"
                    type="button"
                    class="btn ghost sm proxy-quick-reset"
                    data-testid="clear-proxy-quick-filters"
                    @click="clearFiltersFrom('panel')"
                  >{{ tr('清除筛选') }}</button>
                </div>
                <div v-if="compact || filtersShown" id="proxy-display-filters" class="display-filters">
                  <div
                    v-if="quickFilters.length || favoriteCount > 0 || failedNodeCount > 0 || insecureNodeCount > 0 || autoHiddenCount > 0"
                    class="proxy-quick-filters"
                    role="group"
                    :aria-label="tr('筛选')"
                    data-testid="proxy-quick-filters"
                  >
                    <button
                      v-if="favoriteCount > 0"
                      type="button"
                      class="chip-btn proxy-quick-chip"
                      :class="{ active: favoritesOnly }"
                      :aria-pressed="favoritesOnly"
                      data-testid="quick-filter-favorites"
                      @click="favoritesOnly = !favoritesOnly"
                    >
                      <span>{{ tr('仅看收藏') }}</span>
                      <span class="proxy-quick-count">{{ favoriteCount }}</span>
                    </button>
                    <button
                      v-if="failedNodeCount > 0"
                      type="button"
                      class="chip-btn proxy-quick-chip"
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
                      class="chip-btn proxy-quick-chip"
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
                        class="chip-btn proxy-quick-chip"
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
                      >{{ tr('恢复') }}</button>
                    </template>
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
                  </div>
                  <div
                    v-if="regionFilters.length"
                    class="proxy-quick-filters"
                    role="group"
                    :aria-label="tr('按地区筛选')"
                    data-testid="proxy-region-filters"
                  >
                    <button
                      v-for="region in regionFilters"
                      :key="region.id"
                      type="button"
                      class="chip-btn proxy-quick-chip"
                      :class="{ active: activeRegion === region.id }"
                      :aria-pressed="activeRegion === region.id"
                      :data-testid="`region-filter-${region.id}`"
                      @click="toggleRegionFilter(region.id)"
                    >
                      <span>{{ nodeRegionLabel(region.id) }}</span>
                      <span class="proxy-quick-count">{{ region.count }}</span>
                    </button>
                  </div>
                </div>
              </template>
            </div>
            <template v-if="compact" #footer>
              <button type="button" class="btn primary" data-testid="close-proxy-filters" @click="closeDisplay()">{{ tr('完成') }}</button>
            </template>
          </component>
        </div>
      </template>
      <template #actions>
        <div class="head-actions">
          <Segmented
            v-if="compact && modeShown"
            :model-value="snap.mode"
            :options="MODES"
            size="sm"
            :label="tr('出站模式')"
            :disabled="store.busy.mode"
            data-testid="proxies-mobile-mode"
            @update:model-value="store.setMode"
          />
          <span
            v-if="store.testing.value && store.testProgress.value.total > 0"
            class="test-progress"
            :class="{ 'sr-only': compact }"
            data-testid="test-progress"
            aria-live="polite"
          >{{ tr('已测') }} {{ store.testProgress.value.tested }}/{{ store.testProgress.value.total }}</span>
          <span
            v-if="!kernelRunning && offlineProbe && snap.node_catalog.length"
            id="proxy-test-hint"
            class="sr-only"
            data-testid="test-hint"
          > {{ tr('未连接时测速会临时启动探测内核，完成后自动停止，不会建立连接。') }} </span>
          <!-- Phones cancel from the group's header, or from the floating button while searching. -->
          <button
            v-if="store.testing.value && (!compact || !currentGroup)"
            type="button"
            class="btn"
            :title="tr('取消当前测速')"
            data-testid="cancel-node-test"
            @click="store.cancelNodeTest()"
          >{{ tr('取消测速') }}</button>
          <!-- Without groups there is nothing to test; the empty state below owns the next step.
               Disconnected, the 「立即连接」 beside the notice is the only primary action. -->
          <button
            v-else-if="!compact && canTest && snap.node_catalog.length"
            type="button"
            class="btn"
            :class="{ primary: kernelRunning && !batchSelectMode }"
            :aria-describedby="!kernelRunning && offlineProbe ? 'proxy-test-hint' : undefined"
            :aria-label="tr('全部测速')"
            :title="tr('测试全部节点延迟')"
            data-testid="test-all"
            @click="store.testAll()"
          >{{ tr('测速') }}</button>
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
              <Icon name="more" :size="16" />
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
      </template>
    </PageHeader>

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
        {{ tr('当前为直连模式，选择的代理节点不会生效') }} </span>
      <button
        type="button"
        class="btn sm"
        :disabled="Boolean(store.busy.mode)"
        data-testid="proxies-switch-rule"
        @click="store.setMode('rule')"
      > {{ tr('切回规则模式') }} </button>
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

    <div v-else class="proxy-body" :class="{ split }">
      <component
        :is="split ? InlineFrame : Modal"
        v-if="split || groupPickerOpen"
        :title="tr('切换代理组')"
        :detent="groupList.length >= GROUP_FILTER_MIN ? 'tall' : 'auto'"
        @close="groupPickerOpen = false"
      >
        <div class="proxy-side" :class="{ picker: !split }">
          <Segmented
            v-if="split && modeShown"
            block
            :model-value="snap.mode"
            :options="MODES"
            :label="tr('出站模式')"
            :disabled="store.busy.mode"
            @update:model-value="store.setMode"
          />
          <div v-if="!split && groupList.length >= GROUP_FILTER_MIN" class="search">
            <Icon name="search" :size="15" />
            <input
              v-model="groupFilter"
              type="search"
              :placeholder="tr('搜索分组')"
              :aria-label="tr('搜索分组')"
              autocomplete="off"
              spellcheck="false"
              data-testid="group-filter"
            />
          </div>
          <nav class="group-items" :aria-label="tr('{0} 个代理组', { 0: groupList.length })" data-testid="proxy-group-list">
            <div
              v-for="(group, index) in pickerGroups"
              :key="group.name"
              class="list-row group-item"
              :class="{ selected: !searching && group.name === currentGroup?.name }"
              @contextmenu="openGroupContextMenu($event, viewOf(group))"
            >
              <button
                type="button"
                class="list-row-hit"
                :aria-current="!searching && group.name === currentGroup?.name ? 'true' : undefined"
                :tabindex="group.name === groupTabStop ? 0 : -1"
                :title="[group.name, ...groupHops(group)].join(' → ')"
                :data-testid="`jump-group-${group.name}`"
                @click="chooseGroup(group)"
                @keydown="onGroupKeydown($event, group, index)"
              >
                <GroupMark :name="group.name" :type="group.group_type" :icon="group.icon" :size="compact ? 32 : 28" />
                <span class="list-row-main">
                  <span class="list-row-title group-row-name"><NodeNameParts :parts="groupLabels.get(group.name)!" /></span>
                  <span class="list-row-subtitle group-row-now">
                    <span v-if="isSmartGroup(group) && group.now">{{ tr('最近常用') }}</span>
                    <NodeNameParts :parts="splitNodeName(groupNowText(group))" />
                  </span>
                </span>
                <span
                  v-if="store.busy[`test:${group.name}`]"
                  class="spinner xs"
                  role="status"
                  :aria-label="tr('测速中')"
                />
                <span
                  v-else-if="groupNowDelay(group)"
                  class="group-delay"
                  :class="groupNowTone(group)"
                  :title="groupNowDelayKind(group) === 'tcping' ? tr('TCPing 握手延迟：{0}', { 0: groupNowDelay(group) }) : undefined"
                ><span v-if="groupNowDelayKind(group) === 'tcping'" class="delay-kind">TCP</span>{{ groupNowDelay(group) }}</span>
              </button>
            </div>
            <p v-if="!pickerGroups.length" class="group-items-empty">{{ tr('没有匹配的代理组') }}</p>
            <button
              v-if="hiddenAutoCount && !groupFilter"
              type="button"
              class="group-items-more"
              :title="tr('另有 {0} 个自动组由内核择优，未单独列出', { 0: hiddenAutoCount })"
              data-testid="reveal-auto-groups"
              @click="showAutoGroups = true"
            >{{ tr('显示 {0} 个自动组', { 0: hiddenAutoCount }) }}</button>
          </nav>
        </div>
      </component>

      <div class="proxy-pane">
        <div v-if="compact && searching && store.testing.value && currentGroup" class="search-test-cancel">
          <button
            type="button"
            class="btn"
            :title="tr('取消当前测速')"
            :aria-label="tr('取消测速')"
            data-testid="cancel-node-test"
            @click="store.cancelNodeTest()"
          >
            <Icon name="x" :size="16" />
            {{ tr('取消测速') }}
            <span v-if="store.testProgress.value.total > 0" class="proxy-quick-count">{{ store.testProgress.value.tested }}/{{ store.testProgress.value.total }}</span>
          </button>
        </div>

        <div
          v-if="batchSelectMode"
          class="proxies-connect-bar batch-bandwidth-bar"
          data-testid="batch-bandwidth-bar"
        >
          <span class="proxies-connect-text small">
            {{ batchStatus }}
            <span v-if="batchEmptyReason" id="batch-empty-reason" class="batch-empty-reason" data-testid="batch-empty-reason">{{ batchEmptyReason }}</span>
          </span>
          <div class="batch-bandwidth-actions">
            <button
              type="button"
              class="btn ghost sm"
              :disabled="!batchCandidates.size"
              :title="batchEmptyReason || tr('选中正在显示的 {0} 个节点', { 0: batchCandidates.size })"
              :aria-describedby="batchEmptyReason ? 'batch-empty-reason' : undefined"
              data-testid="batch-select-current-group"
              @click="selectShownForBatch"
            >{{ searching ? tr('选搜索结果') : tr('选当前组') }}<span v-if="batchCandidates.size" class="proxy-quick-count">{{ batchCandidates.size }}</span></button>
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

        <section
          v-for="group in sections"
          :key="group.name"
          v-memo="[group, searching, split, compact, view, locale, store.nodeIndex.value, touchInteractions, activeFilters.length, showAutoHidden, emptyReason, insecureMarks, modeShown, snap.mode, store.busy.mode, pendingSelectByGroup[group.name], needle, store.favoriteNodes.value, locatedNodeKey, kernelRunning, offlineProbe, store.testing.value, store.testProgress.value, store.testResults.value, store.activeTest.value, store.pendingTests.value.size, groupStats.get(group.name), busyKeys, store.isHomeGroupPinned(group.name), batchSelectMode, batchSelected, groupPickerOpen, openGroupMenuName === group.name, snap.settings?.group_test_urls?.[group.name]]"
          class="group"
          :data-group-card="group.name"
        >
          <header class="group-head" :class="{ 'menu-open': openGroupMenuName === group.name }" @contextmenu="openGroupContextMenu($event, group)">
            <h2>
              <button
                v-if="searching"
                type="button"
                class="group-open"
                :title="tr('打开代理组「{0}」', { 0: group.name })"
                :data-testid="`open-group-${group.name}`"
                @click="chooseGroup(group)"
              >
                <span class="group-heading"><NodeNameParts :parts="groupLabels.get(group.name)!" /></span>
                <span class="group-count">{{ group.nodes.length || '' }}</span>
                <Icon name="chevron-right" :size="14" />
              </button>
              <template v-else-if="split">
                <span class="group-heading" :title="group.name"><NodeNameParts :parts="groupLabels.get(group.name)!" /></span>
                <span class="group-count" data-testid="group-count">{{ groupCountText(group) }}</span>
              </template>
              <button
                v-else
                type="button"
                class="group-switch"
                aria-haspopup="dialog"
                :aria-expanded="groupPickerOpen"
                :title="tr('切换代理组')"
                data-testid="group-switch"
                @click="groupPickerOpen = true"
              >
                <GroupMark :name="group.name" :type="group.group_type" :icon="group.icon" :size="36" />
                <span class="group-switch-text">
                  <span class="group-heading"><NodeNameParts :parts="groupLabels.get(group.name)!" /><Icon name="chevron-down" :size="16" /></span>
                  <span class="group-switch-now">
                    <span class="group-row-now">
                      <span v-if="isSmartGroup(group) && group.now">{{ tr('最近常用') }}</span>
                      <NodeNameParts :parts="splitNodeName(groupNowText(group))" />
                    </span>
                    <span v-if="groupNowDelay(group)" class="group-delay" :class="groupNowTone(group)">{{ groupNowDelay(group) }}</span>
                  </span>
                </span>
              </button>
            </h2>
            <div v-if="!searching" class="group-head-controls">
              <Segmented
                v-if="!split && !compact && modeShown"
                class="group-mode"
                :model-value="snap.mode"
                :options="MODES"
                size="sm"
                :label="tr('出站模式')"
                :disabled="store.busy.mode"
                @update:model-value="store.setMode"
              />
              <button
                type="button"
                class="icon-btn"
                :disabled="!canLocateActive"
                :title="canLocateActive ? tr('定位当前选中节点') : tr('未选择')"
                :aria-label="tr('定位当前选中节点')"
                data-testid="locate-active-node"
                @click="locateActiveNode"
              >
                <Icon name="locate" :size="compact ? 19 : 16" />
              </button>
              <button
                v-if="compact && store.testing.value"
                type="button"
                class="icon-btn"
                :title="tr('取消当前测速')"
                :aria-label="tr('取消测速')"
                data-testid="cancel-node-test"
                @click="store.cancelNodeTest()"
              >
                <Icon name="x" :size="19" />
              </button>
              <button
                v-else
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
                <Icon v-else name="zap" :size="compact ? 19 : 16" />
              </button>
              <div class="menu-anchor" @keydown.esc.stop.prevent="openGroupMenuName = null">
                <button
                  type="button"
                  class="icon-btn"
                  :aria-label="tr('{0} 更多操作', { 0: group.name })"
                  :title="tr('更多操作')"
                  aria-haspopup="menu"
                  :aria-expanded="openGroupMenuName === group.name"
                  :data-testid="`group-more-${group.name}`"
                  @click="toggleGroupMoreMenu(group.name)"
                >
                  <Icon name="more" :size="compact ? 19 : 16" />
                </button>
                <Menu
                  :open="openGroupMenuName === group.name"
                  :items="openGroupMenuName === group.name ? groupMenuItems(group) : []"
                  :info="openGroupMenuName === group.name ? groupMenuInfo(group) : []"
                  :label="tr('{0} 更多操作', { 0: group.name })"
                  @select="(item) => onGroupMoreSelect(group, item)"
                  @close="openGroupMenuName = null"
                />
              </div>
            </div>
          </header>

          <div v-if="!searching && hasNotes(group)" class="group-notes">
            <p v-if="groupHops(group).length > 1" class="group-path" data-testid="group-path">
              <span>{{ tr('当前线路') }}</span>
              <ChainPath :hops="groupHops(group)" :groups="groupNamesSet" fold />
            </p>
            <p v-if="group.fixed" :data-testid="`group-fixed-${group.name}`">
              {{ tr('已固定使用 {0}，恢复自动后由组策略选择', { 0: group.fixed }) }}
              <button
                type="button"
                class="link-btn"
                :disabled="!kernelRunning || isGroupSwitching(group.name)"
                @click="store.unfixGroup(group.name)"
              >{{ tr('恢复自动') }}</button>
            </p>
            <p v-if="groupStrategy(group.group_type)" data-testid="group-strategy">{{ groupStrategy(group.group_type)!.hint }}<template v-if="group.pinnable && !group.fixed">{{ tr('点选节点可固定使用。') }}</template></p>
              <div v-if="group.info?.length" class="group-quota" data-testid="group-info">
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
                  <span class="group-quota-figure">{{ quotaOf(group.info).usage!.used }} / {{ quotaOf(group.info).usage!.total }}</span>
                  <span class="group-quota-pct">{{ percentText(quotaOf(group.info).usage!.percent) }}</span>
                </div>
                <div v-if="quotaTagCount(quotaOf(group.info))" class="group-quota-tags">
                  <span v-if="quotaOf(group.info).remaining" class="group-info-item" :title="quotaOf(group.info).remaining!.source">{{ tr('剩余 {0}', { 0: quotaOf(group.info).remaining!.value }) }}</span>
                  <span v-if="quotaOf(group.info).expire" class="group-info-item" :title="quotaOf(group.info).expire!.source">{{ tr('到期 {0}', { 0: quotaOf(group.info).expire!.value }) }}</span>
                  <span v-if="quotaOf(group.info).resetDays" class="group-info-item" :title="quotaOf(group.info).resetDays!.source">{{ resetText(quotaOf(group.info).resetDays!.value) }}</span>
                  <span v-for="(text, textIndex) in quotaOf(group.info).others" :key="`${textIndex}:${text}`" class="group-info-item" :title="text">{{ text }}</span>
                </div>
              </div>
          </div>

          <div v-if="testProgressPct(group.name) != null" class="test-progress-track" aria-hidden="true">
            <span class="test-progress-fill" :style="{ width: `${testProgressPct(group.name)}%` }" />
          </div>

          <p v-if="!searching && !group.nodes.length && !emptyReason" class="group-empty">
            {{ kernelRunning ? tr('这个组没有可用节点。如果它来自代理集，请到「配置 · 代理集」检查更新状态。') : tr('连接后加载订阅源节点。') }}
          </p>
          <div v-else-if="group.nodes.length" class="node-card">
            <ProxyNodeGrid
              :ref="(el) => { if (el) grids.set(group.name, el as InstanceType<typeof ProxyNodeGrid>); else grids.delete(group.name) }"
              :nodes="group.nodes"
              :long-names="groupStats.get(group.name)?.longNames"
              :dense="dense"
              :list="listView"
              :compact="compact"
            >
              <template #default="{ nodes: visibleNodes }">
              <div
                v-for="node in visibleNodes"
                :key="node.name"
                class="node"
                :class="{
                  selected: node.selected && !batchSelectMode,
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
                  :aria-pressed="batchSelectMode ? batchSelected.has(node.name) : canPickNode(group) ? node.selected : undefined"
                  :aria-label="nodeLabel(group, node)"
                  :title="nodeTitle(group)"
                  aria-keyshortcuts="Shift+F10"
                  :data-testid="`node-select-${node.name}`"
                  @click="onNodeSelectClick(group, node)"
                  @keydown.enter.prevent="onNodeSelectClick(group, node)"
                  @keydown.space.prevent="onNodeSelectClick(group, node)"
                >
                  <GroupMark v-if="entryGroup(node)" class="node-flag" :name="node.name" :type="entryGroup(node)!.group_type" :icon="entryGroup(node)!.icon" :size="20" />
                  <span class="node-name" :title="nameTitle(node)">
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
                    <span v-if="entryGroup(node)" class="node-meta node-via" data-testid="node-via">
                      <span class="node-via-target" :title="[autoTypeLabel(entryGroup(node)!), viaText(node)].filter(Boolean).join(' ')">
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
                <!-- Secondary actions appear on hover or focus; phones keep them in the node sheet. -->
                <!-- An entry that is a group gives this place to the way into it, a touch screen to its ··· button;
                     both menus have 收藏. -->
                <button
                  v-else-if="!compact && (store.isFavoriteNode(group.name, node.name) || !(touchInteractions || entryGroup(node)))"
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
                  v-if="!compact && !isNodeSwitching(group.name, node.name) && entryGroup(node) && !entryGroup(node)!.hidden"
                  type="button"
                  class="icon-btn sm node-open-auto"
                  :aria-label="tr('打开代理组「{0}」', { 0: node.name })"
                  :title="tr('打开代理组「{0}」', { 0: node.name })"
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
                <Icon
                  v-if="batchSelectMode ? batchSelected.has(node.name) : node.selected && !isSmartGroup(group)"
                  name="check"
                  class="node-check"
                  :size="16"
                  :stroke="2.2"
                />
                <button
                  v-if="touchInteractions && !isNodeSwitching(group.name, node.name)"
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
          </div>
        </section>

        <EmptyState
          v-if="emptyReason === 'failed'"
          compact
          variant="no-match"
          :title="tr('匹配的 {0} 个节点均已超时', { 0: hiddenFailedByFilterCount })"
          :description="tr('「隐藏超时」已开启。可以显示这些节点，或重新测速。')"
          data-testid="no-match"
        >
          <template #action>
            <button type="button" class="btn" data-testid="show-failed-nodes-empty" @click="hideFailed = false">{{ tr('显示超时节点') }}</button>
            <button
              v-if="canTest && !store.testing.value"
              type="button"
              class="btn ghost"
              data-testid="retest-failed-empty"
              @click="store.retestFailedNodes(searching ? undefined : currentGroup?.name)"
            >{{ tr('重测超时') }}</button>
            <button
              v-if="searching || activeFilters.length > 1"
              type="button"
              class="btn ghost"
              data-testid="reset-proxy-filters"
              @click="resetFilters"
            >{{ tr('重置筛选') }}</button>
          </template>
        </EmptyState>
        <EmptyState
          v-else-if="emptyReason === 'filtered'"
          compact
          variant="no-match"
          :title="searching ? tr('没有匹配的节点') : tr('这个组没有符合筛选条件的节点')"
          :description="searching ? tr('换一个关键词或筛选条件，或清空当前筛选。') : tr('当前筛选：{0}', { 0: activeFilters.join('、') || tr('自动隐藏连续超时的节点') })"
          data-testid="no-match"
        >
          <template #action>
            <button
              v-if="searching || activeFilters.length"
              type="button"
              class="btn"
              data-testid="reset-proxy-filters"
              @click="resetFilters"
            >{{ searching && !activeFilters.length ? tr('清空搜索') : tr('重置筛选') }}</button>
            <button v-else type="button" class="btn" @click="showAutoHidden = true">{{ tr('暂时显示自动隐藏的节点') }}</button>
          </template>
        </EmptyState>
      </div>
    </div>

    <ContextMenu
      :open="Boolean(ctxMenu)"
      :x="ctxMenu?.x ?? 0"
      :y="ctxMenu?.y ?? 0"
      :items="ctxMenu?.items ?? []"
      :info="ctxMenu?.info"
      :label="ctxMenu && !ctxMenu.node ? tr('{0} 更多操作', { 0: ctxMenu.group.name }) : tr('节点操作')"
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
          v-if="entryGroup(mobileSheetTarget.node) && !entryGroup(mobileSheetTarget.node)!.hidden"
          type="button"
          class="mobile-node-action"
          data-testid="mobile-sheet-open-auto"
          @click="runMobileSheetAction('open-auto')"
        >
          <Icon name="chevron-right" :size="16" />
          <span class="grow">{{ entryGroup(mobileSheetTarget.node)!.kind === 'auto' ? tr('查看组策略与成员') : tr('打开这个代理组') }}</span>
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
    </Modal>

    <Modal
      :open="Boolean(pendingProbeAction)"
      :title="tr('开启节点探针')"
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
        <details
          v-if="groupList.length > 0"
          class="proxy-group-url"
          :open="testConfigGroupOpen"
          @toggle="testConfigGroupOpen = ($event.target as HTMLDetailsElement).open"
        >
          <summary>{{ tr('单组自定义测速 URL（可选）') }}</summary>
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
              :aria-label="tr('单组自定义测速 URL（可选）')"
              data-testid="proxy-group-test-url-input"
            />
          </div>
        </details>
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
/* ProxyNodeGrid owns row heights for the grid, the list and phones. */

/* ───────────── Header: search, 显示 and the test stay in reach on long groups ───────────── */
.shell:not(.compact) .page.page.page.proxies {
  --head-pad: var(--page-pad);
  --caption-h: 0px;
  /* Keep in step with .proxies-toolbar: the group list sticks right below it. */
  --proxy-head-h: calc(var(--head-pad) + var(--control-h) + 12px);
  gap: 12px;
  padding-top: 0;
}
.shell.chrome-windows:not(.compact) .page.page.page.proxies {
  --head-pad: min(18px, var(--page-pad));
  --caption-h: 34px;
}
.shell.chrome-macos:not(.compact) .page.page.page.proxies {
  --head-pad: min(20px, var(--page-pad));
}
.shell:not(.compact) .page.proxies .proxies-toolbar {
  position: sticky;
  top: 0;
  z-index: 5;
  flex-wrap: nowrap;
  height: var(--proxy-head-h);
  margin-inline: calc(var(--page-pad-x) * -1);
  padding: var(--head-pad) var(--page-pad-x) 12px;
  /* Rows scroll beneath it. */
  background: var(--bg);
}
.page.proxies .proxies-toolbar:has(.menu, .proxy-display.open) {
  z-index: var(--z-menu);
}
.page.proxies .proxies-toolbar .options-btn {
  flex: none;
  gap: 5px;
  min-width: var(--control-h);
  min-height: var(--control-h);
  padding-inline: 10px;
  font-weight: 500;
}
.page.proxies .options-btn .chevron {
  margin-right: -2px;
}
.compact .page.proxies .proxies-toolbar .options-btn {
  min-width: var(--touch-min);
  min-height: var(--touch-min);
}
.compact .page.proxies .head-actions .menu-trigger {
  width: var(--touch-min);
  height: var(--touch-min);
  margin-right: -10px;
}
.page.proxies .head-actions {
  flex-wrap: nowrap;
}
.compact .page.proxies .head-actions .segment {
  min-width: var(--touch-min);
  justify-content: center;
  padding-inline: 8px;
}
.page.proxies .test-progress {
  color: var(--text-3);
  font-size: var(--type-footnote);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

/* One 显示 button; an active filter colours it and adds a clear button at its edge. */
.page.proxies .proxy-display {
  display: flex;
  flex: none;
  align-items: center;
  border-radius: var(--radius-control);
}
.page.proxies .proxy-display.open {
  z-index: var(--z-menu);
}
.page.proxies .proxy-display.filtered {
  background: var(--accent-soft);
}
.page.proxies .proxy-display.filtered > button {
  background: transparent;
  color: var(--accent-ink);
}
.page.proxies .proxy-filter-count {
  font-size: var(--type-caption);
  font-variant-numeric: tabular-nums;
}
.page.proxies .proxy-clear-filters {
  height: var(--control-h);
}
.compact .page.proxies .proxy-clear-filters {
  width: 40px;
  height: var(--touch-min);
}

/* ───────────── 显示 menu (desktop popover, phone bottom sheet) ───────────── */
.proxy-filter-drawer {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  max-width: 100%;
}
/* Opening the menu focuses the panel itself; only the controls inside show a focus ring. */
.proxy-filter-drawer:focus-visible {
  outline: none;
}
.page.proxies .proxy-filter-drawer.popover {
  position: absolute;
  top: calc(100% + 6px);
  right: 0;
  z-index: var(--z-menu);
  width: 340px;
  max-width: calc(100vw - 32px);
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 8px 6px;
  border: 1px solid var(--border-input);
  border-radius: 14px;
  background: var(--overlay-surface);
  backdrop-filter: var(--glass-blur);
  -webkit-backdrop-filter: var(--glass-blur);
  box-shadow: var(--shadow-lg);
}
.proxy-filter-drawer .display-row {
  display: flex;
  flex: none;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-3);
  width: 100%;
  min-height: 40px;
  padding: 0 10px;
  border-radius: 9px;
  color: var(--text);
  font-size: var(--type-secondary);
  text-align: left;
}
.proxy-filter-drawer.sheet .display-row {
  min-height: 48px;
  padding: 0;
  font-size: var(--type-body);
}
.proxy-filter-drawer .display-value {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  color: var(--text-3);
  text-align: right;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.proxy-filter-drawer .display-link > .icon {
  flex: none;
  margin-left: -6px;
  color: var(--text-3);
}
@media (hover: hover) {
  .proxy-filter-drawer .display-link:hover {
    background: var(--hover);
  }
}
.proxy-filter-drawer .display-filter-head {
  margin-top: 4px;
}
.proxy-filter-drawer .display-disclosure {
  display: flex;
  flex: 1;
  align-items: center;
  gap: 6px;
  min-height: 32px;
  color: inherit;
  text-align: left;
}
@media (hover: none) {
  .proxy-filter-drawer:not(.sheet) :is(.display-row, .display-disclosure) {
    min-height: var(--touch-min);
  }
}
.proxy-filter-drawer .display-disclosure[aria-expanded='true'] .chevron {
  transform: rotate(180deg);
}
.proxy-filter-drawer .display-filters {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 4px 10px 8px;
}
.proxy-filter-drawer.sheet .display-filters {
  padding: 0 0 8px;
}
.proxy-filter-drawer .proxy-quick-filters {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.proxy-filter-drawer :is(.proxy-quick-chip, .proxy-quick-reset) {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  height: var(--segment-h-sm);
  padding: 0 10px;
  border-radius: var(--radius-control);
  font-size: var(--type-caption);
}
.proxy-filter-drawer.sheet .proxy-quick-filters {
  gap: 8px;
}
.proxy-filter-drawer.sheet :is(.proxy-quick-chip, .proxy-quick-reset) {
  min-height: var(--touch-min);
  padding: 0 12px;
  font-size: var(--type-footnote);
}
.proxy-filter-drawer .proxy-quick-count {
  color: inherit;
  font-size: max(var(--font-min), 11px);
  font-variant-numeric: tabular-nums;
  opacity: 0.72;
}

/* ───────────── Notices: not connected, direct mode, picking nodes for a test ───────────── */
.page.proxies .proxies-connect-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
  min-height: 48px;
  padding: 8px 10px 8px 16px;
  border-radius: var(--radius-card);
  background: var(--card-bg);
}
.page.proxies .proxies-connect-text {
  min-width: 0;
  color: var(--text-2);
  font-size: var(--type-secondary);
  text-wrap: pretty;
}
.page.proxies .proxies-connect-bar .btn {
  flex: none;
}
/* The start button stays in reach while picking nodes further down: above the nodes on desktop, clear of
   the group list beside them; above the tab bar on phones, where the group's name keeps the top edge. */
.page.proxies .batch-bandwidth-bar {
  position: sticky;
  top: var(--proxy-head-h);
  z-index: 4;
  flex-wrap: wrap;
}
.compact .page.proxies .batch-bandwidth-bar {
  top: auto;
  bottom: calc(var(--dock-clearance) - 2px);
  order: 1;
  padding: 8px 8px 8px 12px;
  box-shadow: var(--shadow-lg);
}
html[data-keyboard] .compact .page.proxies .batch-bandwidth-bar {
  bottom: calc(var(--ime-lift, 0px) + 8px);
}
.compact .page.proxies .batch-bandwidth-actions {
  gap: 2px;
}
.compact .page.proxies .batch-bandwidth-actions .btn {
  height: var(--touch-min);
  padding-inline: 8px;
}
/* Messages appear above the bar, not on its buttons. */
.compact:has(.batch-bandwidth-bar) .toasts {
  bottom: calc(var(--dock-clearance) + 128px);
}
html.compact[data-keyboard]:has(.batch-bandwidth-bar) .toasts {
  bottom: calc(var(--ime-lift, 0px) + 138px);
}
.page.proxies .batch-empty-reason {
  display: block;
  color: var(--text-3);
}
.page.proxies .batch-bandwidth-actions .proxy-quick-count {
  margin-left: 5px;
}
/* Phone search results have no group controls. Floats over them without taking room, so starting and
   ending a test moves nothing. */
.page.proxies .search-test-cancel {
  position: sticky;
  top: calc(var(--safe-top) + 6px);
  z-index: 5;
  display: flex;
  justify-content: flex-end;
  height: 0;
  margin-bottom: -24px;
}
.page.proxies .search-test-cancel > .btn {
  flex: none;
  height: var(--touch-min);
  background: var(--overlay-surface);
  box-shadow: var(--shadow-lg);
}
.page.proxies .batch-bandwidth-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-left: auto;
}

/* ───────────── Groups on the left, the nodes of one group on the right ───────────── */
.page.proxies .proxy-body {
  min-width: 0;
}
.page.proxies .proxy-body.split {
  display: grid;
  grid-template-columns: clamp(196px, 23.5%, 264px) minmax(0, 1fr);
  align-items: start;
  gap: 28px;
}
@container main (max-width: 920px) {
  .page.proxies .proxy-body.split {
    gap: 20px;
  }
}
.proxy-side {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-width: 0;
}
.page.proxies .proxy-side {
  position: sticky;
  top: var(--proxy-head-h);
  /* Ends where the page's bottom padding begins, so the end of a long group does not push it up. */
  max-height: calc(100dvh - var(--caption-h) - var(--proxy-head-h) - var(--page-pad) - var(--space-4));
}
.group-items {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-height: 0;
}
.page.proxies .group-items {
  overflow-y: auto;
  overscroll-behavior: contain;
  scrollbar-width: thin;
}
.group-items .group-item {
  --row-pad-x: 12px;
  flex: none;
  min-height: calc(var(--row-min-h) + 6px);
  border-radius: var(--radius-control);
}
.proxy-side.picker .group-item {
  min-height: 56px;
}
.group-item .list-row-hit:focus-visible::after {
  border-radius: var(--radius-control);
  outline-offset: -2px;
}
.group-row-name,
.group-row-now,
.group-heading {
  display: flex;
  align-items: baseline;
  min-width: 0;
  overflow: hidden;
  white-space: nowrap;
}
.group-row-now {
  gap: 0;
}
.group-row-now > span:not([class]) {
  flex: none;
  margin-right: 5px;
}
.group-items-empty {
  padding: 16px 12px;
  color: var(--text-3);
  font-size: var(--type-secondary);
}
.group-items-more {
  flex: none;
  align-self: flex-start;
  min-height: 32px;
  margin-top: 4px;
  padding: 0 12px;
  border-radius: var(--radius-control);
  color: var(--text-3);
  font-size: var(--type-footnote);
  text-align: left;
}
.group-items-more:hover {
  color: var(--text);
}
.proxy-side.picker .group-items-more {
  min-height: var(--touch-min);
}

.page.proxies .delay-kind,
.group-item .delay-kind {
  margin-right: 4px;
  color: var(--text-3);
  font-size: max(var(--font-min), 10px);
  font-weight: 500;
}

/* ───────────── The group on show ───────────── */
.page.proxies .proxy-pane {
  display: flex;
  flex-direction: column;
  gap: 24px;
  min-width: 0;
}
.page.proxies .group {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-width: 0;
}
.page.proxies .group-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  min-width: 0;
  /* As tall as the mode switch beside it, so both columns start on one line. */
  min-height: calc(var(--segment-h) + 4px);
}
.page.proxies .group-head.menu-open {
  position: relative;
  z-index: var(--z-menu);
}
.page.proxies .group-head h2 {
  display: flex;
  flex: 1 1 0;
  align-items: baseline;
  gap: 10px;
  min-width: 0;
  font-size: var(--type-title-3);
  font-weight: 650;
  line-height: 1.35;
}
.page.proxies .group-count {
  flex: none;
  color: var(--text-3);
  font-size: var(--type-footnote);
  font-weight: 400;
  font-variant-numeric: tabular-nums;
}
.page.proxies .group-head-controls {
  display: flex;
  flex: none;
  align-items: center;
  gap: 2px;
}
.page.proxies .group-mode {
  margin-right: 8px;
}
.page.proxies .group-open {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  min-height: 28px;
  font-size: var(--type-secondary);
  font-weight: 600;
  text-align: left;
}
.page.proxies .group-open > .icon {
  flex: none;
  margin-left: -4px;
  color: var(--text-3);
}
.page.proxies .group-open:hover .group-heading {
  text-decoration: underline;
  text-underline-offset: 3px;
}
.compact .page.proxies .group-open {
  min-height: var(--touch-min);
}
.page.proxies .group-switch {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
  min-height: 48px;
  text-align: left;
}
.page.proxies .group-switch-text {
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.page.proxies .group-switch .group-heading > .icon {
  flex: none;
  align-self: center;
  margin-left: 4px;
  color: var(--text-3);
}
.page.proxies .group-switch-now {
  display: flex;
  align-items: baseline;
  gap: 8px;
  min-width: 0;
  color: var(--text-3);
  font-size: var(--type-footnote);
  font-weight: 400;
}
/* Phones: the group's name and its actions stay on screen, everything above scrolls away. */
.compact .page.proxies .group-head:has(> .group-head-controls) {
  position: sticky;
  top: var(--safe-top);
  z-index: 4;
  margin-inline: calc(var(--page-pad-x) * -1);
  padding: 4px 6px 4px var(--page-pad-x);
  background: var(--bg);
}
.compact .page.proxies .group {
  gap: 6px;
}
.compact .page.proxies .group-head-controls {
  gap: 0;
}
.compact .page.proxies .group-head-controls .icon-btn {
  width: 42px;
  height: var(--touch-min);
}
.page.proxies .group-notes {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: -4px;
  color: var(--text-3);
  font-size: var(--type-footnote);
  line-height: 1.5;
}
.page.proxies .group-notes p {
  margin: 0;
}
.page.proxies .group-path {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
.page.proxies .group-path > span:first-child {
  flex: none;
}
.page.proxies .group-path .chain-exit {
  flex: 0 1 auto;
  color: var(--text-2);
}
.page.proxies .group-quota {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 16px;
  min-width: 0;
}
.page.proxies .group-quota-usage {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  font-variant-numeric: tabular-nums;
}
.page.proxies .group-quota-usage .usage-bar {
  flex: none;
  width: 96px;
  height: 4px;
}
.page.proxies .group-quota-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 2px 16px;
  min-width: 0;
}
.page.proxies .group-info-item {
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.page.proxies .group-empty {
  padding: 28px 16px;
  color: var(--text-3);
  font-size: var(--type-secondary);
  text-align: center;
  text-wrap: balance;
}
.page.proxies .test-progress-track {
  height: 2px;
  margin-block: -7px;
  overflow: hidden;
  border-radius: 1px;
  background: var(--accent-soft);
}
.compact .page.proxies .test-progress-track {
  margin-block: -4px;
}
.page.proxies .test-progress-fill {
  display: block;
  height: 100%;
  border-radius: 1px;
  background: var(--accent);
  transition: width var(--dur-base) var(--ease);
}

/* ───────────── Nodes ───────────── */
.page.proxies .node-card {
  min-width: 0;
  overflow: clip;
  border-radius: var(--radius-card);
  background: var(--card-bg);
}
/* Every cell draws its right and bottom hairline; the outermost ones fall outside the card. */
.page.proxies .nodes {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(100%, 230px), 1fr));
  margin: 0 -1px -1px 0;
}
.page.proxies .nodes.list,
.compact .page.proxies .nodes {
  grid-template-columns: minmax(0, 1fr);
}
.compact .page.proxies .nodes.dense {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}
.page.proxies .node {
  position: relative;
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
  padding: 0 16px;
  box-shadow: inset -1px -1px 0 var(--separator);
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease);
}
.page.proxies .node.locked {
  cursor: default;
}
@media (hover: hover) {
  .page.proxies .node:hover:not(.locked) {
    background: var(--hover);
  }
}
.page.proxies .node:active:not(.locked) {
  background: var(--hover);
}
.page.proxies .node:is(.selected, .switching, .batch-selected),
.page.proxies .node:is(.selected, .switching, .batch-selected):hover {
  background: var(--accent-soft);
}
.page.proxies .node.located {
  animation: proxy-locate 1.6s var(--ease) both;
}
.page.proxies .node.auto-hidden-node {
  opacity: 0.6;
}
.page.proxies .node-select {
  display: flex;
  flex: 1 1 0;
  flex-direction: column;
  align-self: stretch;
  justify-content: center;
  gap: 2px;
  min-width: 0;
  color: inherit;
  text-align: left;
  cursor: inherit;
  scroll-margin-block: calc(var(--proxy-head-h, 120px) + 8px) 24px;
}
/* A node reached with the keyboard also clears the selection bar. */
.page.proxies .batch-bandwidth-bar ~ .group .node-select {
  scroll-margin-block: calc(var(--proxy-head-h, 120px) + 80px) 128px;
}
/* The whole cell answers; the buttons on it sit above. */
.page.proxies .node-select::before {
  content: '';
  position: absolute;
  inset: 0;
}
.page.proxies .node > :not(.node-select) {
  position: relative;
  z-index: 1;
}
.page.proxies .node > .node-check {
  flex: none;
  margin-left: 4px;
  color: var(--accent-ink);
  pointer-events: none;
}
.page.proxies .node-select:focus-visible {
  outline: none;
}
.page.proxies .node-select:focus-visible::before {
  border-radius: var(--radius-sm);
  outline: 2px solid var(--accent-ring);
  outline-offset: -3px;
}
/* The head gives way first, so a name that does not fit loses its middle and keeps its number. */
.page.proxies .node-name {
  display: flex;
  align-items: baseline;
  max-width: 100%;
  overflow: hidden;
  color: var(--text);
  font-size: var(--type-body);
  font-weight: 600;
  line-height: 1.35;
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
.page.proxies .node:is(.selected, .batch-selected) .node-name {
  color: var(--accent-ink);
}
.page.proxies .node.failed-node:not(.selected) .node-name {
  color: var(--text-3);
}
.page.proxies .node.failed-node:not(.selected) .node-flag {
  opacity: 0.45;
}
.page.proxies .node-recent,
.page.proxies .node-rank {
  margin-right: 6px;
  color: var(--text-3);
  font-size: var(--type-caption);
  font-weight: 500;
}
.page.proxies .node-meta {
  display: flex;
  align-items: center;
  max-width: 100%;
  min-width: 0;
  overflow: hidden;
  color: var(--text-3);
  font-size: var(--type-footnote);
  line-height: 1.3;
  white-space: nowrap;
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
  color: inherit;
}
/* Entries that are groups themselves carry the group's sign. */
.page.proxies .node-select:has(> .node-flag) {
  padding-left: 32px;
}
.page.proxies .node-flag {
  position: absolute;
  top: 50%;
  left: 16px;
  transform: translateY(-50%);
}

/* ───────────── What sits beside the name ───────────── */
.page.proxies .node .delay {
  position: relative;
  justify-content: flex-end;
  min-width: 46px;
  height: 26px;
  border-radius: var(--radius-xs);
  color: var(--text-3);
  font-family: var(--font);
  font-size: var(--type-footnote);
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
.page.proxies .node .delay.good {
  color: var(--good-ink);
}
.page.proxies .node .delay.fair {
  color: var(--fair-ink);
}
.page.proxies .node .delay:is(.poor, .fail) {
  color: var(--poor-ink);
}
.page.proxies .node .delay:hover:not(:disabled) {
  text-decoration: underline;
  text-underline-offset: 3px;
}
.page.proxies .node .delay.untested:hover:not(:disabled) {
  color: var(--accent-ink);
}
.page.proxies .node .delay:disabled {
  cursor: default;
}
.page.proxies .node :is(.node-fav, .node-insecure, .node-open-auto, .node-more) {
  flex: none;
  width: 24px;
  height: 26px;
  color: var(--text-3);
}
.page.proxies .node .node-fav.active {
  color: var(--accent-ink);
}
.page.proxies .node .node-insecure {
  color: var(--fair-ink);
}
.page.proxies .node-switching-state {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 6px;
  color: var(--text-2);
  font-size: var(--type-footnote);
}
/* Secondary actions wait for hover or focus and keep their place, so nothing shifts. */
@media (hover: hover) {
  .page.proxies .node :is(.node-fav:not(.active), .node-open-auto, .delay.untested:not(.busy)) {
    opacity: 0;
  }
  .page.proxies .node:is(:hover, :focus-within) :is(.node-fav, .node-open-auto, .delay.untested:not(.busy)) {
    opacity: 1;
  }
  .page.proxies .node:is(:hover, :focus-within) .delay.untested:not(.busy):disabled {
    opacity: 0.4;
  }
  /* Until then the button of a group entry takes no room, which leaves it to the entry's target. */
  .page.proxies:not(.touch-device) .nodes:not(.list) .node:not(:hover, :focus-within) > .node-open-auto {
    margin-left: -28px;
  }
}
/* Tablets and other wide touch screens never need hover to reach them. */
.page.proxies.touch-device .node :is(.node-open-auto, .delay.untested:not(.busy):not(:disabled)) {
  opacity: 1;
}
.page.proxies.touch-device :is(.head-actions, .group-head-controls) .icon-btn::after {
  content: '';
  position: absolute;
  inset: -5px -2px;
}
.page.proxies.touch-device .group-head-controls {
  gap: 4px;
}
.page.proxies.touch-device .node > button:not(.node-select)::after {
  content: '';
  position: absolute;
  inset: -9px -4px;
}
/* The sheet of a group entry opens the group, which leaves its name the room. */
.shell:not(.compact) .page.proxies.touch-device .node > .node-open-auto {
  display: none;
}
.shell:not(.compact) .page.proxies.touch-device .node .node-more {
  width: 36px;
  height: var(--touch-min);
}
.compact .page.proxies .node {
  padding: 0 8px 0 16px;
}
.compact .page.proxies .node .node-more {
  width: 36px;
  height: var(--touch-min);
}
.compact .page.proxies .node > button:not(.node-select)::after {
  content: '';
  position: absolute;
  inset: calc((100% - var(--touch-min)) / 2) 0;
}
.compact .page.proxies .node > .node-more:not(.node-select)::after {
  inset-inline: -4px;
}
.compact .page.proxies .node .node-insecure {
  width: 32px;
}

/* List view: name, source and latency on one line. */
.page.proxies .nodes.list .node-select {
  flex-direction: row;
  align-items: center;
  justify-content: flex-start;
  gap: 16px;
}
.page.proxies .nodes.list .node-name {
  flex: 1 1 0;
}
.page.proxies .nodes.list .node-meta {
  flex: 0 1 auto;
  max-width: 34%;
  margin-right: 8px;
}
.page.proxies .nodes.list .node .delay {
  min-width: 64px;
}
/* Latency keeps its column whether or not the row carries the check mark. */
.page.proxies .nodes.list .node:not(:has(> .node-check)) {
  padding-right: 40px;
}

/* Long names get the full width of the cell; source, latency and actions share the line below. */
.page.proxies .nodes.stacked .node {
  align-items: flex-end;
  padding-bottom: 6px;
}
.page.proxies .nodes.stacked .node-select {
  justify-content: flex-end;
}
.page.proxies .nodes.stacked .node-name {
  position: absolute;
  top: 9px;
  left: 16px;
  right: 16px;
}
.page.proxies .nodes.stacked .node-select:has(> .node-flag) .node-name {
  left: 48px;
}
.page.proxies .nodes.stacked .node:has(> .node-check) .node-name {
  right: 38px;
}
.page.proxies .nodes.stacked .node > .node-check {
  position: absolute;
  top: 11px;
  right: 14px;
}
.page.proxies .nodes.stacked .node-name-tail {
  max-width: 64%;
}
.page.proxies .nodes.stacked .node-meta {
  line-height: 20px;
}
.page.proxies .nodes.stacked .node > button:not(.node-select) {
  height: 20px;
}
/* A tablet's ··· button stands beside both lines. */
.shell:not(.compact) .page.proxies.touch-device .nodes.stacked .node {
  padding-right: 8px;
}
.shell:not(.compact) .page.proxies.touch-device .nodes.stacked .node .node-more {
  align-self: center;
  height: var(--touch-min);
  margin-bottom: -6px;
}
.shell:not(.compact) .page.proxies.touch-device .nodes.stacked .node .delay::after {
  inset-block: calc((100% - var(--touch-min)) / 2);
}
.shell:not(.compact) .page.proxies.touch-device .nodes.stacked .node-name {
  right: 48px;
}
.shell:not(.compact) .page.proxies.touch-device .nodes.stacked .node:has(> .node-check) .node-name {
  right: 70px;
}
.shell:not(.compact) .page.proxies.touch-device .nodes.stacked .node > .node-check {
  right: 48px;
}
.compact .page.proxies .nodes.stacked .node {
  padding-bottom: 9px;
}
.compact .page.proxies .nodes.stacked .node-name {
  top: 12px;
}
.compact .page.proxies .nodes.stacked .node > .node-check {
  top: 14px;
}
.compact .page.proxies .nodes.stacked .node .node-more {
  height: 20px;
}

/* Two columns on a phone: the measured latency takes the place of the caption. */
.compact .page.proxies .nodes.dense .node {
  gap: 0;
  padding: 0 4px 9px 12px;
}
.compact .page.proxies .nodes.dense .node-name {
  left: 12px;
  right: 12px;
  font-size: var(--type-secondary);
}
.compact .page.proxies .nodes.dense .node:has(> .node-check) .node-name {
  right: 32px;
}
.compact .page.proxies .nodes.dense .node > .node-check {
  right: 12px;
}
.compact .page.proxies .nodes.dense .node-select:has(> .node-flag) {
  padding-left: 0;
}
.compact .page.proxies .nodes.dense .node-select:has(> .node-flag) .node-name {
  left: 36px;
}
.compact .page.proxies .nodes.dense .node-flag {
  top: 15px;
  left: 14px;
  transform: none;
  zoom: 0.85;
}
.compact .page.proxies .nodes.dense .node-name-tail {
  max-width: 48%;
}
.compact .page.proxies .nodes.dense .node .delay {
  order: -1;
  justify-content: flex-start;
  min-width: var(--touch-min);
  margin-right: auto;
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
.proxy-group-url summary {
  padding-block: 6px;
  color: var(--text-2);
  font-size: var(--type-footnote);
  cursor: pointer;
}
.proxy-group-url-row {
  display: grid;
  grid-template-columns: minmax(120px, 160px) minmax(0, 1fr);
  gap: 8px;
  margin-top: 6px;
}
@media (max-width: 560px) {
  .proxy-group-url-row {
    grid-template-columns: minmax(0, 1fr);
  }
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

@keyframes proxy-locate {
  0%,
  45% {
    background: color-mix(in srgb, var(--accent) 24%, var(--surface));
  }
}

@media (prefers-reduced-motion: reduce) {
  .page.proxies .node.located {
    animation: none;
    background: color-mix(in srgb, var(--accent) 24%, var(--surface));
  }
  .page.proxies .node,
  .page.proxies .test-progress-fill {
    transition: none;
  }
}
</style>

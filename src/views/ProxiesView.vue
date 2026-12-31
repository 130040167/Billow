<script setup lang="ts">import { locale, t, tr } from '../lib/i18n'

import { computed, defineAsyncComponent, defineComponent, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import ContextMenu from '../components/ContextMenu.vue'
import EmptyState from '../components/EmptyState.vue'
import GroupChoice from '../components/GroupChoice.vue'
import GroupMark from '../components/GroupMark.vue'
import HighlightText from '../components/HighlightText.vue'
import LatencySparkline, { formatDelayHistoryTitle } from '../components/LatencySparkline.vue'
import NodeNameParts from '../components/NodeNameParts.vue'
import { nodeNameLayout, splitNodeName, type NameParts } from '../lib/ui/nodeName'
import PageHeader from '../components/PageHeader.vue'
import ProxyNodeGrid from '../components/ProxyNodeGrid.vue'
import RegionFlag from '../components/RegionFlag.vue'
import Icon from '../components/Icon.vue'
import Menu, { type MenuInfo, type MenuItem } from '../components/Menu.vue'
import Modal from '../components/Modal.vue'
import Segmented from '../components/Segmented.vue'
import SelectField from '../components/SelectField.vue'
import Toggle from '../components/Toggle.vue'
import { canPickNode, compareText, delayText, delayTone, formatRelative, groupStrategy, groupTypeLabel, isInfoNode, isSmartGroup, listedGroups, parseSubscriptionInfo, protocolLabel, protocolSearchTerms, rowProtocol, type SubscriptionInfo } from '../lib/format'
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
import { registerLayer } from '../lib/ui/focus'
import { choiceInfo, choiceTitle, groupChoice } from '../lib/ui/groupChoice'
import { useLongPress } from '../lib/ui/longPress'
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
 * Sorting, layout, test method and filters live in one 显示 menu: a popover next to its
 * button on desktop, the shared bottom sheet on phones. It is a transient layer, so it
 * always starts closed.
 */
const displayOpen = ref(false)
const displayAnchorEl = ref<HTMLElement | null>(null)
const displayTriggerEl = ref<HTMLButtonElement | null>(null)
const displayPanelEl = ref<HTMLElement | null>(null)
/** The popover brings its own frame; this adds no markup around it. */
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
/** Expose the horizontal region filter strip below the toolbar only when >= 2 regions exist (R8). */
const showRegionStrip = computed(() => regionFilters.value.length >= 2)
const regionBarEl = ref<HTMLElement | null>(null)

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
const activeQuickFilter = computed(() =>
  activeTag.value ? (quickFilters.value.find((chip) => chip.id === activeTag.value) ?? null) : null,
)
const activeRegionFilter = computed(() =>
  activeRegion.value ? (regionFilters.value.find((region) => region.id === activeRegion.value) ?? null) : null,
)
// Leave the filter inventories lazy until the panel opens or a selection needs validation.
watch([activeTag, activeQuickFilter], ([id, chip]) => {
  if (id && !chip) activeTag.value = null
})
watch([activeRegion, activeRegionFilter], ([id, region]) => {
  if (id && !region) activeRegion.value = null
})
watch(() => favoritesOnly.value && !favoriteCount.value, (empty) => {
  if (empty) favoritesOnly.value = false
})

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
  quickFilters.value.length > 0 || (!showRegionStrip.value && regionFilters.value.length > 0) || favoriteCount.value > 0 ||
  failedNodeCount.value > 0 || insecureNodeCount.value > 0 || autoHiddenCount.value > 0 || activeRegion.value !== null,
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
  const barBottom = wasOpen ? toolbarEl.value?.getBoundingClientRect().bottom ?? 0 : 0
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
const jumpOptions = computed(() =>
  groups.value.map(({ name, icon, group_type }) => ({
    value: name,
    label: name,
    groupName: name,
    groupIcon: icon,
    groupType: group_type,
  })),
)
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

function nodeDelayTitle(node: NodeItem): string {
  const base = canTest.value
    ? nodeDelayKind(node) === 'tcping' && nodeDelay(node)
      ? tr('TCPing 握手延迟：{0}', { 0: nodeDelay(node) })
      : tr('测试延迟')
    : tr('连接后才能测速')
  const history = formatDelayHistoryTitle(store.nodeDelaySamples(node.name))
  return history ? `${base} · ${history}` : base
}

/** What each header shows. The key redraws a header whose own group did not change, only one it leads through. */
const groupChoices = computed(() => {
  const source = {
    index: store.nodeIndex.value,
    results: store.testResults.value,
    times: store.testTimes.value,
    connected: snap.value.connected,
  }
  return new Map(groups.value.map((group) => {
    const choice = groupChoice(group, source)
    return [group.name, { choice, key: `${choiceTitle(group, choice)}\0${choice.failed}` }]
  }))
})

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
  // A bandwidth test costs real traffic: only ever add nodes that search and filters leave on the page.
  const current = currentManualGroup()?.name
  const preferred =
    groups.value.find((item) => isOpen(item.name) && probeTargets(item).length > 0) ??
    groups.value.find((item) => item.name === current) ??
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
  const targetGroup = groupName ?? currentManualGroup()?.name ?? groups.value[0]?.name ?? ''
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
    let untested = 0
    let best: { node: NodeItem; delay: number } | null = null
    const speeds = { good: 0, fair: 0, poor: 0 }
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
      if (delay == null) {
        untested++
        continue
      }
      ok++
      const tone = delayTone(delay, false)
      speeds[tone === 'good' || tone === 'fair' ? tone : 'poor']++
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
    const spreadParts = ([
      { tone: 'good', count: speeds.good },
      { tone: 'fair', count: speeds.fair },
      { tone: 'poor', count: speeds.poor },
      { tone: 'failed', count: failed },
      { tone: 'untested', count: untested },
    ] as const).filter((part) => part.count > 0)
    return [group.name, {
      latest: latest || null, retry, longNames, speeds, spreadParts,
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
    store.isFavoriteNode(group.name, node.name) ? tr('已收藏') : '',
    groupStrategy(group.group_type)?.ordered ? tr('优先级 {0}', { 0: rankOf(group, node) }) : '',
    node.name,
    auto ? `${groupTypeLabel(auto)} ${viaText(node)}` : metaTitle(node),
  ].filter(Boolean).join(', ')
}

function copyNodeName(node: NodeItem) {
  void store.copyText(node.name, tr('已复制节点名称：{0}', { 0: node.name }))
}

const ctxMenu = ref<{ x: number; y: number; items: MenuItem[]; info?: MenuInfo[]; group: NodeGroup; node: NodeItem | null } | null>(null)
const shareNodeName = ref<string | null>(null)
const mobileSheetTarget = ref<{ group: NodeGroup; node: NodeItem } | null>(null)
const mobileSheetHistory = computed(() =>
  mobileSheetTarget.value ? store.nodeDelaySamples(mobileSheetTarget.value.node.name) : [],
)

/** Desktop hover / keyboard-focus latency trend popover (R8, R11); zero DOM cost inside virtual rows. */
const hoveredHistory = ref<{ name: string; top: number; left: number; placement: 'above' | 'below' } | null>(null)
const hoveredHistorySamples = computed(() =>
  hoveredHistory.value ? store.nodeDelaySamples(hoveredHistory.value.name) : [],
)
const showHoveredHistory = computed(
  () => !touchInteractions.value && Boolean(hoveredHistory.value) && hoveredHistorySamples.value.length >= 2,
)

function showNodeHistoryPopover(event: MouseEvent | FocusEvent, nodeName: string) {
  if (touchInteractions.value) return
  if (store.nodeDelaySamples(nodeName).length < 2) {
    if (hoveredHistory.value?.name === nodeName) hoveredHistory.value = null
    return
  }
  const target = event.currentTarget as HTMLElement | null
  if (!target) return
  const rect = target.getBoundingClientRect()
  const viewportW = typeof window !== 'undefined' ? window.innerWidth : 1280
  const popWidth = 256
  const left = Math.min(Math.max(12, rect.left + rect.width / 2 - popWidth / 2), Math.max(12, viewportW - popWidth - 12))
  const placeAbove = rect.top > 96
  const top = placeAbove ? Math.max(8, rect.top - 8) : rect.bottom + 8
  hoveredHistory.value = { name: nodeName, top, left, placement: placeAbove ? 'above' : 'below' }
}

function hideNodeHistoryPopover(event: MouseEvent | FocusEvent, nodeName: string) {
  if (event instanceof FocusEvent) {
    const container = event.currentTarget as HTMLElement | null
    const next = event.relatedTarget
    if (next instanceof Node && container?.contains(next)) return
  }
  if (hoveredHistory.value?.name === nodeName) hoveredHistory.value = null
}

function clearNodeHistoryPopover() {
  if (hoveredHistory.value) hoveredHistory.value = null
}

/** Touch layouts open the node sheet on a long press; the buttons inside a row keep their own taps. */
const nodePress = useLongPress<{ group: NodeGroup; node: NodeItem }>(
  ({ group, node }) => openMobileNodeSheet(group, node),
  { enabled: () => touchInteractions.value, ignore: '.delay, .node-fav, .node-more, .node-open-auto, .node-insecure' },
)

function openNodeDetail(node: NodeItem) {
  shareNodeName.value = node.name
}

function openMobileNodeSheet(group: NodeGroup, node: NodeItem) {
  mobileSheetTarget.value = { group, node }
}

/** The finger lifts over the open sheet; its emulated click would pick an option there or close it. */
function onNodeTouchEnd(event: TouchEvent) {
  if (nodePress.consumeClick()) event.preventDefault()
}

function onNodeSelectClick(group: NodeGroup, node: NodeItem) {
  if (nodePress.consumeClick()) return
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

/** The server in use, group type, size, health and last test: facts that do not need a place in the header. */
function groupMenuInfo(group: NodeGroup): MenuInfo[] {
  const { speeds } = groupStats.value.get(group.name)!
  const health = groupHealthStats(group)
  const testedAt = groupTestedAt(group)
  const text = [
    groupTypeLabel(group),
    group.fixed ? tr('已固定') : '',
    tr('{0} 个节点', { 0: group.nodes.length }),
    health ? tr('可用 {0}/{1}', { 0: health.ok, 1: health.tested }) : '',
    testedAt ? `${tr('测速')} ${formatRelative(testedAt)}` : '',
  ].filter(Boolean).join(' · ')
  const spread = [
    speeds.good ? tr('300 ms 内 {0} 个', { 0: speeds.good }) : '',
    speeds.fair ? tr('300–800 ms {0} 个', { 0: speeds.fair }) : '',
    speeds.poor ? tr('800 ms 以上 {0} 个', { 0: speeds.poor }) : '',
  ].filter(Boolean).join(' · ')
  return [
    ...choiceInfo(group, groupChoices.value.get(group.name)!.choice),
    { id: 'status', text },
    ...(spread ? [{ id: 'spread', text: spread }] : []),
  ]
}

function groupMenuItems(group: NodeGroup): MenuItem[] {
  const targets = probeTargets(group)
  const failed = groupFailedCount(group)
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
      reason: offline ?? (selecting ? tr('切换中') : best ? undefined : groupHealthStats(group)?.ok ? tr('已是最快') : tr('尚未测速')),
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
  if (targets.length > 0) {
    items.push({
      id: 'batch-bandwidth',
      label: tr('该组批量带宽测速'),
      icon: 'url-test',
      disabled: !kernelRunning.value,
      reason: offline,
      groupLabel: probeOffNote.value,
      divider: true,
      testId: `group-batch-bandwidth-${group.name}`,
    })
    items.push(probeMenuItem())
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
  ctxMenu.value = { x: event.clientX, y: event.clientY, items: groupMenuItems(group), info: groupMenuInfo(group), group, node: null }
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

/** Gap between the sticky toolbar and a located group header or node. */
const TOOLBAR_GAP = 12
const DEFAULT_GROUP_HEAD_H = 46
const DEFAULT_COMPACT_GROUP_HEAD_H = 52

function stickyToolbarOffset(): number {
  const toolbar = toolbarEl.value
  const scroller = toolbar?.closest('.main')
  const padding = scroller ? parseFloat(getComputedStyle(scroller).scrollPaddingTop) || 0 : 0
  const inset = toolbar ? parseFloat(getComputedStyle(toolbar).top) || 0 : 0
  const height = toolbar?.getBoundingClientRect().height || toolbarHeight.value
  return Math.max(0, Math.ceil(height + inset - padding))
}

function groupHeadHeight(card: Element | null): number {
  const measured = Math.ceil(card?.querySelector<HTMLElement>('.group-head')?.getBoundingClientRect().height ?? 0)
  return measured > 0 ? measured : (props.compact ? DEFAULT_COMPACT_GROUP_HEAD_H : DEFAULT_GROUP_HEAD_H)
}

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
  // Open groups dock their sticky header flush under the toolbar; collapsed groups keep breathing room.
  const clearance = isOpen(name) ? 0 : TOOLBAR_GAP
  el.style.scrollMarginTop = `${stickyToolbarOffset() + clearance}px`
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
    const stickyOffset = stickyToolbarOffset() + (nodeEl instanceof HTMLElement ? groupHeadHeight(groupCard) : 0)
    target.style.scrollMarginTop = `${stickyOffset + TOOLBAR_GAP}px`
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

let mainScrollEl: HTMLElement | null = null
onMounted(() => {
  mainScrollEl = toolbarEl.value?.closest<HTMLElement>('.main') ?? document.querySelector<HTMLElement>('.main')
  mainScrollEl?.addEventListener('scroll', clearNodeHistoryPopover, { passive: true })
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
  toolbarHeight.value = Math.max(0, Math.floor(toolbarEl.value?.getBoundingClientRect().height ?? 0))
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
  if (item.id === 'batch-bandwidth') enterBatchBandwidthMode()
  else if (item.id === 'retest-failed') void store.retestFailedNodes()
  else if (item.id === 'clear-smart-history') void store.clearSmartHistory()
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
  const inset = 32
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
/** The group jump bar while it is being mouse-dragged. */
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

/** Left-button drag scrolls the overflowing group jump bar. */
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

watch(
  [groupPillsEl, () => groups.value.length],
  () => {
    void nextTick(() => updateScrollFade(groupPillsEl.value))
  },
  { flush: 'post' },
)

watch(
  [regionBarEl, () => regionFilters.value.length],
  () => {
    void nextTick(() => updateScrollFade(regionBarEl.value))
  },
  { flush: 'post' },
)

onBeforeUnmount(() => {
  mainScrollEl?.removeEventListener('scroll', clearNodeHistoryPopover)
  mainScrollEl = null
  hoveredHistory.value = null
  stopPillsDrag()
  clickSuppressCleanup?.()
})
</script>

<template>
  <div class="page proxies" :class="{ 'touch-device': isTouchDevice }" :style="{ '--toolbar-h': `${toolbarHeight}px` }">
    <PageHeader
      :title="tr('代理')"
      :title-hint="hiddenAutoCount ? tr('另有 {0} 个自动组由内核择优，未单独列出', { 0: hiddenAutoCount }) : undefined"
    >
      <template #actions>
        <span v-if="modeListed.length" class="sr-only">{{ tr('{0} 个代理组', { 0: modeListed.length - hiddenAutoCount }) }}</span>
        <Segmented
          v-if="(snap.active_id || snap.custom_profile_active) && (!compact || snap.node_catalog.length)"
          :model-value="snap.mode"
          :options="MODES"
          size="sm"
          :label="tr('出站模式')"
          :disabled="store.busy.mode"
          :data-testid="compact ? 'proxies-mobile-mode' : undefined"
          @update:model-value="store.setMode"
        />
        <span
          v-if="store.testing.value && store.testProgress.value.total > 0"
          class="test-progress small"
          :class="{ 'sr-only': compact }"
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
          :class="compact ? 'icon-btn' : 'btn ghost sm'"
          :title="tr('取消当前测速')"
          data-testid="cancel-node-test"
          @click="store.cancelNodeTest()"
        >
          <Icon name="x" :size="compact ? 18 : 14" />
          <span :class="{ 'sr-only': compact }">{{ tr('取消测速') }}</span>
        </button>
        <!-- Without groups there is nothing to test; the empty state below owns the next step.
             It is the page's one filled button, and only while there is a connection to test. -->
        <button
          v-else-if="canTest && snap.node_catalog.length"
          type="button"
          :class="compact ? 'icon-btn test-all-icon' : ['btn sm', kernelRunning && !batchSelectMode ? 'primary' : 'ghost']"
          :aria-describedby="!kernelRunning && offlineProbe ? 'proxy-test-hint' : undefined"
          :title="tr('测试全部节点延迟')"
          data-testid="test-all"
          @click="store.testAll()"
        >
          <Icon name="zap" :size="compact ? 18 : 15" />
          <span :class="{ 'sr-only': compact }">{{ tr('全部测速') }}</span>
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
          </button>
          <Menu
            :open="moreMenuOpen"
            :items="proxiesMoreItems"
            :label="tr('更多操作')"
            @select="onProxiesMoreSelect"
            @close="moreMenuOpen = false"
          />
        </div>
      </template>
    </PageHeader>

    <div
      v-if="!kernelRunning && snap.node_catalog.length"
      class="proxies-connect-bar"
      data-testid="proxies-connect-bar"
    >
      <span class="proxies-connect-text">{{ offlineProbe ? tr('未连接，切换节点在连接后生效') : tr('未连接，测速和切换在连接后生效') }}</span>
      <button
        type="button"
        class="link-btn"
        :disabled="store.connecting.value"
        data-testid="proxies-connect"
        @click="store.connect()"
      >{{ store.connecting.value ? tr('连接中') : t('action.connect') }}</button>
    </div>

    <div
      v-if="snap.mode === 'direct' && snap.node_catalog.length"
      class="proxies-connect-bar direct-bar"
      data-testid="proxies-direct-bar"
    >
      <span class="proxies-connect-text">{{ tr('当前为直连模式，选择的代理节点不会生效') }}</span>
      <button
        type="button"
        class="link-btn"
        :disabled="Boolean(store.busy.mode)"
        data-testid="proxies-switch-rule"
        @click="store.setMode('rule')"
      >{{ tr('切回规则模式') }}</button>
    </div>

    <div v-if="listed.length" ref="toolbarEl" class="toolbar proxies-toolbar" data-testid="proxy-toolbar">
      <div v-if="groups.length > 2" class="proxy-group-nav-row" :class="{ overflowing: groupOverflow }">
        <nav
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
              v-memo="[group, locale, compact, groupLabels, isOpen(group.name), store.focusGroup.value === group.name, store.activeTest.value?.group === group.name, currentJump === group.name, groupOverflow, !currentJump]"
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
              <GroupMark v-if="!compact" class="group-pill-mark" :name="group.name" :type="group.group_type" :icon="group.icon" :size="18" />
              <span class="group-pill-name"><NodeNameParts :parts="groupLabels.get(group.name)!" /></span>
              <span class="sr-only">{{ tr('{0} 个节点', { 0: group.nodes.length }) }}</span>
            </button>
          </div>
        </nav>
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
      <div class="search grow">
        <Icon name="search" :size="15" />
        <input v-model="query" type="search" :aria-label="tr('搜索节点、来源、协议或标签')" :placeholder="tr('名称、来源或协议')" data-testid="node-search" data-page-search />
        <span
          v-if="hasSearchOrTag && matchCount > 0"
          class="search-match-count small mono"
          data-testid="match-count"
          aria-live="polite"
        ><span class="sr-only">{{ `${tr('匹配')} ` }}</span>{{ matchCount }}<span class="sr-only">{{ ` ${tr('个节点')}` }}</span></span>
        <button v-if="query" type="button" class="icon-btn sm" :aria-label="tr('清空搜索')" data-testid="clear-search" @click="query = ''">
          <Icon name="x" :size="14" />
        </button>
      </div>
      <button
        type="button"
        class="icon-btn proxy-locate"
        :disabled="!canLocateActive"
        :title="canLocateActive ? tr('定位当前选中节点') : tr('未选择')"
        :aria-label="tr('定位当前选中节点')"
        data-testid="locate-active-node"
        @click="locateActiveNode"
      >
        <Icon name="locate" :size="compact ? 18 : 16" />
      </button>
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
          <Icon name="sliders" :size="compact ? 18 : 15" />
          <span v-if="!compact">{{ tr('显示') }}</span>
          <span v-if="activeFilters.length" class="proxy-filter-count mono" data-testid="active-filter-count">{{ activeFilters.length }}</span>
          <span v-else-if="autoHiddenCount > 0 && !showAutoHidden" class="menu-trigger-dot accent" data-testid="auto-hidden-cue" aria-hidden="true" />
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
            <div class="display-row">
              <span>{{ tr('展开全部分组') }}</span>
              <Toggle :model-value="allExpanded" :label="tr('展开全部分组')" data-testid="toggle-all" @update:model-value="toggleAll" />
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
                  v-if="!showRegionStrip && regionFilters.length"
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

      <div v-if="testAllProgressPct != null" class="test-progress-track" aria-hidden="true">
        <span class="test-progress-fill" :style="{ width: `${testAllProgressPct}%` }" />
      </div>
    </div>

    <div
      v-if="listed.length && showRegionStrip"
      class="proxy-region-bar-wrap"
      data-testid="proxy-region-bar"
    >
      <div
        ref="regionBarEl"
        class="proxy-region-bar"
        :class="{ dragging: draggingRow !== null && draggingRow === regionBarEl }"
        role="group"
        :aria-label="tr('按地区筛选')"
        @mousedown="onPillsMouseDown"
        @wheel="onHorizontalWheel"
        @scroll.passive="onHorizontalScroll"
      >
        <div class="proxy-region-track">
          <button
            type="button"
            class="chip-btn proxy-region-chip"
            :class="{ active: activeRegion === null }"
            :aria-pressed="activeRegion === null"
            data-testid="proxy-region-chip-all"
            @click="activeRegion = null"
          >
            <span>{{ tr('全部') }}</span>
            <span class="proxy-quick-count">{{ distinctProxies.size }}</span>
          </button>
          <button
            v-for="region in regionFilters"
            :key="region.id"
            type="button"
            class="chip-btn proxy-region-chip"
            :class="{ active: activeRegion === region.id }"
            :aria-pressed="activeRegion === region.id"
            :data-testid="`proxy-region-chip-${region.id}`"
            @click="toggleRegionFilter(region.id)"
          >
            <RegionFlag v-if="region.id !== 'OTHER'" :region="region.id" :size="15" class="region-chip-flag" />
            <Icon v-else name="globe" :size="13" class="region-chip-flag" />
            <span>{{ nodeRegionLabel(region.id) }}</span>
            <span class="proxy-quick-count">{{ region.count }}</span>
          </button>
        </div>
      </div>
    </div>

    <div
      v-if="batchSelectMode"
      class="proxies-connect-bar batch-bandwidth-bar"
      data-testid="batch-bandwidth-bar"
    >
      <span class="proxies-connect-text small">
        {{ tr('点选节点加入批量带宽测速队列 · 已选 {0} 个', { 0: batchSelected.size }) }}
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
          class="btn sm"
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
      v-memo="[group, groupChoices.get(group.name)!.key, autoNowKey, isOpen(group.name), view, compact, touchInteractions, hideFailed, showAutoGroups, insecureMarks, nodeProbe, pendingSelectByGroup[group.name], quotaShownGroups.has(group.name), needle, activeTag, activeRegion, favoritesOnly, store.favoriteNodes.value, store.focusGroup.value, locatedNodeKey, kernelRunning, offlineProbe, store.testProgress.value, store.testResults.value, store.nodeDelayHistory.value, store.activeTest.value, store.pendingTests.value.size, groupStats.get(group.name), busyKeys, store.isHomeGroupPinned(group.name), batchSelectMode, batchSelected.size, openGroupMenuName === group.name, snap.settings?.group_test_urls?.[group.name]]"
      class="card group"
      :class="{
        open: isOpen(group.name),
        located: store.focusGroup.value === group.name,
        testing: store.activeTest.value?.group === group.name || store.busy[`test:${group.name}`],
      }"
      :data-group-card="group.name"
    >
      <header class="group-head" :class="{ 'menu-open': openGroupMenuName === group.name }" @contextmenu="openGroupContextMenu($event, group)">
        <button
          type="button"
          class="group-toggle"
          :aria-expanded="isOpen(group.name)"
          :aria-controls="`group-nodes-${index}`"
          :data-testid="`group-toggle-${group.name}`"
          @click="toggle(group.name)"
        >
          <GroupMark :name="group.name" :type="group.group_type" :icon="group.icon" :size="28" />
          <!-- One line in every state: the name and what is picked in the group. The rest is in ··· and the tooltip. -->
          <span class="group-title">
            <span class="group-name">
              <strong :title="group.name"><NodeNameParts :parts="groupLabels.get(group.name)!" /></strong>
              <span class="group-count" aria-hidden="true" data-testid="group-node-count">{{ compact ? group.nodes.length : tr('{0} 个节点', { 0: group.nodes.length }) }}</span>
            </span>
            <span
              v-if="group.fixed"
              class="plain-tag fixed-tag"
              :title="tr('已固定使用 {0}，恢复自动后由组策略选择', { 0: group.fixed })"
              :data-testid="`group-fixed-${group.name}`"
            >{{ tr('已固定') }}</span>
            <span v-if="store.activeTest.value?.group === group.name" class="group-test-progress" data-testid="group-test-progress" aria-live="polite">{{ tr('已测') }} {{ store.testProgress.value.tested }}/{{ store.testProgress.value.total }}</span>
            <GroupChoice v-else-if="group.now" :group="group" :choice="groupChoices.get(group.name)!.choice" :compact="compact" data-testid="group-now" />
            <span v-else-if="group.kind === 'auto'" class="group-choice group-choice-name">{{ isSmartGroup(group) && kernelRunning ? tr('尚无使用记录') : tr('连接后显示') }}</span>
            <span v-if="isOpen(group.name) && groupHealthText(group)" class="group-health sr-only">{{ groupHealthText(group) }}</span>
            <span v-if="groupTestedAt(group)" class="group-tested sr-only">{{ tr('测速') }} {{ formatRelative(groupTestedAt(group)!) }}</span>
          </span>
        </button>
        <span
          v-if="!compact && groupStats.get(group.name)?.health"
          class="latency-spread group-spread"
          aria-hidden="true"
          data-testid="latency-spread"
          :title="groupHealthText(group)"
        >
          <span
            v-for="part in groupStats.get(group.name)!.spreadParts"
            :key="part.tone"
            :class="part.tone"
            :style="{ flex: `${part.count} 1 0` }"
          />
        </span>
        <!-- With a mouse these wait for hover or focus; phones keep only ···, whose menu starts with the test. -->
        <div class="group-head-controls">
          <button
            v-if="!compact"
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
              v-if="openGroupMenuName === group.name"
              :items="groupMenuItems(group)"
              :info="groupMenuInfo(group)"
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
        :defer-offscreen="hasSearchOrTag || open.size > 1"
        :long-names="groupStats.get(group.name)?.longNames"
        :dense="dense"
        :list="listView"
        :compact="compact"
      >
        <template v-if="groupStrategy(group.group_type) || (group.info?.length && quotaShownGroups.has(group.name))" #header>
          <p v-if="groupStrategy(group.group_type)" class="group-strategy small" data-testid="group-strategy">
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
            {{ hasSearchOrTag ? tr('没有匹配的节点') : kernelRunning ? tr('这个组没有可用节点。如果它来自代理集，请到「配置 · 代理集」检查更新状态。') : tr('连接后加载订阅源节点。') }}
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
            @mouseenter="showNodeHistoryPopover($event, node.name)"
            @mouseleave="hideNodeHistoryPopover($event, node.name)"
            @focusin="showNodeHistoryPopover($event, node.name)"
            @focusout="hideNodeHistoryPopover($event, node.name)"
            @pointerdown="nodePress.start($event, { group, node })"
            @pointermove="nodePress.move"
            @pointerup="nodePress.end"
            @pointercancel="nodePress.end"
            @pointerleave="nodePress.end"
            @touchend="onNodeTouchEnd"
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
                <Icon
                  v-if="node.selected && !isSmartGroup(group)"
                  name="check"
                  :size="13"
                  :stroke="2.5"
                  class="node-check"
                  data-testid="node-selected-check"
                />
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
            <!-- Secondary actions appear on hover or focus; phones keep them in the node sheet. -->
            <button
              v-else-if="!compact"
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
              v-if="!compact && !isNodeSwitching(group.name, node.name) && autoOf(node) && !autoOf(node)!.hidden"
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
              :title="nodeDelayTitle(node)"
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
    </section>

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
        <div
          v-if="mobileSheetHistory.length >= 2"
          class="mobile-node-history"
          data-testid="mobile-node-history"
        >
          <div class="mobile-node-history-head">
            <span class="muted small">{{ tr('延迟趋势') }}</span>
            <span class="muted small mono">{{ tr('最近 {0} 次测速', { 0: mobileSheetHistory.length }) }}</span>
          </div>
          <LatencySparkline :samples="mobileSheetHistory" show-summary />
        </div>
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
          v-if="groups.length > 0"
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

    <div
      v-if="showHoveredHistory && hoveredHistory"
      class="node-history-popover"
      :class="hoveredHistory.placement"
      :style="{ top: `${hoveredHistory.top}px`, left: `${hoveredHistory.left}px` }"
      role="status"
      data-testid="node-delay-history-popover"
      @mouseleave="clearNodeHistoryPopover"
    >
      <div class="node-history-popover-head">
        <strong class="ellipsis">{{ hoveredHistory.name }}</strong>
        <span class="muted small mono">{{ tr('最近 {0} 次测速', { 0: hoveredHistorySamples.length }) }}</span>
      </div>
      <LatencySparkline :samples="hoveredHistorySamples" show-summary />
    </div>
  </div>
</template>

<style>
/* Virtual rows are replaced by equal-height spacers. Anchoring to a recycled
   row can move the viewport a second time, beyond the freshly rendered rows. */
.main[data-page='proxies'] {
  overflow-anchor: none;
}

.page.proxies :is(.test-progress, .group-test-progress) {
  /* The mono face has no Chinese and would fall back to a serif. */
  font-family: inherit;
  font-variant-numeric: tabular-nums;
}
.page.proxies .test-progress {
  color: var(--text-3);
  font-size: var(--type-caption);
  white-space: nowrap;
}
/* 取消测速 is taller than 全部测速; the page below must not move when a test starts. */
.shell:not(.compact) .page.proxies .page-header {
  min-height: var(--control-h);
}
/* Phones keep the title, mode and actions on one line. */
.compact .page.proxies .page-header {
  gap: var(--space-2);
}
.compact .page.proxies .page-header-actions {
  gap: 0;
  max-width: none;
  margin-right: -8px;
}
.compact .page.proxies .page-header-actions .segmented {
  margin-right: var(--space-1);
}
.compact .page.proxies .page-header-actions .segment {
  min-width: var(--touch-min);
  padding-inline: 5px;
}
@media (max-width: 379px) {
  .compact .page.proxies .page-header h1 {
    font-size: 22px;
  }
}
.compact .page.proxies .page-header-actions .menu-trigger {
  min-height: var(--touch-min);
  min-width: var(--touch-min);
}
.compact .page.proxies .page-header-actions > .icon-btn {
  width: var(--touch-min);
  height: var(--touch-min);
}
.page.proxies .test-all-icon {
  color: var(--accent-ink);
}

/* Connection and routing exceptions: one line of text, then its action as a link. */
.page.proxies .proxies-connect-bar {
  display: flex;
  align-items: center;
  gap: 10px;
  min-height: 28px;
}
.page.proxies .proxies-connect-text {
  min-width: 0;
  color: var(--text-2);
  font-size: var(--type-footnote);
  /* Narrow screens: balanced lines instead of a one-word orphan (R11). */
  text-wrap: balance;
}
.page.proxies .proxies-connect-bar.direct-bar .proxies-connect-text {
  color: var(--fair-ink);
}
.page.proxies .proxies-connect-bar .link-btn {
  flex: none;
  font-size: var(--type-footnote);
}
:is(.compact .page.proxies, .page.proxies.touch-device) .proxies-connect-bar .link-btn {
  min-width: var(--touch-min);
  min-height: var(--touch-min);
}
:is(.compact .page.proxies, .page.proxies.touch-device) .proxies-connect-bar:not(.batch-bandwidth-bar) {
  gap: 4px;
  min-height: var(--touch-min);
}

/* ───────────── Sticky toolbar: search, locate and 显示, then the group jump bar ───────────── */
.page.proxies .proxies-toolbar {
  position: sticky;
  top: 0;
  z-index: 4;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  min-width: 0;
  margin: 0 calc(var(--page-pad-x) * -1);
  padding: 6px var(--page-pad-x) 8px;
  background: var(--bg);
}
.shell.chrome-macos:not(.compact) .page.proxies .proxies-toolbar {
  padding-top: 10px;
}
.compact .page.proxies .proxies-toolbar {
  top: var(--safe-top);
  gap: 4px;
  padding-block: 4px 6px;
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
.page.proxies .search-match-count {
  flex: none;
  color: var(--text-2);
  font-size: max(var(--font-min), 11px);
  font-variant-numeric: tabular-nums;
}
.page.proxies .proxy-locate {
  color: var(--text-2);
}
.page.proxies .proxies-toolbar .options-btn {
  flex: none;
  gap: 6px;
  min-width: var(--control-h);
  min-height: var(--control-h);
}
.compact .page.proxies .proxies-toolbar .options-btn {
  min-width: var(--touch-min);
  min-height: var(--touch-min);
  padding: 0 10px;
  background: transparent;
  color: var(--text-2);
}
.compact .page.proxies .proxy-locate {
  width: var(--touch-min);
  height: var(--touch-min);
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
.page.proxies .proxies-toolbar .proxy-display.filtered {
  background: var(--accent-soft);
}
.page.proxies .proxies-toolbar .proxy-display.filtered > button {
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

.page.proxies .batch-bandwidth-bar {
  justify-content: space-between;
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
/* The start button stays in reach while picking nodes further down: above the tab bar on phones. */
.compact .page.proxies .batch-bandwidth-bar {
  position: sticky;
  bottom: calc(var(--dock-clearance) - 2px);
  z-index: 4;
  order: 1;
  flex-wrap: wrap;
  padding: 8px 8px 8px 12px;
  background: linear-gradient(var(--accent-tint), var(--accent-tint)), var(--surface);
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

/* ───────────── Group jump bar: icon capsules with crisp active pill (R1, R8) ───────────── */
.page.proxies .proxy-group-nav-row {
  display: flex;
  flex: 1 1 100%;
  align-items: center;
  gap: 8px;
  width: 100%;
  min-width: 0;
  max-width: 100%;
}
.page.proxies .proxy-group-nav-row.overflowing {
  gap: 10px;
}
.page.proxies .group-pills::-webkit-scrollbar,
.page.proxies .proxy-region-bar::-webkit-scrollbar {
  display: none;
}
.page.proxies :is(.group-pills, .proxy-region-bar).dragging,
.page.proxies :is(.group-pills, .proxy-region-bar).dragging * {
  cursor: grabbing;
  user-select: none;
}
.page.proxies :is(.group-pills, .proxy-region-bar)[data-fade='right'] {
  mask-image: linear-gradient(to right, #000 calc(100% - 28px), transparent);
  -webkit-mask-image: linear-gradient(to right, #000 calc(100% - 28px), transparent);
}
.page.proxies :is(.group-pills, .proxy-region-bar)[data-fade='left'] {
  mask-image: linear-gradient(to left, #000 calc(100% - 24px), transparent);
  -webkit-mask-image: linear-gradient(to left, #000 calc(100% - 24px), transparent);
}
.page.proxies :is(.group-pills, .proxy-region-bar)[data-fade='both'] {
  mask-image: linear-gradient(to right, transparent, #000 20px, #000 calc(100% - 28px), transparent);
  -webkit-mask-image: linear-gradient(to right, transparent, #000 20px, #000 calc(100% - 28px), transparent);
}
.page.proxies .proxy-group-nav-row .group-pills {
  flex: 1 1 0;
  position: relative;
  display: flex;
  align-items: center;
  width: 0;
  min-width: 0;
  margin: 0;
  padding: 0;
  overflow-x: auto;
  overscroll-behavior-x: contain;
  touch-action: pan-x;
  scrollbar-width: none;
  user-select: none;
  -webkit-user-select: none;
}
.page.proxies .proxy-group-nav-row.overflowing .group-pills::after {
  content: '';
  flex: 0 0 24px;
}
.page.proxies .group-pills-track {
  display: flex;
  flex: none;
  align-items: center;
  gap: 6px;
  padding-block: 1px;
  width: max-content;
}
.shell:not(.compact) .page.proxies :is(.group-pills, .proxy-region-bar):not([data-fade='none']) {
  cursor: grab;
}
.page.proxies .group-jump-all {
  position: relative;
  flex: none;
  gap: 2px;
  height: var(--control-h);
  padding: 0 8px 0 12px;
  border: 0;
  background: transparent;
  box-shadow: none;
  color: var(--text-2);
  font-size: var(--type-secondary);
}
.page.proxies .group-jump-all::before {
  content: '';
  position: absolute;
  left: 0;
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
.page.proxies .group-pill {
  display: inline-flex;
  flex: none;
  align-items: center;
  justify-content: center;
  gap: 6px;
  min-height: var(--control-h-sm);
  padding: 0 11px 0 7px;
  border: 1px solid var(--card-border-subtle);
  border-radius: var(--radius-pill);
  background: var(--surface);
  color: var(--text-2);
  font-size: var(--type-secondary);
  font-weight: 520;
  white-space: nowrap;
  -webkit-tap-highlight-color: transparent;
  transition: background var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.page.proxies .group-pill-mark {
  flex: none;
  border-radius: 999px;
}
.page.proxies .group-pill:focus-visible {
  outline-offset: -2px;
}
.page.proxies .group-pill:hover {
  border-color: var(--border-input);
  background: var(--hover);
  color: var(--text);
}
.page.proxies .group-pill:is([aria-current], .focused) {
  border-color: var(--accent-border);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font-weight: 620;
}
.page.proxies .group-pill.testing {
  border-color: var(--accent-border);
  color: var(--accent-ink);
}
.page.proxies .group-pill-name {
  display: flex;
  align-items: baseline;
  max-width: 160px;
  overflow: hidden;
  padding-block: 4px;
  text-overflow: ellipsis;
}
.compact .page.proxies .group-pill {
  min-width: var(--touch-min);
  min-height: var(--touch-min);
  padding: 6px 0;
  border: 0;
  border-radius: 0;
  background: transparent;
}
.compact .page.proxies .group-pill:hover,
.compact .page.proxies .group-pill:is([aria-current], .focused) {
  border-color: transparent;
  background: transparent;
}
.compact .page.proxies .group-pill .group-pill-name {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 28px;
  padding: 0 11px;
  border: 1px solid var(--card-border-subtle);
  border-radius: var(--radius-pill);
  background: var(--surface);
  color: var(--text-2);
  font-size: var(--text-sm);
  transition: background var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.compact .page.proxies .group-pill:is([aria-current], .focused) .group-pill-name {
  border-color: var(--accent-border);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font-weight: 620;
}

/* ───────────── Exposed horizontal region filter strip below toolbar (R8) ───────────── */
.page.proxies .proxy-region-bar-wrap {
  min-width: 0;
  margin-top: -2px;
}
.page.proxies .proxy-region-bar {
  position: relative;
  display: flex;
  align-items: center;
  width: 100%;
  min-width: 0;
  overflow-x: auto;
  overscroll-behavior-x: contain;
  touch-action: pan-x;
  scrollbar-width: none;
  user-select: none;
  -webkit-user-select: none;
}
.page.proxies .proxy-region-track {
  display: flex;
  flex: none;
  align-items: center;
  gap: 6px;
  padding-block: 1px;
  width: max-content;
}
.page.proxies .proxy-region-chip {
  display: inline-flex;
  flex: none;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 10px;
  border: 1px solid var(--card-border-subtle);
  border-radius: var(--radius-pill);
  background: var(--surface);
  color: var(--text-2);
  font-size: var(--type-caption);
  font-weight: 520;
  white-space: nowrap;
  transition: background var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}
.page.proxies .proxy-region-chip:hover {
  border-color: var(--border-input);
  background: var(--hover);
  color: var(--text);
}
.page.proxies .proxy-region-chip.active {
  border-color: var(--accent-border);
  background: var(--accent-soft);
  color: var(--accent-ink);
  font-weight: 620;
}
.page.proxies .region-chip-flag {
  flex: none;
  border-radius: 2px;
}
:is(.compact .page.proxies, .page.proxies.touch-device) .proxy-region-chip {
  min-height: var(--touch-min);
  padding: 0 12px;
  font-size: var(--type-footnote);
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

/* Wide panels hold the jump bar and the search in one row, so the servers start higher. */
@container main (min-width: 860px) {
  .shell:not(.compact) .page.proxies .proxies-toolbar .proxy-group-nav-row {
    flex: 1 1 0;
    width: auto;
  }
  .shell:not(.compact) .page.proxies .proxies-toolbar:has(> .proxy-group-nav-row) .search {
    flex: 0 1 250px;
  }
}
.compact .page.proxies .proxy-group-nav-row {
  order: 1;
}

/* Every group is a card of its own; its servers are outlined cells inside it. */
.page.proxies .group {
  padding: 0;
  border: 1px solid var(--card-border-subtle);
  border-radius: var(--radius-card);
  background: var(--surface);
  overflow: visible;
}
.page.proxies .group.located {
  animation: proxy-locate 1.6s var(--ease) both;
}

.page.proxies {
  gap: 8px;
}

.page.proxies .group-head {
  position: relative;
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 46px;
  padding: 0 10px 0 12px;
  border-radius: inherit;
  background: var(--surface);
  transition: background var(--dur-fast) var(--ease);
}
/* The header keeps its minimum height even when the browser skips its
   off-screen contents. An open menu needs to paint beyond those bounds. */
.page.proxies .group-head:not(.menu-open) {
  content-visibility: auto;
}
@media (hover: hover) {
  .page.proxies .group:not(.open) .group-head:hover {
    background: color-mix(in srgb, var(--text) 3%, var(--surface));
  }
}
/* Open group headers stick cleanly below the toolbar for long-list context (R3). */
.page.proxies .group.open .group-head {
  position: sticky;
  top: var(--toolbar-h);
  z-index: 3;
  background: var(--surface);
  border-radius: var(--radius-card) var(--radius-card) 0 0;
  box-shadow: inset 0 -1px var(--separator);
}
.page.proxies .group.open .group-head.menu-open {
  z-index: var(--z-menu);
}
.compact .page.proxies .group.open .group-head {
  top: calc(var(--safe-top) + var(--toolbar-h));
}
.page.proxies .group.open .node,
.page.proxies .group.open .node-select {
  scroll-margin-top: calc(var(--toolbar-h) + 54px);
}
.compact .page.proxies .group.open .node,
.compact .page.proxies .group.open .node-select {
  scroll-margin-top: calc(var(--safe-top) + var(--toolbar-h) + 60px);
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
  min-height: 44px;
  padding: 0 4px;
  border: 0;
  border-radius: var(--radius-control);
  background: transparent;
  color: inherit;
  text-align: left;
  transition: opacity var(--dur-fast) var(--ease);
}
.page.proxies .group-toggle:active {
  opacity: 0.78;
}
.page.proxies .group-toggle:focus-visible {
  outline: 1.5px solid color-mix(in srgb, var(--accent-ring) 70%, transparent);
  outline-offset: -1px;
}
/* The name keeps its room; the pick at the end of the line gives way first (.group-choice in components.css). */
.page.proxies .group-title {
  display: flex;
  flex: 1;
  align-items: center;
  gap: 12px;
  min-width: 0;
}
.page.proxies .group-name {
  display: flex;
  flex: 0 1 auto;
  flex-wrap: nowrap;
  align-items: center;
  gap: 8px;
  min-width: 0;
  margin-right: auto;
}
.page.proxies .group-name strong {
  display: flex;
  align-items: baseline;
  min-width: 0;
  overflow: hidden;
  color: var(--text);
  font-size: var(--type-title-3);
  font-weight: 620;
  letter-spacing: -0.012em;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.page.proxies .group-count {
  display: inline;
  flex: none;
  color: var(--text-3);
  font-size: max(var(--font-min), 11.5px);
  font-variant-numeric: tabular-nums;
}
.page.proxies .group-spread {
  flex: 0 0 60px;
  min-width: 38px;
  height: 4px;
  opacity: 0.86;
}
.page.proxies .group-test-progress {
  flex: none;
  color: var(--text-3);
  font-size: var(--type-secondary);
  font-variant-numeric: tabular-nums;
}
/* Latency is coloured text; a node's figure is also the button that measures it again. */
.page.proxies .node .delay {
  position: relative;
  display: inline-flex;
  flex: none;
  align-items: center;
  justify-content: center;
  height: 22px;
  border: 0;
  border-radius: 7px;
  background: transparent;
  color: var(--text-3);
  font-family: inherit;
  font-size: max(var(--font-min), 12px);
  font-weight: 560;
  font-variant-numeric: tabular-nums;
}
.page.proxies .node .delay {
  min-width: 50px;
  padding: 0 7px;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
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
.page.proxies .node .delay.untested {
  min-width: 28px;
  width: 28px;
  padding: 0;
}
@media (hover: hover) {
  .page.proxies .node .delay:hover:not(:disabled) {
    background: var(--hover);
  }
}
.page.proxies .node .delay.untested:is(:hover, :focus-visible):not(:disabled) {
  color: var(--accent-ink);
}
.page.proxies .node .delay:disabled {
  cursor: default;
}
.page.proxies .node .delay.untested:disabled {
  opacity: 0.4;
}
/* Secondary actions wait for hover or focus and keep their place, so nothing shifts. */
@media (hover: hover) {
  .page.proxies .node :is(.node-fav, .node-open-auto, .delay.untested:not(.busy)) {
    opacity: 0;
    transition: opacity var(--dur-fast) var(--ease), background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
  }
  .page.proxies .node:is(:hover, :focus-within) :is(.node-fav, .node-open-auto, .delay.untested:not(.busy)) {
    opacity: 1;
  }
  .page.proxies .node:is(:hover, :focus-within) .delay.untested:not(.busy):disabled {
    opacity: 0.4;
  }
  /* Group test and ··· appear cleanly on hover or focus without hiding node count or colliding with health bar. */
  .shell:not(.compact) .page.proxies:not(.touch-device) .group:not(:hover, .testing) .group-head:not(.menu-open):not(:has(:focus-visible)) :is(.group-test, .group-more) {
    opacity: 0;
  }
}
.page.proxies .group-count {
  transition: opacity var(--dur-fast) var(--ease);
}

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
.page.proxies .node-more {
  align-self: center;
  width: var(--touch-min);
  min-width: var(--touch-min);
  height: var(--touch-min);
  color: var(--text-3);
}
.mobile-node-sheet {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.mobile-node-history {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-bottom: 6px;
  padding: 10px 12px;
  border: 1px solid var(--card-border-subtle);
  border-radius: var(--radius-control);
  background: var(--surface-2);
}
.mobile-node-history-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
}
.page.proxies .node-history-popover {
  position: fixed;
  z-index: var(--z-popover);
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 220px;
  max-width: 290px;
  padding: 10px 12px;
  border: 1px solid var(--border-input);
  border-radius: var(--radius-control);
  background: var(--overlay-surface);
  box-shadow: var(--shadow-md);
  pointer-events: none;
}
.page.proxies .node-history-popover.above {
  transform: translateY(-100%);
}
.page.proxies .node-history-popover-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 10px;
  font-size: var(--type-footnote);
}
.page.proxies .node-history-popover-head strong {
  min-width: 0;
  color: var(--text);
  font-weight: 620;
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
/* Phone cards: the same line, with ··· and the arrow as 44px targets. */
.compact .page.proxies .group:not(.open) {
  overflow: clip;
}
.compact .page.proxies .group-head {
  gap: 0;
  min-height: 52px;
  padding: 0 4px 0 12px;
}
.compact .page.proxies .group.open .nodes {
  border-radius: 0 0 var(--radius-card) var(--radius-card);
  overflow: clip;
}
.compact .page.proxies .group-toggle {
  align-self: stretch;
  gap: 10px;
  padding: 0;
}
.compact .page.proxies .group-title {
  gap: 10px;
}
.compact .page.proxies .group-head-controls {
  gap: 0;
}
/* Beside 超时 a phone has no room for 已固定 and a long name; ··· says it too. */
.compact .page.proxies .fixed-tag:has(+ .group-choice.failed:not(.short)) {
  position: absolute;
  width: 1px;
  height: 1px;
  overflow: hidden;
  clip-path: inset(50%);
}
.compact .page.proxies :is(.group-more, .group-chevron) {
  width: var(--touch-min);
  height: var(--touch-min);
}
.compact .page.proxies .group-chevron {
  width: 28px;
}

/* ───────────── Nodes (row heights and gaps come from src/lib/ui/density.ts) ───────────── */
.page.proxies .nodes {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  column-gap: 8px;
  padding: 8px;
}
.compact .page.proxies .nodes.dense {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}
/* Desktop columns follow the panel, not the window: the default 1280px window has 3. */
.shell:not(.compact) .page.proxies .nodes:not(.list) {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}
@container main (min-width: 780px) {
  .shell:not(.compact) .page.proxies .nodes:not(.list) {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}
@container main (min-width: 1080px) {
  .shell:not(.compact) .page.proxies .nodes:not(.list) {
    grid-template-columns: repeat(4, minmax(0, 1fr));
  }
}
@container main (min-width: 1400px) {
  .shell:not(.compact) .page.proxies .nodes:not(.list) {
    grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
  }
}
.page.proxies .nodes.list {
  padding: 0;
  overflow: clip;
  border-radius: 0 0 var(--radius-card) var(--radius-card);
}
.page.proxies .node-grid-header {
  gap: 8px;
  padding: 4px 12px 8px;
}
.page.proxies .nodes.list > .node-grid-header {
  padding: 12px 20px 8px;
}

/* A node has a hairline edge and no fill until it is hovered, picked or switching. */
.page.proxies .node {
  position: relative;
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  padding: 0 12px;
  border: 1px solid var(--card-border-subtle);
  border-radius: 10px;
  cursor: pointer;
  transition: background var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease);
}
.page.proxies .node.locked {
  cursor: default;
}
@media (hover: hover) {
  .page.proxies .node:hover:not(.locked) {
    background: var(--hover);
  }
  .page.proxies .nodes:not(.list) .node:hover:not(.locked, .selected, .switching) {
    border-color: var(--border-input);
  }
}
.compact .page.proxies .node:active:not(.locked) {
  background: var(--hover);
}
.page.proxies .node.switching,
.page.proxies .node.selected {
  border-color: var(--accent-border);
  background: var(--accent-soft);
}
/* A full accent ring: nodes picked for a batch must not read as the node in use. */
.page.proxies .node.batch-selected {
  background: var(--accent-soft);
  box-shadow: inset 0 0 0 1px var(--accent);
}
.page.proxies .node.located {
  animation: proxy-locate 1.6s var(--ease) both;
}
.page.proxies .node.auto-hidden-node {
  opacity: 0.6;
}
@media (prefers-contrast: more), (forced-colors: active) {
  .page.proxies .node.selected {
    outline: 1px solid var(--accent);
    outline-offset: -1px;
  }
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
/* The head gives way first, so a name that does not fit loses its middle and keeps its number. */
.page.proxies .node-name {
  display: flex;
  align-items: baseline;
  max-width: 100%;
  overflow: hidden;
  color: var(--text);
  font-size: var(--type-body);
  font-weight: 500;
  line-height: 1.3;
  white-space: nowrap;
}
.page.proxies .node-name-tail {
  flex: none;
  max-width: 75%;
}
.page.proxies .node.failed-node:not(.selected) .node-name {
  color: var(--text-3);
}
.page.proxies .node.selected .node-name {
  color: var(--accent-ink);
  font-weight: 620;
}
.page.proxies .node-check {
  flex: none;
  align-self: center;
  margin-right: 4px;
  color: var(--accent-ink);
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

/* One row per node, on desktop and on phones: hairlines between rows instead of an edge around each. */
:is(.page.proxies .nodes.list, .compact .page.proxies .nodes:not(.dense)) .node {
  border-color: transparent;
}
.compact .page.proxies .nodes:not(.dense) .node:not(.selected, .switching, .batch-selected) + .node:not(.selected, .switching, .batch-selected)::before {
  content: '';
  position: absolute;
  inset: -1px 12px auto;
  height: 1px;
  background: var(--separator);
  pointer-events: none;
}
.page.proxies .nodes.list .node {
  padding: 0 14px 0 20px;
  border-radius: 0;
}
.page.proxies .nodes.list .node + .node::before {
  content: '';
  position: absolute;
  inset: 0 14px auto 20px;
  height: 1px;
  background: var(--separator);
  pointer-events: none;
}
.page.proxies .nodes.list .node-select {
  flex-direction: row;
  align-items: center;
  justify-content: flex-start;
  gap: 16px;
}
.page.proxies .nodes.list .node-name {
  flex: 1 1 0;
  min-width: 0;
}
.page.proxies .nodes.list .node-meta {
  flex: 0 1 auto;
  max-width: 30%;
  text-align: right;
}
/* One column of figures, tested or not, keeps the protocols aligned. */
.page.proxies .nodes.list .node .delay {
  justify-content: flex-end;
}
.page.proxies .nodes.list .node .delay.untested {
  width: 50px;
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
.page.proxies .node-fav:hover,
.page.proxies .node-fav.active {
  background: transparent;
  color: var(--accent-ink);
}
.page.proxies .node-insecure {
  color: var(--fair-ink);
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

/* Cards and rows with long names: the name has the full width to itself, and the source,
   protocol and controls share the line below, so latency changes cannot shift or cover it. */
.page.proxies .nodes.stacked .node {
  --node-tools: 19px;
  --node-pad: 5px;
  --name-right: 12px;
  align-items: flex-end;
  padding-bottom: var(--node-pad);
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
.page.proxies .nodes.stacked .node-select:focus-visible {
  outline: none;
}
.page.proxies .nodes.stacked .node-select:focus-visible::before {
  outline: 2px solid var(--accent-ring);
  outline-offset: -2px;
}
.page.proxies .nodes.stacked .node-meta {
  position: relative;
  line-height: var(--node-tools);
}
/* Centred in what the controls line leaves of the row. */
.page.proxies .nodes.stacked .node-name {
  position: absolute;
  inset-inline: 12px var(--name-right);
  top: calc((100% - var(--node-tools) - var(--node-pad)) / 2 + 1px);
  transform: translateY(-50%);
  align-items: center;
  line-height: 1.25;
}
.page.proxies .nodes.stacked .node-name-tail {
  max-width: 64%;
}
.page.proxies .nodes.stacked .node > :is(.node-fav, .delay, .node-insecure, .node-open-auto, .node-switching-state) {
  height: var(--node-tools);
}
.page.proxies .nodes.stacked .node > :is(.node-fav, .node-open-auto, .node-insecure) {
  width: 22px;
}
.page.proxies .nodes.stacked .node .delay {
  min-width: 0;
}
/* The figure ends where the name does. */
.page.proxies .nodes.stacked .node .delay:last-child {
  margin-right: -7px;
}

/* Touch: every control answers across 44px while the row keeps its height. */
:is(.compact .page.proxies, .page.proxies.touch-device) .node {
  gap: 4px;
  padding-right: 2px;
}
:is(.compact .page.proxies, .page.proxies.touch-device) .nodes .node .delay {
  justify-content: flex-end;
  min-width: var(--touch-min);
}
:is(.compact .page.proxies, .page.proxies.touch-device) .node :is(.delay, .node-insecure)::after {
  content: '';
  position: absolute;
  inset: calc((100% - var(--touch-min)) / 2) 0;
}
:is(.compact .page.proxies, .page.proxies.touch-device) .nodes .node .node-insecure {
  width: 28px;
}
:is(.compact .page.proxies, .page.proxies.touch-device) .node .node-insecure::after {
  inset-inline: -16px 0;
}
:is(.compact .page.proxies, .page.proxies.touch-device) .nodes.stacked .node {
  --name-right: 48px;
}
/* The controls line ends near the row's edge, so its tap areas grow upwards. */
:is(.compact .page.proxies, .page.proxies.touch-device) .nodes.stacked .node :is(.delay, .node-insecure)::after {
  top: calc(100% + var(--node-pad) - var(--touch-min));
  bottom: calc(var(--node-pad) * -1);
}
.compact .page.proxies .nodes.stacked .node {
  --node-tools: 24px;
  --node-pad: 6px;
}

/* Two columns on a phone: a measured delay replaces the caption, and the name keeps the whole width. */
.compact .page.proxies .nodes.dense .node {
  --node-tools: 28px;
  --name-right: 10px;
  justify-content: flex-end;
  gap: 0;
  padding-inline: 0;
}
.compact .page.proxies .nodes.dense .node-select {
  position: absolute;
  inset: 0;
  padding: 0 44px var(--node-pad) 10px;
}
.compact .page.proxies .nodes.dense .node:has(.node-insecure) .node-select {
  padding-right: 84px;
}
.compact .page.proxies .nodes.dense .node-name {
  left: 10px;
  font-size: var(--type-secondary);
}
.compact .page.proxies .nodes.dense .node-name-tail {
  max-width: 48%;
}
.compact .page.proxies .nodes.dense .node .delay {
  order: -1;
  z-index: 1;
  justify-content: flex-start;
  margin-right: auto;
  padding: 0 0 0 10px;
  white-space: nowrap;
}
.compact .page.proxies .nodes.dense .node .node-more {
  align-self: flex-end;
  height: var(--node-tools);
}
.compact .page.proxies .nodes.dense .node .node-more::after {
  inset: calc(100% + var(--node-pad) - var(--touch-min)) 0 calc(var(--node-pad) * -1);
}
.compact .page.proxies .nodes.dense .node .node-insecure {
  flex: 0 1 44px;
  min-width: 26px;
}
.compact .page.proxies .nodes.dense .node .node-insecure::after {
  inset-inline: 0;
}
.compact .page.proxies .nodes.dense .node-switching-state {
  margin-inline: 10px;
}

/* ───────────── Group extras: strategy hint, quota, hidden-failed note ───────────── */
.page.proxies .group-strategy {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0;
  color: var(--text-3);
  font-size: var(--type-caption);
}
.page.proxies .group-quota {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 0;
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
  height: 5px;
}
.page.proxies .group-quota-figure {
  flex: none;
  color: var(--text);
  font-weight: 620;
  font-variant-numeric: tabular-nums;
}
.page.proxies .group-quota-pct {
  flex: none;
  color: var(--text-2);
  font-variant-numeric: tabular-nums;
}
.page.proxies .group-quota-tags {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 12px;
  min-width: 0;
}
.page.proxies .group-quota .group-info-item {
  max-width: 100%;
  padding: 0;
  overflow: hidden;
  color: var(--text-3);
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
  .proxy-filter-drawer .proxy-quick-chip,
  .proxy-filter-drawer .proxy-quick-reset,
  .page.proxies .node,
  .page.proxies .node .node-fav,
  .page.proxies .node .delay,
  .page.proxies .group-pill,
  .page.proxies .proxy-region-chip,
  .page.proxies .test-progress-fill,
  .page.proxies .group-head .chevron {
    transition: none;
  }
}

/* ───────────── Tablets: 44px targets. Like on phones, 收藏 and the link to a nested group are in the ··· sheet. ───────────── */
.shell:not(.compact) .page.proxies.touch-device .node > :is(.node-fav, .node-open-auto) {
  display: none;
}
.shell:not(.compact) .page.proxies.touch-device .group-toggle {
  min-height: var(--touch-min);
}
.shell:not(.compact) .page.proxies.touch-device .group-head-controls {
  gap: 4px;
}
.shell:not(.compact) .page.proxies.touch-device .group-head-controls .icon-btn {
  min-width: var(--touch-min);
  min-height: var(--touch-min);
}
.shell:not(.compact) .page.proxies.touch-device .group-jump-all {
  min-height: var(--touch-min);
}
@media (hover: none) {
  .proxy-filter-drawer:not(.sheet) :is(.display-row, .display-disclosure) {
    min-height: var(--touch-min);
  }
  /* The switch keeps its shape; its tap area is as high as the row. */
  .proxy-filter-drawer:not(.sheet) .toggle::before {
    inset-block: calc((100% - var(--touch-min)) / 2);
  }
  .proxy-filter-drawer:not(.sheet) .segmented .segment {
    height: var(--touch-min);
  }
}
</style>

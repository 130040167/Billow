<script lang="ts">
export interface ConnectionQueryClause {
  negated: boolean
  regex: RegExp | null
  text: string
}

/**
 * Parses connection search input supporting:
 * - space-delimited AND terms
 * - exclude prefixes: `-term` or `!term`
 * - regex literals: `/pattern/` or `/pattern/i` (also `- /regex/` via `-/pattern/` or `!/pattern/`)
 */
export function parseConnectionQuery(raw: string): ConnectionQueryClause[] {
  const trimmed = raw.trim()
  if (!trimmed) return []
  const tokens = trimmed.split(/\s+/).filter(Boolean)
  const clauses: ConnectionQueryClause[] = []
  for (const token of tokens) {
    let negated = false
    let body = token
    if ((body.startsWith('-') || body.startsWith('!')) && body.length > 1) {
      negated = true
      body = body.slice(1)
    }
    const regexMatch = body.match(/^\/(.+)\/([gimsuy]*)$/)
    if (regexMatch) {
      const pattern = regexMatch[1]!
      // Strip stateful global/sticky flags so a single RegExp instance can safely test every row.
      const rawFlags = (regexMatch[2] ?? '').replace(/[gy]/g, '')
      const uniqueFlags = Array.from(new Set(rawFlags.split(''))).join('')
      const flags = uniqueFlags.includes('i') ? uniqueFlags : `${uniqueFlags}i`
      try {
        clauses.push({ negated, regex: new RegExp(pattern, flags), text: '' })
        continue
      } catch {
        // Fall through to literal matching while the user is editing an incomplete regex.
      }
    }
    clauses.push({ negated, regex: null, text: body.toLowerCase() })
  }
  return clauses
}

export function matchesConnectionQuery(haystack: string, clauses: readonly ConnectionQueryClause[]): boolean {
  if (!clauses.length) return true
  const lower = haystack.toLowerCase()
  for (const clause of clauses) {
    let hit: boolean
    if (clause.regex) {
      clause.regex.lastIndex = 0
      hit = clause.regex.test(haystack)
    } else {
      hit = lower.includes(clause.text)
    }
    if (clause.negated ? hit : !hit) return false
  }
  return true
}

export interface ConnTableMinWidthInput {
  containerWidth: number
  batchMode: boolean
  visibleCols: {
    process: boolean
    rule: boolean
    chain: boolean
    endpoints: boolean
    network: boolean
    download: boolean
    upload: boolean
    speed: boolean
    time: boolean
  }
}

const HOST_MIN_COL_WIDTH = 180

/**
 * Computes the minimum total table width in default (non-resized) adaptive mode so fixed-layout
 * columns (download/upload, optional IP/protocol, multi-select, split inspector) never crush
 * the `width: auto` host column below `HOST_MIN_COL_WIDTH`; overflow scrolls cleanly inside `.table-card`.
 */
export function computeConnTableMinWidth({ containerWidth, batchMode, visibleCols }: ConnTableMinWidthInput): number {
  const cw = containerWidth > 0 ? containerWidth : 1020
  let fixedPx = HOST_MIN_COL_WIDTH + 38 // host floor + action column
  let pct = 0
  if (batchMode) fixedPx += 34
  if (visibleCols.process && cw > 840) fixedPx += 92
  if (visibleCols.rule) {
    if (cw > 1150) pct += 0.13
    else if (cw > 656) fixedPx += 150
  }
  if (visibleCols.chain) {
    pct += cw > 656 ? 0.19 : 0.26
  }
  if (visibleCols.endpoints) fixedPx += 148
  if (visibleCols.network) fixedPx += 96
  if (visibleCols.download) fixedPx += 82
  if (visibleCols.upload) fixedPx += 82
  if (visibleCols.speed) fixedPx += 92
  if (visibleCols.time) fixedPx += cw <= 840 ? 82 : 76
  return Math.ceil(fixedPx / (1 - pct))
}
</script>

<script setup lang="ts">
import { tr } from '../lib/i18n'

import { computed, defineComponent, h, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, Teleport, Transition, watch } from 'vue'
import ChainPath from '../components/ChainPath.vue'
import ConnectionSpeed from '../components/ConnectionSpeed.vue'
import ContextMenu from '../components/ContextMenu.vue'
import EmptyState from '../components/EmptyState.vue'
import HighlightText from '../components/HighlightText.vue'
import Icon from '../components/Icon.vue'
import LargeTitleHeader from '../components/LargeTitleHeader.vue'
import type { MenuInfo, MenuItem } from '../components/Menu.vue'
import Modal from '../components/Modal.vue'
import PageToolbar from '../components/PageToolbar.vue'
import Segmented from '../components/Segmented.vue'
import {
  compareText,
  connectionRules,
  extractEndpointIp,
  formatBytes,
  formatClock,
  formatDuration,
  formatSpeed,
  isFakeIp,
  processBasename,
  smartDecisionLabel,
} from '../lib/format'
import { ruleKindLabel, ruleKindSearchText, rulePayloadLabel } from '../lib/clashKeywords'
import { useStore, type ConnectionProtocolFilter, type ConnectionRouteFilter } from '../lib/store'
import { useColumnResize } from '../lib/ui/columns'
import { useDynamicVirtualList, type DynamicHeightUpdate } from '../lib/ui/dynamicVirtual'
import { vDragScroll } from '../lib/ui/dragScroll'
import { overlayDepth, registerLayer } from '../lib/ui/focus'
import { densityRows } from '../lib/ui/density'
import { useVirtualList } from '../lib/ui/virtual'
import {
  VISUAL_RULE_TYPES,
  visualRuleSupportsNoResolve,
  type ClosedConnectionRow,
  type ConnectionRow,
  type VisualRule,
  type VisualRuleType,
} from '../lib/types'

const props = defineProps<{ compact?: boolean }>()
const store = useStore()
const snap = computed(() => store.snapshot.value)

type ConnTab = 'active' | 'closed'
type ViewMode = 'details' | 'app' | 'domain' | 'node' | 'rule'
type RouteFilter = ConnectionRouteFilter
type SortKey = 'time' | 'speed' | 'download' | 'upload' | 'host'
type AggregateSortKey = 'total' | 'count' | 'speed' | 'download' | 'upload'
type ConnColId = 'host' | 'process' | 'rule' | 'chain' | 'endpoints' | 'network' | 'download' | 'upload' | 'speed' | 'time'
type ToggleableConnColId = Exclude<ConnColId, 'host'>
const UNKNOWN_PROCESS_KEY = '__unknown__'
const CONN_VISIBLE_COLS_KEY = 'billow:conn-visible-cols'
const DEFAULT_VISIBLE_COLS: Record<ToggleableConnColId, boolean> = {
  process: true,
  rule: true,
  chain: true,
  endpoints: false,
  network: false,
  download: true,
  upload: true,
  speed: true,
  time: true,
}
const TOGGLEABLE_COL_ORDER: readonly ToggleableConnColId[] = [
  'process',
  'rule',
  'chain',
  'endpoints',
  'network',
  'download',
  'upload',
  'speed',
  'time',
]
const COL_LABELS = computed<Record<ToggleableConnColId, string>>(() => ({
  process: tr('进程'),
  rule: tr('规则'),
  chain: tr('代理链'),
  endpoints: tr('源/目标 IP'),
  network: tr('协议类型'),
  download: tr('下载'),
  upload: tr('上传'),
  speed: tr('实时速度'),
  time: tr('时长'),
}))
const SORTS: { id: SortKey; label: string }[] = [
  { id: 'time', get label() { return tr('时间') } },
  { id: 'speed', get label() { return tr('速度') } },
  { id: 'download', get label() { return tr('下载') } },
  { id: 'upload', get label() { return tr('上传') } },
  { id: 'host', get label() { return tr('主机') } },
]
const CLOSED_SORTS: { id: SortKey; label: string }[] = [
  { id: 'time', get label() { return tr('关闭时间') } },
  { id: 'download', get label() { return tr('下载') } },
  { id: 'upload', get label() { return tr('上传') } },
  { id: 'host', get label() { return tr('主机') } },
]
const AGG_SORTS: { id: AggregateSortKey; label: string }[] = [
  { id: 'total', get label() { return tr('总流量') } },
  { id: 'count', get label() { return tr('连接数') } },
  { id: 'speed', get label() { return tr('实时速率') } },
  { id: 'download', get label() { return tr('下载') } },
  { id: 'upload', get label() { return tr('上传') } },
]
const AGG_CLOSED_SORTS: { id: AggregateSortKey; label: string }[] = [
  { id: 'total', get label() { return tr('总流量') } },
  { id: 'count', get label() { return tr('连接数') } },
  { id: 'download', get label() { return tr('下载') } },
  { id: 'upload', get label() { return tr('上传') } },
]

/** Same number as --conn-row-h, which pins the rendered rows. */
const tableRow = () => densityRows.value.connection
const CARD_ROW = 92
/** Phone rows sit flush in one grouped list (hairline separators, no gap). */
const CARD_GAP = 0
const AGG_CARD_ROW = 84
const CONN_FILTERS_OPEN_KEY = 'billow:conn-filters-open'

const ConnectionDetailShell = defineComponent({
  name: 'ConnectionDetailShell',
  props: {
    open: { type: Boolean, required: true },
    compact: { type: Boolean, default: false },
    inline: { type: Boolean, default: false },
    title: { type: String, required: true },
    canPrev: { type: Boolean, default: false },
    canNext: { type: Boolean, default: false },
    positionLabel: { type: String, default: '' },
  },
  emits: ['close', 'prev', 'next', 'keydown'],
  setup(shellProps, { emit, slots }) {
    const renderAside = (layout: 'split' | 'drawer') =>
      h(
        'aside',
        {
          class: layout === 'split' ? 'conn-inspector-panel conn-inspector-split' : 'modal conn-inspector-panel',
          role: 'complementary',
          'aria-label': shellProps.title,
          tabindex: '-1',
          'data-testid': layout === 'split' ? 'connection-inspector' : undefined,
          'data-inspector-layout': layout,
          onKeydown: (event: KeyboardEvent) => emit('keydown', event),
        },
        [
          h('header', { class: 'modal-head conn-inspector-head' }, [
            h('h2', { class: 'conn-inspector-title' }, shellProps.title),
            h('div', { class: 'conn-inspector-nav' }, [
              shellProps.positionLabel
                ? h(
                    'span',
                    { class: 'muted small mono conn-inspector-pos', 'data-testid': 'inspector-position' },
                    shellProps.positionLabel,
                  )
                : null,
              h(
                'button',
                {
                  type: 'button',
                  class: 'icon-btn sm',
                  disabled: !shellProps.canPrev,
                  'aria-label': tr('上一条连接'),
                  title: tr('上一条连接 (↑)'),
                  'data-testid': 'inspector-prev',
                  onClick: () => emit('prev'),
                },
                [h(Icon, { name: 'up', size: 14 })],
              ),
              h(
                'button',
                {
                  type: 'button',
                  class: 'icon-btn sm',
                  disabled: !shellProps.canNext,
                  'aria-label': tr('下一条连接'),
                  title: tr('下一条连接 (↓)'),
                  'data-testid': 'inspector-next',
                  onClick: () => emit('next'),
                },
                [h(Icon, { name: 'down', size: 14 })],
              ),
              h(
                'button',
                {
                  type: 'button',
                  class: 'icon-btn sm',
                  'aria-label': tr('关闭'),
                  title: tr('关闭 (Esc)'),
                  'data-testid': 'inspector-close',
                  onClick: () => emit('close'),
                },
                [h(Icon, { name: 'x', size: 16 })],
              ),
            ]),
          ]),
          h('div', { class: 'modal-body' }, slots.default ? slots.default() : []),
          slots.footer ? h('footer', { class: 'modal-foot' }, slots.footer()) : null,
        ],
      )

    return () => {
      if (shellProps.compact) {
        return h(
          Modal,
          {
            open: shellProps.open,
            title: shellProps.title,
            onClose: () => emit('close'),
          },
          slots,
        )
      }
      if (shellProps.inline) {
        return shellProps.open ? renderAside('split') : null
      }
      return h(Teleport, { to: 'body' }, [
        h(Transition, { name: 'conn-inspector-slide', appear: true }, () =>
          shellProps.open
            ? h(
                'div',
                {
                  class: 'conn-inspector-layer',
                  'data-testid': 'connection-inspector',
                  'data-inspector-layout': 'drawer',
                },
                [renderAside('drawer')],
              )
            : null,
        ),
      ])
    }
  },
})

function readConnFiltersOpen(): boolean {
  try {
    return localStorage.getItem(CONN_FILTERS_OPEN_KEY) === 'true'
  } catch {
    return false
  }
}

function writeConnFiltersOpen(open: boolean) {
  try {
    localStorage.setItem(CONN_FILTERS_OPEN_KEY, open ? 'true' : 'false')
  } catch {
    /* storage unavailable */
  }
}

function readVisibleCols(): Record<ToggleableConnColId, boolean> {
  const base = { ...DEFAULT_VISIBLE_COLS }
  try {
    const raw = localStorage.getItem(CONN_VISIBLE_COLS_KEY)
    if (!raw) return base
    const parsed = JSON.parse(raw) as Record<string, unknown>
    for (const id of TOGGLEABLE_COL_ORDER) {
      if (typeof parsed[id] === 'boolean') base[id] = parsed[id] as boolean
    }
  } catch {
    /* ignore malformed preference */
  }
  return base
}

function writeVisibleCols(cols: Record<ToggleableConnColId, boolean>) {
  try {
    localStorage.setItem(CONN_VISIBLE_COLS_KEY, JSON.stringify(cols))
  } catch {
    /* storage unavailable */
  }
}

const visibleCols = reactive<Record<ToggleableConnColId, boolean>>(readVisibleCols())
const columnsMenuOpen = ref(false)
const columnsAnchorRef = ref<HTMLElement | null>(null)

function isColVisible(id: ToggleableConnColId): boolean {
  return visibleCols[id]
}

function toggleColVisible(id: ToggleableConnColId) {
  visibleCols[id] = !visibleCols[id]
  writeVisibleCols({ ...visibleCols })
}

function resetVisibleCols() {
  for (const id of TOGGLEABLE_COL_ORDER) visibleCols[id] = DEFAULT_VISIBLE_COLS[id]
  writeVisibleCols({ ...visibleCols })
}

const hasCustomVisibleCols = computed(() =>
  TOGGLEABLE_COL_ORDER.some((id) => visibleCols[id] !== DEFAULT_VISIBLE_COLS[id]),
)

const ALL_COL_IDS: readonly ConnColId[] = [
  'host',
  'process',
  'rule',
  'chain',
  'endpoints',
  'network',
  'download',
  'upload',
  'speed',
  'time',
]

const connCols = useColumnResize('connections', [
  { id: 'host', defaultWidth: 230, minWidth: 150, maxWidth: 680 },
  { id: 'process', defaultWidth: 88, minWidth: 64, maxWidth: 360 },
  { id: 'rule', defaultWidth: 136, minWidth: 84, maxWidth: 480 },
  { id: 'chain', defaultWidth: 164, minWidth: 110, maxWidth: 640 },
  { id: 'endpoints', defaultWidth: 156, minWidth: 100, maxWidth: 420 },
  { id: 'network', defaultWidth: 96, minWidth: 68, maxWidth: 220 },
  { id: 'download', defaultWidth: 84, minWidth: 68, maxWidth: 200 },
  { id: 'upload', defaultWidth: 84, minWidth: 68, maxWidth: 200 },
  { id: 'speed', defaultWidth: 92, minWidth: 74, maxWidth: 220 },
  { id: 'time', defaultWidth: 58, minWidth: 48, maxWidth: 180 },
], {
  measure: () => {
    const head = tableScroll.value
    if (!head) return {}
    return Object.fromEntries(
      ALL_COL_IDS.map((id) => [
        id,
        head.querySelector(`[data-testid="col-resize-${id}"]`)?.parentElement?.getBoundingClientRect().width ?? 0,
      ]),
    )
  },
})

/**
 * Until the user drags a divider, fluid column widths live on `<th>` (so hiding
 * `.col-process` via `@container` never shifts `<col>` indices in WebKit) while
 * the host column absorbs all remaining width.
 */
const connColStyle = (id: ConnColId) => {
  if (connCols.customized.value) return { width: `${connCols.widths[id]}px` }
  return undefined
}

const batchMode = ref(false)
const selectedConnIds = ref<Set<string>>(new Set())

const tableColSpan = computed(() => {
  let count = 2 // host + action
  if (batchMode.value) count += 1
  for (const id of TOGGLEABLE_COL_ORDER) {
    if (visibleCols[id]) count += 1
  }
  return count
})

const tableContainerWidth = ref(0)
let tableWidthObserver: ResizeObserver | null = null

const windowWidth = ref(typeof window !== 'undefined' ? window.innerWidth : 1024)
const splitInspector = computed(() => !props.compact && windowWidth.value >= 1100)

const effectiveTableContainerWidth = computed(() => {
  if (tableContainerWidth.value > 0) return tableContainerWidth.value
  const base = Math.max(360, windowWidth.value - 260)
  if (splitInspector.value && selecting.value !== null) {
    const inspectorW = Math.min(420, Math.max(340, Math.round(base * 0.34)))
    return Math.max(320, base - inspectorW)
  }
  return base
})

const connTableStyle = computed(() => {
  if (!connCols.customized.value) {
    const minW = computeConnTableMinWidth({
      containerWidth: effectiveTableContainerWidth.value,
      batchMode: batchMode.value,
      visibleCols,
    })
    return { '--conn-min-w': `${minW}px` }
  }
  let total = connCols.widths.host + 36
  if (batchMode.value) total += 34
  for (const id of TOGGLEABLE_COL_ORDER) {
    if (visibleCols[id]) total += connCols.widths[id]
  }
  return { '--conn-table-w': `${total}px` }
})

function onWindowResize() {
  if (typeof window !== 'undefined') windowWidth.value = window.innerWidth
}

function onColumnsOutsideClick(event: MouseEvent) {
  if (!columnsMenuOpen.value) return
  const target = event.target as Node | null
  if (target && columnsAnchorRef.value?.contains(target)) return
  columnsMenuOpen.value = false
}

const tab = ref<ConnTab>('active')
const viewMode = ref<ViewMode>('details')
const routeFilter = ref<RouteFilter>('all')
const protocolFilter = ref<ConnectionProtocolFilter>('all')
const activeOnly = ref(false)
const quickProcess = ref<string | null>(null)
const quickHost = ref<string | null>(null)
const quickNode = ref<string | null>(null)
const quickRule = ref<string | null>(null)
const filtersOpen = ref<boolean>(props.compact ? false : readConnFiltersOpen())
watch(
  () => props.compact,
  (compact) => {
    if (compact) filtersOpen.value = false
  },
)
const query = ref('')
const sortKey = ref<SortKey>('time')
const sortDir = ref<'asc' | 'desc'>('desc')
const aggSortKey = ref<AggregateSortKey>('total')
const aggSortDir = ref<'asc' | 'desc'>('desc')

const viewModeOptions = computed<{ id: ViewMode; label: string }[]>(() => [
  { id: 'details', label: tr('明细') },
  { id: 'app', label: tr('按应用') },
  { id: 'domain', label: tr('按域名') },
  { id: 'node', label: tr('按节点') },
  { id: 'rule', label: tr('按规则') },
])

/** Phones narrower than the group scroll it sideways; a new choice, and an outbound filter in force, stay visible. */
const scopeGroup = ref<HTMLElement | null>(null)
function revealScope(testId: string) {
  const group = scopeGroup.value
  const active = group?.querySelector<HTMLElement>(`[data-testid="${testId}"] .segment.active`)
  if (!group || !active) return
  const edge = 24
  const left = active.offsetLeft - edge
  const right = active.offsetLeft + active.offsetWidth + edge
  if (left < group.scrollLeft) group.scrollLeft = Math.max(0, left)
  else if (right > group.scrollLeft + group.clientWidth) group.scrollLeft = right - group.clientWidth
}
watch(tab, () => {
  revealScope('connection-tab')
  if (routeFilter.value !== 'all') revealScope('connection-route-filter')
}, { flush: 'post' })
watch(routeFilter, () => revealScope('connection-route-filter'), { flush: 'post' })

function toggleFiltersDrawer() {
  filtersOpen.value = !filtersOpen.value
  if (!props.compact) writeConnFiltersOpen(filtersOpen.value)
}

function closeFiltersDrawer() {
  filtersOpen.value = false
  if (!props.compact) writeConnFiltersOpen(false)
}

function setTab(next: ConnTab) {
  if (tab.value === next) return
  tab.value = next
  if (next === 'closed') {
    if (sortKey.value === 'speed') {
      sortKey.value = 'time'
      sortDir.value = 'desc'
    }
    if (aggSortKey.value === 'speed') {
      aggSortKey.value = 'total'
      aggSortDir.value = 'desc'
    }
  }
}

function setSort(key: SortKey) {
  sortKey.value = key
  sortDir.value = key === 'host' ? 'asc' : 'desc'
}

function toggleColumnSort(key: SortKey) {
  if (sortKey.value === key) {
    sortDir.value = sortDir.value === 'desc' ? 'asc' : 'desc'
  } else {
    setSort(key)
  }
}

function ariaSortOf(key: SortKey): 'ascending' | 'descending' | 'none' {
  if (sortKey.value !== key) return 'none'
  return sortDir.value === 'asc' ? 'ascending' : 'descending'
}

function setAggSort(key: AggregateSortKey) {
  aggSortKey.value = key
  aggSortDir.value = 'desc'
}

function toggleAggSort(key: AggregateSortKey) {
  if (aggSortKey.value === key) {
    aggSortDir.value = aggSortDir.value === 'desc' ? 'asc' : 'desc'
  } else {
    setAggSort(key)
  }
}

function ariaAggSortOf(key: AggregateSortKey): 'ascending' | 'descending' | 'none' {
  if (aggSortKey.value !== key) return 'none'
  return aggSortDir.value === 'asc' ? 'ascending' : 'descending'
}

const paused = ref(false)
const pausedAt = ref<number | null>(null)
const frozenRows = shallowRef<ConnectionRow[]>([])
const frozenIds = shallowRef(new Set<string>())
const frozenRates = shallowRef(new Map<string, { up: number; down: number }>())
const frozenTotal = ref(0)
const frozenUp = ref<number | null>(null)
const frozenDown = ref<number | null>(null)
const frozenUpSpeed = ref(0)
const frozenDownSpeed = ref(0)
const selecting = ref<string | null>(null)
const selectedLast = shallowRef<(ConnectionRow & { closed_at_ms?: number }) | null>(null)
const selectedAt = ref(Date.now())
const detailFromClosed = ref(false)
const rulePolicy = ref('DIRECT')
const confirmAll = ref(false)
const confirmClearClosed = ref(false)
/** Rows chosen when the close confirmation opened: `null` means every active connection (R30). */
const confirmIds = ref<string[] | null>(null)
const confirmCount = ref(0)
const confirmGroupLabel = ref<string | null>(null)
const returnNotice = ref<string | null>(null)
let restoringContext = false
const rates = shallowRef(new Map<string, { up: number; down: number }>())
let previous = new Map<string, { upload: number; download: number; at: number }>()
const hoverHold = ref(false)
const hoverOrder = shallowRef<string[]>([])
const aggHoverHold = ref(false)
const aggHoverOrder = shallowRef<string[]>([])
const armedCloseId = ref<string | null>(null)
let armedCloseTimer: ReturnType<typeof setTimeout> | null = null

const idOf = (row: ConnectionRow) => row.id || `${row.host}|${row.source}|${row.start}`
const closedRows = computed(() => store.closedConnections.value)

const groupNames = computed(() => new Set(store.nodeCatalog.value.map((group) => group.name)))
const dialersByNode = computed(() => store.nodeIndex.value.dialers)

/**
 * Mihomo lists chains from the server back to the rule's target; people read them forwards.
 * If the exit server declares a `dialer-proxy` that was not expanded in `chains`, insert it
 * right before the exit server so chained proxies always show their transit hop.
 */
function hopsOf(row: ConnectionRow): string[] {
  const hops = row.chains.length ? [...row.chains].reverse() : [row.outbound]
  if (row.smartDecision || hops.length === 0 || dialersByNode.value.size === 0) return hops
  const exit = hops[hops.length - 1]!
  const dialer = dialersByNode.value.get(exit)
  if (!dialer) return hops
  let transit = dialer
  if (groupNames.value.has(dialer)) {
    const sub = store.nodeIndex.value.resolve(dialer)
    transit = sub[sub.length - 1] || dialer
  }
  if (transit && !hops.includes(transit)) {
    hops.splice(hops.length - 1, 0, transit)
  }
  return hops
}

watch(
  () => snap.value.connections,
  (rows) => {
    const now = Date.now()
    const next = new Map<string, { upload: number; download: number; at: number }>()
    const speed = new Map<string, { up: number; down: number }>()
    for (const row of rows) {
      const key = idOf(row)
      const before = previous.get(key)
      next.set(key, { upload: row.upload, download: row.download, at: now })
      if (before) {
        const seconds = Math.max(0.25, (now - before.at) / 1000)
        speed.set(key, {
          up: Math.max(0, (row.upload - before.upload) / seconds),
          down: Math.max(0, (row.download - before.download) / seconds),
        })
      }
    }
    previous = next
    rates.value = speed
  },
  { immediate: true },
)

const rateOf = (row: ConnectionRow) =>
  (paused.value && tab.value === 'active' ? frozenRates.value : rates.value).get(idOf(row)) ?? { up: 0, down: 0 }

function clearArmedClose() {
  if (armedCloseTimer !== null) {
    clearTimeout(armedCloseTimer)
    armedCloseTimer = null
  }
  armedCloseId.value = null
  if (!hoverHold.value) hoverOrder.value = []
}

function pause() {
  clearArmedClose()
  hoverHold.value = false
  hoverOrder.value = []
  aggHoverHold.value = false
  aggHoverOrder.value = []
  frozenRows.value = snap.value.connections
  frozenIds.value = new Set(snap.value.connections.map(idOf))
  frozenRates.value = new Map(rates.value)
  frozenTotal.value = snap.value.connection_total || snap.value.connections.length
  frozenUp.value = snap.value.upload_total
  frozenDown.value = snap.value.download_total
  frozenUpSpeed.value = liveTotalSpeed.value.up
  frozenDownSpeed.value = liveTotalSpeed.value.down
  pausedAt.value = Date.now()
  paused.value = true
}

function resume() {
  clearArmedClose()
  hoverHold.value = false
  hoverOrder.value = []
  aggHoverHold.value = false
  aggHoverOrder.value = []
  paused.value = false
  pausedAt.value = null
  frozenRows.value = []
  frozenIds.value = new Set()
  frozenRates.value = new Map()
}

function togglePause() {
  if (paused.value) resume()
  else pause()
}

/** The list source: closed ring buffer in 已关闭, frozen or live snapshot in 活动 (R28). */
const activeSourceRows = computed(() => (paused.value ? frozenRows.value : snap.value.connections))
const sourceRows = computed<(ConnectionRow & { closed_at_ms?: number })[]>(() =>
  tab.value === 'closed' ? closedRows.value : activeSourceRows.value,
)

/** New ids that arrived after the freeze, so the pause screen can say how far behind it is. */
const newCount = computed(() => {
  if (!paused.value || tab.value !== 'active') return 0
  return snap.value.connections.filter((row) => !frozenIds.value.has(idOf(row))).length
})

const queryClauses = computed(() => parseConnectionQuery(query.value))
const highlightQuery = computed(() =>
  queryClauses.value
    .filter((clause) => !clause.negated && !clause.regex && clause.text)
    .map((clause) => clause.text)
    .join(' '),
)


const rejectedPolicies = new Set(['REJECT', 'REJECT-DROP', 'PASS', 'PASS-RULE'])

function connectionRoute(row: ConnectionRow): Exclude<RouteFilter, 'all'> {
  const exit = (row.chains[0] ?? row.outbound ?? '').toUpperCase()
  if (exit === 'DIRECT' || exit === 'COMPATIBLE') return 'direct'
  return rejectedPolicies.has(exit) ? 'reject' : 'proxy'
}

/** Rule type and content of a connection in config syntax. */
const kindOf = (row: ConnectionRow) => ruleKindLabel(row.rule, row.rule_payload)
const payloadOf = (row: ConnectionRow) => rulePayloadLabel(row.rule, row.rule_payload)
const ruleText = (row: ConnectionRow) => `${kindOf(row)}${row.rule_payload ? ` (${payloadOf(row)})` : ''}`

function networkOf(row: ConnectionRow): string {
  return (row.network || 'tcp').trim().toLowerCase()
}

// On phones the current total sits in the search field, leaving room for all six filters.
function countLabel(key: string, count: number): string {
  return tr(key, { 0: props.compact || !count ? '' : count }).trim()
}

const routeCounts = computed(() => {
  const counts = { proxy: 0, direct: 0, reject: 0 }
  for (const row of sourceRows.value) {
    counts[connectionRoute(row)] += 1
  }
  return counts
})

const routeOptions = computed<{ id: RouteFilter; label: string }[]>(() => [
  { id: 'all', label: tr('全部') },
  { id: 'proxy', label: tr('代理 {0}', { 0: '' }).trim() },
  { id: 'direct', label: tr('直连 {0}', { 0: '' }).trim() },
  { id: 'reject', label: tr('拦截 {0}', { 0: '' }).trim() },
])

const protocolCounts = computed(() => {
  let tcp = 0
  let udp = 0
  for (const row of sourceRows.value) {
    const net = networkOf(row)
    if (net === 'tcp') tcp += 1
    else if (net === 'udp') udp += 1
  }
  return { tcp, udp }
})

const activeTransferCount = computed(() => {
  if (tab.value !== 'active') return 0
  let count = 0
  for (const row of sourceRows.value) {
    const r = rateOf(row)
    if (r.down + r.up >= 1) count += 1
  }
  return count
})

function topBuckets(counts: Map<string, number>, selected: string | null, max = 4): { name: string; count: number }[] {
  const sorted = [...counts.entries()]
    .sort((a, b) => b[1] - a[1] || compareText(a[0], b[0]))
    .slice(0, max)
    .map(([name, count]) => ({ name, count }))
  if (selected && !sorted.some((item) => item.name === selected)) {
    sorted.unshift({ name: selected, count: counts.get(selected) ?? 0 })
    if (sorted.length > max) sorted.pop()
  }
  return sorted
}

const topProcesses = computed(() => {
  const counts = new Map<string, number>()
  let unknownCount = 0
  for (const row of sourceRows.value) {
    const name = processBasename(row.process).trim()
    if (!name) {
      unknownCount += 1
      continue
    }
    counts.set(name, (counts.get(name) ?? 0) + 1)
  }
  if (quickProcess.value === UNKNOWN_PROCESS_KEY) {
    counts.set(UNKNOWN_PROCESS_KEY, unknownCount)
  }
  return topBuckets(counts, quickProcess.value)
})

const topHosts = computed(() => {
  const counts = new Map<string, number>()
  for (const row of sourceRows.value) {
    const host = (row.host || '').trim()
    if (!host) continue
    counts.set(host, (counts.get(host) ?? 0) + 1)
  }
  return topBuckets(counts, quickHost.value)
})

const hasQuickFilter = computed(
  () =>
    protocolFilter.value !== 'all' ||
    (tab.value === 'active' && activeOnly.value) ||
    quickProcess.value !== null ||
    quickHost.value !== null ||
    quickNode.value !== null ||
    quickRule.value !== null,
)

const quickFilterCount = computed(() => {
  let count = 0
  if (protocolFilter.value !== 'all') count += 1
  if (tab.value === 'active' && activeOnly.value) count += 1
  if (quickProcess.value !== null) count += 1
  if (quickHost.value !== null) count += 1
  if (quickNode.value !== null) count += 1
  if (quickRule.value !== null) count += 1
  return count
})

const hasAvailableQuickFilters = computed(
  () =>
    protocolCounts.value.tcp > 0 ||
    protocolCounts.value.udp > 0 ||
    tab.value === 'active' ||
    topProcesses.value.length > 0 ||
    topHosts.value.length > 0 ||
    hasQuickFilter.value,
)

const isFiltered = computed(
  () => Boolean(query.value.trim()) || routeFilter.value !== 'all' || hasQuickFilter.value,
)

const mobileSheetFilterCount = computed(
  () =>
    quickFilterCount.value +
    (viewMode.value !== 'details' ? 1 : 0),
)

const filterBadgeCount = computed(() =>
  props.compact ? mobileSheetFilterCount.value : quickFilterCount.value,
)

const hasFilterTrigger = computed(() => Boolean(props.compact || hasAvailableQuickFilters.value))

interface ActiveFilterChip {
  id: string
  label: string
  clear: () => void
}

const activeMobileFilterChips = computed<ActiveFilterChip[]>(() => {
  const chips: ActiveFilterChip[] = []
  if (viewMode.value !== 'details') {
    const label =
      viewMode.value === 'app'
        ? tr('按应用')
        : viewMode.value === 'domain'
          ? tr('按域名')
          : viewMode.value === 'node'
            ? tr('按节点')
            : tr('按规则')
    chips.push({
      id: 'view-mode',
      label,
      clear: () => {
        viewMode.value = 'details'
      },
    })
  }
  if (protocolFilter.value !== 'all') {
    chips.push({
      id: 'protocol',
      label: protocolFilter.value.toUpperCase(),
      clear: () => {
        protocolFilter.value = 'all'
      },
    })
  }
  if (tab.value === 'active' && activeOnly.value) {
    chips.push({
      id: 'active-only',
      label: tr('活动传输中'),
      clear: () => {
        activeOnly.value = false
      },
    })
  }
  if (quickProcess.value !== null) {
    chips.push({
      id: 'process',
      label: quickProcess.value === UNKNOWN_PROCESS_KEY ? tr('未知进程') : quickProcess.value,
      clear: () => {
        quickProcess.value = null
      },
    })
  }
  if (quickHost.value !== null) {
    chips.push({
      id: 'host',
      label: quickHost.value,
      clear: () => {
        quickHost.value = null
      },
    })
  }
  if (quickNode.value !== null) {
    chips.push({
      id: 'node',
      label: `${tr('节点')}: ${quickNode.value}`,
      clear: () => {
        quickNode.value = null
      },
    })
  }
  if (quickRule.value !== null) {
    chips.push({
      id: 'rule',
      label: `${tr('规则')}: ${quickRule.value}`,
      clear: () => {
        quickRule.value = null
      },
    })
  }
  return chips
})

function exitNodeOf(row: ConnectionRow): string {
  return (row.outbound || hopsOf(row)[hopsOf(row).length - 1] || 'DIRECT').trim()
}

const sortedRows = computed(() => {
  const clauses = queryClauses.value
  const route = routeFilter.value
  const protocol = protocolFilter.value
  const onlyActive = tab.value === 'active' && activeOnly.value
  const proc = quickProcess.value
  const host = quickHost.value
  const node = quickNode.value
  const rule = quickRule.value
  const list = sourceRows.value.filter((row) => {
    if (route !== 'all' && connectionRoute(row) !== route) return false
    if (protocol !== 'all' && networkOf(row) !== protocol) return false
    if (onlyActive) {
      const r = rateOf(row)
      if (r.down + r.up < 1) return false
    }
    if (proc) {
      const rowProc = processBasename(row.process).trim()
      if (proc === UNKNOWN_PROCESS_KEY) {
        if (rowProc) return false
      } else if (rowProc !== proc) {
        return false
      }
    }
    if (host && (row.host || '').trim() !== host) return false
    if (node && exitNodeOf(row) !== node) return false
    if (rule) {
      const rowRule = row.rule ? ruleText(row) : tr('无规则')
      if (rowRule !== rule) return false
    }
    if (!clauses.length) return true
    return matchesConnectionQuery(
      `${row.host} ${row.destination} ${row.source} ${row.process} ${ruleKindSearchText(row.rule, row.rule_payload)} ${row.rule_payload} ${payloadOf(row)} ${hopsOf(row).join(' ')} ${row.outbound} ${row.network} ${row.conn_type}`,
      clauses,
    )
  })
  const dir = sortDir.value === 'asc' ? -1 : 1
  switch (sortKey.value) {
    case 'speed':
      if (tab.value === 'closed') {
        list.sort((a, b) => dir * ((b.closed_at_ms ?? 0) - (a.closed_at_ms ?? 0)))
      } else {
        list.sort((a, b) => dir * (rateOf(b).down + rateOf(b).up - (rateOf(a).down + rateOf(a).up)))
      }
      break
    case 'download':
      list.sort((a, b) => dir * (b.download - a.download))
      break
    case 'upload':
      list.sort((a, b) => dir * (b.upload - a.upload))
      break
    case 'host':
      list.sort((a, b) => (sortDir.value === 'asc' ? 1 : -1) * compareText(a.host, b.host))
      break
    default:
      if (tab.value === 'closed') {
        list.sort((a, b) => dir * ((b.closed_at_ms ?? 0) - (a.closed_at_ms ?? 0)))
      } else {
        list.sort((a, b) => dir * (Date.parse(b.start || '0') - Date.parse(a.start || '0')))
      }
  }
  return list
})

/** Freeze row order while hovering on desktop or while a close button is armed so rows never jump under the pointer. */
const rows = computed(() => {
  const list = sortedRows.value
  if (tab.value !== 'active' || paused.value) return list
  if (!hoverHold.value && armedCloseId.value === null) return list
  const held = hoverOrder.value
  if (!held.length) return list
  const rank = new Map<string, number>()
  for (let i = 0; i < held.length; i += 1) rank.set(held[i]!, i)
  return [...list].sort((a, b) => {
    const ra = rank.get(idOf(a))
    const rb = rank.get(idOf(b))
    if (ra !== undefined && rb !== undefined) return ra - rb
    if (ra !== undefined) return -1
    if (rb !== undefined) return 1
    return 0
  })
})

function onTablePointerEnter(event: PointerEvent) {
  if (event.pointerType === 'touch' || coarsePointer() || tab.value !== 'active' || paused.value) return
  if (!hoverHold.value) hoverOrder.value = sortedRows.value.map(idOf)
  hoverHold.value = true
}

function onTablePointerLeave() {
  hoverHold.value = false
  if (armedCloseId.value === null) hoverOrder.value = []
}

interface AggregatedConnectionRow {
  key: string
  label: string
  filterValue: string
  unknown: boolean
  hasHost: boolean
  rowIds: string[]
  count: number
  speedDown: number
  speedUp: number
  speedTotal: number
  download: number
  upload: number
  total: number
}

const sortedAggregatedRows = computed<AggregatedConnectionRow[]>(() => {
  const mode = viewMode.value
  if (mode === 'details') return []
  const buckets = new Map<string, AggregatedConnectionRow>()
  const isActive = tab.value === 'active'
  for (const row of sortedRows.value) {
    let key: string
    let label: string
    let filterValue: string
    let unknown = false
    let hasHost = false
    if (mode === 'app') {
      const proc = processBasename(row.process).trim()
      unknown = !proc
      key = proc || UNKNOWN_PROCESS_KEY
      label = proc || tr('未知进程')
      filterValue = proc || UNKNOWN_PROCESS_KEY
    } else if (mode === 'domain') {
      const host = (row.host || '').trim()
      const fallback = extractEndpointIp(row.destination)?.ip || row.destination.trim()
      const name = host || fallback || '—'
      hasHost = Boolean(host)
      key = host ? `host:${host}` : `dest:${name}`
      label = name
      filterValue = name
    } else if (mode === 'node') {
      const exit = exitNodeOf(row)
      key = `node:${exit}`
      label = exit
      filterValue = exit
    } else {
      const ruleLbl = row.rule ? ruleText(row) : tr('无规则')
      unknown = !row.rule
      key = `rule:${ruleLbl}`
      label = ruleLbl
      filterValue = ruleLbl
    }
    let bucket = buckets.get(key)
    if (!bucket) {
      bucket = {
        key,
        label,
        filterValue,
        unknown,
        hasHost,
        rowIds: [],
        count: 0,
        speedDown: 0,
        speedUp: 0,
        speedTotal: 0,
        download: 0,
        upload: 0,
        total: 0,
      }
      buckets.set(key, bucket)
    }
    bucket.count += 1
    if (isActive && row.id) bucket.rowIds.push(row.id)
    bucket.download += row.download
    bucket.upload += row.upload
    bucket.total += row.download + row.upload
    if (isActive) {
      const r = rateOf(row)
      bucket.speedDown += r.down
      bucket.speedUp += r.up
      bucket.speedTotal += r.down + r.up
    }
  }
  const list = [...buckets.values()]
  const dir = aggSortDir.value === 'asc' ? -1 : 1
  list.sort((a, b) => {
    let diff = 0
    switch (aggSortKey.value) {
      case 'count':
        diff = b.count - a.count
        break
      case 'speed':
        diff = isActive ? b.speedTotal - a.speedTotal : b.total - a.total
        break
      case 'download':
        diff = b.download - a.download
        break
      case 'upload':
        diff = b.upload - a.upload
        break
      default:
        diff = b.total - a.total
    }
    if (diff !== 0) return dir * diff
    if (b.total !== a.total) return b.total - a.total
    return compareText(a.label, b.label)
  })
  return list
})

const aggregatedRows = computed<AggregatedConnectionRow[]>(() => {
  const list = sortedAggregatedRows.value
  if (tab.value !== 'active' || paused.value || !aggHoverHold.value) return list
  const held = aggHoverOrder.value
  if (!held.length) return list
  const rank = new Map<string, number>()
  for (let i = 0; i < held.length; i += 1) rank.set(held[i]!, i)
  return [...list].sort((a, b) => {
    const ra = rank.get(a.key)
    const rb = rank.get(b.key)
    if (ra !== undefined && rb !== undefined) return ra - rb
    if (ra !== undefined) return -1
    if (rb !== undefined) return 1
    return 0
  })
})

function onAggPointerEnter(event: PointerEvent) {
  if (event.pointerType === 'touch' || coarsePointer() || tab.value !== 'active' || paused.value) return
  if (!aggHoverHold.value) aggHoverOrder.value = sortedAggregatedRows.value.map((item) => item.key)
  aggHoverHold.value = true
}

function onAggPointerLeave() {
  aggHoverHold.value = false
  aggHoverOrder.value = []
}

function selectAggregate(item: AggregatedConnectionRow) {
  aggHoverHold.value = false
  aggHoverOrder.value = []
  const mode = viewMode.value
  viewMode.value = 'details'
  quickProcess.value = null
  quickHost.value = null
  quickNode.value = null
  quickRule.value = null
  if (mode === 'app') {
    quickProcess.value = item.filterValue
    if (!props.compact) filtersOpen.value = true
  } else if (mode === 'domain') {
    if (item.hasHost) {
      quickHost.value = item.filterValue
      if (!props.compact) filtersOpen.value = true
    } else {
      query.value = item.filterValue
    }
  } else if (mode === 'node') {
    quickNode.value = item.filterValue
  } else if (mode === 'rule') {
    quickRule.value = item.filterValue
  }
}

const aggColumnHeader = computed(() => {
  if (viewMode.value === 'app') return tr('进程')
  if (viewMode.value === 'domain') return tr('域名')
  if (viewMode.value === 'node') return tr('节点 / 出站')
  return tr('规则')
})

function toggleBatchMode() {
  batchMode.value = !batchMode.value
  if (!batchMode.value) selectedConnIds.value = new Set()
}

function toggleSelectConn(id: string) {
  if (!id) return
  const next = new Set(selectedConnIds.value)
  if (next.has(id)) next.delete(id)
  else next.add(id)
  selectedConnIds.value = next
}

const selectableRowIds = computed(() => rows.value.map((r) => r.id).filter(Boolean))
const allVisibleSelected = computed(
  () => selectableRowIds.value.length > 0 && selectableRowIds.value.every((id) => selectedConnIds.value.has(id)),
)

function toggleSelectAllConns() {
  const next = new Set(selectedConnIds.value)
  if (allVisibleSelected.value) {
    selectableRowIds.value.forEach((id) => next.delete(id))
  } else {
    selectableRowIds.value.forEach((id) => next.add(id))
  }
  selectedConnIds.value = next
}

async function closeSelectedConnections() {
  const ids = [...selectedConnIds.value].filter(Boolean)
  if (!ids.length) return
  selectedConnIds.value = new Set()
  clearArmedClose()
  const result = await store.closeConnections(ids)
  if (result && paused.value) {
    const closed = new Set(ids)
    const live = new Set(result.connections.map((row) => idOf(row)))
    const before = frozenRows.value.length
    const nextRows = frozenRows.value.filter((row) => !closed.has(row.id) || live.has(idOf(row)))
    const removed = before - nextRows.length
    frozenRows.value = nextRows
    frozenIds.value = new Set(nextRows.map(idOf))
    if (removed > 0) {
      frozenTotal.value = Math.max(nextRows.length, frozenTotal.value - removed)
    }
  }
  if (!rows.value.length) batchMode.value = false
}

watch(
  [tab, viewMode, () => snap.value.connected],
  ([t, mode, connected]) => {
    if (t !== 'active' || mode !== 'details' || !connected) {
      batchMode.value = false
      selectedConnIds.value = new Set()
    }
  },
)

watch(selectableRowIds, (ids) => {
  if (!selectedConnIds.value.size) return
  const valid = new Set(ids)
  const next = new Set([...selectedConnIds.value].filter((id) => valid.has(id)))
  if (next.size !== selectedConnIds.value.size) selectedConnIds.value = next
})

const tableScroll = ref<HTMLElement | null>(null)
const cardScroll = ref<HTMLElement | null>(null)
const aggTableScroll = ref<HTMLElement | null>(null)
const aggCardScroll = ref<HTMLElement | null>(null)
const table = useVirtualList(computed(() => rows.value.length), tableRow, 6, tableScroll)
const cards = useDynamicVirtualList(
  computed(() => rows.value.length),
  {
    estimateHeight: CARD_ROW,
    overscan: 4,
    keyOf: (index) => {
      const row = rows.value[index]
      return row ? `${idOf(row)}:${row.closed_at_ms ?? ''}` : index
    },
  },
)
const aggTable = useVirtualList(computed(() => aggregatedRows.value.length), tableRow, 6, aggTableScroll)
const aggCards = useVirtualList(computed(() => aggregatedRows.value.length), AGG_CARD_ROW, 4)
const tableRows = computed(() => rows.value.slice(table.window.value.start, table.window.value.end))
const cardRows = computed(() => rows.value.slice(cards.window.value.start, cards.window.value.end))
const visibleAggTableRows = computed(() =>
  aggregatedRows.value.slice(aggTable.window.value.start, aggTable.window.value.end),
)
const visibleAggCardRows = computed(() =>
  aggregatedRows.value.slice(aggCards.window.value.start, aggCards.window.value.end),
)

const cardElByKey = new Map<string, HTMLElement>()
const cardIndexByEl = new WeakMap<Element, number>()
let cardObserver: ResizeObserver | null = null

if (typeof ResizeObserver !== 'undefined') {
  cardObserver = new ResizeObserver((observed) => {
    const el = cardScroll.value
    const updates: DynamicHeightUpdate[] = []
    for (const item of observed) {
      const idx = cardIndexByEl.get(item.target)
      if (idx === undefined) continue
      const h = item.borderBoxSize?.[0]?.blockSize || item.contentRect.height || (item.target as HTMLElement).offsetHeight
      if (h > 0) updates.push({ index: idx, height: h + CARD_GAP })
    }
    if (updates.length) cards.setItemHeights(updates, el, { follow: false })
  })
}

function bindCardRow(key: string, index: number, el: unknown) {
  if (el instanceof HTMLElement) {
    const prev = cardElByKey.get(key)
    if (prev && prev !== el) {
      cardObserver?.unobserve(prev)
      cardIndexByEl.delete(prev)
    }
    cardElByKey.set(key, el)
    cardIndexByEl.set(el, index)
    cardObserver?.observe(el)
    const measured = el.getBoundingClientRect().height || el.offsetHeight
    if (measured > 0) cards.setItemHeight(index, measured + CARD_GAP, cardScroll.value, { follow: false })
  } else {
    const prev = cardElByKey.get(key)
    if (prev) {
      cardObserver?.unobserve(prev)
      cardIndexByEl.delete(prev)
      cardElByKey.delete(key)
    }
  }
}

function coarsePointer(): boolean {
  return typeof window !== 'undefined' && window.matchMedia?.('(pointer: coarse)').matches === true
}

function saveReturnContext(targetPage: 'proxies' | 'resources' | 'rules', includeDetail = true) {
  const listEl = props.compact ? cardScroll.value : tableScroll.value
  const fallbackScroll = props.compact ? cards.scrollTop.value : table.scrollTop.value
  store.connectionReturn.value = {
    sessionId: store.connectionSessionId.value,
    targetPage,
    tab: tab.value,
    query: query.value,
    routeFilter: routeFilter.value,
    protocolFilter: protocolFilter.value,
    activeOnly: activeOnly.value,
    quickProcess: quickProcess.value,
    quickHost: quickHost.value,
    sortKey: sortKey.value,
    sortDir: sortDir.value,
    listScrollTop: listEl ? listEl.scrollTop : fallbackScroll,
    paused: paused.value,
    pausedAt: pausedAt.value,
    frozenRows: [...frozenRows.value],
    frozenIds: [...frozenIds.value],
    frozenTotal: frozenTotal.value,
    frozenUp: frozenUp.value,
    frozenDown: frozenDown.value,
    connectionKey: includeDetail ? selecting.value : null,
    detailFromClosed: includeDetail ? detailFromClosed.value : false,
    rulePolicy: rulePolicy.value,
  }
}

function applyDiagnosticTarget() {
  const target = store.diagnosticTarget.value
  if (!target || target.kind !== 'connection-search') return
  store.diagnosticTarget.value = null
  viewMode.value = 'details'
  query.value = target.query
  routeFilter.value = 'all'
  protocolFilter.value = 'all'
  activeOnly.value = false
  quickProcess.value = null
  quickHost.value = null
  quickNode.value = null
  quickRule.value = null
}

async function restoreReturnContext() {
  const saved = store.connectionReturn.value
  if (!saved) {
    applyDiagnosticTarget()
    table.measure(tableScroll.value)
    cards.measure(cardScroll.value)
    return
  }
  store.connectionReturn.value = null

  // Disconnected session: keep the current disconnected empty state and never reopen stale details (R4).
  if (!snap.value.connected) {
    return
  }

  // Reconnected new session: restore filter/sort context, explain unavailability, never match by host (R4).
  if (saved.sessionId !== store.connectionSessionId.value) {
    restoringContext = true
    tab.value = 'active'
    query.value = saved.query
    routeFilter.value = saved.routeFilter
    protocolFilter.value = saved.protocolFilter ?? 'all'
    activeOnly.value = Boolean(saved.activeOnly)
    quickProcess.value = saved.quickProcess ?? null
    quickHost.value = saved.quickHost ?? null
    sortKey.value = saved.sortKey
    sortDir.value = saved.sortDir
    await nextTick()
    restoringContext = false
    table.measure(tableScroll.value)
    cards.measure(cardScroll.value)
    if (saved.connectionKey !== null) {
      returnNotice.value = tr('连接会话已重新建立，原连接记录已不可用')
    }
    if (!coarsePointer() && document.activeElement === document.body) {
      await nextTick()
      const target =
        document.querySelector<HTMLElement>('[data-testid="dismiss-return-notice"]') ??
        document.querySelector<HTMLElement>('[data-testid="connection-search"]')
      target?.focus({ preventScroll: true })
    }
    return
  }

  restoringContext = true
  tab.value = saved.tab
  query.value = saved.query
  routeFilter.value = saved.routeFilter
  protocolFilter.value = saved.protocolFilter ?? 'all'
  activeOnly.value = Boolean(saved.activeOnly)
  quickProcess.value = saved.quickProcess ?? null
  quickHost.value = saved.quickHost ?? null
  sortKey.value = saved.sortKey
  sortDir.value = saved.sortDir
  rulePolicy.value = saved.rulePolicy
  if (saved.paused) {
    paused.value = true
    pausedAt.value = saved.pausedAt
    frozenRows.value = saved.frozenRows
    frozenIds.value = new Set(saved.frozenIds)
    frozenTotal.value = saved.frozenTotal
    frozenUp.value = saved.frozenUp
    frozenDown.value = saved.frozenDown
  }
  table.scrollTop.value = saved.listScrollTop
  cards.scrollTop.value = saved.listScrollTop

  await nextTick()
  restoringContext = false

  const scroller = props.compact ? cardScroll.value : tableScroll.value
  if (scroller) {
    scroller.scrollTop = saved.listScrollTop
  }
  table.measure(tableScroll.value)
  cards.measure(cardScroll.value)

  if (saved.connectionKey !== null) {
    const liveMatch = !saved.detailFromClosed
      ? snap.value.connections.find((row) => idOf(row) === saved.connectionKey) ?? null
      : null
    if (liveMatch) {
      openDetail(liveMatch)
      if (rulePolicies.value.includes(saved.rulePolicy)) rulePolicy.value = saved.rulePolicy
      return
    }

    const closedMatch = closedRows.value.find((row) => idOf(row) === saved.connectionKey) ?? null
    if (closedMatch) {
      detailFromClosed.value = saved.detailFromClosed
      selecting.value = saved.connectionKey
      selectedLast.value = closedMatch
      selectedAt.value = closedMatch.closed_at_ms
      if (rulePolicies.value.includes(saved.rulePolicy)) rulePolicy.value = saved.rulePolicy
      return
    }

    const frozenMatch = saved.paused
      ? saved.frozenRows.find((row) => idOf(row) === saved.connectionKey) ?? null
      : null
    if (frozenMatch) {
      detailFromClosed.value = false
      selecting.value = saved.connectionKey
      selectedLast.value = frozenMatch
      selectedAt.value = saved.pausedAt ?? Date.now()
      if (rulePolicies.value.includes(saved.rulePolicy)) rulePolicy.value = saved.rulePolicy
      return
    }

    returnNotice.value = tr('原连接已结束且记录已不可用，已恢复筛选列表')
  }

  if (!coarsePointer() && document.activeElement === document.body) {
    await nextTick()
    const target =
      document.querySelector<HTMLElement>('[data-testid="dismiss-return-notice"]') ??
      document.querySelector<HTMLElement>('[data-testid="connection-search"]')
    target?.focus({ preventScroll: true })
  }
}

let releaseInspectorLayer: (() => void) | null = null

function onInspectorGlobalKeydown(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || overlayDepth() > 0) return
  if (props.compact || selecting.value === null) return
  if (confirmAll.value || confirmClearClosed.value || ctxMenu.value) return
  if (event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    closeDetail()
    return
  }
  if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return
  const target = event.target as HTMLElement | null
  if (target?.closest('input, textarea, select, [contenteditable="true"], [role="menu"], [role="menuitem"], [role="radiogroup"]')) {
    return
  }
  event.preventDefault()
  stepSelection(event.key === 'ArrowDown' ? 1 : -1)
}

function syncInspectorLayer() {
  const active = !props.compact && selecting.value !== null
  if (active && !releaseInspectorLayer) {
    releaseInspectorLayer = registerLayer(() => closeDetail())
    document.addEventListener('keydown', onInspectorGlobalKeydown)
    if (!coarsePointer()) {
      void nextTick(() => {
        if (props.compact || selecting.value === null) return
        const panel = document.querySelector<HTMLElement>('.conn-inspector-panel')
        if (panel && !panel.contains(document.activeElement)) {
          panel.focus({ preventScroll: true })
        }
      })
    }
  } else if (!active && releaseInspectorLayer) {
    releaseInspectorLayer()
    releaseInspectorLayer = null
    document.removeEventListener('keydown', onInspectorGlobalKeydown)
  }
}

watch([() => props.compact, selecting], syncInspectorLayer, { flush: 'post' })

onMounted(() => {
  window.addEventListener('resize', onWindowResize)
  document.addEventListener('click', onColumnsOutsideClick)
  void nextTick(() => restoreReturnContext())
  syncInspectorLayer()
})

const pendingRevokes = new Map<ReturnType<typeof setTimeout>, string>()
const REVOKE_DELAY_MS = 1000

function flushPendingRevokes() {
  for (const [timer, url] of pendingRevokes) {
    clearTimeout(timer)
    URL.revokeObjectURL(url)
  }
  pendingRevokes.clear()
}

onBeforeUnmount(() => {
  window.removeEventListener('resize', onWindowResize)
  document.removeEventListener('click', onColumnsOutsideClick)
  clearArmedClose()
  flushPendingRevokes()
  cardObserver?.disconnect()
  cardObserver = null
  tableWidthObserver?.disconnect()
  tableWidthObserver = null
  cardElByKey.clear()
  if (releaseInspectorLayer) {
    releaseInspectorLayer()
    releaseInspectorLayer = null
  }
  document.removeEventListener('keydown', onInspectorGlobalKeydown)
})

watch(
  () => store.diagnosticTarget.value,
  () => {
    applyDiagnosticTarget()
  },
)

// Empty/error states unmount the list, so a remount must not reuse the old offset
// or window index; a filter, sort or tab change returns to the first row (R31).
watch(tableScroll, (el) => {
  tableWidthObserver?.disconnect()
  tableWidthObserver = null
  if (!el) {
    hoverHold.value = false
    hoverOrder.value = []
    tableContainerWidth.value = 0
  } else {
    tableContainerWidth.value = Math.round(el.clientWidth)
    if (typeof ResizeObserver !== 'undefined') {
      tableWidthObserver = new ResizeObserver((entries) => {
        const width = Math.round(entries[0]?.contentRect.width ?? el.clientWidth)
        if (width !== tableContainerWidth.value) tableContainerWidth.value = width
      })
      tableWidthObserver.observe(el)
    }
  }
  table.measure(el)
})
watch(cardScroll, (el) => cards.measure(el))
watch(aggTableScroll, (el) => {
  if (!el) {
    aggHoverHold.value = false
    aggHoverOrder.value = []
  }
  aggTable.measure(el)
})
watch(aggCardScroll, (el) => aggCards.measure(el))
watch(
  [query, routeFilter, protocolFilter, activeOnly, quickProcess, quickHost, quickNode, quickRule, sortKey, sortDir, aggSortKey, aggSortDir, tab, viewMode],
  () => {
    clearArmedClose()
    hoverOrder.value = hoverHold.value && tab.value === 'active' && !paused.value ? sortedRows.value.map(idOf) : []
    aggHoverOrder.value =
      aggHoverHold.value && tab.value === 'active' && !paused.value
        ? sortedAggregatedRows.value.map((item) => item.key)
        : []
    if (restoringContext) return
    returnNotice.value = null
    table.reset(tableScroll.value)
    cards.reset(cardScroll.value)
    aggTable.reset(aggTableScroll.value)
    aggCards.reset(aggCardScroll.value)
  },
)

// Totals and the count stay frozen with the list; only the live source moves.
const displayTotal = computed(() =>
  paused.value ? frozenTotal.value : snap.value.connection_total || snap.value.connections.length,
)
const displayUp = computed(() => (paused.value ? frozenUp.value : snap.value.upload_total))
const displayDown = computed(() => (paused.value ? frozenDown.value : snap.value.download_total))
const liveTotalSpeed = computed(() => {
  let down = 0
  let up = 0
  for (const r of rates.value.values()) {
    down += r.down
    up += r.up
  }
  return {
    down: snap.value.download ?? down,
    up: snap.value.upload ?? up,
  }
})
const displayDownSpeed = computed(() => (paused.value ? frozenDownSpeed.value : liveTotalSpeed.value.down))
const displayUpSpeed = computed(() => (paused.value ? frozenUpSpeed.value : liveTotalSpeed.value.up))
const hiddenRows = computed(() =>
  tab.value === 'active' ? Math.max(0, displayTotal.value - activeSourceRows.value.length) : 0,
)

const tabOptions = computed<{ id: ConnTab; label: string }[]>(() => [
  { id: 'active', label: countLabel('活动 {0}', displayTotal.value) },
  { id: 'closed', label: countLabel('已关闭 {0}', closedRows.value.length) },
])

const scopeTotal = computed(() => tab.value === 'active' ? displayTotal.value : closedRows.value.length)
const searchCount = computed(() => {
  if (isFiltered.value) return `${rows.value.length}/${scopeTotal.value}`
  return props.compact ? String(scopeTotal.value) : undefined
})
const menuInfo = computed<MenuInfo[]>(() => {
  const { proxy, direct, reject } = routeCounts.value
  const info = [{
    id: 'routes',
    text: [tr('代理 {0}', { 0: proxy }), tr('直连 {0}', { 0: direct }), tr('拦截 {0}', { 0: reject })].join(' · '),
  }]
  if (tab.value === 'active') {
    info.push(
      { id: 'download', text: `${tr('本次累计下载')} ${formatBytes(displayDown.value)}` },
      { id: 'upload', text: `${tr('本次累计上传')} ${formatBytes(displayUp.value)}` },
    )
  }
  return info
})

const showToolbar = computed(
  () =>
    snap.value.connected &&
    (snap.value.connections.length > 0 ||
      closedRows.value.length > 0 ||
      paused.value ||
      Boolean(returnNotice.value) ||
      tab.value === 'closed' ||
      Boolean(query.value) ||
      routeFilter.value !== 'all' ||
      hasQuickFilter.value),
)

const detailRow = computed(() => {
  if (selecting.value === null || detailFromClosed.value) return null
  return snap.value.connections.find((row) => idOf(row) === selecting.value) ?? null
})
const detailSource = computed(() => detailRow.value ?? selectedLast.value)
const detailGone = computed(() => selecting.value !== null && !detailRow.value)
const detailClosedClock = computed(() => {
  const closedMs = selectedLast.value?.closed_at_ms
  if (closedMs) return formatClock(closedMs)
  return detailFromClosed.value ? formatClock(selectedAt.value) : ''
})
const detailDisconnectedText = computed(() => {
  if (detailFromClosed.value) {
    return detailClosedClock.value ? tr('已关闭 · 关闭于 {0}', { 0: detailClosedClock.value }) : tr('已关闭')
  }
  return detailClosedClock.value ? tr('已关闭 · 已断开 · 关闭于 {0}', { 0: detailClosedClock.value }) : tr('已关闭 · 已断开')
})

watch(detailRow, (row) => {
  if (!row) {
    if (selecting.value !== null && !detailFromClosed.value) {
      const closed = closedRows.value.find((item) => idOf(item) === selecting.value)
      if (closed) {
        selectedLast.value = closed
        selectedAt.value = closed.closed_at_ms
      }
    }
    return
  }
  selectedLast.value = row
  selectedAt.value = Date.now()
})

const ctxMenu = ref<{
  x: number
  y: number
  items: MenuItem[]
  row?: ConnectionRow & { closed_at_ms?: number }
  agg?: AggregatedConnectionRow
  trigger?: HTMLElement | null
} | null>(null)

// A dropped session or a restarted kernel invalidates the frozen rows and the open detail (R31).
watch(
  () => [snap.value.connected, snap.value.kernel_running] as const,
  ([connected]) => {
    if (connected) return
    tab.value = 'active'
    viewMode.value = 'details'
    routeFilter.value = 'all'
    protocolFilter.value = 'all'
    activeOnly.value = false
    quickProcess.value = null
    quickHost.value = null
    quickNode.value = null
    quickRule.value = null
    returnNotice.value = null
    ctxMenu.value = null
    resume()
    frozenRows.value = []
    frozenIds.value = new Set()
    if (selecting.value !== null) {
      selectedLast.value = null
      selecting.value = null
      detailFromClosed.value = false
    }
  },
)

function entryGroupOf(row: ConnectionRow): string | null {
  const entry = hopsOf(row)[0]
  return entry && groupNames.value.has(entry) ? entry : null
}

const detailEntryGroup = computed(() => (detailSource.value ? entryGroupOf(detailSource.value) : null))

const manualGroupNames = computed(() =>
  store.nodeCatalog.value
    .filter((group) => group.kind === 'manual' && (snap.value.mode === 'global' || group.name !== 'GLOBAL'))
    .map((group) => group.name),
)

const primaryManualGroup = computed(() => manualGroupNames.value[0] ?? null)

const rulePolicies = computed(() => {
  const set = new Set<string>(['DIRECT'])
  if (detailEntryGroup.value) set.add(detailEntryGroup.value)
  if (primaryManualGroup.value) set.add(primaryManualGroup.value)
  for (const name of manualGroupNames.value) {
    if (set.size >= 6) break
    set.add(name)
  }
  set.add('REJECT')
  return [...set]
})

function ruleSetOf(row: ConnectionRow): string | null {
  if (!row.rule_payload) return null
  return /^rule-?set$/i.test(row.rule.trim()) ? row.rule_payload.trim() : null
}

const detailRuleSet = computed(() => (detailSource.value ? ruleSetOf(detailSource.value) : null))

function openConnectionRuleSet(name: string) {
  saveReturnContext('resources', true)
  closeDetail(false)
  store.openProvider('rule', name)
}

const generatedRules = computed(() =>
  detailSource.value ? connectionRules(detailSource.value, rulePolicy.value) : [],
)

function isDomainHost(raw: string): boolean {
  const cleaned = raw.trim().replace(/:\d+$/, '')
  if (!cleaned || cleaned.includes(':')) return false
  if (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(cleaned)) return false
  return cleaned.includes('.')
}

function dnsDomainOf(row: ConnectionRow): string | null {
  const host = (row.host || '').trim().replace(/:\d+$/, '')
  return isDomainHost(host) ? host : null
}

const detailDnsDomain = computed(() => (detailSource.value ? dnsDomainOf(detailSource.value) : null))

const selectedIndex = computed(() => {
  if (selecting.value === null) return -1
  return rows.value.findIndex((row) => idOf(row) === selecting.value)
})

const inspectorCanPrev = computed(() => selectedIndex.value > 0)
const inspectorCanNext = computed(() => selectedIndex.value >= 0 && selectedIndex.value < rows.value.length - 1)
const inspectorPositionLabel = computed(() =>
  selectedIndex.value >= 0 && rows.value.length > 0 ? `${selectedIndex.value + 1} / ${rows.value.length}` : '',
)

function stepSelection(delta: -1 | 1) {
  const list = rows.value
  if (!list.length) return
  const current = selectedIndex.value
  const nextIndex =
    current < 0 ? (delta > 0 ? 0 : list.length - 1) : Math.max(0, Math.min(list.length - 1, current + delta))
  if (nextIndex === current && current >= 0) return
  const target = list[nextIndex]
  if (!target) return
  openDetail(target)
  const scroller = tableScroll.value
  if (scroller && !props.compact) {
    const rowTop = nextIndex * tableRow()
    const rowBottom = rowTop + tableRow()
    const vp = scroller.clientHeight || 600
    if (rowTop < scroller.scrollTop) {
      scroller.scrollTop = rowTop
      table.measure(scroller)
    } else if (rowBottom > scroller.scrollTop + vp) {
      scroller.scrollTop = Math.max(0, rowBottom - vp)
      table.measure(scroller)
    }
  }
}

function onInspectorKeydown(event: KeyboardEvent) {
  if (event.defaultPrevented || event.isComposing || overlayDepth() > 0) return
  if (event.key === 'Escape') {
    event.preventDefault()
    event.stopPropagation()
    closeDetail()
  }
}

const detailIsFakeIp = computed(() => {
  const dest = detailSource.value?.destination ?? ''
  return Boolean(dest && isFakeIp(dest))
})

function openConnectionGroup(group: string) {
  saveReturnContext('proxies', true)
  closeDetail(false)
  store.go('proxies', group)
}

function extractPort(endpoint: string): number | null {
  const trimmed = endpoint.trim()
  if (!trimmed) return null
  const ipv6 = trimmed.match(/^\[[^\]]+\]:(\d+)$/)
  if (ipv6) {
    const port = Number(ipv6[1])
    return Number.isInteger(port) && port >= 1 && port <= 65535 ? port : null
  }
  const idx = trimmed.lastIndexOf(':')
  if (idx > 0 && trimmed.indexOf(':') === idx) {
    const port = Number(trimmed.slice(idx + 1))
    return Number.isInteger(port) && port >= 1 && port <= 65535 ? port : null
  }
  return null
}

function openConnectionRuleMatch(row: ConnectionRow, fromDetail = false) {
  const target = (row.host || '').trim() || extractEndpointIp(row.destination)?.ip || row.destination.trim()
  if (!target) return
  saveReturnContext('rules', fromDetail)
  if (fromDetail) closeDetail(false)
  store.openRuleMatch({
    target,
    dstPort: extractPort(row.destination) ?? extractPort(row.host),
    process: row.process?.trim() || null,
    fromConnections: true,
  })
}

interface DetailStat {
  label: string
  value: string
  sub?: string
}

const detailStats = computed<DetailStat[]>(() => {
  const row = detailSource.value
  if (!row) return []
  const endAt = detailRow.value
    ? (paused.value && pausedAt.value && tab.value === 'active' ? pausedAt.value : Date.now())
    : (selectedLast.value?.closed_at_ms ?? selectedAt.value)
  const liveRate = detailRow.value ? rateOf(detailRow.value) : null
  return [
    {
      get label() { return tr('下载') },
      value: formatBytes(row.download),
      sub: liveRate && liveRate.down >= 1 ? formatSpeed(liveRate.down) : undefined,
    },
    {
      get label() { return tr('上传') },
      value: formatBytes(row.upload),
      sub: liveRate && liveRate.up >= 1 ? formatSpeed(liveRate.up) : undefined,
    },
    { get label() { return tr('持续') }, value: formatDuration(row.start, endAt) || tr('0 秒') },
  ]
})

interface DetailEntry {
  label: string
  value: string
  copyValue?: string
  copyToast?: string
  badge?: string
}

const detail = computed<DetailEntry[]>(() => {
  const row = detailSource.value
  if (!row) return []
  const entries: DetailEntry[] = [
    { get label() { return tr('主机') }, value: row.host, copyValue: row.host, copyToast: tr('已复制主机') },
    {
      get label() { return tr('目标地址') },
      value: row.destination,
      copyValue: row.destination,
      copyToast: tr('已复制目标地址'),
      badge: detailIsFakeIp.value ? 'Fake-IP' : undefined,
    },
    { get label() { return tr('来源') }, value: row.source, copyValue: row.source, copyToast: tr('已复制来源地址') },
    { get label() { return tr('网络') }, value: `${row.network.toUpperCase() || 'TCP'}${row.conn_type ? ` · ${row.conn_type}` : ''}` },
    { get label() { return tr('进程') }, value: row.process || tr('此连接未提供进程信息'), copyValue: row.process || undefined, copyToast: tr('已复制进程名') },
    { get label() { return tr('规则') }, value: row.rule ? ruleText(row) : '' },
    { get label() { return tr('代理链') }, value: hopsOf(row).join(' → ') },
  ]
  if (row.smartDecision) {
    const { reason, phase, group, member } = row.smartDecision
    entries.push(
      { label: tr('Smart 选路'), value: member ? [group, member].join(' → ') : group },
      { label: tr('选择原因'), value: smartDecisionLabel(reason, 'reason') },
      { label: tr('观测阶段'), value: smartDecisionLabel(phase, 'phase') },
    )
  }
  return entries.filter((item) => Boolean(item.value))
})

function openDetail(row: ConnectionRow & { closed_at_ms?: number }) {
  const isClosed = Boolean(row.closed_at_ms) || tab.value === 'closed'
  detailFromClosed.value = isClosed
  selecting.value = idOf(row)
  selectedLast.value = row
  selectedAt.value = row.closed_at_ms ?? Date.now()
  if (!rulePolicies.value.includes(rulePolicy.value)) {
    rulePolicy.value = 'DIRECT'
  }
}

function closeDetail(restoreFocus = true) {
  const closedKey = selecting.value
  selecting.value = null
  selectedLast.value = null
  detailFromClosed.value = false
  if (restoreFocus && closedKey && !coarsePointer()) {
    void nextTick(() => {
      const active = document.activeElement
      if (active && active !== document.body && !active.closest('.conn-inspector-panel')) return
      const target =
        document.querySelector<HTMLElement>(`[data-connection-id="${CSS.escape(closedKey)}"]`) ??
        document.querySelector<HTMLElement>('[data-testid="connection-search"]') ??
        document.querySelector<HTMLElement>('[data-testid="pause-connections"]')
      target?.focus({ preventScroll: true })
    })
  }
}

async function copySummary() {
  const row = detailSource.value
  if (!row) return
  const at = detailRow.value
    ? (paused.value && pausedAt.value && tab.value === 'active' ? pausedAt.value : Date.now())
    : (selectedLast.value?.closed_at_ms ?? selectedAt.value)
  const text = [
    tr('主机: {0}', { 0: row.host }),
    row.destination ? tr('目标地址: {0}', { 0: row.destination }) : '',
    row.process ? tr('进程: {0}', { 0: row.process }) : '',
    tr('规则: {0}', { 0: ruleText(row) }),
    tr('代理链: {0}', { 0: hopsOf(row).join(' → ') }),
    tr('下载: {0}', { 0: formatBytes(row.download) }),
    tr('上传: {0}', { 0: formatBytes(row.upload) }),
    tr('持续: {0}', { 0: formatDuration(row.start, at) }),
  ].filter(Boolean)
  await store.copyText(text.join('\n'), tr('已复制连接摘要'))
}

async function copyRule(rule: string) {
  await store.copyText(rule, tr('已复制规则：{0}', { 0: rule }))
}

function currentRuleScope() {
  const activeId = snap.value.active_id
  return activeId && !store.customProfileActive.value
    ? ({ kind: 'profile', profile_id: activeId } as const)
    : ({ kind: 'global' } as const)
}

function normalizeVisualRuleValue(type: VisualRuleType, raw: string): string {
  const trimmed = raw.trim()
  if (type === 'DOMAIN' || type === 'DOMAIN-SUFFIX' || type === 'DOMAIN-KEYWORD' || type === 'GEOSITE') {
    return trimmed.toLowerCase().replace(/^\.+|\.+$/g, '')
  }
  if (type === 'GEOIP') return trimmed.toUpperCase()
  return trimmed
}

function isDuplicateVisualRule(candidate: VisualRule): boolean {
  const scopeKey = candidate.scope.kind === 'profile' ? `profile:${candidate.scope.profile_id}` : 'global'
  const norm = normalizeVisualRuleValue(candidate.rule_type, candidate.value)
  return store.visualRules.value.rules.some((existing) => {
    if (!existing.enabled) return false
    const existingScope = existing.scope.kind === 'profile' ? `profile:${existing.scope.profile_id}` : 'global'
    return (
      existingScope === scopeKey &&
      existing.rule_type === candidate.rule_type &&
      normalizeVisualRuleValue(existing.rule_type, existing.value) === norm
    )
  })
}

function parseGeneratedVisualRule(ruleText: string): VisualRule | null {
  const parts = ruleText.split(',').map((part) => part.trim()).filter(Boolean)
  if (parts.length < 3) return null
  const rawType = parts[0]!.toUpperCase()
  if (!(VISUAL_RULE_TYPES as readonly string[]).includes(rawType)) return null
  const ruleType = rawType as VisualRuleType
  const value = parts[1]!
  const policy = parts[2]!
  const noResolve =
    visualRuleSupportsNoResolve(ruleType) &&
    parts.slice(3).some((flag) => flag.toLowerCase() === 'no-resolve')
  return {
    id: '',
    enabled: true,
    scope: currentRuleScope(),
    rule_type: ruleType,
    value,
    policy,
    no_resolve: noResolve,
    note: tr('来自连接详情'),
    position: 'prepend',
  }
}

async function quickAddVisualRule(candidate: VisualRule | null): Promise<boolean> {
  if (!candidate) {
    store.toast(tr('无法识别该规则类型'), 'error')
    return false
  }
  if (isDuplicateVisualRule(candidate)) {
    store.toast(tr('规则已存在，未重复添加'), 'info')
    return false
  }
  const res = await store.addVisualRule(candidate, true)
  return Boolean(res)
}

async function addRuleToVisualRules(ruleText: string) {
  const parsed = parseGeneratedVisualRule(ruleText)
  await quickAddVisualRule(parsed)
}

function ruleCandidateForRow(row: ConnectionRow, policy: string): VisualRule | null {
  const first = connectionRules(row, policy)[0]
  if (!first) return null
  return parseGeneratedVisualRule(first.rule)
}

function ruleCandidateForAgg(item: AggregatedConnectionRow, policy: string): VisualRule | null {
  if (viewMode.value === 'app') {
    if (item.unknown || !item.filterValue || item.filterValue === UNKNOWN_PROCESS_KEY) return null
    return {
      id: '',
      enabled: true,
      scope: currentRuleScope(),
      rule_type: 'PROCESS-NAME',
      value: item.filterValue,
      policy,
      no_resolve: false,
      note: tr('来自连接详情'),
      position: 'prepend',
    }
  }
  if (viewMode.value === 'domain') {
    const raw = item.label.trim()
    if (!raw || raw === '—') return null
    const ipInfo = extractEndpointIp(raw)
    if (ipInfo) {
      return {
        id: '',
        enabled: true,
        scope: currentRuleScope(),
        rule_type: ipInfo.v6 ? 'IP-CIDR6' : 'IP-CIDR',
        value: `${ipInfo.ip}/${ipInfo.v6 ? 128 : 32}`,
        policy,
        no_resolve: true,
        note: tr('来自连接详情'),
        position: 'prepend',
      }
    }
    const cleanHost = raw.replace(/:\d+$/, '').trim()
    if (!isDomainHost(cleanHost)) return null
    return {
      id: '',
      enabled: true,
      scope: currentRuleScope(),
      rule_type: 'DOMAIN-SUFFIX',
      value: cleanHost,
      policy,
      no_resolve: false,
      note: tr('来自连接详情'),
      position: 'prepend',
    }
  }
  return null
}

const quickRuleTarget = ref<{ label: string; makeRule: (policy: string) => VisualRule | null } | null>(null)

function triggerQuickRuleProxy(label: string, makeRule: (policy: string) => VisualRule | null) {
  const groups = manualGroupNames.value
  if (!groups.length) return
  if (groups.length === 1) {
    void quickAddVisualRule(makeRule(groups[0]!))
    return
  }
  quickRuleTarget.value = { label, makeRule }
}

async function applyQuickRuleGroup(policy: string) {
  const target = quickRuleTarget.value
  quickRuleTarget.value = null
  if (!target) return
  await quickAddVisualRule(target.makeRule(policy))
}

function writeRuleToOverride(rule: string) {
  const id = snap.value.active_id
  if (!id) {
    store.toast(tr('请先启用一份配置'), 'info')
    return
  }
  closeDetail()
  store.overrideRequest.value = { id, append: tr('# 由连接详情添加\n+rules:\n  - {0}\n', { 0: rule }) }
  store.go('profiles')
}

async function closeOne(row: ConnectionRow) {
  clearArmedClose()
  const result = await store.closeConnection(row.id)
  if (result && paused.value) {
    const key = idOf(row)
    const stillLive = result.connections.some((item) => idOf(item) === key || (row.id && item.id === row.id))
    if (!stillLive) {
      const before = frozenRows.value.length
      frozenRows.value = frozenRows.value.filter((item) => idOf(item) !== key && (!row.id || item.id !== row.id))
      const nextIds = new Set(frozenIds.value)
      nextIds.delete(key)
      frozenIds.value = nextIds
      if (frozenRows.value.length < before && frozenTotal.value > 0) {
        frozenTotal.value = Math.max(frozenRows.value.length, frozenTotal.value - 1)
      }
      const nextRates = new Map(frozenRates.value)
      nextRates.delete(key)
      frozenRates.value = nextRates
    }
  }
}

function onInlineCloseClick(row: ConnectionRow) {
  const key = idOf(row)
  if (armedCloseId.value === key) {
    void closeOne(row)
    return
  }
  if (!hoverHold.value && tab.value === 'active' && !paused.value) {
    hoverOrder.value = rows.value.map(idOf)
  }
  armedCloseId.value = key
  if (armedCloseTimer !== null) clearTimeout(armedCloseTimer)
  armedCloseTimer = setTimeout(() => {
    armedCloseTimer = null
    armedCloseId.value = null
    if (!hoverHold.value) hoverOrder.value = []
  }, 3000)
}

/** Without a search or route filter this closes everything; otherwise only the listed rows. */
function askCloseAll() {
  if (!rows.value.length) return
  // Only rows with a kernel id can be closed one by one; the count matches what is sent.
  const ids = isFiltered.value ? rows.value.map((row) => row.id).filter(Boolean) : null
  if (ids && !ids.length) return
  confirmIds.value = ids
  confirmCount.value = ids ? ids.length : Math.max(displayTotal.value, rows.value.length)
  confirmGroupLabel.value = null
  confirmAll.value = true
}

function askCloseAggregate(item: AggregatedConnectionRow) {
  if (tab.value !== 'active' || !item.rowIds.length) return
  confirmIds.value = [...item.rowIds]
  confirmCount.value = item.rowIds.length
  confirmGroupLabel.value = item.label
  confirmAll.value = true
}

async function disconnectAll() {
  confirmAll.value = false
  confirmGroupLabel.value = null
  clearArmedClose()
  const ids = confirmIds.value
  const result = await store.closeConnections(ids)
  if (result && paused.value) {
    // A paused list keeps its frozen rows; drop the ones the kernel was asked to close.
    const closed = ids ? new Set(ids) : null
    const live = new Set(result.connections.map((row) => idOf(row)))
    const before = frozenRows.value.length
    const nextRows = frozenRows.value.filter((row) =>
      closed ? !closed.has(row.id) || live.has(idOf(row)) : live.has(idOf(row)),
    )
    const removed = before - nextRows.length
    frozenRows.value = nextRows
    frozenIds.value = new Set(nextRows.map(idOf))
    if (removed > 0) {
      frozenTotal.value = Math.max(nextRows.length, frozenTotal.value - removed)
      const nextRates = new Map<string, { up: number; down: number }>()
      for (const row of nextRows) {
        const rate = frozenRates.value.get(idOf(row))
        if (rate) nextRates.set(idOf(row), rate)
      }
      frozenRates.value = nextRates
    }
  }
}

function confirmClearClosedAction() {
  confirmClearClosed.value = false
  store.clearClosedConnections()
}

function resetFilters() {
  query.value = ''
  routeFilter.value = 'all'
  protocolFilter.value = 'all'
  activeOnly.value = false
  quickProcess.value = null
  quickHost.value = null
  quickNode.value = null
  quickRule.value = null
  if (props.compact) viewMode.value = 'details'
}

function filterBy(value: string) {
  if (!value) return
  query.value = value
  closeDetail()
}

function openHeadMenu(event: MouseEvent) {
  if (props.compact || !connCols.customized.value) return
  event.preventDefault()
  ctxMenu.value = {
    x: event.clientX,
    y: event.clientY,
    items: [{ id: 'reset-cols', get label() { return tr('恢复默认列宽') }, icon: 'refresh' }],
  }
}

function buildQuickRuleMenuItems(canAdd: boolean): MenuItem[] {
  if (!canAdd) return []
  const items: MenuItem[] = [
    {
      id: 'quick-rule-direct',
      label: `${tr('一键添加规则')} · DIRECT`,
      icon: 'route',
      divider: true,
      testId: 'quick-rule-direct',
    },
    {
      id: 'quick-rule-reject',
      label: `${tr('一键添加规则')} · REJECT`,
      icon: 'shield',
      testId: 'quick-rule-reject',
    },
  ]
  if (manualGroupNames.value.length > 0) {
    items.push({
      id: 'quick-rule-proxy',
      label:
        manualGroupNames.value.length === 1
          ? `${tr('一键添加规则')} · ${manualGroupNames.value[0]}`
          : `${tr('一键添加规则')} · ${tr('走代理组')}`,
      icon: 'globe',
      testId: 'quick-rule-proxy',
    })
  }
  return items
}

function buildRowActions(row: ConnectionRow & { closed_at_ms?: number }): MenuItem[] {
  const entry = entryGroupOf(row)
  const rset = ruleSetOf(row)
  const directRule = connectionRules(row, 'DIRECT')[0]
  const canQuickRule = Boolean(ruleCandidateForRow(row, 'DIRECT'))
  const dnsDomain = dnsDomainOf(row)
  const items: MenuItem[] = [
    { id: 'detail', get label() { return tr('查看连接详情') }, icon: 'info' },
    { id: 'copy-host', get label() { return tr('复制目标主机') }, icon: 'copy' },
  ]
  if (row.host) items.push({ id: 'filter-host', get label() { return tr('筛选此主机') }, icon: 'filter' })
  if (row.process) {
    items.push({
      id: 'filter-process',
      label: tr('筛选进程「{0}」', { 0: processBasename(row.process) }),
      icon: 'filter',
    })
  }
  if (row.host || row.destination) {
    items.push({ id: 'match-rule', get label() { return tr('前往规则页匹配核验') }, icon: 'route' })
  }
  if (dnsDomain) {
    items.push({ id: 'dns-query', label: tr('DNS 查询「{0}」', { 0: dnsDomain }), icon: 'locate' })
  }
  items.push({ id: 'traffic-stats', get label() { return tr('查看流量统计') }, icon: 'activity' })
  if (entry) items.push({ id: 'open-group', label: tr('前往「{0}」', { 0: entry }), icon: 'globe' })
  if (rset) items.push({ id: 'open-ruleset', label: tr('查看规则集「{0}」', { 0: rset }), icon: 'database' })
  items.push(...buildQuickRuleMenuItems(canQuickRule))
  if (directRule) {
    items.push({ id: 'copy-direct', label: tr('复制直连规则 ({0})', { 0: directRule.label }), icon: 'route' })
    if (snap.value.active_id) {
      items.push({ id: 'write-direct', get label() { return tr('添加直连覆写') }, icon: 'layers' })
    }
  }
  if (tab.value === 'active' && !row.closed_at_ms) {
    items.push({ id: 'close', get label() { return tr('断开此连接') }, icon: 'x', danger: true })
  }
  return items
}

function buildAggActions(item: AggregatedConnectionRow): MenuItem[] {
  const canQuickRule = Boolean(ruleCandidateForAgg(item, 'DIRECT'))
  const items: MenuItem[] = [
    { id: 'agg-detail', get label() { return tr('查看明细') }, icon: 'list' },
  ]
  if (viewMode.value === 'domain' && item.hasHost && isDomainHost(item.label)) {
    items.push({ id: 'agg-dns', label: tr('DNS 查询「{0}」', { 0: item.label }), icon: 'locate' })
  }
  items.push(...buildQuickRuleMenuItems(canQuickRule))
  items.push({ id: 'traffic-stats', get label() { return tr('查看流量统计') }, icon: 'activity', divider: canQuickRule })
  if (tab.value === 'active' && item.rowIds.length) {
    items.push({
      id: 'agg-close',
      label: tr('断开该组 {0} 条连接', { 0: item.rowIds.length }),
      icon: 'x',
      danger: true,
    })
  }
  return items
}

function openRowMenu(row: ConnectionRow & { closed_at_ms?: number }, event: MouseEvent) {
  if (props.compact) return
  event.preventDefault()
  ctxMenu.value = { x: event.clientX, y: event.clientY, items: buildRowActions(row), row }
}

function openAggMenu(item: AggregatedConnectionRow, event: MouseEvent) {
  if (props.compact) return
  event.preventDefault()
  ctxMenu.value = { x: event.clientX, y: event.clientY, items: buildAggActions(item), agg: item }
}

function openAggCardMenu(item: AggregatedConnectionRow, event: MouseEvent) {
  const trigger = event.currentTarget as HTMLElement | null
  const rect = trigger?.getBoundingClientRect()
  const x = rect && (rect.width || rect.height) ? rect.right : event.clientX
  const y = rect && (rect.width || rect.height) ? rect.bottom + 4 : event.clientY
  ctxMenu.value = { x, y, items: buildAggActions(item), agg: item, trigger }
}

function openCardMenu(row: ConnectionRow & { closed_at_ms?: number }, event: MouseEvent) {
  const trigger = event.currentTarget as HTMLElement | null
  const rect = trigger?.getBoundingClientRect()
  const x = rect && (rect.width || rect.height) ? rect.right : event.clientX
  const y = rect && (rect.width || rect.height) ? rect.bottom + 4 : event.clientY
  ctxMenu.value = { x, y, items: buildRowActions(row), row, trigger }
}

function closeContextMenu(restoreFocus = true) {
  const trigger = ctxMenu.value?.trigger ?? null
  ctxMenu.value = null
  if (restoreFocus && trigger && !coarsePointer()) {
    void nextTick(() => {
      if (document.contains(trigger)) trigger.focus({ preventScroll: true })
    })
  }
}

function onContextSelect(item: MenuItem) {
  const row = ctxMenu.value?.row
  const agg = ctxMenu.value?.agg
  ctxMenu.value = null
  if (item.id === 'reset-cols') {
    connCols.resetAll()
    return
  }
  if (item.id === 'traffic-stats') {
    store.openTrafficStats()
    return
  }
  if (agg) {
    if (item.id === 'agg-detail') selectAggregate(agg)
    else if (item.id === 'agg-dns') store.openDnsQuery(agg.label)
    else if (item.id === 'agg-close') askCloseAggregate(agg)
    else if (item.id === 'quick-rule-direct') void quickAddVisualRule(ruleCandidateForAgg(agg, 'DIRECT'))
    else if (item.id === 'quick-rule-reject') void quickAddVisualRule(ruleCandidateForAgg(agg, 'REJECT'))
    else if (item.id === 'quick-rule-proxy') {
      triggerQuickRuleProxy(agg.label, (policy) => ruleCandidateForAgg(agg, policy))
    }
    return
  }
  if (!row) return
  const directRule = connectionRules(row, 'DIRECT')[0]
  if (item.id === 'detail') openDetail(row)
  else if (item.id === 'copy-host') void store.copyText(row.host || row.destination, tr('已复制目标主机'))
  else if (item.id === 'filter-host') filterBy(row.host)
  else if (item.id === 'filter-process') filterBy(row.process)
  else if (item.id === 'match-rule') openConnectionRuleMatch(row, false)
  else if (item.id === 'dns-query') store.openDnsQuery(dnsDomainOf(row) ?? undefined)
  else if (item.id === 'open-group') {
    const entry = entryGroupOf(row)
    if (entry) {
      saveReturnContext('proxies', false)
      store.go('proxies', entry)
    }
  } else if (item.id === 'open-ruleset') {
    const rset = ruleSetOf(row)
    if (rset) {
      saveReturnContext('resources', false)
      store.openProvider('rule', rset)
    }
  } else if (item.id === 'quick-rule-direct') void quickAddVisualRule(ruleCandidateForRow(row, 'DIRECT'))
  else if (item.id === 'quick-rule-reject') void quickAddVisualRule(ruleCandidateForRow(row, 'REJECT'))
  else if (item.id === 'quick-rule-proxy') {
    triggerQuickRuleProxy(row.host || row.process || row.destination, (policy) => ruleCandidateForRow(row, policy))
  } else if (item.id === 'copy-direct' && directRule) void copyRule(directRule.rule)
  else if (item.id === 'write-direct' && directRule) writeRuleToOverride(directRule.rule)
  else if (item.id === 'close') void closeOne(row)
}

function rowDuration(row: ConnectionRow & { closed_at_ms?: number }): string {
  if (row.closed_at_ms) return formatDuration(row.start, row.closed_at_ms)
  if (paused.value && pausedAt.value && tab.value === 'active') {
    return formatDuration(row.start, pausedAt.value)
  }
  return formatDuration(row.start)
}

function closedTimeText(row: ConnectionRow & { closed_at_ms?: number }): string {
  return row.closed_at_ms ? formatClock((row as ClosedConnectionRow).closed_at_ms) : '—'
}

function escapeCsvCell(value: string | number | boolean): string {
  let text = String(value)
  if (/^[\t\r ]*[=+\-@\t\r]/.test(text)) {
    text = `'${text}`
  }
  if (/[",\r\n]/.test(text)) {
    return `"${text.replace(/"/g, '""')}"`
  }
  return text
}

function buildExportTimestamp(): string {
  const now = new Date()
  const pad = (n: number) => String(n).padStart(2, '0')
  return `${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}`
}

function buildConnectionsCsv(list: readonly (ConnectionRow & { closed_at_ms?: number })[]): string {
  const header = [
    'id',
    'status',
    'host',
    'destination',
    'source',
    'network',
    'type',
    'process',
    'rule',
    'rule_payload',
    'chains',
    'outbound',
    'upload',
    'download',
    'start',
    'closed_at',
  ]
  const lines = [header.join(',')]
  for (const row of list) {
    const status = row.closed_at_ms || tab.value === 'closed' ? 'closed' : 'active'
    const chains = hopsOf(row).join(' -> ')
    const closedAt = row.closed_at_ms ? new Date(row.closed_at_ms).toISOString() : ''
    lines.push(
      [
        row.id,
        status,
        row.host,
        row.destination,
        row.source,
        row.network,
        row.conn_type,
        row.process,
        row.rule,
        row.rule_payload,
        chains,
        row.outbound,
        row.upload,
        row.download,
        row.start,
        closedAt,
      ]
        .map(escapeCsvCell)
        .join(','),
    )
  }
  return `\uFEFF${lines.join('\r\n')}\r\n`
}

function buildConnectionsJson(list: readonly (ConnectionRow & { closed_at_ms?: number })[]): string {
  const records = list.map((row) => ({
    id: row.id,
    status: row.closed_at_ms || tab.value === 'closed' ? 'closed' : 'active',
    host: row.host,
    destination: row.destination,
    source: row.source,
    network: row.network,
    type: row.conn_type,
    process: row.process,
    rule: row.rule,
    rule_payload: row.rule_payload,
    chains: hopsOf(row),
    outbound: row.outbound,
    upload: row.upload,
    download: row.download,
    start: row.start,
    closed_at: row.closed_at_ms ? new Date(row.closed_at_ms).toISOString() : null,
  }))
  return `${JSON.stringify(records, null, 2)}\n`
}

function triggerBrowserDownload(content: string, mime: string, filename: string) {
  const blob = new Blob([content], { type: mime })
  const url = URL.createObjectURL(blob)
  let clicked = false
  try {
    const link = document.createElement('a')
    link.href = url
    link.download = filename
    link.style.display = 'none'
    document.body.appendChild(link)
    link.click()
    link.remove()
    clicked = true
  } finally {
    if (clicked) {
      const timer = setTimeout(() => {
        pendingRevokes.delete(timer)
        URL.revokeObjectURL(url)
      }, REVOKE_DELAY_MS)
      pendingRevokes.set(timer, url)
    } else {
      URL.revokeObjectURL(url)
    }
  }
}

async function exportCurrentView(format: 'csv' | 'json') {
  if (!rows.value.length) return
  const filename = `billow-connections-${tab.value}-${buildExportTimestamp()}.${format}`
  const content = format === 'csv' ? buildConnectionsCsv(rows.value) : buildConnectionsJson(rows.value)
  const mime = format === 'csv' ? 'text/csv;charset=utf-8' : 'application/json;charset=utf-8'
  try {
    const savedPath = await store.exportConnections(filename, content)
    if (savedPath) {
      store.toast(tr('已导出到 {0}', { 0: savedPath }), 'success')
      return
    }
    triggerBrowserDownload(content, mime, filename)
    store.toast(tr('连接列表已导出'), 'success')
  } catch (error) {
    store.toast(
      tr('导出失败：{0}', { 0: error instanceof Error ? error.message : String(error) }),
      'error',
    )
  }
}

/** Sort choices, including the cumulative totals that have no column of their own; the badge names the current one. */
const sortMenuItem = computed<MenuItem>(() => {
  const grouped = viewMode.value !== 'details'
  const closed = tab.value === 'closed'
  const options: { id: string; label: string }[] = grouped
    ? closed ? AGG_CLOSED_SORTS : AGG_SORTS
    : closed ? CLOSED_SORTS : SORTS
  const labelOf = (item: { id: string; label: string }) =>
    item.id === 'download' ? tr('累计下载') : item.id === 'upload' ? tr('累计上传') : item.label
  const key: string = grouped ? aggSortKey.value : sortKey.value
  const arrow = (grouped ? aggSortDir.value : sortDir.value) === 'asc' ? '↑' : '↓'
  const current = options.find((item) => item.id === key)
  return {
    id: 'sort',
    label: tr('排序方式'),
    icon: 'sort',
    badge: current ? `${labelOf(current)} ${arrow}` : undefined,
    testId: 'connection-sort-menu',
    children: options.map((item) => ({
      id: `sort:${item.id}`,
      label: labelOf(item),
      checked: item.id === key,
      badge: item.id === key ? arrow : undefined,
      testId: `connection-sort-option-${item.id}`,
    })),
  }
})

const moreItems = computed<MenuItem[]>(() => {
  const items: MenuItem[] = []
  // The desktop grouped table sorts by every total from its headers; phone cards have none.
  const sortable = props.compact || viewMode.value === 'details'
  if (sortable) items.push(sortMenuItem.value)
  const noRowsReason = isFiltered.value
    ? tr('没有匹配的连接')
    : tab.value === 'closed'
      ? tr('暂无已关闭连接')
      : tr('没有当前连接')
  items.push(
    {
      id: 'export-csv',
      label: tr('导出 CSV'),
      icon: 'download',
      divider: sortable,
      disabled: !rows.value.length,
      reason: noRowsReason,
      testId: 'export-connections-csv',
    },
    {
      id: 'export-json',
      label: tr('导出 JSON'),
      icon: 'download',
      disabled: !rows.value.length,
      reason: noRowsReason,
      testId: 'export-connections-json',
    },
  )
  if (!props.compact && connCols.customized.value) {
    items.push({
      id: 'reset-cols',
      label: tr('恢复列宽'),
      icon: 'refresh',
      divider: true,
      testId: 'reset-conn-cols',
    })
  }
  if (tab.value === 'closed') {
    items.push({
      id: 'clear-closed',
      label: tr('清空记录'),
      icon: 'trash',
      danger: true,
      divider: true,
      disabled: !closedRows.value.length,
      reason: tr('暂无已关闭连接'),
      testId: 'clear-closed-connections',
    })
  } else {
    items.push({
      id: 'disconnect-all',
      label: isFiltered.value ? tr('关闭筛选结果') : tr('全部关闭'),
      icon: 'x',
      danger: true,
      divider: true,
      disabled: !rows.value.length,
      reason: isFiltered.value ? tr('没有匹配的连接') : tr('没有当前连接'),
      testId: 'disconnect-all',
    })
    if (closedRows.value.length > 0) {
      items.push({
        id: 'clear-closed',
        label: tr('清空记录'),
        icon: 'trash',
        badge: closedRows.value.length,
        danger: true,
        testId: 'clear-closed-connections',
      })
    }
  }
  return items
})

function onMore(item: MenuItem) {
  // Same as a column header: choosing the current key again reverses the order.
  if (item.id.startsWith('sort:')) {
    const key = item.id.slice('sort:'.length)
    if (viewMode.value === 'details') toggleColumnSort(key as SortKey)
    else toggleAggSort(key as AggregateSortKey)
  }
  else if (item.id === 'export-csv') void exportCurrentView('csv')
  else if (item.id === 'export-json') void exportCurrentView('json')
  else if (item.id === 'reset-cols') connCols.resetAll()
  else if (item.id === 'clear-closed') confirmClearClosed.value = true
  else if (item.id === 'disconnect-all') askCloseAll()
}

</script>

<template>
  <div class="page connections">
    <PageToolbar
      v-model="query"
      :hide-search="!showToolbar"
      class="conn-toolbar"
      :class="{ 'is-compact': compact }"
      data-testid="connection-toolbar"
      :placeholder="compact ? tr('搜索（-排除 /正则/）') : tr('搜索连接（支持 -排除 /正则/）')"
      :search-label="tr('按主机、进程、规则或节点筛选')"
      :count="searchCount"
      menu-in-back-bar
      :menu-items="snap.connected ? moreItems : []"
      :menu-info="menuInfo"
      :menu-label="tr('更多操作')"
      search-test-id="connection-search"
      @select="onMore"
    >
      <template #heading>
        <LargeTitleHeader :title="tr('连接')" />
      </template>
      <template v-if="showToolbar" #filters>
        <!-- One control group: the state and the outbound route filter the same list and combine freely. -->
        <div
          ref="scopeGroup"
          v-drag-scroll
          class="conn-scope"
          :class="{ 'is-compact-scope': compact }"
          role="group"
          :aria-label="tr('状态与出站筛选')"
          aria-describedby="connection-summary"
          data-testid="connection-scope"
        >
          <Segmented
            :model-value="tab"
            :options="tabOptions"
            :block="compact"
            size="sm"
            :label="tr('连接范围')"
            data-testid="connection-tab"
            @update:model-value="setTab"
          />
          <span v-if="!compact" class="conn-scope-sep" aria-hidden="true" />
          <Segmented
            v-model="routeFilter"
            :options="routeOptions"
            :block="compact"
            size="sm"
            :label="tr('出站分流筛选')"
            data-testid="connection-route-filter"
          />
        </div>
        <Segmented
          v-if="!compact"
          v-model="viewMode"
          :options="viewModeOptions"
          size="sm"
          :label="tr('查看方式')"
          data-testid="connection-view-mode"
        />
      </template>
      <template #headerActions>
        <button
          v-if="snap.connected && tab === 'active' && showToolbar"
          type="button"
          class="btn ghost sm mobile-back-pause"
          :aria-label="paused ? tr('继续') : tr('暂停')"
          :title="paused ? tr('继续') : tr('暂停')"
          :class="{ active: paused }"
          :aria-pressed="paused"
          data-testid="pause-connections"
          @click="togglePause"
        >
          <Icon :name="paused ? 'play' : 'pause'" :size="compact ? 16 : 14" />
          <span>{{ paused ? tr('继续') : tr('暂停') }}</span>
        </button>
      </template>
      <template #actions>
        <button
          v-if="showToolbar && tab === 'active' && viewMode === 'details' && rows.length > 0"
          type="button"
          class="btn ghost sm tool-btn"
          :class="{ active: batchMode }"
          :aria-pressed="batchMode"
          :title="batchMode ? tr('退出多选') : tr('多选批量关闭')"
          data-testid="toggle-conn-batch"
          @click="toggleBatchMode"
        >
          <Icon name="list" :size="14" />
          <span v-if="!compact" class="filter-toggle-label">{{ batchMode ? tr('完成') : tr('多选') }}</span>
        </button>
        <div
          v-if="showToolbar && !compact && viewMode === 'details'"
          ref="columnsAnchorRef"
          class="conn-cols-anchor"
          @keydown.esc.stop.prevent="columnsMenuOpen = false"
        >
          <button
            type="button"
            class="btn ghost sm tool-btn"
            :class="{ active: columnsMenuOpen || hasCustomVisibleCols }"
            :aria-expanded="columnsMenuOpen"
            :aria-label="tr('显示列')"
            :title="tr('选择显示列')"
            data-testid="conn-columns-toggle"
            @click.stop="columnsMenuOpen = !columnsMenuOpen"
          >
            <Icon name="sliders" :size="14" />
            <span class="filter-toggle-label">{{ tr('列') }}</span>
          </button>
          <div
            v-if="columnsMenuOpen"
            class="conn-columns-popover"
            role="dialog"
            :aria-label="tr('显示列')"
            data-testid="conn-columns-popover"
            @click.stop
          >
            <div class="conn-columns-head">
              <strong class="small">{{ tr('显示列') }}</strong>
              <button
                v-if="hasCustomVisibleCols"
                type="button"
                class="link-btn small"
                data-testid="conn-cols-reset-visible"
                @click="resetVisibleCols"
              >{{ tr('恢复默认') }}</button>
            </div>
            <label v-for="colId in TOGGLEABLE_COL_ORDER" :key="colId" class="conn-col-option">
              <input
                type="checkbox"
                :checked="visibleCols[colId]"
                :data-testid="`conn-col-toggle-${colId}`"
                @change="toggleColVisible(colId)"
              />
              <span>{{ COL_LABELS[colId] }}</span>
            </label>
          </div>
        </div>
        <button
          v-if="showToolbar && hasFilterTrigger"
          type="button"
          class="btn ghost sm tool-btn filter-drawer-toggle conn-filter-toggle"
          :class="{ active: filtersOpen || filterBadgeCount > 0 }"
          :aria-expanded="filtersOpen"
          :aria-pressed="filtersOpen"
          aria-controls="conn-filter-drawer"
          :aria-label="filtersOpen ? tr('收起快捷筛选') : tr('展开快捷筛选')"
          :title="filtersOpen ? tr('收起快捷筛选') : tr('展开快捷筛选')"
          data-testid="toggle-conn-filters"
          @click="toggleFiltersDrawer"
        >
          <Icon name="filter" :size="14" />
          <span class="filter-toggle-label">{{ tr('筛选') }}</span>
          <span v-if="filterBadgeCount" class="proxy-quick-count mono" data-testid="conn-quick-filter-badge">{{ filterBadgeCount }}</span>
        </button>
        <button
          v-if="showToolbar && !compact && isFiltered"
          type="button"
          class="btn ghost sm"
          data-testid="reset-connection-toolbar"
          @click="resetFilters"
        > {{ tr('重置') }} </button>
      </template>
    </PageToolbar>

    <div
      v-if="snap.connected && showToolbar"
      class="conn-session-summary small muted"
      role="status"
      data-testid="conn-session-summary"
    >
      <span class="conn-session-metric mono" data-testid="conn-session-count">
        <template v-if="tab === 'active'">
          {{ isFiltered ? tr('筛选 {0} / {1} 活跃', { 0: rows.length, 1: displayTotal }) : tr('{0} 活跃', { 0: displayTotal }) }}
        </template>
        <template v-else>
          {{ isFiltered ? tr('筛选 {0} / {1} 已关闭', { 0: rows.length, 1: closedRows.length }) : tr('{0} 已关闭', { 0: closedRows.length }) }}
        </template>
      </span>
      <span v-if="tab === 'active'" class="conn-session-sep" aria-hidden="true">·</span>
      <span v-if="tab === 'active'" class="conn-session-metric mono" data-testid="conn-session-speed">
        ↓ {{ formatSpeed(displayDownSpeed) }} · ↑ {{ formatSpeed(displayUpSpeed) }}
      </span>
      <span class="conn-session-sep" aria-hidden="true">·</span>
      <span class="conn-session-metric mono" data-testid="conn-session-totals">
        {{ tr('累计') }} ↓ {{ formatBytes(displayDown) }} · ↑ {{ formatBytes(displayUp) }}
      </span>
    </div>

    <div
      v-if="!compact && showToolbar && (quickNode || quickRule)"
      class="conn-active-chips"
      role="region"
      :aria-label="tr('当前下钻筛选')"
      data-testid="conn-drilldown-chips"
    >
      <button
        v-if="quickNode"
        type="button"
        class="chip-btn conn-active-chip active"
        data-testid="conn-active-chip-node"
        @click="quickNode = null"
      >
        <span class="conn-quick-label">{{ tr('节点') }}: {{ quickNode }}</span>
        <Icon name="x" :size="12" />
      </button>
      <button
        v-if="quickRule"
        type="button"
        class="chip-btn conn-active-chip active"
        data-testid="conn-active-chip-rule"
        @click="quickRule = null"
      >
        <span class="conn-quick-label">{{ tr('规则') }}: {{ quickRule }}</span>
        <Icon name="x" :size="12" />
      </button>
    </div>

    <div
      v-if="batchMode && snap.connected && tab === 'active' && viewMode === 'details'"
      class="conn-batch-bar"
      role="region"
      :aria-label="tr('批量关闭连接')"
      data-testid="conn-batch-bar"
    >
      <button
        type="button"
        class="btn ghost sm"
        data-testid="conn-batch-select-all"
        @click="toggleSelectAllConns"
      >
        {{ allVisibleSelected ? tr('取消全选') : tr('全选当前') }}
      </button>
      <span class="muted small mono" data-testid="conn-batch-count">{{ tr('已选 {0} 条', { 0: selectedConnIds.size }) }}</span>
      <span class="grow" />
      <button
        type="button"
        class="btn danger sm"
        :disabled="selectedConnIds.size === 0"
        data-testid="conn-batch-close"
        @click="closeSelectedConnections"
      >
        <Icon name="x" :size="13" />
        {{ tr('关闭已选') }}
      </button>
      <button
        type="button"
        class="btn ghost sm"
        data-testid="conn-batch-done"
        @click="toggleBatchMode"
      >
        {{ tr('完成') }}
      </button>
    </div>

    <span id="connection-summary" class="sr-only" data-testid="connection-summary">
      <template v-if="!snap.connected">{{ tr('未连接') }}</template>
      <template v-else-if="tab === 'closed'">
        <template v-if="isFiltered">{{ tr('当前筛选 {0} / 共 {1} 条已关闭连接', { 0: rows.length, 1: closedRows.length }) }}</template>
        <template v-else>{{ tr('已记录') }} {{ closedRows.length }} {{ tr('条已关闭连接') }}</template>
      </template>
      <template v-else-if="isFiltered">{{ tr('当前筛选 {0} / 共 {1} 条活动连接', { 0: rows.length, 1: displayTotal }) }}</template>
      <template v-else>{{ displayTotal }} {{ tr('个活动连接') }}</template>
    </span>

    <details v-if="snap.smart_events.length" class="card smart-events-card small" data-testid="smart-route-events">
      <summary class="smart-events-summary">
        <Icon name="sparkles" :size="14" class="smart-events-icon" />
        <span class="smart-events-title">{{ tr('近期 Smart 诊断') }}</span>
        <span class="mono muted">{{ snap.smart_events.length }}</span>
        <Icon name="chevron-right" :size="14" class="smart-events-chevron muted" />
      </summary>
      <ul class="smart-events-list">
        <li v-for="(event, index) in snap.smart_events" :key="index" class="smart-event-item">
          <time class="smart-event-time mono">{{ formatClock(event.time_ms) }}</time>
          <span class="smart-event-text grow">{{ [event.group, event.member, smartDecisionLabel(event.reason, 'reason'), smartDecisionLabel(event.phase, 'phase')].filter(Boolean).join(' · ') }}</span>
          <span v-if="event.count > 1" class="mono muted smart-event-count">× {{ event.count }}</span>
        </li>
      </ul>
    </details>

    <div
      v-if="compact && showToolbar && activeMobileFilterChips.length"
      class="conn-active-chips"
      role="region"
      :aria-label="tr('筛选')"
      data-testid="conn-active-chips"
    >
      <button
        v-for="chip in activeMobileFilterChips"
        :key="chip.id"
        type="button"
        class="chip-btn conn-active-chip active"
        :data-testid="`conn-active-chip-${chip.id}`"
        @click="chip.clear()"
      >
        <span class="conn-quick-label">{{ chip.label }}</span>
        <Icon name="x" :size="12" />
      </button>
      <button
        type="button"
        class="btn ghost sm conn-active-reset"
        data-testid="reset-connection-toolbar"
        @click="resetFilters"
      >
        {{ tr('重置') }}
      </button>
    </div>

    <div
      v-if="!compact && showToolbar && filtersOpen && hasAvailableQuickFilters"
      id="conn-filter-drawer"
      class="conn-filter-drawer"
      role="region"
      :aria-label="tr('快捷筛选')"
      data-testid="conn-filter-drawer"
    >
      <div class="conn-quick-row">
        <div
          v-if="protocolCounts.tcp > 0 || protocolFilter === 'tcp' || protocolCounts.udp > 0 || protocolFilter === 'udp' || tab === 'active'"
          class="conn-quick-group"
          role="group"
          :aria-label="tr('协议与状态')"
        >
          <span class="drawer-row-label" aria-hidden="true">{{ tr('类型') }}</span>
          <button
            v-if="protocolCounts.tcp > 0 || protocolFilter === 'tcp'"
            type="button"
            class="chip-btn conn-quick-chip"
            :class="{ active: protocolFilter === 'tcp' }"
            :aria-pressed="protocolFilter === 'tcp'"
            data-testid="conn-filter-tcp"
            @click="protocolFilter = protocolFilter === 'tcp' ? 'all' : 'tcp'"
          >
            <span>TCP</span>
            <span class="proxy-quick-count mono">{{ protocolCounts.tcp }}</span>
          </button>
          <button
            v-if="protocolCounts.udp > 0 || protocolFilter === 'udp'"
            type="button"
            class="chip-btn conn-quick-chip"
            :class="{ active: protocolFilter === 'udp' }"
            :aria-pressed="protocolFilter === 'udp'"
            data-testid="conn-filter-udp"
            @click="protocolFilter = protocolFilter === 'udp' ? 'all' : 'udp'"
          >
            <span>UDP</span>
            <span class="proxy-quick-count mono">{{ protocolCounts.udp }}</span>
          </button>
          <button
            v-if="tab === 'active'"
            type="button"
            class="chip-btn conn-quick-chip"
            :class="{ active: activeOnly }"
            :aria-pressed="activeOnly"
            data-testid="conn-filter-active"
            @click="activeOnly = !activeOnly"
          >
            <span>{{ tr('活动传输中') }}</span>
            <span v-if="activeTransferCount" class="proxy-quick-count mono">{{ activeTransferCount }}</span>
          </button>
        </div>

        <div
          v-if="topProcesses.length"
          class="conn-quick-group"
          role="group"
          :aria-label="tr('高频进程')"
        >
          <span class="drawer-row-label">{{ tr('进程') }}</span>
          <button
            v-for="item in topProcesses"
            :key="item.name"
            type="button"
            class="chip-btn conn-quick-chip"
            :class="{ active: quickProcess === item.name }"
            :aria-pressed="quickProcess === item.name"
            :data-testid="`conn-filter-process-${item.name}`"
            :title="`${item.name === UNKNOWN_PROCESS_KEY ? tr('未知进程') : item.name} · ${item.count}`"
            @click="quickProcess = quickProcess === item.name ? null : item.name"
          >
            <span class="conn-quick-label">{{ item.name === UNKNOWN_PROCESS_KEY ? tr('未知进程') : item.name }}</span>
            <span class="proxy-quick-count mono">{{ item.count }}</span>
          </button>
        </div>

        <div
          v-if="topHosts.length"
          class="conn-quick-group"
          role="group"
          :aria-label="tr('高频主机')"
        >
          <span class="drawer-row-label">{{ tr('主机') }}</span>
          <button
            v-for="item in topHosts"
            :key="item.name"
            type="button"
            class="chip-btn conn-quick-chip"
            :class="{ active: quickHost === item.name }"
            :aria-pressed="quickHost === item.name"
            :data-testid="`conn-filter-host-${item.name}`"
            :title="`${item.name} · ${item.count}`"
            @click="quickHost = quickHost === item.name ? null : item.name"
          >
            <span class="conn-quick-label">{{ item.name }}</span>
            <span class="proxy-quick-count mono">{{ item.count }}</span>
          </button>
        </div>

        <button
          v-if="hasQuickFilter"
          type="button"
          class="btn ghost sm conn-quick-reset"
          data-testid="reset-conn-quick-filters"
          @click="resetFilters"
        >
          <Icon name="x" :size="13" />
          {{ tr('重置筛选') }}
        </button>
      </div>
    </div>

    <div
      v-if="snap.connected && paused && tab === 'active'"
      class="banner paused-bar small"
      role="status"
      aria-live="polite"
      data-testid="connections-paused-bar"
    >
      <Icon name="pause" :size="14" />
      <span class="grow">
        {{ tr('列表已暂停于') }} {{ formatClock(pausedAt ?? 0) }}
        <template v-if="newCount">{{ tr('· 已缓存') }} <span data-testid="new-connections">{{ newCount }} {{ tr('条新连接') }}</span></template>
      </span>
      <button type="button" class="btn ghost sm" data-testid="resume-connections-bar" @click="resume()">
        <Icon name="play" :size="13" />{{ tr('继续刷新') }} </button>
    </div>

    <div
      v-if="snap.connected && returnNotice"
      class="banner info small"
      role="status"
      aria-live="polite"
      data-testid="connection-return-notice"
    >
      <Icon name="info" :size="14" />
      <span class="grow">{{ returnNotice }}</span>
      <button
        type="button"
        class="icon-btn sm"
        :aria-label="tr('关闭提示')"
        data-testid="dismiss-return-notice"
        @click="returnNotice = null"
      >
        <Icon name="x" :size="14" />
      </button>
    </div>

    <p
      v-if="snap.connected && !snap.connections_error && hiddenRows && activeSourceRows.length"
      class="small muted conn-slice-notice"
      role="status"
      :data-testid="viewMode === 'details' ? 'connection-slice-notice' : 'aggregate-slice-notice'"
    >
      {{ tr('内核仅返回前 {0} 条连接，共 {1} 条', { 0: activeSourceRows.length, 1: displayTotal }) }}
    </p>

    <div class="conn-workspace" :class="{ 'is-split': splitInspector && selecting !== null }">
      <div class="conn-main-pane">
    <EmptyState v-if="!snap.connected" compact variant="unavailable" icon="activity" :title="tr('未连接')" :description="tr('连接后这里会实时显示经过 Billow 的连接。')">
      <template #action>
        <button
          type="button"
          class="btn primary sm"
          :disabled="store.connecting.value"
          :aria-busy="store.connecting.value || undefined"
          data-testid="empty-connect"
          @click="store.connect()"
        >
          <span v-if="store.connecting.value" class="spinner xs" aria-hidden="true" />
          <Icon v-else :name="store.hasProfiles.value ? 'power' : 'plus'" :size="14" />
          {{ store.hasProfiles.value ? (store.connecting.value ? tr('连接中') : tr('立即连接')) : tr('添加配置') }}
        </button>
      </template>
    </EmptyState>
    <EmptyState v-else-if="tab === 'active' && snap.connections_error" variant="error" :title="tr('读取失败')" :description="snap.connections_error">
      <template #action>
        <button type="button" class="btn ghost sm" data-testid="retry-connections" @click="store.refresh()">{{ tr('重试') }}</button>
      </template>
    </EmptyState>
    <EmptyState
      v-else-if="hiddenRows && !activeSourceRows.length"
      variant="unavailable"
      icon="activity"
      :title="tr('内核未返回连接明细')"
      :description="tr('活动 {0}', { 0: displayTotal })"
    >
      <template #action>
        <button type="button" class="btn ghost sm" @click="store.refresh()">{{ tr('刷新') }}</button>
      </template>
    </EmptyState>
    <EmptyState v-else-if="!rows.length && isFiltered" variant="no-match" :title="tr('没有匹配的连接')" :description="tr('换一个关键词或切换出站范围，或清空当前筛选。')">
      <template #action>
        <button type="button" class="btn ghost sm" data-testid="clear-connection-filter" @click="resetFilters">{{ tr('清空筛选') }}</button>
      </template>
    </EmptyState>
    <EmptyState
      v-else-if="!rows.length && tab === 'closed'"
      variant="no-data"
      icon="clock"
      :title="tr('暂无已关闭连接')"
      :description="tr('本次连接期间结束的请求会自动保留在这里，便于排查规则与节点链路。')"
    />
    <EmptyState v-else-if="!rows.length" variant="no-data" icon="activity" :title="tr('没有当前连接')" :description="tr('应用发起连接后会出现在这里。')">
      <template #action>
        <button type="button" class="btn ghost sm" @click="store.refresh()">{{ tr('刷新') }}</button>
      </template>
    </EmptyState>

    <template v-else>
      <div
        v-if="viewMode !== 'details' && !compact"
        ref="aggTableScroll"
        class="card table-card conn-table conn-agg-table"
        :class="{ paused: paused && tab === 'active' }"
        data-testid="connection-aggregate-table"
        @scroll="aggTable.onScroll"
      >
      <table class="table virtual conn-agg-table-inner">
        <thead>
          <tr>
            <th class="col-agg-name">{{ aggColumnHeader }}</th>
            <th class="num col-agg-count" :aria-sort="ariaAggSortOf('count')">
              <button type="button" class="th-sort num" :class="{ active: aggSortKey === 'count' }" data-testid="agg-sort-count" @click="toggleAggSort('count')">
                {{ tr('连接数') }}
                <Icon v-if="aggSortKey === 'count'" :name="aggSortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
            </th>
            <th v-if="tab === 'active'" class="num col-agg-speed" :aria-sort="ariaAggSortOf('speed')">
              <button type="button" class="th-sort num" :class="{ active: aggSortKey === 'speed' }" data-testid="agg-sort-speed" @click="toggleAggSort('speed')">
                {{ tr('实时速率') }}
                <Icon v-if="aggSortKey === 'speed'" :name="aggSortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
            </th>
            <th class="num col-agg-bytes" :aria-sort="ariaAggSortOf('download')">
              <button type="button" class="th-sort num" :class="{ active: aggSortKey === 'download' }" data-testid="agg-sort-download" @click="toggleAggSort('download')">
                {{ tr('下载') }}
                <Icon v-if="aggSortKey === 'download'" :name="aggSortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
            </th>
            <th class="num col-agg-bytes" :aria-sort="ariaAggSortOf('upload')">
              <button type="button" class="th-sort num" :class="{ active: aggSortKey === 'upload' }" data-testid="agg-sort-upload" @click="toggleAggSort('upload')">
                {{ tr('上传') }}
                <Icon v-if="aggSortKey === 'upload'" :name="aggSortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
            </th>
            <th class="num col-agg-bytes" :aria-sort="ariaAggSortOf('total')">
              <button type="button" class="th-sort num" :class="{ active: aggSortKey === 'total' }" data-testid="agg-sort-total" @click="toggleAggSort('total')">
                {{ tr('总流量') }}
                <Icon v-if="aggSortKey === 'total'" :name="aggSortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
            </th>
            <th v-if="tab === 'active'" class="col-action" />
          </tr>
        </thead>
        <tbody @pointerenter="onAggPointerEnter" @pointerleave="onAggPointerLeave">
          <tr v-if="aggTable.offset.value" class="v-spacer" aria-hidden="true" :style="{ height: `${aggTable.offset.value}px` }">
            <td :colspan="tab === 'active' ? 7 : 5" />
          </tr>
          <tr
            v-for="(item, index) in visibleAggTableRows"
            :key="item.key"
            class="conn-agg-row"
            :data-row-index="aggTable.window.value.start + index"
            tabindex="0"
            :title="tr('点击切回明细并按此筛选')"
            :data-aggregate-key="item.key"
            data-testid="connection-aggregate-row"
            @click="selectAggregate(item)"
            @contextmenu="openAggMenu(item, $event)"
            @keydown.self.enter.prevent="selectAggregate(item)"
            @keydown.self.space.prevent="selectAggregate(item)"
          >
            <td>
              <div class="cell-host">
                <span class="ellipsis" :class="{ muted: item.unknown }" :title="item.label">{{ item.label }}</span>
              </div>
            </td>
            <td class="num mono">{{ item.count }}</td>
            <td v-if="tab === 'active'" class="num">
              <ConnectionSpeed :down="item.speedDown" :up="item.speedUp" />
            </td>
            <td class="num mono">{{ formatBytes(item.download) }}</td>
            <td class="num mono muted">{{ formatBytes(item.upload) }}</td>
            <td class="num mono strong">{{ formatBytes(item.total) }}</td>
            <td v-if="tab === 'active'" class="num">
              <button
                type="button"
                class="icon-btn sm conn-close"
                :disabled="!item.rowIds.length"
                :aria-label="tr('断开「{0}」的 {1} 条连接', { 0: item.label, 1: item.rowIds.length })"
                :title="tr('断开该组连接')"
                data-testid="agg-disconnect-group"
                @click.stop="askCloseAggregate(item)"
              >
                <Icon name="x" :size="14" />
              </button>
            </td>
          </tr>
          <tr v-if="aggTable.tail.value" class="v-spacer" aria-hidden="true" :style="{ height: `${aggTable.tail.value}px` }">
            <td :colspan="tab === 'active' ? 7 : 5" />
          </tr>
        </tbody>
      </table>
    </div>

    <div
      v-else-if="viewMode !== 'details'"
      ref="aggCardScroll"
      class="conn-list-scroll"
      data-testid="connection-aggregate-list"
      @scroll="aggCards.onScroll"
    >
      <ul class="conn-list">
        <li v-if="aggCards.offset.value" class="v-spacer" aria-hidden="true" :style="{ height: `${aggCards.offset.value}px` }" />
        <li
          v-for="(item, index) in visibleAggCardRows"
          :key="item.key"
          class="card conn conn-agg-card"
          :data-row-index="aggCards.window.value.start + index"
          tabindex="0"
          :title="tr('点击切回明细并按此筛选')"
          :data-aggregate-key="item.key"
          data-testid="connection-aggregate-row"
          @click="selectAggregate(item)"
          @keydown.self.enter.prevent="selectAggregate(item)"
          @keydown.self.space.prevent="selectAggregate(item)"
        >
          <div class="conn-top">
            <strong class="ellipsis grow" :class="{ muted: item.unknown }">{{ item.label }}</strong>
            <span class="small muted conn-agg-count">{{ tr('{0} 条连接', { 0: item.count }) }}</span>
            <button
              v-if="tab === 'active'"
              type="button"
              class="icon-btn sm conn-close"
              :disabled="!item.rowIds.length"
              :aria-label="tr('断开「{0}」的 {1} 条连接', { 0: item.label, 1: item.rowIds.length })"
              :title="tr('断开该组连接')"
              data-testid="agg-disconnect-group"
              @click.stop="askCloseAggregate(item)"
            >
              <Icon name="x" :size="14" />
            </button>
            <button
              type="button"
              class="icon-btn sm conn-card-menu"
              :aria-label="tr('更多操作')"
              :title="tr('快捷操作')"
              data-testid="agg-card-actions"
              @click.stop="openAggCardMenu(item, $event)"
            >
              <Icon name="more" :size="15" />
            </button>
          </div>
          <div class="conn-meta conn-card-foot small muted">
            <span class="mono">↓{{ formatBytes(item.download) }}</span>
            <span class="mono">↑{{ formatBytes(item.upload) }}</span>
            <ConnectionSpeed v-if="tab === 'active'" :down="item.speedDown" :up="item.speedUp" inline />
            <span class="grow" />
            <strong class="mono conn-agg-total">{{ tr('总流量') }} {{ formatBytes(item.total) }}</strong>
          </div>
        </li>
        <li v-if="aggCards.tail.value" class="v-spacer" aria-hidden="true" :style="{ height: `${aggCards.tail.value}px` }" />
      </ul>
    </div>

    <div
      v-else-if="!compact"
      ref="tableScroll"
      class="card table-card conn-table"
      :class="{ paused: paused && tab === 'active', 'hover-held': hoverHold && !paused && tab === 'active' }"
      data-testid="connection-scroll"
      @scroll="table.onScroll"
    >
      <table class="table virtual resizable-table" :class="{ 'custom-cols': connCols.customized.value }" :style="connTableStyle">
        <colgroup>
          <col v-if="batchMode" class="col-select" :style="{ width: '34px' }" />
          <col class="col-host" :style="connColStyle('host')" />
          <col v-if="isColVisible('process')" class="col-process" :style="connColStyle('process')" />
          <col v-if="isColVisible('rule')" class="col-rule" :style="connColStyle('rule')" />
          <col v-if="isColVisible('chain')" class="col-chain" :style="connColStyle('chain')" />
          <col v-if="isColVisible('endpoints')" class="col-endpoints" :style="connColStyle('endpoints')" />
          <col v-if="isColVisible('network')" class="col-network" :style="connColStyle('network')" />
          <col v-if="isColVisible('download')" class="col-download" :style="connColStyle('download')" />
          <col v-if="isColVisible('upload')" class="col-upload" :style="connColStyle('upload')" />
          <col v-if="isColVisible('speed')" class="col-speed" :style="connColStyle('speed')" />
          <col v-if="isColVisible('time')" class="col-time" :style="connColStyle('time')" />
          <col class="col-action" :style="connCols.customized.value ? { width: '36px' } : undefined" />
        </colgroup>
        <thead @contextmenu="openHeadMenu">
          <tr>
            <th v-if="batchMode" class="col-select">
              <input
                type="checkbox"
                :checked="allVisibleSelected"
                :aria-label="allVisibleSelected ? tr('取消全选') : tr('全选当前')"
                @change="toggleSelectAllConns"
              />
            </th>
            <th class="col-host" :aria-sort="ariaSortOf('host')">
              <button type="button" class="th-sort" :class="{ active: sortKey === 'host' }" @click="toggleColumnSort('host')"> {{ tr('主机') }} <Icon v-if="sortKey === 'host'" :name="sortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
              <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'host' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-host"
                @pointerdown="connCols.startResize('host', $event)"
                @dblclick="connCols.resetColumn('host', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('process')" class="col-process"> {{ tr('进程') }} <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'process' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-process"
                @pointerdown="connCols.startResize('process', $event)"
                @dblclick="connCols.resetColumn('process', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('rule')" class="col-rule"> {{ tr('规则') }} <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'rule' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-rule"
                @pointerdown="connCols.startResize('rule', $event)"
                @dblclick="connCols.resetColumn('rule', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('chain')" class="col-chain"> {{ tr('代理链') }} <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'chain' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-chain"
                @pointerdown="connCols.startResize('chain', $event)"
                @dblclick="connCols.resetColumn('chain', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('endpoints')" class="col-endpoints"> {{ tr('源/目标 IP') }} <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'endpoints' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-endpoints"
                @pointerdown="connCols.startResize('endpoints', $event)"
                @dblclick="connCols.resetColumn('endpoints', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('network')" class="col-network"> {{ tr('协议类型') }} <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'network' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-network"
                @pointerdown="connCols.startResize('network', $event)"
                @dblclick="connCols.resetColumn('network', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('download')" class="num col-download" :aria-sort="ariaSortOf('download')">
              <button
                type="button"
                class="th-sort num"
                :class="{ active: sortKey === 'download' }"
                data-testid="col-sort-download"
                @click="toggleColumnSort('download')"
              >
                {{ tr('下载') }}
                <Icon v-if="sortKey === 'download'" :name="sortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
              <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'download' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-download"
                @pointerdown="connCols.startResize('download', $event)"
                @dblclick="connCols.resetColumn('download', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('upload')" class="num col-upload" :aria-sort="ariaSortOf('upload')">
              <button
                type="button"
                class="th-sort num"
                :class="{ active: sortKey === 'upload' }"
                data-testid="col-sort-upload"
                @click="toggleColumnSort('upload')"
              >
                {{ tr('上传') }}
                <Icon v-if="sortKey === 'upload'" :name="sortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
              <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'upload' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-upload"
                @pointerdown="connCols.startResize('upload', $event)"
                @dblclick="connCols.resetColumn('upload', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('speed')" class="num col-speed" :aria-sort="ariaSortOf(tab === 'closed' ? 'time' : 'speed')">
              <button
                type="button"
                class="th-sort num"
                :class="{ active: sortKey === (tab === 'closed' ? 'time' : 'speed') }"
                @click="toggleColumnSort(tab === 'closed' ? 'time' : 'speed')"
              >
                {{ tab === 'closed' ? tr('关闭于') : tr('速度') }}
                <Icon v-if="sortKey === (tab === 'closed' ? 'time' : 'speed')" :name="sortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
              <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'speed' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-speed"
                @pointerdown="connCols.startResize('speed', $event)"
                @dblclick="connCols.resetColumn('speed', $event)"
                @click.stop
              />
            </th>
            <th v-if="isColVisible('time')" class="num col-time" :aria-sort="tab === 'active' ? ariaSortOf('time') : undefined">
              <button v-if="tab === 'active'" type="button" class="th-sort num" :class="{ active: sortKey === 'time' }" @click="toggleColumnSort('time')"> {{ tr('时长') }} <Icon v-if="sortKey === 'time'" :name="sortDir === 'asc' ? 'up' : 'down'" :size="11" />
              </button>
              <span v-else>{{ tr('历时') }}</span>
              <span
                class="col-resizer"
                :class="{ active: connCols.resizingId.value === 'time' }"
                role="separator"
                aria-orientation="vertical"
                :title="tr('拖拽调整列宽，双击恢复默认')"
                data-testid="col-resize-time"
                @pointerdown="connCols.startResize('time', $event)"
                @dblclick="connCols.resetColumn('time', $event)"
                @click.stop
              />
            </th>
            <th class="col-action" />
          </tr>
        </thead>
        <tbody @pointerenter="onTablePointerEnter" @pointerleave="onTablePointerLeave">
          <tr v-if="table.offset.value" class="v-spacer" aria-hidden="true" :style="{ height: `${table.offset.value}px` }">
            <td :colspan="tableColSpan" />
          </tr>
          <tr
            v-for="(row, index) in tableRows"
            :key="`${idOf(row)}:${row.closed_at_ms ?? ''}`"
            :class="{ selected: selecting === idOf(row) }"
            :aria-selected="selecting === idOf(row) ? 'true' : undefined"
            :data-row-index="table.window.value.start + index"
            :data-connection-id="idOf(row)"
            tabindex="0"
            data-testid="connection-row"
            @click="openDetail(row)"
            @contextmenu="openRowMenu(row, $event)"
            @keydown.self.enter.prevent="openDetail(row)"
            @keydown.self.space.prevent="openDetail(row)"
          >
            <td v-if="batchMode" class="col-select" @click.stop>
              <input
                type="checkbox"
                :checked="selectedConnIds.has(row.id)"
                :disabled="!row.id"
                :aria-label="tr('选择 {0}', { 0: row.host || row.destination })"
                :data-testid="`select-conn-${row.id}`"
                @change="toggleSelectConn(row.id)"
              />
            </td>
            <td>
              <div class="cell-host">
                <span class="ellipsis" :title="row.host || row.destination">
                  <HighlightText :text="row.host || row.destination" :query="highlightQuery" />
                </span>
                <span class="cell-host-meta">
                  <span class="net">{{ row.network.toUpperCase() || 'TCP' }}</span>
                  <span v-if="row.process" class="cell-host-process muted ellipsis" :title="row.process">
                    <HighlightText :text="processBasename(row.process)" :query="highlightQuery" />
                  </span>
                </span>
              </div>
            </td>
            <td v-if="isColVisible('process')" class="muted ellipsis col-process" :title="row.process || undefined">
              <template v-if="row.process">
                <HighlightText :text="row.process" :query="highlightQuery" />
              </template>
              <template v-else>—</template>
            </td>
            <td v-if="isColVisible('rule')" class="conn-rule-cell" :title="ruleText(row)">
              <span class="conn-rule-type muted">
                <HighlightText :text="kindOf(row)" :query="highlightQuery" />
              </span><span v-if="row.rule_payload" class="rule-payload-inline"><HighlightText :text="payloadOf(row)" :query="highlightQuery" /></span>
            </td>
            <td v-if="isColVisible('chain')" class="conn-route-cell">
              <ChainPath :hops="hopsOf(row)" :groups="groupNames" fold expandable />
              <span
                v-if="row.rule && (row.rule.toUpperCase() !== 'MATCH' || row.rule_payload || query)"
                class="cell-route-rule muted ellipsis"
                :title="ruleText(row)"
              >
                <HighlightText :text="row.rule_payload ? payloadOf(row) : kindOf(row)" :query="highlightQuery" />
              </span>
            </td>
            <td v-if="isColVisible('endpoints')" class="mono muted ellipsis col-endpoints" :title="`${row.source} → ${row.destination}`">
              {{ row.destination || row.source || '—' }}
            </td>
            <td v-if="isColVisible('network')" class="mono muted ellipsis col-network">
              {{ `${row.network.toUpperCase() || 'TCP'}${row.conn_type ? ` · ${row.conn_type}` : ''}` }}
            </td>
            <td v-if="isColVisible('download')" class="num mono col-download" data-testid="conn-cell-download">
              {{ formatBytes(row.download) }}
            </td>
            <td v-if="isColVisible('upload')" class="num mono muted col-upload" data-testid="conn-cell-upload">
              {{ formatBytes(row.upload) }}
            </td>
            <td v-if="isColVisible('speed') && tab === 'closed'" class="num mono muted">{{ closedTimeText(row) }}</td>
            <td v-else-if="isColVisible('speed')" class="num">
              <ConnectionSpeed v-bind="rateOf(row)" />
            </td>
            <td v-if="isColVisible('time')" class="num muted">{{ rowDuration(row) }}</td>
            <td class="num">
              <button
                v-if="tab === 'active'"
                type="button"
                class="icon-btn sm conn-close"
                :class="{ armed: armedCloseId === idOf(row) }"
                :data-armed="armedCloseId === idOf(row) ? 'true' : undefined"
                :aria-label="armedCloseId === idOf(row) ? tr('再次点击确认断开 {0}', { 0: row.host || row.destination }) : tr('断开 {0}', { 0: row.host || row.destination })"
                :title="armedCloseId === idOf(row) ? tr('再次点击确认断开') : tr('断开连接（需二次确认）')"
                @click.stop="onInlineCloseClick(row)"
              >
                <Icon :name="armedCloseId === idOf(row) ? 'check' : 'x'" :size="14" />
              </button>
            </td>
          </tr>
          <tr v-if="table.tail.value" class="v-spacer" aria-hidden="true" :style="{ height: `${table.tail.value}px` }">
            <td :colspan="tableColSpan" />
          </tr>
        </tbody>
      </table>
    </div>

    <div v-else ref="cardScroll" class="conn-list-scroll" data-testid="connection-scroll" @scroll="cards.onScroll">
      <ul class="conn-list">
        <li v-if="cards.offset.value" class="v-spacer" aria-hidden="true" :style="{ height: `${cards.offset.value}px` }" />
        <li
          v-for="(row, index) in cardRows"
          :key="`${idOf(row)}:${row.closed_at_ms ?? ''}`"
          :ref="(el) => bindCardRow(`${idOf(row)}:${row.closed_at_ms ?? ''}`, cards.window.value.start + index, el)"
          :data-row-index="cards.window.value.start + index"
          :data-connection-id="idOf(row)"
          class="card conn"
          tabindex="0"
          data-testid="connection-row"
          @click="batchMode ? toggleSelectConn(row.id) : openDetail(row)"
          @keydown.self.enter.prevent="batchMode ? toggleSelectConn(row.id) : openDetail(row)"
          @keydown.self.space.prevent="batchMode ? toggleSelectConn(row.id) : openDetail(row)"
        >
          <div class="conn-top">
            <input
              v-if="batchMode && tab === 'active'"
              type="checkbox"
              class="conn-card-check"
              :checked="selectedConnIds.has(row.id)"
              :disabled="!row.id"
              :aria-label="tr('选择 {0}', { 0: row.host || row.destination })"
              :data-testid="`select-conn-${row.id}`"
              @click.stop
              @change="toggleSelectConn(row.id)"
            />
            <strong class="ellipsis grow conn-host">
              <HighlightText :text="row.host || row.destination" :query="highlightQuery" />
            </strong>
            <span v-if="tab === 'closed'" class="mono small muted">{{ closedTimeText(row) }}</span>
            <button
              v-if="!batchMode"
              type="button"
              class="icon-btn sm conn-card-menu"
              :aria-label="tr('更多操作')"
              :title="tr('快捷操作')"
              data-testid="conn-card-actions"
              @click.stop="openCardMenu(row, $event)"
            >
              <Icon name="more" :size="15" />
            </button>
          </div>
          <div class="conn-meta conn-card-route small" data-testid="connection-card-rule">
            <span class="net">{{ row.network.toUpperCase() || 'TCP' }}</span>
            <span
              v-if="row.rule && (row.rule.toUpperCase() !== 'MATCH' || row.rule_payload || query)"
              class="conn-rule-inline ellipsis muted"
              :title="ruleText(row)"
            >
              <HighlightText :text="kindOf(row)" :query="highlightQuery" /><template v-if="row.rule_payload"><span class="conn-rule-sep">·</span><span class="mono"><HighlightText :text="payloadOf(row)" :query="highlightQuery" /></span></template>
            </span>
            <ChainPath :hops="hopsOf(row)" :groups="groupNames" fold expandable />
          </div>
          <div class="conn-meta conn-card-foot small muted" data-testid="connection-traffic">
            <ConnectionSpeed v-if="tab === 'active'" v-bind="rateOf(row)" inline />
            <span class="conn-foot-meta">
              <span v-if="row.process" class="ellipsis conn-process" :title="row.process">{{ processBasename(row.process) }}</span>
              <span class="tabular conn-duration">{{ rowDuration(row) }}</span>
            </span>
          </div>
        </li>
        <li v-if="cards.tail.value" class="v-spacer" aria-hidden="true" :style="{ height: `${cards.tail.value}px` }" />
      </ul>
    </div>
    </template>
      </div>

    <ConnectionDetailShell
      :open="selecting !== null"
      :compact="Boolean(compact)"
      :inline="splitInspector"
      :title="tr('连接详情')"
      :can-prev="inspectorCanPrev"
      :can-next="inspectorCanNext"
      :position-label="inspectorPositionLabel"
      @close="closeDetail()"
      @prev="stepSelection(-1)"
      @next="stepSelection(1)"
      @keydown="onInspectorKeydown"
    >
      <p
        v-if="detailGone"
        class="detail-status"
        :class="{ calm: detailFromClosed }"
        role="status"
        data-testid="detail-disconnected"
      >
        <Icon :name="detailFromClosed ? 'clock' : 'x'" :size="14" />
        <span>{{ detailDisconnectedText }}</span>
      </p>

      <dl v-if="detailStats.length" class="detail conn-detail-stats" data-testid="detail-stats">
        <div v-for="stat in detailStats" :key="stat.label" class="conn-stat-item">
          <dt class="conn-stat-label muted">{{ stat.label }}</dt>
          <dd class="conn-stat-body">
            <strong class="conn-stat-val mono">{{ stat.value }}</strong>
            <span v-if="stat.sub" class="conn-stat-sub mono">{{ stat.sub }}</span>
          </dd>
        </div>
      </dl>

      <dl class="detail conn-detail-grid">
        <template v-for="entry in detail" :key="entry.label">
          <dt>{{ entry.label }}</dt>
          <dd v-if="entry.label === tr('代理链') && detailSource" data-testid="detail-chain">
            <ChainPath :hops="hopsOf(detailSource)" :groups="groupNames" variant="steps" />
          </dd>
          <dd v-else class="mono detail-val-row">
            <span>{{ entry.value }}</span>
            <span v-if="entry.badge" class="plain-tag" :title="tr('内核分配的虚拟映射地址')">{{ entry.badge }}</span>
            <button
              v-if="entry.copyValue && entry.copyToast"
              type="button"
              class="icon-btn xs detail-copy-inline"
              :aria-label="tr('复制{0}', { 0: entry.label })"
              :title="tr('复制{0}', { 0: entry.label })"
              @click="store.copyText(entry.copyValue, entry.copyToast)"
            >
              <Icon name="copy" :size="12" />
            </button>
          </dd>
        </template>
      </dl>

      <div v-if="detailSource" class="conn-detail-actions">
        <button
          v-if="detailEntryGroup"
          type="button"
          :title="tr('前往代理组「{0}」', { 0: detailEntryGroup })"
          data-testid="open-conn-group"
          @click="openConnectionGroup(detailEntryGroup)"
        >
          <Icon name="globe" :size="13" />{{ tr('前往代理组') }}
        </button>
        <button
          v-if="detailRuleSet"
          type="button"
          :title="tr('查看规则集「{0}」', { 0: detailRuleSet })"
          data-testid="open-conn-ruleset"
          @click="openConnectionRuleSet(detailRuleSet)"
        >
          <Icon name="database" :size="13" />{{ tr('查看规则集') }}
        </button>
        <button
          v-if="detailSource.host || detailSource.destination"
          type="button"
          data-testid="match-conn-rule"
          @click="openConnectionRuleMatch(detailSource, true)"
        >
          <Icon name="route" :size="13" />{{ tr('匹配规则核验') }}
        </button>
        <button
          v-if="detailDnsDomain"
          type="button"
          data-testid="dns-query-conn"
          @click="store.openDnsQuery(detailDnsDomain)"
        >
          <Icon name="locate" :size="13" />{{ tr('DNS 查询') }}
        </button>
        <button
          v-if="detailSource.host"
          type="button"
          data-testid="filter-conn-host"
          @click="filterBy(detailSource.host)"
        >
          <Icon name="filter" :size="13" />{{ tr('筛选此主机') }}
        </button>
        <button
          v-if="detailSource.process"
          type="button"
          :title="detailSource.process"
          data-testid="filter-conn-process"
          @click="filterBy(detailSource.process)"
        >
          <Icon name="filter" :size="13" />{{ tr('筛选此进程') }}
        </button>
      </div>

      <details v-if="generatedRules.length" class="conn-rule-box" data-testid="conn-rule-box">
        <summary class="conn-rule-head">
          <Icon name="chevron-right" :size="14" />
          {{ tr('生成规则') }}
        </summary>
        <div class="conn-rule-policies" role="group" :aria-label="tr('规则出站策略')">
          <button
            v-for="policy in rulePolicies"
            :key="policy"
            type="button"
            class="conn-policy"
            :aria-pressed="rulePolicy === policy"
            :class="{ active: rulePolicy === policy }"
            :data-testid="`rule-policy-${policy}`"
            @click="rulePolicy = policy"
          >
            {{ policy }}
          </button>
        </div>
        <div class="conn-rule-list">
          <div v-for="item in generatedRules" :key="item.id" class="conn-rule-row">
            <button
              type="button"
              class="conn-rule-copy"
              :data-testid="`copy-rule-${item.id}`"
              :aria-label="tr('点击复制 {0}', { 0: item.rule })"
              :title="tr('点击复制 {0}', { 0: item.rule })"
              @click="copyRule(item.rule)"
            >
              <span class="small muted">{{ item.label }}</span>
              <code class="mono">{{ item.rule }}</code>
              <Icon name="copy" :size="13" class="muted" />
            </button>
            <button
              type="button"
              class="btn ghost sm conn-rule-write"
              :disabled="Boolean(store.busy['visualRules:add'])"
              :data-testid="`add-visual-rule-${item.id}`"
              :aria-label="tr('加入规则') + ' · ' + item.label"
              :title="tr('直接添加到可视化分流规则顶部')"
              @click="addRuleToVisualRules(item.rule)"
            >
              <Icon name="plus" :size="12" />{{ tr('加入规则') }}
            </button>
            <button
              v-if="snap.active_id"
              type="button"
              class="btn ghost sm conn-rule-write"
              :data-testid="`write-rule-${item.id}`"
              :aria-label="tr('覆写') + ' · ' + item.label"
              :title="tr('写入当前配置的覆写编辑器')"
              @click="writeRuleToOverride(item.rule)"
            > {{ tr('覆写') }} </button>
          </div>
        </div>
      </details>

      <template #footer>
        <button type="button" class="btn ghost" data-testid="copy-connection" :disabled="!detailSource" @click="copySummary">
          <Icon name="copy" :size="15" />{{ tr('复制摘要') }} </button>
        <button
          v-if="!detailFromClosed"
          type="button"
          class="btn danger"
          data-testid="disconnect-connection"
          :disabled="!detailRow"
          @click="detailRow && closeOne(detailRow)"
        > {{ tr('断开连接') }} </button>
      </template>
    </ConnectionDetailShell>
    </div>

    <Modal
      :open="confirmAll"
      :title="confirmGroupLabel ? tr('断开「{0}」的连接', { 0: confirmGroupLabel }) : confirmIds ? tr('关闭筛选结果') : tr('全部关闭')"
      @close="confirmAll = false; confirmGroupLabel = null"
    >
      <p class="small" data-testid="close-connections-count">
        <template v-if="confirmGroupLabel">
          {{ tr('关闭「{0}」下的 {1} 条连接，已建立的连接会立即中断。', { 0: confirmGroupLabel, 1: confirmCount }) }}
        </template>
        <template v-else>
          {{ tr('关闭') }} {{ confirmCount }} {{ tr('条连接') }}<template v-if="confirmIds">{{ tr('（仅当前筛选结果）') }}</template>{{ tr('，已建立的连接会立即中断。') }}
        </template>
      </p>
      <template #footer>
        <button type="button" class="btn ghost" data-testid="cancel-disconnect-all" @click="confirmAll = false; confirmGroupLabel = null">{{ tr('取消') }}</button>
        <button type="button" class="btn danger" data-testid="confirm-disconnect-all" @click="disconnectAll">{{ tr('关闭') }} {{ confirmCount }} {{ tr('条') }}</button>
      </template>
    </Modal>

    <Modal :open="confirmClearClosed" :title="tr('清空已关闭记录')" @close="confirmClearClosed = false">
      <p class="small" data-testid="clear-closed-count">
        {{ tr('将清空已记录的 {0} 条已关闭连接，操作无法撤销。', { 0: closedRows.length }) }}
      </p>
      <template #footer>
        <button type="button" class="btn ghost" data-testid="cancel-clear-closed" @click="confirmClearClosed = false">{{ tr('取消') }}</button>
        <button type="button" class="btn danger" data-testid="confirm-clear-closed" @click="confirmClearClosedAction">{{ tr('清空记录') }}</button>
      </template>
    </Modal>

    <Modal
      v-if="compact"
      :open="showToolbar && filtersOpen"
      :title="tr('快捷筛选')"
      detent="auto"
      @close="closeFiltersDrawer"
    >
      <div id="conn-filter-drawer" class="conn-filter-sheet" data-testid="conn-filter-drawer">
        <div class="conn-sheet-section">
          <span class="conn-sheet-label">{{ tr('查看方式') }}</span>
          <Segmented
            v-model="viewMode"
            :options="viewModeOptions"
            block
            scrollable
            size="sm"
            :label="tr('查看方式')"
            data-testid="connection-view-mode"
          />
        </div>
        <div
          v-if="protocolCounts.tcp > 0 || protocolFilter === 'tcp' || protocolCounts.udp > 0 || protocolFilter === 'udp' || tab === 'active'"
          class="conn-sheet-section"
        >
          <span class="conn-sheet-label">{{ tr('协议与状态') }}</span>
          <div class="conn-quick-group" role="group" :aria-label="tr('协议与状态')">
            <button
              v-if="protocolCounts.tcp > 0 || protocolFilter === 'tcp'"
              type="button"
              class="chip-btn conn-quick-chip"
              :class="{ active: protocolFilter === 'tcp' }"
              :aria-pressed="protocolFilter === 'tcp'"
              data-testid="conn-filter-tcp"
              @click="protocolFilter = protocolFilter === 'tcp' ? 'all' : 'tcp'"
            >
              <span>TCP</span>
              <span class="proxy-quick-count mono">{{ protocolCounts.tcp }}</span>
            </button>
            <button
              v-if="protocolCounts.udp > 0 || protocolFilter === 'udp'"
              type="button"
              class="chip-btn conn-quick-chip"
              :class="{ active: protocolFilter === 'udp' }"
              :aria-pressed="protocolFilter === 'udp'"
              data-testid="conn-filter-udp"
              @click="protocolFilter = protocolFilter === 'udp' ? 'all' : 'udp'"
            >
              <span>UDP</span>
              <span class="proxy-quick-count mono">{{ protocolCounts.udp }}</span>
            </button>
            <button
              v-if="tab === 'active'"
              type="button"
              class="chip-btn conn-quick-chip"
              :class="{ active: activeOnly }"
              :aria-pressed="activeOnly"
              data-testid="conn-filter-active"
              @click="activeOnly = !activeOnly"
            >
              <span>{{ tr('活动传输中') }}</span>
              <span v-if="activeTransferCount" class="proxy-quick-count mono">{{ activeTransferCount }}</span>
            </button>
          </div>
        </div>
        <div v-if="topProcesses.length" class="conn-sheet-section">
          <span class="conn-sheet-label">{{ tr('高频进程') }}</span>
          <div class="conn-quick-group" role="group" :aria-label="tr('高频进程')">
            <button
              v-for="item in topProcesses"
              :key="item.name"
              type="button"
              class="chip-btn conn-quick-chip"
              :class="{ active: quickProcess === item.name }"
              :aria-pressed="quickProcess === item.name"
              :data-testid="`conn-filter-process-${item.name}`"
              :title="`${item.name === UNKNOWN_PROCESS_KEY ? tr('未知进程') : item.name} · ${item.count}`"
              @click="quickProcess = quickProcess === item.name ? null : item.name"
            >
              <span class="conn-quick-label">{{ item.name === UNKNOWN_PROCESS_KEY ? tr('未知进程') : item.name }}</span>
              <span class="proxy-quick-count mono">{{ item.count }}</span>
            </button>
          </div>
        </div>
        <div v-if="topHosts.length" class="conn-sheet-section">
          <span class="conn-sheet-label">{{ tr('高频主机') }}</span>
          <div class="conn-quick-group" role="group" :aria-label="tr('高频主机')">
            <button
              v-for="item in topHosts"
              :key="item.name"
              type="button"
              class="chip-btn conn-quick-chip"
              :class="{ active: quickHost === item.name }"
              :aria-pressed="quickHost === item.name"
              :data-testid="`conn-filter-host-${item.name}`"
              :title="`${item.name} · ${item.count}`"
              @click="quickHost = quickHost === item.name ? null : item.name"
            >
              <span class="conn-quick-label">{{ item.name }}</span>
              <span class="proxy-quick-count mono">{{ item.count }}</span>
            </button>
          </div>
        </div>
      </div>
      <template #footer>
        <button
          v-if="hasQuickFilter || viewMode !== 'details'"
          type="button"
          class="btn ghost"
          data-testid="reset-conn-quick-filters"
          @click="resetFilters"
        >
          {{ tr('重置筛选') }}
        </button>
        <button type="button" class="btn primary" data-testid="close-conn-filter-sheet" @click="closeFiltersDrawer">
          {{ tr('完成') }}
        </button>
      </template>
    </Modal>

    <Modal
      :open="Boolean(quickRuleTarget)"
      :title="tr('一键添加规则')"
      :subtitle="quickRuleTarget?.label"
      detent="auto"
      @close="quickRuleTarget = null"
    >
      <div class="stack-sm conn-quick-rule-picker" data-testid="quick-rule-group-modal">
        <p class="small muted">{{ tr('走代理组') }}</p>
        <div class="conn-quick-rule-groups">
          <button
            v-for="group in manualGroupNames"
            :key="group"
            type="button"
            class="btn ghost sm"
            :data-testid="`quick-rule-pick-${group}`"
            @click="applyQuickRuleGroup(group)"
          >
            <Icon name="globe" :size="13" />
            <span>{{ group }}</span>
          </button>
        </div>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" @click="quickRuleTarget = null">{{ tr('取消') }}</button>
      </template>
    </Modal>

    <ContextMenu
      :open="Boolean(ctxMenu)"
      :x="ctxMenu?.x ?? 0"
      :y="ctxMenu?.y ?? 0"
      :items="ctxMenu?.items ?? []"
      :label="tr('连接操作')"
      @select="onContextSelect"
      @close="closeContextMenu()"
    />
  </div>
</template>

<style scoped>
.conn-toolbar > * {
  min-width: 0;
  max-width: 100%;
}
.conn-toolbar.is-compact :deep(.segmented) {
  min-width: 0;
  max-width: 100%;
}
/* Mobile scope separates Active/Closed from Route filters into 2 clean rows instead of squeezing 6 segments into 1 pill (R5). */
.conn-scope.is-compact-scope {
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 6px;
  padding: 0;
  background: transparent;
  border-radius: 0;
  overflow: visible;
  width: 100%;
}
.conn-scope.is-compact-scope > :deep(.segmented) {
  width: 100%;
  background: var(--control-track);
  padding: 2px;
  border-radius: var(--radius-pill);
}
.conn-session-summary {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
  padding: 2px 2px 4px;
  font-size: var(--text-xs);
  line-height: 1.4;
}
.conn-session-metric {
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}
.conn-session-sep {
  opacity: 0.45;
}
.conn-cols-anchor {
  position: relative;
  display: inline-flex;
}
.conn-columns-popover {
  position: absolute;
  top: calc(100% + 6px);
  right: 0;
  z-index: 50;
  min-width: 168px;
  padding: 8px 10px;
  border-radius: var(--radius-card);
  border: 1px solid var(--card-border);
  background: var(--overlay-surface, var(--surface));
  backdrop-filter: var(--glass-blur);
  box-shadow: var(--popover-shadow, 0 8px 24px rgba(15, 23, 42, 0.14));
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.conn-columns-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding-bottom: 4px;
  border-bottom: 1px solid var(--separator);
}
.conn-col-option {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: var(--text-sm);
  color: var(--text);
  cursor: pointer;
  padding: 2px 0;
}
.conn-batch-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  padding: 6px 2px;
}
.conn-card-check {
  flex: none;
  margin: 0;
}
.conn-workspace {
  display: flex;
  align-items: stretch;
  flex: 1 1 auto;
  min-height: 0;
  min-width: 0;
  gap: 0;
}
.conn-main-pane {
  flex: 1 1 0;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.conn-main-pane > .table-card {
  border: 0;
  border-radius: var(--radius-card);
  background: var(--surface);
  box-shadow: none;
  flex: 1 1 auto;
  min-height: 0;
}
.conn-workspace.is-split {
  border-radius: var(--radius-card);
  background: var(--surface);
}
.conn-workspace.is-split .conn-main-pane > .table-card {
  border-top-right-radius: 0;
  border-bottom-right-radius: 0;
}
.conn-workspace.is-split .conn-inspector-split {
  flex: 0 0 clamp(340px, 34%, 420px);
  min-width: 0;
  position: sticky;
  top: 0;
  align-self: flex-start;
  max-height: calc(100vh - 120px);
  max-height: calc(100dvh - 120px);
  display: flex;
  flex-direction: column;
  border-left: 1px solid var(--separator);
  border-radius: 0 var(--radius-card) var(--radius-card) 0;
  background: var(--surface);
  overflow: hidden;
}
.conn-inspector-split :deep(.modal-head) {
  padding: 12px 16px;
  border-bottom: 1px solid var(--separator);
}
.conn-inspector-split :deep(.modal-body) {
  flex: 1 1 auto;
  overflow-y: auto;
  padding: 12px 16px;
}
.conn-inspector-split :deep(.modal-foot) {
  padding: 10px 16px;
  border-top: 1px solid var(--separator);
}
.conn-table .resizable-table:not(.custom-cols) {
  width: max(100%, var(--conn-min-w, 100%));
  min-width: max(100%, var(--conn-min-w, 100%));
}
.table:not(.custom-cols) th.col-select,
.table:not(.custom-cols) td.col-select {
  width: 34px;
  padding-inline: 8px;
  text-align: center;
}
.table:not(.custom-cols) th.col-endpoints {
  width: 148px;
}
.table:not(.custom-cols) th.col-network {
  width: 96px;
}
.table:not(.custom-cols) th.col-download,
.table:not(.custom-cols) th.col-upload {
  width: 82px;
}
.conn-list {
  gap: 0;
}
.conn-list .conn {
  border: 0;
  border-radius: 0;
  background: transparent;
  box-shadow: none;
  padding: 10px 12px;
}
.conn-list .conn-meta > .mono {
  flex: none;
  white-space: nowrap;
  font-size: max(var(--font-min), 10.5px);
  letter-spacing: -0.02em;
}
.conn-list .conn-card-foot {
  flex-wrap: wrap;
  row-gap: 2px;
  column-gap: 6px;
}
.conn-list .conn-foot-meta {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  margin-left: auto;
  min-width: 0;
  max-width: 100%;
  font-size: max(var(--font-min), 11px);
}
.conn-list .conn-foot-meta .conn-process {
  max-width: 92px;
}
.conn-list .conn-duration {
  flex: none;
  white-space: nowrap;
}
.conn-list .conn-process {
  min-width: 0;
}
.conn-list .conn + .conn {
  box-shadow: inset 0 1px 0 var(--table-row);
}
.conn-list .conn:not(.conn-agg-card) {
  min-height: 84px;
  height: auto;
  overflow: visible;
}
.conn-agg-row {
  cursor: pointer;
}
.conn-agg-table td.strong {
  font-weight: 600;
  color: var(--text);
}
.conn-list .conn.conn-agg-card {
  cursor: pointer;
  /* Fixed-height virtual rows: strictly matches AGG_CARD_ROW (84px) with no gap. */
  display: flex;
  flex-direction: column;
  justify-content: center;
  height: 84px;
  min-height: 84px;
  max-height: 84px;
  box-sizing: border-box;
  overflow: hidden;
}
.conn-list .conn.conn-agg-card .conn-card-foot {
  flex-wrap: nowrap;
  overflow: hidden;
}
.conn-agg-total {
  color: var(--text);
}
.conn-agg-count {
  flex: none;
  white-space: nowrap;
}
.conn-slice-notice {
  margin: 0;
}
.conn-quick-rule-groups {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
/* Type over content, like the stacked speeds: config types such as DOMAIN-KEYWORD
   would otherwise push the content out of the column in the default window. */
.conn-rule-type,
.rule-payload-inline {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  line-height: 1.2;
}
.rule-payload-inline {
  font-size: var(--text-xs);
}
/* The desktop tables are virtualized at the --conn-row-h pitch. Pin every data
   row to it so live content (stacked ↓/↑ speeds) can never grow
   a row; otherwise scrollHeight changes each poll and the list jumps while
   scrolling. Cells center their content inside the fixed height. */
.conn-table tbody tr:not(.v-spacer) {
  height: var(--conn-row-h);
}
.conn-table tbody tr:not(.v-spacer) > td {
  height: var(--conn-row-h);
  max-height: var(--conn-row-h);
  padding-top: 0;
  padding-bottom: 0;
  box-sizing: border-box;
  vertical-align: middle;
}
.conn-table tbody tr.selected {
  background: color-mix(in srgb, var(--accent-soft) 58%, transparent);
}
.conn-close.armed {
  background: var(--poor);
  color: var(--on-poor, #fff);
  opacity: 1;
}
.conn-close.armed:hover {
  background: var(--poor);
  color: var(--on-poor, #fff);
}
.smart-events-card {
  padding: 0;
  overflow: hidden;
  border-color: var(--card-border-subtle);
  background: var(--surface-2);
  box-shadow: none;
}
.smart-events-summary {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: 10px var(--space-3);
  cursor: pointer;
  list-style: none;
  user-select: none;
  font-weight: 580;
  color: var(--text);
}
.smart-events-summary::-webkit-details-marker {
  display: none;
}
.smart-events-icon {
  color: var(--accent-ink);
  flex: none;
}
.smart-events-title {
  flex: 1 1 auto;
  min-width: 0;
}
.smart-events-chevron {
  flex: none;
  transition: transform var(--dur-fast) var(--ease);
}
.smart-events-card[open] .smart-events-chevron {
  transform: rotate(90deg);
}
.smart-events-list {
  list-style: none;
  margin: 0;
  padding: 0 var(--space-3) var(--space-2);
  border-top: 1px solid var(--border);
  max-height: 180px;
  overflow-y: auto;
}
.smart-event-item {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: 7px 0;
  border-bottom: 1px solid color-mix(in srgb, var(--border) 55%, transparent);
  color: var(--text-2);
}
.smart-event-item:last-child {
  border-bottom: 0;
}
.smart-event-time {
  flex: none;
  font-size: max(var(--font-min), 11px);
  color: var(--text-3);
  font-variant-numeric: tabular-nums;
}
.smart-event-text {
  min-width: 0;
  overflow-wrap: anywhere;
}
.smart-event-count {
  flex: none;
}

:global(.conn-inspector-layer) {
  position: fixed;
  top: var(--titlebar-h, 0px);
  right: 0;
  bottom: 0;
  left: 0;
  z-index: 40;
  display: flex;
  justify-content: flex-end;
  pointer-events: none;
}
:global(.modal.conn-inspector-panel) {
  pointer-events: auto;
  width: clamp(380px, 44vw, 460px);
  max-width: 100vw;
  height: 100%;
  max-height: 100%;
  margin: 0;
  background: var(--overlay-surface);
  backdrop-filter: var(--glass-blur);
  -webkit-backdrop-filter: var(--glass-blur);
  border: 0;
  border-radius: var(--radius-panel) 0 0 var(--radius-panel);
  box-shadow: -8px 0 32px rgba(16, 24, 48, 0.12);
}
:global(.conn-inspector-head) {
  gap: var(--space-2);
  padding-bottom: 12px;
}
:global(.conn-inspector-title) {
  min-width: 0;
  flex: 1 1 auto;
}
:global(.conn-inspector-nav) {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex: none;
}
:global(.conn-inspector-pos) {
  margin-right: 4px;
  font-variant-numeric: tabular-nums;
}
:global(.conn-inspector-slide-enter-active),
:global(.conn-inspector-slide-leave-active) {
  transition: opacity var(--dur-base) var(--ease);
}
:global(.conn-inspector-slide-enter-active .conn-inspector-panel),
:global(.conn-inspector-slide-leave-active .conn-inspector-panel) {
  transition: transform var(--dur-base) var(--ease);
}
:global(.conn-inspector-slide-enter-from),
:global(.conn-inspector-slide-leave-to) {
  opacity: 0;
}
:global(.conn-inspector-slide-enter-from .conn-inspector-panel),
:global(.conn-inspector-slide-leave-to .conn-inspector-panel) {
  transform: translateX(28px);
}
@media (prefers-reduced-motion: reduce) {
  :global(.conn-inspector-slide-enter-active),
  :global(.conn-inspector-slide-leave-active),
  :global(.conn-inspector-slide-enter-active .conn-inspector-panel),
  :global(.conn-inspector-slide-leave-active .conn-inspector-panel) {
    transition: none;
  }
}
</style>

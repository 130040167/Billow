<script setup lang="ts">
import { computed, inject, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch, type Ref } from 'vue'
import ContextMenu from '../components/ContextMenu.vue'
import EmptyState from '../components/EmptyState.vue'
import HighlightText from '../components/HighlightText.vue'
import Icon from '../components/Icon.vue'
import Menu, { type MenuItem } from '../components/Menu.vue'
import Modal from '../components/Modal.vue'
import PageToolbar from '../components/PageToolbar.vue'
import { exportedText } from '../lib/exports'
import { formatClock } from '../lib/format'
import { tr } from '../lib/i18n'
import { matchesTokens, splitQueryTokens } from '../lib/search'
import { useTabMemory } from '../lib/navigation'
import { useStore } from '../lib/store'
import { RUNTIME_LOG_LEVELS, type LogLevel, type LogLine, type RuntimeLogLevel } from '../lib/types'
import { useDynamicVirtualList, type DynamicHeightUpdate } from '../lib/ui/dynamicVirtual'

/** A tab of the activity page, which shows the title. */
const props = defineProps<{ compact?: boolean }>()
const store = useStore()
const snap = computed(() => store.snapshot.value)
/** The activity page keeps search and actions in its header; `null` when this view stands alone. */
const toolbarHost = inject<Ref<HTMLElement | null> | null>('activityToolbar', null)

type Filter = 'all' | 'issues' | LogLevel
interface LogEntry {
  line: LogLine
  key: string
}
interface ExtractedLogTarget {
  target: string
  port: number | null
}

const FILTERS: { id: Filter; label: string }[] = [
  { id: 'all', get label() { return tr('全部') } },
  { id: 'issues', get label() { return tr('警告与错误') } },
  { id: 'debug', get label() { return tr('调试') } },
  { id: 'info', get label() { return tr('信息') } },
  { id: 'warning', get label() { return tr('警告') } },
  { id: 'error', get label() { return tr('错误') } },
]
/** Always on the page; a single level is in the menu beside them. */
const isPreset = (id: Filter) => id === 'all' || id === 'issues'
const ALL_LOG_LEVELS: readonly LogLevel[] = ['debug', 'info', 'warning', 'error']
/** Names in the log itself, which the search also finds. */
const LABEL: Record<LogLevel, string> = { debug: 'DBG', info: 'INF', warning: 'WRN', error: 'ERR' }
const levelName = (level: LogLevel) => FILTERS.find(({ id }) => id === level)!.label
const RUNTIME_LEVEL_LABELS: Record<RuntimeLogLevel, () => string> = {
  debug: () => tr('调试'),
  info: () => tr('信息'),
  warning: () => tr('警告'),
  error: () => tr('错误'),
  silent: () => tr('静默'),
}
const KERNEL_LEVEL_PREFIX = 'kernel-level-'
const kernelLogLevel = computed<RuntimeLogLevel>(() => {
  const raw = (snap.value.settings.log_level || snap.value.config_values.log_level || 'info').trim().toLowerCase()
  return (RUNTIME_LOG_LEVELS as readonly string[]).includes(raw) ? (raw as RuntimeLogLevel) : 'info'
})
async function onRuntimeLogLevelChange(value: string) {
  const next = String(value) as RuntimeLogLevel
  if (next === kernelLogLevel.value || store.busy.logLevel) return
  await store.setRuntimeLogLevel(next)
}

const FILE_EXT_RE = /\.(?:ya?ml|json|mrs|dat|mmdb|metadb|txt|log|exe|dll|so|dylib|js|mjs|cjs|ts|css|html?|pem|key|crt|db|sqlite|zip|gz|tar|apk)$/i
const BRACKET_IPV6_RE = /\[([0-9a-fA-F:]*:[0-9a-fA-F:]+)\](?::(\d{1,5}))?/
const URL_HOST_RE = /https?:\/\/(\[[0-9a-fA-F:]+\]|[a-zA-Z0-9.-]+)(?::(\d{1,5}))?/i
const IPV4_RE = /\b((?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?:\.(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3})(?::(\d{1,5}))?\b/
const DOMAIN_RE = /\b((?:[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?\.)+[a-zA-Z]{2,63})(?::(\d{1,5}))?\b/g
const BARE_IPV6_RE = /\b((?:[0-9a-fA-F]{1,4}:){2,7}[0-9a-fA-F]{1,4}|(?:[0-9a-fA-F]{0,4}:){2,6}:[0-9a-fA-F]{0,4})\b/

function parsePort(raw?: string): number | null {
  if (!raw) return null
  const num = Number(raw)
  return Number.isInteger(num) && num >= 1 && num <= 65535 ? num : null
}

function extractFromSegment(segment: string): ExtractedLogTarget | null {
  const urlMatch = URL_HOST_RE.exec(segment)
  if (urlMatch?.[1]) {
    const rawHost = urlMatch[1].replace(/^\[|\]$/g, '')
    if (rawHost && !FILE_EXT_RE.test(rawHost)) {
      return { target: rawHost, port: parsePort(urlMatch[2]) }
    }
  }

  const ipv6Bracket = BRACKET_IPV6_RE.exec(segment)
  if (ipv6Bracket?.[1]) {
    return { target: ipv6Bracket[1], port: parsePort(ipv6Bracket[2]) }
  }

  const ipv4Match = IPV4_RE.exec(segment)
  const ipv4Index = ipv4Match?.index ?? Number.POSITIVE_INFINITY

  DOMAIN_RE.lastIndex = 0
  let domainMatch: RegExpExecArray | null = null
  let domainIndex = Number.POSITIVE_INFINITY
  for (let hit = DOMAIN_RE.exec(segment); hit; hit = DOMAIN_RE.exec(segment)) {
    const candidate = hit[1] ?? ''
    if (!candidate || FILE_EXT_RE.test(candidate)) continue
    domainMatch = hit
    domainIndex = hit.index
    break
  }

  if (domainMatch && domainIndex < ipv4Index) {
    return { target: domainMatch[1]!, port: parsePort(domainMatch[2]) }
  }
  if (ipv4Match?.[1]) {
    return { target: ipv4Match[1], port: parsePort(ipv4Match[2]) }
  }
  if (domainMatch?.[1]) {
    return { target: domainMatch[1], port: parsePort(domainMatch[2]) }
  }

  const bareV6 = BARE_IPV6_RE.exec(segment)
  if (bareV6?.[1] && (bareV6[1].includes('::') || /[a-fA-F]/.test(bareV6[1]) || bareV6[1].split(':').length >= 4)) {
    return { target: bareV6[1], port: null }
  }
  return null
}

/** Extract the first likely destination domain or IP (with optional port) from a log message. */
function extractLogTarget(message: string): ExtractedLogTarget | null {
  if (!message) return null
  const arrow = message.indexOf('-->')
  if (arrow >= 0) {
    const dst = extractFromSegment(message.slice(arrow + 3))
    if (dst) return dst
  }
  const shortArrow = message.indexOf('->')
  if (shortArrow >= 0 && shortArrow !== arrow + 1) {
    const dst = extractFromSegment(message.slice(shortArrow + 2))
    if (dst) return dst
  }
  return extractFromSegment(message)
}

function isDomainTarget(target: string): boolean {
  const cleaned = target.trim()
  if (!cleaned || cleaned.includes(':')) return false
  if (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(cleaned)) return false
  return cleaned.includes('.')
}

/** Empty array means all levels are shown; otherwise only the selected levels are shown (multi-select). */
const selectedLevels = ref<LogLevel[]>([])
const query = ref('')
useTabMemory('logs', { selectedLevels, query })
const paused = ref(false)
const pausedAt = ref<number | null>(null)
const frozen = shallowRef<LogLine[]>([])
const wrap = ref(true)
const follow = ref(true)
const confirmClear = ref(false)
const scroller = ref<HTMLElement | null>(null)
const rowMenuKey = ref<string | null>(null)
const detailLine = ref<LogLine | null>(null)
const ctxMenu = ref<{
  x: number
  y: number
  line: LogLine
  items: MenuItem[]
} | null>(null)

/** Only warnings and errors carry a label in the list. */
const isIssueLevel = (level: LogLevel) => level === 'warning' || level === 'error'
const isAllLevels = computed(() => selectedLevels.value.length === 0)
const isIssuesPreset = computed(
  () =>
    selectedLevels.value.length === 2 &&
    selectedLevels.value.includes('warning') &&
    selectedLevels.value.includes('error'),
)
const isSingleLevel = (level: LogLevel) =>
  selectedLevels.value.length === 1 && selectedLevels.value[0] === level

const levelMenuOpen = ref(false)
const levelMenuAnchor = ref<HTMLElement | null>(null)
const levelItems = computed<MenuItem[]>(() => FILTERS.filter(({ id }) => !isPreset(id)).map(({ id, label }) => ({
  id,
  label,
  badge: countOfFilter(id) || undefined,
  // The combined filter is shown beside the menu, not as two levels chosen here.
  checked: !isIssuesPreset.value && isFilterOptionActive(id),
  testId: `log-level-${id}`,
})))
const chosenLevels = computed(() => (isIssuesPreset.value ? [] : selectedLevels.value.map(levelName)))
/** A phone has room for a word or two beside the presets; the full text is the button's name. */
const levelMenuText = computed(() => {
  const names = chosenLevels.value
  if (!names.length) return props.compact ? tr('级别') : tr('按级别筛选')
  return props.compact && names.length > 1 ? tr('{0} 个级别', { 0: names.length }) : names.join(tr('、'))
})
const levelMenuLabel = computed(() => [tr('按级别筛选'), ...chosenLevels.value].join(' · '))

/** From 警告与错误, choosing one level narrows to it instead of taking it away. */
function onLevelSelect(item: MenuItem) {
  levelMenuOpen.value = false
  const level = item.id as LogLevel
  if (isIssuesPreset.value) selectedLevels.value = [level]
  else onFilterOptionClick(level)
}

function isFilterOptionActive(id: Filter): boolean {
  if (id === 'all') return isAllLevels.value
  if (id === 'issues') return isIssuesPreset.value
  return selectedLevels.value.includes(id)
}

function onFilterOptionClick(id: Filter) {
  if (id === 'all') {
    selectedLevels.value = []
    return
  }
  if (id === 'issues') {
    selectedLevels.value = isIssuesPreset.value ? [] : ['warning', 'error']
    return
  }
  const has = selectedLevels.value.includes(id)
  const next = has ? selectedLevels.value.filter((lvl) => lvl !== id) : [...selectedLevels.value, id]
  selectedLevels.value = next.length >= ALL_LOG_LEVELS.length ? [] : next
}

function toggleSingleLevel(level: LogLevel) {
  selectedLevels.value = isSingleLevel(level) ? [] : [level]
}

const detailExtracted = computed(() => (detailLine.value ? extractLogTarget(detailLine.value.message) : null))
const canPause = computed(() => paused.value || snap.value.connected || snap.value.logs.length > 0)
const debugFilterMuted = computed(
  () => selectedLevels.value.includes('debug') && kernelLogLevel.value !== 'debug',
)
/** Connections are written at info level: above it, looking one up finds nothing however long you wait. */
const connectionsMuted = computed(() =>
  snap.value.connected
  && !['debug', 'info'].includes(kernelLogLevel.value)
  && (isAllLevels.value || selectedLevels.value.includes('info')))
const LOG_CAP = 1000
/** Disconnected with nothing buffered: the card shrinks to the empty state instead of a full-height blank panel. */
const idleEmpty = computed(() => !snap.value.connected && !snap.value.logs.length && !paused.value && !debugFilterMuted.value)

const lineKey = (line: LogLine) => `${line.time_ms}|${line.level}|${line.message}`

/** Pausing freezes the list and every count, while the store keeps buffering (R28). */
const source = computed(() => (paused.value ? frozen.value : snap.value.logs))

const needle = computed(() => query.value.trim().toLowerCase())
const parsedQuery = computed(() => {
  const tokens = splitQueryTokens(query.value)
  const include: string[] = []
  const exclude: string[] = []
  for (const token of tokens) {
    if (token.length > 1 && token.startsWith('-')) {
      exclude.push(token.slice(1))
    } else {
      include.push(token)
    }
  }
  return { include, exclude }
})
const positiveQuery = computed(() => parsedQuery.value.include.join(' '))
const isFiltered = computed(() => Boolean(needle.value) || selectedLevels.value.length > 0)

function matchesLevelFilter(level: LogLevel): boolean {
  if (!selectedLevels.value.length) return true
  return selectedLevels.value.includes(level)
}

/**
 * Filtered rows keep a content-stable key (`time|level|message` plus an
 * occurrence counter for duplicate lines). Trimming the front of the capped
 * buffer then leaves every surviving key intact, so measured row heights and
 * mounted nodes survive ring-buffer shifts (R3, R31).
 */
const entries = computed<LogEntry[]>(() => {
  const { include, exclude } = parsedQuery.value
  const hasTextFilter = include.length > 0 || exclude.length > 0
  const seen = new Map<string, number>()
  const result: LogEntry[] = []
  for (const line of source.value) {
    const base = lineKey(line)
    const occurrence = seen.get(base) ?? 0
    seen.set(base, occurrence + 1)
    if (!matchesLevelFilter(line.level)) continue
    if (hasTextFilter) {
      const hay = `${line.level} ${LABEL[line.level]} ${line.message}`.toLowerCase()
      if (include.length && !matchesTokens(hay, include)) continue
      if (exclude.length && exclude.some((term) => hay.includes(term))) continue
    }
    result.push({ line, key: `${base}#${occurrence}` })
  }
  return result
})

const lines = computed(() => entries.value.map((entry) => entry.line))
const entryCount = computed(() => entries.value.length)

const virtual = useDynamicVirtualList(entryCount, {
  estimateHeight: 32,
  overscan: 6,
  keyOf: (index) => entries.value[index]?.key ?? index,
})

const visibleEntries = computed(() => {
  const { start, end } = virtual.window.value
  const list = entries.value
  const slice: { entry: LogEntry; index: number }[] = []
  for (let i = start; i < end && i < list.length; i += 1) {
    slice.push({ entry: list[i]!, index: i })
  }
  return slice
})

const rowElByKey = new Map<string, HTMLElement>()
const rowIndexByEl = new WeakMap<Element, number>()
let rowObserver: ResizeObserver | null = null
let containerObserver: ResizeObserver | null = null
let lastScrollerWidth = 0

if (typeof ResizeObserver !== 'undefined') {
  rowObserver = new ResizeObserver((observed) => {
    const el = scroller.value
    const updates: DynamicHeightUpdate[] = []
    for (const item of observed) {
      const idx = rowIndexByEl.get(item.target)
      if (idx === undefined) continue
      const h = item.borderBoxSize?.[0]?.blockSize || item.contentRect.height || (item.target as HTMLElement).offsetHeight
      if (h > 0) updates.push({ index: idx, height: h })
    }
    if (updates.length) {
      const delta = virtual.setItemHeights(updates, el, { follow: follow.value })
      if (delta !== 0 && follow.value) void toBottom()
    }
  })
}

function bindRow(key: string, index: number, el: unknown) {
  if (el instanceof HTMLElement) {
    const prev = rowElByKey.get(key)
    if (prev && prev !== el) {
      rowObserver?.unobserve(prev)
      rowIndexByEl.delete(prev)
    }
    rowElByKey.set(key, el)
    rowIndexByEl.set(el, index)
    rowObserver?.observe(el)
    const measured = el.getBoundingClientRect().height || el.offsetHeight
    if (measured > 0) {
      virtual.setItemHeight(index, measured, scroller.value, { follow: follow.value })
    }
  } else {
    const prev = rowElByKey.get(key)
    if (prev) {
      rowObserver?.unobserve(prev)
      rowIndexByEl.delete(prev)
      rowElByKey.delete(key)
    }
  }
}

const counts = computed(() => {
  const totals: Record<LogLevel, number> = { debug: 0, info: 0, warning: 0, error: 0 }
  for (const line of source.value) totals[line.level] += 1
  return totals
})

const issuesCount = computed(() => counts.value.warning + counts.value.error)

function countOfFilter(id: Filter): number {
  if (id === 'all') return source.value.length
  if (id === 'issues') return issuesCount.value
  return counts.value[id]
}

// Only the actionable warning/error total needs to compete with the messages.
const filterOptions = computed(() =>
  FILTERS.filter(({ id }) => isPreset(id)).map((option) => {
    const count = countOfFilter(option.id)
    return {
      id: option.id,
      label: option.id === 'issues' && count ? `${option.label} ${count}` : option.label,
      accessibleLabel: `${option.label} ${count}`,
    }
  }),
)

const logSummary = computed(() => {
  const details = FILTERS
    .filter(({ id }) => id !== 'all' && id !== 'issues' && counts.value[id] > 0)
    .map(({ label, id }) => `${label} ${countOfFilter(id)}`)
  return details.length ? [{ id: 'levels', text: details.join(' · ') }] : []
})

const emptyActionReason = computed(() =>
  source.value.length ? tr('当前筛选无匹配日志') : tr('没有日志'),
)

const kernelLevelItem = computed<MenuItem>(() => ({
  id: 'kernel-level',
  label: tr('内核输出级别'),
  icon: 'terminal',
  badge: RUNTIME_LEVEL_LABELS[kernelLogLevel.value](),
  disabled: Boolean(store.busy.logLevel),
  reason: tr('保存中'),
  testId: 'runtime-log-level-select',
  children: RUNTIME_LOG_LEVELS.map((level) => ({
    id: `${KERNEL_LEVEL_PREFIX}${level}`,
    label: RUNTIME_LEVEL_LABELS[level](),
    checked: level === kernelLogLevel.value,
    exclusive: true,
    testId: `runtime-log-level-${level}`,
  })),
}))

/** Search, the level filter and pause stay in reach; everything else is in this menu. */
const moreItems = computed<MenuItem[]>(() => idleEmpty.value && !isFiltered.value ? [kernelLevelItem.value] : [
  ...(isFiltered.value
    ? [{ id: 'reset', label: tr('重置筛选'), icon: 'filter', testId: 'reset-log-toolbar' }]
    : []),
  kernelLevelItem.value,
  {
    id: 'wrap',
    label: tr('自动换行'),
    icon: 'list',
    checked: wrap.value,
  },
  {
    id: 'copy',
    label: isFiltered.value
      ? tr('复制筛选 ({0})', { 0: lines.value.length })
      : tr('复制 {0} 行', { 0: lines.value.length }),
    icon: 'copy',
    divider: true,
    disabled: !lines.value.length,
    reason: emptyActionReason.value,
    testId: 'copy-logs',
  },
  {
    id: 'export',
    label: isFiltered.value
      ? tr('导出筛选 ({0})', { 0: lines.value.length })
      : tr('导出日志'),
    icon: 'download',
    disabled: !lines.value.length,
    reason: emptyActionReason.value,
    testId: 'export-logs',
  },
  {
    id: 'clear',
    label: tr('清空日志'),
    icon: 'trash',
    danger: true,
    disabled: !snap.value.logs.length,
    reason: tr('没有日志'),
    testId: 'clear-logs',
  },
])
function onMore(item: MenuItem) {
  if (item.id.startsWith(KERNEL_LEVEL_PREFIX)) void onRuntimeLogLevelChange(item.id.slice(KERNEL_LEVEL_PREFIX.length))
  else if (item.id === 'reset') resetFilters()
  else if (item.id === 'wrap') wrap.value = !wrap.value
  else if (item.id === 'copy') void copyFiltered()
  else if (item.id === 'export') void exportLogs()
  else if (item.id === 'clear') confirmClear.value = true
}

/** Lines buffered since the freeze, found from the frozen tail so a capped buffer still counts. */
const newCount = computed(() => {
  if (!paused.value || !pausedAt.value) return 0
  const live = snap.value.logs
  const tail = frozen.value.length ? lineKey(frozen.value[frozen.value.length - 1] as LogLine) : null
  if (tail) {
    const index = live.findIndex((line) => lineKey(line) === tail)
    if (index >= 0) return live.length - index - 1
  }
  return live.filter((line) => line.time_ms > (pausedAt.value ?? 0)).length
})

function pause() {
  frozen.value = snap.value.logs
  pausedAt.value = Date.now()
  paused.value = true
}

function resume() {
  paused.value = false
  pausedAt.value = null
  frozen.value = []
  if (follow.value) void toBottom(true)
}

function togglePause() {
  if (paused.value) resume()
  else pause()
}

function onUserScrollIntent() {
  virtual.clearProgrammaticScroll()
}

function onScroll(event: Event) {
  const el = scroller.value
  if (!el) return
  const { programmatic, nearBottom } = virtual.onScroll(event, 24)
  if (programmatic && follow.value) {
    if (!nearBottom) void toBottom()
    return
  }
  follow.value = nearBottom
}

async function toBottom(force = false) {
  if (!force && !follow.value) return
  await nextTick()
  const el = scroller.value
  if (el && (force || follow.value)) {
    virtual.scrollToBottom(el)
    await nextTick()
    if (scroller.value === el && (force || follow.value)) {
      virtual.scrollToBottom(el)
    }
  }
  if (force) follow.value = true
}

let lastEntryKeys: string[] = []
let lastFilterSig = ''

function currentFilterSig(): string {
  return `${selectedLevels.value.slice().sort().join(',')}|${query.value}|${paused.value ? 1 : 0}`
}

// The count stays pinned at the 1000-line cap, so a length watcher goes silent
// there. Watching the row list itself re-pins follow-tail after every append or
// trim, and compensates scrollTop on front-trim while reading history (R3, R31, R5).
watch(
  entries,
  (nextEntries) => {
    const sig = currentFilterSig()
    const nextKeys = nextEntries.map((entry) => entry.key)
    if (
      sig === lastFilterSig &&
      lastEntryKeys.length > 0 &&
      nextKeys.length > 0 &&
      lastEntryKeys[0] !== nextKeys[0]
    ) {
      const trimIndex = lastEntryKeys.indexOf(nextKeys[0]!)
      if (trimIndex > 0) {
        virtual.compensateFrontTrim(lastEntryKeys.slice(0, trimIndex), scroller.value, {
          follow: follow.value,
        })
      }
    }
    lastEntryKeys = nextKeys
    lastFilterSig = sig
    if (follow.value) void toBottom()
  },
  { immediate: true },
)
watch(paused, (on) => {
  rowMenuKey.value = null
  ctxMenu.value = null
  if (!on && follow.value) void toBottom()
})
watch([selectedLevels, query], () => {
  rowMenuKey.value = null
  ctxMenu.value = null
})
watch(wrap, () => {
  virtual.invalidate(scroller.value, { keepScroll: true })
  if (follow.value) void toBottom()
})

/** A connection asks for the lines about its host. */
watch(
  store.diagnosticTarget,
  (target) => {
    if (target?.kind !== 'log-search') return
    store.diagnosticTarget.value = null
    query.value = target.query
    selectedLevels.value = []
  },
  { immediate: true },
)

onMounted(() => {
  const el = scroller.value
  if (el) {
    virtual.measure(el)
    lastScrollerWidth = el.clientWidth
    if (typeof ResizeObserver !== 'undefined') {
      containerObserver = new ResizeObserver((observed) => {
        const current = scroller.value
        if (!current) return
        const width = observed[0]?.contentRect.width ?? current.clientWidth
        virtual.measure(current)
        if (lastScrollerWidth > 0 && Math.abs(width - lastScrollerWidth) >= 1) {
          virtual.invalidate(current, { keepScroll: true })
          if (follow.value) void toBottom()
        }
        lastScrollerWidth = width
      })
      containerObserver.observe(el)
    }
  }
  void toBottom(true)
})

onBeforeUnmount(() => {
  rowObserver?.disconnect()
  rowObserver = null
  containerObserver?.disconnect()
  containerObserver = null
  rowElByKey.clear()
})

function textOf(line: LogLine) {
  return `${formatClock(line.time_ms)} [${line.level}] ${line.message}`
}

async function copyLine(line: LogLine) {
  await store.copyText(textOf(line), tr('已复制这行日志'))
}

async function copyFiltered() {
  if (!lines.value.length) return
  const feedback = isFiltered.value
    ? tr('已复制筛选出的 {0} 行日志', { 0: lines.value.length })
    : tr('已复制 {0} 行日志', { 0: lines.value.length })
  await store.copyText(lines.value.map(textOf).join('\n'), feedback)
}

async function exportLogs() {
  if (!lines.value.length) return
  try {
    const path = await store.backend.exportLogs(lines.value.map(textOf).join('\n'))
    if (!path) return
    const feedback = isFiltered.value
      ? tr('已导出筛选出的 {0} 行日志到 {1}', { 0: lines.value.length, 1: path })
      : exportedText(path)
    store.toast(feedback, 'success')
  } catch (err) {
    store.toast(tr('导出失败：{0}', { 0: err instanceof Error ? err.message : String(err) }), 'error')
  }
}

async function clear() {
  confirmClear.value = false
  rowMenuKey.value = null
  ctxMenu.value = null
  detailLine.value = null
  const result = await store.clearLogs()
  frozen.value = []
  pausedAt.value = paused.value ? Date.now() : null
  if (result) store.toast(tr('日志已清空'), 'success')
}

function resetFilters() {
  query.value = ''
  selectedLevels.value = []
}

function rowMenuItems(line: LogLine): MenuItem[] {
  const extracted = extractLogTarget(line.message)
  const items: MenuItem[] = [
    { id: 'detail', label: tr('查看详情'), icon: 'info' },
    { id: 'copy', label: tr('复制这行'), icon: 'copy' },
    {
      id: 'level',
      label: isSingleLevel(line.level) ? tr('恢复全部级别') : tr('只看{0}级别', { 0: levelName(line.level) }),
      icon: 'filter',
    },
  ]
  if (extracted) {
    items.push(
      {
        id: 'filter-target',
        label: tr('日志内筛选「{0}」', { 0: extracted.target }),
        icon: 'search',
      },
      {
        id: 'open-connections',
        label: tr('在连接页搜索「{0}」', { 0: extracted.target }),
        icon: 'activity',
      },
      {
        id: 'open-rule-match',
        label: tr('在规则页匹配测试「{0}」', { 0: extracted.target }),
        icon: 'route',
      },
    )
    if (isDomainTarget(extracted.target)) {
      items.push({
        id: 'open-dns-query',
        label: tr('DNS 查询「{0}」', { 0: extracted.target }),
        icon: 'locate',
      })
    }
  }
  return items
}

function toggleRowMenu(key: string) {
  ctxMenu.value = null
  rowMenuKey.value = rowMenuKey.value === key ? null : key
}

function openRowContextMenu(line: LogLine, event: MouseEvent) {
  rowMenuKey.value = null
  if (props.compact) {
    detailLine.value = line
    return
  }
  ctxMenu.value = {
    x: event.clientX,
    y: event.clientY,
    line,
    items: rowMenuItems(line),
  }
}

function onContextSelect(item: MenuItem) {
  const line = ctxMenu.value?.line
  ctxMenu.value = null
  if (!line) return
  onRowAction(item, line)
}

function onRowClick(line: LogLine, event: MouseEvent) {
  if (!props.compact) return
  const target = event.target as HTMLElement | null
  if (target?.closest('button, a, [role="menu"]')) return
  const selection = typeof window !== 'undefined' ? window.getSelection()?.toString() : ''
  if (selection && selection.trim()) return
  detailLine.value = line
}

function onRowAction(item: MenuItem, line: LogLine) {
  rowMenuKey.value = null
  ctxMenu.value = null
  if (item.id === 'detail') {
    detailLine.value = line
    return
  }
  if (item.id === 'copy') {
    void copyLine(line)
    return
  }
  if (item.id === 'level') {
    toggleSingleLevel(line.level)
    return
  }
  const extracted = extractLogTarget(line.message)
  if (!extracted) return
  if (item.id === 'filter-target') {
    query.value = extracted.target
  } else if (item.id === 'open-connections') {
    store.openConnectionSearch(extracted.target)
  } else if (item.id === 'open-rule-match') {
    store.openRuleMatch({ target: extracted.target, dstPort: extracted.port })
  } else if (item.id === 'open-dns-query') {
    store.openDnsQuery(extracted.target)
  }
}

const conflictAction = computed<{ message: string; label: string; tab: 'network' | 'tun'; focus?: string } | null>(() => {
  if (snap.value.connected) return null
  for (let i = source.value.length - 1; i >= 0; i -= 1) {
    const line = source.value[i]!
    if (line.level !== 'error') continue
    if (line.hint === 'port') {
      const labels = {
        mixed: '混合代理端口',
        http: 'HTTP 端口',
        socks: 'SOCKS 端口',
        redir: 'redir 端口',
        tproxy: 'tproxy 端口',
      } as const
      const kind = tr(labels[line.hint_kind ?? 'mixed'])
      return {
        message: tr('本地监听端口冲突导致内核未能启动，可前往网络设置更换{0}后重新连接。', { 0: kind }),
        label: tr('更换{0}', { 0: kind }),
        tab: 'network',
        focus: line.hint_kind && line.hint_kind !== 'mixed' ? 'extra-ports' : 'mixed-port',
      }
    }
    if (line.hint === 'tun') {
      return {
        message: tr('虚拟网卡冲突导致内核未能启动，可前往 TUN 设置调整或关闭其他 VPN 后重试。'),
        get label() { return tr('TUN 设置') },
        tab: 'tun',
      }
    }
  }
  return null
})
</script>

<template>
  <div class="page logs" :class="{ 'is-compact': compact }">
    <Teleport :to="toolbarHost ?? 'body'" :disabled="!toolbarHost">
      <PageToolbar
        v-model="query"
        class="log-toolbar"
        menu-in-back-bar
        :hide-search="idleEmpty && !isFiltered"
        :placeholder="tr('搜索日志')"
        :search-label="tr('搜索日志（支持 -排除词）')"
        :count="isFiltered ? `${lines.length}/${source.length}` : undefined"
        :menu-items="moreItems"
        :menu-info="logSummary"
        :menu-label="tr('更多日志操作')"
        @select="onMore"
      >
        <template #headerActions>
          <button
            v-if="canPause"
            type="button"
            class="btn ghost sm"
            :class="{ active: paused, 'mobile-back-pause': compact }"
            :aria-pressed="paused"
            data-testid="pause-logs"
            @click="togglePause"
          >
            <Icon v-if="compact" :name="paused ? 'play' : 'pause'" :size="16" />
            <span>{{ paused ? tr('继续') : tr('暂停') }}</span>
          </button>
        </template>
      </PageToolbar>
    </Teleport>
    <div v-if="!idleEmpty || isFiltered" class="log-levels" data-testid="log-levels" role="group" :aria-label="tr('日志级别')">
      <div
        class="segmented sm log-level-filter"
        :class="{ 'has-warnings': counts.warning, 'has-errors': counts.error }"
      >
        <button
          v-for="option in filterOptions"
          :key="option.id"
          type="button"
          class="segment"
          :class="{ active: isFilterOptionActive(option.id) }"
          :data-value="option.id"
          :aria-pressed="isFilterOptionActive(option.id)"
          :aria-label="option.accessibleLabel"
          @click="onFilterOptionClick(option.id)"
        >
          {{ option.label }}
        </button>
      </div>
      <div ref="levelMenuAnchor" class="menu-anchor" @keydown.esc.stop.prevent="levelMenuOpen = false">
        <button
          type="button"
          class="btn ghost sm log-level-menu"
          :class="{ active: chosenLevels.length }"
          aria-haspopup="menu"
          :aria-expanded="levelMenuOpen"
          :aria-label="levelMenuLabel"
          :title="levelMenuLabel"
          data-testid="toggle-log-filters"
          @click="levelMenuOpen = !levelMenuOpen"
        >
          {{ levelMenuText }}<Icon name="chevron-down" :size="13" />
        </button>
        <Menu
          :open="levelMenuOpen"
          :items="levelItems"
          :label="tr('按级别筛选')"
          align="start"
          :anchor="levelMenuAnchor"
          @select="onLevelSelect"
          @close="levelMenuOpen = false"
        />
      </div>
    </div>
    <span class="sr-only" data-testid="log-count">{{ tr('{0} 条', { 0: source.length }) }}</span>
    <p v-if="paused" class="small log-status" role="status" data-testid="log-paused">
      {{ tr('暂停于') }} <time>{{ formatClock(pausedAt ?? 0) }}</time>
      <template v-if="newCount"> · {{ tr('新日志') }} <strong data-testid="log-new">{{ newCount }}</strong></template>
    </p>

    <div v-if="conflictAction" class="banner error log-conflict" role="alert" data-testid="log-conflict">
      <Icon name="alert" :size="16" />
      <span class="grow small">{{ conflictAction.message }}</span>
      <button
        type="button"
        class="btn ghost sm"
        data-testid="logs-open-settings"
        @click="store.openSettings(conflictAction.tab, conflictAction.focus)"
      >
        <Icon name="sliders" :size="14" />{{ conflictAction.label }}
      </button>
    </div>

    <div v-if="debugFilterMuted && lines.length" class="banner info small log-debug-hint" role="status" data-testid="logs-debug-hint">
      <Icon name="info" :size="15" />
      <span class="grow">{{ tr('当前内核输出级别为「{0}」，新的 DBG 日志不会被记录。', { 0: RUNTIME_LEVEL_LABELS[kernelLogLevel]() }) }}</span>
      <button
        type="button"
        class="btn ghost sm"
        :disabled="Boolean(store.busy.logLevel)"
        data-testid="logs-enable-debug"
        @click="onRuntimeLogLevelChange('debug')"
      >
        {{ tr('切换为调试') }}
      </button>
    </div>

    <div class="log-card" :class="{ 'is-idle': idleEmpty }" data-testid="log-card">
      <div
        ref="scroller"
        class="log-scroll"
        :class="{ 'no-wrap': !wrap }"
        data-testid="log-scroll"
        role="region"
        :aria-label="tr('日志内容')"
        tabindex="0"
        @scroll="onScroll"
        @wheel.passive="onUserScrollIntent"
        @touchstart.passive="onUserScrollIntent"
        @pointerdown.passive="onUserScrollIntent"
      >
        <EmptyState
          v-if="!lines.length && debugFilterMuted"
          compact
          variant="no-match"
          icon="terminal"
          :title="tr('当前未开启调试日志')"
          :description="tr('当前内核输出级别为「{0}」，不会输出 DBG 日志。切换到调试级别后可实时查看。', { 0: RUNTIME_LEVEL_LABELS[kernelLogLevel]() })"
          data-testid="logs-debug-empty"
        >
          <template #action>
            <div class="log-empty-actions">
              <button
                type="button"
                class="btn primary sm"
                :disabled="Boolean(store.busy.logLevel)"
                data-testid="logs-enable-debug"
                @click="onRuntimeLogLevelChange('debug')"
              >
                {{ tr('切换内核到调试级别') }}
              </button>
              <button
                v-if="source.length"
                type="button"
                class="btn ghost sm"
                data-testid="clear-log-filter"
                @click="resetFilters"
              >
                {{ tr('清空筛选') }}
              </button>
            </div>
          </template>
        </EmptyState>
        <EmptyState
          v-else-if="!lines.length && !source.length && !snap.connected"
          compact
          variant="unavailable"
          icon="terminal"
          :title="tr('暂无日志')"
          :description="tr('连接后内核输出会出现在这里。')"
        >
          <template #action>
            <button
              type="button"
              class="btn primary sm"
              :disabled="store.connecting.value"
              :aria-busy="store.connecting.value || undefined"
              data-testid="logs-empty-connect"
              @click="store.connect()"
            >
              <span v-if="store.connecting.value" class="spinner xs" aria-hidden="true" />
              <Icon v-else :name="store.hasProfiles.value ? 'power' : 'plus'" :size="14" />
              {{ store.hasProfiles.value ? (store.connecting.value ? tr('连接中') : tr('立即连接')) : tr('添加配置') }}
            </button>
          </template>
        </EmptyState>
        <EmptyState
          v-else-if="!lines.length && connectionsMuted"
          compact
          variant="no-match"
          icon="terminal"
          :title="tr('当前级别不记录连接')"
          :description="tr('内核输出级别为「{0}」。切换到信息级别后，新的连接会出现在这里。', { 0: RUNTIME_LEVEL_LABELS[kernelLogLevel]() })"
          data-testid="logs-info-empty"
        >
          <template #action>
            <div class="log-empty-actions">
              <button
                type="button"
                class="btn primary sm"
                :disabled="Boolean(store.busy.logLevel)"
                data-testid="logs-enable-info"
                @click="onRuntimeLogLevelChange('info')"
              >{{ tr('切换为信息级别') }}</button>
              <button v-if="source.length" type="button" class="btn ghost sm" data-testid="clear-log-filter" @click="resetFilters">{{ tr('清空筛选') }}</button>
            </div>
          </template>
        </EmptyState>
        <EmptyState
          v-else-if="!lines.length"
          compact
          :variant="source.length ? 'no-match' : 'no-data'"
          :icon="source.length ? undefined : 'terminal'"
          :title="source.length ? tr('没有匹配的日志') : tr('暂无日志')"
          :description="source.length >= LOG_CAP ? tr('只保留最近 1000 条日志，较早的记录可能已被清除。') : source.length ? tr('换一个关键词或级别，或清空当前筛选。') : tr('内核输出会实时出现在这里。')"
        >
          <template v-if="source.length" #action>
            <button type="button" class="btn ghost sm" data-testid="clear-log-filter" @click="resetFilters">{{ tr('清空筛选') }}</button>
          </template>
        </EmptyState>
        <template v-else>
          <div
            v-if="virtual.offset.value > 0"
            class="log-spacer"
            aria-hidden="true"
            :style="{ height: `${virtual.offset.value}px` }"
          ></div>
          <div
            v-for="item in visibleEntries"
            :key="item.entry.key"
            :ref="(el) => bindRow(item.entry.key, item.index, el)"
            class="log-line"
            :class="[item.entry.line.level, { 'menu-open': rowMenuKey === item.entry.key, 'is-compact-row': compact }]"
            :data-log-index="item.index"
            :data-log-line="lineKey(item.entry.line)"
            :data-log-key="item.entry.key"
            @click="onRowClick(item.entry.line, $event)"
            @contextmenu.prevent="openRowContextMenu(item.entry.line, $event)"
          >
            <button
              v-if="compact"
              type="button"
              class="log-time"
              :aria-label="`${tr('日志详情')} · ${formatClock(item.entry.line.time_ms)}`"
              aria-haspopup="dialog"
              @click.stop="detailLine = item.entry.line"
            >{{ formatClock(item.entry.line.time_ms) }}</button>
            <span v-else class="log-time">{{ formatClock(item.entry.line.time_ms) }}</span>
            <span class="log-msg mono"><button
              v-if="isIssueLevel(item.entry.line.level)"
              type="button"
              class="log-level"
              :title="isSingleLevel(item.entry.line.level) ? tr('点击恢复全部级别') : tr('只看{0}级别', { 0: levelName(item.entry.line.level) })"
              data-testid="log-level-badge"
              :aria-pressed="isSingleLevel(item.entry.line.level)"
              @click.stop="toggleSingleLevel(item.entry.line.level)"
            >{{ levelName(item.entry.line.level) }}</button><HighlightText :text="item.entry.line.message" :query="positiveQuery" /></span>
            <div v-if="!compact" class="log-line-actions">
              <button
                type="button"
                class="icon-btn sm log-copy"
                :aria-label="tr('复制 {0} 的这行日志', { 0: formatClock(item.entry.line.time_ms) })"
                :title="tr('复制这行')"
                data-testid="copy-log-line"
                @click="copyLine(item.entry.line)"
              >
                <Icon name="copy" :size="13" />
              </button>
              <div class="menu-anchor log-row-menu">
                <button
                  type="button"
                  class="icon-btn sm log-more-btn"
                  :aria-label="tr('更多行操作')"
                  :title="tr('日志行操作')"
                  aria-haspopup="menu"
                  :aria-expanded="rowMenuKey === item.entry.key"
                  data-testid="log-line-more"
                  @click.stop="toggleRowMenu(item.entry.key)"
                >
                  <Icon name="more" :size="13" />
                </button>
                <Menu
                  v-if="rowMenuKey === item.entry.key"
                  :open="true"
                  :items="rowMenuItems(item.entry.line)"
                  :label="tr('日志行操作')"
                  @select="onRowAction($event, item.entry.line)"
                  @close="rowMenuKey = null"
                />
              </div>
            </div>
          </div>
          <div
            v-if="virtual.tail.value > 0"
            class="log-spacer"
            aria-hidden="true"
            :style="{ height: `${virtual.tail.value}px` }"
          ></div>
        </template>
      </div>
      <Transition name="menu-pop">
        <button v-if="!follow" type="button" class="jump" data-testid="log-jump" @click="toBottom(true)">
          <Icon name="down" :size="14" />{{ tr('最新') }} </button>
      </Transition>
    </div>

    <Modal
      :open="detailLine !== null"
      :title="tr('日志详情')"
      detent="medium"
      @close="detailLine = null"
    >
      <div v-if="detailLine" class="log-detail-body" data-testid="log-detail-body">
        <div class="log-detail-meta" :class="detailLine.level">
          <span class="log-level">{{ levelName(detailLine.level) }}</span>
          <span class="muted tabular">{{ formatClock(detailLine.time_ms) }}</span>
          <span v-if="detailExtracted" class="muted">{{ detailExtracted.target }}{{ detailExtracted.port ? `:${detailExtracted.port}` : '' }}</span>
        </div>
        <pre class="log-detail-message mono" data-selectable>{{ detailLine.message }}</pre>
        <div class="log-detail-actions">
          <button type="button" class="link-btn" @click="toggleSingleLevel(detailLine.level); detailLine = null">
            {{ isSingleLevel(detailLine.level) ? tr('恢复全部级别') : tr('只看{0}级别', { 0: levelName(detailLine.level) }) }}
          </button>
          <template v-if="detailExtracted">
            <button type="button" class="link-btn" @click="query = detailExtracted.target; detailLine = null">{{ tr('日志内筛选') }}</button>
            <button type="button" class="link-btn" @click="store.openConnectionSearch(detailExtracted.target); detailLine = null">{{ tr('在连接页搜索') }}</button>
            <button type="button" class="link-btn" @click="store.openRuleMatch({ target: detailExtracted.target, dstPort: detailExtracted.port }); detailLine = null">{{ tr('规则匹配测试') }}</button>
            <button
              v-if="isDomainTarget(detailExtracted.target)"
              type="button"
              class="link-btn"
              data-testid="log-detail-dns-query"
              @click="store.openDnsQuery(detailExtracted.target); detailLine = null"
            >{{ tr('DNS 查询') }}</button>
          </template>
        </div>
      </div>
      <template #footer>
        <button
          v-if="detailLine"
          type="button"
          class="btn primary"
          data-testid="log-detail-copy"
          @click="copyLine(detailLine)"
        >
          <Icon name="copy" :size="15" />{{ tr('复制这行') }}
        </button>
      </template>
    </Modal>

    <Modal :open="confirmClear" :title="tr('清空日志')" @close="confirmClear = false">
      <p class="small">{{ tr('将清空当前') }} {{ snap.logs.length }} {{ tr('条日志，操作无法撤销。') }}</p>
      <template #footer>
        <button type="button" class="btn ghost" data-testid="cancel-clear-logs" @click="confirmClear = false">{{ tr('取消') }}</button>
        <button type="button" class="btn danger" data-testid="confirm-clear-logs" @click="clear">{{ tr('清空日志') }}</button>
      </template>
    </Modal>

    <ContextMenu
      :open="Boolean(ctxMenu)"
      :x="ctxMenu?.x ?? 0"
      :y="ctxMenu?.y ?? 0"
      :items="ctxMenu?.items ?? []"
      :label="tr('日志行操作')"
      @select="onContextSelect"
      @close="ctxMenu = null"
    />
  </div>
</template>

<style scoped>
.log-empty-actions {
  display: inline-flex;
  flex-wrap: wrap;
  justify-content: center;
  gap: var(--space-2);
}
.log-line.is-compact-row {
  cursor: pointer;
}
.log-detail-body {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.log-detail-meta {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 4px 12px;
  font-size: var(--type-secondary);
}
.log-detail-meta > * {
  margin: 0;
  overflow-wrap: anywhere;
}
.log-detail-message {
  max-height: 44vh;
  margin: 0;
  overflow-y: auto;
  font-size: var(--text-md);
  line-height: var(--leading-relaxed);
  overflow-wrap: anywhere;
  white-space: pre-wrap;
  user-select: text;
}
.log-detail-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px 20px;
  font-size: var(--type-secondary);
}
.compact .log-detail-actions .link-btn {
  min-height: 32px;
}
</style>

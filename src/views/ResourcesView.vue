<script setup lang="ts">
import { locale, t, tr } from '../lib/i18n'

import { computed, defineAsyncComponent, inject, nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, watch } from 'vue'
import EmptyState from '../components/EmptyState.vue'
import FilterToggle from '../components/FilterToggle.vue'
import GeoUpdateReport from '../components/GeoUpdateReport.vue'
import HighlightText from '../components/HighlightText.vue'
import GroupMark from '../components/GroupMark.vue'
import Icon from '../components/Icon.vue'
import LargeTitleHeader from '../components/LargeTitleHeader.vue'
import Menu, { type MenuItem } from '../components/Menu.vue'
import Modal from '../components/Modal.vue'
import NodeNameParts from '../components/NodeNameParts.vue'
import PageToolbar from '../components/PageToolbar.vue'
import Segmented from '../components/Segmented.vue'
import SelectField, { type SelectOption } from '../components/SelectField.vue'
import SettingsRow from '../components/settings/SettingsRow.vue'
import SettingsSection from '../components/settings/SettingsSection.vue'
import SubscriptionUsage from '../components/SubscriptionUsage.vue'
import Toggle from '../components/Toggle.vue'
import Skeleton from '../components/Skeleton.vue'
import { delayText, delayTone, formatBytes, formatRelative, protocolLabel, protocolSearchTerms } from '../lib/format'
import { geoFailure, geoKeys, geoOrigin, geoUrlError, originLabel, type GeoKey, type GeoOrigin, type GeoUpdate } from '../lib/geo'
import { runPool } from '../lib/pool'
import { matchesTokens, splitQueryTokens } from '../lib/search'
import { useStore } from '../lib/store'
import { nodeNameTails, splitNodeName } from '../lib/ui/nodeName'
import { useWindowedRows } from '../lib/ui/windowedRows'
import { useVirtualList } from '../lib/ui/virtual'
import {
  defaultGeoUrls,
  LANDING_GROUP_NAME,
  type CuratedRulePack,
  type GeoFile,
  type GeoSource,
  type GeoUrls,
  type KernelSettings,
  type ProviderDetail,
  type ProviderRow,
  type VisualProxyProvider,
  type VisualRuleProvider,
  type VisualRuleProviderBehavior,
  type VisualRuleProviderFormat,
} from '../lib/types'

const NodeShareModal = defineAsyncComponent(() => import('../components/NodeShareModal.vue'))

/** `scope` shows one kind inside another page: proxy sets in 配置, rule sets with GEO in 规则. */
const props = defineProps<{ compact?: boolean; scope?: 'proxy' | 'rule' }>()
const store = useStore()
const inScope = (kind: 'proxy' | 'rule') => !props.scope || props.scope === kind
const snap = computed(() => store.snapshot.value)
const connectionBack = inject<(() => void) | null>('connectionBack', null)
const ruleBack = inject<(() => void) | null>('ruleBack', null)

function closeProviderDetail() {
  const closedName = detail.value?.row.name ?? null
  detail.value = null
  if (
    typeof window !== 'undefined' &&
    window.matchMedia?.('(pointer: coarse)').matches !== true
  ) {
    void nextTick(() => {
      if (document.activeElement && document.activeElement !== document.body) return
      const target =
        document.querySelector<HTMLElement>('[data-testid="connection-return"]') ??
        document.querySelector<HTMLElement>('[data-testid="rule-return"]') ??
        document.querySelector<HTMLElement>('[data-testid="page-back"]') ??
        (closedName ? document.querySelector<HTMLElement>(`[data-testid="open-provider-${CSS.escape(closedName)}"]`) : null)
      target?.focus({ preventScroll: true })
    })
  }
}

async function returnToConnection() {
  detail.value = null
  await nextTick()
  if (connectionBack) connectionBack()
  else store.go('connections')
}

async function returnToRule() {
  detail.value = null
  await nextTick()
  if (ruleBack) ruleBack()
  else store.go('rules')
}

type Action = 'update' | 'healthcheck'
type RowState = 'pending' | 'error' | 'success'
type ProviderFilter = 'all' | 'proxy' | 'rule' | 'failed'

interface RowProgress {
  state: RowState
  action: Action
  reason: string | null
  retrying?: boolean
}

interface BatchState {
  running: boolean
  action: Action | null
  done: number
  total: number
}

const providers = shallowRef<ProviderRow[]>([])
const error = ref<string | null>(null)
const loading = ref(false)
const loaded = ref(false)
const geoBusy = ref(false)
const progress = reactive<Record<string, RowProgress>>({})
const batchState = reactive<Record<'proxy' | 'rule', BatchState>>({
  proxy: { running: false, action: null, done: 0, total: 0 },
  rule: { running: false, action: null, done: 0, total: 0 },
})

const proxySets = computed(() => providers.value.filter((item) => item.kind === 'proxy'))
const ruleSets = computed(() => providers.value.filter((item) => item.kind === 'rule'))

const query = ref('')
const providerFilter = ref<ProviderFilter>('all')
const needle = computed(() => query.value.trim().toLowerCase())
const queryTokens = computed(() => splitQueryTokens(query.value))
const isFiltered = computed(() => Boolean(needle.value) || providerFilter.value !== 'all')

const visualProviders = computed(() => snap.value.visual_providers)
const visualRuleProviders = computed(() => visualProviders.value.rule_providers)
const visualProxyProviders = computed(() => visualProviders.value.proxy_providers)
const visualProviderWarnings = computed(() => snap.value.visual_provider_warnings.filter((item) => inScope(item.kind)))
const visualProvidersTotal = computed(
  () => (inScope('rule') ? visualRuleProviders.value.length : 0) + (inScope('proxy') ? visualProxyProviders.value.length : 0),
)

const filteredVisualRuleProviders = computed(() => {
  if (!inScope('rule') || providerFilter.value === 'proxy') return []
  if (providerFilter.value === 'failed') {
    const warned = new Set(visualProviderWarnings.value.filter((w) => w.kind === 'rule').map((w) => w.provider_id))
    return visualRuleProviders.value.filter((item) => warned.has(item.id))
  }
  if (!queryTokens.value.length) return visualRuleProviders.value
  return visualRuleProviders.value.filter((item) =>
    matchesTokens(`${item.name} ${item.policy} ${item.behavior} ${item.format} ${item.url} ${item.note}`, queryTokens.value),
  )
})
const filteredVisualProxyProviders = computed(() => {
  if (!inScope('proxy') || providerFilter.value === 'rule') return []
  if (providerFilter.value === 'failed') {
    const warned = new Set(visualProviderWarnings.value.filter((w) => w.kind === 'proxy').map((w) => w.provider_id))
    return visualProxyProviders.value.filter((item) => warned.has(item.id))
  }
  if (!queryTokens.value.length) return visualProxyProviders.value
  return visualProxyProviders.value.filter((item) =>
    matchesTokens(`${item.name} ${item.url} ${item.filter} ${item.note}`, queryTokens.value),
  )
})
const filteredVisualCount = computed(
  () => filteredVisualRuleProviders.value.length + filteredVisualProxyProviders.value.length,
)
const showVisualProvidersCard = computed(() => filteredVisualCount.value > 0)

const canFilter = computed(
  () => (snap.value.kernel_running && providers.value.length > 0) || visualProvidersTotal.value > 0,
)
// Keep the row and the error count in the Issues view until the retry finishes.
const needsAttention = (row: ProviderRow) => stateOf(row)?.state === 'error' || stateOf(row)?.retrying
const failedTotal = computed(() =>
  providers.value.filter(needsAttention).length +
  visualProviderWarnings.value.length +
  Number(inScope('rule') && geoNeedsAttention.value),
)
/** Phones and the longer English names use one word each; the full name stays as the accessible label. */
const shortFilters = computed(() => props.compact || locale.value === 'en')
const filtersOpen = ref(false)
const PROVIDER_FILTER_OPTIONS = computed(() => [
  { id: 'all' as const, label: tr('全部') },
  ...(props.scope ? [] : [
    { id: 'proxy' as const, label: shortFilters.value ? tr('代理') : tr('代理集'), accessibleLabel: tr('代理集') },
    { id: 'rule' as const, label: shortFilters.value ? tr('规则') : tr('规则集'), accessibleLabel: tr('规则集') },
  ]),
  ...(failedTotal.value > 0 || providerFilter.value === 'failed'
    ? [{ id: 'failed' as const, label: failedTotal.value > 0 ? `${tr('异常')} (${failedTotal.value})` : tr('异常') }]
    : []),
])
const matchesQuery = (row: ProviderRow) =>
  !queryTokens.value.length || matchesTokens(`${row.name} ${row.behavior} ${row.format}`, queryTokens.value)
const matchesFilter = (row: ProviderRow) => {
  if (providerFilter.value === 'proxy' && row.kind !== 'proxy') return false
  if (providerFilter.value === 'rule' && row.kind !== 'rule') return false
  if (providerFilter.value === 'failed' && !needsAttention(row)) return false
  return true
}
const matches = (row: ProviderRow) => matchesFilter(row) && matchesQuery(row)
const sections = computed(() => [
  { kind: 'proxy' as const, get title() { return props.compact ? t('resources.proxyShort') : tr('代理集') }, all: proxySets.value, rows: proxySets.value.filter(matches) },
  { kind: 'rule' as const, get title() { return tr('规则集') }, all: ruleSets.value, rows: ruleSets.value.filter(matches) },
])
// GEO counts as one result, including when a filename is the only hit; custom visual providers count too.
const totalResourceCount = computed(() => providers.value.length + visualProvidersTotal.value + Number(inScope('rule')))
const visibleCount = computed(
  () =>
    sections.value.reduce((sum, section) => sum + section.rows.length, Number(showGeoCard.value)) +
    filteredVisualCount.value,
)
const noMatch = computed(() => canFilter.value && isFiltered.value && visibleCount.value === 0)

function resetFilters() {
  query.value = ''
  providerFilter.value = 'all'
}

/** Sections fold away once they are just plumbing; the choice survives restarts. */
const COLLAPSE_KEY = 'billow.resources.collapsed'
function readCollapsed(): Record<'proxy' | 'rule', boolean> {
  try {
    const raw = JSON.parse(localStorage.getItem(COLLAPSE_KEY) ?? '{}') as Record<string, unknown>
    return { proxy: raw.proxy === true, rule: raw.rule === true }
  } catch {
    return { proxy: false, rule: false }
  }
}
const collapsed = reactive(readCollapsed())
function toggleSection(kind: 'proxy' | 'rule') {
  collapsed[kind] = !collapsed[kind]
  try {
    localStorage.setItem(COLLAPSE_KEY, JSON.stringify(collapsed))
  } catch {
    // Storage is optional; the fold still applies for this session.
  }
}
/** Active search or category/status filter always reveals matching sections, folded or not. */
const isOpen = (kind: 'proxy' | 'rule') => !collapsed[kind] || isFiltered.value

/** One-line digest for a folded section: freshest update and anything needing attention. */
function sectionSummary(rows: ProviderRow[]): string {
  const parts: string[] = []
  const failed = rows.filter((row) => stateOf(row)?.state === 'error')
  if (failed.length) {
    const allHealthcheck = failed.every((row) => stateOf(row)?.action === 'healthcheck')
    parts.push(allHealthcheck ? tr('{0} 个检查失败', { 0: failed.length }) : tr('{0} 个更新失败', { 0: failed.length }))
  }
  const latest = rows.reduce<number | null>((max, row) => {
    const ms = updatedMs(row)
    return ms != null && (max == null || ms > max) ? ms : max
  }, null)
  if (latest != null) parts.push(tr('最近更新 {0}', { 0: formatRelative(latest) }))
  return parts.join(' · ')
}

/** Inline providers carry their content in the config, so no fetch can update them (R28). */
const isInline = (row: ProviderRow) => row.vehicle.toLowerCase().includes('inline')

const keyOf = (row: ProviderRow) => `${row.kind}:${row.name}`
const stateOf = (row: ProviderRow) => progress[keyOf(row)] ?? null
const isPending = (row: ProviderRow) => stateOf(row)?.state === 'pending'
const rowBusy = (row: ProviderRow) => isPending(row) || batchState[row.kind].running
const hasPendingInKind = (kind: 'proxy' | 'rule') =>
  Object.entries(progress).some(([key, value]) => key.startsWith(`${kind}:`) && value.state === 'pending')
const sectionBusy = (kind: 'proxy' | 'rule') =>
  batchState[kind].running || hasPendingInKind(kind)
const updatedMs = (row: ProviderRow) => {
  const ms = Date.parse(row.updated_at)
  return Number.isNaN(ms) || ms < 86_400_000 ? null : ms
}

let loadVersion = 0
let detailVersion = 0
let batchEpoch = 0
let disposed = false

async function load(quiet = false) {
  if (disposed) return
  if (snap.value.connected && snap.value.packet_controller_ready === false) {
    error.value = null
    loading.value = true
    return
  }
  const version = ++loadVersion
  if (!quiet) loading.value = true
  try {
    const result = await store.backend.providers()
    if (disposed || version !== loadVersion) return
    if (result.error) {
      // A read failure must not leave last round's rows on screen (R29).
      error.value = result.error
      providers.value = []
    } else {
      providers.value = result.providers.filter((row) => inScope(row.kind))
      error.value = null
      consumeFocusProvider()
    }
  } catch (err) {
    if (disposed || version !== loadVersion) return
    error.value = err instanceof Error ? err.message : String(err)
    providers.value = []
  } finally {
    if (!disposed && version === loadVersion) {
      loading.value = false
      loaded.value = true
    }
  }
}

async function act(row: ProviderRow, action: Action, quiet = false, expectedEpoch = batchEpoch) {
  if (isPending(row)) return false
  const key = keyOf(row)
  progress[key] = { state: 'pending', action, reason: null, retrying: stateOf(row)?.state === 'error' }
  try {
    await store.backend.providerAction(row.kind, row.name, action)
    if (disposed || expectedEpoch !== batchEpoch) return false
    progress[key] = { state: 'success', action, reason: null }
    if (!quiet) {
      store.toast(action === 'update' ? tr('{0} 已更新', { 0: row.name }) : tr('{0} 健康检查完成', { 0: row.name }), 'success')
    }
    return true
  } catch (err) {
    if (disposed || expectedEpoch !== batchEpoch) return false
    const reason = err instanceof Error ? err.message : String(err)
    progress[key] = { state: 'error', action, reason }
    if (!quiet) store.toast(`${row.name}：${reason}`, 'error')
    return false
  }
}

async function single(row: ProviderRow, action: Action): Promise<boolean> {
  if (!snap.value.kernel_running || rowBusy(row) || (action === 'update' && isInline(row))) return false
  const epoch = batchEpoch
  const ok = await act(row, action, false, epoch)
  if (disposed || epoch !== batchEpoch) return false
  if (ok) await load(true)
  // A health check only touches its own row; no full page reload and no other row state.
  if (action === 'healthcheck') void store.refresh()
  return ok
}

async function runDetailAction(action: Action) {
  const row = detail.value?.row
  if (!row) return
  const version = detailVersion
  const ok = await single(row, action)
  if (!ok || disposed || detailVersion !== version) return
  const current = detail.value?.row
  if (current && current.kind === row.kind && current.name === row.name) {
    await openDetail(providers.value.find((item) => keyOf(item) === keyOf(current)) ?? current, true)
  }
}

const failedRows = (rows: ProviderRow[]) =>
  rows.filter((row) => {
    const state = stateOf(row)
    if (!state || state.state !== 'error') return false
    return state.action === 'healthcheck' || !isInline(row)
  })

/**
 * Bounded concurrent pool: runs update or healthcheck across up to 3 proxy providers
 * or 4 rule providers in parallel while keeping per-row state isolated, mutually
 * excluding concurrent batches per section, and safely invalidating on profile switch / stop.
 */
async function runBatch(
  rows: ProviderRow[],
  kind: 'proxy' | 'rule',
  action: Action,
  onlyFailed = false,
  quietSummary = false,
) {
  if (!snap.value.kernel_running || sectionBusy(kind)) return
  const targets: { row: ProviderRow; action: Action }[] = onlyFailed
    ? failedRows(rows).map((row) => ({ row, action: stateOf(row)?.action ?? action }))
    : rows
        .filter((row) => action === 'healthcheck' || !isInline(row))
        .map((row) => ({ row, action }))
  if (!targets.length) return

  const epoch = batchEpoch
  const allHealthcheck = targets.every((item) => item.action === 'healthcheck')
  const anyHealthcheck = targets.some((item) => item.action === 'healthcheck')
  const displayAction: Action = allHealthcheck ? 'healthcheck' : 'update'

  batchState[kind].running = true
  batchState[kind].action = displayAction
  batchState[kind].done = 0
  batchState[kind].total = targets.length
  try {
    const { done, failed } = await runPool(
      targets,
      {
        concurrency: kind === 'rule' ? 4 : 3,
        shouldStop: () => disposed || epoch !== batchEpoch || !snap.value.kernel_running,
        onProgress: (completed) => {
          if (disposed || epoch !== batchEpoch) return
          batchState[kind].done = completed
        },
      },
      (item) => act(item.row, item.action, true, epoch),
    )
    if (disposed || epoch !== batchEpoch) return
    if (snap.value.kernel_running) {
      await load(true)
      if (anyHealthcheck && !disposed && epoch === batchEpoch) void store.refresh()
    }
    const total = targets.length
    if (!quietSummary && !disposed && epoch === batchEpoch && total) {
      if (allHealthcheck) {
        store.toast(
          failed
            ? tr('健康检查完成：{0}/{1}，{2} 个失败', { 0: done, 1: total, 2: failed })
            : tr('已完成 {0}/{1} 个代理集健康检查', { 0: done, 1: total }),
          failed ? 'error' : 'success',
        )
      } else {
        store.toast(
          failed
            ? tr('更新完成：{0}/{1}，{2} 个失败', { 0: done, 1: total, 2: failed })
            : tr('已更新 {0}/{1} 个{2}', { 0: done, 1: total, 2: kind === 'proxy' ? tr('代理集') : tr('规则集') }),
          failed ? 'error' : 'success',
        )
      }
    }
  } finally {
    if (epoch === batchEpoch) {
      batchState[kind].running = false
      batchState[kind].action = null
    }
  }
}

async function retryFailed(rows: ProviderRow[], kind: 'proxy' | 'rule') {
  const firstFailed = failedRows(rows)[0]
  if (!firstFailed) return
  await runBatch(rows, kind, stateOf(firstFailed)?.action ?? 'update', true)
}

async function retry(row: ProviderRow) {
  const state = stateOf(row)
  if (!state || state.state !== 'error') return
  await single(row, state.action)
}

// ── GEO file state, mode, source preset and per-database URLs ──
const geoFiles = shallowRef<GeoFile[]>([])
const GEO_INTERVALS = [
  { id: '24', get label() { return tr('每天') } },
  { id: '72', get label() { return tr('每 3 天') } },
  { id: '168', get label() { return tr('每周') } },
] as const
const GEO_SOURCES: { id: GeoSource; label: string }[] = [
  { id: '', get label() { return tr('默认') } },
  { id: 'github', label: 'GitHub' },
  { id: 'jsdelivr', label: 'jsDelivr' },
  { id: 'testingcf', label: 'CF' },
]
const GEODATA_MODES = [
  { id: '', get label() { return tr('默认') } },
  { id: 'db', label: 'MMDB' },
  { id: 'dat', label: 'DAT' },
] as const
/** mihomo defaults to the low-memory loader; 标准 reads each file whole. */
const GEODATA_LOADERS = [
  { id: '', get label() { return tr('默认') } },
  { id: 'memconservative', get label() { return tr('低内存') } },
  { id: 'standard', get label() { return tr('标准') } },
] as const
const GEO_URL_FIELDS: { key: keyof GeoUrls; label: string }[] = [
  { key: 'geoip', label: 'GeoIP' },
  { key: 'mmdb', label: 'MMDB' },
  { key: 'geosite', label: 'GeoSite' },
  { key: 'asn', label: 'ASN' },
]
const geoOpen = ref(false)
const geoSheet = ref<HTMLElement | null>(null)

function revealGeoRow() {
  const row = document.activeElement?.closest('.geo-url-row')
  if (row && geoSheet.value?.contains(row)) row.scrollIntoView?.({ block: 'nearest' })
}

watch(geoSheet, (sheet, _, onCleanup) => {
  const body = sheet?.closest('.modal-body')
  if (!body || typeof ResizeObserver === 'undefined') return
  // Native IME insets can shrink the sheet after the browser focused the field.
  const observer = new ResizeObserver(revealGeoRow)
  observer.observe(body)
  sheet?.querySelectorAll('.geo-url-row').forEach((row) => observer.observe(row))
  onCleanup(() => observer.disconnect())
})
const geoSettings = computed(() => snap.value.settings)
const missingFiles = computed(() => geoFiles.value.filter((file) => !file.exists))
const geoNeedsAttention = computed(() =>
  missingFiles.value.length > 0 || geoError.value || activationFailed.value ||
  Object.values(geoStatus).some((status) => status.sync === 'failed'),
)
const geoLatest = computed(() =>
  geoFiles.value.reduce<number | null>((latest, file) => (file.exists && file.modified_ms && (!latest || file.modified_ms > latest) ? file.modified_ms : latest), null),
)
const geoSummary = computed(() => {
  if (!geoFiles.value.length) return tr('分流规则依赖的地域与域名数据')
  const missing = missingFiles.value
  if (missing.length) return tr('{0} 未下载', { 0: missing.map((file) => file.label).join('、') })
  const parts = [tr('全部就绪')]
  if (geoLatest.value) parts.push(tr('{0}更新', { 0: formatRelative(geoLatest.value, Date.now(), 'narrow') }))
  return parts.join(' · ')
})
const showGeoCard = computed(() => {
  if (!inScope('rule')) return false
  // When the kernel stops or loading fails, hidden filters must not hide GEO.
  if (!canFilter.value) return true
  if (providerFilter.value === 'proxy' || providerFilter.value === 'rule') return false
  if (providerFilter.value === 'failed' && !geoNeedsAttention.value && !geoBusy.value) return false
  if (!queryTokens.value.length) return true
  const haystack = ['geo', tr('GEO 数据库'), ...geoFiles.value.flatMap((file) => [file.label, file.file])].join(' ')
  return matchesTokens(haystack, queryTokens.value)
})
const geoInterval = computed(() => String(geoSettings.value.geo_update_interval ?? 24))
const geodataModeId = computed(() => {
  const mode = geoSettings.value.geodata_mode
  return mode == null ? '' : mode ? 'dat' : 'db'
})
const shownGeoFiles = computed(() => geoFiles.value.filter(
  (file): file is GeoFile & { key: GeoKey } => geoKeys.some((key) => key === file.key),
))
// File sizes live in settings. Surface individual files on a search or update.
const geoResults = computed(() => shownGeoFiles.value.filter((file) =>
  geoStatus[file.key] || (canFilter.value && queryTokens.value.length && matchesTokens([file.label, file.file].join(' '), queryTokens.value)),
))
const rustGeoLoader = computed(() => store.displayedKernel.value.id === 'rust')
const geodataLoaderId = computed(() => geoSettings.value.geodata_loader ?? '')
const geodataLoaderHint = computed(() => {
  if (rustGeoLoader.value) return tr('按规则加载所需的 GEO 数据')
  if (geodataLoaderId.value === 'standard') return tr('一次读入整个 GEO 文件，内存占用更高')
  if (geodataLoaderId.value === 'memconservative') return tr('按需读取 GEO 文件，适合手机与路由器')
  return tr('沿用配置；未设置时内核默认低内存模式')
})

const geoUrlsDraft = reactive<GeoUrls>({ ...geoSettings.value.geo_urls })
const geoExpanded = ref(false)
const geoSaving = ref(false)
const geoSaveError = ref(false)
const discardGeoOpen = ref(false)
const resetGeoConfirmOpen = ref(false)
const geoUrlsDirty = computed(() => geoKeys.some((key) => geoUrlsDraft[key] !== geoSettings.value.geo_urls[key]))
const geoErrors = computed(() => Object.fromEntries(geoKeys.map((key) => [key, geoUrlError(geoUrlsDraft[key])])))
const hasCustomGeoUrls = computed(() => geoKeys.some((key) => geoUrlsDraft[key]))
const geoLocked = computed(() => geoBusy.value || geoSaving.value || store.busy.settings)
const downloadBlocked = computed(() => geoLocked.value || geoUrlsDirty.value || geoSaveError.value)

watch(() => geoSettings.value.geo_urls, (urls, previous) => {
  if (!geoSaveError.value && geoKeys.every((key) => geoUrlsDraft[key] === previous[key])) {
    Object.assign(geoUrlsDraft, urls)
  }
})

function cancelGeoUrls() {
  Object.assign(geoUrlsDraft, geoSettings.value.geo_urls)
  geoSaveError.value = false
}

function beforeCloseGeo() {
  if (geoSaving.value) return false
  if (!geoUrlsDirty.value && !geoSaveError.value) return true
  discardGeoOpen.value = true
  return false
}

function discardGeoUrls() {
  cancelGeoUrls()
  discardGeoOpen.value = false
  geoOpen.value = false
}

async function commitGeoUrls() {
  if (geoLocked.value || Object.values(geoErrors.value).some(Boolean)) return
  if (!geoUrlsDirty.value && !geoSaveError.value) return
  geoSaving.value = true
  const urls = { ...geoUrlsDraft }
  try {
    const saved = await store.saveSettings({ geo_urls: urls }, { quiet: true })
    geoSaveError.value = !saved || geoKeys.some((key) => saved.settings.geo_urls[key] !== urls[key])
    if (!geoSaveError.value) store.toast(tr('GEO 下载地址已保存'), 'success')
  } catch {
    geoSaveError.value = true
  } finally {
    geoSaving.value = false
  }
}

function confirmResetGeoUrls() {
  resetGeoConfirmOpen.value = false
  Object.assign(geoUrlsDraft, defaultGeoUrls())
  void commitGeoUrls()
}

let geoLoadVersion = 0
async function loadGeo() {
  if (disposed) return
  const version = ++geoLoadVersion
  try {
    const files = await store.backend.geoFiles()
    if (!disposed && version === geoLoadVersion) geoFiles.value = files
  } catch {
    // Preserve the last known files on a transient read failure.
  }
}

function saveGeo(patch: Partial<KernelSettings>) {
  if (!geoLocked.value) void store.saveSettings(patch)
}

type GeoStatus = { origin: GeoOrigin; state: 'pending' | 'success' | 'failed'; error?: string; sync?: GeoUpdate['sync'] }
const geoStatus = reactive<Record<string, GeoStatus>>({})
const activationFailed = ref(false)
const failedGeoKeys = computed(() => geoKeys.filter((key) => geoStatus[key]?.state === 'failed'))
const geoError = computed(() => failedGeoKeys.value.length > 0 && !geoBusy.value)
const geoReport = computed(() => {
  const statuses = Object.values(geoStatus)
  if (!statuses.length) return ''
  const done = statuses.filter((row) => row.state === 'success').length
  const failed = failedGeoKeys.value.length
  if (geoBusy.value) return tr('更新中 · 已完成 {0}/{1}', { 0: done + failed, 1: statuses.length })
  if (statuses.some((row) => row.sync)) return tr('已下载 {0} 项 · 下载失败 {1} 项', { 0: done, 1: failed })
  return tr('成功 {0} 项 · 失败 {1} 项', { 0: done, 1: failed })
})
const retrySource = computed(() => failedGeoKeys.value.map((key) => {
  const origin = geoOrigin(geoSettings.value, key)
  return `${geoFiles.value.find((file) => file.key === key)?.label ?? key} · ${originLabel(origin)}`
}).join(' / '))

function geoStatusText(key: string) {
  const row = geoStatus[key]
  if (!row) return ''
  let status = row.state === 'pending' ? tr('更新中') : row.state === 'success' ? tr('更新成功') : geoFailure(row.error ?? '')
  if (row.sync === 'pending') status = tr('已下载，等待同步')
  if (row.sync === 'synced') status = tr('已同步')
  if (row.sync === 'reconnect') status = tr('已同步，重新连接后生效')
  if (row.sync === 'failed') status = tr('已下载，同步或重载失败')
  return `${status} · ${originLabel(row.origin)}`
}

const geoFocusKey = ref<GeoKey | null>(null)

function geoInitialFocus() {
  return geoFocusKey.value && geoExpanded.value ? document.getElementById(`geo-url-${geoFocusKey.value}`) : null
}

async function editFailedGeo() {
  geoOpen.value = true
  geoExpanded.value = true
  geoFocusKey.value = failedGeoKeys.value.find((key) => geoSettings.value.geo_urls[key]) ?? failedGeoKeys.value[0]
  await nextTick()
  const input = geoInitialFocus()
  input?.focus()
  input?.scrollIntoView?.({ block: 'center' })
}

async function upgradeGeo(keys: GeoKey[] = geoKeys, jsdelivrOnce = false) {
  if (downloadBlocked.value || !keys.length) return
  const version = ++geoLoadVersion
  geoBusy.value = true
  activationFailed.value = false
  for (const key of keys) {
    geoStatus[key] = { state: 'pending', origin: jsdelivrOnce ? 'jsdelivr' : geoOrigin(geoSettings.value, key) }
  }
  const update = ({ file, error, mirror, sync }: GeoUpdate) => {
    if (disposed || version !== geoLoadVersion || !geoBusy.value || !keys.includes(file.key as GeoKey)) return
    geoStatus[file.key] = {
      origin: mirror ?? geoStatus[file.key].origin,
      state: error ? 'failed' : 'success',
      error: error ?? undefined,
      sync,
    }
    geoFiles.value = geoFiles.value.map((old) => old.key === file.key ? file : old)
  }
  try {
    const batch = await store.backend.upgradeGeo(keys, jsdelivrOnce, update)
    if (disposed) return
    batch.results.forEach(update)
    geoFiles.value = batch.files
    activationFailed.value = batch.activation_failed
  } catch {
    // Native or IPC errors may contain a full URL. Keep completed results.
    await loadGeo()
  } finally {
    for (const key of keys) {
      if (geoStatus[key].state === 'pending') geoStatus[key].state = 'failed'
    }
    geoBusy.value = false
  }
}

// ── Unified top-bar "Update All" (proxy providers + rule providers + GEO) (R6) ──
const updatingAll = ref(false)
const updateAllDone = ref(false)
const updateAllRun = reactive({
  active: false,
  proxyTotal: 0,
  ruleTotal: 0,
  geoKeys: [] as GeoKey[],
  geoStarted: false,
})

const hasUpdatableProviders = computed(() =>
  snap.value.kernel_running && providers.value.some((row) => !isInline(row)),
)
const canUpdateAll = computed(() =>
  hasUpdatableProviders.value || (inScope('rule') && !downloadBlocked.value && shownGeoFiles.value.length > 0),
)
const updateAllBusy = computed(() =>
  updatingAll.value || batchState.proxy.running || batchState.rule.running || geoBusy.value,
)
const updateAllProgress = computed(() => {
  if (!updatingAll.value || !updateAllRun.active) return null
  const total = updateAllRun.proxyTotal + updateAllRun.ruleTotal + updateAllRun.geoKeys.length
  if (!total) return null
  const proxyDone = updateAllRun.proxyTotal
    ? (batchState.proxy.running ? batchState.proxy.done : updateAllRun.proxyTotal)
    : 0
  const ruleDone = updateAllRun.ruleTotal
    ? (batchState.rule.running ? batchState.rule.done : updateAllRun.ruleTotal)
    : 0
  const geoDone = updateAllRun.geoKeys.length
    ? (!updateAllRun.geoStarted
        ? 0
        : geoBusy.value
          ? updateAllRun.geoKeys.filter((k) => geoStatus[k] && geoStatus[k].state !== 'pending').length
          : updateAllRun.geoKeys.length)
    : 0
  return { done: Math.min(total, proxyDone + ruleDone + geoDone), total }
})
const allFailedCount = computed(() =>
  failedRows(proxySets.value).length +
  failedRows(ruleSets.value).length +
  failedGeoKeys.value.length,
)

async function updateAllResources() {
  if (updateAllBusy.value || !canUpdateAll.value) return
  const proxyTargets = snap.value.kernel_running ? proxySets.value.filter((row) => !isInline(row)) : []
  const ruleTargets = snap.value.kernel_running ? ruleSets.value.filter((row) => !isInline(row)) : []
  const geoTargets: GeoKey[] = inScope('rule') && !downloadBlocked.value && shownGeoFiles.value.length > 0 ? [...geoKeys] : []
  if (!proxyTargets.length && !ruleTargets.length && !geoTargets.length) return

  updatingAll.value = true
  updateAllDone.value = false
  updateAllRun.proxyTotal = proxyTargets.length
  updateAllRun.ruleTotal = ruleTargets.length
  updateAllRun.geoKeys = geoTargets
  updateAllRun.geoStarted = false
  updateAllRun.active = true
  const epoch = batchEpoch
  try {
    // Run proxy & rule provider updates first; GEO activation reloads kernel config
    // (PUT /configs), which aborts in-flight provider routes ("provider route stopped").
    const providerTasks: Promise<unknown>[] = []
    if (proxyTargets.length) {
      providerTasks.push(runBatch(proxySets.value, 'proxy', 'update', false, true))
    }
    if (ruleTargets.length) {
      providerTasks.push(runBatch(ruleSets.value, 'rule', 'update', false, true))
    }
    if (providerTasks.length) {
      await Promise.allSettled(providerTasks)
    }
    if (disposed || epoch !== batchEpoch) return
    if (geoTargets.length) {
      updateAllRun.geoStarted = true
      await Promise.allSettled([upgradeGeo(geoTargets)])
    }
    if (disposed || epoch !== batchEpoch) return
    updateAllDone.value = true
    const failed = allFailedCount.value
    if (failed > 0) {
      store.toast(tr('全部更新完成，有 {0} 项失败，可点击重试', { 0: failed }), 'error')
    } else {
      store.toast(
        !props.scope ? tr('已更新全部代理集、规则集与 GEO 数据库') : props.scope === 'proxy' ? tr('已更新全部代理集') : tr('已更新全部规则集与 GEO 数据库'),
        'success',
      )
    }
  } finally {
    if (!disposed) {
      updatingAll.value = false
      updateAllRun.active = false
      updateAllRun.geoStarted = false
    }
  }
}

// ── Top-bar menus ──
const addOpen = ref(false)
const addAnchor = ref<HTMLElement | null>(null)
const addItems = computed<MenuItem[]>(() => [
  ...(inScope('rule') ? [{ id: 'rule', label: tr('添加规则集'), icon: 'route', testId: 'add-visual-rule-provider' }] : []),
  ...(inScope('proxy') ? [{ id: 'proxy', label: tr('添加代理集'), icon: 'globe', testId: 'add-visual-proxy-provider' }] : []),
  ...(inScope('rule') ? [{ id: 'packs', label: tr('精选规则包'), icon: 'layers', testId: 'open-curated-packs' }] : []),
])
function onAdd(item: MenuItem) {
  addOpen.value = false
  if (item.id === 'rule') openAddRuleProvider()
  else if (item.id === 'proxy') openAddProxyProvider()
  else void openCuratedPacks()
}

const busyReason = (kind: 'proxy' | 'rule') => (batchState[kind].action === 'healthcheck' ? tr('检查中') : tr('更新中'))
const moreItems = computed<MenuItem[]>(() => {
  const items: MenuItem[] = []
  const running = snap.value.kernel_running
  if (running && (!error.value || providers.value.length)) {
    items.push({ id: 'refresh', label: tr('重新读取列表'), icon: 'refresh', disabled: loading.value, reason: tr('刷新中'), testId: 'refresh-providers' })
  }
  if (running && proxySets.value.length) {
    items.push({ id: 'healthcheck', label: tr('检查全部代理集'), icon: 'zap', disabled: sectionBusy('proxy'), reason: busyReason('proxy'), testId: 'healthcheck-all-proxy' })
  }
  const updates: MenuItem[] = []
  if (running && proxySets.value.some((row) => !isInline(row))) {
    updates.push({ id: 'update-proxy', label: tr('仅更新代理集'), icon: 'download', disabled: sectionBusy('proxy'), reason: busyReason('proxy'), testId: 'update-all-proxy' })
  }
  if (running && ruleSets.value.some((row) => !isInline(row))) {
    updates.push({ id: 'update-rule', label: tr('仅更新规则集'), icon: 'download', disabled: sectionBusy('rule'), reason: busyReason('rule'), testId: 'update-all-rule' })
  }
  if (inScope('rule') && shownGeoFiles.value.length) {
    updates.push({ id: 'update-geo', label: tr('仅更新 GEO 数据库'), icon: 'download', disabled: downloadBlocked.value, reason: tr('更新中'), testId: 'update-all-geo' })
  }
  if (updates[0]) updates[0].divider = true
  return [...items, ...updates]
})
function onMore(item: MenuItem) {
  if (item.id === 'refresh') void load()
  else if (item.id === 'healthcheck') void runBatch(proxySets.value, 'proxy', 'healthcheck')
  else if (item.id === 'update-proxy') void runBatch(proxySets.value, 'proxy', 'update')
  else if (item.id === 'update-rule') void runBatch(ruleSets.value, 'rule', 'update')
  else if (item.id === 'update-geo') void upgradeGeo()
}

async function retryAllFailed() {
  if (updateAllBusy.value || allFailedCount.value === 0) return
  const proxyTargets = snap.value.kernel_running ? failedRows(proxySets.value) : []
  const ruleTargets = snap.value.kernel_running ? failedRows(ruleSets.value) : []
  const geoTargets: GeoKey[] = !downloadBlocked.value ? [...failedGeoKeys.value] : []
  if (!proxyTargets.length && !ruleTargets.length && !geoTargets.length) return

  updatingAll.value = true
  updateAllRun.proxyTotal = proxyTargets.length
  updateAllRun.ruleTotal = ruleTargets.length
  updateAllRun.geoKeys = geoTargets
  updateAllRun.geoStarted = false
  updateAllRun.active = true
  const epoch = batchEpoch
  try {
    const providerTasks: Promise<unknown>[] = []
    if (proxyTargets.length) {
      providerTasks.push(runBatch(proxySets.value, 'proxy', 'update', true, true))
    }
    if (ruleTargets.length) {
      providerTasks.push(runBatch(ruleSets.value, 'rule', 'update', true, true))
    }
    if (providerTasks.length) {
      await Promise.allSettled(providerTasks)
    }
    if (disposed || epoch !== batchEpoch) return
    if (geoTargets.length) {
      updateAllRun.geoStarted = true
      await Promise.allSettled([upgradeGeo(geoTargets)])
    }
    if (disposed || epoch !== batchEpoch) return
    const failed = allFailedCount.value
    if (failed === 0) {
      updateAllDone.value = false
      store.toast(tr('全部失败项已重试成功'), 'success')
    } else {
      store.toast(tr('重试完成，仍有 {0} 项失败', { 0: failed }), 'error')
    }
  } finally {
    if (!disposed) {
      updatingAll.value = false
      updateAllRun.active = false
      updateAllRun.geoStarted = false
    }
  }
}

// ── Visual rule-providers / proxy-providers & curated packs (R9) ──
const MANUAL_POLICY = '__manual__'

const RULE_BEHAVIOR_OPTIONS = computed((): readonly { id: VisualRuleProviderBehavior; label: string }[] => [
  { id: 'domain', label: 'domain' },
  { id: 'ipcidr', label: 'ipcidr' },
  { id: 'classical', label: 'classical' },
])
const RULE_FORMAT_OPTIONS = computed((): readonly { id: VisualRuleProviderFormat; label: string }[] => [
  { id: 'mrs', label: 'MRS' },
  { id: 'yaml', label: 'YAML' },
  { id: 'text', label: 'TEXT' },
])

const manualGroupOptions = computed(() =>
  store.nodeCatalog.value.filter((g) => !g.hidden && g.name !== 'GLOBAL'),
)
const primaryManualGroup = computed(
  () =>
    manualGroupOptions.value.find((g) => g.kind === 'manual' && g.name !== LANDING_GROUP_NAME)?.name ??
    manualGroupOptions.value[0]?.name ??
    null,
)

function buildVisualPolicyOptions(currentValue?: string, includeManual = false): SelectOption[] {
  const seen = new Set<string>()
  const options: SelectOption[] = [
    { value: 'DIRECT', label: 'DIRECT', hint: tr('直连'), icon: 'zap' },
    { value: 'REJECT', label: 'REJECT', hint: tr('拦截'), icon: 'shield' },
    { value: 'REJECT-DROP', label: 'REJECT-DROP', hint: tr('静默丢弃'), icon: 'shield' },
    { value: 'PASS', label: 'PASS', hint: tr('跳过匹配'), icon: 'arrow-right' },
  ]
  for (const opt of options) seen.add(String(opt.value))
  for (const group of manualGroupOptions.value) {
    if (seen.has(group.name)) continue
    seen.add(group.name)
    options.push({
      value: group.name,
      label: group.name,
      hint: tr('代理组'),
      groupIcon: group.icon,
      groupType: group.group_type || 'select',
    })
  }
  if (!manualGroupOptions.value.length && !seen.has('PROXY')) {
    seen.add('PROXY')
    options.push({ value: 'PROXY', label: 'PROXY', hint: tr('默认代理组'), icon: 'globe' })
  }
  const current = currentValue?.trim()
  if (current && !seen.has(current)) {
    options.push({ value: current, label: current, hint: tr('自定义'), icon: 'edit' })
  }
  if (includeManual) {
    options.push({ value: MANUAL_POLICY, label: tr('手动输入策略名…'), icon: 'edit' })
  }
  return options
}

function isValidHttpUrl(raw: string): boolean {
  const trimmed = raw.trim()
  if (!trimmed || /\s/.test(trimmed)) return false
  try {
    const parsed = new URL(trimmed)
    return (parsed.protocol === 'http:' || parsed.protocol === 'https:') && Boolean(parsed.hostname)
  } catch {
    return false
  }
}

// Curated Rule Packs modal state
const curatedPacksOpen = ref(false)
const curatedPacks = shallowRef<CuratedRulePack[]>([])
const curatedPacksLoading = ref(false)
const curatedPacksError = ref<string | null>(null)
const curatedPackPolicies = reactive<Record<string, string>>({})
const curatedPackBusy = reactive<Record<string, boolean>>({})

function packInstalledProviders(packId: string): VisualRuleProvider[] {
  return visualRuleProviders.value.filter((item) => item.pack_id === packId)
}
function isPackInstalled(packId: string): boolean {
  return packInstalledProviders(packId).length > 0
}
function packInstalledPolicy(packId: string): string | null {
  return packInstalledProviders(packId)[0]?.policy ?? null
}
function resolvePackInitialPolicy(pack: CuratedRulePack): string {
  const existing = packInstalledPolicy(pack.id)
  if (existing) return existing
  if (pack.default_policy === 'PROXY' && primaryManualGroup.value) return primaryManualGroup.value
  return pack.default_policy || primaryManualGroup.value || 'DIRECT'
}

async function openCuratedPacks() {
  curatedPacksOpen.value = true
  curatedPacksError.value = null
  if (curatedPacks.value.length) {
    for (const pack of curatedPacks.value) {
      curatedPackPolicies[pack.id] = resolvePackInitialPolicy(pack)
    }
    return
  }
  curatedPacksLoading.value = true
  try {
    const list = await store.curatedRulePacks()
    if (disposed) return
    curatedPacks.value = list
    for (const pack of list) {
      curatedPackPolicies[pack.id] = resolvePackInitialPolicy(pack)
    }
  } catch (err) {
    if (disposed) return
    curatedPacksError.value = err instanceof Error ? err.message : String(err)
  } finally {
    if (!disposed) curatedPacksLoading.value = false
  }
}

async function applyCuratedPack(pack: CuratedRulePack, enabled: boolean) {
  if (curatedPackBusy[pack.id]) return
  curatedPackBusy[pack.id] = true
  const policy = (curatedPackPolicies[pack.id] || resolvePackInitialPolicy(pack)).trim() || 'DIRECT'
  try {
    const saved = await store.applyCuratedRulePack(pack.id, policy, enabled)
    if (disposed) return
    if (saved && snap.value.kernel_running) {
      void load(true)
    }
  } finally {
    delete curatedPackBusy[pack.id]
  }
}

// Visual Rule Provider modal state
const ruleProviderModalOpen = ref(false)
const ruleProviderSaving = ref(false)
const editingRuleProviderId = ref<string | null>(null)
const ruleProviderFormError = ref<string | null>(null)
const ruleProviderPolicyManual = ref(false)
const ruleProviderMoreOpen = ref(false)
const ruleProviderDraft = reactive({
  name: '',
  url: '',
  behavior: 'domain' as VisualRuleProviderBehavior,
  format: 'mrs' as VisualRuleProviderFormat,
  interval: 86400,
  policy: 'DIRECT',
  no_resolve: false,
  note: '',
  enabled: true,
  pack_id: null as string | null,
})
const ruleProviderPolicyOptions = computed(() =>
  buildVisualPolicyOptions(ruleProviderDraft.policy, true),
)

watch(() => ruleProviderDraft.behavior, (next) => {
  if (next === 'classical' && ruleProviderDraft.format === 'mrs') {
    ruleProviderDraft.format = 'yaml'
  }
  if (next === 'domain') {
    ruleProviderDraft.no_resolve = false
  }
})

function openAddRuleProvider() {
  editingRuleProviderId.value = null
  ruleProviderFormError.value = null
  ruleProviderPolicyManual.value = false
  Object.assign(ruleProviderDraft, {
    name: '',
    url: '',
    behavior: 'domain' as VisualRuleProviderBehavior,
    format: 'mrs' as VisualRuleProviderFormat,
    interval: 86400,
    policy: primaryManualGroup.value ?? 'DIRECT',
    no_resolve: false,
    note: '',
    enabled: true,
    pack_id: null,
  })
  ruleProviderMoreOpen.value = false
  ruleProviderModalOpen.value = true
}

function openEditRuleProvider(item: VisualRuleProvider) {
  editingRuleProviderId.value = item.id
  ruleProviderFormError.value = null
  ruleProviderPolicyManual.value = false
  Object.assign(ruleProviderDraft, {
    name: item.name,
    url: item.url,
    behavior: item.behavior,
    format: item.format,
    interval: item.interval || 86400,
    policy: item.policy,
    no_resolve: item.no_resolve,
    note: item.note,
    enabled: item.enabled,
    pack_id: item.pack_id ?? null,
  })
  ruleProviderMoreOpen.value = ruleProviderDraft.interval !== 86400 || item.no_resolve || Boolean(item.note)
  ruleProviderModalOpen.value = true
}

function onRuleProviderPolicySelect(value: string | number) {
  const next = String(value)
  ruleProviderFormError.value = null
  if (next === MANUAL_POLICY) {
    ruleProviderPolicyManual.value = true
    return
  }
  ruleProviderPolicyManual.value = false
  ruleProviderDraft.policy = next
}

async function saveRuleProviderForm() {
  if (ruleProviderSaving.value) return
  ruleProviderFormError.value = null
  const name = ruleProviderDraft.name.trim()
  const url = ruleProviderDraft.url.trim()
  const policy = ruleProviderDraft.policy.trim()
  const interval = Math.max(60, Math.trunc(Number(ruleProviderDraft.interval) || 86400))

  if (!name || /[\r\n,]/.test(name)) {
    ruleProviderFormError.value = tr('请填写有效的规则集名称（不可为空或包含逗号）')
    return
  }
  const dup = visualRuleProviders.value.find(
    (item) => item.id !== editingRuleProviderId.value && item.name.toLowerCase() === name.toLowerCase(),
  )
  if (dup) {
    ruleProviderFormError.value = tr('规则集名称「{0}」已存在，请使用唯一名称', { 0: name })
    return
  }
  if (!isValidHttpUrl(url)) {
    ruleProviderFormError.value = tr('请填写合法的 http(s) 规则集 URL')
    return
  }
  if (ruleProviderDraft.behavior === 'classical' && ruleProviderDraft.format === 'mrs') {
    ruleProviderFormError.value = tr('MRS 格式仅支持 domain 或 ipcidr 行为，请改选 YAML 或 TEXT')
    return
  }
  if (!policy) {
    ruleProviderFormError.value = tr('请选择或填写目标路由策略')
    return
  }

  const state = visualProviders.value
  const entry: VisualRuleProvider = {
    id: editingRuleProviderId.value ?? '',
    enabled: ruleProviderDraft.enabled,
    name,
    url,
    behavior: ruleProviderDraft.behavior,
    format: ruleProviderDraft.format,
    interval,
    policy,
    no_resolve: ruleProviderDraft.behavior !== 'domain' && ruleProviderDraft.no_resolve,
    pack_id: ruleProviderDraft.pack_id,
    note: ruleProviderDraft.note.trim(),
  }
  const nextRules = editingRuleProviderId.value
    ? state.rule_providers.map((item) => (item.id === editingRuleProviderId.value ? entry : item))
    : [...state.rule_providers, entry]

  ruleProviderSaving.value = true
  try {
    const saved = await store.saveVisualProviders({
      ...state,
      rule_providers: nextRules,
    })
    if (disposed) return
    if (!saved) {
      ruleProviderFormError.value = tr(store.lastRunError.value || '保存规则集失败，请检查配置')
      return
    }
    ruleProviderModalOpen.value = false
    if (snap.value.kernel_running) void load(true)
  } finally {
    if (!disposed) ruleProviderSaving.value = false
  }
}

async function toggleVisualRuleProvider(item: VisualRuleProvider, enabled: boolean) {
  const state = visualProviders.value
  const saved = await store.saveVisualProviders({
    ...state,
    rule_providers: state.rule_providers.map((row) =>
      row.id === item.id ? { ...row, enabled } : row,
    ),
  })
  if (saved && snap.value.kernel_running) void load(true)
}

async function deleteVisualRuleProvider(item: VisualRuleProvider) {
  const state = visualProviders.value
  const saved = await store.saveVisualProviders({
    ...state,
    rule_providers: state.rule_providers.filter((row) => row.id !== item.id),
  })
  if (saved && snap.value.kernel_running) void load(true)
}

// Visual Proxy Provider modal state
const proxyProviderModalOpen = ref(false)
const proxyProviderSaving = ref(false)
const editingProxyProviderId = ref<string | null>(null)
const proxyProviderFormError = ref<string | null>(null)
const proxyProviderMoreOpen = ref(false)
const proxyProviderDraft = reactive({
  name: '',
  url: '',
  interval: 3600,
  health_check_enable: true,
  health_check_url: 'https://www.gstatic.com/generate_204',
  health_check_interval: 300,
  filter: '',
  exclude_filter: '',
  override_prefix: '',
  target_groups: [] as string[],
  note: '',
  enabled: true,
})

function openAddProxyProvider() {
  editingProxyProviderId.value = null
  proxyProviderFormError.value = null
  Object.assign(proxyProviderDraft, {
    name: '',
    url: '',
    interval: 3600,
    health_check_enable: true,
    health_check_url: 'https://www.gstatic.com/generate_204',
    health_check_interval: 300,
    filter: '',
    exclude_filter: '',
    override_prefix: '',
    target_groups: [],
    note: '',
    enabled: true,
  })
  proxyProviderMoreOpen.value = false
  proxyProviderModalOpen.value = true
}

function openEditProxyProvider(item: VisualProxyProvider) {
  editingProxyProviderId.value = item.id
  proxyProviderFormError.value = null
  Object.assign(proxyProviderDraft, {
    name: item.name,
    url: item.url,
    interval: item.interval || 3600,
    health_check_enable: item.health_check_enable,
    health_check_url: item.health_check_url || 'https://www.gstatic.com/generate_204',
    health_check_interval: item.health_check_interval || 300,
    filter: item.filter,
    exclude_filter: item.exclude_filter,
    override_prefix: item.override_prefix,
    target_groups: [...item.target_groups],
    note: item.note,
    enabled: item.enabled,
  })
  const draft = proxyProviderDraft
  proxyProviderMoreOpen.value = draft.interval !== 3600 || !draft.health_check_enable
    || draft.health_check_url !== 'https://www.gstatic.com/generate_204' || draft.health_check_interval !== 300
    || Boolean(draft.filter || draft.exclude_filter || draft.override_prefix || draft.note || draft.target_groups.length)
  proxyProviderModalOpen.value = true
}

function toggleProxyTargetGroup(groupName: string) {
  const exists = proxyProviderDraft.target_groups.includes(groupName)
  proxyProviderDraft.target_groups = exists
    ? proxyProviderDraft.target_groups.filter((g) => g !== groupName)
    : [...proxyProviderDraft.target_groups, groupName]
}

async function saveProxyProviderForm() {
  if (proxyProviderSaving.value) return
  proxyProviderFormError.value = null
  const name = proxyProviderDraft.name.trim()
  const url = proxyProviderDraft.url.trim()
  const hcUrl = proxyProviderDraft.health_check_url.trim()
  const interval = Math.max(60, Math.trunc(Number(proxyProviderDraft.interval) || 3600))
  const hcInterval = Math.max(30, Math.trunc(Number(proxyProviderDraft.health_check_interval) || 300))

  if (!name || /[\r\n,]/.test(name)) {
    proxyProviderFormError.value = tr('请填写有效的代理集名称（不可为空或包含逗号）')
    return
  }
  if (name.toLowerCase() === 'default') {
    proxyProviderFormError.value = tr('代理集名称不能使用保留名 default')
    return
  }
  const dup = visualProxyProviders.value.find(
    (item) => item.id !== editingProxyProviderId.value && item.name.toLowerCase() === name.toLowerCase(),
  )
  if (dup) {
    proxyProviderFormError.value = tr('代理集名称「{0}」已存在，请使用唯一名称', { 0: name })
    return
  }
  if (!isValidHttpUrl(url)) {
    proxyProviderFormError.value = tr('请填写合法的 http(s) 代理集 URL')
    return
  }
  if (proxyProviderDraft.health_check_enable && hcUrl && !isValidHttpUrl(hcUrl)) {
    proxyProviderFormError.value = tr('请填写合法的 http(s) 健康检查 URL')
    proxyProviderMoreOpen.value = true
    return
  }

  const state = visualProviders.value
  const entry: VisualProxyProvider = {
    id: editingProxyProviderId.value ?? '',
    enabled: proxyProviderDraft.enabled,
    name,
    url,
    interval,
    health_check_enable: proxyProviderDraft.health_check_enable,
    health_check_url: proxyProviderDraft.health_check_enable
      ? (hcUrl || 'https://www.gstatic.com/generate_204')
      : '',
    health_check_interval: hcInterval,
    filter: proxyProviderDraft.filter.trim(),
    exclude_filter: proxyProviderDraft.exclude_filter.trim(),
    override_prefix: proxyProviderDraft.override_prefix.trim(),
    target_groups: [...proxyProviderDraft.target_groups],
    note: proxyProviderDraft.note.trim(),
  }
  const nextProxies = editingProxyProviderId.value
    ? state.proxy_providers.map((item) => (item.id === editingProxyProviderId.value ? entry : item))
    : [...state.proxy_providers, entry]

  proxyProviderSaving.value = true
  try {
    const saved = await store.saveVisualProviders({
      ...state,
      proxy_providers: nextProxies,
    })
    if (disposed) return
    if (!saved) {
      proxyProviderFormError.value = tr(store.lastRunError.value || '保存代理集失败，请检查配置')
      return
    }
    proxyProviderModalOpen.value = false
    if (snap.value.kernel_running) void load(true)
  } finally {
    if (!disposed) proxyProviderSaving.value = false
  }
}

async function toggleVisualProxyProvider(item: VisualProxyProvider, enabled: boolean) {
  const state = visualProviders.value
  const saved = await store.saveVisualProviders({
    ...state,
    proxy_providers: state.proxy_providers.map((row) =>
      row.id === item.id ? { ...row, enabled } : row,
    ),
  })
  if (saved && snap.value.kernel_running) void load(true)
}

async function deleteVisualProxyProvider(item: VisualProxyProvider) {
  const state = visualProviders.value
  const saved = await store.saveVisualProviders({
    ...state,
    proxy_providers: state.proxy_providers.filter((row) => row.id !== item.id),
  })
  if (saved && snap.value.kernel_running) void load(true)
}

// ── Single-node delay test & node detail inside proxy provider detail (R6) ──
const inspectNodeName = ref<string | null>(null)
const testingDetailProxy = reactive<Record<string, boolean>>({})
const detailProxyDelays = reactive<Record<string, { delay_ms: number | null; alive: boolean | null }>>({})

function resolvedDetailProxyDelay(proxy: { name: string; delay_ms: number | null; alive: boolean | null }) {
  return detailProxyDelays[proxy.name] ?? { delay_ms: proxy.delay_ms, alive: proxy.alive }
}

async function testDetailProxy(nodeName: string) {
  if (!snap.value.kernel_running || testingDetailProxy[nodeName] || store.testing.value) return
  testingDetailProxy[nodeName] = true
  const openedRow = detail.value?.row ?? null
  try {
    const result = await store.testNode(nodeName)
    if (disposed) return
    let matched: { delay_ms: number | null; alive: boolean | null } | null = null
    if (result) {
      for (const group of result.node_catalog) {
        const found = group.nodes.find((n) => n.name === nodeName)
        if (found) {
          matched = {
            delay_ms: found.delay_ms,
            alive: found.failed ? false : found.delay_ms != null ? true : null,
          }
          break
        }
      }
    }
    if (matched) {
      detailProxyDelays[nodeName] = matched
    } else if (openedRow && detail.value?.row === openedRow) {
      try {
        const refreshed = await store.backend.providerDetail(openedRow.kind, openedRow.name)
        if (!disposed && detail.value?.row === openedRow) {
          const found = refreshed.proxies.find((p) => p.name === nodeName)
          if (found) {
            detailProxyDelays[nodeName] = { delay_ms: found.delay_ms, alive: found.alive }
          }
          detail.value = { row: openedRow, data: refreshed, error: null }
        }
      } catch {
        // Keep current detail modal state if refresh fails transiently.
      }
    }
  } finally {
    delete testingDetailProxy[nodeName]
  }
}

// ── Provider detail sheet ──
const detail = shallowRef<{ row: ProviderRow; data: ProviderDetail | null; error: string | null } | null>(null)
const detailQuery = ref('')
const detailSearchLabel = computed(() => detail.value?.row.kind === 'proxy' ? tr('搜索节点、协议或 UDP') : tr('搜索规则'))
const detailNeedle = computed(() => detailQuery.value.trim().toLowerCase())
const detailTokens = computed(() => splitQueryTokens(detailQuery.value))
const detailProxies = computed(() => {
  const rows = detail.value?.data?.proxies ?? []
  if (!detailTokens.value.length) return rows
  return rows.filter((row) =>
    matchesTokens(`${row.name} ${protocolSearchTerms(row.node_type).join(' ')} ${row.tags.join(' ')}`, detailTokens.value),
  )
})
const detailNameTail = computed(() => nodeNameTails(detail.value?.data?.proxies.map((proxy) => proxy.name) ?? []))
const proxyList = ref<HTMLElement | null>(null)
const { rows: proxyRows, before: proxyBefore, after: proxyAfter, enabled: windowProxies, onTab: tabProxy } = useWindowedRows(
  detailProxies, proxyList, { height: 60, parent: '.modal-body' },
)

/** Large rule-set details are virtualized so thousands of entries stay smooth without manual paging. */
const DETAIL_RULE_ROW = 36
const detailRulesScroller = ref<HTMLElement | null>(null)
/** The backend previews the first rows of a large set; searching it must ask for all of them. */
const detailPartial = computed(() => {
  const data = detail.value?.data
  return !!data && data.kind === 'rule' && data.total > data.rules.length
})
const detailSearch = shallowRef<{ query: string; data: ProviderDetail | null; error: string | null; pending: boolean } | null>(null)
let searchTimer: ReturnType<typeof setTimeout> | null = null
let searchVersion = 0
watch([detailNeedle, detailPartial], ([needle, partial]) => {
  if (searchTimer) clearTimeout(searchTimer)
  searchTimer = null
  const version = ++searchVersion
  if (!needle || !partial || !detail.value) {
    detailSearch.value = null
    return
  }
  const row = detail.value.row
  // Earlier matches stay visible until the new ones arrive.
  detailSearch.value = { query: needle, data: detailSearch.value?.data ?? null, error: null, pending: true }
  searchTimer = setTimeout(async () => {
    searchTimer = null
    try {
      const data = await store.backend.providerDetail(row.kind, row.name, needle)
      if (!disposed && version === searchVersion) detailSearch.value = { query: needle, data, error: null, pending: false }
    } catch (err) {
      if (!disposed && version === searchVersion) detailSearch.value = { query: needle, data: null, error: err instanceof Error ? err.message : String(err), pending: false }
    }
  }, 250)
})
/** Still waiting for the full-set search of the current text. */
const detailSearching = computed(() => !!detailSearch.value?.pending)
const detailRules = computed(() => {
  const needle = detailNeedle.value
  if (needle && detailPartial.value) return detailSearch.value?.data?.rules ?? []
  const rows = detail.value?.data?.rules ?? []
  return detailTokens.value.length ? rows.filter((rule) => matchesTokens(rule, detailTokens.value)) : rows
})
const detailRulesVirtual = useVirtualList(
  computed(() => detailRules.value.length),
  DETAIL_RULE_ROW,
  10,
  detailRulesScroller,
)
const visibleDetailRules = computed(() =>
  detailRules.value.slice(detailRulesVirtual.window.value.start, detailRulesVirtual.window.value.end),
)
watch(detailRulesScroller, (el) => detailRulesVirtual.measure(el))
watch(detailNeedle, () => {
  detailRulesVirtual.reset(detailRulesScroller.value)
})
/** Matches across the whole set, which can exceed the rows sent back. */
const detailRuleCount = computed(() =>
  detailNeedle.value && detailPartial.value ? detailSearch.value?.data?.total ?? 0 : detailRules.value.length,
)
const detailNotice = computed(() =>
  detailNeedle.value && detailPartial.value ? detailSearch.value?.error ?? detailSearch.value?.data?.notice ?? null : detail.value?.data?.notice ?? null,
)
/** MrsRule → MRS, YamlRule → YAML: the file format named the way configs write it. */
function ruleFormat(row: ProviderRow): string {
  return row.format.replace(/Rule$/, '').toUpperCase()
}

async function openDetail(row: ProviderRow, keepSearch = false) {
  const version = ++detailVersion
  if (!keepSearch) detailQuery.value = ''
  detailRulesVirtual.reset(detailRulesScroller.value)
  detail.value = { row, data: null, error: null }
  try {
    const data = await store.backend.providerDetail(row.kind, row.name)
    if (!disposed && version === detailVersion && detail.value?.row === row) {
      if (row.kind === 'proxy') {
        for (const proxy of data.proxies) {
          delete detailProxyDelays[proxy.name]
        }
      }
      detail.value = { row, data, error: null }
      void nextTick(() => detailRulesVirtual.measure(detailRulesScroller.value))
    }
  } catch (err) {
    if (!disposed && version === detailVersion && detail.value?.row === row) detail.value = { row, data: null, error: err instanceof Error ? err.message : String(err) }
  }
}

/** First token of a classical rule ("DOMAIN-SUFFIX,x") is its type; plain domain/IP lists have none. */
function ruleParts(rule: string): { type: string; rest: string } {
  const comma = rule.indexOf(',')
  const head = comma > 0 ? rule.slice(0, comma) : ''
  return /^[A-Z][A-Z0-9-]+$/.test(head) ? { type: head, rest: rule.slice(comma + 1) } : { type: '', rest: rule }
}

function consumeFocusProvider() {
  const req = store.focusProvider.value
  if (!req || !inScope(req.kind) || !providers.value.length) return
  const lower = req.name.toLowerCase()
  const target =
    providers.value.find((row) => row.kind === req.kind && row.name === req.name) ??
    providers.value.find((row) => row.kind === req.kind && row.name.toLowerCase() === lower) ??
    providers.value.find((row) => row.name.toLowerCase() === lower)
  store.focusProvider.value = null
  if (!target) {
    store.toast(tr('未找到资源「{0}」', { 0: req.name }), 'info')
    return
  }
  if (collapsed[target.kind]) collapsed[target.kind] = false
  if (providerFilter.value !== 'all' && !matchesFilter(target)) providerFilter.value = 'all'
  if (query.value && !matchesQuery(target)) query.value = ''
  void openDetail(target)
}

watch(() => store.focusProvider.value, () => consumeFocusProvider())

const successText = (row: ProviderRow) => (stateOf(row)?.action === 'healthcheck' ? tr('检查通过') : tr('已更新'))

// A stopped kernel drops the rows instead of showing the previous session (R31),
// while hot-reloads that keep kernel_running=true preserve the existing provider list.
watch(
  [() => snap.value.kernel_running, () => snap.value.active_id, () => snap.value.packet_controller_ready],
  ([running, activeId, ready], [prevRunning, prevActiveId, prevReady]) => {
    if (running && prevRunning && activeId === prevActiveId && ready === prevReady) return
    loadVersion++
    detailVersion++
    batchEpoch++
    batchState.proxy = { running: false, action: null, done: 0, total: 0 }
    batchState.rule = { running: false, action: null, done: 0, total: 0 }
    detail.value = null
    providers.value = []
    resetFilters()
    for (const key of Object.keys(progress)) delete progress[key]
    for (const key of Object.keys(detailProxyDelays)) delete detailProxyDelays[key]
    updateAllDone.value = false
    if (running) {
      void load()
      return
    }
    providers.value = []
    error.value = null
    loading.value = false
  },
)

onBeforeUnmount(() => {
  if (searchTimer) clearTimeout(searchTimer)
  disposed = true
  loadVersion++
  detailVersion++
  batchEpoch++
  if (store.focusProvider.value && inScope(store.focusProvider.value.kind)) store.focusProvider.value = null
})

onMounted(() => {
  void load()
  void loadGeo()
})
</script>

<template>
  <div class="page resources">
    <PageToolbar
      v-model="query"
      class="res-toolbar"
      data-testid="provider-toolbar"
      :hide-search="!canFilter"
      :placeholder="!scope ? tr('搜索资源') : scope === 'proxy' ? tr('搜索代理集') : tr('搜索规则集')"
      :search-label="tr('搜索代理集、规则集或 GEO 数据库')"
      :count="isFiltered ? visibleCount + '/' + totalResourceCount : undefined"
      search-test-id="provider-search"
      menu-in-back-bar
      :menu-items="moreItems"
      @select="onMore"
    >
      <template #heading>
        <LargeTitleHeader v-if="!scope" :title="tr('资源')" />
        <Segmented
          v-if="canFilter && PROVIDER_FILTER_OPTIONS.length > 1 && (!compact || filtersOpen)"
          id="resource-filter"
          v-model="providerFilter"
          class="res-filter"
          :class="{ 'has-issues': failedTotal > 0 }"
          :options="PROVIDER_FILTER_OPTIONS"
          size="sm"
          :block="compact"
          :label="tr('资源筛选')"
          data-testid="provider-filter"
        />
      </template>
      <template #headerActions>
        <button
          v-if="canUpdateAll || updateAllBusy"
          type="button"
          class="btn ghost sm res-bar-btn"
          :disabled="updateAllBusy || !canUpdateAll"
          :aria-busy="updatingAll || undefined"
          :aria-label="compact && !updatingAll ? tr('全部更新') : undefined"
          data-testid="update-all-resources"
          @click="updateAllResources"
        >
          <span v-if="updatingAll" class="spinner sm" aria-hidden="true" />
          <Icon v-else name="download" :size="compact ? 18 : 15" />
          <template v-if="updatingAll">{{ updateAllProgress
            ? compact ? `${updateAllProgress.done}/${updateAllProgress.total}` : tr('更新中 {0}/{1}', { 0: updateAllProgress.done, 1: updateAllProgress.total })
            : tr('更新中') }}</template>
          <template v-else-if="!compact">{{ tr('全部更新') }}</template>
        </button>
        <div ref="addAnchor" class="menu-anchor">
          <button
            type="button"
            class="btn ghost sm res-bar-btn"
            aria-haspopup="menu"
            :aria-expanded="addOpen"
            :aria-label="compact ? tr('添加') : undefined"
            data-testid="add-resource"
            @click="addOpen = !addOpen"
          >
            <Icon name="plus" :size="compact ? 18 : 15" />
            <template v-if="!compact">{{ tr('添加') }}</template>
          </button>
          <Menu :open="addOpen" :items="addItems" :label="tr('添加')" :anchor="addAnchor" @select="onAdd" @close="addOpen = false" />
        </div>
      </template>
      <template v-if="compact && canFilter && PROVIDER_FILTER_OPTIONS.length > 1" #actions>
        <FilterToggle
          v-model:open="filtersOpen"
          controls="resource-filter"
          :active="PROVIDER_FILTER_OPTIONS.filter((option) => option.id !== 'all' && option.id === providerFilter).map((option) => option.label)"
          :issue="failedTotal ? tr('异常') : undefined"
          data-testid="toggle-resource-filters"
        />
      </template>
    </PageToolbar>

    <div
      v-if="updateAllDone && allFailedCount > 0"
      class="banner error small"
      role="alert"
      data-testid="update-all-report"
    >
      <Icon name="alert" :size="15" />
      <span class="grow">{{ tr('全部更新完成，有 {0} 项资源更新失败。', { 0: allFailedCount }) }}</span>
      <button
        type="button"
        class="btn ghost sm"
        :disabled="updateAllBusy"
        data-testid="retry-all-failed"
        @click="retryAllFailed"
      >
        {{ tr('重试全部失败项') }}
      </button>
    </div>

    <div
      v-if="visualProviderWarnings.length > 0"
      class="banner warn small"
      role="status"
      data-testid="visual-provider-warnings"
    >
      <Icon name="alert" :size="15" />
      <span class="grow">
        {{ tr('有 {0} 个自定义提供者配置存在告警，已安全跳过：{1}', {
          0: visualProviderWarnings.length,
          1: visualProviderWarnings.map((w) => `${w.provider_name} (${w.reason})`).join('；'),
        }) }}
      </span>
    </div>

    <Skeleton v-if="loading && !providers.length && snap.kernel_running" variant="card" :cards="2" />

    <EmptyState v-if="!snap.kernel_running" compact variant="unavailable" icon="database" :title="tr('内核未运行')" :description="tr('连接后可查看和更新代理集与规则集。')">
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
    <EmptyState v-else-if="loaded && error && !providers.length" variant="error" :title="tr('读取失败')" :description="error">
      <template #action>
        <button type="button" class="btn ghost sm" data-testid="retry-providers" @click="load()">{{ tr('重试') }}</button>
      </template>
    </EmptyState>
    <EmptyState v-else-if="loaded && !providers.length && !loading" compact variant="no-data" :title="!scope ? tr('这份配置没有使用外部资源') : scope === 'proxy' ? tr('这份配置没有使用代理集') : tr('这份配置没有使用规则集')" />

    <EmptyState
      v-if="noMatch"
      compact
      variant="no-match"
      :title="needle ? tr('没有名称匹配「{0}」的资源', { 0: query.trim() }) : providerFilter === 'failed' ? tr('当前没有异常的外部资源') : tr('当前筛选条件下没有外部资源')"
      data-testid="provider-no-match"
    >
      <template #action>
        <button type="button" class="btn ghost sm" data-testid="reset-provider-filters" @click="resetFilters">{{ tr('重置筛选') }}</button>
      </template>
    </EmptyState>

    <template v-for="section in sections" :key="section.kind">
      <section v-if="section.rows.length" class="card provider-card" :class="{ folded: !isOpen(section.kind) }" :data-section="section.kind">
        <header class="card-head provider-head">
          <button
            type="button"
            class="provider-fold"
            :aria-expanded="isOpen(section.kind)"
            :disabled="isFiltered"
            :data-testid="`fold-${section.kind}`"
            @click="toggleSection(section.kind)"
          >
            <Icon v-if="!isFiltered" name="chevron-right" :size="14" class="fold-chevron" />
            <h2>{{ section.title }}</h2>
            <span class="count-pill">{{ isFiltered ? `${section.rows.length}/${section.all.length}` : section.all.length }}</span>
            <span v-if="!isOpen(section.kind)" class="muted small provider-fold-summary">{{ sectionSummary(section.all) }}</span>
          </button>
          <div class="card-head-actions">
            <button
              v-if="!batchState[section.kind].running && failedRows(section.all).length > 0"
              type="button"
              class="btn ghost sm danger-text"
              :disabled="sectionBusy(section.kind)"
              :data-testid="`retry-failed-${section.kind}`"
              @click="retryFailed(section.all, section.kind)"
            >
              {{ tr('重试失败') }} ({{ failedRows(section.all).length }})
            </button>
            <span v-if="batchState[section.kind].running" class="muted small" role="status" :data-testid="`batch-progress-${section.kind}`">
              {{ tr(batchState[section.kind].action === 'healthcheck' ? '检查中 {0}/{1}' : '更新中 {0}/{1}', { 0: batchState[section.kind].done, 1: batchState[section.kind].total }) }}
            </span>
          </div>
        </header>
        <div v-if="isOpen(section.kind)" class="provider-list" :class="{ multi: section.rows.length >= 6 }">
          <div
            v-for="row in section.rows"
            :key="row.name"
            class="provider"
            :data-provider="row.name"
            :data-inline="isInline(row) ? 'true' : undefined"
            :data-busy="stateOf(row) && stateOf(row)?.state !== 'success' ? 'true' : undefined"
          >
            <div class="provider-main">
              <button
                type="button"
                class="provider-open"
                :aria-label="tr('查看 {0} 的{1}', { 0: row.name, 1: row.kind === 'proxy' ? tr('节点') : tr('规则') })"
                :data-testid="`open-provider-${row.name}`"
                @click="openDetail(row)"
              />
              <GroupMark class="provider-mark" :name="row.name" :type="row.kind === 'proxy' ? 'relay' : ''" :size="34" />
              <div class="provider-title">
                <strong :title="row.name">
                  <HighlightText :text="row.name" :query="query" />
                </strong>
                <p class="muted small provider-meta">
                  <span>{{ row.kind === 'proxy' ? tr('{0} 个节点', { 0: row.count }) : tr('{0} 条规则', { 0: row.count.toLocaleString() }) }}</span>
                  <span v-if="row.behavior && (needle || !compact)"><HighlightText :text="row.behavior" :query="query" /></span>
                  <span v-if="row.format && (needle || !compact)"><HighlightText :text="ruleFormat(row)" :query="query" /></span>
                  <span
                    v-if="isPending(row)"
                    class="provider-state-inline pending"
                    role="status"
                    data-provider-state="pending"
                  >
                    {{ stateOf(row)?.action === 'healthcheck' ? tr('检查中') : tr('更新中') }}
                  </span>
                  <span
                    v-else-if="stateOf(row)?.state === 'success'"
                    class="provider-state-inline success"
                    data-provider-state="success"
                  >
                    <Icon name="check" :size="12" />{{ successText(row) }}
                  </span>
                  <span v-else-if="isInline(row)" data-provider-inline>{{ tr('内联 · 无需更新') }}</span>
                  <span v-else>{{ tr('{0}更新', { 0: formatRelative(updatedMs(row), Date.now(), compact ? 'narrow' : 'long') }) }}</span>
                </p>
              </div>
              <SubscriptionUsage v-if="row.total || row.expire" class="compact-usage" :profile="row" />
              <p v-if="stateOf(row)?.state === 'error'" class="provider-note field-error small" role="alert" data-provider-state="error">
                <span>{{ stateOf(row)?.action === 'healthcheck' ? tr('健康检查失败') : tr('更新失败') }}：{{ stateOf(row)?.reason }}</span>
                <button type="button" class="btn ghost sm" :disabled="rowBusy(row)" data-testid="retry-provider" @click="retry(row)">{{ tr('重试') }}</button>
              </p>
            </div>
            <!-- On phones the details sheet carries both actions. -->
            <div v-if="!compact && (row.kind === 'proxy' || !isInline(row))" class="provider-actions">
              <button
                v-if="row.kind === 'proxy'"
                type="button"
                class="icon-btn"
                :aria-label="tr('{0} 健康检查', { 0: row.name })"
                :title="tr('{0} 健康检查', { 0: row.name })"
                :disabled="rowBusy(row)"
                @click="single(row, 'healthcheck')"
              >
                <span v-if="stateOf(row)?.state === 'pending' && stateOf(row)?.action === 'healthcheck'" class="spinner sm" />
                <Icon v-else name="zap" />
              </button>
              <button
                v-if="!isInline(row)"
                type="button"
                class="icon-btn"
                :aria-label="tr('更新 {0}', { 0: row.name })"
                :title="tr('更新 {0}', { 0: row.name })"
                :disabled="rowBusy(row)"
                @click="single(row, 'update')"
              >
                <span v-if="stateOf(row)?.state === 'pending' && stateOf(row)?.action === 'update'" class="spinner sm" />
                <Icon v-else name="refresh" />
              </button>
            </div>
          </div>
        </div>
      </section>
    </template>

    <section v-if="showVisualProvidersCard" class="card provider-card visual-providers-card" data-testid="visual-providers-card">
      <header class="card-head provider-head">
        <div class="provider-fold">
          <h2>{{ tr('自定义') }}</h2>
          <span class="count-pill">{{ isFiltered ? `${filteredVisualCount}/${visualProvidersTotal}` : visualProvidersTotal }}</span>
        </div>
      </header>
      <div class="vp-list">
        <div
          v-for="item in filteredVisualRuleProviders"
          :key="`vrp-${item.id}`"
          class="vp-row"
          :class="{ disabled: !item.enabled }"
          data-testid="visual-rule-provider-row"
        >
          <div class="vp-main grow min0">
            <div class="vp-title-line">
              <strong class="ellipsis" :title="item.name">{{ item.name }}</strong>
              <span class="vp-kind small muted">{{ item.pack_id ? tr('精选规则包') : tr('规则集') }}</span>
              <span class="vp-policy mono small">{{ item.policy }}</span>
            </div>
            <p class="muted small vp-meta ellipsis" :title="item.url">
              <span>{{ item.behavior }} · {{ item.format.toUpperCase() }}</span>
              <span>{{ tr('每 {0} 秒', { 0: item.interval }) }}</span>
              <span v-if="item.no_resolve">no-resolve</span>
            </p>
          </div>
          <div class="vp-actions">
            <Toggle
              :model-value="item.enabled"
              :label="tr('启用规则集 {0}', { 0: item.name })"
              data-testid="toggle-visual-rule-provider"
              @update:model-value="(on) => toggleVisualRuleProvider(item, on)"
            />
            <button
              type="button"
              class="icon-btn sm vp-hover"
              :title="tr('编辑规则集')"
              :aria-label="tr('编辑规则集 {0}', { 0: item.name })"
              data-testid="edit-visual-rule-provider"
              @click="openEditRuleProvider(item)"
            >
              <Icon name="edit" :size="14" />
            </button>
            <button
              type="button"
              class="icon-btn sm danger-text vp-hover"
              :title="tr('删除规则集')"
              :aria-label="tr('删除规则集 {0}', { 0: item.name })"
              data-testid="delete-visual-rule-provider"
              @click="deleteVisualRuleProvider(item)"
            >
              <Icon name="trash" :size="14" />
            </button>
          </div>
        </div>
        <div
          v-for="item in filteredVisualProxyProviders"
          :key="`vpp-${item.id}`"
          class="vp-row"
          :class="{ disabled: !item.enabled }"
          data-testid="visual-proxy-provider-row"
        >
          <div class="vp-main grow min0">
            <div class="vp-title-line">
              <strong class="ellipsis" :title="item.name">{{ item.name }}</strong>
              <span class="vp-kind small muted">{{ tr('代理集') }}</span>
            </div>
            <p class="muted small vp-meta ellipsis" :title="item.url">
              <span>{{ tr('每 {0} 秒', { 0: item.interval }) }}</span>
              <span v-if="item.filter">{{ tr('筛选：{0}', { 0: item.filter }) }}</span>
              <span v-if="item.health_check_enable">{{ tr('健康检查') }}</span>
            </p>
          </div>
          <div class="vp-actions">
            <Toggle
              :model-value="item.enabled"
              :label="tr('启用代理集 {0}', { 0: item.name })"
              data-testid="toggle-visual-proxy-provider"
              @update:model-value="(on) => toggleVisualProxyProvider(item, on)"
            />
            <button
              type="button"
              class="icon-btn sm vp-hover"
              :title="tr('编辑代理集')"
              :aria-label="tr('编辑代理集 {0}', { 0: item.name })"
              data-testid="edit-visual-proxy-provider"
              @click="openEditProxyProvider(item)"
            >
              <Icon name="edit" :size="14" />
            </button>
            <button
              type="button"
              class="icon-btn sm danger-text vp-hover"
              :title="tr('删除代理集')"
              :aria-label="tr('删除代理集 {0}', { 0: item.name })"
              data-testid="delete-visual-proxy-provider"
              @click="deleteVisualProxyProvider(item)"
            >
              <Icon name="trash" :size="14" />
            </button>
          </div>
        </div>
      </div>
    </section>

    <section v-if="showGeoCard" class="card geo-card" data-testid="geo-card">
      <div class="geo-strip">
        <span class="icon-tile tone-good" aria-hidden="true"><Icon name="globe" :size="17" /></span>
        <div class="grow min0">
          <h2>{{ tr('GEO 数据库') }}</h2>
          <p class="muted small" :class="{ 'geo-missing': missingFiles.length }" data-testid="geo-summary">{{ geoSummary }}</p>
        </div>
        <button
          type="button"
          class="icon-btn"
          :title="tr('GEO 设置')"
          :aria-label="tr('GEO 设置')"
          data-testid="open-geo-settings"
          @click="geoFocusKey = null; geoExpanded = hasCustomGeoUrls; geoOpen = true"
        >
          <Icon name="sliders" :size="16" />
        </button>
        <button
          v-if="missingFiles.length || geoBusy"
          type="button"
          class="btn ghost sm res-geo-action"
          :disabled="downloadBlocked"
          :aria-busy="geoBusy || undefined"
          :title="tr('下载并更新全部 GEO 数据库')"
          :aria-label="geoBusy ? tr('更新中') : tr('下载并更新全部 GEO 数据库')"
          data-testid="upgrade-geo"
          @click="upgradeGeo()"
        >
          <span v-if="geoBusy" class="spinner sm" aria-hidden="true" />
          <Icon v-else name="download" :size="14" />
          <span>{{ geoBusy ? tr('更新中') : tr('更新') }}</span>
        </button>
      </div>
      <ul v-if="geoResults.length" class="geo-chips" data-testid="geo-files">
        <li v-for="file in geoResults" :key="file.key" :class="{ missing: !file.exists }" :title="file.file">
          <strong><HighlightText :text="file.label" :query="query" /></strong>
          <span v-if="geoStatus[file.key]" :class="{ 'is-failed': geoStatus[file.key].state === 'failed' || geoStatus[file.key].sync === 'failed' }">{{ geoStatusText(file.key) }}</span>
          <span v-else class="muted">{{ file.exists ? formatBytes(file.size) : tr('未下载') }}</span>
        </li>
      </ul>
      <GeoUpdateReport
        v-if="geoReport"
        prefix="geo"
        :report="geoReport"
        :activation-failed="activationFailed"
        :retry-source="geoError ? retrySource : ''"
        :disabled="downloadBlocked"
        @edit="editFailedGeo"
        @retry="upgradeGeo(failedGeoKeys, $event)"
      />
    </section>

    <Modal
      :open="geoOpen"
      :title="tr('GEO 数据库')"
      wide
      detent="medium"
      :before-close="beforeCloseGeo"
      :initial-focus="geoInitialFocus"
      @close="geoOpen = false"
    >
      <div ref="geoSheet" class="geo-sheet" data-testid="geo-settings">
        <GeoUpdateReport
          v-if="geoReport"
          prefix="geo-modal"
          :report="geoReport"
          :activation-failed="activationFailed"
          :retry-source="geoError ? retrySource : ''"
          :disabled="downloadBlocked"
          @edit="editFailedGeo"
          @retry="upgradeGeo(failedGeoKeys, $event)"
        />
        <SettingsSection :title="tr('本地文件')">
          <ul class="geo-file-list" data-testid="geo-file-list">
            <li v-for="file in shownGeoFiles" :key="file.key" :class="{ missing: !file.exists }">
              <div class="grow min0">
                <div class="geo-file-name">
                  <strong>{{ file.label }}</strong>
                  <span class="muted small mono">{{ file.file }}</span>
                </div>
                <p class="small" :class="{ 'is-failed': geoStatus[file.key]?.state === 'failed' || geoStatus[file.key]?.sync === 'failed' }">
                  {{ geoStatusText(file.key) || originLabel(geoOrigin(geoSettings, file.key)) }}
                </p>
              </div>
              <span class="muted small geo-file-meta">
                {{ file.exists ? `${formatBytes(file.size)} · ${formatRelative(file.modified_ms, Date.now(), compact ? 'narrow' : 'long')}` : tr('尚未下载') }}
              </span>
              <button
                type="button"
                class="icon-btn sm"
                :disabled="downloadBlocked"
                :title="tr('更新 {0} · {1}', { 0: file.label, 1: originLabel(geoOrigin(geoSettings, file.key)) })"
                :aria-label="tr('更新 {0} · {1}', { 0: file.label, 1: originLabel(geoOrigin(geoSettings, file.key)) })"
                :data-testid="`upgrade-geo-${file.key}`"
                @click="upgradeGeo([file.key])"
              >
                <span v-if="geoStatus[file.key]?.state === 'pending'" class="spinner xs" aria-hidden="true" />
                <Icon v-else name="download" :size="14" />
              </button>
            </li>
          </ul>
        </SettingsSection>

        <SettingsSection :title="tr('更新与加载')" class="geo-options">
          <SettingsRow :title="tr('自动更新')" :description="tr('内核运行时在后台定期同步')">
            <Toggle
              :disabled="geoLocked"
              :model-value="geoSettings.geo_auto_update === true"
              :label="tr('GEO 自动更新')"
              data-testid="geo-auto-update"
              @update:model-value="(on) => saveGeo({ geo_auto_update: on, geo_update_interval: on ? Number(geoInterval) : geoSettings.geo_update_interval })"
            />
          </SettingsRow>
          <SettingsRow v-if="geoSettings.geo_auto_update" :title="tr('更新频率')" :stacked="compact">
            <Segmented
              :disabled="geoLocked"
              :model-value="geoInterval"
              :options="GEO_INTERVALS"
              size="sm"
              :label="tr('更新频率')"
              @update:model-value="(id) => saveGeo({ geo_update_interval: Number(id) })"
            />
          </SettingsRow>
          <SettingsRow
            :title="tr('下载源')"
            :description="geoSettings.geo_source ? tr('下载慢或失败时可换用加速镜像') : tr('沿用配置中的 geox-url')"
            :stacked="compact"
          >
            <Segmented
              :disabled="geoLocked"
              :model-value="geoSettings.geo_source"
              :options="GEO_SOURCES"
              size="sm"
              :label="tr('下载源')"
              data-testid="geo-source"
              @update:model-value="(id) => saveGeo({ geo_source: id })"
            />
          </SettingsRow>
          <SettingsRow
            :title="tr('GeoIP 格式')"
            :description="geodataModeId === 'dat' ? tr('使用 GeoIP.dat') : geodataModeId === 'db' ? tr('使用 Country.mmdb') : tr('沿用配置中的 geodata-mode')"
            :stacked="compact"
          >
            <Segmented
              :disabled="geoLocked"
              :model-value="geodataModeId"
              :options="GEODATA_MODES"
              size="sm"
              :label="tr('GeoIP 格式')"
              data-testid="geodata-mode"
              @update:model-value="(id) => saveGeo({ geodata_mode: id === '' ? null : id === 'dat' })"
            />
          </SettingsRow>
          <SettingsRow :title="tr('加载方式')" :description="geodataLoaderHint" :stacked="compact">
            <Segmented
              v-if="!rustGeoLoader"
              :disabled="geoLocked"
              :model-value="geodataLoaderId"
              :options="GEODATA_LOADERS"
              size="sm"
              :label="tr('GEO 加载方式')"
              data-testid="geodata-loader"
              @update:model-value="(id) => saveGeo({ geodata_loader: id === '' ? null : id })"
            />
          </SettingsRow>
        </SettingsSection>

        <SettingsSection class="geo-advanced" data-testid="geo-urls-section">
          <button type="button" class="geo-disclosure srow srow-nav" :aria-expanded="geoExpanded" aria-controls="geo-url-editor" @click="geoExpanded = !geoExpanded">
            <Icon name="chevron-right" :size="16" />
            <strong class="grow">{{ tr('自定义下载地址') }}</strong>
            <span v-if="geoUrlsDirty" class="small geo-dirty">{{ tr('未保存') }}</span>
            <span v-else-if="hasCustomGeoUrls" class="small muted">{{ tr('已自定义') }}</span>
          </button>
          <div v-show="geoExpanded" id="geo-url-editor" class="geo-url-list">
            <p class="muted small">{{ tr('留空则使用上方下载源。') }} {{ tr('四项地址一起保存。') }}</p>
            <div v-for="item in GEO_URL_FIELDS" :key="item.key" class="geo-url-row">
              <label :for="`geo-url-${item.key}`">
                <strong>{{ item.label }}</strong>
                <span class="muted small">{{ originLabel(geoUrlsDraft[item.key] ? 'custom' : geoSettings.geo_source) }}</span>
              </label>
              <div class="min0">
                <textarea
                  :id="`geo-url-${item.key}`"
                  v-model="geoUrlsDraft[item.key]"
                  rows="1"
                  wrap="off"
                  inputmode="url"
                  class="input mono"
                  spellcheck="false"
                  autocapitalize="off"
                  autocomplete="off"
                  :disabled="geoLocked"
                  :placeholder="tr('留空使用 {0}', { 0: originLabel(geoSettings.geo_source) })"
                  :aria-label="tr('{0} 下载地址', { 0: item.label })"
                  :aria-invalid="Boolean(geoErrors[item.key])"
                  :aria-describedby="geoErrors[item.key] ? `geo-error-${item.key}` : undefined"
                  :data-testid="`geo-url-${item.key}`"
                  @focus="revealGeoRow"
                  @keydown.enter.prevent="($event.target as HTMLTextAreaElement).blur()"
                />
                <p v-if="geoErrors[item.key]" :id="`geo-error-${item.key}`" class="small is-failed" role="alert">{{ geoErrors[item.key] }}</p>
              </div>
            </div>
            <p v-if="geoSaveError" data-testid="geo-save-error" class="small is-failed" role="alert">{{ tr('GEO 下载地址保存失败，请检查后重试。') }}</p>
            <button type="button" class="btn ghost sm" :disabled="geoLocked || (!hasCustomGeoUrls && !geoUrlsDirty)" data-testid="reset-geo-urls" @click="resetGeoConfirmOpen = true">
              {{ tr('恢复默认') }}
            </button>
          </div>
        </SettingsSection>
      </div>
      <template v-if="geoExpanded || geoUrlsDirty || geoSaveError" #footer>
        <div class="geo-url-actions">
          <span v-if="geoUrlsDirty || geoSaveError" class="muted small">{{ tr('保存或取消编辑后可更新') }}</span>
          <button type="button" class="btn ghost sm" :disabled="geoSaving || (!geoUrlsDirty && !geoSaveError)" data-testid="cancel-geo-urls" @click="cancelGeoUrls">{{ tr('取消') }}</button>
          <button type="button" class="btn primary sm" data-testid="save-geo-urls" :disabled="geoLocked || (!geoUrlsDirty && !geoSaveError) || Object.values(geoErrors).some(Boolean)" @click="commitGeoUrls">
            {{ tr('保存地址') }}
          </button>
        </div>
      </template>
    </Modal>

    <Modal :open="discardGeoOpen" :title="tr('放弃未保存的 GEO 地址？')" @close="discardGeoOpen = false">
      <p>{{ tr('放弃后将继续使用原来的下载地址。') }}</p>
      <template #footer>
        <button type="button" class="btn ghost" data-testid="continue-geo-edit" @click="discardGeoOpen = false">{{ tr('继续编辑') }}</button>
        <button type="button" class="btn danger" data-testid="discard-geo-urls" @click="discardGeoUrls">{{ tr('放弃修改') }}</button>
      </template>
    </Modal>

    <Modal :open="resetGeoConfirmOpen" :title="tr('恢复默认 GEO 下载地址？')" @close="resetGeoConfirmOpen = false">
      <p>{{ tr('这会清空全部自定义 GeoIP、MMDB、GeoSite 与 ASN 下载地址，并改用上方所选的下载源。') }}</p>
      <template #footer>
        <button type="button" class="btn ghost" @click="resetGeoConfirmOpen = false">{{ tr('取消') }}</button>
        <button type="button" class="btn danger" data-testid="confirm-reset-geo-urls" @click="confirmResetGeoUrls">{{ tr('恢复默认') }}</button>
      </template>
    </Modal>

    <Modal
      :open="Boolean(detail)"
      wide
      detent="tall"
      :title="detail?.row.name ?? ''"
      :subtitle="detail ? (detail.row.kind === 'proxy'
        ? tr('代理集 · {0} 个节点', { 0: detail.data ? detail.data.total : detail.row.count })
        : tr('规则集 · {0} 条规则{1}{2}', { 0: (detail.data?.total || detail.row.count).toLocaleString(), 1: detail.row.behavior ? ` · ${detail.row.behavior}` : '', 2: ruleFormat(detail.row) ? ` · ${ruleFormat(detail.row)}` : '' })) : ''"
      @close="closeProviderDetail"
    >
      <div v-if="detail" class="provider-detail" data-testid="provider-detail">
        <div v-if="detail.data?.source && detail.data.source !== 'inline'" class="detail-source-row">
          <p class="muted small mono ellipsis detail-source grow" :title="detail.data.source">{{ detail.data.source }}</p>
          <button
            type="button"
            class="icon-btn sm"
            :title="tr('复制来源地址')"
            :aria-label="tr('复制来源地址')"
            data-testid="copy-provider-source"
            @click="store.copyText(detail.data.source, tr('已复制来源地址'))"
          >
            <Icon name="copy" :size="13" />
          </button>
        </div>
        <div v-if="detail.data && (detail.data.proxies.length || detail.data.rules.length)" class="search">
          <Icon name="search" :size="16" />
          <input v-model="detailQuery" type="search" :placeholder="detailSearchLabel" :aria-label="detailSearchLabel" />
          <span v-if="detailNeedle && detailSearching" class="spinner xs" :aria-label="tr('正在搜索全部规则')" />
          <span v-else-if="detailNeedle" class="small muted mono" data-testid="provider-match-count">
            {{ (detail.row.kind === 'proxy' ? detailProxies.length : detailRuleCount).toLocaleString() }}
          </span>
          <button
            v-if="detailQuery"
            type="button"
            class="icon-btn sm"
            :aria-label="tr('清空搜索')"
            data-testid="clear-provider-search"
            @click="detailQuery = ''"
          >
            <Icon name="x" :size="14" />
          </button>
        </div>
        <p v-if="detail.error" class="field-error" role="alert">{{ tr(detail.error) }}</p>
        <div v-else-if="!detail.data" class="detail-loading muted small"><span class="spinner xs" /> {{ tr('正在读取…') }}</div>
        <template v-else>
          <p v-if="detailNotice" class="small detail-notice" :class="detailPartial && !detailSearch?.error ? 'muted' : 'field-error'" data-testid="provider-notice">{{ tr(detailNotice) }}</p>
          <ul v-if="detail.row.kind === 'proxy'" ref="proxyList" class="detail-list" :class="{ windowed: windowProxies }" @keydown.tab="tabProxy">
            <li v-if="proxyBefore" class="window-spacer" aria-hidden="true" :style="{ height: `${proxyBefore}px` }" />
            <li v-for="{ item: proxy, index } in proxyRows" :data-window-index="index" :key="proxy.name" class="detail-proxy">
              <span class="grow min0">
                <strong class="node-name" :title="proxy.name">
                  <NodeNameParts :parts="splitNodeName(proxy.name, detailNameTail(proxy.name, compact ? 6 : 10), detailQuery)" />
                </strong>
                <span class="node-meta">
                  <span class="node-type">{{ protocolLabel(proxy.node_type) || proxy.node_type }}</span>
                  <span v-for="tag in proxy.tags" :key="tag" class="node-tag" :class="{ udp: tag === 'UDP' }">{{ tag }}</span>
                </span>
              </span>
              <span
                v-if="resolvedDetailProxyDelay(proxy).delay_ms != null || resolvedDetailProxyDelay(proxy).alive === false"
                class="delay"
                :class="delayTone(resolvedDetailProxyDelay(proxy).delay_ms, resolvedDetailProxyDelay(proxy).alive === false)"
              >{{ delayText(resolvedDetailProxyDelay(proxy).delay_ms, resolvedDetailProxyDelay(proxy).alive === false) }}</span>
              <div class="detail-proxy-actions">
                <button
                  type="button"
                  class="icon-btn xs detail-copy-btn"
                  :disabled="!snap.kernel_running || testingDetailProxy[proxy.name] || store.testing.value"
                  :aria-busy="testingDetailProxy[proxy.name] || undefined"
                  :title="tr('测试节点延迟')"
                  :aria-label="tr('测试 {0} 延迟', { 0: proxy.name })"
                  data-testid="test-detail-proxy"
                  @click="testDetailProxy(proxy.name)"
                >
                  <span v-if="testingDetailProxy[proxy.name]" class="spinner xs" aria-hidden="true" />
                  <Icon v-else name="zap" :size="13" />
                </button>
                <button
                  type="button"
                  class="icon-btn xs detail-copy-btn"
                  :title="tr('查看节点详情')"
                  :aria-label="tr('查看 {0} 详情', { 0: proxy.name })"
                  data-testid="inspect-detail-proxy"
                  @click="inspectNodeName = proxy.name"
                >
                  <Icon name="info" :size="13" />
                </button>
                <button
                  type="button"
                  class="icon-btn xs detail-copy-btn"
                  :title="tr('复制节点名')"
                  :aria-label="tr('复制节点名')"
                  data-testid="copy-detail-proxy"
                  @click="store.copyText(proxy.name, tr('已复制节点名'))"
                >
                  <Icon name="copy" :size="13" />
                </button>
              </div>
            </li>
            <li v-if="proxyAfter" class="window-spacer" aria-hidden="true" :style="{ height: `${proxyAfter}px` }" />
            <li v-if="!detailProxies.length" class="detail-empty-item">
              <EmptyState
                compact
                :variant="detailQuery ? 'no-match' : 'no-data'"
                icon="globe"
                :title="detailQuery ? tr('没有匹配的节点') : tr('这个代理集还没有节点')"
                :description="detailQuery ? tr('换一个关键词或清空搜索条件。') : tr('可以尝试更新代理集或检查配置中的来源地址。')"
              />
            </li>
          </ul>
          <template v-else-if="detail.data.rules.length">
            <div v-if="!detailRules.length" class="detail-empty-box">
              <div v-if="detailSearching" class="detail-loading muted small">
                <span class="spinner xs" aria-hidden="true" />
                <span>{{ tr('正在搜索全部 {0} 条…', { 0: detail.data.total.toLocaleString() }) }}</span>
              </div>
              <EmptyState
                v-else
                compact
                variant="no-match"
                :title="tr('没有匹配的规则')"
                :description="tr('换一个关键词或清空搜索条件。')"
              >
                <template #action>
                  <button type="button" class="btn ghost sm" @click="detailQuery = ''">{{ tr('清空搜索') }}</button>
                </template>
              </EmptyState>
            </div>
            <ol
              v-else
              ref="detailRulesScroller"
              class="detail-list detail-rules detail-rules-virtual mono"
              data-testid="detail-rules-list"
              @scroll="detailRulesVirtual.onScroll"
            >
              <li
                v-if="detailRulesVirtual.offset.value"
                class="detail-virtual-spacer"
                aria-hidden="true"
                :style="{ height: `${detailRulesVirtual.offset.value}px` }"
              />
              <li
                v-for="(rule, offsetIdx) in visibleDetailRules"
                :key="detailRulesVirtual.window.value.start + offsetIdx"
                class="detail-rule-row"
                :data-rule-row="detailRulesVirtual.window.value.start + offsetIdx"
              >
                <span v-if="ruleParts(rule).type" class="rule-type">{{ ruleParts(rule).type }}</span>
                <span class="ellipsis grow" :title="rule">
                  <HighlightText :text="ruleParts(rule).rest" :query="detailQuery" />
                </span>
                <button
                  type="button"
                  class="icon-btn xs detail-copy-btn"
                  :title="tr('复制规则')"
                  :aria-label="tr('复制规则')"
                  data-testid="copy-detail-rule"
                  @click="store.copyText(rule, tr('已复制规则'))"
                >
                  <Icon name="copy" :size="13" />
                </button>
              </li>
              <li
                v-if="detailRulesVirtual.tail.value"
                class="detail-virtual-spacer"
                aria-hidden="true"
                :style="{ height: `${detailRulesVirtual.tail.value}px` }"
              />
            </ol>
            <p v-if="detailPartial && !detailNotice && !detailNeedle" class="muted small detail-preview-note" data-testid="detail-preview-cap">
              {{ tr('共 {0} 条，当前已载入前 {1} 条预览；输入关键词可搜索整份规则集', { 0: detail.data.total.toLocaleString(), 1: detailRules.length.toLocaleString() }) }}
            </p>
          </template>
          <EmptyState
            v-else
            compact
            variant="no-data"
            icon="route"
            :title="tr('这个规则集还没有规则')"
            :description="tr('可以尝试更新规则集，或检查配置中的来源地址。')"
            data-testid="detail-rules-empty"
          />
        </template>
      </div>
      <template
        v-if="detail && (detail.row.kind === 'proxy' || !isInline(detail.row) || store.connectionReturn.value?.targetPage === 'resources' || store.ruleReturn.value?.targetPage === 'resources')"
        #footer
      >
        <button
          v-if="store.connectionReturn.value?.targetPage === 'resources'"
          type="button"
          class="btn ghost"
          data-testid="provider-return-connection"
          @click="returnToConnection"
        >
          <Icon name="chevron-left" :size="15" />{{ tr('返回连接') }} </button>
        <button
          v-else-if="store.ruleReturn.value && store.ruleReturn.value.targetPage === 'resources'"
          type="button"
          class="btn ghost"
          data-testid="provider-return-rule"
          @click="returnToRule"
        >
          <Icon name="chevron-left" :size="15" />{{ tr('返回规则') }} </button>
        <template v-if="detail && detail.row.kind === 'proxy'">
          <button
            v-if="!isInline(detail.row)"
            type="button"
            class="btn ghost"
            :disabled="!snap.kernel_running || rowBusy(detail.row)"
            :aria-busy="(isPending(detail.row) && stateOf(detail.row)?.action === 'update') || undefined"
            :aria-label="isPending(detail.row) && stateOf(detail.row)?.action === 'update' ? tr('更新中') : tr('更新代理集')"
            data-testid="detail-update-proxy"
            @click="runDetailAction('update')"
          >
            <span v-if="isPending(detail.row) && stateOf(detail.row)?.action === 'update'" class="spinner sm" aria-hidden="true" />
            <Icon v-else name="refresh" :size="15" />{{ isPending(detail.row) && stateOf(detail.row)?.action === 'update' ? tr('更新中') : compact ? tr('更新') : tr('更新代理集') }}
          </button>
          <button
            type="button"
            class="btn primary"
            :disabled="!snap.kernel_running || rowBusy(detail.row)"
            :aria-busy="(isPending(detail.row) && stateOf(detail.row)?.action === 'healthcheck') || undefined"
            @click="runDetailAction('healthcheck')"
          >
            <span v-if="isPending(detail.row) && stateOf(detail.row)?.action === 'healthcheck'" class="spinner sm" aria-hidden="true" />
            <Icon v-else name="zap" :size="15" />{{ isPending(detail.row) && stateOf(detail.row)?.action === 'healthcheck' ? tr('检查中') : tr('健康检查') }}
          </button>
        </template>
        <button
          v-else-if="detail && !isInline(detail.row)"
          type="button"
          class="btn primary"
          :disabled="!snap.kernel_running || rowBusy(detail.row)"
          :aria-busy="isPending(detail.row) || undefined"
          @click="runDetailAction('update')"
        >
          <span v-if="isPending(detail.row)" class="spinner sm" aria-hidden="true" />
          <Icon v-else name="refresh" :size="15" />{{ isPending(detail.row) ? tr('更新中') : tr('更新规则集') }}
        </button>
      </template>
    </Modal>

    <!-- Curated Rule Packs Modal (R9) -->
    <Modal
      :open="curatedPacksOpen"
      wide
      detent="tall"
      :title="tr('精选规则包')"
      @close="curatedPacksOpen = false"
    >
      <div class="vp-modal-body" data-testid="curated-packs-modal">
        <div v-if="curatedPacksLoading" class="detail-loading muted small">
          <span class="spinner xs" aria-hidden="true" /> {{ tr('正在载入精选规则包…') }}
        </div>
        <p v-else-if="curatedPacksError" class="field-error small" role="alert">{{ curatedPacksError }}</p>
        <ul v-else class="vp-pack-list">
          <li
            v-for="pack in curatedPacks"
            :key="pack.id"
            class="vp-pack-row"
            :data-testid="`curated-pack-row-${pack.id}`"
          >
            <div class="vp-pack-info grow min0">
              <div class="vp-title-line">
                <strong>{{ tr(pack.name) }}</strong>
                <span v-if="isPackInstalled(pack.id)" class="vp-installed-tag small">{{ tr('已启用') }}</span>
                <span class="muted small">{{ tr('{0} 个规则集', { 0: pack.providers.length }) }}</span>
              </div>
              <p class="small muted vp-pack-desc">{{ tr(pack.description) }}</p>
              <p class="small muted vp-pack-source">
                <span class="mono">{{ pack.upstream_repo }}</span>
                <span>·</span>
                <span>{{ tr(pack.update_strategy) }}</span>
              </p>
            </div>
            <div class="vp-pack-controls">
              <SelectField
                :model-value="curatedPackPolicies[pack.id] || resolvePackInitialPolicy(pack)"
                :options="buildVisualPolicyOptions(curatedPackPolicies[pack.id] || resolvePackInitialPolicy(pack))"
                :sheet="compact"
                size="sm"
                :label="tr('{0} 路由策略', { 0: tr(pack.name) })"
                class="vp-pack-policy"
                :data-testid="`curated-pack-policy-${pack.id}`"
                @update:model-value="(val) => (curatedPackPolicies[pack.id] = String(val))"
              />
              <button
                v-if="!isPackInstalled(pack.id) || packInstalledPolicy(pack.id) !== (curatedPackPolicies[pack.id] || resolvePackInitialPolicy(pack))"
                type="button"
                class="btn sm"
                :disabled="Boolean(curatedPackBusy[pack.id])"
                :aria-busy="curatedPackBusy[pack.id] || undefined"
                :data-testid="`apply-curated-pack-${pack.id}`"
                @click="applyCuratedPack(pack, true)"
              >
                <span v-if="curatedPackBusy[pack.id]" class="spinner xs" aria-hidden="true" />
                {{ isPackInstalled(pack.id) ? tr('更新策略') : tr('启用') }}
              </button>
              <button
                v-if="isPackInstalled(pack.id)"
                type="button"
                class="btn ghost sm danger-text"
                :disabled="Boolean(curatedPackBusy[pack.id])"
                :data-testid="`remove-curated-pack-${pack.id}`"
                @click="applyCuratedPack(pack, false)"
              >
                {{ tr('移除') }}
              </button>
            </div>
          </li>
        </ul>
      </div>
    </Modal>

    <!-- Visual Rule Provider Add/Edit Modal (R9) -->
    <Modal
      :open="ruleProviderModalOpen"
      wide
      detent="medium"
      :title="editingRuleProviderId ? tr('编辑自定义规则集') : tr('添加自定义规则集')"
      @close="ruleProviderModalOpen = false"
    >
      <form id="visual-rule-provider-form" novalidate class="vp-form" data-testid="visual-rule-provider-modal" @submit.prevent="saveRuleProviderForm">
        <div class="vp-form-grid">
          <label class="field">
            <span class="small muted">{{ tr('规则集名称') }}</span>
            <input
              v-model="ruleProviderDraft.name"
              type="text"
              class="input"
              :placeholder="tr('例如：my-ai-rules')"
              spellcheck="false"
              autocomplete="off"
              data-testid="vrp-name"
              @input="ruleProviderFormError = null"
            />
          </label>
          <div class="field">
            <span class="small muted">{{ tr('目标路由策略') }}</span>
            <div v-if="ruleProviderPolicyManual" class="vp-manual-policy">
              <input
                v-model="ruleProviderDraft.policy"
                type="text"
                class="input grow"
                :placeholder="tr('输入策略组名或 DIRECT / REJECT')"
                spellcheck="false"
                data-testid="vrp-policy-manual"
                @input="ruleProviderFormError = null"
              />
              <button type="button" class="btn ghost sm" @click="ruleProviderPolicyManual = false">{{ tr('列表') }}</button>
            </div>
            <SelectField
              v-else
              :model-value="ruleProviderDraft.policy"
              :options="ruleProviderPolicyOptions"
              :sheet="compact"
              size="sm"
              :label="tr('目标路由策略')"
              data-testid="vrp-policy"
              @update:model-value="onRuleProviderPolicySelect"
            />
          </div>
        </div>
        <label class="field">
          <span class="small muted">{{ tr('远程规则集 URL') }}</span>
          <input
            v-model="ruleProviderDraft.url"
            type="url"
            class="input mono"
            placeholder="https://example.com/rules.mrs"
            spellcheck="false"
            autocomplete="off"
            data-testid="vrp-url"
            @input="ruleProviderFormError = null"
          />
        </label>
        <div class="vp-form-grid">
          <div class="field">
            <span class="small muted">{{ tr('行为类型') }}</span>
            <Segmented
              v-model="ruleProviderDraft.behavior"
              :options="RULE_BEHAVIOR_OPTIONS"
              size="sm"
              :label="tr('行为类型')"
              data-testid="vrp-behavior"
            />
          </div>
          <div class="field">
            <span class="small muted">{{ tr('文件格式') }}</span>
            <Segmented
              v-model="ruleProviderDraft.format"
              :options="RULE_FORMAT_OPTIONS"
              size="sm"
              :label="tr('文件格式')"
              data-testid="vrp-format"
            />
          </div>
        </div>
        <details class="vp-more" :open="ruleProviderMoreOpen" data-testid="vrp-more" @toggle="ruleProviderMoreOpen = ($event.target as HTMLDetailsElement).open">
          <summary class="vp-more-summary small">
            <Icon name="chevron-right" :size="14" class="vp-more-chevron" />
            {{ tr('高级选项') }}
          </summary>
          <div class="vp-more-body">
            <div class="vp-form-grid">
              <label class="field">
                <span class="small muted">{{ tr('更新间隔（秒）') }}</span>
                <input
                  v-model.number="ruleProviderDraft.interval"
                  type="number"
                  min="60"
                  step="60"
                  class="input mono"
                  data-testid="vrp-interval"
                />
              </label>
              <label class="field">
                <span class="small muted">{{ tr('备注（可选）') }}</span>
                <input
                  v-model="ruleProviderDraft.note"
                  type="text"
                  class="input"
                  :placeholder="tr('用途说明')"
                  data-testid="vrp-note"
                />
              </label>
            </div>
            <div v-if="ruleProviderDraft.behavior !== 'domain'" class="vp-toggle-row">
              <span class="small">{{ tr('跳过 DNS 解析（no-resolve）') }}</span>
              <Toggle
                v-model="ruleProviderDraft.no_resolve"
                :label="tr('跳过 DNS 解析')"
                data-testid="vrp-no-resolve"
              />
            </div>
          </div>
        </details>
        <p v-if="ruleProviderFormError" class="field-error small" role="alert" data-testid="visual-provider-form-error">
          {{ ruleProviderFormError }}
        </p>
      </form>
      <template #footer>
        <button type="button" class="btn ghost" @click="ruleProviderModalOpen = false">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn primary"
          :disabled="ruleProviderSaving"
          :aria-busy="ruleProviderSaving || undefined"
          data-testid="vrp-save"
          @click="saveRuleProviderForm"
        >
          <span v-if="ruleProviderSaving" class="spinner xs" aria-hidden="true" />
          {{ tr('保存') }}
        </button>
      </template>
    </Modal>

    <!-- Visual Proxy Provider Add/Edit Modal (R9) -->
    <Modal
      :open="proxyProviderModalOpen"
      wide
      detent="medium"
      :title="editingProxyProviderId ? tr('编辑自定义代理集') : tr('添加自定义代理集')"
      @close="proxyProviderModalOpen = false"
    >
      <form id="visual-proxy-provider-form" novalidate class="vp-form" data-testid="visual-proxy-provider-modal" @submit.prevent="saveProxyProviderForm">
        <label class="field">
          <span class="small muted">{{ tr('代理集名称') }}</span>
          <input
            v-model="proxyProviderDraft.name"
            type="text"
            class="input"
            :placeholder="tr('例如：backup-airport')"
            spellcheck="false"
            autocomplete="off"
            data-testid="vpp-name"
            @input="proxyProviderFormError = null"
          />
        </label>
        <label class="field">
          <span class="small muted">{{ tr('远程代理集订阅 URL') }}</span>
          <input
            v-model="proxyProviderDraft.url"
            type="url"
            class="input mono"
            placeholder="https://example.com/provider.yaml"
            spellcheck="false"
            autocomplete="off"
            data-testid="vpp-url"
            @input="proxyProviderFormError = null"
          />
        </label>
        <details class="vp-more" :open="proxyProviderMoreOpen" data-testid="vpp-more" @toggle="proxyProviderMoreOpen = ($event.target as HTMLDetailsElement).open">
          <summary class="vp-more-summary small">
            <Icon name="chevron-right" :size="14" class="vp-more-chevron" />
            {{ tr('高级选项') }}
          </summary>
          <div class="vp-more-body">
            <label class="field">
              <span class="small muted">{{ tr('更新间隔（秒）') }}</span>
              <input
                v-model.number="proxyProviderDraft.interval"
                type="number"
                min="60"
                step="60"
                class="input mono"
                data-testid="vpp-interval"
              />
            </label>
            <div class="vp-toggle-row">
              <span class="small">{{ tr('启用健康检查') }}</span>
              <Toggle
                v-model="proxyProviderDraft.health_check_enable"
                :label="tr('启用健康检查')"
                data-testid="vpp-hc-enable"
              />
            </div>
            <div v-if="proxyProviderDraft.health_check_enable" class="vp-form-grid">
              <label class="field">
                <span class="small muted">{{ tr('健康检查 URL') }}</span>
                <input
                  v-model="proxyProviderDraft.health_check_url"
                  type="url"
                  class="input mono"
                  placeholder="https://www.gstatic.com/generate_204"
                  spellcheck="false"
                  data-testid="vpp-hc-url"
                  @input="proxyProviderFormError = null"
                />
              </label>
              <label class="field">
                <span class="small muted">{{ tr('检查间隔（秒）') }}</span>
                <input
                  v-model.number="proxyProviderDraft.health_check_interval"
                  type="number"
                  min="30"
                  step="30"
                  class="input mono"
                  data-testid="vpp-hc-interval"
                />
              </label>
            </div>
            <div class="vp-form-grid">
              <label class="field">
                <span class="small muted">{{ tr('包含过滤词（正则，可选）') }}</span>
                <input
                  v-model="proxyProviderDraft.filter"
                  type="text"
                  class="input mono"
                  placeholder="HK|SG|JP"
                  spellcheck="false"
                  data-testid="vpp-filter"
                />
              </label>
              <label class="field">
                <span class="small muted">{{ tr('排除过滤词（正则，可选）') }}</span>
                <input
                  v-model="proxyProviderDraft.exclude_filter"
                  type="text"
                  class="input mono"
                  placeholder="剩余流量|到期"
                  spellcheck="false"
                  data-testid="vpp-exclude-filter"
                />
              </label>
            </div>
            <div class="vp-form-grid">
              <label class="field">
                <span class="small muted">{{ tr('节点名前缀（可选）') }}</span>
                <input
                  v-model="proxyProviderDraft.override_prefix"
                  type="text"
                  class="input"
                  :placeholder="tr('例如：[备用] ')"
                  data-testid="vpp-prefix"
                />
              </label>
              <label class="field">
                <span class="small muted">{{ tr('备注（可选）') }}</span>
                <input
                  v-model="proxyProviderDraft.note"
                  type="text"
                  class="input"
                  :placeholder="tr('用途说明')"
                  data-testid="vpp-note"
                />
              </label>
            </div>
            <div v-if="manualGroupOptions.length" class="field">
              <span class="small muted">{{ tr('注入到策略组（留空则注入默认手动策略组）') }}</span>
              <div class="vp-group-chips">
                <button
                  v-for="group in manualGroupOptions"
                  :key="group.name"
                  type="button"
                  class="chip-btn"
                  :class="{ active: proxyProviderDraft.target_groups.includes(group.name) }"
                  :aria-pressed="proxyProviderDraft.target_groups.includes(group.name)"
                  @click="toggleProxyTargetGroup(group.name)"
                >
                  {{ group.name }}
                </button>
          </div>
        </div>
          </div>
        </details>
        <p v-if="proxyProviderFormError" class="field-error small" role="alert" data-testid="visual-provider-form-error">
          {{ proxyProviderFormError }}
        </p>
      </form>
      <template #footer>
        <button type="button" class="btn ghost" @click="proxyProviderModalOpen = false">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn primary"
          :disabled="proxyProviderSaving"
          :aria-busy="proxyProviderSaving || undefined"
          data-testid="vpp-save"
          @click="saveProxyProviderForm"
        >
          <span v-if="proxyProviderSaving" class="spinner xs" aria-hidden="true" />
          {{ tr('保存') }}
        </button>
      </template>
    </Modal>

    <NodeShareModal
      v-if="inspectNodeName"
      :open="Boolean(inspectNodeName)"
      :node-name="inspectNodeName"
      @close="inspectNodeName = null"
    />
  </div>
</template>

<style scoped>
.res-geo-action {
  color: var(--text-2);
}

/* Harmonize single-column and multi-column provider dividers (R1, R6) */
.provider-head:has(+ .provider-list),
.provider-head:has(+ .vp-list) {
  border-bottom: 1px solid var(--separator);
}

.geo-sheet :deep(.sgroup-card) {
  padding: 0;
  border: 0;
  background: transparent;
  box-shadow: none;
}

.geo-sheet :deep(.sgroup-head) {
  padding-inline: 0;
}

.geo-sheet :deep(.srow) {
  padding-inline: 0;
}

.geo-sheet .geo-disclosure.srow {
  border-top: 0;
  width: 100%;
}

.detail-proxy-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  flex: none;
}

.vp-list,
.vp-pack-list {
  list-style: none;
  margin: 0;
  padding: 0;
}

.vp-row,
.vp-pack-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 0;
}

.vp-row + .vp-row,
.vp-pack-row + .vp-pack-row {
  border-top: 1px solid var(--separator);
}

.vp-row.disabled .vp-main {
  opacity: 0.56;
}

.vp-title-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px 8px;
  min-width: 0;
}

.vp-policy {
  color: var(--text-2);
  font-weight: 560;
}

.vp-meta {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 2px 10px;
  margin: 2px 0 0;
}

.vp-actions,
.vp-pack-controls {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex: none;
}

.vp-pack-row {
  align-items: flex-start;
  flex-wrap: wrap;
}

.vp-pack-desc,
.vp-pack-source {
  margin: 3px 0 0;
  overflow-wrap: anywhere;
}

.vp-pack-source {
  display: flex;
  flex-wrap: wrap;
  gap: 4px 6px;
  font-size: max(var(--font-min), 11px);
}

.vp-installed-tag {
  color: var(--good-ink);
  font-weight: 600;
}

.vp-pack-controls :deep(.vp-pack-policy) {
  width: auto;
  min-width: 126px;
}

.vp-form {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.vp-form-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px 12px;
}

@media (max-width: 600px) {
  .vp-form-grid {
    grid-template-columns: 1fr;
  }
}

.vp-form .field {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
}

.vp-more-summary {
  display: flex;
  align-items: center;
  gap: 6px;
  min-height: var(--control-h);
  color: var(--text-2);
  cursor: pointer;
  list-style: none;
}

.vp-more-summary::-webkit-details-marker {
  display: none;
}

.compact .vp-more-summary {
  min-height: var(--touch-min);
}

.vp-more-chevron {
  transition: transform var(--dur-fast) var(--ease);
}

.vp-more[open] .vp-more-chevron {
  transform: rotate(90deg);
}

.vp-more-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding-top: 8px;
}

.vp-manual-policy {
  display: flex;
  align-items: center;
  gap: 6px;
}

.vp-toggle-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 4px 0;
}

.vp-group-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.geo-file-meta {
  max-width: 40%;
  text-align: end;
}

.detail-rules-virtual {
  flex: 1 1 0;
  min-height: 112px;
  overflow-y: auto;
}

.detail-rule-row {
  height: 36px;
  min-height: 36px;
  box-sizing: border-box;
}

.detail-virtual-spacer {
  padding: 0 !important;
  min-height: 0 !important;
  border-top: 0 !important;
  pointer-events: none;
}

.detail-empty-item {
  border-top: 0 !important;
  padding: 0 !important;
  display: block !important;
}

.detail-preview-note {
  margin: 6px 0 0;
  text-align: center;
}
</style>

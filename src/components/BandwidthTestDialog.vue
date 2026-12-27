<script lang="ts">
import { reactive } from 'vue'
import type { BandwidthRun } from '../lib/bandwidthSummary'
import type { Store } from '../lib/store'
import type {
  BandwidthBatchItemResult,
  BandwidthBatchProgress,
  BandwidthBatchResult,
  BandwidthTestProgress,
} from '../lib/types'
import type { RateSample } from './bandwidth/RateCurve.vue'

type SinglePlan = Omit<BandwidthRun, 'at' | 'result'>

interface SingleOutcome {
  plan: SinglePlan
  at: number
  /** Null when nothing was measured. */
  run: BandwidthRun | null
  /** Set once it is in the history. */
  id: string | null
  error: string | null
  disconnected: boolean
}

interface BandwidthSession {
  // Single-target run state (persists across dialog close / tab switch so tests continue in background)
  live: SinglePlan | null
  outcome: SingleOutcome | null
  progress: BandwidthTestProgress | null
  samples: { download: RateSample[]; upload: RateSample[] }
  stopping: boolean
  activeRunId: number | null
  connectionLost: boolean
  offProgress: (() => void) | null

  // Batch queue run state (R10)
  batchRunning: boolean
  batchStopping: boolean
  batchNodes: string[]
  batchProgress: BandwidthBatchProgress | null
  batchItems: BandwidthBatchItemResult[]
  batchResult: BandwidthBatchResult | null
  batchError: string | null
  offBatchProgress: (() => void) | null
  // Last actively started mode so reopening restores batch results without hijacking single runs
  lastMode: 'single' | 'batch'
}

const sessions = new WeakMap<Store, BandwidthSession>()

function sessionOf(store: Store): BandwidthSession {
  let state = sessions.get(store)
  if (!state) {
    state = reactive<BandwidthSession>({
      live: null,
      outcome: null,
      progress: null,
      samples: { download: [], upload: [] },
      stopping: false,
      activeRunId: null,
      connectionLost: false,
      offProgress: null,
      batchRunning: false,
      batchStopping: false,
      batchNodes: [],
      batchProgress: null,
      batchItems: [],
      batchResult: null,
      batchError: null,
      offBatchProgress: null,
      lastMode: 'single',
    }) as BandwidthSession
    sessions.set(store, state)
  }
  return state
}
</script>

<script setup lang="ts">
import { computed, defineComponent, h, nextTick, onMounted, ref, watch } from 'vue'
import BandwidthCompare from './bandwidth/BandwidthCompare.vue'
import BandwidthFiguresPanel from './bandwidth/BandwidthFiguresPanel.vue'
import BandwidthHistory from './bandwidth/BandwidthHistory.vue'
import PageHead from './bandwidth/PageHead.vue'
import RateCurve from './bandwidth/RateCurve.vue'
import { useDialogPages } from './bandwidth/pages'
import { outdated, resultSignature } from './network-check/recent'
import { clock } from './network-check/services'
import Icon from './Icon.vue'
import Modal from './Modal.vue'
import Segmented from './Segmented.vue'
import SelectField, { type SelectOption } from './SelectField.vue'
import {
  BANDWIDTH_BYTE_CAPS,
  BANDWIDTH_DURATION_CAPS,
  customUrlError,
  failureText,
  finalTransfer,
  plansUpload,
  rateText,
  runReport,
  runState,
  runTime,
  sourceName,
  targetName,
} from '../lib/bandwidthSummary'
import { formatBytes, isInfoNode } from '../lib/format'
import { locale, tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import {
  addBandwidthResult,
  bandwidthHistory,
  bandwidthUnit,
  removeBandwidthResult,
  type BandwidthHistoryEntry,
  type BandwidthUnit,
} from '../lib/toolResults'
import {
  BANDWIDTH_TEST_SOURCES,
  bandwidthCapability,
  DEFAULT_BANDWIDTH_MAX_BYTES,
  DEFAULT_BANDWIDTH_MAX_DURATION_MS,
  DEFAULT_BATCH_BANDWIDTH_MAX_BYTES,
  DEFAULT_BATCH_BANDWIDTH_MAX_DURATION_MS,
  DEFAULT_BATCH_BANDWIDTH_TOTAL_MAX_BYTES,
  type BandwidthPhase,
  type BandwidthTestProgress as BtProgress,
  type BandwidthTestResult,
} from '../lib/types'

/**
 * Speed test (R4-R7, R10): supports single-target test and sequential batch
 * node bandwidth queue. Closing the dialog or switching workbench tabs lets an
 * active test continue in the background unless explicitly cancelled.
 */
const props = withDefaults(defineProps<{ embedded?: boolean }>(), { embedded: false })
const emit = defineEmits<{ close: []; openServiceCheck: [] }>()
const store = useStore()
const bi = (zh: string, en: string) => (locale.value === 'en' ? en : zh)
const session = sessionOf(store)
const root = ref<HTMLElement | null>(null)
const compact = typeof document !== 'undefined' && document.documentElement.classList.contains('compact')

const PanelShell = defineComponent({
  setup(_, { slots }) {
    return () =>
      props.embedded
        ? h('div', { class: 'diag-embed-shell' }, slots.default?.())
        : h(
            Modal,
            {
              title: tr('带宽测速'),
              wide: true,
              detent: running.value || session.batchRunning || mode.value === 'batch' ? 'tall' : 'auto',
              onClose: () => emit('close'),
            },
            slots,
          )
  },
})

// ── Mode: single target vs batch queue (R10) ──
type TestMode = 'single' | 'batch'
const request = computed(() => store.bandwidthTestRequest.value)
const initialBatchNodes = request.value?.nodes?.length ? [...request.value.nodes] : []
function hasBatchSessionToRestore(): boolean {
  return session.batchRunning || (Boolean(session.batchResult || session.batchError) && session.lastMode === 'batch')
}
function resolveInitialMode(): TestMode {
  if (initialBatchNodes.length) return 'batch'
  if (request.value?.node || request.value?.start) return 'single'
  if (session.batchRunning) return 'batch'
  if (session.live !== null) return 'single'
  if (hasBatchSessionToRestore()) return 'batch'
  return 'single'
}
const mode = ref<TestMode>(resolveInitialMode())
const modeOptions = computed<{ id: TestMode; label: string }[]>(() => [
  { id: 'single', label: bi('单目标测速', 'Single Target') },
  { id: 'batch', label: bi('批量节点测速', 'Batch Nodes') },
])

// ── Target ──
const BUILTIN_POLICIES = new Set(['DIRECT', 'REJECT', 'REJECT-DROP', 'PASS', 'PASS-RULE', 'COMPATIBLE'])
/** Empty: the current exit. */
const target = ref(session.live?.node ?? request.value?.node ?? '')
const targetLabel = ref(session.live?.label ?? request.value?.label ?? null)

const nodes = computed(() => {
  const catalog = store.nodeCatalog.value
  const groups = new Set(catalog.map((group) => group.name))
  const names = new Set<string>()
  for (const group of catalog) {
    for (const { name } of group.nodes) {
      if (!groups.has(name) && !BUILTIN_POLICIES.has(name.toUpperCase()) && !isInfoNode(name)) names.add(name)
    }
  }
  return names
})
const selectableNodeList = computed(() => [...nodes.value])
const selectableGroups = computed(() =>
  store.nodeCatalog.value
    .filter((group) => !group.hidden && group.name !== 'GLOBAL')
    .map((group) => ({
      name: group.name,
      kind: group.kind,
      nodes: group.nodes
        .map((n) => n.name)
        .filter((name) => nodes.value.has(name)),
    }))
    .filter((group) => group.nodes.length > 0),
)

/** Unknown while there is no catalog to look in. */
function nodeGone(name: string | null): boolean {
  if (!name || !nodes.value.size) return false
  return !nodes.value.has(name) && !store.nodeCatalog.value.some((group) => group.name === name)
}
const targetOptions = computed<SelectOption[]>(() => [
  { value: '', label: tr('当前出口') },
  ...(target.value && !nodes.value.has(target.value) ? [{ value: target.value, label: targetLabel.value ?? target.value }] : []),
  ...[...nodes.value].map((name) => ({ value: name, label: name })),
])
function chooseTarget(value: string | number) {
  target.value = String(value)
  targetLabel.value = target.value || null
}

// ── Options ──
const optionsOpen = ref(false)
const sourceId = ref<string>(BANDWIDTH_TEST_SOURCES[0]!.id)
const customUrl = ref('')
const urlError = ref<string | null>(null)
const items = ref<'both' | 'download'>('both')
const maxBytesKey = ref(String(DEFAULT_BANDWIDTH_MAX_BYTES))
const maxDurationKey = ref(String(DEFAULT_BANDWIDTH_MAX_DURATION_MS))

const capability = computed(() => bandwidthCapability(sourceId.value))
const downloadOnly = computed(() => !capability.value.upload || items.value === 'download')
const sourceOptions = computed(() => [
  ...BANDWIDTH_TEST_SOURCES.map(({ id, name }) => ({ id, label: name })),
  { id: 'custom', label: tr('自定义地址') },
])
const itemOptions = computed(() => [
  { id: 'both' as const, label: tr('下载与上传') },
  { id: 'download' as const, label: tr('仅下载') },
])
const byteOptions = computed(() => BANDWIDTH_BYTE_CAPS.map((bytes) => ({ id: String(bytes), label: `${bytes / 1024 / 1024} MB` })))
const durationOptions = computed(() => BANDWIDTH_DURATION_CAPS.map((ms) => ({ id: String(ms), label: tr('{0} 秒', { 0: ms / 1000 }) })))
const optionsSummary = computed(() => [
  sourceName(sourceId.value),
  downloadOnly.value ? tr('仅下载') : tr('下载与上传'),
  formatBytesCap(Number(maxBytesKey.value)),
  tr('{0} 秒', { 0: Number(maxDurationKey.value) / 1000 }),
  // Lines may only break between the parts.
].map((part) => part.replace(/ /g, '\u00a0')).join(' · '))
function formatBytesCap(bytes: number) {
  return `${bytes / 1024 / 1024} MB`
}
const cost = computed(() => {
  const cap = formatBytesCap(Number(maxBytesKey.value))
  if (!downloadOnly.value) return tr('最多消耗 {0}，下载与上传合计', { 0: cap })
  return capability.value.latency ? tr('最多消耗 {0}，测下载和延迟', { 0: cap }) : tr('最多消耗 {0}，只测下载', { 0: cap })
})

// ── Readiness ──
const connected = computed(() => store.snapshot.value.connected)
const nodeProbe = computed(() => Boolean(store.snapshot.value.settings?.node_probe))
const enablingProbe = ref(false)
/** What stands in the way of a single run, with the way out next to it. */
const blocker = computed(() => {
  if (!connected.value) {
    return store.hasProfiles.value
      ? { id: 'offline', text: tr('还没有连接，连接后才能测速'), action: tr('立即连接') }
      : { id: 'offline', text: tr('还没有配置，添加并连接后才能测速'), action: tr('添加配置') }
  }
  if (nodeGone(target.value)) return { id: 'missing', text: tr('当前配置中没有这个节点'), action: tr('改测当前出口') }
  if (target.value && !nodeProbe.value) {
    return { id: 'probe', text: tr('测指定节点需要先开启「允许按节点检测」，开启后不会改变当前选择'), action: tr('开启节点探针并继续') }
  }
  return null
})
async function resolveBlocker() {
  if (blocker.value?.id === 'missing') chooseTarget('')
  else if (blocker.value?.id === 'probe') {
    await enableNodeProbeInPlace('single')
  } else if (store.hasProfiles.value) {
    void store.connect()
  } else {
    emit('close')
    store.go('profiles')
  }
}
async function enableNodeProbeInPlace(autoStart: 'single' | 'batch' | false = false) {
  if (enablingProbe.value) return
  enablingProbe.value = true
  try {
    const ok = await store.ensureNodeProbe()
    if (!ok) return
    if (autoStart === 'single' && !running.value && !blocker.value) {
      void start()
    } else if (autoStart === 'batch' && !session.batchRunning && connected.value && selectedBatchNodes.value.length > 0) {
      void startBatch()
    }
  } finally {
    enablingProbe.value = false
  }
}
function openProbeSetting() {
  emit('close')
  store.openSettings('nodes', 'node-probe')
}

// ── Single Running (backed by sessionOf(store) for background continuation) ──
const running = computed(() => session.live !== null)
const phases = computed<BandwidthPhase[]>(() => {
  const plan = session.live
  if (!plan) return []
  return [
    ...(bandwidthCapability(plan.source_id).latency ? ['latency' as const] : []),
    'download' as const,
    ...(plansUpload(plan) ? ['upload' as const] : []),
  ]
})

function phaseShare(event: BtProgress): number {
  const bytes = event.phase === 'download' ? event.bytes_received : event.phase === 'upload' ? event.upload?.bytes_sent ?? 0 : 0
  return Math.min(1, Math.max(bytes / (event.phase_max_bytes || 1), event.phase === 'latency' ? 0 : event.phase_elapsed_ms / (event.max_duration_ms || 1)))
}
const percent = computed(() => {
  const event = session.progress
  if (!event || !phases.value.length) return 0
  const done = Math.max(0, phases.value.indexOf(event.phase))
  return Math.round(((done + phaseShare(event)) / phases.value.length) * 100)
})
const phaseText = computed(() => {
  if (session.stopping) return tr('正在取消…')
  const phase = session.progress?.phase
  if (!phase) return tr('正在连接测速源…')
  const name = { latency: tr('正在测延迟'), download: tr('正在测下载'), upload: tr('正在测上传') }[phase]
  return phases.value.length > 1 ? `${name} · ${phases.value.indexOf(phase) + 1}/${phases.value.length}` : name
})

function onProgress(event: BtProgress) {
  session.progress = event
  if (event.phase === 'latency' || event.done) return
  const bps = event.phase === 'download' ? event.current_bps : event.upload_current_bps
  if (bps > 0) session.samples[event.phase].push({ at: phaseShare(event), elapsedMs: event.phase_elapsed_ms, bps })
}

/** What had been measured when a run ended without a result of its own. */
function partialResult(): BandwidthTestResult | null {
  const event = session.progress
  return event && event.total_bytes > 0 ? { ...event, stop_reason: 'cancelled' } : null
}

async function start() {
  if (running.value || blocker.value) return
  if (sourceId.value === 'custom') {
    urlError.value = customUrlError(customUrl.value)
    if (urlError.value) {
      optionsOpen.value = true
      await nextTick()
      root.value?.querySelector<HTMLElement>('[data-testid="bandwidth-custom-url"]')?.focus()
      return
    }
  }
  const plan: SinglePlan = {
    node: target.value || null,
    label: targetLabel.value,
    source_id: sourceId.value,
    download_only: downloadOnly.value,
    max_bytes: Number(maxBytesKey.value),
    max_duration_ms: Number(maxDurationKey.value),
    signature: resultSignature(store, target.value || null),
  }
  const custom = plan.source_id === 'custom'
  const runId = store.nextBandwidthRunId()
  session.lastMode = 'single'
  session.activeRunId = runId
  session.live = plan
  session.outcome = null
  session.progress = null
  session.samples = { download: [], upload: [] }
  session.stopping = false
  session.connectionLost = false
  optionsOpen.value = false
  session.offProgress?.()
  const detach = store.onBandwidthTestProgress((event) => {
    if (session.activeRunId === runId) onProgress(event)
  }, runId)
  session.offProgress = detach

  let result: BandwidthTestResult | null = null
  let error: string | null = null
  try {
    result = await store.bandwidthTest({
      node: plan.node,
      sourceId: custom ? null : plan.source_id,
      customUrl: custom ? customUrl.value.trim() : null,
      downloadOnly: plan.download_only,
      maxDurationMs: plan.max_duration_ms,
      maxBytes: plan.max_bytes,
      runId,
    })
  } catch (reason) {
    error = reason instanceof Error ? reason.message : String(reason)
  } finally {
    detach()
    if (session.offProgress === detach) session.offProgress = null
  }

  const at = Date.now()
  if (session.activeRunId !== runId) return
  if (session.connectionLost || session.stopping) {
    result = result ? { ...result, stop_reason: 'cancelled' } : partialResult()
    error = null
  }
  const run = result && { ...plan, at, result }
  session.outcome = {
    plan,
    at,
    run,
    id: run ? record(run) : null,
    error,
    disconnected: session.connectionLost,
  }
  session.live = null
  session.stopping = false
}

/** Only runs that measured something are kept; cancelled ones are refused by the history itself. */
function record(run: BandwidthRun): string | null {
  if (runState(run) === 'failed') return null
  const { at, ...rest } = run
  return addBandwidthResult(rest, at)?.id ?? null
}

function stop() {
  if (!running.value || session.stopping) return
  session.stopping = true
  void store.cancelBandwidthTest()
}

function continueInBackground() {
  emit('close')
}

watch(connected, (on) => {
  if (on) return
  if (running.value) {
    session.connectionLost = true
    stop()
  }
  if (session.batchRunning) {
    stopBatch()
  }
})

// ── Batch Queue Bandwidth Test (R10) ──
const selectedBatchNodes = ref<string[]>(
  initialBatchNodes.length ? [...initialBatchNodes] : [...session.batchNodes],
)
const batchGroupFilter = ref<string>('')
const batchMaxBytes = ref(String(DEFAULT_BATCH_BANDWIDTH_MAX_BYTES))
const batchMaxDuration = ref(String(DEFAULT_BATCH_BANDWIDTH_MAX_DURATION_MS))
const batchTotalBudget = ref(String(DEFAULT_BATCH_BANDWIDTH_TOTAL_MAX_BYTES))

const batchGroupOptions = computed<SelectOption[]>(() => [
  { value: '', label: tr('按代理组快速填充…') },
  ...selectableGroups.value.map((g) => ({ value: g.name, label: `${g.name} (${g.nodes.length})` })),
])

function pickBatchGroup(groupName: string | number) {
  const name = String(groupName)
  batchGroupFilter.value = name
  const group = selectableGroups.value.find((g) => g.name === name)
  if (group) {
    selectedBatchNodes.value = [...group.nodes]
  }
}

function toggleBatchNode(name: string) {
  if (session.batchRunning) return
  if (selectedBatchNodes.value.includes(name)) {
    selectedBatchNodes.value = selectedBatchNodes.value.filter((n) => n !== name)
  } else {
    selectedBatchNodes.value = [...selectedBatchNodes.value, name]
  }
}

const batchPercent = computed(() => {
  const p = session.batchProgress
  if (!p || !p.total) return 0
  return Math.min(100, Math.round((p.completed / p.total) * 100))
})

const sortedBatchItems = computed(() => {
  const list = session.batchResult?.items ?? session.batchItems
  return [...list].sort((a, b) => {
    const aDone = a.status === 'done' ? 1 : 0
    const bDone = b.status === 'done' ? 1 : 0
    if (aDone !== bDone) return bDone - aDone
    return b.avg_bps - a.avg_bps
  })
})

async function startBatch() {
  if (session.batchRunning || !connected.value || !selectedBatchNodes.value.length) return
  if (!nodeProbe.value) {
    const ok = await store.ensureNodeProbe()
    if (!ok) return
  }
  const queue = [...selectedBatchNodes.value]
  session.lastMode = 'batch'
  session.batchNodes = queue
  session.batchRunning = true
  session.batchStopping = false
  session.batchError = null
  session.batchResult = null
  session.batchItems = []
  session.batchProgress = {
    run_id: null,
    batch_id: null,
    completed: 0,
    total: queue.length,
    current_node: queue[0] ?? null,
    current_bps: 0,
    total_bytes: 0,
    max_total_bytes: Number(batchTotalBudget.value),
    latest_item: null,
    done: false,
    cancelled: false,
  }
  const runId = store.nextBandwidthRunId()
  session.offBatchProgress?.()
  const detach = store.onBandwidthBatchProgress((event) => {
    session.batchProgress = event
    if (event.latest_item) {
      const idx = session.batchItems.findIndex((it) => it.node === event.latest_item!.node)
      if (idx >= 0) session.batchItems[idx] = event.latest_item
      else session.batchItems = [...session.batchItems, event.latest_item]
    }
  }, runId)
  session.offBatchProgress = detach

  try {
    const result = await store.bandwidthTestBatch({
      nodes: queue,
      sourceId: sourceId.value === 'custom' ? null : sourceId.value,
      customUrl: sourceId.value === 'custom' ? customUrl.value.trim() : null,
      downloadOnly: true,
      maxDurationMs: Number(batchMaxDuration.value),
      maxBytes: Number(batchMaxBytes.value),
      maxTotalBytes: Number(batchTotalBudget.value),
      runId,
    })
    session.batchResult = result
    session.batchItems = result.items
  } catch (err) {
    session.batchError = err instanceof Error ? err.message : String(err)
  } finally {
    detach()
    if (session.offBatchProgress === detach) session.offBatchProgress = null
    session.batchRunning = false
    session.batchStopping = false
  }
}

function stopBatch() {
  if (!session.batchRunning || session.batchStopping) return
  session.batchStopping = true
  void store.cancelBandwidthTestBatch()
}

async function selectBatchWinner(nodeName: string) {
  const preferred = batchGroupFilter.value
    ? store.nodeCatalog.value.find((g) => g.name === batchGroupFilter.value && g.nodes.some((n) => n.name === nodeName))
    : null
  const group =
    preferred ??
    store.nodeCatalog.value.find(
      (g) => !g.hidden && g.kind === 'manual' && g.nodes.some((n) => n.name === nodeName),
    ) ??
    store.nodeCatalog.value.find((g) => !g.hidden && g.nodes.some((n) => n.name === nodeName))
  if (!group) {
    store.toast(tr('未找到包含节点「{0}」的策略组', { 0: nodeName }), 'info')
    return
  }
  const ok = await store.selectNode(group.name, nodeName)
  if (ok) {
    store.toast(tr('已切换「{0}」至 {1}', { 0: group.name, 1: nodeName }), 'success')
  }
}

function batchStatusLabel(status: BandwidthBatchItemResult['status']): string {
  switch (status) {
    case 'done':
      return tr('完成')
    case 'running':
      return tr('测速中')
    case 'pending':
      return tr('等待中')
    case 'cancelled':
      return tr('已取消')
    case 'skipped':
      return tr('已跳过')
    default:
      return tr('失败')
  }
}

/** Opened again for another target while on screen. */
watch(
  () => request.value?.id,
  (id) => {
    if (id == null) return
    pages.leaveAll()
    if (request.value?.nodes?.length) {
      mode.value = 'batch'
      selectedBatchNodes.value = [...request.value.nodes]
      if (request.value.start && !session.batchRunning) void startBatch()
      return
    }
    if (!request.value?.node && !request.value?.start && hasBatchSessionToRestore()) {
      mode.value = 'batch'
      return
    }
    mode.value = 'single'
    if (running.value) void store.cancelBandwidthTest()
    session.activeRunId = null
    session.live = null
    session.outcome = null
    session.stopping = false
    target.value = request.value?.node ?? ''
    targetLabel.value = request.value?.label ?? null
    if (request.value?.start) void start()
  },
)

onMounted(() => {
  if (request.value?.nodes?.length) {
    mode.value = 'batch'
    selectedBatchNodes.value = [...request.value.nodes]
    if (request.value.start && !session.batchRunning) void startBatch()
  } else if (request.value?.start && !running.value) {
    void start()
  }
})

// ── Result on screen ──
const unit = computed<BandwidthUnit>({
  get: () => bandwidthUnit.read(),
  set: (value) => { bandwidthUnit.write(value) },
})
const unitOptions = [
  { id: 'mbps' as const, label: 'Mbps' },
  { id: 'mbytes' as const, label: 'MB/s' },
]
const history = computed(() => bandwidthHistory.read())
/** This opening's run, or the newest saved one. */
const shownRun = computed<BandwidthRun | null>(() => (session.outcome ? session.outcome.run : history.value[0] ?? null))
const shownPlan = computed(() => session.live ?? session.outcome?.plan ?? shownRun.value)
const status = computed(() => {
  if (session.outcome && !session.outcome.run) {
    return session.outcome.error === null
      ? { id: 'cancelled', tone: '', text: tr('已取消') }
      : { id: 'failed', tone: 'danger', text: tr('失败') }
  }
  return shownRun.value ? runStatus(shownRun.value) : null
})
function runStatus(run: BandwidthRun) {
  const id = runState(run)
  return {
    complete: { id, tone: 'ok', text: tr('已完成') },
    partial: { id, tone: 'warn', text: tr('部分完成') },
    failed: { id, tone: 'danger', text: tr('失败') },
    cancelled: { id, tone: '', text: tr('已取消，未完成') },
  }[id]
}
const runMeta = (run: SinglePlan & { at?: number }) =>
  [...(run.at ? [clock(run.at)] : []), targetName(run), sourceName(run.source_id)].join(' · ')
const shownMeta = computed(() => {
  if (session.live) return runMeta(session.live)
  if (session.outcome) return runMeta(session.outcome.plan)
  return shownRun.value ? `${tr('上次结果')} · ${runMeta(shownRun.value)}` : ''
})

/** A saved result of another exit, or of a node from another profile. */
const shownStale = computed(() => {
  const run = running.value ? null : shownRun.value
  if (!run || !outdated(store, run.signature, resultSignature(store, run.node))) return ''
  return run.node ? tr('配置已变化，结果可能已过期') : tr('出口已变化，结果可能已过期')
})

/** The service check of the same target; this dialog gives way to it. */
function openServiceCheck() {
  if (props.embedded) {
    emit('openServiceCheck')
    return
  }
  const node = target.value
  const label = targetLabel.value ?? node
  emit('close')
  store.openNetworkCheck('services', node ? { nodes: [node], label } : undefined)
}

/** The source did not deliver: offer another one right there. */
const failure = computed(() => {
  const ended = session.outcome
  if (!ended || status.value?.id === 'cancelled') return null
  const download = ended.run?.result.download_error ?? null
  const reason = ended.error ?? download
  if (reason === null) return null
  const probe = Boolean(ended.plan.node) && /允许按节点检测|per-node checks/i.test(reason)
  return {
    text: ended.error === null ? null : tr('测速失败：{0}', { 0: failureText(reason) }),
    probe,
    other: probe ? null : BANDWIDTH_TEST_SOURCES.find((source) => source.id !== ended.plan.source_id) ?? null,
  }
})
function retryWith(id: string) {
  sourceId.value = id
  void start()
  focusStart()
}
function focusStart() {
  void nextTick(() => root.value?.querySelector<HTMLElement>('[data-page-home]')?.focus({ preventScroll: true }))
}
const startLabel = computed(() => {
  if (session.stopping) return tr('正在取消…')
  if (running.value) return tr('取消测速')
  if (status.value?.id === 'failed') return tr('重试')
  return session.outcome ? tr('重新测速') : tr('开始测速')
})

/** Phase changes and the outcome; never the running rate. */
const announcement = computed(() => {
  if (running.value) return phaseText.value
  const ended = session.outcome
  if (!ended) return ''
  if (ended.disconnected) return tr('连接已断开，测速已停止')
  if (!ended.run) return ended.error === null ? tr('已取消') : tr('测速失败：{0}', { 0: failureText(ended.error) })
  const rates = (['download', 'upload'] as const).flatMap((kind) => {
    const { bps } = finalTransfer(kind, ended.run!, ended.run!.result)
    return bps === null ? [] : [`${kind === 'download' ? tr('下载') : tr('上传')} ${rateText(bps, unit.value)}`]
  })
  return [status.value?.text, ...rates].join(' · ')
})

function copyRun(run: BandwidthRun) {
  void store.copyText(runReport(run, unit.value), tr('已复制测速结果'))
}

// ── History pages ──
type Page = { kind: 'history' } | { kind: 'entry'; id: string } | { kind: 'compare'; ids: [string, string] }
const selecting = ref(false)
const confirmingClear = ref(false)
const pages = useDialogPages<Page>(root, () => {
  if (!selecting.value) return false
  selecting.value = false
  return true
})
const page = computed(() => pages.stack.value.at(-1)?.page ?? null)
const find = (id: string) => history.value.find((entry) => entry.id === id) ?? null
const entry = computed(() => (page.value?.kind === 'entry' ? find(page.value.id) : null))
const compared = computed(() => {
  if (page.value?.kind !== 'compare') return null
  const [before, after] = page.value.ids.map(find)
  return before && after ? { before, after } : null
})

/** Why a saved run cannot be repeated with one tap. */
function retestBlock(run: BandwidthHistoryEntry): string | null {
  if (nodeGone(run.node)) return tr('当前配置中没有这个节点，无法重测')
  if (run.source_id === 'custom') return null
  if (!BANDWIDTH_TEST_SOURCES.some((source) => source.id === run.source_id)) return tr('这个测速源已不可用，无法重测')
  if (!connected.value) return tr('还没有连接，连接后才能重测')
  if (run.node && !nodeProbe.value) return tr('重测指定节点需要先开启「允许按节点检测」')
  return null
}
async function retest(run: BandwidthHistoryEntry) {
  if (running.value || retestBlock(run)) return
  target.value = run.node ?? ''
  targetLabel.value = run.label
  sourceId.value = run.source_id
  if (bandwidthCapability(run.source_id).upload) items.value = run.download_only ? 'download' : 'both'
  if (byteOptions.value.some(({ id }) => id === String(run.max_bytes))) maxBytesKey.value = String(run.max_bytes)
  if (durationOptions.value.some(({ id }) => id === String(run.max_duration_ms))) maxDurationKey.value = String(run.max_duration_ms)
  pages.leaveAll()
  const body = root.value?.closest<HTMLElement>('.modal-body')
  if (body) body.scrollTop = 0
  if (run.source_id === 'custom') {
    customUrl.value = run.result.url
    urlError.value = null
    optionsOpen.value = true
    await nextTick()
    root.value?.querySelector<HTMLElement>('[data-testid="bandwidth-custom-url"]')?.focus()
    return
  }
  void start()
  focusStart()
}
function remove(id: string) {
  removeBandwidthResult(id)
  if (session.outcome?.id === id) session.outcome = null
  if (history.value.length) void pages.leave()
  else {
    pages.leaveAll()
    focusStart()
  }
}
function clearHistory() {
  confirmingClear.value = false
  bandwidthHistory.write([])
  if (session.outcome?.id) session.outcome = null
  pages.leaveAll()
  focusStart()
}
</script>

<template>
  <PanelShell>
    <div ref="root" class="bandwidth" data-testid="bandwidth-test-dialog">
      <p class="sr-only" role="status" data-testid="bandwidth-announcement">{{ announcement }}</p>

      <div v-show="!page" class="bw-page">
        <Segmented
          v-model="mode"
          :options="modeOptions"
          size="sm"
          block
          :label="bi('测速模式', 'Test Mode')"
          data-testid="bandwidth-mode"
        />

        <!-- ═══════════════════ Batch Node Queue Mode (R10) ═══════════════════ -->
        <template v-if="mode === 'batch'">
          <div class="bw-batch" data-testid="bandwidth-batch-panel">
            <div class="bw-batch-toolbar">
              <SelectField
                v-if="selectableGroups.length"
                :model-value="batchGroupFilter"
                :options="batchGroupOptions"
                :sheet="compact"
                size="sm"
                :disabled="session.batchRunning"
                :label="tr('按代理组填充')"
                data-testid="bandwidth-batch-group"
                @update:model-value="pickBatchGroup"
              />
              <span class="small muted grow" data-testid="bandwidth-batch-count">
                {{ tr('已选 {0} 个节点', { 0: selectedBatchNodes.length }) }}
              </span>
              <Segmented v-model="unit" :options="unitOptions" :label="tr('速率单位')" size="sm" data-testid="bandwidth-batch-unit" />
            </div>

            <div v-if="!session.batchRunning && selectableNodeList.length" class="bw-batch-picker" data-testid="bandwidth-batch-picker">
              <button
                v-for="name in selectableNodeList"
                :key="name"
                type="button"
                class="chip-btn bw-batch-chip"
                :class="{ active: selectedBatchNodes.includes(name) }"
                :aria-pressed="selectedBatchNodes.includes(name)"
                :data-node="name"
                @click="toggleBatchNode(name)"
              >
                <Icon v-if="selectedBatchNodes.includes(name)" name="check" :size="12" />
                <span class="ellipsis">{{ name }}</span>
              </button>
            </div>

            <div v-if="!connected" class="bw-blocker" data-testid="bandwidth-batch-offline">
              <span class="small">{{ tr('还没有连接，连接后才能批量测速') }}</span>
              <button type="button" class="btn primary sm" :disabled="store.connecting.value" @click="store.connect()">
                {{ tr('立即连接') }}
              </button>
            </div>

            <div v-else-if="!nodeProbe" class="bw-blocker" data-testid="bandwidth-batch-probe">
              <span class="small">{{ tr('批量测速需要开启「允许按节点检测」，开启后不会改变当前选中节点') }}</span>
              <button
                type="button"
                class="btn primary sm"
                :disabled="enablingProbe"
                data-testid="bandwidth-batch-enable-probe"
                @click="enableNodeProbeInPlace('batch')"
              >
                <span v-if="enablingProbe" class="spinner xs" aria-hidden="true" />
                {{ tr('开启节点探针并继续') }}
              </button>
            </div>

            <div class="bw-batch-actions">
              <button
                v-if="!session.batchRunning"
                type="button"
                class="btn primary"
                :disabled="!connected || !selectedBatchNodes.length || enablingProbe"
                data-testid="bandwidth-batch-start"
                @click="startBatch"
              >
                <Icon name="play" :size="14" />{{ tr('开始批量测速') }}
              </button>
              <template v-else>
                <button
                  type="button"
                  class="btn"
                  :disabled="session.batchStopping"
                  data-testid="bandwidth-batch-cancel"
                  @click="stopBatch"
                >
                  <Icon name="stop" :size="14" />{{ session.batchStopping ? tr('正在取消…') : tr('取消队列') }}
                </button>
                <button
                  v-if="!embedded"
                  type="button"
                  class="btn ghost"
                  data-testid="bandwidth-background"
                  @click="continueInBackground"
                >
                  {{ tr('后台继续') }}
                </button>
              </template>
              <span class="small muted">
                {{ tr('单节点上限 {0} / {1} 秒 · 总上限 {2}', { 0: formatBytesCap(Number(batchMaxBytes)), 1: Number(batchMaxDuration) / 1000, 2: formatBytesCap(Number(batchTotalBudget)) }) }}
              </span>
            </div>

            <div v-if="session.batchProgress && (session.batchRunning || session.batchResult)" class="diag-progress" data-testid="bandwidth-batch-progress">
              <div class="diag-progress-meta">
                <span class="ellipsis">
                  <template v-if="session.batchRunning && session.batchProgress.current_node">
                    {{ tr('正在测速：{0}', { 0: session.batchProgress.current_node }) }}
                    <template v-if="session.batchProgress.current_bps > 0">
                      · {{ rateText(session.batchProgress.current_bps, unit) }}
                    </template>
                  </template>
                  <template v-else-if="session.batchResult?.cancelled">{{ tr('批量测速已取消') }}</template>
                  <template v-else-if="session.batchResult?.budget_exhausted">{{ tr('已达总流量上限，其余节点已跳过') }}</template>
                  <template v-else>{{ tr('批量测速已完成') }}</template>
                </span>
                <span class="diag-progress-count">
                  {{ session.batchProgress.completed }} / {{ session.batchProgress.total }} · {{ formatBytes(session.batchProgress.total_bytes) }}
                </span>
              </div>
              <div class="diag-progress-track" role="progressbar" :aria-valuenow="batchPercent" aria-valuemin="0" aria-valuemax="100">
                <div class="diag-progress-fill" :style="{ width: `${batchPercent}%` }" />
              </div>
            </div>

            <p v-if="session.batchError" class="field-error small" role="alert" data-testid="bandwidth-batch-error">
              <Icon name="alert" :size="14" /><span>{{ session.batchError }}</span>
            </p>

            <table v-if="sortedBatchItems.length" class="report-table small bw-batch-table" data-testid="bandwidth-batch-results">
              <thead>
                <tr>
                  <th>{{ tr('节点') }}</th>
                  <th class="num">{{ tr('平均下行') }}</th>
                  <th class="num">{{ tr('峰值') }}</th>
                  <th class="num">{{ tr('延迟') }}</th>
                  <th class="num">{{ tr('操作') }}</th>
                </tr>
              </thead>
              <tbody>
                <tr v-for="item in sortedBatchItems" :key="item.node" data-testid="bandwidth-batch-row" :data-node="item.node">
                  <td class="ellipsis">{{ item.node }}</td>
                  <td class="mono num">{{ item.status === 'done' ? rateText(item.avg_bps, unit) : batchStatusLabel(item.status) }}</td>
                  <td class="mono num">{{ item.status === 'done' ? rateText(item.peak_bps, unit) : '—' }}</td>
                  <td class="mono num">{{ item.idle_latency_ms != null ? `${Math.round(item.idle_latency_ms)} ms` : '—' }}</td>
                  <td class="num">
                    <button
                      v-if="item.status === 'done'"
                      type="button"
                      class="link-btn small"
                      data-testid="bandwidth-batch-select"
                      @click="selectBatchWinner(item.node)"
                    >{{ tr('选用') }}</button>
                    <span v-else class="muted small">{{ item.error ? tr(item.error) : '' }}</span>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </template>

        <!-- ═══════════════════ Single Target Mode ═══════════════════ -->
        <template v-else>
          <div class="bw-launch">
            <div class="bw-target" data-testid="bandwidth-target">
              <span class="small muted">{{ tr('测速目标') }}</span>
              <SelectField
                :model-value="target"
                :options="targetOptions"
                :label="tr('测速目标')"
                :sheet="compact"
                :disabled="running"
                data-testid="bandwidth-target-select"
                @update:model-value="chooseTarget"
              />
            </div>
            <div class="bw-launch-btns">
              <!-- One button for both, so the keyboard focus stays on it. -->
              <button
                v-if="!blocker || running"
                type="button"
                class="btn bw-start"
                :class="{ primary: !running }"
                :disabled="session.stopping"
                data-page-home
                :data-testid="running ? 'bandwidth-stop' : 'bandwidth-start'"
                @click="running ? stop() : start()"
              >
                <Icon :name="running ? 'stop' : 'play'" :size="14" />{{ startLabel }}
              </button>
              <button
                v-if="running && !embedded"
                type="button"
                class="btn ghost"
                data-testid="bandwidth-background"
                @click="continueInBackground"
              >
                {{ tr('后台继续') }}
              </button>
            </div>
            <p v-if="!blocker || running" class="bw-cost small muted" data-testid="bandwidth-cost">{{ cost }}</p>
          </div>

          <div v-if="blocker && !running" class="bw-blocker" :data-testid="`bandwidth-${blocker.id}`">
            <span class="small">{{ blocker.text }}</span>
            <button
              type="button"
              class="btn primary"
              :disabled="(blocker.id === 'offline' && store.connecting.value) || enablingProbe"
              data-page-home
              data-testid="bandwidth-resolve"
              @click="resolveBlocker"
            >
              <span v-if="(blocker.id === 'offline' && store.connecting.value) || enablingProbe" class="spinner xs" aria-hidden="true" />{{ blocker.action }}
            </button>
          </div>

          <section v-if="shownPlan" class="bw-result" :aria-label="tr('测速结果')" data-testid="bandwidth-result">
            <header class="bw-result-head">
              <div class="bw-result-state">
                <span v-if="running" class="bw-phase" data-testid="bandwidth-phase"><span class="spinner xs" aria-hidden="true" />{{ phaseText }}</span>
                <span v-else-if="status" :class="['warn', 'danger'].includes(status.tone) ? ['tag', status.tone] : 'plain-tag'" data-testid="bandwidth-status" :data-state="status.id">{{ status.text }}</span>
                <span class="small muted" data-testid="bandwidth-result-meta">{{ shownMeta }}<span v-if="shownStale" class="netcheck-stale" data-testid="bandwidth-stale"> · {{ shownStale }}</span></span>
              </div>
              <div class="bw-result-tools">
                <button v-if="!running && shownRun" type="button" class="icon-btn" :aria-label="tr('复制结果')" :title="tr('复制结果')" data-testid="bandwidth-copy" @click="copyRun(shownRun)">
                  <Icon name="copy" :size="15" />
                </button>
                <Segmented v-if="running || shownRun" v-model="unit" :options="unitOptions" :label="tr('速率单位')" size="sm" data-testid="bandwidth-unit" />
              </div>
            </header>

            <div v-if="running" class="diag-progress-track" role="progressbar" :aria-label="tr('测速进度')" :aria-valuenow="percent" aria-valuemin="0" aria-valuemax="100">
              <div class="diag-progress-fill" :style="{ width: `${percent}%` }" />
            </div>

            <p v-if="!running && session.outcome?.disconnected" class="bw-note small" data-testid="bandwidth-disconnected">
              <Icon name="info" :size="14" /><span>{{ tr('连接已断开，测速已停止') }}</span>
            </p>
            <div v-if="!running && failure" class="bw-failure small" data-testid="bandwidth-failure">
              <p v-if="failure.text" class="bw-note error" data-testid="bandwidth-error"><Icon name="alert" :size="14" /><span>{{ failure.text }}</span></p>
              <button v-if="failure.probe" type="button" class="btn sm" @click="openProbeSetting">{{ tr('打开设置') }}</button>
              <button v-else-if="failure.other && !blocker" type="button" class="btn sm" data-testid="bandwidth-switch-source" @click="retryWith(failure.other.id)">
                {{ tr('改用 {0} 重试', { 0: failure.other.name }) }}
              </button>
            </div>

            <BandwidthFiguresPanel v-if="running || shownRun" :plan="shownPlan" :run="running ? null : shownRun" :progress="session.progress" :unit="unit">
              <RateCurve
                v-if="running || (session.outcome && (session.samples.download.length || session.samples.upload.length))"
                :download="session.samples.download"
                :upload="plansUpload(shownPlan) ? session.samples.upload : null"
                :running="running"
              />
            </BandwidthFiguresPanel>
          </section>

          <div class="bw-more">
            <button
              type="button"
              class="bw-row"
              :aria-expanded="optionsOpen"
              :disabled="running"
              data-testid="bandwidth-options-toggle"
              @click="optionsOpen = !optionsOpen"
            >
              <span>{{ tr('测速选项') }}</span>
              <span v-if="!optionsOpen" class="small muted bw-row-value" data-testid="bandwidth-options-summary">{{ optionsSummary }}</span>
              <Icon name="chevron-down" :size="15" :class="{ flipped: optionsOpen }" />
            </button>
            <div v-if="optionsOpen" class="bw-options" data-testid="bandwidth-options">
              <div class="bw-field">
                <span class="small muted">{{ tr('测速源') }}</span>
                <Segmented v-model="sourceId" :options="sourceOptions" size="sm" scrollable :label="tr('测速源')" data-testid="bandwidth-source" @update:model-value="urlError = null" />
                <template v-if="sourceId === 'custom'">
                  <input
                    v-model="customUrl"
                    class="input"
                    type="url"
                    spellcheck="false"
                    autocomplete="off"
                    placeholder="https://example.com/100mb.bin"
                    :aria-label="tr('自定义测速地址')"
                    :aria-invalid="Boolean(urlError)"
                    aria-describedby="bandwidth-url-note"
                    data-testid="bandwidth-custom-url"
                    @input="urlError = null"
                  />
                  <p v-if="urlError" id="bandwidth-url-note" class="field-error" role="alert" data-testid="bandwidth-url-error"><Icon name="alert" :size="13" /><span>{{ urlError }}</span></p>
                  <p v-else id="bandwidth-url-note" class="small muted">{{ tr('支持 HTTP 和 HTTPS，历史记录不保存地址参数') }}</p>
                </template>
              </div>
              <div v-if="capability.upload" class="bw-field">
                <span class="small muted">{{ tr('测速项目') }}</span>
                <Segmented v-model="items" :options="itemOptions" size="sm" :label="tr('测速项目')" data-testid="bandwidth-items" />
              </div>
              <div class="bw-field">
                <span class="small muted">{{ tr('流量上限') }}</span>
                <Segmented v-model="maxBytesKey" :options="byteOptions" size="sm" :label="tr('流量上限')" data-testid="bandwidth-max-bytes" />
              </div>
              <div class="bw-field">
                <span class="small muted">{{ tr('每阶段时长上限') }}</span>
                <Segmented v-model="maxDurationKey" :options="durationOptions" size="sm" :label="tr('每阶段时长上限')" data-testid="bandwidth-max-duration" />
              </div>
            </div>
            <button
              v-if="history.length"
              type="button"
              class="bw-row"
              :disabled="running"
              data-page-link="history"
              data-testid="bandwidth-open-history"
              @click="pages.open({ kind: 'history' }, 'history')"
            >
              <span>{{ tr('历史记录') }}</span>
              <span class="small muted bw-row-value">{{ history.length === 1 ? tr('1 条') : tr('{0} 条', { 0: history.length }) }}</span>
              <Icon name="chevron-right" :size="15" />
            </button>
            <button type="button" class="bw-row" :disabled="running" data-testid="bandwidth-open-check" @click="openServiceCheck">
              <span>{{ tr('服务可用性检测') }}</span>
              <span class="small muted bw-row-value ellipsis">{{ target ? targetLabel ?? target : tr('当前出口') }}</span>
              <Icon name="chevron-right" :size="15" />
            </button>
          </div>
        </template>
      </div>

      <BandwidthHistory
        v-if="page?.kind === 'history'"
        v-model:selecting="selecting"
        :entries="history"
        :unit="unit"
        @back="pages.back"
        @open="(item) => pages.open({ kind: 'entry', id: item.id }, item.id)"
        @compare="(a, b) => pages.open({ kind: 'compare', ids: [a.id, b.id] }, 'compare')"
        @clear="confirmingClear = true"
      />
      <BandwidthCompare v-else-if="compared" :before="compared.before" :after="compared.after" :unit="unit" @back="pages.back" />
      <section v-else-if="entry" class="bw-page" :aria-label="targetName(entry)" data-testid="bandwidth-entry">
        <PageHead :title="targetName(entry)" :subtitle="`${runTime(entry.at)} · ${sourceName(entry.source_id)}`" @back="pages.back">
          <span :class="['warn', 'danger'].includes(runStatus(entry).tone) ? ['tag', runStatus(entry).tone] : 'plain-tag'">{{ runStatus(entry).text }}</span>
        </PageHead>
        <BandwidthFiguresPanel :plan="entry" :run="entry" :progress="null" :unit="unit" />
        <p v-if="retestBlock(entry)" id="bandwidth-retest-note" class="bw-note small muted" data-testid="bandwidth-retest-note">
          <Icon name="info" :size="14" /><span>{{ retestBlock(entry) }}</span>
        </p>
        <p v-else-if="entry.source_id === 'custom'" id="bandwidth-retest-note" class="bw-note small muted" data-testid="bandwidth-retest-note">
          <Icon name="info" :size="14" /><span>{{ tr('历史不保存地址中的参数，不能直接重测；请核对地址后再开始') }}</span>
        </p>
        <div class="bw-entry-actions">
          <button type="button" class="btn primary" :disabled="Boolean(retestBlock(entry))" aria-describedby="bandwidth-retest-note" data-testid="bandwidth-retest" @click="retest(entry)">
            {{ entry.source_id === 'custom' ? tr('填入地址') : tr('重测') }}
          </button>
          <button type="button" class="btn" data-testid="bandwidth-entry-copy" @click="copyRun(entry)"><Icon name="copy" :size="14" />{{ tr('复制') }}</button>
          <button type="button" class="btn ghost" data-testid="bandwidth-entry-delete" @click="remove(entry.id)"><Icon name="trash" :size="14" />{{ tr('删除') }}</button>
        </div>
      </section>
    </div>
  </PanelShell>

  <Modal :open="confirmingClear" :title="tr('清空测速历史')" @close="confirmingClear = false">
    <p class="small">{{ tr('将删除本机保存的全部测速结果，无法恢复。') }}</p>
    <template #footer>
      <button type="button" class="btn ghost" @click="confirmingClear = false">{{ tr('取消') }}</button>
      <button type="button" class="btn danger" data-testid="bandwidth-clear-confirm" @click="clearHistory">{{ tr('清空') }}</button>
    </template>
  </Modal>
</template>

<style scoped>
/* The dialog is the measure, not the window. */
.bandwidth {
  container: bandwidth / inline-size;
  min-width: 0;
}

.bw-page {
  display: flex;
  flex-direction: column;
  gap: 14px;
  min-width: 0;
}

.bandwidth p {
  margin: 0;
}

.bw-launch {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 10px;
}

.bw-launch-btns {
  display: flex;
  align-items: center;
  gap: 8px;
}

.bw-target {
  display: flex;
  flex-direction: column;
  gap: 5px;
  min-width: 0;
}

.bw-target .select-trigger {
  width: 100%;
}

.bw-start,
.bw-blocker .btn {
  min-height: var(--touch-min);
}

.bw-blocker {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding: 12px 14px;
  border-radius: var(--radius-card);
  background: var(--surface-2);
}

.bw-batch {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.bw-batch-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
}

.bw-batch-picker {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  max-height: 156px;
  overflow-y: auto;
  padding: 2px 0;
}

.bw-batch-chip {
  max-width: 240px;
}

.bw-batch-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 10px;
}

.bw-batch-table {
  width: 100%;
}

.bw-result {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.bw-result-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 10px;
}

.bw-result-state {
  display: flex;
  flex: 1;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px 8px;
  min-width: 0;
  min-height: var(--segment-h-sm);
  overflow-wrap: anywhere;
}

.bw-phase {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: var(--text-md);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.bw-result-tools {
  display: flex;
  flex: none;
  align-items: center;
  gap: 4px;
}

.bw-note {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  overflow-wrap: anywhere;
}

.bw-note > .icon {
  flex: none;
  margin-top: 2px;
}

.bw-note.error {
  color: var(--poor-ink);
}

.bw-failure {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
}

.bw-row {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  min-height: var(--touch-min);
  padding: 10px 0;
  border-radius: var(--radius-control);
  font-size: var(--text-md);
  text-align: left;
}

.bw-row:hover:not(:disabled) {
  background: var(--hover);
}

.bw-row:focus-visible {
  outline-offset: -2px;
}

.bw-row:disabled {
  opacity: 0.55;
}

.bw-row > :first-child {
  flex: none;
}

.bw-row > .icon {
  flex: none;
  margin-left: auto;
  color: var(--text-3);
}

.bw-row > .icon.flipped {
  transform: rotate(180deg);
}

.bw-row-value {
  flex: 1;
  min-width: 0;
  text-align: right;
}

.bw-options {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 14px;
  padding: 4px 0 14px;
}

.bw-field {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  gap: 6px;
  min-width: 0;
}

.bw-field .input {
  width: 100%;
}

.bw-entry-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}

@container bandwidth (min-width: 560px) {
  .bw-launch {
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: end;
  }

  .bw-target:only-child {
    grid-column: 1 / -1;
  }

  .bw-start {
    min-width: 128px;
    min-height: var(--input-h);
  }

  .bw-cost {
    grid-column: 1 / -1;
  }

  .bw-blocker {
    flex-direction: row;
    align-items: center;
    justify-content: space-between;
  }

  .bw-blocker .btn {
    flex: none;
    min-height: var(--control-h);
  }

  .bw-options {
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 14px 24px;
  }

  .bw-options > :first-child {
    grid-column: 1 / -1;
    width: 100%;
  }
}
</style>

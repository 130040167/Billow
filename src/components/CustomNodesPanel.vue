<script lang="ts">
/**
 * Edge of a card a dragged one lands on: past the target when it moves forward, before it when it
 * moves back. One-column grids draw the mark above or below instead of beside the card.
 */
export function dropMark(event: DragEvent, ids: readonly string[], source: string | null, target: string): string {
  const from = source ? ids.indexOf(source) : -1
  const to = ids.indexOf(target)
  if (from < 0 || to < 0 || from === to) return ''
  const grid = (event.currentTarget as HTMLElement | null)?.parentElement
  const columns = grid ? getComputedStyle(grid).gridTemplateColumns.split(' ').length : 1
  return `${from < to ? 'drop-after' : 'drop-before'}${columns > 1 ? '' : ' drop-stacked'}`
}
</script>

<script setup lang="ts">
import { computed, defineAsyncComponent, ref, watch } from 'vue'
import { parseTailscaleNodeMeta, type TailscaleNodeMeta } from '../lib/customNodeForm'
import { useWindowedRows } from '../lib/ui/windowedRows'
import { delayTone } from '../lib/format'
import { t, tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import type { CustomNode, CustomNodeDelayResult, DialerTarget, LandingRule, TailscaleStatus } from '../lib/types'
import Icon from './Icon.vue'
import Menu, { type MenuItem } from './Menu.vue'
import Modal from './Modal.vue'
import { nodeNameTails, splitNodeName } from '../lib/ui/nodeName'
import NodeNameParts from './NodeNameParts.vue'
import Toggle from './Toggle.vue'

const props = defineProps<{ compact?: boolean; actionsHost?: HTMLElement | null }>()

const emit = defineEmits<{
  openImport: [initialText?: string]
  openAdd: []
  openEdit: [node: CustomNode]
  openRules: []
}>()

const store = useStore()
const customNodes = computed(() => store.customNodes.value)
const nodes = computed(() => customNodes.value.nodes)
const nodesById = computed(() => new Map(nodes.value.map((node) => [node.id, node])))
const enabledCount = computed(() => store.enabledCustomNodes.value.length)
const disabledCount = computed(() => nodes.value.length - enabledCount.value)
const totalChainedCount = computed(() => nodes.value.filter((n) => n.dialer.kind !== 'direct').length)
const warnings = computed(() => store.customNodesWarnings.value)
const activeRuleCount = computed(() =>
  customNodes.value.rules_enabled ? customNodes.value.rules.filter((rule) => rule.enabled).length : 0,
)
const hasSubscription = computed(() => store.snapshot.value.profiles.length > 0 && !store.customProfileActive.value)
const overlayPaused = computed(() => hasSubscription.value && !customNodes.value.overlay_enabled)

const deleting = ref<CustomNode | null>(null)
const disabling = ref<CustomNode | null>(null)
const directConfirming = ref<CustomNode | null>(null)
const disableFeatureConfirm = ref(false)
const NodeShareModal = defineAsyncComponent(() => import('./NodeShareModal.vue'))
const shareMounted = ref(false)
const sharingNode = ref<CustomNode | null>(null)
const moreOpen = ref(false)
const nodeMenuFor = ref<string | null>(null)
const query = ref('')
type RouteFilter = 'all' | 'chain' | 'direct' | 'disabled'
const routeFilter = ref<RouteFilter>('all')
const sortBy = ref<'default' | 'delay'>('default')
const REORDER_MIME = 'application/x-billow-reorder'

const batchMode = ref(false)
const selectedIds = ref<Set<string>>(new Set())
const batchBusy = ref(false)
const batchDeleteConfirm = ref(false)
const draggingNodeId = ref<string | null>(null)
const dragOverNodeId = ref<string | null>(null)
const dropClass = ref('')

const canReorder = computed(
  () =>
    nodes.value.length > 1 &&
    sortBy.value === 'default' &&
    routeFilter.value === 'all' &&
    !query.value.trim(),
)

async function moveCustomNode(index: number, delta: -1 | 1) {
  if (!canReorder.value || store.busy['reorder:customNodes']) return
  const ids = nodes.value.map((n) => n.id)
  const nextIndex = index + delta
  if (nextIndex < 0 || nextIndex >= ids.length) return
  const [moved] = ids.splice(index, 1)
  ids.splice(nextIndex, 0, moved!)
  await store.reorderCustomNodes(ids)
}

function isNodeReorderDrag(event: DragEvent): boolean {
  if (draggingNodeId.value !== null) return true
  const types = event.dataTransfer?.types
  if (!types) return false
  return Array.from(types).includes(REORDER_MIME)
}

function onNodeDragStart(event: DragEvent, id: string) {
  if (!canReorder.value) return
  draggingNodeId.value = id
  event.dataTransfer?.setData(REORDER_MIME, `custom-node:${id}`)
  if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move'
}

function onNodeDragOver(event: DragEvent, targetId: string) {
  if (!canReorder.value || !isNodeReorderDrag(event)) return
  event.preventDefault()
  event.stopPropagation()
  dragOverNodeId.value = targetId
  dropClass.value = dropMark(event, nodes.value.map((node) => node.id), draggingNodeId.value, targetId)
}

async function onNodeDrop(event: DragEvent, targetId: string) {
  if (!canReorder.value || !isNodeReorderDrag(event)) return
  event.preventDefault()
  event.stopPropagation()
  const payload = event.dataTransfer?.getData(REORDER_MIME) || ''
  const sourceId =
    draggingNodeId.value ||
    (payload.startsWith('custom-node:') ? payload.slice('custom-node:'.length) : '')
  draggingNodeId.value = null
  dragOverNodeId.value = null
  if (!sourceId || sourceId === targetId) return
  const ids = nodes.value.map((n) => n.id)
  const from = ids.indexOf(sourceId)
  const to = ids.indexOf(targetId)
  if (from < 0 || to < 0) return
  const [moved] = ids.splice(from, 1)
  ids.splice(to, 0, moved!)
  await store.reorderCustomNodes(ids)
}

function onNodeDragEnd() {
  draggingNodeId.value = null
  dragOverNodeId.value = null
}

const routeOptions = computed(() => {
  const options: { id: RouteFilter; label: string; count: number }[] = []
  const total = nodes.value.length
  const chained = totalChainedCount.value
  if (chained && chained < total) {
    options.push({ id: 'chain', label: tr('链式'), count: chained })
    options.push({ id: 'direct', label: tr('直连'), count: total - chained })
  }
  if (disabledCount.value && disabledCount.value < total) {
    options.push({ id: 'disabled', label: tr('已停用'), count: disabledCount.value })
  }
  if (options.length) options.unshift({ id: 'all', label: tr('全部'), count: total })
  return options
})

const viewOpen = ref(false)
const viewAnchor = ref<HTMLElement | null>(null)
/** Filters that narrow the list, then the order: one menu instead of a row of chips. */
const viewItems = computed<MenuItem[]>(() => [
  ...routeOptions.value.map((option, index) => ({
    id: `filter:${option.id}`,
    label: option.label,
    badge: option.count,
    checked: routeFilter.value === option.id,
    exclusive: true,
    groupLabel: index === 0 ? tr('筛选') : undefined,
    testId: `custom-filter-${option.id}`,
  })),
  {
    id: 'sort',
    label: tr('按延迟排序'),
    checked: sortBy.value === 'delay',
    groupLabel: routeOptions.value.length ? tr('排序') : undefined,
    testId: 'custom-nodes-sort',
  },
])
const showOverlayRow = computed(() => !props.compact || store.customProfileActive.value || overlayPaused.value)
const showFilterBar = computed(() => nodes.value.length >= 2 || Boolean(query.value) || routeFilter.value !== 'all')
const viewState = computed(() => [
  routeFilter.value === 'all' ? '' : routeOptions.value.find((option) => option.id === routeFilter.value)?.label ?? '',
  sortBy.value === 'delay' ? tr('按延迟') : '',
].filter(Boolean).join(' · '))

function onViewSelect(item: MenuItem) {
  viewOpen.value = false
  if (item.id === 'sort') sortBy.value = sortBy.value === 'delay' ? 'default' : 'delay'
  else routeFilter.value = item.id.slice('filter:'.length) as RouteFilter
}

watch(routeOptions, (options) => {
  if (!options.some((option) => option.id === routeFilter.value)) routeFilter.value = 'all'
})

watch(nodes, (list) => {
  const valid = new Set(list.map((n) => n.id))
  const next = new Set([...selectedIds.value].filter((id) => valid.has(id)))
  if (next.size !== selectedIds.value.size) selectedIds.value = next
  if (list.length === 0) batchMode.value = false
})

const kernelConnected = computed(() => store.connected.value && store.snapshot.value.kernel_running)
const isRustEngine = computed(() => (store.snapshot.value.running_engine ?? store.displayedKernel.value.id) === 'rust')

function isTailscaleNode(node: CustomNode): boolean {
  return node.protocol.toLowerCase() === 'tailscale'
}

const tailscaleMetaById = computed(() => {
  const map = new Map<string, TailscaleNodeMeta>()
  for (const node of nodes.value) {
    if (isTailscaleNode(node)) {
      map.set(node.id, parseTailscaleNodeMeta(node.raw_yaml, node.name))
    }
  }
  return map
})

const activeTailscaleNames = computed(() => {
  if (!kernelConnected.value || !isRustEngine.value || overlayPaused.value) return []
  return nodes.value
    .filter((node) => node.enabled && isTailscaleNode(node))
    .map((node) => node.name)
})

// On-demand single read when Rust kernel is running; never polls in the background (R7).
watch(
  activeTailscaleNames,
  (names) => {
    for (const name of names) {
      if (store.tailscaleStatuses.value[name]) continue
      void store.tailscaleStatus(name).catch(() => undefined)
    }
  },
  { immediate: true },
)

function tailscaleSummary(node: CustomNode): string {
  const meta = tailscaleMetaById.value.get(node.id)
  if (!meta) return ''
  const parts: string[] = []
  if (meta.hostname) parts.push(meta.hostname)
  if (meta.controlHost) parts.push(meta.controlHost)
  return parts.join(' · ')
}

function tailscaleBadge(node: CustomNode): { label: string; tone: string } | null {
  if (!isTailscaleNode(node) || !node.enabled) return null
  const live: TailscaleStatus | undefined =
    kernelConnected.value && isRustEngine.value ? store.tailscaleStatuses.value[node.name] : undefined
  if (live) {
    switch (live.phase) {
      case 'online':
        return { label: tr('已在线'), tone: 'good' }
      case 'pending_auth':
        return { label: tr('待授权'), tone: 'fair' }
      case 'unregistered':
        return { label: tr('未授权'), tone: 'fair' }
      case 'authorized':
        return { label: tr('已授权待连接'), tone: 'info' }
      case 'idle':
        return { label: tr('待连接'), tone: 'neutral' }
      case 'connecting':
        return { label: tr('连接中'), tone: 'info' }
      case 'key_expired':
        return { label: tr('密钥过期'), tone: 'poor' }
      case 'error':
        return { label: tr('状态异常'), tone: 'poor' }
      default:
        break
    }
  }
  const meta = tailscaleMetaById.value.get(node.id)
  return {
    label: meta?.hasAuthKey ? tr('密钥认证') : tr('浏览器授权'),
    tone: 'neutral',
  }
}

/** Sign-in and errors keep the way to the workspace in sight. */
function needsTailscale(state: { tone: string } | null): boolean {
  return state?.tone === 'fair' || state?.tone === 'poor'
}

function openTailscaleWorkspace() {
  store.openSettings('tailscale', 'tailscale')
}

function nodeDelay(nodeId: string): CustomNodeDelayResult | null {
  return store.customNodeDelays.value[nodeId] ?? null
}

function isTestingNode(nodeId: string): boolean {
  if (store.busy[`customNodes:test:${nodeId}`]) return true
  return Boolean(store.busy['customNodes:testAll'] && nodesById.value.get(nodeId)?.enabled)
}

function nodeDelayTone(result: CustomNodeDelayResult | null): string {
  return result ? delayTone(result.delay_ms, result.failed) : 'none'
}

function nodeDelayLabel(result: CustomNodeDelayResult | null): string {
  if (!result) return ''
  if (result.error) return props.compact ? tr('不可用') : tr('当前不可用')
  if (result.failed) return t('customNodes.timeout')
  return result.delay_ms != null ? `${result.delay_ms} ms` : ''
}

async function testSingleNode(node: CustomNode) {
  if (!kernelConnected.value) {
    store.toast(t('customNodes.connectFirst'), 'info')
    return
  }
  if (!node.enabled) {
    store.toast(tr('节点已停用，启用后才能测速'), 'info')
    return
  }
  await store.testCustomNode(node.id)
}

async function testAllNodes() {
  if (!kernelConnected.value) {
    store.toast(t('customNodes.connectFirst'), 'info')
    return
  }
  if (enabledCount.value === 0) {
    store.toast(tr('还没有启用的自建节点，请先导入或启用至少一个节点'), 'info')
    return
  }
  await store.testAllCustomNodes()
}

const moreItems = computed<MenuItem[]>(() => {
  const items: MenuItem[] = []
  if (props.compact) {
    items.push({
      id: 'test-all',
      label: store.busy['customNodes:testAll'] ? t('customNodes.testing') : t('customNodes.testAll'),
      icon: 'zap',
      disabled: Boolean(store.busy['customNodes:testAll']),
      reason: '',
      testId: 'test-all-custom-nodes',
    })
    if (hasSubscription.value) {
      items.push({
        id: 'overlay',
        label: t('customNodes.overlay'),
        icon: 'layers',
        checked: customNodes.value.overlay_enabled,
        disabled: Boolean(store.busy['customNodes:overlay']),
        reason: '',
        testId: 'menu-custom-overlay',
      })
    }
  }
  items.push(
    {
      id: 'add',
      label: tr('手动添加'),
      icon: 'plus',
      testId: 'open-custom-add',
    },
    {
      id: 'rules',
      label: tr('落地规则'),
      icon: 'route',
      badge: activeRuleCount.value > 0 ? activeRuleCount.value : undefined,
      testId: 'open-landing-rules',
    },
  )
  const hasBatch = nodes.value.length >= 2
  if (hasBatch) {
    items.push({
      id: 'batch',
      label: batchMode.value ? tr('退出批量管理') : tr('批量管理'),
      icon: 'list',
      checked: batchMode.value,
      divider: true,
      testId: 'custom-batch-toggle',
    })
  }
  if (store.snapshot.value.profiles.length > 0 && !store.customProfileActive.value) {
    items.push({
      id: 'standalone',
      label: tr('切换纯自建配置'),
      icon: 'zap',
      disabled: enabledCount.value === 0 || Boolean(store.busy['customNodes:useProfile']),
      divider: !hasBatch,
    })
  }
  items.push({
    id: 'disable-feature',
    label: tr('关闭自建节点'),
    icon: 'eye-off',
    danger: true,
  })
  return items
})

function onMoreSelect(item: MenuItem) {
  moreOpen.value = false
  if (item.id === 'test-all') {
    void testAllNodes()
  } else if (item.id === 'overlay') {
    void toggleOverlay(!customNodes.value.overlay_enabled)
  } else if (item.id === 'add') {
    emit('openAdd')
  } else if (item.id === 'rules') {
    emit('openRules')
  } else if (item.id === 'batch') {
    toggleBatchMode()
  } else if (item.id === 'standalone') {
    void activateCustomProfile()
  } else if (item.id === 'disable-feature') {
    disableFeatureConfirm.value = true
  }
}

function closeNodeMenu(restoreFocus = false) {
  const id = nodeMenuFor.value
  if (restoreFocus && id) {
    document.querySelector<HTMLElement>(`[data-testid="custom-node-more-${id}"]`)?.focus({ preventScroll: true })
  }
  nodeMenuFor.value = null
}

function canToggleChain(node: CustomNode): boolean {
  return hasSubscription.value && node.enabled
}

function chainLabel(node: CustomNode): string {
  return node.dialer.kind === 'direct' ? tr('改链式') : tr('改直连')
}

function nodeMenuItems(node: CustomNode, index: number): MenuItem[] {
  const items: MenuItem[] = [
    {
      id: 'test',
      label: t('customNodes.test'),
      icon: 'zap',
      disabled: isTestingNode(node.id),
      reason: '',
      testId: `menu-test-custom-node-${node.id}`,
    },
    ...(canToggleChain(node)
      ? [
          {
            id: 'chain',
            label: chainLabel(node),
            icon: 'route',
            disabled: Boolean(store.busy['customNodes:save']),
            reason: '',
            testId: `menu-chain-custom-node-${node.id}`,
          } satisfies MenuItem,
        ]
      : []),
    {
      id: 'edit',
      label: tr('编辑'),
      icon: 'edit',
      divider: true,
      testId: `edit-custom-node-${node.id}`,
    },
    ...(isTailscaleNode(node)
      ? [
          {
            id: 'tailscale-workspace',
            label: tr('打开 Tailscale 工作区'),
            icon: 'network',
            testId: `menu-tailscale-workspace-${node.id}`,
          } satisfies MenuItem,
        ]
      : []),
    {
      id: 'share',
      label: t('customNodes.share'),
      icon: 'external',
      testId: `share-custom-node-${node.id}`,
    },
  ]
  if (canReorder.value && !batchMode.value) {
    items.push(
      {
        id: 'move-up',
        label: tr('上移'),
        icon: 'up',
        disabled: index === 0 || Boolean(store.busy['reorder:customNodes']),
        divider: true,
        testId: `move-custom-node-up-${node.id}`,
      },
      {
        id: 'move-down',
        label: tr('下移'),
        icon: 'down',
        disabled: index === filteredNodes.value.length - 1 || Boolean(store.busy['reorder:customNodes']),
        testId: `move-custom-node-down-${node.id}`,
      },
    )
  }
  items.push({
    id: 'delete',
    label: tr('删除'),
    icon: 'trash',
    danger: true,
    testId: `delete-custom-node-${node.id}`,
  })
  return items
}

function onNodeMenuSelect(node: CustomNode, index: number, item: MenuItem) {
  nodeMenuFor.value = null
  if (item.id === 'test') {
    void testSingleNode(node)
  } else if (item.id === 'chain') {
    void quickToggleChain(node)
  } else if (item.id === 'edit') {
    emit('openEdit', node)
  } else if (item.id === 'tailscale-workspace') {
    openTailscaleWorkspace()
  } else if (item.id === 'share') {
    shareMounted.value = true
    sharingNode.value = node
  } else if (item.id === 'move-up') {
    void moveCustomNode(index, -1)
  } else if (item.id === 'move-down') {
    void moveCustomNode(index, 1)
  } else if (item.id === 'delete') {
    deleting.value = node
  }
}

function confirmDisableFeature() {
  disableFeatureConfirm.value = false
  void store.setCustomNodesFeatureEnabled(false)
}

function toggleBatchMode() {
  batchMode.value = !batchMode.value
  if (!batchMode.value) selectedIds.value = new Set()
}

function toggleSelectNode(id: string) {
  const next = new Set(selectedIds.value)
  if (next.has(id)) next.delete(id)
  else next.add(id)
  selectedIds.value = next
}

const allVisibleSelected = computed(
  () => filteredNodes.value.length > 0 && filteredNodes.value.every((n) => selectedIds.value.has(n.id)),
)

function toggleSelectAllVisible() {
  const next = new Set(selectedIds.value)
  if (allVisibleSelected.value) {
    filteredNodes.value.forEach((n) => next.delete(n.id))
  } else {
    filteredNodes.value.forEach((n) => next.add(n.id))
  }
  selectedIds.value = next
}

const selectedNodes = computed(() => nodes.value.filter((n) => selectedIds.value.has(n.id)))

async function runBatchEnable(enable: boolean) {
  if (batchBusy.value) return
  const targets = selectedNodes.value.filter((n) => n.enabled !== enable)
  if (!targets.length) return
  batchBusy.value = true
  let ok = 0
  try {
    for (const node of targets) {
      const res = await store.setCustomNodeEnabled(node.id, enable)
      if (res) ok++
    }
    if (ok > 0) {
      store.toast(
        enable ? tr('已启用 {0} 个自建节点', { 0: ok }) : tr('已停用 {0} 个自建节点', { 0: ok }),
        'success',
      )
    }
  } finally {
    batchBusy.value = false
  }
}

const batchDeleteImpact = computed(() => {
  const deletingSet = selectedIds.value
  const chainedNodes = nodes.value.filter(
    (item) => !deletingSet.has(item.id) && item.dialer.kind === 'custom_node' && deletingSet.has(item.dialer.id),
  )
  const landingRules = customNodes.value.rules
    .filter((rule) => rule.target.kind === 'custom_node' && deletingSet.has(rule.target.id))
    .map(describeRule)
  return { chainedNodes, landingRules }
})

async function confirmBatchDelete() {
  if (batchBusy.value) return
  const targets = [...selectedNodes.value]
  if (!targets.length) {
    batchDeleteConfirm.value = false
    return
  }
  batchBusy.value = true
  let deleted = 0
  try {
    for (const node of targets) {
      const res = await store.deleteCustomNode(node.id)
      if (res) deleted++
    }
    batchDeleteConfirm.value = false
    selectedIds.value = new Set()
    if (nodes.value.length < 2) batchMode.value = false
    if (deleted > 0) {
      store.toast(tr('已删除 {0} 个自建节点', { 0: deleted }), 'success')
    }
  } finally {
    batchBusy.value = false
  }
}

const rulesByNode = computed(() => {
  const byId = new Map<string, string[]>()
  if (!customNodes.value.rules_enabled) return byId
  for (const rule of customNodes.value.rules) {
    if (!rule.enabled || rule.target.kind !== 'custom_node') continue
    const labels = byId.get(rule.target.id) ?? []
    labels.push(describeRule(rule))
    byId.set(rule.target.id, labels)
  }
  return byId
})

function rulesForNode(nodeId: string): string[] {
  return rulesByNode.value.get(nodeId) ?? []
}

function delaySortRank(nodeId: string): [number, number] {
  const result = nodeDelay(nodeId)
  if (!result) return [1, Number.MAX_SAFE_INTEGER]
  if (result.error || result.failed || result.delay_ms == null) return [2, Number.MAX_SAFE_INTEGER]
  return [0, result.delay_ms]
}

const filteredNodes = computed(() => {
  const needle = query.value.trim().toLowerCase()
  const list = nodes.value.filter((node) => {
    if (routeFilter.value === 'chain' && node.dialer.kind === 'direct') return false
    if (routeFilter.value === 'direct' && node.dialer.kind !== 'direct') return false
    if (routeFilter.value === 'disabled' && node.enabled) return false
    if (!needle) return true
    const endpoint = extractEndpoint(node.raw_yaml)
    const tsMeta = tailscaleMetaById.value.get(node.id)
    return (
      node.name.toLowerCase().includes(needle) ||
      node.protocol.toLowerCase().includes(needle) ||
      node.note.toLowerCase().includes(needle) ||
      (endpoint && endpoint.toLowerCase().includes(needle)) ||
      Boolean(tsMeta?.hostname.toLowerCase().includes(needle)) ||
      Boolean(tsMeta?.controlHost.toLowerCase().includes(needle))
    )
  })
  if (sortBy.value !== 'delay') return list
  return [...list].sort((a, b) => {
    const [rankA, msA] = delaySortRank(a.id)
    const [rankB, msB] = delaySortRank(b.id)
    return rankA - rankB || msA - msB
  })
})

const nodeGrid = ref<HTMLElement | null>(null)
const { rows: nodeRows, before, after, enabled: windowed, onTab } = useWindowedRows(filteredNodes, nodeGrid, {
  height: 96, gap: 12, grid: true, parent: '.main, .modal-body',
})

function extractEndpoint(rawYaml: string): string | null {
  let server = ''
  let port = ''
  for (const line of rawYaml.split(/\r?\n/)) {
    const trimmed = line.trim().replace(/^-\s+/, '')
    if (!trimmed || trimmed.startsWith('#')) continue
    const idx = trimmed.indexOf(':')
    if (idx <= 0) continue
    const key = trimmed.slice(0, idx).trim()
    const val = trimmed.slice(idx + 1).trim().replace(/^['"]|['"]$/g, '')
    if (key === 'server' && !server) server = val
    else if (key === 'port' && !port) port = val
    if (server && port) break
  }
  if (!server) return null
  return port ? `${server}:${port}` : server
}

function describeRule(rule: LandingRule): string {
  if (rule.rule.kind === 'preset') {
    const presetId = rule.rule.id
    const preset = store.landingPresets.value.find((item) => item.id === presetId)
    return preset?.label ?? presetId
  }
  return rule.rule.pattern
}

function affectedByNode(nodeId: string): { chainedNodes: CustomNode[]; landingRules: string[] } {
  const chainedNodes = nodes.value.filter(
    (item) => item.id !== nodeId && item.dialer.kind === 'custom_node' && item.dialer.id === nodeId,
  )
  const landingRules = customNodes.value.rules
    .filter((rule) => rule.target.kind === 'custom_node' && rule.target.id === nodeId)
    .map(describeRule)
  return { chainedNodes, landingRules }
}

const deleteImpact = computed(() => (deleting.value ? affectedByNode(deleting.value.id) : { chainedNodes: [], landingRules: [] }))
const disableImpact = computed(() => (disabling.value ? affectedByNode(disabling.value.id) : { chainedNodes: [], landingRules: [] }))

function dialerMeta(dialer: DialerTarget) {
  if (dialer.kind === 'direct') return { label: t('customNodes.dialer.direct') }
  if (dialer.kind === 'profile_group') {
    const label = dialer.group
      ? t('customNodes.dialer.profileGroupNamed', { group: dialer.group })
      : t('customNodes.dialer.profileGroup')
    return { label }
  }
  if (dialer.kind === 'fixed_proxy') {
    return { label: t('customNodes.dialer.fixedProxy', { name: dialer.name }) }
  }
  const target = nodesById.value.get(dialer.id)
  if (!target) {
    return { warning: tr('前置已删除'), label: tr('经自建节点「{0}」中转（已删除）', { 0: dialer.id }) }
  }
  return {
    warning: target.enabled ? undefined : tr('前置已停用'),
    label: t('customNodes.dialer.customNode', { name: target.name }),
  }
}

const nameTail = computed(() => nodeNameTails(nodes.value.map((node) => node.name)))
const visibleNodes = computed(() => nodeRows.value.map(({ item: node, index }) => ({
  node,
  index,
  nameParts: splitNodeName(node.name, nameTail.value(node.name, props.compact ? 6 : 10), query.value),
  route: dialerMeta(node.dialer),
  rules: rulesForNode(node.id),
  endpoint: tailscaleSummary(node) || extractEndpoint(node.raw_yaml),
  state: tailscaleBadge(node),
  testing: isTestingNode(node.id),
  delay: node.enabled ? nodeDelay(node.id) : null,
})))

async function applyQuickToggleChain(node: CustomNode, nextDialer: DialerTarget) {
  if (store.busy['customNodes:save']) return
  await store.saveCustomNode({
    id: node.id,
    name: node.name,
    enabled: node.enabled,
    note: node.note,
    dialer: nextDialer,
    raw_yaml: node.raw_yaml,
  })
}

async function quickToggleChain(node: CustomNode) {
  if (store.busy['customNodes:save']) return
  if (node.dialer.kind !== 'direct') {
    directConfirming.value = node
    return
  }
  await applyQuickToggleChain(node, { kind: 'profile_group', group: null })
}

async function confirmQuickDirect() {
  const target = directConfirming.value
  if (!target) return
  directConfirming.value = null
  await applyQuickToggleChain(target, { kind: 'direct' })
}

async function toggleOverlay(enabled: boolean) {
  await store.setCustomNodesOverlay(enabled)
}

async function toggleNode(node: CustomNode, enabled: boolean) {
  if (!enabled) {
    const impact = affectedByNode(node.id)
    if (impact.chainedNodes.length > 0 || impact.landingRules.length > 0) {
      disabling.value = node
      return
    }
  }
  await store.setCustomNodeEnabled(node.id, enabled)
}

async function confirmDisable() {
  const target = disabling.value
  if (!target) return
  await store.setCustomNodeEnabled(target.id, false)
  disabling.value = null
}

async function activateCustomProfile() {
  await store.useCustomProfile()
}

async function confirmDelete() {
  const target = deleting.value
  if (!target) return
  await store.deleteCustomNode(target.id)
  deleting.value = null
}
</script>

<template>
  <section
    class="custom-nodes-workspace"
    :class="{ 'is-compact': compact, 'standalone-active': store.customProfileActive.value }"
    data-testid="custom-nodes-panel"
  >
    <Teleport :to="actionsHost ?? 'body'" :disabled="!actionsHost">
      <div class="custom-hero-actions">
        <button
          v-if="!compact"
          type="button"
          class="btn ghost sm"
          :disabled="Boolean(store.busy['customNodes:testAll'])"
          :aria-busy="Boolean(store.busy['customNodes:testAll']) || undefined"
          :title="kernelConnected ? t('customNodes.testAll') : t('customNodes.connectFirst')"
          data-testid="test-all-custom-nodes"
          @click="testAllNodes"
        >
          <span v-if="store.busy['customNodes:testAll']" class="spinner xs" aria-hidden="true" />
          <Icon v-else name="zap" :size="15" />
          {{ store.busy['customNodes:testAll'] ? t('customNodes.testing') : t('customNodes.testAll') }}
        </button>
        <div class="menu-anchor" @keydown.esc.stop.prevent="moreOpen = false">
          <button
            type="button"
            class="icon-btn sm menu-trigger"
            :title="tr('更多操作')"
            :aria-label="tr('更多操作')"
            aria-haspopup="menu"
            :aria-expanded="moreOpen"
            data-testid="custom-nodes-more"
            @click="moreOpen = !moreOpen"
          >
            <Icon name="more" :size="compact ? 18 : 15" />
          </button>
          <Menu
            :open="moreOpen"
            :items="moreItems"
            :label="t('customNodes.title')"
            @select="onMoreSelect"
            @close="moreOpen = false"
          />
        </div>
        <button
          type="button"
          class="btn primary sm"
          :class="{ 'profiles-icon-action': compact }"
          :title="compact ? tr('导入链接') : undefined"
          :aria-label="compact ? tr('导入链接') : undefined"
          data-testid="open-custom-import"
          @click="emit('openImport')"
        >
          <Icon name="plus" :size="compact ? 18 : 15" /><template v-if="!compact"> {{ tr('导入链接') }} </template>
        </button>
      </div>
    </Teleport>

    <div v-if="showOverlayRow || showFilterBar" class="custom-workspace-bar">
      <!-- Phones keep the switch in ··· and bring it back only while the overlay is paused. -->
      <div v-if="showOverlayRow" class="custom-workspace-status grow min0">
        <template v-if="store.customProfileActive.value">
          <span class="plain-tag" data-testid="custom-profile-active-badge">
            {{ t('customNodes.standaloneActive') }}
          </span>
          <span v-if="store.snapshot.value.profiles.length" class="muted small">
            {{ tr('切回「订阅配置」点击任意订阅即可恢复') }}
          </span>
        </template>
        <template v-else-if="store.snapshot.value.profiles.length > 0">
          <div class="custom-overlay-inline" :title="t('customNodes.overlayHint')">
            <Toggle
              :model-value="customNodes.overlay_enabled"
              :busy="Boolean(store.busy['customNodes:overlay'])"
              :label="t('customNodes.overlay')"
              data-testid="custom-overlay-toggle"
              @update:model-value="toggleOverlay"
            />
            <span class="custom-overlay-label">{{ t('customNodes.overlay') }}</span>
          </div>
          <span v-if="overlayPaused" class="custom-stat-pill warn" data-testid="custom-overlay-paused-badge">
            {{ tr('已暂停叠加') }}
          </span>
          <span v-else :class="disabledCount ? 'custom-stat-pill' : 'sr-only'">
            {{ tr('{0}/{1} 启用', { 0: enabledCount, 1: nodes.length }) }}
          </span>
        </template>
      </div>

      <div v-if="showFilterBar" class="custom-filter-bar" data-testid="custom-filter-bar">
        <div class="search custom-node-search grow">
          <Icon name="search" :size="15" />
          <input
            v-model="query"
            type="search"
            :aria-label="tr('筛选自建节点名称、协议或地址')"
            :placeholder="compact ? tr('搜索节点或协议') : tr('名称、协议或地址')"
            data-testid="custom-node-search"
            data-page-search
          />
          <button
            v-if="query"
            type="button"
            class="icon-btn sm"
            :aria-label="tr('清空筛选')"
            @click="query = ''"
          >
            <Icon name="x" :size="14" />
          </button>
        </div>
        <div ref="viewAnchor" class="menu-anchor" @keydown.esc.stop.prevent="viewOpen = false">
          <button
            type="button"
            class="btn ghost sm profiles-filter-btn"
            :class="{ active: viewState }"
            :title="tr('筛选与排序')"
            :aria-label="viewState ? `${tr('筛选与排序')} · ${viewState}` : tr('筛选与排序')"
            aria-haspopup="menu"
            :aria-expanded="viewOpen"
            data-testid="custom-view-trigger"
            @click="viewOpen = !viewOpen"
          >
            <Icon name="sliders" :size="compact ? 18 : 15" />
            <template v-if="!compact || viewState">{{ viewState || tr('显示') }}</template>
          </button>
          <Menu
            :open="viewOpen"
            :items="viewItems"
            :label="tr('筛选与排序')"
            :anchor="viewAnchor"
            @select="onViewSelect"
            @close="viewOpen = false"
          />
        </div>
      </div>
    </div>

    <div v-if="warnings.length > 0" class="banner warn small custom-nodes-warnings" role="status" data-testid="custom-nodes-warnings">
      <Icon name="alert" :size="15" />
      <ul class="custom-error-list grow">
        <li v-for="(warning, idx) in warnings" :key="`${warning.code}-${idx}`">{{ warning.message }}</li>
      </ul>
    </div>

    <div v-if="batchMode" class="custom-batch-bar" role="region" :aria-label="tr('批量操作')" data-testid="custom-batch-bar">
      <button
        type="button"
        class="btn ghost sm"
        data-testid="custom-batch-select-all"
        @click="toggleSelectAllVisible"
      >
        {{ allVisibleSelected ? tr('取消全选') : tr('全选当前') }}
      </button>
      <span class="muted small mono">{{ tr('已选 {0}', { 0: selectedIds.size }) }}</span>
      <span class="grow" />
      <button
        type="button"
        class="btn ghost sm"
        :disabled="batchBusy || selectedIds.size === 0"
        data-testid="custom-batch-enable"
        @click="runBatchEnable(true)"
      >
        {{ tr('批量启用') }}
      </button>
      <button
        type="button"
        class="btn ghost sm"
        :disabled="batchBusy || selectedIds.size === 0"
        data-testid="custom-batch-disable"
        @click="runBatchEnable(false)"
      >
        {{ tr('批量停用') }}
      </button>
      <button
        type="button"
        class="btn ghost sm danger-text"
        :disabled="batchBusy || selectedIds.size === 0"
        data-testid="custom-batch-delete"
        @click="batchDeleteConfirm = true"
      >
        <Icon name="trash" :size="13" />
        {{ tr('批量删除') }}
      </button>
      <button
        type="button"
        class="btn ghost sm"
        data-testid="custom-batch-done"
        @click="toggleBatchMode"
      >
        {{ tr('完成') }}
      </button>
    </div>

    <ul
      v-if="filteredNodes.length > 0"
      ref="nodeGrid"
      class="custom-node-grid"
      :class="{ 'overlay-paused': overlayPaused, windowed }"
      @keydown.tab="onTab"
    >
      <li v-if="before" class="window-spacer" aria-hidden="true" :style="{ height: `${before}px` }" />
      <li
        v-for="{ node, index, nameParts, route, rules, endpoint, state, testing, delay } in visibleNodes"
        :data-window-index="index"
        :key="node.id"
        class="custom-node-card"
        :class="[
          { disabled: !node.enabled, dragging: draggingNodeId === node.id, 'menu-open': nodeMenuFor === node.id },
          dragOverNodeId === node.id ? dropClass : '',
        ]"
        :draggable="canReorder"
        :data-custom-node="node.id"
        @dragstart="onNodeDragStart($event, node.id)"
        @dragover="onNodeDragOver($event, node.id)"
        @drop="onNodeDrop($event, node.id)"
        @dragend="onNodeDragEnd"
      >
        <div class="custom-node-card-top">
          <button
            v-if="batchMode"
            type="button"
            role="checkbox"
            class="custom-batch-check"
            :class="{ checked: selectedIds.has(node.id) }"
            :aria-checked="selectedIds.has(node.id)"
            :aria-label="tr('选择 {0}', { 0: node.name })"
            :data-testid="`select-custom-node-${node.id}`"
            @click="toggleSelectNode(node.id)"
          >
            <Icon v-if="selectedIds.has(node.id)" name="check" :size="12" :stroke="2.6" />
          </button>
          <div class="custom-node-title-wrap grow min0">
            <strong
              :id="`custom-name-${node.id}`"
              class="custom-node-name"
              :title="node.note ? `${node.name} · ${node.note}` : node.name"
            ><NodeNameParts :parts="nameParts" /></strong>
            <span class="custom-proto-chip mono">{{ node.protocol.toUpperCase() }}</span>
            <span
              v-if="testing"
              class="custom-node-delay muted"
              :data-testid="`custom-node-delay-${node.id}`"
            >{{ t('customNodes.testing') }}</span>
            <span
              v-else-if="delay"
              class="custom-node-delay"
              :class="[nodeDelayTone(delay), { mono: !delay.error && !delay.failed }]"
              :title="delay.error ? tr(delay.error) : undefined"
              :data-testid="`custom-node-delay-${node.id}`"
            >{{ nodeDelayLabel(delay) }}</span>
          </div>
          <div class="custom-node-actions">
            <Toggle
              :model-value="node.enabled"
              :busy="Boolean(store.busy[`customNodes:toggle:${node.id}`])"
              :label="node.name"
              :data-testid="`toggle-custom-node-${node.id}`"
              @update:model-value="(value) => toggleNode(node, value)"
            />
            <!-- Phones test and re-route from the card menu. -->
            <button
              v-if="!compact"
              type="button"
              class="icon-btn sm custom-node-tool profile-reveal"
              :disabled="testing"
              :aria-busy="testing || undefined"
              :title="kernelConnected ? t('customNodes.test') : t('customNodes.connectFirst')"
              :aria-label="t('customNodes.test')"
              :aria-describedby="`custom-name-${node.id}`"
              :data-testid="`test-custom-node-${node.id}`"
              @click="testSingleNode(node)"
            >
              <span v-if="testing" class="spinner xs" aria-hidden="true" />
              <Icon v-else name="zap" :size="15" />
            </button>
            <div class="menu-anchor" @click.stop @keydown.esc.stop.prevent="closeNodeMenu(true)">
              <button
                type="button"
                class="icon-btn sm custom-node-tool"
                :title="tr('更多操作')"
                :aria-label="tr('更多操作')"
                aria-haspopup="menu"
                :aria-expanded="nodeMenuFor === node.id"
                :aria-describedby="`custom-name-${node.id}`"
                :data-testid="`custom-node-more-${node.id}`"
                @click="nodeMenuFor = nodeMenuFor === node.id ? null : node.id"
              >
                <Icon name="more" :size="15" />
              </button>
              <Menu
                v-if="nodeMenuFor === node.id"
                :open="true"
                :items="nodeMenuItems(node, index)"
                :label="tr('节点操作')"
                @select="(item) => onNodeMenuSelect(node, index, item)"
                @close="closeNodeMenu(false)"
              />
            </div>
          </div>
        </div>

        <div class="custom-node-meta-row min0" data-testid="custom-node-secondary">
          <div class="custom-node-meta-main grow min0">
            <!-- Too small a target for a finger: phones edit from the card menu. -->
            <component
              :is="compact ? 'span' : 'button'"
              :type="compact ? undefined : 'button'"
              class="custom-route-trigger min0"
              :aria-describedby="compact ? undefined : `custom-name-${node.id}`"
              :title="compact ? route.label : tr('{0} · 点击调整中转方式', { 0: route.label })"
              @click="!compact && emit('openEdit', node)"
            >
              <span v-if="route.warning" class="custom-hop-warning">
                <Icon name="alert" :size="12" />
                {{ route.warning }}
                <span class="sr-only">{{ route.label }}</span>
              </span>
              <span v-else class="ellipsis">{{ route.label }}</span>
            </component>
            <span
              v-if="endpoint"
              class="custom-node-endpoint mono muted ellipsis"
              :title="endpoint"
              :data-testid="isTailscaleNode(node) ? `custom-node-ts-summary-${node.id}` : undefined"
            >{{ endpoint }}</span>
            <span
              v-if="state"
              class="custom-node-state"
              :class="state.tone"
              :data-testid="`custom-node-ts-status-${node.id}`"
            >{{ state.label }}</span>
            <span v-if="rules.length" class="custom-rule-hit-inline ellipsis" :title="rules.join('、')">
              {{ rules.length === 1 ? rules[0] : tr('{0} 条落地', { 0: rules.length }) }}
            </span>
          </div>

          <div v-if="!compact || needsTailscale(state)" class="custom-node-meta-actions">
            <button
              v-if="isTailscaleNode(node)"
              type="button"
              class="custom-quick-chain-btn custom-ts-workspace-btn"
              :class="{ 'profile-reveal': !needsTailscale(state) }"
              :title="tr('前往 Tailscale 工作区查看状态、授权或管理 Peer')"
              :data-testid="`open-tailscale-workspace-${node.id}`"
              @click="openTailscaleWorkspace"
            >
              {{ tr('Tailscale 工作区') }}
            </button>

            <button
              v-if="!compact && canToggleChain(node)"
              type="button"
              class="custom-quick-chain-btn profile-reveal"
              :disabled="Boolean(store.busy['customNodes:save'])"
              :title="node.dialer.kind === 'direct' ? tr('一键切换为通过当前订阅链式落地') : tr('切换为直连出口')"
              :aria-describedby="`custom-name-${node.id}`"
              :data-testid="`quick-chain-toggle-${node.id}`"
              @click="quickToggleChain(node)"
            >
              {{ chainLabel(node) }}
            </button>
          </div>
        </div>
      </li>
      <li v-if="after" class="window-spacer" aria-hidden="true" :style="{ height: `${after}px` }" />
    </ul>
    <div v-else-if="nodes.length > 0" class="muted small custom-node-empty-filter">
      <span>{{ tr('没有匹配的自建节点') }}</span>
      <button type="button" class="btn ghost sm" @click="query = ''; routeFilter = 'all'">{{ tr('重置筛选') }}</button>
    </div>

    <Modal
      :open="Boolean(deleting)"
      :title="tr('删除自建节点')"
      @close="deleting = null"
    >
      <div v-if="deleting" class="stack-sm">
        <p>{{ t('customNodes.deleteConfirm', { name: deleting.name }) }}</p>
        <div
          v-if="deleteImpact.chainedNodes.length > 0 || deleteImpact.landingRules.length > 0"
          class="banner warn small"
          role="alert"
          data-testid="delete-custom-node-impact"
        >
          <Icon name="alert" :size="15" />
          <div class="grow stack-xs">
            <strong>{{ tr('删除后以下引用将失效，需重新指定目标：') }}</strong>
            <ul class="custom-error-list">
              <li v-if="deleteImpact.chainedNodes.length > 0">
                {{ tr('链式代理节点：') }}{{ deleteImpact.chainedNodes.map((n) => n.name).join('、') }}
              </li>
              <li v-if="deleteImpact.landingRules.length > 0">
                {{ tr('指定流量走落地规则：') }}{{ deleteImpact.landingRules.join('、') }}
              </li>
            </ul>
          </div>
        </div>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" @click="deleting = null">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn danger"
          :disabled="deleting ? Boolean(store.busy[`customNodes:delete:${deleting.id}`]) : false"
          data-testid="confirm-delete-custom-node"
          @click="confirmDelete"
        >
          {{ tr('删除') }}
        </button>
      </template>
    </Modal>

    <Modal
      :open="Boolean(disabling)"
      :title="tr('停用自建节点')"
      @close="disabling = null"
    >
      <div v-if="disabling" class="stack-sm">
        <p>{{ tr('停用「{0}」会影响以下引用它的配置：', { 0: disabling.name }) }}</p>
        <div class="banner warn small" role="alert" data-testid="disable-custom-node-impact">
          <Icon name="alert" :size="15" />
          <div class="grow stack-xs">
            <ul class="custom-error-list">
              <li v-if="disableImpact.chainedNodes.length > 0">
                {{ tr('链式代理节点：') }}{{ disableImpact.chainedNodes.map((n) => n.name).join('、') }}
              </li>
              <li v-if="disableImpact.landingRules.length > 0">
                {{ tr('指定流量走落地规则：') }}{{ disableImpact.landingRules.join('、') }}
              </li>
            </ul>
          </div>
        </div>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" @click="disabling = null">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn danger"
          :disabled="disabling ? Boolean(store.busy[`customNodes:toggle:${disabling.id}`]) : false"
          data-testid="confirm-disable-custom-node"
          @click="confirmDisable"
        >
          {{ tr('仍要停用') }}
        </button>
      </template>
    </Modal>

    <Modal
      :open="Boolean(directConfirming)"
      :title="tr('切换为直连出口？')"
      @close="directConfirming = null"
    >
      <p v-if="directConfirming">
        {{ tr('将「{0}」改为直连出口后，本机将直接连接该落地服务器，不再经过前置中转节点，落地服务端会看到你的真实网络 IP。', { 0: directConfirming.name }) }}
      </p>
      <template #footer>
        <button type="button" class="btn ghost" @click="directConfirming = null">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn primary"
          data-testid="confirm-quick-direct"
          @click="confirmQuickDirect"
        >
          {{ tr('确认改直连') }}
        </button>
      </template>
    </Modal>

    <Modal
      :open="disableFeatureConfirm"
      :title="tr('关闭自建节点功能？')"
      @close="disableFeatureConfirm = false"
    >
      <p>{{ tr('关闭后会隐藏自建节点面板并停止将自建节点叠加到订阅中；已保存的节点与落地规则仍会保留，可在设置中重新开启。') }}</p>
      <template #footer>
        <button type="button" class="btn ghost" @click="disableFeatureConfirm = false">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn danger"
          data-testid="confirm-disable-custom-feature"
          @click="confirmDisableFeature"
        >
          {{ tr('确认关闭') }}
        </button>
      </template>
    </Modal>

    <Modal
      :open="batchDeleteConfirm"
      :title="tr('批量删除自建节点')"
      @close="batchDeleteConfirm = false"
    >
      <div class="stack-sm">
        <p>{{ tr('确定删除选中的 {0} 个自建节点？此操作无法撤销。', { 0: selectedIds.size }) }}</p>
        <div
          v-if="batchDeleteImpact.chainedNodes.length > 0 || batchDeleteImpact.landingRules.length > 0"
          class="banner warn small"
          role="alert"
        >
          <Icon name="alert" :size="15" />
          <div class="grow stack-xs">
            <strong>{{ tr('删除后以下引用将失效，需重新指定目标：') }}</strong>
            <ul class="custom-error-list">
              <li v-if="batchDeleteImpact.chainedNodes.length > 0">
                {{ tr('链式代理节点：') }}{{ batchDeleteImpact.chainedNodes.map((n) => n.name).join('、') }}
              </li>
              <li v-if="batchDeleteImpact.landingRules.length > 0">
                {{ tr('指定流量走落地规则：') }}{{ batchDeleteImpact.landingRules.join('、') }}
              </li>
            </ul>
          </div>
        </div>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" :disabled="batchBusy" @click="batchDeleteConfirm = false">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn danger"
          :disabled="batchBusy"
          data-testid="confirm-batch-delete-custom-nodes"
          @click="confirmBatchDelete"
        >
          <span v-if="batchBusy" class="spinner xs" aria-hidden="true" />
          {{ tr('确认删除') }}
        </button>
      </template>
    </Modal>

    <NodeShareModal
      v-if="shareMounted"
      :open="Boolean(sharingNode)"
      :node="sharingNode"
      @close="sharingNode = null"
    />
  </section>
</template>

<style scoped>
.custom-node-delay,
.custom-node-state {
  flex: none;
  font-size: max(var(--font-min), 11px);
  font-weight: 620;
  font-variant-numeric: tabular-nums;
  line-height: 1.3;
  color: var(--text-2);
}

.custom-node-delay.good,
.custom-node-state.good {
  color: var(--good-ink);
}

.custom-node-delay.fair,
.custom-node-state.fair {
  color: var(--fair-ink);
}

.custom-node-delay.poor,
.custom-node-delay.fail,
.custom-node-state.poor {
  color: var(--poor-ink);
}

.is-compact .custom-node-actions {
  gap: 0;
}

.is-compact .custom-node-tool {
  width: var(--touch-min);
  height: var(--touch-min);
}

.is-compact .custom-quick-chain-btn {
  min-height: var(--touch-min);
}

.custom-node-grid.windowed .custom-node-card {
  height: 96px;
}

.custom-node-card {
  gap: 6px;
  padding: 12px var(--space-3);
}

.custom-node-card-top {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.custom-node-title-wrap {
  display: flex;
  align-items: baseline;
  flex-wrap: nowrap;
  gap: 6px;
  min-width: 0;
  margin-right: 0;
}

.custom-node-meta-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-width: 0;
}

.custom-node-meta-main {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  overflow: hidden;
  font-size: var(--text-xs);
  color: var(--text-3);
}

.custom-node-meta-main .custom-route-trigger {
  min-height: 24px;
  font-size: var(--text-xs);
  color: var(--text-2);
  flex: 0 1 auto;
}

.custom-node-meta-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex: none;
}

.custom-rule-hit-inline {
  flex: 0 1 auto;
  font-size: var(--text-xs);
  color: var(--text-3);
  white-space: nowrap;
}

.custom-batch-bar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  padding-block: var(--space-1);
}

.custom-batch-check {
  flex: none;
  width: 20px;
  height: 20px;
  border-radius: 6px;
  border: 1.5px solid var(--border-strong);
  background: var(--sunken);
  color: var(--on-accent);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  padding: 0;
}

.custom-batch-check.checked {
  background: var(--accent);
  border-color: var(--accent);
}

.custom-node-card:has(.menu),
.custom-node-card.menu-open {
  position: relative;
  overflow: visible;
  z-index: 40;
}

.custom-node-card.disabled:has(.menu),
.custom-node-card.disabled.menu-open {
  opacity: 1;
}

.custom-node-card[draggable="true"] {
  cursor: grab;
}
</style>

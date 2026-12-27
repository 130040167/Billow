<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import EmptyState from '../components/EmptyState.vue'
import HighlightText from '../components/HighlightText.vue'
import Icon from '../components/Icon.vue'
import LargeTitleHeader from '../components/LargeTitleHeader.vue'
import type { MenuItem } from '../components/Menu.vue'
import Modal from '../components/Modal.vue'
import PageToolbar from '../components/PageToolbar.vue'
import Segmented from '../components/Segmented.vue'
import Toggle from '../components/Toggle.vue'
import { tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import { useWindowedRows } from '../lib/ui/windowedRows'
import {
  defaultDesktopAppSplit,
  type AppMode,
  type DesktopAppSplit,
  type DesktopAppSplitMode,
  type DesktopInstalledAppList,
  type DesktopProcessList,
  type InstalledApp,
} from '../lib/types'

defineProps<{ compact?: boolean }>()
const store = useStore()
const snap = computed(() => store.snapshot.value)
const isDesktopWorkspace = computed(() => !store.isAndroid.value && !store.isIos.value)

// ═══════════════════════════════════════════════════════════════════════════
// Desktop App / Process Split Workspace (R8)
// ═══════════════════════════════════════════════════════════════════════════
const desktopSplit = computed<DesktopAppSplit>(
  () => snap.value.settings.desktop_app_split ?? defaultDesktopAppSplit(),
)
const desktopSplitBusy = computed(() => Boolean(store.busy.desktopAppSplit) || Boolean(store.busy.settings))
const desktopSplitSupported = computed(() => isDesktopWorkspace.value && !snap.value.packet_tunnel)
const desktopSourceTab = ref<'processes' | 'installed'>('processes')
const desktopQuery = ref('')
const manualInput = ref('')
const manualError = ref<string | null>(null)

const processList = ref<DesktopProcessList | null>(null)
const processLoading = ref(false)
const processError = ref<string | null>(null)

const installedList = ref<DesktopInstalledAppList | null>(null)
const installedLoading = ref(false)
const installedError = ref<string | null>(null)

const DESKTOP_MODES = computed<{ id: DesktopAppSplitMode; label: string }[]>(() => [
  { id: 'exclude', label: tr('绕过选中应用') },
  { id: 'include', label: tr('仅代理选中应用') },
])
const DESKTOP_SOURCES = computed<{ id: 'processes' | 'installed'; label: string }[]>(() => [
  { id: 'processes', label: tr('运行中进程') },
  { id: 'installed', label: tr('已安装应用') },
])

const desktopSelectedSet = computed(
  () => new Set(desktopSplit.value.processes.map((item) => item.toLowerCase())),
)
function isDesktopSelected(name: string): boolean {
  return desktopSelectedSet.value.has(name.toLowerCase())
}

const filteredDesktopProcesses = computed(() => {
  const list = processList.value?.processes ?? []
  const q = desktopQuery.value.trim().toLowerCase()
  if (!q) return list
  return list.filter(
    (entry) => entry.name.toLowerCase().includes(q) || (entry.path ?? '').toLowerCase().includes(q),
  )
})

const filteredDesktopInstalled = computed(() => {
  const list = installedList.value?.apps ?? []
  const q = desktopQuery.value.trim().toLowerCase()
  if (!q) return list
  return list.filter(
    (entry) =>
      entry.name.toLowerCase().includes(q) ||
      entry.process_name.toLowerCase().includes(q) ||
      (entry.path ?? '').toLowerCase().includes(q),
  )
})

const desktopProtectedInput = computed(() => {
  const value = manualInput.value.trim().toLowerCase()
  if (!value) return false
  return Boolean(
    processList.value?.processes.some(
      (proc) => proc.protected && (proc.name.toLowerCase() === value || proc.path?.toLowerCase() === value),
    ) ||
      installedList.value?.apps.some(
        (app) => app.protected && (app.process_name.toLowerCase() === value || app.path?.toLowerCase() === value),
      ),
  )
})

async function refreshDesktopProcesses() {
  if (!isDesktopWorkspace.value || processLoading.value) return
  processLoading.value = true
  processError.value = null
  try {
    processList.value = await store.listDesktopProcesses()
  } catch (error) {
    processError.value = error instanceof Error ? error.message : String(error)
  } finally {
    processLoading.value = false
  }
}

async function refreshDesktopInstalled(force = false) {
  if (!isDesktopWorkspace.value || installedLoading.value) return
  installedLoading.value = true
  installedError.value = null
  try {
    installedList.value = await store.listDesktopInstalledApps(force)
  } catch (error) {
    installedError.value = error instanceof Error ? error.message : String(error)
  } finally {
    installedLoading.value = false
  }
}

async function updateDesktopSplit(patch: Partial<DesktopAppSplit>) {
  if (!desktopSplitSupported.value) return
  const next: DesktopAppSplit = {
    enabled: desktopSplit.value.enabled,
    mode: desktopSplit.value.mode,
    processes: [...desktopSplit.value.processes],
    ...patch,
  }
  await store.setDesktopAppSplit(next)
}

function toggleDesktopProcess(name: string, isProtected: boolean) {
  if (isProtected || desktopSplitBusy.value) return
  const lower = name.toLowerCase()
  const next = isDesktopSelected(name)
    ? desktopSplit.value.processes.filter((item) => item.toLowerCase() !== lower)
    : [...desktopSplit.value.processes, name]
  void updateDesktopSplit({ enabled: true, processes: next })
}

function removeDesktopProcess(target: string) {
  if (desktopSplitBusy.value) return
  const next = desktopSplit.value.processes.filter((item) => item !== target)
  void updateDesktopSplit({ processes: next })
}

function addManualDesktopProcess() {
  if (desktopSplitBusy.value || desktopProtectedInput.value) return
  const value = manualInput.value.trim()
  if (!value) {
    manualError.value = tr('请输入进程名或完整路径')
    return
  }
  if (/[,()\r\n]/.test(value)) {
    manualError.value = tr('进程名称或路径不能包含逗号或括号')
    return
  }
  if (isDesktopSelected(value)) {
    manualInput.value = ''
    manualError.value = null
    return
  }
  manualError.value = null
  manualInput.value = ''
  void updateDesktopSplit({ enabled: true, processes: [...desktopSplit.value.processes, value] })
}

const desktopMenuItems = computed<MenuItem[]>(() => [
  { id: 'refresh-processes', label: tr('刷新运行中进程'), icon: 'refresh' },
  { id: 'refresh-installed', label: tr('重新扫描已安装应用'), icon: 'apps' },
  {
    id: 'clear-desktop',
    label: tr('清空已选规则'),
    icon: 'x',
    danger: true,
    disabled: !desktopSplit.value.processes.length,
  },
])

function onDesktopMenu(item: MenuItem) {
  if (item.id === 'refresh-processes') void refreshDesktopProcesses()
  else if (item.id === 'refresh-installed') void refreshDesktopInstalled(true)
  else if (item.id === 'clear-desktop') void updateDesktopSplit({ processes: [] })
}

watch(
  desktopSourceTab,
  (tab) => {
    if (tab === 'installed' && !installedList.value && !installedLoading.value && desktopSplitSupported.value) {
      void refreshDesktopInstalled(false)
    }
  },
)

onMounted(() => {
  if (isDesktopWorkspace.value && desktopSplitSupported.value) {
    void refreshDesktopProcesses()
  }
})

// ═══════════════════════════════════════════════════════════════════════════
// Android Per-App Access Control (R7: anti-misclick mode switch + presets)
// ═══════════════════════════════════════════════════════════════════════════
const MODES = computed(() => [
  { id: 'exclude' as const, label: tr('绕过所选应用'), accessibleLabel: tr('绕过选中应用') },
  { id: 'include' as const, label: tr('仅代理所选应用'), accessibleLabel: tr('仅代理选中应用') },
])

interface AppPreset {
  id: string
  label: string
  patterns: readonly RegExp[]
}
const ANDROID_PRESETS = computed<AppPreset[]>(() => [
  {
    id: 'cn',
    label: tr('国内常用应用'),
    patterns: [
      /^com\.tencent\.(mm|mobileqq|wework)$/i,
      /^com\.eg\.android\.AlipayGphone$/i,
      /^com\.taobao\./i,
      /^com\.jingdong\./i,
      /^com\.ss\.android\.ugc\.aweme$/i,
      /^com\.sankuai\.meituan/i,
      /^com\.autonavi\.minimap$/i,
      /^com\.baidu\./i,
      /^com\.netease\.cloudmusic$/i,
      /^tv\.danmaku\.bili$/i,
      /^com\.xingin\.xhs$/i,
    ],
  },
  {
    id: 'google',
    label: tr('Google 服务'),
    patterns: [/^com\.google\.android\./i, /^com\.android\.vending$/i],
  },
  {
    id: 'browsers',
    label: tr('常见浏览器'),
    patterns: [
      /^com\.android\.chrome$/i,
      /^org\.mozilla\.firefox/i,
      /^com\.microsoft\.emmx$/i,
      /^com\.brave\.browser$/i,
      /^com\.opera\.browser/i,
      /^com\.vivaldi\.browser$/i,
      /^mark\.via/i,
    ],
  },
])

// ── Drafts: each mode keeps its own list; mode switching stays a preview until applied (R7) ──
const mode = ref<AppMode>(snap.value.app_mode)
const drafts = ref<Record<AppMode, Set<string>>>({
  exclude: new Set(snap.value.excluded),
  include: new Set(snap.value.included),
})
const selected = computed(() => drafts.value[mode.value])
const modePendingApply = computed(() => mode.value !== snap.value.app_mode)
const saving = ref<'idle' | 'pending' | 'saved'>('idle')
const saveStatus = computed(() =>
  saving.value === 'pending' ? (snap.value.vpn ? tr('正在应用') : tr('正在保存')) : tr('已保存'),
)
let savedTimer: ReturnType<typeof setTimeout> | undefined
let commitTimer: ReturnType<typeof setTimeout> | null = null
let revision = 0
let pending = 0
let saves = Promise.resolve()

/** Reconnecting the VPN per tap would stall the phone; wait for a pause in edits. */
const COMMIT_DELAY = 700

function scheduleCommit(delay = COMMIT_DELAY) {
  revision++
  clearTimeout(savedTimer)
  saving.value = 'pending'
  if (commitTimer) clearTimeout(commitTimer)
  commitTimer = setTimeout(() => void commit(), delay)
}

function commit() {
  if (commitTimer) clearTimeout(commitTimer)
  commitTimer = null
  const version = revision
  const savedMode = mode.value
  const packages = [...selected.value]
  pending++
  saves = saves.then(async () => {
    try {
      const result = await store.setAppRules(savedMode, packages)
      if (version === revision) {
        if (result) {
          saving.value = 'saved'
          if (!disposed) savedTimer = setTimeout(() => { saving.value = 'idle' }, 2000)
        } else {
          // Roll back unsaved draft to the authoritative snapshot so UI never drifts from kernel state.
          if (mode.value === savedMode) mode.value = snap.value.app_mode
          drafts.value = {
            ...drafts.value,
            [savedMode]: new Set(savedMode === 'exclude' ? snap.value.excluded : snap.value.included),
          }
          reorder()
          saving.value = 'idle'
        }
      }
    } finally {
      pending--
    }
  })
  return saves
}

/** R7: switching the mode tab only previews its draft list; does NOT restart VPN until confirmed or edited. */
function setMode(next: AppMode) {
  if (next === mode.value) return
  if (commitTimer) void commit()
  mode.value = next
  if (!selected.value.size) onlySelected.value = false
  reorder()
}

function applyPendingMode() {
  if (!modePendingApply.value) return
  scheduleCommit(0)
}

function cancelPendingMode() {
  mode.value = snap.value.app_mode
  if (!selected.value.size) onlySelected.value = false
  reorder()
}

function presetMatches(preset: AppPreset): InstalledApp[] {
  return snap.value.installed.filter((app) => preset.patterns.some((re) => re.test(app.package_name)))
}

function applyPreset(preset: AppPreset) {
  const matched = presetMatches(preset)
  if (!matched.length) {
    store.toast(tr('未在已安装应用中找到匹配的「{0}」', { 0: preset.label }), 'info')
    return
  }
  const next = new Set(selected.value)
  const allSelected = matched.every((app) => next.has(app.package_name))
  for (const app of matched) {
    if (allSelected) next.delete(app.package_name)
    else next.add(app.package_name)
  }
  drafts.value = { ...drafts.value, [mode.value]: next }
  reorder()
  scheduleCommit()
  store.toast(
    allSelected
      ? tr('已取消勾选 {0} 个「{1}」', { 0: matched.length, 1: preset.label })
      : tr('已勾选 {0} 个「{1}」', { 0: matched.length, 1: preset.label }),
    'success',
  )
}

function toggle(app: InstalledApp) {
  const next = new Set(selected.value)
  if (next.has(app.package_name)) next.delete(app.package_name)
  else next.add(app.package_name)
  drafts.value = { ...drafts.value, [mode.value]: next }
  scheduleCommit()
}

// ── Filtering and a stable order ──
const query = ref('')
const showSystem = ref(false)
const onlySelected = ref(false)
const needle = computed(() => query.value.trim().toLowerCase())

const pinned = ref<Set<string>>(new Set(selected.value))
function reorder() {
  pinned.value = new Set(drafts.value[mode.value])
}
watch([needle, showSystem, onlySelected], reorder)

function matchesQuery(app: InstalledApp) {
  const term = needle.value
  return !term || app.name.toLowerCase().includes(term) || app.package_name.toLowerCase().includes(term)
}
const hiddenSystemMatch = computed(() =>
  !showSystem.value && !onlySelected.value && snap.value.installed.some((app) => app.system && matchesQuery(app)),
)

const visible = computed(() => {
  return snap.value.installed
    .filter((app) => !onlySelected.value || selected.value.has(app.package_name))
    .filter((app) => showSystem.value || !app.system || selected.value.has(app.package_name))
    .filter(matchesQuery)
    .sort((a, b) => Number(pinned.value.has(b.package_name)) - Number(pinned.value.has(a.package_name)))
})
const listElement = ref<HTMLElement | null>(null)
const APP_ROW = 72
const { rows: rendered, before, after, onTab } = useWindowedRows(visible, listElement, {
  height: APP_ROW,
  threshold: 24,
  parent: '.main',
})
watch([needle, showSystem, onlySelected, mode], () => {
  const scroller = listElement.value?.closest('.main')
  if (scroller) scroller.scrollTop = 0
})
const systemCount = computed(() => snap.value.installed.filter((app) => app.system).length)

// ── Bulk actions ──
type BulkKind = 'all' | 'invert' | 'clear'
const bulkConfirm = ref<BulkKind | null>(null)
const menuItems = computed<MenuItem[]>(() => [
  { id: 'all', label: needle.value ? tr('全选搜索结果') : tr('全选'), icon: 'check', disabled: !visible.value.length },
  { id: 'invert', get label() { return tr('反选') }, icon: 'refresh', disabled: !visible.value.length },
  { id: 'clear', get label() { return tr('清空选择') }, icon: 'x', disabled: !selected.value.size, danger: true },
  { id: 'import', get label() { return tr('从剪贴板导入') }, icon: 'clipboard' },
  { id: 'export', get label() { return tr('复制包名列表') }, icon: 'copy', disabled: !selected.value.size },
])

const bulkConfirmTitle = computed(() => {
  if (bulkConfirm.value === 'clear') return tr('清空已选应用？')
  if (bulkConfirm.value === 'all') return needle.value ? tr('全选当前搜索结果？') : tr('全选当前列表？')
  if (bulkConfirm.value === 'invert') return tr('反选当前列表？')
  return ''
})

const bulkConfirmDescription = computed(() => {
  const vpnNote = snap.value.vpn ? tr('确认后 VPN 会短暂重连以应用新规则。') : ''
  if (bulkConfirm.value === 'clear') {
    return `${tr('这会清除当前模式下已选的 {0} 个应用。', { 0: selected.value.size })}${vpnNote ? ` ${vpnNote}` : ''}`
  }
  if (bulkConfirm.value === 'all') {
    return `${tr('这会选中当前可见的 {0} 个应用。', { 0: visible.value.length })}${vpnNote ? ` ${vpnNote}` : ''}`
  }
  if (bulkConfirm.value === 'invert') {
    return `${tr('这会切换当前可见 {0} 个应用的选中状态。', { 0: visible.value.length })}${vpnNote ? ` ${vpnNote}` : ''}`
  }
  return ''
})

function applyBulkAction(kind: BulkKind) {
  bulkConfirm.value = null
  const next = new Set(selected.value)
  if (kind === 'all') visible.value.forEach((app) => next.add(app.package_name))
  else if (kind === 'invert') visible.value.forEach((app) => (next.has(app.package_name) ? next.delete(app.package_name) : next.add(app.package_name)))
  else if (kind === 'clear') next.clear()
  drafts.value = { ...drafts.value, [mode.value]: next }
  if (next.size === 0) onlySelected.value = false
  reorder()
  scheduleCommit(0)
}

async function onMenu(item: MenuItem) {
  if (item.id === 'all' || item.id === 'invert' || item.id === 'clear') {
    bulkConfirm.value = item.id
    return
  }
  const next = new Set(selected.value)
  if (item.id === 'export') {
    await store.copyText([...selected.value].join('\n'), tr('已复制 {0} 个包名', { 0: selected.value.size }))
    return
  } else if (item.id === 'import') {
    try {
      const text = await navigator.clipboard.readText()
      const names = text.split(/[\s,;]+/).filter((name) => /^[a-zA-Z][\w]*(\.[\w]+)+$/.test(name))
      if (!names.length) {
        store.toast(tr('剪贴板里没有应用包名'), 'error')
        return
      }
      names.forEach((name) => next.add(name))
      store.toast(tr('已导入 {0} 个应用', { 0: names.length }), 'success')
    } catch {
      store.toast(tr('无法读取剪贴板'), 'error')
      return
    }
  }
  drafts.value = { ...drafts.value, [mode.value]: next }
  reorder()
  scheduleCommit(0)
}

function resetAppFilters() {
  query.value = ''
  onlySelected.value = false
}

// ── Summary ──
const summary = computed(() => {
  const count = selected.value.size
  if (!count) return mode.value === 'include'
    ? tr('还没有选择应用，目前所有应用都经过 VPN')
    : tr('所有应用都经过 VPN')
  if (mode.value === 'include') return count === 1 ? tr('只有 1 个应用经过 VPN') : tr('只有 {0} 个应用经过 VPN', { 0: count })
  return count === 1 ? tr('1 个应用绕过 VPN') : tr('{0} 个应用绕过 VPN', { 0: count })
})

// ── Icons: native bridge, loaded lazily as rows scroll into view ──
const icons = shallowRef<Record<string, string>>({})
const bridge = typeof window !== 'undefined' ? (window as Window & { BillowApps?: { icon(pkg: string): string } }).BillowApps : undefined
let disposed = false
let iconTimer: ReturnType<typeof setTimeout> | null = null
const iconQueue: string[] = []

function drainIcons() {
  iconTimer = null
  if (disposed || !bridge) return
  const pkg = iconQueue.shift()
  if (!pkg) return
  try {
    const url = bridge.icon(pkg)
    if (url) icons.value = { ...icons.value, [pkg]: url }
  } catch { /* letter avatar stays */ }
  if (iconQueue.length) iconTimer = setTimeout(drainIcons, 16)
}

function loadIcon(pkg: string) {
  if (disposed || !bridge || pkg in icons.value) return
  icons.value = { ...icons.value, [pkg]: '' }
  iconQueue.push(pkg)
  if (iconTimer === null) iconTimer = setTimeout(drainIcons, 16)
}

function observe(element: unknown) {
  if (element instanceof HTMLElement && element.dataset.app) loadIcon(element.dataset.app)
}

watch(rendered, (rows) => {
  if (!bridge) return
  const keep = new Set(rows.map(({ item }) => item.package_name))
  if (Object.keys(icons.value).some((pkg) => !keep.has(pkg))) {
    icons.value = Object.fromEntries(Object.entries(icons.value).filter(([pkg]) => keep.has(pkg)))
  }
  for (let i = iconQueue.length - 1; i >= 0; i--) {
    if (!keep.has(iconQueue[i])) iconQueue.splice(i, 1)
  }
})

onBeforeUnmount(() => {
  disposed = true
  clearTimeout(savedTimer)
  if (iconTimer !== null) clearTimeout(iconTimer)
  iconQueue.length = 0
  icons.value = {}
  if (commitTimer) {
    clearTimeout(commitTimer)
    void commit()
  }
})

watch(
  [() => snap.value.app_mode, () => snap.value.excluded, () => snap.value.included],
  ([nextMode, excluded, included], [prevMode]) => {
    if (commitTimer || pending) return
    // Preserve an unapplied mode preview when only excluded/included updates (e.g. flushed previous-mode commit or snapshot poll).
    if (nextMode !== prevMode) mode.value = nextMode
    drafts.value = { exclude: new Set(excluded), include: new Set(included) }
  },
)
</script>

<template>
  <!-- ═══════════════════ Desktop App / Process Split Workspace (R8) ═══════════════════ -->
  <div v-if="isDesktopWorkspace" class="page apps desktop-apps" data-testid="desktop-apps-workspace">
    <LargeTitleHeader :title="tr('应用分流')" />

    <section class="desktop-apps-head">
      <div class="desktop-apps-master">
        <div class="grow min0">
          <div class="desktop-apps-title-row">
            <strong>{{ tr('启用应用 / 进程分流') }}</strong>
            <span v-if="desktopSplit.enabled" class="plain-tag">
              {{ desktopSplit.mode === 'include' ? tr('仅代理 {0} 项', { 0: desktopSplit.processes.length }) : tr('绕过 {0} 项', { 0: desktopSplit.processes.length }) }}
            </span>
          </div>
          <p class="muted small desktop-apps-scope" data-testid="desktop-app-split-scope">
            {{ tr('TUN 模式下可按进程名/路径精确分流全部应用流量；仅开启系统代理时，仅对遵循系统代理的应用生效且需开启进程匹配。Billow 与内核进程会自动排除以防回环。') }}
          </p>
        </div>
        <Toggle
          :model-value="desktopSplitSupported && desktopSplit.enabled"
          :disabled="!desktopSplitSupported || desktopSplitBusy"
          :label="tr('启用应用分流')"
          data-testid="desktop-app-split-toggle"
          @update:model-value="(on) => updateDesktopSplit({ enabled: on })"
        />
      </div>

      <p v-if="!desktopSplitSupported" class="field-error small" role="status" data-testid="desktop-app-split-unsupported">
        <Icon name="alert" :size="14" />
        <span>{{ tr('当前模式（macOS Packet Tunnel 沙盒）不支持按进程识别与分流') }}</span>
      </p>

      <template v-else>
        <div class="desktop-apps-mode-row">
          <Segmented
            :model-value="desktopSplit.mode"
            :options="DESKTOP_MODES"
            size="sm"
            :disabled="desktopSplitBusy"
            :label="tr('分流模式')"
            data-testid="desktop-app-split-mode"
            @update:model-value="(m) => updateDesktopSplit({ mode: m })"
          />
          <Segmented
            v-model="desktopSourceTab"
            :options="DESKTOP_SOURCES"
            size="sm"
            :label="tr('浏览来源')"
            data-testid="desktop-app-split-source"
          />
        </div>

        <div v-if="desktopSplit.processes.length" class="desktop-apps-selected" data-testid="desktop-app-split-list">
          <span
            v-for="proc in desktopSplit.processes"
            :key="proc"
            class="chip app-split-chip"
            data-testid="desktop-app-split-item"
            :data-process="proc"
          >
            <span class="mono small ellipsis" :title="proc">{{ proc }}</span>
            <button
              type="button"
              class="icon-btn xs"
              :disabled="desktopSplitBusy"
              :aria-label="tr('删除 {0}', { 0: proc })"
              data-testid="desktop-app-split-remove"
              @click="removeDesktopProcess(proc)"
            >
              <Icon name="x" :size="12" />
            </button>
          </span>
        </div>

        <form class="desktop-apps-manual" @submit.prevent="addManualDesktopProcess">
          <input
            v-model="manualInput"
            class="input sm mono grow"
            type="text"
            spellcheck="false"
            :placeholder="tr('手动添加进程名或完整路径（例如 curl 或 /Applications/WeChat.app）')"
            :aria-label="tr('手动添加进程名或完整路径')"
            :disabled="desktopSplitBusy"
            data-testid="desktop-app-split-manual-input"
            @input="manualError = null"
          />
          <button
            type="submit"
            class="btn sm"
            :disabled="desktopSplitBusy || !manualInput.trim() || desktopProtectedInput || isDesktopSelected(manualInput.trim())"
            data-testid="desktop-app-split-add"
          >{{ tr('添加规则') }}</button>
        </form>
        <p v-if="manualError" class="field-error small" role="alert" data-testid="desktop-app-split-manual-error">
          <Icon name="alert" :size="13" /><span>{{ manualError }}</span>
        </p>
      </template>
    </section>

    <template v-if="desktopSplitSupported">
      <PageToolbar
        v-model="desktopQuery"
        :placeholder="desktopSourceTab === 'installed' ? tr('筛选已安装应用或进程名') : tr('筛选运行中进程或路径')"
        :search-label="tr('搜索进程或应用')"
        :count="desktopQuery.trim() ? String(desktopSourceTab === 'installed' ? filteredDesktopInstalled.length : filteredDesktopProcesses.length) : undefined"
        :menu-items="desktopMenuItems"
        :menu-label="tr('更多操作')"
        search-test-id="apps-search"
        @select="onDesktopMenu"
      >
        <template #actions>
          <button
            type="button"
            class="icon-btn sm"
            :title="tr('刷新列表')"
            :aria-label="tr('刷新列表')"
            :disabled="processLoading || installedLoading"
            data-testid="desktop-app-split-refresh"
            @click="desktopSourceTab === 'installed' ? refreshDesktopInstalled(true) : refreshDesktopProcesses()"
          >
            <Icon name="refresh" :size="15" :class="{ spin: processLoading || installedLoading }" />
          </button>
        </template>
      </PageToolbar>

      <!-- Running Processes Grid -->
      <div v-if="desktopSourceTab === 'processes'" class="desktop-apps-grid-wrap" data-testid="desktop-app-split-picker">
        <p v-if="processError" class="field-error small" role="alert">
          <Icon name="alert" :size="13" /><span>{{ processError }}</span>
        </p>
        <ul v-else-if="filteredDesktopProcesses.length" class="desktop-apps-grid">
          <li v-for="proc in filteredDesktopProcesses" :key="`${proc.name}|${proc.path ?? ''}`">
            <button
              type="button"
              class="desktop-proc-card"
              :class="{ selected: isDesktopSelected(proc.name), protected: proc.protected }"
              :disabled="proc.protected || desktopSplitBusy"
              :aria-pressed="isDesktopSelected(proc.name)"
              :data-testid="`desktop-process-${proc.name}`"
              @click="toggleDesktopProcess(proc.name, proc.protected)"
            >
              <span class="desktop-proc-avatar" aria-hidden="true">{{ proc.name.slice(0, 1).toUpperCase() }}</span>
              <span class="desktop-proc-main">
                <span class="mono small ellipsis" :title="proc.name">{{ proc.name }}</span>
                <span v-if="proc.path" class="muted small ellipsis desktop-proc-path" :title="proc.path">{{ proc.path }}</span>
              </span>
              <span v-if="proc.protected" class="srow-badge" data-testid="desktop-process-protected">{{ tr('已保护') }}</span>
              <Icon v-else-if="isDesktopSelected(proc.name)" name="check" :size="15" class="desktop-proc-check" />
            </button>
          </li>
        </ul>
        <EmptyState
          v-else
          compact
          variant="no-match"
          :title="processLoading ? tr('正在读取运行中进程…') : tr('未找到匹配的运行中进程')"
        />
      </div>

      <!-- Installed Apps Grid (async cached with graceful degradation) -->
      <div v-else class="desktop-apps-grid-wrap" data-testid="desktop-installed-apps-picker">
        <p v-if="installedError" class="field-error small" role="alert">
          <Icon name="alert" :size="13" /><span>{{ installedError }}</span>
        </p>
        <p v-else-if="installedList && !installedList.supported" class="muted small" data-testid="desktop-installed-unsupported">
          {{ installedList.reason || tr('当前系统暂不支持扫描已安装应用，可切换到「运行中进程」或手动输入路径。') }}
        </p>
        <ul v-else-if="filteredDesktopInstalled.length" class="desktop-apps-grid">
          <li v-for="app in filteredDesktopInstalled" :key="`${app.name}|${app.process_name}|${app.path ?? ''}`">
            <button
              type="button"
              class="desktop-proc-card"
              :class="{ selected: isDesktopSelected(app.process_name), protected: app.protected }"
              :disabled="app.protected || desktopSplitBusy"
              :aria-pressed="isDesktopSelected(app.process_name)"
              :data-testid="`desktop-installed-${app.process_name}`"
              @click="toggleDesktopProcess(app.process_name, app.protected)"
            >
              <span class="desktop-proc-avatar" aria-hidden="true">
                <img v-if="app.icon" :src="app.icon" alt="" />
                <span v-else>{{ app.name.slice(0, 1).toUpperCase() }}</span>
              </span>
              <span class="desktop-proc-main">
                <span class="small strong ellipsis" :title="app.name">{{ app.name }}</span>
                <span class="mono muted small ellipsis desktop-proc-path" :title="app.path || app.process_name">{{ app.process_name }}</span>
              </span>
              <span v-if="app.protected" class="srow-badge">{{ tr('已保护') }}</span>
              <Icon v-else-if="isDesktopSelected(app.process_name)" name="check" :size="15" class="desktop-proc-check" />
            </button>
          </li>
        </ul>
        <EmptyState
          v-else
          compact
          variant="no-match"
          :title="installedLoading ? tr('正在扫描本机已安装应用…') : tr('未找到匹配的已安装应用')"
        />
      </div>
    </template>
  </div>

  <!-- ═══════════════════ Android App Access Control (R7) ═══════════════════ -->
  <div v-else class="page apps">
    <LargeTitleHeader :title="tr('应用访问控制')" />

    <div class="apps-controls" :class="{ compact }">
      <section class="apps-mode">
        <Segmented
          :model-value="mode"
          :options="MODES"
          :label="tr('访问控制模式')"
          size="sm"
          block
          data-testid="apps-mode"
          @update:model-value="setMode"
        />
        <div v-if="modePendingApply" class="apps-mode-apply-bar" role="status" data-testid="apps-mode-apply-bar">
          <span class="small grow">{{ tr('预览模式未生效，确认后将应用并重连 VPN') }}</span>
          <button type="button" class="btn ghost sm" data-testid="apps-mode-cancel" @click="cancelPendingMode">{{ tr('取消') }}</button>
          <button type="button" class="btn primary sm" data-testid="apps-mode-apply" @click="applyPendingMode">{{ tr('应用模式') }}</button>
        </div>
        <p v-else class="muted small apps-summary-line" aria-live="polite" data-testid="apps-summary">
          {{ summary }}<span v-if="snap.vpn"> · {{ tr('修改后 VPN 会短暂重连') }}</span>
        </p>
      </section>

      <div v-if="snap.installed.length" class="apps-presets" data-testid="apps-presets">
        <button
          v-for="preset in ANDROID_PRESETS"
          :key="preset.id"
          type="button"
          class="chip-btn"
          :data-testid="`apps-preset-${preset.id}`"
          @click="applyPreset(preset)"
        >{{ preset.label }}</button>
      </div>

      <PageToolbar
        v-model="query"
        class="apps-toolbar"
        :placeholder="compact ? tr('搜索') : tr('搜索应用或包名')"
        :search-label="tr('搜索应用或包名')"
        :hide-search="!snap.installed.length"
        :count="needle ? String(visible.length) : undefined"
        :menu-items="menuItems"
        :menu-label="tr('批量操作')"
        menu-in-back-bar
        search-test-id="apps-search"
        @select="onMenu"
      >
        <template v-if="saving !== 'idle'" #headerActions>
          <span class="muted small apps-saving" role="status" data-testid="apps-saving" :title="saveStatus">
            <span v-if="saving === 'pending'" class="spinner xs" aria-hidden="true" />
            <Icon v-else name="check" :size="16" />
            <span :class="{ 'sr-only': compact }">{{ saveStatus }}</span>
          </span>
        </template>
        <template v-if="snap.installed.length" #actions>
          <button
            v-if="selected.size || onlySelected"
            type="button"
            class="chip-btn"
            :class="{ active: onlySelected }"
            :aria-pressed="onlySelected"
            data-testid="apps-selected-filter"
            @click="onlySelected = !onlySelected"
          >{{ tr('已选') }}</button>
          <button
            v-if="systemCount"
            type="button"
            class="chip-btn"
            :class="{ active: showSystem }"
            :aria-label="tr('包含系统应用')"
            :title="tr('包含系统应用')"
            :aria-pressed="showSystem"
            data-testid="apps-system"
            @click="showSystem = !showSystem"
          >{{ compact ? tr('系统') : tr('系统应用') }}</button>
        </template>
      </PageToolbar>
    </div>

    <EmptyState
      v-if="!snap.installed.length"
      variant="no-data"
      icon="apps"
      :title="tr('没有读取到已安装的应用')"
      :description="tr('请在系统设置中允许 Billow 读取应用列表，然后重新打开此页。')"
    />
    <EmptyState
      v-else-if="!visible.length"
      compact
      variant="no-match"
      :title="tr('没有匹配的应用')"
      :description="onlySelected && !selected.size ? tr('当前模式下还没有选中的应用。') : undefined"
    >
      <template #action>
        <button v-if="onlySelected || query" type="button" class="btn ghost sm" data-testid="apps-reset-filters" @click="resetAppFilters">{{ tr('重置筛选') }}</button>
        <button v-if="hiddenSystemMatch" type="button" class="btn ghost sm" @click="showSystem = true">{{ tr('包含系统应用') }}</button>
      </template>
    </EmptyState>

    <ul v-else ref="listElement" class="card list-card app-list" data-testid="app-list" @keydown.tab="onTab">
      <li v-if="before" aria-hidden="true" :style="{ height: before + 'px' }" />
      <li v-for="{ item: app, index } in rendered" :key="app.package_name" :data-window-index="index">
        <button
          :ref="observe"
          type="button"
          role="checkbox"
          class="app-row"
          :aria-checked="selected.has(app.package_name)"
          :data-app="app.package_name"
          :title="app.name + ' · ' + app.package_name"
          @click="toggle(app)"
        >
          <span v-if="bridge" class="app-icon" aria-hidden="true">
            <img v-if="icons[app.package_name]" :src="icons[app.package_name]" alt="" />
            <span v-else>{{ app.name.slice(0, 1).toUpperCase() }}</span>
          </span>
          <span class="app-text">
            <span class="app-name-row">
              <strong class="ellipsis"><HighlightText :text="app.name" :query="query" /></strong>
              <span v-if="app.system" class="muted small">{{ tr('系统') }}</span>
            </span>
            <span class="muted small ellipsis" dir="rtl"><bdi dir="ltr"><HighlightText :text="app.package_name" :query="query" /></bdi></span>
          </span>
          <span class="check-box" aria-hidden="true"><Icon v-if="selected.has(app.package_name)" name="check" :size="14" :stroke="2.6" /></span>
        </button>
      </li>
      <li v-if="after" aria-hidden="true" :style="{ height: after + 'px' }" />
    </ul>

    <Modal :open="Boolean(bulkConfirm)" :title="bulkConfirmTitle" @close="bulkConfirm = null">
      <p>{{ bulkConfirmDescription }}</p>
      <template #footer>
        <button type="button" class="btn ghost" @click="bulkConfirm = null">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn"
          :class="bulkConfirm === 'clear' ? 'danger' : 'primary'"
          data-testid="confirm-apps-bulk"
          @click="bulkConfirm && applyBulkAction(bulkConfirm)"
        >
          {{ bulkConfirm === 'clear' ? tr('确认清空') : tr('确认执行') }}
        </button>
      </template>
    </Modal>
  </div>
</template>

<style scoped>
.desktop-apps-head {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 16px 18px;
  border-radius: var(--radius-card);
  background: var(--surface);
  border: 1px solid var(--card-border);
}
.desktop-apps-master {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 14px;
}
.desktop-apps-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 4px;
}
.desktop-apps-scope {
  margin: 0;
  line-height: 1.5;
}
.desktop-apps-mode-row {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}
.desktop-apps-selected {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.app-split-chip {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding-right: 4px;
  max-width: 100%;
}
.desktop-apps-manual {
  display: flex;
  align-items: center;
  gap: 8px;
}
.desktop-apps-grid {
  list-style: none;
  margin: 0;
  padding: 0;
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(260px, 100%), 1fr));
  gap: 8px;
}
.desktop-proc-card {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 10px 12px;
  border-radius: var(--radius-control);
  background: var(--surface);
  border: 1px solid var(--card-border);
  text-align: left;
  transition: background var(--dur-fast) var(--ease), border-color var(--dur-fast) var(--ease);
}
.desktop-proc-card:hover:not(:disabled) {
  background: var(--hover);
}
.desktop-proc-card.selected {
  background: var(--accent-soft);
  border-color: transparent;
}
.desktop-proc-card:disabled {
  opacity: 0.6;
}
.desktop-proc-avatar {
  display: inline-grid;
  place-items: center;
  flex: none;
  width: 28px;
  height: 28px;
  border-radius: 7px;
  background: var(--surface-2);
  color: var(--text-2);
  font-size: var(--text-sm);
  font-weight: 640;
  overflow: hidden;
}
.desktop-proc-avatar img {
  width: 100%;
  height: 100%;
  object-fit: contain;
}
.desktop-proc-main {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}
.desktop-proc-path {
  font-size: var(--text-xs);
}
.desktop-proc-check {
  flex: none;
  color: var(--accent-ink);
}

.apps-controls.compact {
  gap: 6px;
}
.apps-summary-line {
  margin: 4px 0 0;
}
.apps-mode-apply-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 6px;
  padding: 6px 10px;
  border-radius: var(--radius-control);
  background: var(--accent-soft);
  color: var(--accent-ink);
}
.apps-presets {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}

.app-name-row {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  max-width: 100%;
}

.app-name-row > strong {
  flex: 0 1 auto;
  min-width: 0;
}

@media (hover: hover) {
  :global(.app-row:hover) {
    background: var(--hover);
  }
}

:global(.app-row:active) {
  background: var(--hover);
}
</style>

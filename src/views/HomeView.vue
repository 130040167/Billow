<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import ChainPath from '../components/ChainPath.vue'
import BrandMark from '../components/BrandMark.vue'
import EmptyState from '../components/EmptyState.vue'
import FlagText from '../components/FlagText.vue'
import GroupedList from '../components/GroupedList.vue'
import Icon from '../components/Icon.vue'
import ListRow from '../components/ListRow.vue'
import Modal from '../components/Modal.vue'
import GroupMark from '../components/GroupMark.vue'
import NodePickerModal from '../components/NodePickerModal.vue'
import PageHeader from '../components/PageHeader.vue'
import Segmented from '../components/Segmented.vue'
import Toggle from '../components/Toggle.vue'
import TrafficChart from '../components/TrafficChart.vue'
import {
  daysLeft,
  delayText,
  delayTone,
  effectiveGroupDelay,
  formatBytes,
  formatSpeed,
  usagePercent,
} from '../lib/format'
import { orderPickableGroups, pickPrimaryGroup } from '../lib/homeTelemetry'
import { canScanNativeQr, importQrFromCamera } from '../lib/qrImport'
import {
  lowQuotaMessage,
  parseInfoNodeQuota,
  resetDaysText,
  resolveProfileExpireSeconds,
} from '../lib/subscriptionQuota'
import { matchesTokens, splitQueryTokens } from '../lib/search'
import { requestProfileEdit, useProfileRecovery } from '../lib/profileRecovery'
import { useServerMode } from '../lib/webSession'
import {
  listTailscaleNodes,
  pickTailscaleNode,
  tailscaleEngineOf,
  tailscaleStage,
  tailscaleSummaryOf,
  type TailscaleTone,
} from '../lib/tailscaleStage'
import { useStore } from '../lib/store'
import { locale, t, tr } from '../lib/i18n'
import type { DelayKind, Mode, NodeGroup, ProfileItem, TrafficHistoryView } from '../lib/types'

const props = defineProps<{ compact?: boolean }>()
const store = useStore()
const snap = computed(() => store.snapshot.value)
const connected = store.connected
const serverMode = useServerMode()
const lanOn = computed(() => snap.value.settings.allow_lan ?? snap.value.config_values.allow_lan ?? false)
const lanHost = ref<string | null>(null)
const lanEndpoint = computed(() => {
  const port = snap.value.mixed_port ?? snap.value.settings.mixed_port ?? snap.value.config_values.mixed_port ?? 7890
  return lanOn.value && lanHost.value ? `${lanHost.value}:${port}` : null
})
watch([serverMode, lanOn, connected], async ([server, on], _, onCleanup) => {
  let valid = true
  onCleanup(() => { valid = false })
  lanHost.value = null
  if (!server || !on) return
  const host = await store.backend.lanAddress().catch(() => null)
  if (valid && typeof host === 'string') lanHost.value = host
}, { immediate: true })
const trafficHistoryEnabled = computed(() => Boolean(store.app.value?.traffic_history))
const desktop = computed(() => !store.isAndroid.value && !store.isIos.value)
const profile = computed(() => store.current.value)
const recovery = useProfileRecovery(store)
const currentRecovery = computed(() => profile.value && recovery.value[profile.value.id])
const activeProfileLabel = computed(
  () => profile.value?.name ?? (snap.value.custom_profile_active ? tr('纯自建节点') : null),
)
const enabledCustomNodeCount = computed(
  () => snap.value.custom_nodes.nodes.filter((item) => item.enabled).length,
)

const MODES: { id: Mode; label: string }[] = [
  { id: 'rule', get label() { return tr('规则') } },
  { id: 'global', get label() { return tr('全局') } },
  { id: 'direct', get label() { return tr('直连') } },
]
/** Rows listed before 展开其余; phones keep three and lead to the proxies page for the rest. */
const HOME_GROUP_LIMIT_COMPACT = 3
const HOME_GROUP_LIMIT_DESKTOP = 6
/** Read the label getters on every render so a language switch relabels the mode control. */
const modeOptions = computed(() => MODES.map(({ id, label }) => ({ id, label })))

const checkingVpn = computed(() => snap.value.packet_session_state === 'unknown' && !connected.value)
const takeoverOn = computed(() => serverMode.value || store.isIos.value || snap.value.packet_tunnel ? connected.value
  : store.isAndroid.value ? snap.value.vpn : snap.value.system_proxy || snap.value.tun)
const status = computed(() => {
  if (store.restarting.value) return { word: tr('重启中'), tone: 'pending' }
  if (store.connecting.value) return { word: connected.value ? tr('断开中') : tr('连接中'), tone: 'pending' }
  if (checkingVpn.value) return { word: tr('正在确认 VPN 状态'), tone: 'pending' }
  if (snap.value.kernel_running && !takeoverOn.value) return { word: tr('仅内核运行'), tone: 'on' }
  if (connected.value) return { word: tr('已连接'), tone: 'on' }
  return { word: tr('未连接'), tone: 'off' }
})

/** One control owns connect, disconnect and the empty-state add action (R24). */
const connectLabel = computed(() => {
  if (!store.hasProfiles.value) return tr('添加配置')
  if (checkingVpn.value) return tr('正在确认 VPN 状态')
  if (store.restarting.value) return tr('重启中')
  if (store.connecting.value) return connected.value ? tr('断开中') : tr('连接中')
  return connected.value ? tr('断开') : t('action.connect')
})

const modeBusy = computed(() => Boolean(store.busy.mode))
const canTest = computed(() => snap.value.kernel_running || snap.value.offline_node_test)
const activeConnectionCount = computed(() => snap.value.connection_total || snap.value.connections.length)
const hasSessionTraffic = computed(() => (snap.value.download_total ?? 0) > 0 || (snap.value.upload_total ?? 0) > 0)

/** Any running test blocks another; only a full run reads as 测速中 here. */
const testBlocked = computed(() => store.testing.value)
const testBusy = computed(() => store.activeTest.value?.kind === 'all')
const homeTestTitle = computed(() => {
  if (testBusy.value && store.testProgress.value.total > 0) {
    return tr('测速中 ({0}/{1})', { 0: store.testProgress.value.tested, 1: store.testProgress.value.total })
  }
  return tr('测试全部节点延迟')
})
const updateBusy = computed(() => (profile.value ? Boolean(store.busy[`update:${profile.value.id}`]) : false))

const pinnedGroups = computed(() => store.homePinnedGroups.value)

function isGroupPinned(name: string): boolean {
  return store.isHomeGroupPinned(name)
}

function togglePinGroup(name: string) {
  store.toggleHomePinnedGroup(name)
}

const wifiSceneActive = computed(() => Boolean(store.wifiScene.value.active))
const wifiSceneSsid = computed(() => store.wifiScene.value.active_ssid || store.wifiScene.value.current_ssid || '')
/** What the scene did comes first; a long network name is cut before it. */
const wifiSceneDetail = computed(() => {
  const action = store.wifiScene.value.overridden ? tr('已手动覆盖')
    : store.wifiScene.value.action === 'disconnect' ? tr('自动断开') : tr('自动切直连')
  return [action, wifiSceneSsid.value].filter(Boolean).join(' · ')
})

const hasSyncConflict = computed(
  () => store.syncStatus.value.phase === 'conflict' || Boolean(store.syncStatus.value.conflict),
)
const syncConflictDevice = computed(() => store.syncStatus.value.conflict?.remote_device?.trim() || '')

/** Color of the Tailscale state for a shared tone. */
function tailscaleTagTone(tone: TailscaleTone): 'accent' | 'ok' | 'warn' | 'danger' | '' {
  if (tone === 'good') return 'ok'
  if (tone === 'warn') return 'warn'
  if (tone === 'poor') return 'danger'
  if (tone === 'accent') return 'accent'
  return ''
}

/**
 * Restrained Home Tailscale entry (R7): rendered only when an enabled Tailscale
 * node exists or official coexistence rules are saved; zero polling. The badge
 * comes from the shared stage model (ADR-1), so it never says "configured"
 * while the kernel is stopped or the node is not in the running config.
 */
const tailscaleEntry = computed<{
  badge: string
  tone: 'accent' | 'ok' | 'warn' | 'danger' | ''
  summary: string
} | null>(() => {
  if (!store.tailscaleFeatureEnabled.value) return null
  const s = snap.value
  const summary = tailscaleSummaryOf(store, serverMode.value)
  const enabledNodes = listTailscaleNodes(s).filter((item) => item.enabled)
  if (!enabledNodes.length && !summary.bypass) return null

  const tone = tailscaleTagTone(summary.tone)
  if (summary.kind === 'coexist' || !enabledNodes.length) {
    return {
      badge: tr('共存中'),
      tone: 'ok',
      summary:
        summary.bypass === 'network'
          ? tr('官方客户端共存 · 整个 Tailnet 网段')
          : tr('官方客户端共存 · {0}', { 0: summary.bypass }),
    }
  }

  const routing = s.settings.tailscale_routing
  // Same node the badge describes (shared pick), so badge and summary never disagree.
  const node = pickTailscaleNode(listTailscaleNodes(s), [routing?.node_name ?? '']) ?? enabledNodes[0]!
  const extra = enabledNodes.length > 1 ? ` +${enabledNodes.length - 1}` : ''
  const label = `${node.name}${extra}`

  if (summary.kind === 'conflict') {
    return { badge: summary.label, tone, summary: tr('{0} · 与官方共存规则重叠，点击处理', { 0: label }) }
  }
  if (summary.kind === 'online') {
    const status = store.tailscaleStatuses.value[node.runtimeName] ?? store.tailscaleStatuses.value[node.name]
    const ip = status?.self_node.ips[0] ?? ''
    const peers = status?.peers ?? []
    const onlinePeers = peers.filter((peer) => peer.online).length
    const text = [
      label,
      ip,
      peers.length ? tr('{0}/{1} 台设备在线', { 0: onlinePeers, 1: peers.length }) : '',
    ]
      .filter(Boolean)
      .join(' · ')
    return { badge: summary.label, tone, summary: text }
  }
  if (summary.kind === 'pending-auth' || summary.kind === 'unauthorized') {
    return { badge: summary.label, tone, summary: tr('{0} · 点击完成设备授权', { 0: label }) }
  }
  if (summary.kind === 'key-expired' || summary.kind === 'error') {
    return { badge: summary.label, tone, summary: tr('{0} · 点击查看状态或重置身份', { 0: label }) }
  }
  if (summary.kind === 'mihomo-ready' && s.tailscale_routing_state?.status === 'active') {
    return { badge: summary.label, tone, summary: tr('{0} · 托管分流与 MagicDNS 已启用', { 0: label }) }
  }
  // Every other stage names its single next step (start kernel, overlay, add a key…).
  const stage = tailscaleStage({
    engine: tailscaleEngineOf(store),
    kernelRunning: s.kernel_running,
    controllerReady: s.packet_controller_ready,
    node,
    hasActiveProfile: Boolean(s.active_id || s.custom_profile_active),
    phase: node.runtimeName ? store.tailscaleStatuses.value[node.runtimeName]?.phase ?? null : null,
    routingEnabled: Boolean(routing?.enabled),
  })
  if (!stage.primary || stage.stage === 'checking') {
    return { badge: summary.label, tone, summary: tr('{0} · 点击管理授权与拓扑', { 0: label }) }
  }
  return { badge: summary.label, tone, summary: `${label} · ${stage.primary.label}` }
})

/**
 * The exit IP row belongs to automatic lookup; one-off queries live in Diagnostics.
 * Showing it never asks: only automatic mode or opening the sheet sends a request (R3).
 */
const showExitIpRow = computed(() => store.autoExitIp.value)

/** Regional indicator pair for an ISO country code; drawn by the system font, no network asset. */
function countryFlag(code: string | undefined): string {
  if (!code || !/^[A-Z]{2}$/.test(code)) return ''
  return String.fromCodePoint(...[...code].map((letter) => 0x1f1e6 + letter.charCodeAt(0) - 65))
}

/** The carrier by name; its AS number is in the tooltip and the sheet. */
const exitIsp = computed(() => {
  const [, as = '', name = ''] = /^(?:(AS\d+)\s+)?(.*)$/.exec(store.exitIp.value?.isp ?? '') ?? []
  return { as, name: name || '—' }
})

/** A failed refresh keeps the previous address, so its reason stands beside the note that it is old. */
const exitIpFailure = computed(() =>
  store.exitIpError.value && !store.exitIpBusy.value ? tr(store.exitIpError.value) : '',
)

/** Flag before the region while exit IP details are on; the full details live in the sheet. */
const exitIpFlag = computed(() =>
  store.app.value?.exit_ip_details ? countryFlag(store.exitIp.value?.country_code) : '',
)

/**
 * 今日用量 (R7): read from the existing traffic history only while the card is on;
 * refreshed on mount, when turned on and when the connection changes, never on a timer.
 */
const todayUsageOn = computed(() => Boolean(store.app.value?.home_today_usage))
const todayUsage = ref<TrafficHistoryView | null>(null)
let todayUsageSeq = 0
async function loadTodayUsage() {
  if (!todayUsageOn.value) {
    todayUsage.value = null
    return
  }
  const seq = ++todayUsageSeq
  try {
    const view = await store.backend.trafficHistory('today', null, null)
    if (seq === todayUsageSeq && todayUsageOn.value) todayUsage.value = view
  } catch (error) {
    console.error(error)
  }
}
watch(
  [todayUsageOn, () => snap.value.connected, () => store.trafficStatsOpen.value, trafficHistoryEnabled],
  ([on, , statsOpen]) => {
    if (!on) {
      todayUsageSeq += 1
      todayUsage.value = null
      return
    }
    if (!statsOpen) void loadTodayUsage()
  },
  { immediate: true },
)
const todaySummary = computed(() => {
  const view = todayUsage.value
  if (!view) return null
  let upload = 0
  let download = 0
  let direct = 0
  for (const entry of view.entries) {
    if (entry.date !== view.today) continue
    upload += entry.upload
    download += entry.download
    if (entry.direct) direct += entry.upload + entry.download
  }
  const total = upload + download
  return { upload, download, total, proxyShare: total > 0 ? Math.round(((total - direct) / total) * 100) : null }
})

const showAllGroups = ref(false)
/** Config `hidden: true` groups stay out of the picker; chains below still pass through them (R29). The groups card also lists url-test / fallback groups, which can be pinned like select groups (R28). */
const allPickableGroups = computed(() =>
  orderPickableGroups(store.nodeCatalog.value, snap.value.mode, pinnedGroups.value),
)
const primaryGroup = computed(() =>
  pickPrimaryGroup(store.nodeCatalog.value, snap.value.mode, pinnedGroups.value),
)
/** The primary group is already named in the connection block (R3). */
const secondaryPickableGroups = computed(() => {
  if (snap.value.mode === 'direct' || !primaryGroup.value) return allPickableGroups.value
  const primaryName = primaryGroup.value.name
  return allPickableGroups.value.filter((group) => group.name !== primaryName)
})
const groupLimit = computed(() => (props.compact ? HOME_GROUP_LIMIT_COMPACT : HOME_GROUP_LIMIT_DESKTOP))
const manualGroups = computed(() =>
  showAllGroups.value && !props.compact
    ? secondaryPickableGroups.value
    : secondaryPickableGroups.value.slice(0, groupLimit.value),
)
const hiddenGroupCount = computed(() =>
  props.compact ? 0 : Math.max(0, secondaryPickableGroups.value.length - groupLimit.value),
)
const showGroupsSection = computed(
  () => allPickableGroups.value.length === 0 || secondaryPickableGroups.value.length > 0,
)

function openProfileOverride(id: string) {
  store.overrideRequest.value = { id, append: '' }
  store.go('profiles')
}

function recover(item: ProfileItem, fromSheet = false) {
  const action = recovery.value[item.id]!.action
  if (action === 'retry') {
    if (fromSheet) refreshFromSheet(item)
    else void store.update(item.id)
    return
  }
  profileSheetOpen.value = false
  if (action === 'override') openProfileOverride(item.id)
  else if (action === 'logs') store.go('logs')
  else requestProfileEdit(store, item.id, action === 'key')
}

const profileSheetOpen = ref(false)
const profileSheetQuery = ref('')
const switchingProfileId = ref<string | null>(null)
const sheetFailure = ref<{ id: string; reason: string } | null>(null)
const refreshedInSheet = ref(new Set<string>())
const sheetRefreshStatus = computed(() => {
  const status: Record<string, 'success' | 'error'> = {}
  for (const id of refreshedInSheet.value) {
    const update = store.profileUpdates[id]
    if (update?.state === 'failure') status[id] = 'error'
    if (update?.state === 'success' && !recovery.value[id]?.reason) status[id] = 'success'
  }
  return status
})
const pickerGroupName = ref<string | null>(null)
const pickerGroup = computed(() =>
  pickerGroupName.value ? store.nodeIndex.value.byName.get(pickerGroupName.value) ?? null : null,
)
const welcomeDragging = ref(false)

function openNodePicker(groupName: string) {
  pickerGroupName.value = groupName
}
function closeNodePicker() {
  pickerGroupName.value = null
}
const orderedProfiles = computed(() => snap.value.profiles)

function profileHost(url?: string | null): string {
  if (!url) return ''
  try {
    return new URL(url).hostname
  } catch {
    return url
  }
}

const profileSheetTokens = computed(() => splitQueryTokens(profileSheetQuery.value))
const showProfileSheetSearch = computed(
  () => orderedProfiles.value.length > 1 || profileSheetQuery.value.trim().length > 0,
)
const filteredSheetProfiles = computed(() => {
  const tokens = profileSheetTokens.value
  if (!tokens.length) return orderedProfiles.value
  return orderedProfiles.value.filter((item) => matchesTokens(`${item.name} ${profileHost(item.source)}`, tokens))
})

function isEnablingProfile(id: string): boolean {
  return switchingProfileId.value === id || Boolean(store.busy[`enable:${id}`])
}

function isUpdatingProfile(id: string): boolean {
  return Boolean(store.busy[`update:${id}`])
}

const isSheetSwitching = computed(
  () => switchingProfileId.value !== null || snap.value.profiles.some((item) => Boolean(store.busy[`enable:${item.id}`])),
)

function sheetFailureFor(id: string): string | null {
  return sheetFailure.value?.id === id ? sheetFailure.value.reason : null
}

function openProfileSheet() {
  sheetFailure.value = null
  profileSheetQuery.value = ''
  refreshedInSheet.value.clear()
  profileSheetOpen.value = true
}

function closeProfileSheet() {
  if (isSheetSwitching.value) return
  profileSheetOpen.value = false
}

function refreshFromSheet(item: ProfileItem) {
  if (item.kind !== 'subscription' || isSheetSwitching.value || isUpdatingProfile(item.id)) return
  refreshedInSheet.value.add(item.id)
  void store.update(item.id)
}

function sheetInitialFocus(): HTMLElement | null | undefined {
  if (typeof window !== 'undefined' && window.matchMedia?.('(pointer: coarse)').matches === true) {
    return undefined
  }
  const currentId = profile.value?.id ?? orderedProfiles.value[0]?.id
  if (!currentId) return undefined
  return document.querySelector<HTMLElement>(`[data-testid="sheet-profile-${CSS.escape(currentId)}"]`)
}

async function switchFromSheet(target: ProfileItem) {
  if (isSheetSwitching.value) return
  if (target.current) {
    sheetFailure.value = null
    profileSheetOpen.value = false
    return
  }
  switchingProfileId.value = target.id
  sheetFailure.value = null
  try {
    const result = await store.enable(target.id)
    const after = result?.profiles.find((item) => item.id === target.id)
    const succeeded = Boolean(
      result && result.active_id === target.id && after?.current && !after.failure && !after.override_error,
    )
    if (succeeded) {
      sheetFailure.value = null
      profileSheetOpen.value = false
      return
    }
    const reason =
      after?.failure ||
      after?.override_error ||
      (result ? result.failure || result.notice || result.input_error : null) ||
      store.lastRunError.value ||
      tr('配置未能启用')
    sheetFailure.value = { id: target.id, reason }
  } finally {
    switchingProfileId.value = null
  }
}

function addFromSheet() {
  if (isSheetSwitching.value) return
  profileSheetOpen.value = false
  store.adding.value = true
}
function manageFromSheet() {
  if (isSheetSwitching.value) return
  profileSheetOpen.value = false
  store.go('profiles')
}

const allowWelcomeDrag = computed(() => desktop.value && !props.compact)

function onWelcomeDragOver() {
  if (!allowWelcomeDrag.value) return
  welcomeDragging.value = true
}

function onWelcomeDragLeave(event: DragEvent) {
  const current = event.currentTarget as HTMLElement | null
  const next = event.relatedTarget as Node | null
  if (current && next && current.contains(next)) return
  welcomeDragging.value = false
}

function onWelcomeDrop(event: DragEvent) {
  welcomeDragging.value = false
  if (!allowWelcomeDrag.value) return
  void importFile(event.dataTransfer?.files?.[0])
}

const fileInput = ref<HTMLInputElement | null>(null)

function onWelcomeFile(event: Event) {
  const input = event.target as HTMLInputElement
  void importFile(input.files?.[0])
  input.value = ''
}

async function importFile(file: File | undefined) {
  if (!file || store.busy.add) return
  const before = snap.value.profiles.length
  await store.addLocal(file.name.replace(/\.(ya?ml|txt)$/i, ''), await file.text())
  if (snap.value.profiles.length > before) {
    store.toast(tr('已导入 {0}', { 0: file.name }), 'success')
    const added = snap.value.profiles[snap.value.profiles.length - 1]
    if (!snap.value.active_id && added) void store.enable(added.id)
  }
}

/** Phones scan with the system camera; desktops read codes from an image in the add dialog. */
const canScan = computed(() => store.isAndroid.value || store.isIos.value || canScanNativeQr())
const scanning = ref(false)

async function scanQr() {
  if (scanning.value) return
  scanning.value = true
  try {
    const outcome = await importQrFromCamera()
    if (outcome.status === 'cancelled') return
    if (outcome.status !== 'ok') {
      const reason = outcome.status === 'denied' ? tr('未获得相机权限，请在系统设置中允许访问相机，或改为从图片识别')
        : outcome.status === 'unavailable' ? tr('当前设备不支持相机扫码，请改为从图片识别')
          : outcome.status === 'unsupported' ? tr('二维码内容不是受支持的订阅链接或节点分享链接')
            : tr('没有识别到二维码')
      store.toast(reason, 'error')
      return
    }
    if (outcome.route.kind === 'nodes') {
      if (!store.customNodesVisible.value) await store.setCustomNodesFeatureEnabled(true)
      store.customNodeImportRequest.value = outcome.route.raw
      store.go('profiles')
      return
    }
    const link = outcome.route.kind === 'install-link' ? outcome.route.raw
      : `billow://install-config?url=${encodeURIComponent(outcome.route.url)}`
    const result = await store.stageInstallLink(link)
    if (result?.input_error) store.toast(tr(result.input_error), 'error')
  } finally {
    scanning.value = false
  }
}

/** Fallback quota parsed from subscription info pseudo-nodes when HTTP subscription-userinfo header is absent (shared with ProfilesView). */
const infoNodeQuota = computed(() => parseInfoNodeQuota(profile.value, store.nodeCatalog.value))

/** End of the plan in Unix seconds, from the subscription header or an info node such as `套餐到期：2027-06-01`. */
const expireSeconds = computed(() => resolveProfileExpireSeconds(profile.value, infoNodeQuota.value))
/** Days until the plan ends; re-read at each day boundary while Home stays open. */
const expireDays = ref<number | null>(null)
watch(expireSeconds, (expire, _, onCleanup) => {
  let timer: ReturnType<typeof setTimeout> | undefined
  function refresh() {
    const now = Date.now()
    expireDays.value = expire == null ? null : daysLeft(expire, now)
    if (expire == null || expire * 1000 <= now) return
    const day = 86_400_000
    timer = setTimeout(refresh, (expire * 1000 - now) % day || day)
  }
  refresh()
  onCleanup(() => clearTimeout(timer))
}, { immediate: true })

/** "2月8日", with the year only when the day alone could be read as a nearer one. */
function planDate(seconds: number): string {
  return new Intl.DateTimeFormat(locale.value === 'en' ? 'en-US' : 'zh-CN', {
    month: locale.value === 'en' ? 'short' : 'long',
    day: 'numeric',
    year: daysLeft(seconds) > 300 ? 'numeric' : undefined,
  }).format(new Date(seconds * 1000))
}

/** The plan in one figure and one line; null while the subscription reports nothing (R3). */
const plan = computed<{ label: string; value: string; note: string; tone: '' | 'warn' | 'danger'; title: string; percent: number | null } | null>(() => {
  const item = profile.value
  if (!item) return null
  const info = infoNodeQuota.value
  const headerPercent = usagePercent(item.used, item.total)
  const percent = headerPercent ?? info?.usage?.percent ?? null
  const days = expireDays.value
  if (percent == null && !info?.remaining && days == null) return null

  let label = tr('订阅余量')
  let value = tr('不限流量')
  let total = ''
  let title = ''
  if (headerPercent != null) {
    value = formatBytes(Math.max(0, item.total! - item.used!))
    total = formatBytes(item.total)
    title = tr('已用 {0} / {1}（{2}%）', { 0: formatBytes(item.used), 1: total, 2: Math.round(headerPercent) })
  } else if (info?.remaining) {
    value = info.remaining.value
    total = info.usage?.total ?? ''
  } else if (info?.usage) {
    label = tr('订阅用量')
    value = `${info.usage.used} / ${info.usage.total}`
  }

  // An info node names the last day itself; its end is stored as the following midnight.
  const lastDay = (expireSeconds.value ?? 0) - (item.expire ? 0 : 1)
  const low = lowQuotaMessage(percent)
  const ending = days == null ? ''
    : days < 0 ? tr('已过期')
      : days <= 1 ? tr('1 天内到期')
        // Same wording as the profiles page: today counts, so an info node dated tomorrow has 2 days left.
        : days <= 7 ? tr('剩 {0} 天到期', { 0: days })
          : tr('{0}到期', { 0: planDate(lastDay) })
  const reset = info?.resetDays ? resetDaysText(info.resetDays.value) : ''
  return {
    label,
    value,
    note: [low ?? (total ? tr('共 {0}', { 0: total }) : ''), ending, reset].filter(Boolean).join(tr('，')),
    tone: (percent ?? 0) >= 98 || (days ?? 0) < 0 ? 'danger' : low || (days != null && days <= 7) ? 'warn' : '',
    title,
    percent: percent == null ? null : Math.max(0, Math.min(100, percent)),
  }
})

/** Home failure banner: the store owns it so a retry clears it even when the backend keeps the reason. */
const failureText = computed(() => store.lastActionError.value)
const failureSettingsAction = computed<{ label: string; tab: 'network' | 'tun'; focus?: string } | null>(() => {
  if (!failureText.value) return null
  const hint = snap.value.failure_hint
  if (hint === 'port') return { get label() { return tr('更换端口') }, tab: 'network', focus: 'mixed-port' }
  if (hint === 'tun') return { get label() { return tr('TUN 设置') }, tab: 'tun' }
  return null
})

/** An update or load failure of the active profile, unless the failure above already says the same. */
const profileFailure = computed(() => {
  const current = currentRecovery.value
  if (!current?.reason) return null
  if (current.action === 'retry' && failureText.value && tr(failureText.value) === tr(current.reason)) return null
  return current
})
type NoticeId = 'kill-switch' | 'failure' | 'profile' | 'override' | 'sync'
/** Most severe first, in the order of the template. */
const notices = computed<NoticeId[]>(() => {
  const own = store.hasProfiles.value
  const active: [NoticeId, boolean][] = [
    ['kill-switch', store.killSwitchBlock.value.blocking],
    ['failure', own && Boolean(failureText.value)],
    ['profile', own && Boolean(profileFailure.value)],
    ['override', own && Boolean(profile.value?.override_error)],
    ['sync', hasSyncConflict.value],
  ]
  return active.filter(([, on]) => on).map(([id]) => id)
})
/** Two rows keep the connect button on the first screen of a phone; Kill Switch and a failed connection are always among them. */
const NOTICE_LIMIT = 2
const showAllNotices = ref(false)
const foldedNoticeCount = computed(() => Math.max(0, notices.value.length - NOTICE_LIMIT))
const shownNotices = computed(() => new Set(showAllNotices.value ? notices.value : notices.value.slice(0, NOTICE_LIMIT)))
watch(foldedNoticeCount, (count) => { if (!count) showAllNotices.value = false })

/** Session length sits on the status line, next to how traffic is taken over. */
const uptimeLabel = computed(() =>
  snap.value.connected && snap.value.kernel_uptime_secs != null ? uptimeText(snap.value.kernel_uptime_secs) : null,
)

const takeoverSummary = computed(() => {
  if (serverMode.value) {
    const scope = lanOn.value ? tr('局域网共享') : tr('仅本机代理')
    return snap.value.tun ? `${scope} · TUN` : scope
  }
  if (store.isAndroid.value || snap.value.packet_tunnel) return snap.value.vpn ? tr('VPN 已接管设备流量') : tr('VPN 未开启')
  const on: string[] = []
  if (snap.value.system_proxy) on.push(tr('系统代理'))
  if (snap.value.tun) on.push('TUN')
  return on.length ? tr('{0} 已开启', { 0: on.join(' · ') }) : tr('未接管系统流量')
})

const showDesktopTakeoverCard = computed(() => desktop.value && !snap.value.packet_tunnel)
/** The status word and the switches already say that traffic is taken over; only a missing takeover is spelled out (R2). */
const showRouteSummary = computed(
  () => !store.connectStage.value && (snap.value.kernel_running || connected.value) && !takeoverOn.value,
)
const showBareTakeoverActions = computed(
  () =>
    snap.value.kernel_running &&
    !takeoverOn.value &&
    !store.connecting.value &&
    (!showDesktopTakeoverCard.value || (!failureText.value && !connected.value)),
)
const bare = computed(() => snap.value.kernel_running && !takeoverOn.value)

const proxyDetail = computed(() => {
  const sp = snap.value.settings.system_proxy
  const host = sp.host.trim()
  const port = snap.value.mixed_port ?? snap.value.settings.mixed_port ?? 7890
  if (sp.mode === 'pac') {
    return host ? tr('PAC 自动分流 · {0}', { 0: host }) : tr('PAC 脚本自动分流')
  }
  if (host && host !== '127.0.0.1') {
    return `${host}:${port}`
  }
  return null
})

const tunSubtitle = computed(() => {
  const stack = snap.value.settings.tun.stack?.trim()
  return snap.value.tun && stack ? tr('{0} 栈 · 全局接管', { 0: stack.toUpperCase() }) : tr('虚拟网卡接管全部流量')
})

/** The hero's first line answers "is my traffic going through Billow?", not just "is the kernel up?". */
const heroEyebrow = computed(() => {
  if (store.connecting.value) return tr('请稍候')
  if (store.isIos.value || snap.value.packet_tunnel) return connected.value ? tr('VPN 已接管设备流量') : tr('VPN 未开启')
  if (!snap.value.kernel_running) return tr('代理未运行')
  if (store.isAndroid.value) {
    return snap.value.vpn ? tr('VPN 已接管设备流量') : tr('VPN 未开启 · 未接管设备流量')
  }
  if (takeoverOn.value) return takeoverSummary.value
  const port = snap.value.mixed_port
  return port ? tr('未接管系统流量 · 仅端口 {0} 可用', { 0: port }) : tr('未接管系统流量')
})

/** Beside 仅内核运行 and 启用 VPN the line only has to add that traffic is not covered; screen readers get it in full. */
const eyebrowParts = computed(() => {
  const text = heroEyebrow.value
  const cut = store.isAndroid.value && showRouteSummary.value ? text.indexOf(' · ') + 3 : 0
  return cut > 3 ? { lead: text.slice(0, cut), text: text.slice(cut) } : { lead: '', text }
})

/** "930 KB/s" → value + unit, so the number carries the weight and the unit stays quiet. */
function speedParts(value: number | null | undefined): { value: string; unit: string } {
  const text = formatSpeed(value)
  const cut = text.lastIndexOf(' ')
  return cut > 0 ? { value: text.slice(0, cut), unit: text.slice(cut + 1) } : { value: text, unit: '' }
}

function uptimeText(seconds: number): string {
  const total = Math.max(0, Math.floor(seconds))
  const days = Math.floor(total / 86_400)
  const hours = Math.floor((total % 86_400) / 3600)
  const minutes = Math.floor((total % 3600) / 60)
  if (days > 0) return tr('{0} 天 {1} 时', { 0: days, 1: hours })
  if (hours > 0) return tr('{0} 时 {1} 分', { 0: hours, 1: minutes })
  return minutes > 0 ? tr('{0} 分', { 0: minutes }) : tr('不到 1 分')
}

/** Traffic since connecting belongs to the session length beside it. */
const sessionTotal = computed(() =>
  tr('已用 {0}', { 0: formatBytes((snap.value.download_total ?? 0) + (snap.value.upload_total ?? 0)) }))
const sessionTitle = computed(() =>
  `${tr('本次连接累计流量')}  ↓ ${formatBytes(snap.value.download_total ?? 0)}  ↑ ${formatBytes(snap.value.upload_total ?? 0)}`)
const showStatsEntry = computed(() => trafficHistoryEnabled.value && !todayUsageOn.value)
/** Items without data or switched off take no room; without any item the whole block goes (R3). */
const hasUsage = computed(() => Boolean(
  plan.value || snap.value.custom_profile_active || (todayUsageOn.value && todaySummary.value)
  || showExitIpRow.value || tailscaleEntry.value || showStatsEntry.value,
))

const groupNames = computed(() => new Set(store.nodeCatalog.value.map((group) => group.name)))

/** Latency belongs to the exit server. Untested groups and direct routes have no reading. */
function groupDelay(group: NodeGroup): { text: string; tone: string; delayKind: DelayKind | null; target: string } {
  const none = { text: '—', tone: 'none', delayKind: null as DelayKind | null, target: '' }
  const state = effectiveGroupDelay(group, store.nodeIndex.value, store.testResults.value)
  if (!state.target) return none
  const hasSessionMeasurement = Boolean(
    store.testResults.value[state.target]
      || store.testTimes.value[state.target]
      || (group.now && (store.testResults.value[group.now] || store.testTimes.value[group.now])),
  )
  if (!snap.value.connected && !hasSessionMeasurement) return { ...none, target: state.target }
  if (!state.failed && state.delay == null) return { ...none, target: state.target }
  const live = store.testResults.value[state.target]
  const nodeItem = group.nodes.find((node) => node.name === state.target) ?? store.nodeIndex.value.measured.get(state.target)
  const delayKind = state.failed ? null : (live ? (live.delay_kind ?? null) : (nodeItem?.delay_kind ?? null))
  return { text: delayText(state.delay, state.failed), tone: delayTone(state.delay, state.failed), delayKind, target: state.target }
}

/** A phone still shows relay servers and the exit, but skips policy-group prefixes. */
function groupRow(group: NodeGroup) {
  const chain = group.now ? store.nodeIndex.value.resolve(group.name) : []
  const path = chain.length ? chain : group.now ? [group.now] : []
  const hops = props.compact
    ? path.filter((hop, i) => i === path.length - 1 || (!groupNames.value.has(hop) && hop !== 'GLOBAL'))
    : path
  return { group, hops, delay: groupDelay(group), pinned: isGroupPinned(group.name) }
}

/** Built-in exits read as words in the list. */
const BUILTIN_EXITS: Record<string, string> = { DIRECT: '直连', REJECT: '拦截' }
const groupRows = computed(() => manualGroups.value.map((group) => {
  const row = groupRow(group)
  return { ...row, hops: row.hops.map((hop, index) => (index === row.hops.length - 1 && BUILTIN_EXITS[hop] ? tr(BUILTIN_EXITS[hop]) : hop)) }
}))
const primaryNode = computed(() => {
  const group = primaryGroup.value
  if (!group) return null
  const row = groupRow(group)
  const hops = row.hops.length ? row.hops : [group.name]
  return { ...row, hops }
})
const primaryTesting = computed(() => {
  const node = primaryNode.value
  if (!node) return false
  if (store.activeTest.value?.group === node.group.name) return true
  const target = node.delay.target || effectiveGroupDelay(node.group, store.nodeIndex.value, store.testResults.value).target
  return Boolean(target && store.pendingTests.value.has(target))
})
function retestPrimaryNode() {
  const node = primaryNode.value
  if (!node || !canTest.value || store.testing.value) return
  const target = node.delay.target || effectiveGroupDelay(node.group, store.nodeIndex.value, store.testResults.value).target
  if (target) void store.testNode(target)
  else void store.testGroup(node.group.name)
}

function onPrimary() {
  if (!store.hasProfiles.value) {
    store.adding.value = true
    return
  }
  void store.toggleConnection()
}
</script>

<template>
  <div class="page home">
    <PageHeader v-if="store.hasProfiles.value" class="home-title" :title="tr('首页')">
      <template #actions>
        <button
          type="button"
          class="home-profile-switch"
          :data-testid="compact ? 'mobile-profile-trigger' : 'home-profile-switch'"
          :aria-label="activeProfileLabel ? tr('当前配置：{0}，点击切换配置', { 0: activeProfileLabel }) : tr('选择配置')"
          :title="activeProfileLabel ? tr('当前配置：{0}（点击切换配置）', { 0: activeProfileLabel }) : undefined"
          @click="snap.profiles.length ? openProfileSheet() : store.go('profiles')"
        >
          <span class="home-profile-name">{{ activeProfileLabel ?? tr('选择配置') }}</span>
          <Icon name="chevron-down" :size="14" />
        </button>
      </template>
    </PageHeader>

    <!-- What needs attention, one row each, above everything else (R3). -->
    <div v-if="notices.length" class="grouped-list-body home-notices">
      <div v-if="shownNotices.has('kill-switch')" class="home-notice error" role="alert" data-testid="kill-switch-banner">
        <Icon name="shield" :size="18" class="home-notice-icon" />
        <div class="home-notice-text">
          <strong>{{ tr('Kill Switch 正在阻断网络') }}</strong>
          <span class="kill-switch-reason">{{ store.killSwitchBlock.value.reason ? tr(store.killSwitchBlock.value.reason) : tr('内核异常退出，已阻断全部流量以防真实 IP 泄漏') }}</span>
        </div>
        <div class="home-notice-actions">
          <button
            type="button"
            class="btn sm"
            :disabled="Boolean(store.busy.restoreNetwork)"
            data-testid="kill-switch-restore"
            @click="store.restoreNetwork()"
          >{{ tr('恢复网络') }}</button>
        </div>
      </div>

      <template v-if="store.hasProfiles.value">
        <div v-if="shownNotices.has('failure') && failureText" class="home-notice error" role="alert" data-testid="home-failure">
          <Icon name="alert" :size="18" class="home-notice-icon" />
          <div class="home-notice-text"><strong>{{ tr(failureText) }}</strong></div>
          <div class="home-notice-actions">
            <button
              v-if="failureSettingsAction"
              type="button"
              class="btn sm"
              data-testid="failure-open-settings"
              @click="store.openSettings(failureSettingsAction.tab, failureSettingsAction.focus)"
            >{{ failureSettingsAction.label }}</button>
            <button v-if="store.lastFailedAction.value" type="button" class="btn sm" data-testid="retry" @click="store.retryLastAction()">{{ tr('重试') }}</button>
            <button v-if="!connected && snap.kernel_running" type="button" class="btn ghost sm" data-testid="stop-failed-session" :disabled="store.connecting.value" @click="store.disconnect()">{{ tr('停止') }}</button>
            <button type="button" class="btn ghost sm" data-testid="failure-troubleshoot" @click="store.openTroubleshooting()">{{ tr('连接排障') }}</button>
            <button type="button" class="btn ghost sm" @click="store.go('logs')">{{ tr('查看日志') }}</button>
          </div>
        </div>

        <div v-if="shownNotices.has('profile') && profile && profileFailure" class="home-notice warn" role="alert" data-testid="home-profile-failure">
          <Icon name="alert" :size="18" class="home-notice-icon" />
          <div class="home-notice-text">
            <strong>{{ profile.kind === 'subscription' ? tr('订阅更新失败') : tr('配置加载失败') }}</strong>
            <span>{{ tr(profileFailure.reason ?? '') }}</span>
            <span v-if="profile.kind === 'subscription'" :title="profileFailure.attempt">{{ profileFailure.version }} · {{ profileFailure.success }}</span>
          </div>
          <div class="home-notice-actions">
            <button
              v-if="profile.kind !== 'subscription'"
              type="button"
              class="btn sm"
              data-testid="home-profile-open"
              @click="store.go('profiles')"
            >{{ tr('查看配置') }}</button>
            <button
              v-else-if="!(profile.override_error && profileFailure.action === 'override')"
              type="button"
              class="btn sm"
              :disabled="updateBusy"
              :aria-busy="updateBusy || undefined"
              :data-testid="`home-profile-${profileFailure.action}`"
              @click="recover(profile)"
            >
              <span v-if="updateBusy" class="spinner xs" aria-hidden="true" />
              {{ updateBusy ? tr('更新中') : profileFailure.label }}
            </button>
          </div>
        </div>

        <div v-if="shownNotices.has('override') && profile?.override_error" class="home-notice warn" role="alert" data-testid="home-override-error">
          <Icon name="alert" :size="18" class="home-notice-icon" />
          <div class="home-notice-text">
            <strong>{{ tr('覆写没有生效') }}</strong>
            <span>{{ tr(profile.override_error) }}</span>
          </div>
          <div class="home-notice-actions">
            <button type="button" class="btn sm" data-testid="home-override-fix" @click="openProfileOverride(profile.id)">{{ tr('修改覆写') }}</button>
          </div>
        </div>
      </template>

      <div v-if="shownNotices.has('sync')" class="home-notice warn" role="status" data-testid="home-sync-conflict">
        <Icon name="alert" :size="18" class="home-notice-icon" />
        <div class="home-notice-text">
          <strong>{{ tr('云同步有冲突') }}</strong>
          <span>{{ syncConflictDevice ? tr('「{0}」上的内容与本机不同，自动同步已暂停', { 0: syncConflictDevice }) : tr('云端内容与本机不同，自动同步已暂停') }}</span>
        </div>
        <div class="home-notice-actions">
          <button type="button" class="btn sm" data-testid="home-sync-conflict-open" @click="store.openSettings('backup', 'webdav-auto-sync')">{{ tr('前往处理') }}</button>
        </div>
      </div>

      <button
        v-if="foldedNoticeCount"
        type="button"
        class="home-notices-more"
        :aria-expanded="showAllNotices"
        data-testid="home-notices-more"
        @click="showAllNotices = !showAllNotices"
      >
        {{ showAllNotices ? tr('收起') : tr('另有 {0} 项', { 0: foldedNoticeCount }) }}
        <Icon name="chevron-down" :size="14" />
      </button>
    </div>

    <section
      v-if="!store.hasProfiles.value"
      class="home-welcome"
      :class="{ over: welcomeDragging && allowWelcomeDrag }"
      data-testid="welcome"
      @dragover.prevent="onWelcomeDragOver"
      @dragleave="onWelcomeDragLeave"
      @drop.prevent="onWelcomeDrop"
    >
      <BrandMark size="lg" />
      <h1 class="home-welcome-title" data-testid="status">{{ tr('欢迎使用 Billow') }}</h1>
      <p class="home-welcome-hint" data-testid="import-hint">
        {{ allowWelcomeDrag ? tr('粘贴订阅链接，或拖入 Clash / Mihomo YAML 文件。') : tr('粘贴订阅链接，或选择 Clash / Mihomo YAML 文件。') }}
      </p>
      <div class="home-welcome-actions">
        <button type="button" class="btn primary" data-testid="power" @click="store.adding.value = true">{{ tr('粘贴链接') }}</button>
        <button type="button" class="btn" :disabled="Boolean(store.busy.add)" data-testid="welcome-file" @click="fileInput?.click()">{{ tr('选择文件') }}</button>
        <button v-if="canScan" type="button" class="btn" :disabled="scanning" data-testid="welcome-scan" @click="scanQr">{{ tr('扫码') }}</button>
      </div>
      <input ref="fileInput" type="file" accept=".yaml,.yml,.txt" hidden data-testid="welcome-file-input" @change="onWelcomeFile" />
    </section>

    <!-- Same order on every width: connection, usage, groups (R3). -->
    <div v-else class="home-grid">
      <section class="home-connect" :class="[status.tone, { bare }]" data-testid="home-status">
        <div class="home-control-center home-hero-card" :class="[status.tone, { bare }]" data-testid="home-hero">
          <div class="home-state">
            <div class="home-status-head">
              <span class="home-status-dot" aria-hidden="true" />
              <h2 class="home-status-word" data-testid="status" aria-live="polite">{{ status.word }}</h2>
            </div>
            <div class="home-action" data-testid="home-action">
              <button
                type="button"
                class="home-power"
                :class="status.tone === 'pending' ? 'pending' : connected ? 'on' : 'off'"
                :disabled="status.tone === 'pending'"
                :aria-busy="status.tone === 'pending' || undefined"
                data-testid="power"
                @click="onPrimary"
              >
                <span v-if="status.tone === 'pending'" class="spinner sm" aria-hidden="true" data-testid="connect-spinner" />
                <Icon v-else name="power" :size="15" :stroke="2.3" class="home-power-icon" aria-hidden="true" />
                <span class="connect-label" :class="{ 'sr-only': status.tone === 'pending' }">{{ connectLabel }}</span>
              </button>
            </div>
            <!-- Keeps its line in every state, so the controls below never move (R3). -->
            <div class="home-status-line" :data-testid="bare ? 'takeover-hint' : undefined">
              <span v-if="store.connectStage.value" class="home-status-text" role="status">{{ store.connectStage.value }}</span>
              <span :class="showRouteSummary ? 'home-status-text' : 'sr-only'" data-testid="hero-eyebrow"><span v-if="eyebrowParts.lead" class="sr-only">{{ eyebrowParts.lead }}</span>{{ eyebrowParts.text }}</span>
              <span v-if="uptimeLabel && !store.connectStage.value && !showRouteSummary" data-testid="runtime-uptime">{{ uptimeLabel }}</span>
              <span v-if="snap.connected && hasSessionTraffic && !store.connectStage.value && !showRouteSummary && !(compact && wifiSceneActive)" class="home-session" :title="sessionTitle" data-testid="home-session-total">{{ sessionTotal }}</span>
              <!-- A Wi-Fi scene explains the state, so it stays on this line and leads to its settings. -->
              <button
                v-if="wifiSceneActive && !store.connectStage.value"
                type="button"
                class="home-scene"
                :title="`${tr('Wi-Fi 场景已生效')} · ${wifiSceneDetail}`"
                data-testid="home-wifi-scene-badge"
                @click="store.openSettings('network', 'wifi-scene')"
              >
                <Icon name="wifi" :size="14" />
                <span class="sr-only">{{ `${tr('Wi-Fi 场景已生效')} · ` }}</span>
                <span :class="showRouteSummary ? 'sr-only' : 'home-scene-text'">{{ wifiSceneDetail }}</span>
              </button>
              <span v-if="showBareTakeoverActions" class="home-bare-actions" data-testid="hero-bare-actions">
                <button
                  v-if="store.isAndroid.value"
                  type="button"
                  class="link-btn"
                  :disabled="store.connecting.value"
                  data-testid="hero-enable-vpn"
                  @click="store.connect()"
                >{{ tr('启用') }} VPN</button>
                <template v-else-if="!showDesktopTakeoverCard">
                  <button
                    type="button"
                    class="link-btn"
                    :disabled="Boolean(store.busy.proxy)"
                    :aria-busy="Boolean(store.busy.proxy) || undefined"
                    data-testid="hero-enable-proxy"
                    @click="store.setSystemProxy(true)"
                  >{{ tr('启用系统代理') }}</button>
                  <button
                    type="button"
                    class="link-btn"
                    :disabled="Boolean(store.busy.tun)"
                    :aria-busy="Boolean(store.busy.tun) || undefined"
                    data-testid="hero-enable-tun"
                    @click="store.setTun(true)"
                  >{{ tr('启用 TUN') }}</button>
                </template>
                <button v-if="!failureText && !connected" type="button" class="link-btn" data-testid="stop-bare-kernel" @click="store.disconnect()">{{ tr('停止') }}</button>
              </span>
            </div>
          </div>

          <div v-if="primaryNode && snap.mode !== 'direct'" class="home-node-row">
            <button
              type="button"
              class="home-node"
              data-testid="hero-node-pill"
              :title="tr('点击切换「{0}」节点', { 0: primaryNode.group.name })"
              @click="openNodePicker(primaryNode.group.name)"
            >
              <GroupMark :name="primaryNode.group.name" :type="primaryNode.group.group_type" :icon="primaryNode.group.icon" :size="34" class="home-node-mark" />
              <span class="home-node-text">
                <span class="home-node-kicker">
                  <span>{{ tr('当前节点') }}</span>
                  <template v-if="primaryNode.group.now">
                    <span aria-hidden="true">·</span>
                    <span class="home-node-group">{{ primaryNode.group.name }}</span>
                  </template>
                </span>
                <ChainPath class="home-node-name" :hops="primaryNode.hops" :groups="groupNames" fold />
              </span>
              <span
                v-if="primaryNode.delay.tone !== 'none'"
                class="delay home-node-delay"
                :class="primaryNode.delay.tone"
                :title="primaryNode.delay.delayKind === 'tcping' ? tr('TCPing 握手延迟：{0}', { 0: primaryNode.delay.text }) : undefined"
              >
                <span v-if="primaryNode.delay.delayKind === 'tcping'" class="home-delay-kind">TCP</span>
                {{ primaryNode.delay.text }}
              </span>
              <Icon name="chevron-right" :size="16" class="home-chevron" />
            </button>
            <span v-if="canTest || (!compact && primaryNode.pinned)" class="home-node-actions">
              <button
                v-if="canTest"
                type="button"
                class="icon-btn sm home-node-retest home-reveal touch-elsewhere"
                :disabled="store.testing.value"
                :aria-busy="primaryTesting || undefined"
                :title="tr('重测当前节点延迟')"
                :aria-label="tr('重测当前节点延迟')"
                data-testid="home-retest-primary"
                @click="retestPrimaryNode"
              >
                <span v-if="primaryTesting" class="spinner xs" aria-hidden="true" />
                <Icon v-else name="zap" :size="14" />
              </button>
              <button
                v-if="!compact && primaryNode.pinned"
                type="button"
                class="icon-btn sm home-reveal group-pin-btn active"
                aria-pressed="true"
                :aria-label="tr('取消置顶')"
                :title="tr('取消置顶')"
                :data-testid="`pin-group-${primaryNode.group.name}`"
                @click="togglePinGroup(primaryNode.group.name)"
              >
                <Icon name="pin" :size="14" />
              </button>
            </span>
          </div>
          <div v-else class="home-node-row home-node-note">
            <template v-if="snap.mode === 'direct'">
              <span>{{ tr('当前直连出站 · 不经过代理节点') }}</span>
              <button type="button" class="link-btn" :disabled="modeBusy" data-testid="home-switch-rule" @click="store.setMode('rule')">{{ tr('切回规则模式') }}</button>
            </template>
            <span v-else-if="!activeProfileLabel && !snap.profiles.length && snap.custom_nodes.nodes.length" data-testid="home-custom-only-hint">{{ tr('当前有 {0} 个自建节点，点击连接即可启用纯自建模式', { 0: snap.custom_nodes.nodes.length }) }}</span>
            <span v-else-if="!activeProfileLabel">{{ tr('选择一份配置后即可开启代理') }}</span>
            <span v-else>{{ snap.nodes_notice ? tr(snap.nodes_notice) : tr('这份配置没有可手动选择的代理组') }}</span>
          </div>

          <div class="home-controls" data-testid="control-card">
            <div class="home-mode" data-testid="mode-card">
              <div data-testid="mode-segmented">
                <Segmented
                  :model-value="snap.mode"
                  :options="modeOptions"
                  :label="tr('出站模式')"
                  :disabled="modeBusy"
                  block
                  @update:model-value="store.setMode"
                />
              </div>
              <!-- The disabled control shows a switch in progress; only screen readers need it in words. -->
              <p class="sr-only" aria-live="polite" data-testid="mode-hint">{{ modeBusy ? tr('切换中…') : '' }}</p>
            </div>

            <div v-if="showDesktopTakeoverCard" class="home-takeover" :class="{ web: serverMode }" data-testid="takeover-card">
              <div v-if="serverMode" class="home-takeover-cell" :class="{ on: lanOn }" data-testid="web-lan">
                <span class="home-takeover-label">{{ tr('局域网共享') }}</span>
                <button
                  type="button"
                  class="icon-btn home-takeover-settings home-reveal"
                  :title="tr('网络设置')"
                  :aria-label="tr('网络设置')"
                  @click="store.openSettings('network', 'allow-lan')"
                >
                  <Icon name="sliders" :size="13" />
                </button>
                <Toggle
                  :model-value="lanOn"
                  :busy="store.busy.settings"
                  :label="tr('局域网共享')"
                  data-testid="toggle-lan"
                  @update:model-value="(on) => store.saveSettings({ allow_lan: on })"
                />
              </div>
              <div v-else class="home-takeover-cell" :class="{ on: snap.system_proxy }" data-testid="takeover-tile-proxy">
                <span class="home-takeover-label">
                  <span>{{ tr('系统代理') }}</span>
                  <span v-if="proxyDetail" class="home-takeover-sub" :title="proxyDetail">{{ proxyDetail }}</span>
                </span>
                <button
                  type="button"
                  class="icon-btn home-takeover-settings home-reveal"
                  :title="tr('系统代理设置')"
                  :aria-label="tr('系统代理设置')"
                  data-testid="proxy-settings-link"
                  @click="store.openSettings('proxy')"
                >
                  <Icon name="sliders" :size="13" />
                </button>
                <Toggle
                  :model-value="snap.system_proxy"
                  :busy="store.busy.proxy"
                  :label="tr('系统代理')"
                  :title="proxyDetail || tr('浏览器与常规应用')"
                  data-testid="toggle-proxy"
                  @update:model-value="store.setSystemProxy"
                />
              </div>
              <div class="home-takeover-cell" :class="{ on: snap.tun }" data-testid="takeover-tile-tun">
                <span class="home-takeover-label">TUN</span>
                <button
                  type="button"
                  class="icon-btn home-takeover-settings home-reveal"
                  :title="tr('TUN 设置')"
                  :aria-label="tr('TUN 设置')"
                  data-testid="tun-settings-link"
                  @click="store.openSettings('tun')"
                >
                  <Icon name="sliders" :size="13" />
                </button>
                <Toggle
                  :model-value="snap.tun"
                  :busy="store.busy.tun"
                  :label="tr('TUN 模式')"
                  :title="tunSubtitle"
                  data-testid="toggle-tun"
                  @update:model-value="store.setTun"
                />
              </div>
              <!-- Its line stays while empty, so the address moves nothing when it appears. -->
              <div v-if="serverMode" class="home-lan">
                <button
                  v-if="lanEndpoint && connected"
                  type="button"
                  class="link-btn"
                  :title="tr('复制局域网代理地址')"
                  data-testid="web-lan-copy"
                  @click="store.copyText(lanEndpoint, tr('已复制局域网代理地址'))"
                >{{ lanEndpoint }} <Icon name="copy" :size="11" /></button>
                <span v-else-if="!lanOn">{{ tr('仅本机代理') }}</span>
              </div>
            </div>
          </div>
        </div>

        <!-- Folded away while disconnected. Side by side, the room stays so that the controls keep their place. -->
        <div class="home-telemetry home-telemetry-card" :class="{ idle: !snap.connected }" data-testid="home-telemetry">
          <template v-if="snap.connected">
            <div class="home-telemetry-head">
              <span class="home-telemetry-kicker">
                <Icon name="activity" :size="13" aria-hidden="true" />
                <span>{{ tr('实时速率') }}</span>
              </span>
              <div class="home-live-meta" data-testid="home-live-meta">
                <button type="button" class="home-live-link" data-testid="home-active-connections" :title="tr('查看实时连接')" @click="store.go('connections')">
                  {{ tr('{0} 个连接', { 0: activeConnectionCount }) }}<Icon name="chevron-right" :size="12" />
                </button>
              </div>
            </div>
            <div class="home-live">
              <div class="home-rates" data-testid="rates">
                <div class="home-rate">
                  <span class="rate-label down"><span class="rate-dot down" aria-hidden="true"><Icon name="down" :size="11" :stroke="2.4" /></span>{{ tr('下载') }}</span>
                  <span class="home-rate-value">{{ speedParts(snap.download).value }}<small>{{ speedParts(snap.download).unit }}</small></span>
                </div>
                <div class="home-rate">
                  <span class="rate-label up"><span class="rate-dot up" aria-hidden="true"><Icon name="up" :size="11" :stroke="2.4" /></span>{{ tr('上传') }}</span>
                  <span class="home-rate-value">{{ speedParts(snap.upload).value }}<small>{{ speedParts(snap.upload).unit }}</small></span>
                </div>
              </div>
            </div>
            <div class="home-chart" data-testid="traffic-card">
              <TrafficChart
                :up="store.traffic.value.up"
                :down="store.traffic.value.down"
                :height="compact ? 68 : 114"
                scale="sqrt"
                :samples="store.trafficSamples.value"
                :live="{ up: snap.upload, down: snap.download }"
                hide-legend
              />
            </div>
          </template>
          <div v-else class="home-idle">
            <span class="home-idle-icon" aria-hidden="true"><Icon name="activity" :size="20" /></span>
            <p>{{ tr('连接后显示实时速度') }}</p>
          </div>
        </div>
      </section>

      <section v-if="hasUsage" class="home-info home-info-grid" :aria-label="tr('用量')">
        <div v-if="plan" class="home-info-card" data-testid="profile-card">
          <button type="button" class="home-info-hit" :title="plan.title || undefined" data-testid="home-profile-manage" @click="store.go('profiles')">
            <span class="home-info-head">
              <span class="home-info-icon tone-accent" aria-hidden="true"><Icon name="layers" :size="13" /></span>
              <span class="home-info-label">{{ plan.label }}<span class="sr-only"> · {{ profile?.name }}</span></span>
              <span v-if="plan.percent != null" class="home-info-pct mono" :class="plan.tone" aria-hidden="true">{{ Math.round(plan.percent) }}%</span>
            </span>
            <span class="home-info-value" data-testid="home-plan-value">{{ plan.value }}</span>
            <span v-if="plan.percent != null" class="home-plan-bar" aria-hidden="true">
              <span
                class="home-plan-bar-fill"
                :class="plan.tone"
                :style="{ width: `${plan.percent > 0 ? Math.max(plan.percent, 2) : 0}%` }"
              />
            </span>
            <span class="home-info-note" :class="plan.tone" data-testid="home-plan-note">{{ plan.note }}</span>
            <Icon name="chevron-right" :size="15" class="home-chevron" />
          </button>
          <button
            v-if="profile?.kind === 'subscription'"
            type="button"
            class="link-btn home-update home-reveal touch-elsewhere"
            :title="currentRecovery?.success"
            :disabled="updateBusy"
            :aria-busy="updateBusy || undefined"
            data-testid="update-subscription"
            @click="store.update(profile.id)"
          >{{ updateBusy ? tr('更新中') : tr('更新') }}</button>
        </div>
        <div v-else-if="snap.custom_profile_active" class="home-info-card" data-testid="profile-card">
          <button type="button" class="home-info-hit" @click="store.openProfilesAction('custom-nodes')">
            <span class="home-info-head">
              <span class="home-info-icon tone-accent" aria-hidden="true"><Icon name="layers" :size="13" /></span>
              <span class="home-info-label">{{ tr('纯自建节点') }}</span>
            </span>
            <span class="home-info-value" data-testid="home-custom-profile-summary">{{ enabledCustomNodeCount }}</span>
            <span class="home-info-note">{{ tr('个节点已启用') }}</span>
            <Icon name="chevron-right" :size="15" class="home-chevron" />
          </button>
        </div>

        <!-- 今日用量: only while the Home preference is on. -->
        <div v-if="todayUsageOn && todaySummary" class="home-info-card">
          <button
            v-if="trafficHistoryEnabled || todaySummary.total"
            type="button"
            class="home-info-hit"
            :title="`↓ ${formatBytes(todaySummary.download)}  ↑ ${formatBytes(todaySummary.upload)}`"
            data-testid="today-usage-card"
            @click="store.openTrafficStats('day')"
          >
            <span class="home-info-head">
              <span class="home-info-icon tone-cyan" aria-hidden="true"><Icon name="activity" :size="13" /></span>
              <span class="home-info-label">{{ tr('今日用量') }}</span>
            </span>
            <span class="home-info-value" data-testid="today-usage-total">{{ formatBytes(todaySummary.total) }}</span>
            <span v-if="todaySummary.proxyShare != null" class="home-plan-bar" aria-hidden="true">
              <span
                class="home-plan-bar-fill share"
                :style="{ width: `${todaySummary.proxyShare > 0 ? Math.max(todaySummary.proxyShare, 2) : 0}%` }"
              />
            </span>
            <span v-if="todaySummary.proxyShare != null" class="home-info-note" data-testid="today-usage-share">{{ tr('代理占 {0}%', { 0: todaySummary.proxyShare }) }}</span>
            <span v-else class="home-info-note" data-testid="today-usage-empty">{{ tr('今天还没有记录到流量') }}</span>
            <Icon name="chevron-right" :size="15" class="home-chevron" />
          </button>
          <button v-else type="button" class="home-info-hit" data-testid="today-usage-enable" @click="store.setTrafficRecording(true)">
            <span class="home-info-head">
              <span class="home-info-icon tone-cyan" aria-hidden="true"><Icon name="activity" :size="13" /></span>
              <span class="home-info-label">{{ tr('今日用量') }}</span>
            </span>
            <span class="home-info-value action">{{ t('traffic.enable') }}</span>
            <span class="home-info-note" data-testid="today-usage-off">{{ tr('开启后开始统计') }}</span>
          </button>
        </div>

        <!-- Exit IP: the sheet holds copy, details and re-query. -->
        <div v-if="showExitIpRow" class="home-info-card home-info-card--wide">
          <button type="button" class="home-info-hit" :class="{ stale: store.exitIpStale.value }" data-testid="exit-ip-row" @click="store.openExitIpSheet()">
            <span class="home-info-head">
              <span class="home-info-icon tone-violet" aria-hidden="true"><Icon name="globe" :size="13" /></span>
              <span class="home-info-label">{{ t('exitIp.title') }}</span>
            </span>
            <span class="home-info-value mono">
              <span v-if="store.exitIpBusy.value" class="spinner sm" role="status" :aria-label="t('exitIp.querying')" data-testid="exit-ip-busy" />
              <span v-else-if="snap.connected && store.exitIp.value" :title="store.exitIp.value.ip" data-testid="exit-ip-value">{{ store.exitIp.value.ip }}</span>
              <span v-else class="muted" aria-hidden="true">—</span>
            </span>
            <span v-if="!snap.connected" class="home-info-note" data-testid="exit-ip-offline">{{ t('exitIp.offline') }}</span>
            <span v-else-if="exitIpFailure || store.exitIpStale.value" class="home-info-note" :class="exitIpFailure ? 'danger' : 'warn'" :title="exitIpFailure || undefined">
              <span v-if="exitIpFailure" role="alert" data-testid="exit-ip-error">{{ exitIpFailure }}</span>
              <span v-if="store.exitIpStale.value" data-testid="exit-ip-stale">{{ exitIpFailure ? ' · ' : '' }}{{ t('exitIp.changed') }}</span>
            </span>
            <span v-else-if="store.exitIp.value" class="home-info-note">
              <span v-if="exitIpFlag" class="home-flag" aria-hidden="true" data-testid="exit-ip-flag"><FlagText :text="exitIpFlag" /></span>
              <span data-testid="exit-ip-region" :title="t('exitIp.region', { region: store.exitIp.value.region || '—' })">{{ store.exitIp.value.region || '—' }}</span>{{ tr('，') }}<span data-testid="exit-ip-isp" :title="t('exitIp.isp', { isp: store.exitIp.value.isp || '—' })"><span v-if="exitIsp.as" class="sr-only">{{ `${exitIsp.as} ` }}</span>{{ exitIsp.name }}</span>
            </span>
            <span v-else class="home-info-note" data-testid="exit-ip-query">{{ store.exitIpBusy.value ? t('exitIp.querying') : tr('查看 IP、地区与运营商') }}</span>
            <Icon name="chevron-right" :size="15" class="home-chevron" />
          </button>
        </div>

        <!-- Tailscale: only once configured. -->
        <div v-if="tailscaleEntry" class="home-info-card home-info-card--wide">
          <button type="button" class="home-info-hit" data-testid="home-tailscale-row" @click="store.openSettings('tailscale')">
            <span class="home-info-head">
              <span class="home-info-icon tone-good" aria-hidden="true"><Icon name="shield" :size="13" /></span>
              <span class="home-info-label">Tailscale</span>
            </span>
            <span class="home-info-value" :class="tailscaleEntry.tone" data-testid="home-tailscale-badge">{{ tailscaleEntry.badge }}</span>
            <span class="home-info-note" :class="tailscaleEntry.tone" :title="tailscaleEntry.summary" data-testid="home-tailscale-summary">{{ tailscaleEntry.summary }}</span>
            <Icon name="chevron-right" :size="15" class="home-chevron" />
          </button>
        </div>

        <!-- Way to the statistics while today's usage is off. -->
        <div v-if="showStatsEntry" class="home-info-card">
          <button type="button" class="home-info-hit" data-testid="home-traffic-stats" @click="store.openTrafficStats()">
            <span class="home-info-head">
              <span class="home-info-icon tone-cyan" aria-hidden="true"><Icon name="activity" :size="13" /></span>
              <span class="home-info-label">{{ t('traffic.viewStats') }}</span>
            </span>
            <span class="home-info-value action">{{ tr('查看') }}</span>
            <span class="home-info-note">{{ tr('按日、周、月查看用量') }}</span>
            <Icon name="chevron-right" :size="15" class="home-chevron" />
          </button>
        </div>
      </section>

      <GroupedList v-if="showGroupsSection" class="home-groups" :class="{ 'direct-dim': snap.mode === 'direct' }" :title="tr('常用代理组')" data-testid="groups-card">
        <template #action>
          <button v-if="snap.connected && manualGroups.length && testBusy" type="button" class="link-btn" data-testid="home-cancel-test" @click="store.cancelNodeTest()">{{ tr('取消') }}</button>
          <button
            v-if="snap.connected && manualGroups.length"
            type="button"
            class="link-btn"
            :disabled="testBlocked"
            :aria-busy="testBusy || undefined"
            :title="homeTestTitle"
            data-testid="home-test-all"
            @click="store.testAll()"
          >{{ testBusy ? tr('测速中') : tr('测速') }}</button>
          <button type="button" class="link-btn" :aria-label="tr('查看全部代理组')" data-testid="home-all-groups" @click="store.go('proxies')">{{ tr('全部') }}</button>
        </template>
        <p v-if="!manualGroups.length" class="home-empty">{{ snap.nodes_notice ? tr(snap.nodes_notice) : tr('这份配置没有可手动选择的代理组') }}</p>
        <ListRow
          v-for="{ group, hops, delay, pinned } in groupRows"
          :key="group.name"
          class="group-row"
          :data-group="group.name"
          :title="group.name"
          clickable
          @click="openNodePicker(group.name)"
        >
          <template #leading>
            <GroupMark :name="group.name" :type="group.group_type" :icon="group.icon" :size="32" />
          </template>
          <template #subtitle>
            <span class="group-row-sub">
              <ChainPath v-if="hops.length" :hops="hops" :groups="groupNames" fold data-testid="home-group-now" />
              <span v-else-if="group.kind === 'auto'" class="group-row-wait">{{ tr('连接后自动优选') }}</span>
              <span v-if="group.fixed" class="plain-tag" :title="tr('已固定使用 {0}', { 0: group.fixed })" data-testid="home-group-fixed">{{ tr('已固定') }}</span>
            </span>
          </template>
          <template #value>
            <span class="group-row-side">
              <span class="group-row-delay">
                <span
                  v-if="delay.tone !== 'none'"
                  class="delay home-group-delay"
                  :class="delay.tone"
                  :title="delay.delayKind === 'tcping' ? tr('TCPing 握手延迟：{0}', { 0: delay.text }) : undefined"
                  data-testid="home-group-delay"
                >
                  <span v-if="delay.delayKind === 'tcping'" class="home-delay-kind">TCP</span>
                  {{ delay.text }}
                </span>
              </span>
            </span>
          </template>
          <!-- Phones test from the node picker the row opens, and pin from the group's menu on the proxies page. -->
          <template v-if="!compact" #reveal>
            <button
              v-if="canTest"
              type="button"
              class="icon-btn sm"
              :disabled="store.testing.value"
              :aria-busy="store.activeTest.value?.group === group.name || undefined"
              :aria-label="tr('测试「{0}」延迟', { 0: group.name })"
              :title="tr('测试「{0}」延迟', { 0: group.name })"
              :data-testid="`home-test-group-${group.name}`"
              @click="store.testGroup(group.name)"
            >
              <span v-if="store.activeTest.value?.group === group.name" class="spinner xs" aria-hidden="true" />
              <Icon v-else name="zap" :size="14" />
            </button>
            <button
              type="button"
              class="icon-btn sm group-pin-btn"
              :class="{ active: pinned }"
              :aria-pressed="pinned"
              :aria-label="pinned ? tr('取消置顶') : tr('置顶')"
              :title="pinned ? tr('取消置顶') : tr('置顶')"
              :data-testid="`pin-group-${group.name}`"
              @click="togglePinGroup(group.name)"
            >
              <Icon name="pin" :size="14" />
            </button>
          </template>
        </ListRow>
        <button
          v-if="hiddenGroupCount > 0"
          type="button"
          class="home-groups-expand"
          data-testid="home-groups-expand"
          :aria-expanded="showAllGroups"
          @click="showAllGroups = !showAllGroups"
        >
          {{ showAllGroups ? tr('收起其余代理组') : tr('展开其余 {0} 个代理组', { 0: hiddenGroupCount }) }}
          <Icon name="chevron-down" :size="14" />
        </button>
      </GroupedList>
    </div>

    <Modal
      :open="profileSheetOpen"
      :title="tr('切换配置')"
      detent="medium"
      :before-close="() => !isSheetSwitching"
      :initial-focus="sheetInitialFocus"
      @close="closeProfileSheet"
    >
      <div class="option-list profile-sheet-list" data-testid="home-profile-sheet">
        <label v-if="showProfileSheetSearch" class="search profile-sheet-search">
          <Icon name="search" :size="15" />
          <input
            v-model="profileSheetQuery"
            type="search"
            :placeholder="tr('筛选配置名称或域名')"
            :aria-label="tr('筛选配置名称或域名')"
            :disabled="isSheetSwitching"
            data-testid="profile-sheet-search"
          />
          <button
            v-if="profileSheetQuery"
            type="button"
            class="icon-btn xs"
            :aria-label="tr('清空筛选')"
            data-testid="profile-sheet-search-clear"
            @click="profileSheetQuery = ''"
          >
            <Icon name="x" :size="13" />
          </button>
        </label>

        <EmptyState
          v-if="!filteredSheetProfiles.length && profileSheetTokens.length"
          variant="no-match"
          compact
          :title="tr('没有匹配的配置')"
          data-testid="profile-sheet-empty"
        >
          <template #action>
            <button
              type="button"
              class="btn ghost sm"
              data-testid="profile-sheet-clear-filter"
              @click="profileSheetQuery = ''"
            >
              {{ tr('清空筛选') }}
            </button>
          </template>
        </EmptyState>

        <div
          v-for="item in filteredSheetProfiles"
          :key="item.id"
          class="profile-sheet-item"
          :class="{
            active: item.current,
            enabling: isEnablingProfile(item.id),
            failed: sheetFailureFor(item.id) !== null || sheetRefreshStatus[item.id] === 'error',
          }"
          :data-testid="`sheet-item-${item.id}`"
        >
          <div class="profile-sheet-main">
            <button
              type="button"
              class="option-row profile-sheet-row"
              :class="{ active: item.current, enabling: isEnablingProfile(item.id) }"
              :aria-current="item.current ? 'true' : undefined"
              :aria-busy="isEnablingProfile(item.id) || undefined"
              :aria-disabled="isSheetSwitching || undefined"
              :aria-describedby="sheetFailureFor(item.id) ? `sheet-error-${item.id}` : undefined"
              :data-testid="`sheet-profile-${item.id}`"
              @click="switchFromSheet(item)"
            >
              <span class="profile-sheet-body">
                <span class="profile-sheet-title-row">
                  <span class="option-label profile-sheet-name" :title="item.name">{{ item.name }}</span>
                  <span v-if="item.current" class="plain-tag" data-testid="sheet-current-tag">{{ tr('使用中') }}</span>
                </span>
                <span class="muted small">
                  {{ item.proxy_count ? tr('{0} 个节点', { 0: item.proxy_count }) : item.kind === 'local' ? tr('本地配置') : tr('远程订阅') }}
                  <template v-if="usagePercent(item.used, item.total) != null"> {{ tr('· 已用') }} {{ Math.round(usagePercent(item.used, item.total)!) }}%
                  </template>
                  <span v-if="isUpdatingProfile(item.id)" class="profile-sheet-refresh-note"> · {{ tr('更新中') }}</span>
                  <span v-else-if="sheetRefreshStatus[item.id] === 'success'" class="profile-sheet-refresh-note ok"> · {{ tr('已更新') }}</span>
                  <span v-else-if="sheetRefreshStatus[item.id] === 'error'" class="text-error"> · {{ tr('更新失败') }}</span>
                  <span v-else-if="item.expire && daysLeft(item.expire) < 0" class="text-error">{{ tr('· 已过期') }}</span>
                  <span v-else-if="item.expire && daysLeft(item.expire) <= 7" class="text-warn">{{ tr('· 剩 {0} 天', { 0: daysLeft(item.expire) }) }}</span>
                  <span v-else-if="recovery[item.id]?.reason || item.override_error" class="text-error">{{ tr('· 有异常') }}</span>
                </span>
              </span>
              <span
                v-if="isEnablingProfile(item.id)"
                class="profile-sheet-state pending"
                role="status"
                data-testid="sheet-enabling"
              >
                <span class="spinner xs" aria-hidden="true" />
                <span>{{ tr('正在启用') }}</span>
              </span>
              <Icon v-else-if="item.current" name="check" :size="18" class="option-check" aria-hidden="true" />
            </button>
            <button
              v-if="item.kind === 'subscription'"
              type="button"
              class="icon-btn sm profile-sheet-refresh"
              :class="sheetRefreshStatus[item.id]"
              :disabled="isSheetSwitching || isUpdatingProfile(item.id)"
              :aria-busy="isUpdatingProfile(item.id) || undefined"
              :aria-label="tr('更新订阅')"
              :title="isUpdatingProfile(item.id) ? tr('更新中') : sheetRefreshStatus[item.id] === 'success' ? tr('已更新') : sheetRefreshStatus[item.id] === 'error' ? tr('更新失败') : tr('更新订阅')"
              :data-testid="`sheet-refresh-${item.id}`"
              @click.stop="refreshFromSheet(item)"
            >
              <span v-if="isUpdatingProfile(item.id)" class="spinner xs" aria-hidden="true" />
              <Icon v-else-if="sheetRefreshStatus[item.id] === 'success'" name="check" :size="14" />
              <Icon v-else-if="sheetRefreshStatus[item.id] === 'error'" name="alert" :size="14" />
              <Icon v-else name="refresh" :size="14" />
            </button>
          </div>
          <div
            v-if="sheetFailureFor(item.id)"
            :id="`sheet-error-${item.id}`"
            class="profile-sheet-error field-error small"
            role="alert"
            :data-testid="`sheet-error-${item.id}`"
          >
            <Icon name="alert" :size="14" />
            <span class="grow">{{ tr(sheetFailureFor(item.id) ?? '') }}</span>
            <button
              type="button"
              class="btn ghost sm"
              :disabled="isSheetSwitching"
              :data-testid="`sheet-retry-${item.id}`"
              @click="switchFromSheet(item)"
            > {{ tr('重试') }} </button>
          </div>
          <div
            v-if="sheetRefreshStatus[item.id] === 'error'"
            :id="`sheet-refresh-error-${item.id}`"
            class="profile-sheet-error field-error small"
            role="alert"
            :data-testid="`sheet-refresh-error-${item.id}`"
          >
            <Icon name="alert" :size="14" />
            <span class="grow">
              {{ tr(recovery[item.id]?.reason ?? '') }}
              <strong>{{ recovery[item.id]?.version }}</strong>
              {{ recovery[item.id]?.attempt }} · {{ recovery[item.id]?.success }}
            </span>
            <button
              type="button"
              class="btn ghost sm"
              :disabled="isSheetSwitching || isUpdatingProfile(item.id)"
              :aria-busy="isUpdatingProfile(item.id) || undefined"
              :data-testid="`sheet-refresh-${recovery[item.id]?.action}-${item.id}`"
              @click.stop="recover(item, true)"
            >
              <span v-if="isUpdatingProfile(item.id)" class="spinner xs" aria-hidden="true" />
              {{ isUpdatingProfile(item.id) ? tr('更新中') : recovery[item.id]?.label }}
            </button>
          </div>
        </div>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" :disabled="isSheetSwitching" @click="manageFromSheet">{{ tr('管理配置') }}</button>
        <button type="button" class="btn primary" :disabled="isSheetSwitching" @click="addFromSheet"><Icon name="plus" :size="15" />{{ tr('添加新配置') }}</button>
      </template>
    </Modal>
    <NodePickerModal
      :open="Boolean(pickerGroup)"
      :group="pickerGroup"
      :compact="compact"
      @close="closeNodePicker"
    />
  </div>
</template>

<style scoped>
.profile-sheet-error strong {
  display: block;
}

.profile-sheet-error {
  flex-wrap: wrap;
}

.profile-sheet-search {
  margin-bottom: 4px;
}

.profile-sheet-main {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
}

.profile-sheet-main .profile-sheet-row {
  flex: 1 1 auto;
  min-width: 0;
  width: auto;
}

.profile-sheet-refresh {
  flex: none;
  margin-right: 4px;
  color: var(--text-2);
}

.profile-sheet-refresh.success {
  color: var(--good-ink);
}

.profile-sheet-refresh.error {
  color: var(--poor-ink);
}

.profile-sheet-refresh-note.ok {
  color: var(--good-ink);
}
</style>

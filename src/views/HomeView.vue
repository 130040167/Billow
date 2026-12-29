<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import ChainPath from '../components/ChainPath.vue'
import BrandMark from '../components/BrandMark.vue'
import EmptyState from '../components/EmptyState.vue'
import FlagText from '../components/FlagText.vue'
import Icon from '../components/Icon.vue'
import LargeTitleHeader from '../components/LargeTitleHeader.vue'
import Modal from '../components/Modal.vue'
import GroupMark from '../components/GroupMark.vue'
import NodePickerModal from '../components/NodePickerModal.vue'
import Segmented from '../components/Segmented.vue'
import SubscriptionUsage from '../components/SubscriptionUsage.vue'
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
import {
  isProfileExpiringSoon,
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
import { t, tr } from '../lib/i18n'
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
  () => profile.value?.name ?? (snap.value.custom_profile_active ? t('customNodes.standaloneActive') : null),
)
const enabledCustomNodeCount = computed(
  () => snap.value.custom_nodes.nodes.filter((item) => item.enabled).length,
)

const MODES: { id: Mode; label: string }[] = [
  { id: 'rule', get label() { return tr('规则') } },
  { id: 'global', get label() { return tr('全局') } },
  { id: 'direct', get label() { return tr('直连') } },
]
/** Desktop shows two balanced 3-column rows of 6 groups; phones keep a short 3-row strip. */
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
const connectIcon = computed(() => (store.hasProfiles.value ? 'power' : 'plus'))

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
const wifiSceneTitle = computed(() => {
  const ssid = wifiSceneSsid.value
  const actionLabel = store.wifiScene.value.action === 'disconnect' ? tr('自动断开') : tr('自动切直连')
  if (store.wifiScene.value.overridden) {
    return ssid
      ? tr('Wi-Fi 场景已匹配「{0}」（已手动覆盖），点击管理', { 0: ssid })
      : tr('Wi-Fi 场景已生效（已手动覆盖），点击管理')
  }
  return ssid
    ? tr('Wi-Fi 场景已生效：{0}（{1}），点击管理', { 0: ssid, 1: actionLabel })
    : tr('Wi-Fi 场景已生效（{0}），点击管理', { 0: actionLabel })
})

const hasSyncConflict = computed(
  () => store.syncStatus.value.phase === 'conflict' || Boolean(store.syncStatus.value.conflict),
)
const syncConflictDevice = computed(() => store.syncStatus.value.conflict?.remote_device?.trim() || '')

/** Badge class for a shared Tailscale tone (same mapping as the rest of the app's `.tag`). */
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

function onGroupCardKeydown(event: KeyboardEvent, groupName: string) {
  if (event.target !== event.currentTarget) return
  if (event.key === 'Enter' || event.key === ' ') {
    event.preventDefault()
    openNodePicker(groupName)
  }
}

const showAllGroups = ref(false)
/** Config `hidden: true` groups stay out of the picker; chains below still pass through them (R29). The groups card also lists url-test / fallback groups, which can be pinned like select groups (R28). */
const allPickableGroups = computed(() =>
  orderPickableGroups(store.nodeCatalog.value, snap.value.mode, pinnedGroups.value),
)
const primaryGroup = computed(() =>
  pickPrimaryGroup(store.nodeCatalog.value, snap.value.mode, pinnedGroups.value),
)
/** Avoid duplicating the primary group already displayed in `.home-telemetry` (R2). */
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

function onProfileCardClick(event: MouseEvent) {
  const target = event.target as HTMLElement | null
  if (target?.closest('button, a')) return
  if (snap.value.profiles.length) openProfileSheet()
  else store.go('profiles')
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

async function onWelcomeDrop(event: DragEvent) {
  welcomeDragging.value = false
  if (!allowWelcomeDrag.value) return
  const file = event.dataTransfer?.files?.[0]
  if (!file) return
  const before = snap.value.profiles.length
  await store.addLocal(file.name.replace(/\.(ya?ml|txt)$/i, ''), await file.text())
  if (snap.value.profiles.length > before) {
    store.toast(tr('已导入 {0}', { 0: file.name }), 'success')
    const added = snap.value.profiles[snap.value.profiles.length - 1]
    if (!snap.value.active_id && added) void store.enable(added.id)
  }
}

const usage = computed(() => (profile.value ? usagePercent(profile.value.used, profile.value.total) : null))

/** Fallback quota parsed from subscription info pseudo-nodes when HTTP subscription-userinfo header is absent (shared with ProfilesView). */
const infoNodeQuota = computed(() => parseInfoNodeQuota(profile.value, store.nodeCatalog.value))

/** End of the plan in Unix seconds, from the subscription header or an info node such as `套餐到期：2027-06-01`. */
const expireSeconds = computed(() => resolveProfileExpireSeconds(profile.value, infoNodeQuota.value))
/** Expiry only matters close to the end; re-read at each day boundary while Home stays open (R2). */
const expiresSoon = ref(false)
watch(expireSeconds, (expire, _, onCleanup) => {
  let timer: ReturnType<typeof setTimeout> | undefined
  function refresh() {
    const now = Date.now()
    expiresSoon.value = isProfileExpiringSoon(expire, now)
    if (expire == null || expire * 1000 <= now) return
    const day = 86_400_000
    timer = setTimeout(refresh, (expire * 1000 - now) % day || day)
  }
  refresh()
  onCleanup(() => clearTimeout(timer))
}, { immediate: true })

const usedPercent = computed(() => usage.value ?? infoNodeQuota.value?.usage?.percent ?? null)
const lowQuotaText = computed(() => lowQuotaMessage(usedPercent.value))
const showHeaderQuota = computed(() => usage.value != null || Boolean(profile.value?.expire && expiresSoon.value))
const showInfoQuota = computed(() => {
  const info = infoNodeQuota.value
  return Boolean(info && (info.usage || info.remaining || (info.expire && expiresSoon.value)))
})
const hasQuota = computed(() => showHeaderQuota.value || showInfoQuota.value)

/** Home failure banner: the store owns it so a retry clears it even when the backend keeps the reason. */
const failureText = computed(() => store.lastActionError.value)
const failureSettingsAction = computed<{ label: string; tab: 'network' | 'tun'; focus?: string } | null>(() => {
  if (!failureText.value) return null
  const hint = snap.value.failure_hint
  if (hint === 'port') return { get label() { return tr('更换端口') }, tab: 'network', focus: 'mixed-port' }
  if (hint === 'tun') return { get label() { return tr('TUN 设置') }, tab: 'tun' }
  return null
})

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

const groupRows = computed(() => manualGroups.value.map(groupRow))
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

function toggleSystemProxyTile() {
  if (store.busy.proxy) return
  void store.setSystemProxy(!snap.value.system_proxy)
}

function toggleTunTile() {
  if (store.busy.tun) return
  void store.setTun(!snap.value.tun)
}
</script>

<template>
  <div class="page home">
    <!-- Only exists while the network is held closed (R5). -->
    <div v-if="store.killSwitchBlock.value.blocking" class="banner error kill-switch-banner" role="alert" data-testid="kill-switch-banner">
      <Icon name="shield" :size="16" />
      <div class="grow min0">
        <div>{{ tr('Kill Switch 正在阻断网络') }}</div>
        <div class="small kill-switch-reason">
          {{ store.killSwitchBlock.value.reason ? tr(store.killSwitchBlock.value.reason) : tr('内核异常退出，已阻断全部流量以防真实 IP 泄漏') }}
        </div>
      </div>
      <button
        type="button"
        class="btn sm"
        :disabled="Boolean(store.busy.restoreNetwork)"
        data-testid="kill-switch-restore"
        @click="store.restoreNetwork()"
      >
        {{ tr('恢复网络') }}
      </button>
    </div>
    <div v-if="store.hasProfiles.value && failureText" class="banner error" role="alert" data-testid="home-failure">
      <Icon name="alert" />
      <span class="grow">{{ tr(failureText) }}</span>
      <button
        v-if="failureSettingsAction"
        type="button"
        class="btn ghost sm"
        data-testid="failure-open-settings"
        @click="store.openSettings(failureSettingsAction.tab, failureSettingsAction.focus)"
      >
        {{ failureSettingsAction.label }}
      </button>
      <button
        v-if="store.lastFailedAction.value"
        type="button"
        class="btn ghost sm"
        data-testid="retry"
        @click="store.retryLastAction()"
      > {{ tr('重试') }} </button>
      <button v-if="!connected && snap.kernel_running" type="button" class="btn ghost sm" data-testid="stop-failed-session" :disabled="store.connecting.value" @click="store.disconnect()">{{ tr('停止') }}</button>
      <button type="button" class="btn ghost sm" data-testid="failure-troubleshoot" @click="store.openTroubleshooting()">{{ tr('连接排障') }}</button>
      <button type="button" class="btn ghost sm" @click="store.go('logs')">{{ tr('查看日志') }}</button>
    </div>

    <div
      v-if="hasSyncConflict"
      class="banner warn home-sync-conflict"
      role="status"
      data-testid="home-sync-conflict"
    >
      <Icon name="alert" :size="16" />
      <span class="grow">
        {{
          syncConflictDevice
            ? tr('WebDAV 自动同步检测到冲突（远端设备：{0}），已暂停自动同步', { 0: syncConflictDevice })
            : tr('WebDAV 自动同步检测到冲突，已暂停自动同步')
        }}
      </span>
      <button
        type="button"
        class="btn ghost sm"
        data-testid="home-sync-conflict-open"
        @click="store.openSettings('backup', 'webdav-auto-sync')"
      >
        {{ tr('前往处理') }}
      </button>
    </div>

    <section
      v-if="!store.hasProfiles.value"
      class="card home-welcome"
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
      <button type="button" class="btn primary home-welcome-add" data-testid="power" @click="store.adding.value = true">
        <Icon name="plus" :size="16" :stroke="2.2" />
        <span class="connect-label">{{ tr('添加配置') }}</span>
      </button>
    </section>

    <template v-else>
      <LargeTitleHeader :title="compact ? 'Billow' : tr('首页')" class="home-title">
        <template #actions>
          <button
            v-if="activeProfileLabel"
            type="button"
            class="home-pill home-profile-pill"
            :data-testid="compact ? 'mobile-profile-trigger' : 'home-profile-switch'"
            :aria-label="tr('当前配置：{0}，点击切换配置', { 0: activeProfileLabel })"
            :title="tr('当前配置：{0}（点击切换配置）', { 0: activeProfileLabel })"
            @click="snap.profiles.length ? openProfileSheet() : store.go('profiles')"
          >
            <Icon v-if="!compact" name="layers" :size="14" class="home-pill-icon" aria-hidden="true" />
            <span class="home-pill-text">{{ activeProfileLabel }}</span>
            <Icon name="chevron-down" :size="13" />
          </button>
        </template>
      </LargeTitleHeader>

      <!-- Left column: Control Center + Unified Exit & Live Wave + Compact Data Strip; Right column: Proxy Groups List. -->
      <div class="home-grid">
        <div class="home-connect" :class="[status.tone, { bare: snap.kernel_running && !takeoverOn }]" data-testid="home-status">
          <section
            class="home-control-center home-hero-card"
            :class="[status.tone, { bare: snap.kernel_running && !takeoverOn }]"
            data-testid="home-hero"
          >
            <div class="home-connect-top">
              <div class="home-connect-state">
                <div class="home-status-head">
                  <Icon v-if="snap.kernel_running && !takeoverOn && !store.connecting.value && !checkingVpn" name="alert" :size="15" class="home-status-alert" aria-hidden="true" />
                  <span v-else class="home-status-dot" aria-hidden="true" />
                  <h2 class="home-status-word" data-testid="status" aria-live="polite">{{ status.word }}</h2>
                </div>
                <p
                  class="home-status-line"
                  :class="{ 'sr-only': !store.connectStage.value && !showRouteSummary && !uptimeLabel }"
                  :data-testid="snap.kernel_running && !takeoverOn ? 'takeover-hint' : undefined"
                >
                  <span v-if="store.connectStage.value" role="status">{{ store.connectStage.value }}</span>
                  <span :class="{ 'sr-only': !showRouteSummary }" data-testid="hero-eyebrow">{{ heroEyebrow }}</span>
                  <span v-if="uptimeLabel && !store.connectStage.value" data-testid="runtime-uptime">{{ showRouteSummary ? ' · ' : '' }}{{ uptimeLabel }}</span>
                </p>
              </div>
              <div class="home-action" data-testid="home-action">
                <button
                  type="button"
                  class="home-power"
                  :class="status.tone"
                  :disabled="status.tone === 'pending'"
                  :aria-busy="status.tone === 'pending' || undefined"
                  data-testid="power"
                  @click="onPrimary"
                >
                  <span class="connect-glyph">
                    <span v-if="status.tone === 'pending'" class="spinner sm" data-testid="connect-spinner" />
                    <Icon v-else :name="connectIcon" :size="16" :stroke="2.2" />
                  </span>
                  <span class="connect-label">{{ connectLabel }}</span>
                </button>
              </div>
            </div>

            <div v-if="wifiSceneActive || (showBareTakeoverActions && !showDesktopTakeoverCard)" class="home-stage-extra">
              <button
                v-if="wifiSceneActive"
                type="button"
                class="home-scene-badge"
                :title="wifiSceneTitle"
                data-testid="home-wifi-scene-badge"
                @click="store.openSettings('network', 'wifi-scene')"
              >
                <Icon name="wifi" :size="13" aria-hidden="true" />
                <span>{{ tr('Wi-Fi 场景已生效') }}</span>
                <span v-if="wifiSceneSsid" class="home-scene-ssid">{{ wifiSceneSsid }}</span>
              </button>
              <div v-if="showBareTakeoverActions && !showDesktopTakeoverCard" class="home-bare-actions" data-testid="hero-bare-actions">
                <template v-if="store.isAndroid.value">
                  <button
                    type="button"
                    class="btn primary sm"
                    :disabled="store.connecting.value"
                    :aria-busy="store.connecting.value || undefined"
                    data-testid="hero-enable-vpn"
                    @click="store.connect()"
                  >
                    <Icon name="shield" :size="14" />
                    <span>{{ tr('启用') }} VPN</span>
                  </button>
                </template>
                <template v-else>
                  <button
                    type="button"
                    class="btn primary sm"
                    :disabled="Boolean(store.busy.proxy)"
                    :aria-busy="Boolean(store.busy.proxy) || undefined"
                    data-testid="hero-enable-proxy"
                    @click="store.setSystemProxy(true)"
                  >
                    <span v-if="store.busy.proxy" class="spinner xs" aria-hidden="true" />
                    <Icon v-else name="monitor" :size="14" />
                    <span>{{ tr('启用系统代理') }}</span>
                  </button>
                  <button
                    type="button"
                    class="btn ghost sm"
                    :disabled="Boolean(store.busy.tun)"
                    :aria-busy="Boolean(store.busy.tun) || undefined"
                    data-testid="hero-enable-tun"
                    @click="store.setTun(true)"
                  >
                    <span v-if="store.busy.tun" class="spinner xs" aria-hidden="true" />
                    <Icon v-else name="shield" :size="14" />
                    <span>{{ tr('启用 TUN') }}</span>
                  </button>
                </template>
                <button v-if="!failureText && !connected" type="button" class="btn ghost sm" data-testid="stop-bare-kernel" @click="store.disconnect()">{{ tr('停止') }}</button>
              </div>
            </div>

            <div class="home-controls-dock" data-testid="control-card">
              <div class="home-dock-band home-mode-band" data-testid="mode-card">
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

              <div v-if="showDesktopTakeoverCard" class="home-dock-band home-takeover-band" data-testid="takeover-card">
                <div class="home-takeover-grid">
                  <div
                    v-if="serverMode"
                    class="home-takeover-cell"
                    :class="{ active: lanOn, busy: store.busy.settings }"
                    data-testid="web-lan"
                    @click="store.openSettings('network', 'allow-lan')"
                  >
                    <div class="home-takeover-head">
                      <Icon name="globe" :size="15" class="home-takeover-icon" aria-hidden="true" />
                      <span class="home-takeover-title">{{ tr('局域网共享') }}</span>
                      <span class="home-takeover-actions" @click.stop>
                        <Toggle
                          :model-value="lanOn"
                          :busy="store.busy.settings"
                          :label="tr('局域网共享')"
                          data-testid="toggle-lan"
                          @update:model-value="(on) => store.saveSettings({ allow_lan: on })"
                        />
                      </span>
                    </div>
                    <div class="home-takeover-foot">
                      <button
                        v-if="lanEndpoint && connected"
                        type="button"
                        class="home-takeover-sub web-lan-copy"
                        :title="tr('复制局域网代理地址')"
                        data-testid="web-lan-copy"
                        @click.stop="store.copyText(lanEndpoint, tr('已复制局域网代理地址'))"
                      >{{ lanEndpoint }} <Icon name="copy" :size="12" /></button>
                      <span v-else class="home-takeover-sub">{{ lanOn ? tr('局域网连接') : tr('仅本机代理') }}</span>
                      <button
                        type="button"
                        class="icon-btn xs home-reveal"
                        :aria-label="tr('网络设置')"
                        @click.stop="store.openSettings('network', 'allow-lan')"
                      >
                        <Icon name="sliders" :size="13" />
                      </button>
                    </div>
                  </div>
                  <div
                    v-else
                    class="home-takeover-cell"
                    :class="{ active: snap.system_proxy, busy: Boolean(store.busy.proxy) }"
                    data-testid="takeover-tile-proxy"
                    @click="toggleSystemProxyTile"
                  >
                    <div class="home-takeover-head">
                      <Icon name="monitor" :size="15" class="home-takeover-icon" aria-hidden="true" />
                      <span class="home-takeover-title">{{ tr('系统代理') }}</span>
                      <span class="home-takeover-actions" @click.stop>
                        <Toggle
                          :model-value="snap.system_proxy"
                          :busy="store.busy.proxy"
                          :label="tr('系统代理')"
                          :title="proxyDetail || tr('浏览器与常规应用')"
                          data-testid="toggle-proxy"
                          @update:model-value="store.setSystemProxy"
                        />
                      </span>
                    </div>
                    <div class="home-takeover-foot">
                      <span v-if="proxyDetail" class="home-takeover-sub" :title="proxyDetail">{{ proxyDetail }}</span>
                      <span v-else class="home-takeover-state">{{ snap.system_proxy ? tr('已开启') : tr('未开启') }}</span>
                      <button
                        type="button"
                        class="icon-btn xs home-reveal"
                        :title="tr('系统代理设置')"
                        :aria-label="tr('系统代理设置')"
                        data-testid="proxy-settings-link"
                        @click.stop="store.openSettings('proxy')"
                      >
                        <Icon name="sliders" :size="13" />
                      </button>
                    </div>
                  </div>
                  <div
                    class="home-takeover-cell"
                    :class="{ active: snap.tun, busy: Boolean(store.busy.tun) }"
                    data-testid="takeover-tile-tun"
                    @click="toggleTunTile"
                  >
                    <div class="home-takeover-head">
                      <Icon name="shield" :size="15" class="home-takeover-icon" aria-hidden="true" />
                      <span class="home-takeover-title">{{ tr('TUN 模式') }}</span>
                      <span class="home-takeover-actions" @click.stop>
                        <Toggle
                          :model-value="snap.tun"
                          :busy="store.busy.tun"
                          :label="tr('TUN 模式')"
                          :title="tunSubtitle"
                          data-testid="toggle-tun"
                          @update:model-value="store.setTun"
                        />
                      </span>
                    </div>
                    <div class="home-takeover-foot">
                      <span class="home-takeover-state">{{ snap.tun ? tr('已开启') : tr('未开启') }}</span>
                      <button
                        type="button"
                        class="icon-btn xs home-reveal"
                        :title="tr('TUN 设置')"
                        :aria-label="tr('TUN 设置')"
                        data-testid="tun-settings-link"
                        @click.stop="store.openSettings('tun')"
                      >
                        <Icon name="sliders" :size="13" />
                      </button>
                    </div>
                  </div>
                </div>
              </div>
              <!-- Below the switches, so turning one off never moves it (R2/R5). -->
              <div v-if="showBareTakeoverActions && showDesktopTakeoverCard" class="home-bare-actions" data-testid="hero-bare-actions">
                <button type="button" class="btn sm" data-testid="stop-bare-kernel" @click="store.disconnect()">{{ tr('停止') }}</button>
              </div>
            </div>
          </section>

          <!-- Unified Exit Node & Seamless Live Throughput Card -->
          <section class="home-telemetry home-telemetry-card" :class="{ idle: !snap.connected }" data-testid="home-telemetry">
            <div v-if="primaryNode && snap.mode !== 'direct'" class="home-node-row">
              <div class="home-node-main" :class="{ testable: canTest }">
                <button
                  type="button"
                  class="home-node"
                  data-testid="hero-node-pill"
                  :title="tr('点击切换「{0}」节点', { 0: primaryNode.group.name })"
                  @click="openNodePicker(primaryNode.group.name)"
                >
                  <span class="home-info-icon tone-accent" aria-hidden="true"><Icon name="globe" :size="15" /></span>
                  <span class="home-node-text">
                    <ChainPath
                      class="home-node-name"
                      :hops="primaryNode.hops"
                      :groups="groupNames"
                      fold
                    />
                    <span class="home-node-kicker">
                      <span>{{ tr('当前出口') }}</span>
                      <template v-if="primaryNode.group.now">
                        <span aria-hidden="true">·</span>
                        <span class="home-node-group">{{ primaryNode.group.name }}</span>
                      </template>
                    </span>
                  </span>
                  <span
                    v-if="primaryNode.delay.tone !== 'none'"
                    class="delay home-node-delay mono"
                    :class="primaryNode.delay.tone"
                    :title="primaryNode.delay.delayKind === 'tcping' ? tr('TCPing 握手延迟：{0}', { 0: primaryNode.delay.text }) : undefined"
                  >
                    <span v-if="primaryNode.delay.delayKind === 'tcping'" class="home-delay-kind">TCP</span>
                    {{ primaryNode.delay.text }}
                  </span>
                  <Icon name="chevron-right" :size="16" class="home-chevron" />
                </button>
                <button
                  v-if="canTest"
                  type="button"
                  class="icon-btn sm home-node-retest home-reveal touch-elsewhere"
                  :disabled="store.testing.value"
                  :aria-busy="primaryTesting || undefined"
                  :title="tr('重测当前节点延迟')"
                  :aria-label="tr('重测当前节点延迟')"
                  data-testid="home-retest-primary"
                  @click.stop="retestPrimaryNode"
                >
                  <span v-if="primaryTesting" class="spinner xs" aria-hidden="true" />
                  <Icon v-else name="zap" :size="14" />
                </button>
              </div>
              <button
                v-if="!compact && primaryNode.pinned"
                type="button"
                class="icon-btn xs home-node-pin"
                aria-pressed="true"
                :aria-label="tr('取消置顶')"
                :title="tr('取消置顶')"
                :data-testid="`pin-group-${primaryNode.group.name}`"
                @click.stop="togglePinGroup(primaryNode.group.name)"
              >
                <Icon name="pin" :size="13" />
              </button>
            </div>
            <div v-else-if="snap.mode === 'direct'" class="home-node-note">
              <span class="grow">{{ tr('当前直连出站 · 不经过代理节点') }}</span>
              <button
                type="button"
                class="link-btn"
                :disabled="modeBusy"
                data-testid="home-switch-rule"
                @click="store.setMode('rule')"
              >{{ tr('切回规则模式') }}</button>
            </div>
            <p v-else-if="!profile && !snap.custom_profile_active" class="home-node-note">{{ tr('选择一份配置后即可开启代理') }}</p>

            <template v-if="snap.connected">
              <div class="home-telemetry-live">
                <div class="home-rates" data-testid="rates">
                  <div class="home-rate down">
                    <span class="home-rate-badge rate-label down"><Icon name="down" :size="13" :stroke="2.4" class="home-rate-icon" /><span class="sr-only">{{ tr('下载') }}</span></span>
                    <div class="home-rate-body">
                      <span class="home-rate-value mono">{{ speedParts(snap.download).value }}<small>{{ speedParts(snap.download).unit }}</small></span>
                    </div>
                  </div>
                  <div class="home-rate up">
                    <span class="home-rate-badge rate-label up"><Icon name="up" :size="13" :stroke="2.4" class="home-rate-icon" /><span class="sr-only">{{ tr('上传') }}</span></span>
                    <div class="home-rate-body">
                      <span class="home-rate-value mono">{{ speedParts(snap.upload).value }}<small>{{ speedParts(snap.upload).unit }}</small></span>
                    </div>
                  </div>
                </div>
                <div class="home-chart" data-testid="traffic-card">
                  <TrafficChart
                    :up="store.traffic.value.up"
                    :down="store.traffic.value.down"
                    :height="compact ? 48 : 50"
                    scale="sqrt"
                    :samples="store.trafficSamples.value"
                    :live="{ up: snap.upload, down: snap.download }"
                    hide-legend
                  />
                </div>
                <div class="home-live-meta" data-testid="home-live-meta">
                  <div class="home-live-meta-left">
                    <button
                      type="button"
                      class="home-live-link"
                      data-testid="home-active-connections"
                      :title="tr('查看实时连接')"
                      @click="store.go('connections')"
                    >
                      <Icon name="activity" :size="13" class="home-live-link-icon" aria-hidden="true" />
                      <span>{{ tr('{0} 个活跃连接', { 0: activeConnectionCount }) }}</span>
                    </button>
                    <span
                      v-if="hasSessionTraffic"
                      class="home-live-session"
                      :title="tr('本次连接累计流量')"
                      data-testid="home-session-total"
                    >
                      <span>↓ {{ formatBytes(snap.download_total ?? 0) }}</span>
                      <span>↑ {{ formatBytes(snap.upload_total ?? 0) }}</span>
                    </span>
                  </div>
                  <button
                    v-if="trafficHistoryEnabled"
                    type="button"
                    class="home-live-stats-link"
                    data-testid="open-traffic-stats"
                    @click="store.openTrafficStats()"
                  >
                    {{ t('settings.traffic.open') }}<Icon name="chevron-right" :size="12" />
                  </button>
                </div>
              </div>
            </template>
          </section>
        </div>

        <section v-if="showGroupsSection" class="home-section home-groups" :class="{ 'direct-dim': snap.mode === 'direct' }" data-testid="groups-card">
          <header class="home-section-head">
            <h2>
              {{ tr('代理组') }}
            </h2>
            <div class="home-section-actions">
              <button
                v-if="snap.connected && manualGroups.length && testBusy"
                type="button"
                class="link-btn"
                data-testid="home-cancel-test"
                @click="store.cancelNodeTest()"
              >{{ tr('取消') }}</button>
              <button
                v-if="snap.connected && manualGroups.length"
                type="button"
                class="link-btn"
                :disabled="testBlocked"
                :aria-busy="testBusy || undefined"
                :title="homeTestTitle"
                data-testid="home-test-all"
                @click="store.testAll()"
              >
                <span v-if="testBusy" class="spinner xs" aria-hidden="true" />
                {{ testBusy ? tr('测速中') : tr('测速') }}
              </button>
              <button type="button" class="link-btn" @click="store.go('proxies')">{{ tr('查看全部') }}</button>
            </div>
          </header>
          <div class="home-group-grid card home-list" data-testid="home-group-list">
            <p v-if="!manualGroups.length" class="home-empty">{{ snap.nodes_notice ? tr(snap.nodes_notice) : tr('这份配置没有可手动选择的代理组') }}</p>
            <div
              v-for="{ group, hops, delay, pinned } in groupRows"
              :key="group.name"
              role="button"
              tabindex="0"
              class="group-tile group-row"
              :class="{ pinned, 'has-actions': canTest || !compact }"
              :data-group="group.name"
              @click="openNodePicker(group.name)"
              @keydown="onGroupCardKeydown($event, group.name)"
            >
              <GroupMark class="group-row-mark" :name="group.name" :type="group.group_type" :icon="group.icon" :size="32" />
              <div class="group-tile-top">
                <span class="group-row-head">
                  <span class="group-row-name" :title="group.name">{{ group.name }}</span>
                  <Icon v-if="pinned && !compact" name="pin" :size="11" class="group-pinned-dot" aria-hidden="true" />
                  <span
                    v-if="group.fixed"
                    class="plain-tag"
                    :title="tr('已固定使用 {0}', { 0: group.fixed })"
                    data-testid="home-group-fixed"
                  >{{ tr('已固定') }}</span>
                </span>
                <span class="group-tile-slot group-row-side" :class="{ 'has-delay': delay.tone !== 'none' }">
                  <span
                    v-if="delay.tone !== 'none'"
                    class="delay home-group-delay mono"
                    :class="delay.tone"
                    :title="delay.delayKind === 'tcping' ? tr('TCPing 握手延迟：{0}', { 0: delay.text }) : undefined"
                    data-testid="home-group-delay"
                  >
                    <span v-if="delay.delayKind === 'tcping'" class="home-delay-kind">TCP</span>
                    {{ delay.text }}
                  </span>
                  <span v-if="canTest || !compact" class="group-tile-actions" @click.stop>
                    <button
                      v-if="canTest"
                      type="button"
                      class="icon-btn xs home-reveal touch-elsewhere"
                      :disabled="store.testing.value"
                      :aria-busy="store.activeTest.value?.group === group.name || undefined"
                      :aria-label="tr('测试「{0}」延迟', { 0: group.name })"
                      :title="tr('测试「{0}」延迟', { 0: group.name })"
                      :data-testid="`home-test-group-${group.name}`"
                      @click.stop="store.testGroup(group.name)"
                      @keydown.stop
                    >
                      <span v-if="store.activeTest.value?.group === group.name" class="spinner xs" aria-hidden="true" />
                      <Icon v-else name="zap" :size="12" />
                    </button>
                    <button
                      v-if="!compact"
                      type="button"
                      class="icon-btn xs group-pin-btn home-reveal"
                      :class="{ active: pinned }"
                      :aria-pressed="pinned"
                      :aria-label="pinned ? tr('取消置顶') : tr('置顶')"
                      :title="pinned ? tr('取消置顶') : tr('置顶')"
                      :data-testid="`pin-group-${group.name}`"
                      @click.stop="togglePinGroup(group.name)"
                      @keydown.stop
                    >
                      <Icon name="pin" :size="12" />
                    </button>
                  </span>
                </span>
              </div>
              <span v-if="hops.length" class="group-row-now">
                <ChainPath :hops="hops" :groups="groupNames" fold data-testid="home-group-now" />
              </span>
              <span v-else-if="group.kind === 'auto'" class="group-row-wait">{{ tr('连接后自动优选') }}</span>
            </div>
            <button
              v-if="hiddenGroupCount > 0"
              type="button"
              class="home-groups-expand-row"
              data-testid="home-groups-expand"
              :aria-expanded="showAllGroups"
              @click="showAllGroups = !showAllGroups"
            >
              <span>{{ showAllGroups ? tr('收起其余代理组') : tr('展开其余 {0} 个代理组', { 0: hiddenGroupCount }) }}</span>
              <Icon name="chevron-down" :size="14" />
            </button>
          </div>
        </section>

        <section class="home-section home-info">
          <div class="home-info-grid" :class="{ card: compact }">
            <!-- Subscription Usage / Active Profile card (switching lives once in the header, R5). -->
            <div
              v-if="profile"
              class="home-info-card home-row home-row-btn home-profile"
              data-testid="profile-card"
              @click="onProfileCardClick"
            >
              <div class="home-row-main">
                <div class="home-profile-head">
                  <span class="home-info-icon tone-accent" aria-hidden="true"><Icon name="layers" :size="14" /></span>
                  <h2 class="home-row-title" :title="profile.name">
                    <template v-if="!compact">{{ profile.name }}<Icon v-if="snap.profiles.length > 1" name="chevron-down" :size="13" class="home-profile-switch-cue" aria-hidden="true" /></template>
                    <template v-else>
                      {{ hasQuota ? tr('订阅用量') : tr('当前配置') }}<span class="sr-only"> · {{ profile.name }}</span>
                    </template>
                  </h2>
                  <span class="home-row-trailing">
                    <button
                      v-if="profile.kind === 'subscription'"
                      type="button"
                      class="link-btn home-update home-reveal touch-elsewhere"
                      :title="currentRecovery?.success"
                      :disabled="updateBusy"
                      :aria-busy="updateBusy || undefined"
                      data-testid="update-subscription"
                      @click.stop="store.update(profile.id)"
                    >
                      <span v-if="updateBusy" class="spinner xs" aria-hidden="true" />
                      {{ updateBusy ? tr('更新中') : tr('更新') }}
                    </button>
                    <span v-if="usedPercent != null" class="home-usage-pct mono" :class="{ warn: usedPercent > 85, danger: usedPercent >= 98 }" data-testid="home-usage-percent">{{ Math.round(usedPercent) }}%</span>
                    <button type="button" class="icon-btn sm home-manage" :title="tr('管理')" :aria-label="tr('管理')" data-testid="home-profile-manage" @click.stop="store.go('profiles')">
                      <Icon name="chevron-right" :size="16" />
                    </button>
                  </span>
                </div>
                <span v-if="currentRecovery?.reason || !hasQuota" class="home-row-sub" :class="{ 'profile-times': currentRecovery?.reason }">
                  {{ profile.kind === 'local' ? tr('本地配置') : currentRecovery?.success }}
                  <span v-if="profile.kind === 'subscription' && currentRecovery?.reason">{{ currentRecovery.attempt }}</span>
                </span>
                <SubscriptionUsage
                  v-if="showHeaderQuota"
                  class="home-usage"
                  :profile="{ used: profile.used, total: profile.total, expire: expiresSoon ? profile.expire : null }"
                />
                <span v-else-if="infoNodeQuota && showInfoQuota" class="home-usage" data-testid="home-info-quota">
                  <span v-if="infoNodeQuota.usage" class="usage-bar">
                    <span
                      :style="{ width: `${infoNodeQuota.usage.percent > 0 ? Math.max(infoNodeQuota.usage.percent, 1.5) : 0}%` }"
                      :class="{
                        danger: infoNodeQuota.usage.percent >= 98,
                        warn: infoNodeQuota.usage.percent > 85 && infoNodeQuota.usage.percent < 98,
                      }"
                    />
                  </span>
                  <span class="home-usage-text">
                    <span v-if="infoNodeQuota.usage" class="mono">
                      <strong>{{ infoNodeQuota.usage.used }}</strong> / {{ infoNodeQuota.usage.total }}
                    </span>
                    <span v-else-if="infoNodeQuota.remaining" class="mono">{{ tr('剩余 {0}', { 0: infoNodeQuota.remaining.value }) }}</span>
                    <span v-if="infoNodeQuota.expire && expiresSoon" class="text-warn">{{ tr('到期 {0}', { 0: infoNodeQuota.expire.value }) }}</span>
                  </span>
                </span>
                <p v-if="lowQuotaText" class="home-quota-low" :class="{ danger: (usedPercent ?? 0) >= 98 }" data-testid="home-quota-low">
                  {{ lowQuotaText }}<template v-if="infoNodeQuota?.resetDays"> · {{ resetDaysText(infoNodeQuota.resetDays.value) }}</template>
                </p>
                <span v-if="currentRecovery?.reason" class="field-error home-profile-failure" role="alert">
                  <Icon name="alert" :size="13" />
                  <span class="grow">
                    {{ tr(currentRecovery.reason) }}
                    <strong v-if="profile.kind === 'subscription'">{{ currentRecovery.version }}</strong>
                  </span>
                  <button
                    v-if="profile.kind === 'subscription' && !(profile.override_error && currentRecovery.action === 'override')"
                    type="button"
                    class="link-btn"
                    :disabled="updateBusy"
                    :aria-busy="updateBusy || undefined"
                    :data-testid="`home-profile-${currentRecovery.action}`"
                    @click.stop="recover(profile)"
                  >
                    <span v-if="updateBusy" class="spinner xs" aria-hidden="true" />
                    {{ updateBusy ? tr('更新中') : currentRecovery.label }}
                  </button>
                </span>
                <span v-if="profile.override_error" class="field-error home-profile-failure">
                  <Icon name="alert" :size="13" />
                  <span class="grow">{{ tr(profile.override_error) }}</span>
                  <button type="button" class="link-btn" data-testid="home-override-fix" @click.stop="openProfileOverride(profile.id)">{{ tr('修改覆写') }}</button>
                </span>
              </div>
            </div>
            <button
              v-else-if="snap.custom_profile_active"
              type="button"
              class="home-info-card home-row home-row-btn home-profile home-profile-row home-data-card"
              data-testid="profile-card"
              @click="store.go('profiles')"
            >
              <span class="home-row-main" data-testid="home-custom-profile-summary">
                <span class="home-row-title">
                  <span class="home-info-icon tone-accent" aria-hidden="true"><Icon name="layers" :size="14" /></span>
                  <span>{{ t('customNodes.standaloneActive') }}</span>
                </span>
                <span class="home-row-sub">{{ tr('独立使用 {0} 个已启用的自建节点', { 0: enabledCustomNodeCount }) }}</span>
              </span>
              <Icon name="chevron-right" :size="16" class="home-chevron" />
            </button>
            <button
              v-else
              type="button"
              class="home-info-card home-row home-row-btn home-profile home-profile-row home-data-card"
              data-testid="profile-card"
              @click="store.go('profiles')"
            >
              <span v-if="!snap.profiles.length && snap.custom_nodes.nodes.length > 0" class="home-row-main home-row-sub" data-testid="home-custom-only-hint">
                {{ tr('当前有 {0} 个自建节点，点击连接即可启用纯自建模式', { 0: snap.custom_nodes.nodes.length }) }}
              </span>
              <span v-else class="home-row-main home-row-sub">{{ tr('还没有启用配置，去配置页选择一份') }}</span>
              <Icon name="chevron-right" :size="16" class="home-chevron" />
            </button>

            <!-- 今日用量 (R5/R7): only while the Home preference is on. -->
            <button
              v-if="todayUsageOn && todaySummary && (trafficHistoryEnabled || todaySummary.total)"
              type="button"
              class="home-info-card home-row home-row-btn home-data-card"
              :aria-label="t('settings.traffic.open')"
              data-testid="today-usage-card"
              @click="store.openTrafficStats()"
            >
              <span class="home-row-title">
                <span class="home-info-icon tone-cyan" aria-hidden="true"><Icon name="bar-chart" :size="14" /></span>
                <span>{{ tr('今日用量') }}</span>
              </span>
              <span class="home-figure">{{ formatBytes(todaySummary.total) }}</span>
              <span v-if="todaySummary.proxyShare != null" class="home-share-bar" aria-hidden="true">
                <span class="home-share-fill" :style="{ width: `${Math.max(todaySummary.proxyShare, 2)}%` }" />
              </span>
              <span class="home-row-sub home-today">
                <template v-if="todaySummary.total">
                  <span><Icon name="down" :size="12" class="home-rate-icon down" /><span data-testid="today-usage-download">{{ formatBytes(todaySummary.download) }}</span></span>
                  <span><Icon name="up" :size="12" class="home-rate-icon up" /><span data-testid="today-usage-upload">{{ formatBytes(todaySummary.upload) }}</span></span>
                </template>
                <span v-if="todaySummary.proxyShare != null" class="home-today-share" data-testid="today-usage-share">{{ tr('代理 {0}% · 直连 {1}%', { 0: todaySummary.proxyShare, 1: 100 - todaySummary.proxyShare }) }}</span>
                <span v-else data-testid="today-usage-empty">{{ tr('今天还没有记录到流量') }}</span>
              </span>
              <span class="home-chevron" data-testid="today-usage-open" aria-hidden="true"><Icon name="chevron-right" :size="16" /></span>
            </button>
            <div v-else-if="todayUsageOn" class="home-info-card home-row home-data-card home-data-card-note" data-testid="today-usage-card">
              <span class="home-row-title">
                <span class="home-info-icon tone-cyan" aria-hidden="true"><Icon name="bar-chart" :size="14" /></span>
                <span>{{ tr('今日用量') }}</span>
              </span>
              <span v-if="todayUsage" class="home-row-sub home-data-note" data-testid="today-usage-off">{{ tr('今日用量来自流量历史，开启记录后开始统计') }}</span>
              <button
                v-if="todayUsage"
                type="button"
                class="link-btn home-data-action"
                data-testid="today-usage-enable"
                @click="store.setTrafficRecording(true)"
              >{{ t('traffic.enable') }}</button>
            </div>

            <!-- Exit IP (R3/R5/R7): one card; the sheet holds copy, details and re-query. -->
            <button
              v-if="showExitIpRow"
              type="button"
              class="home-info-card home-row home-row-btn home-data-card"
              :class="{ stale: store.exitIpStale.value }"
              data-testid="exit-ip-row"
              @click="store.openExitIpSheet()"
            >
              <span class="home-row-title">
                <span class="home-info-icon tone-violet" aria-hidden="true"><Icon name="globe" :size="14" /></span>
                <span>{{ t('exitIp.title') }}</span>
                <span v-if="store.exitIpStale.value" class="tag sm warn" data-testid="exit-ip-stale">{{ t('exitIp.changed') }}</span>
              </span>
              <span class="home-figure home-exit-figure">
                <span v-if="store.exitIpBusy.value" class="spinner sm" role="status" :aria-label="t('exitIp.querying')" data-testid="exit-ip-busy" />
                <span v-else-if="snap.connected && store.exitIp.value" class="ellipsis" :title="store.exitIp.value.ip" data-testid="exit-ip-value">{{ store.exitIp.value.ip }}</span>
                <span v-else class="muted" aria-hidden="true">—</span>
              </span>
              <span v-if="!snap.connected" class="home-row-sub" data-testid="exit-ip-offline">{{ t('exitIp.offline') }}</span>
              <span v-else-if="store.exitIpError.value && !store.exitIpBusy.value" class="home-row-sub text-error" role="alert" data-testid="exit-ip-error">{{ tr(store.exitIpError.value) }}</span>
              <span v-else-if="store.exitIp.value" class="home-row-sub">
                <span v-if="exitIpFlag" class="home-flag" aria-hidden="true" data-testid="exit-ip-flag"><FlagText :text="exitIpFlag" /></span>
                <span data-testid="exit-ip-region" :title="t('exitIp.region', { region: store.exitIp.value.region || '—' })">{{ store.exitIp.value.region || '—' }}</span>
                <span aria-hidden="true"> · </span>
                <span data-testid="exit-ip-isp" :title="t('exitIp.isp', { isp: store.exitIp.value.isp || '—' })">{{ store.exitIp.value.isp || '—' }}</span>
              </span>
              <span v-else class="home-row-sub" data-testid="exit-ip-query">{{ tr('查看 IP、地区与运营商') }}</span>
              <Icon name="chevron-right" :size="16" class="home-chevron" />
            </button>

            <!-- Restrained Tailscale status entry (R5/R7): shown only when configured. -->
            <button
              v-if="tailscaleEntry"
              type="button"
              class="home-info-card home-row home-row-btn home-data-card"
              data-testid="home-tailscale-row"
              @click="store.openSettings('tailscale')"
            >
              <span class="home-row-main">
                <span class="home-row-title">
                  <span class="home-info-icon tone-good" aria-hidden="true"><Icon name="shield" :size="14" /></span>
                  <span>Tailscale</span>
                  <span
                    :class="[['warn', 'danger'].includes(tailscaleEntry.tone) ? 'tag sm' : 'plain-tag', tailscaleEntry.tone]"
                    data-testid="home-tailscale-badge"
                  >{{ tailscaleEntry.badge }}</span>
                </span>
                <span class="home-row-sub" data-testid="home-tailscale-summary">{{ tailscaleEntry.summary }}</span>
              </span>
              <Icon name="chevron-right" :size="16" class="home-chevron" />
            </button>

            <!-- Traffic stats while disconnected; when connected the telemetry meta carries the entry. -->
            <button
              v-if="trafficHistoryEnabled && !snap.connected && !todayUsageOn"
              type="button"
              class="home-info-card home-row home-row-btn home-data-card"
              data-testid="home-traffic-stats"
              @click="store.openTrafficStats()"
            >
              <span class="home-row-main">
                <span class="home-row-title">
                  <span class="home-info-icon tone-cyan" aria-hidden="true"><Icon name="bar-chart" :size="14" /></span>
                  <span>{{ t('traffic.viewStats') }}</span>
                </span>
              </span>
              <Icon name="chevron-right" :size="16" class="home-chevron" />
            </button>
          </div>
        </section>
      </div>
    </template>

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
.profile-times {
  white-space: normal;
}

.profile-times span,
.home-profile-failure strong,
.profile-sheet-error strong {
  display: block;
}

.home-profile-failure,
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

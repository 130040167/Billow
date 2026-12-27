<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import TailscalePeerRow from './TailscalePeerRow.vue'
import TailscalePingFeedback from './TailscalePingFeedback.vue'
import CustomNodeEditModal, { type TailscaleExitNodeOption } from '../../components/CustomNodeEditModal.vue'
import Icon from '../../components/Icon.vue'
import Modal from '../../components/Modal.vue'
import Segmented from '../../components/Segmented.vue'
import SelectField from '../../components/SelectField.vue'
import Toggle from '../../components/Toggle.vue'
import SettingsRow from '../../components/settings/SettingsRow.vue'
import SettingsSection from '../../components/settings/SettingsSection.vue'
import type { TailscaleLogin } from '../../lib/backend'
import { parseCustomNodeYaml, serializeCustomNodeForm, validateTailscaleControlUrl } from '../../lib/customNodeForm'
import { tr } from '../../lib/i18n'
import { openExternal } from '../../lib/links'
import { useSettingsSave } from '../../lib/settings/save'
import { useStore } from '../../lib/store'
import {
  cleanDnsName,
  listTailscaleNodes,
  pickTailscaleNode,
  tailscaleStage,
  type TailscaleNodeEntry,
  type TailscalePrimaryId,
} from '../../lib/tailscaleStage'
import {
  defaultTailscaleRouting,
  type CustomNode,
  type TailscalePeerStatus,
  type TailscalePingResult,
  type TailscaleRoutingScope,
  type TailscaleRoutingSettings,
  type TailscaleStatus,
} from '../../lib/types'
import { useServerMode } from '../../lib/webSession'

defineProps<{ compact?: boolean }>()
const store = useStore()
const server = useServerMode()
const { current, save } = useSettingsSave()

const NODE_TEMPLATE = `name: Tailscale
type: tailscale
hostname: billow
auth-key: ""
udp: true
accept-routes: false`

const snap = computed(() => store.snapshot.value)
const isWindows = computed(() => store.isWindows.value)
const mobile = computed(() => store.isIos.value || store.isAndroid.value)
const coexistenceEditable = computed(() => server.value || (!mobile.value && !snap.value.packet_tunnel))
const isRustEngine = computed(() => (snap.value.running_engine ?? store.displayedKernel.value.id) === 'rust')
const proxy = computed(() => snap.value.settings.system_proxy)
const savedBypass = computed(() => (coexistenceEditable.value ? (proxy.value.tailscale_bypass || '').trim() : ''))
const routing = computed<TailscaleRoutingSettings>(() => current.value.tailscale_routing ?? defaultTailscaleRouting())
const routingState = computed(() => snap.value.tailscale_routing_state)

// ── Node discovery: merge custom Tailscale nodes + runtime profile Tailscale nodes (shared stage model).
const customTsNodes = computed(() =>
  snap.value.custom_nodes.nodes.filter((item) => item.protocol.toLowerCase() === 'tailscale'),
)
const hasActiveProfile = computed(() => Boolean(snap.value.active_id || snap.value.custom_profile_active))
const allNodes = computed<TailscaleNodeEntry[]>(() => listTailscaleNodes(snap.value))

const selectedName = ref('')
const selectedEntry = computed<TailscaleNodeEntry | null>(() =>
  pickTailscaleNode(allNodes.value, [selectedName.value, routing.value.node_name]),
)

const runtimeNodeName = computed(() => selectedEntry.value?.runtimeName || '')
const nodeSelectOptions = computed(() =>
  allNodes.value.map((item) => ({
    value: item.name,
    label: item.enabled ? item.name : `${item.name} · ${tr('已停用')}`,
  })),
)

// ── Mode switch (Built-in node vs Official app coexistence).
type WorkspaceMode = 'outbound' | 'client'
const mode = ref<WorkspaceMode>(
  store.settingsFocus.value === 'tailscale-coexistence' || (!allNodes.value.length && Boolean(savedBypass.value))
    ? 'client'
    : 'outbound',
)
const modeOptions = computed(() => [
  { id: 'outbound' as const, label: tr('内置节点') },
  { id: 'client' as const, label: tr('官方共存') },
])

watch(
  () => store.settingsFocus.value,
  (focus) => {
    if (focus === 'tailscale-coexistence') mode.value = 'client'
    else if (focus === 'tailscale-routing' || focus === 'tailscale-peers') mode.value = 'outbound'
  },
  { immediate: true, flush: 'sync' },
)

const busy = computed(() =>
  Boolean(
    store.busy.settings ||
      store.busy.mode ||
      store.busy['customNodes:import'] ||
      store.busy['customNodes:overlay'] ||
      store.busy['customNodes:save'] ||
      store.busy['customNodes:useProfile'] ||
      store.connecting.value,
  ),
)

const hasCoexistenceConflict = computed(
  () => Boolean(savedBypass.value) && Boolean(routingState.value?.conflict_with_bypass),
)

// ── Rust live device status, Peer topology, ping & logout.
const liveStatus = computed<TailscaleStatus | null>(() =>
  runtimeNodeName.value && isRustEngine.value && snap.value.kernel_running
    ? store.tailscaleStatuses.value[runtimeNodeName.value] ?? null
    : null,
)
const statusBusy = ref(false)
const statusError = ref('')
let statusRevision = 0

async function refreshStatus(manual = false) {
  const target = runtimeNodeName.value
  if (!isRustEngine.value || !snap.value.kernel_running || !target) return
  if (snap.value.packet_controller_ready === false) return
  if (statusBusy.value && !manual) return
  const currentRev = ++statusRevision
  statusBusy.value = true
  statusError.value = ''
  try {
    await store.tailscaleStatus(target)
  } catch (cause) {
    if (currentRev !== statusRevision) return
    const code = cause instanceof Error ? cause.message : String(cause)
    if (code === 'kernel_unavailable') statusError.value = tr('请先启动 Rust 内核。')
    else if (code === 'node_unavailable') statusError.value = tr('当前配置中未找到该活跃节点，请检查节点启用与订阅叠加状态。')
    else if (code === 'controller_unavailable') statusError.value = tr('正在等待 VPN 扩展的控制器就绪…')
    else statusError.value = tr('暂时无法读取 Tailscale 状态，请检查控制服务器连接后重试。')
  } finally {
    if (currentRev === statusRevision) statusBusy.value = false
  }
}

watch(
  [
    runtimeNodeName,
    isRustEngine,
    () => snap.value.kernel_running,
    () => snap.value.packet_controller_ready,
    () => snap.value.active_id,
    mode,
  ],
  ([target, rust, running, controllerReady, , currentMode], _, onCleanup) => {
    statusRevision += 1
    statusBusy.value = false
    statusError.value = ''
    if (currentMode === 'outbound' && rust && running && controllerReady !== false && target) {
      void refreshStatus(false)
      // Traffic can start a session lazily. Read the local controller while
      // this pane is visible, without initiating sign-in or a peer probe.
      const refreshVisible = () => {
        if (!document.hidden && !busy.value && !loginBusy.value && !logoutBusy.value) void refreshStatus()
      }
      const timer = setInterval(refreshVisible, 12_000)
      document.addEventListener('visibilitychange', refreshVisible)
      onCleanup(() => {
        clearInterval(timer)
        document.removeEventListener('visibilitychange', refreshVisible)
      })
    }
  },
  { immediate: true },
)

// ── Interactive browser authorization (Rust only, user-gesture gated).
const logoutConfirmOpen = ref(false)
const logoutBusy = ref(false)
const logoutError = ref('')
const login = ref<TailscaleLogin>()
const loginBusy = ref(false)
const loginError = ref('')
let loginRevision = 0

// Traffic or a second panel can complete authorization while the browser
// is open. An online device no longer needs the one-time link.
watch([() => liveStatus.value?.phase, login], ([phase, attempt]) => {
  if (phase !== 'online') return
  if (attempt?.status === 'pending') login.value = undefined
  loginError.value = ''
})

watch(
  [
    runtimeNodeName,
    () => snap.value.active_id,
    () => snap.value.kernel_running,
    () => snap.value.packet_controller_ready,
    mode,
  ],
  () => {
    loginRevision += 1
    logoutConfirmOpen.value = false
    logoutError.value = ''
    login.value = undefined
    loginError.value = ''
    loginBusy.value = false
  },
  { flush: 'sync' },
)

// The browser receives a one-time link. Native builds only return the
// displayed origin and open the link inside the host on a separate click.
function checkedLogin(result: TailscaleLogin): TailscaleLogin {
  if (result.status !== 'pending') return result
  if (!result.origin || validateTailscaleControlUrl(result.origin)) throw new Error('invalid_origin')
  const origin = new URL(result.origin).origin
  const link = result.auth_url
  if (link == null) return { status: 'pending', origin }
  const authority = /^(https?:\/\/[^/?#]+)\//i.exec(link)?.[1]
  if (
    !authority || validateTailscaleControlUrl(authority) ||
    new TextEncoder().encode(link).length > 4096 || /[\\#\s\p{Cc}]/u.test(link)
  ) throw new Error('invalid_origin')
  const url = new URL(link)
  if (url.origin !== origin) throw new Error('invalid_origin')
  return { status: 'pending', origin, auth_url: url.href }
}

async function authorize(action: 'start' | 'open' | 'check') {
  const target = runtimeNodeName.value
  if (loginBusy.value || !target || !snap.value.kernel_running || !isRustEngine.value) return
  const currentRev = loginRevision
  loginBusy.value = true
  loginError.value = ''
  try {
    const pending = login.value?.status === 'pending' ? login.value : undefined
    if (action === 'open' && pending?.auth_url) {
      await openExternal(pending.auth_url)
      return
    }
    const response = await store.tailscaleLogin(
      target,
      action === 'check',
      action === 'open' ? pending?.origin : undefined,
    )
    if (currentRev !== loginRevision) return
    const result = checkedLogin(response)
    if (result.status === 'pending' && action === 'check') {
      loginError.value = tr('尚未确认授权，请在浏览器完成登录后再试。')
    }
    login.value = result
    if (result.status === 'authorized') {
      await refreshStatus(true)
    }
  } catch (cause) {
    if (currentRev !== loginRevision) return
    const code = cause instanceof Error ? cause.message : String(cause)
    if (code === 'node_unavailable') {
      loginError.value = tr('请检查当前配置是否已启用该节点，且节点名称唯一。')
    } else if (code === 'kernel_unavailable') {
      loginError.value = tr('请先启动 Rust 内核。')
    } else if (code === 'controller_unavailable') {
      loginError.value = tr('正在等待 VPN 扩展的控制器就绪…')
    } else if (code === 'login_timeout') {
      loginError.value = tr('等待超时，请完成浏览器授权后重试。')
    } else if (action === 'open') {
      loginError.value = tr('无法打开浏览器，请重新获取登录地址。')
    } else {
      loginError.value = tr('授权失败，请检查控制服务器、入网密钥和设备审批状态。')
    }
  } finally {
    if (currentRev === loginRevision) loginBusy.value = false
  }
}

// ── In-place node create / edit / enable / quick-add.
const editorOpen = ref(false)
const editingNode = ref<CustomNode | null>(null)
const quickAddBusy = ref(false)
let knownNodeIdsBeforeAdd = new Set<string>()

const availableExitPeers = computed<readonly TailscaleExitNodeOption[]>(() =>
  (liveStatus.value?.peers ?? [])
    .filter((peer) => peer.is_exit_node)
    .map((peer) => ({
      name: peer.name,
      dns_name: peer.dns_name,
      ips: peer.ips,
      online: peer.online,
    })),
)

function openCreateNode() {
  knownNodeIdsBeforeAdd = new Set(customTsNodes.value.map((n) => n.id))
  editingNode.value = null
  editorOpen.value = true
}

function openEditNode(node: CustomNode) {
  knownNodeIdsBeforeAdd = new Set(customTsNodes.value.map((n) => n.id))
  editingNode.value = node
  editorOpen.value = true
}

function onNodeSaved() {
  editorOpen.value = false
  const editedId = editingNode.value?.id
  if (editedId) {
    const updated = customTsNodes.value.find((item) => item.id === editedId)
    if (updated) selectedName.value = updated.name
  } else {
    const created = customTsNodes.value.find((item) => !knownNodeIdsBeforeAdd.has(item.id))
    if (created) selectedName.value = created.name
  }
  editingNode.value = null
  if (isRustEngine.value && snap.value.kernel_running && runtimeNodeName.value) {
    void refreshStatus(true)
  }
}

const canQuickAdd = computed(() => isRustEngine.value && !allNodes.value.length)
async function quickAddNode() {
  if (busy.value || quickAddBusy.value || !canQuickAdd.value) return
  quickAddBusy.value = true
  try {
    const result = await store.importCustomNodes(NODE_TEMPLATE)
    if (result?.imported[0]) {
      selectedName.value = result.imported[0].name
    }
  } finally {
    quickAddBusy.value = false
  }
}

async function enableCustomNode(node: CustomNode) {
  if (busy.value) return
  await store.saveCustomNode({
    id: node.id,
    name: node.name,
    enabled: true,
    note: node.note,
    raw_yaml: node.raw_yaml,
    dialer: node.dialer,
  })
}

function copyTemplate() {
  void store.copyText(NODE_TEMPLATE, tr('已复制节点模板'))
}

// ── Managed Tailnet routing & MagicDNS (R3).
const routeInput = ref('')
const routeError = ref('')
const domainDraft = ref(routing.value.tailnet_domain)
const domainFocused = ref(false)
const domainError = ref('')
watch(
  () => (snap.value.settings.tailscale_routing ?? defaultTailscaleRouting()).tailnet_domain,
  (next) => {
    if (!domainFocused.value && !domainError.value) domainDraft.value = next
  },
)

const routingScopeOptions = computed(() => [
  { id: 'network' as const, label: tr('整个 Tailnet 网段') },
  { id: 'custom' as const, label: tr('仅指定 IP / 子网') },
])

const routingBindOptions = computed(() => {
  const options = allNodes.value.map((item) => ({
    value: item.name,
    label: item.enabled ? item.name : `${item.name} · ${tr('已停用')}`,
  }))
  const bound = routing.value.node_name.trim()
  if (bound && !options.some((opt) => opt.value === bound)) {
    options.unshift({ value: bound, label: `${bound} · ${tr('未找到')}` })
  }
  return options
})

// A routing reload can return an online device to the lazy "authorized"
// state. Keep only its form suggestions. Peer health and routes still come
// from the current status, and reconnecting remains an explicit action.
const previousHints = ref<{ domain: string; subnets: string[] }>()
watch(
  [runtimeNodeName, mode, isRustEngine, () => snap.value.active_id, () => snap.value.kernel_running,
    () => selectedEntry.value?.customNode?.raw_yaml],
  () => { previousHints.value = undefined },
  { flush: 'sync' },
)
watch(liveStatus, (status) => {
  if (status?.phase !== 'authorized') previousHints.value = undefined
}, { flush: 'sync' })

function routingHints(status: TailscaleStatus) {
  const subnets = new Set<string>()
  for (const peer of status.peers) {
    for (const cidr of peer.advertised_routes) {
      if (cidr.trim()) subnets.add(cidr.trim())
    }
  }
  // Older kernels may report Headscale's IP or host as the tailnet name.
  const self = status.self_node
  const suffix = cleanDnsName(self.dns_name).split('.').slice(1).join('.')
  const domain = normalizeTailnetDomainInput(suffix || self.tailnet || '')
  return {
    domain: isValidTailnetDomain(domain) && domain !== 'ts.net' && !isValidIpv4(domain) ? domain : '',
    subnets: [...subnets],
  }
}

const suggestedRoutes = computed(() => {
  const status = liveStatus.value
  if (routing.value.node_name && routing.value.node_name !== selectedEntry.value?.name) return
  if (status?.phase === 'online') return routingHints(status)
  if (status?.phase === 'authorized') return previousHints.value
})
const approvedSubnets = computed(() => suggestedRoutes.value?.subnets ?? [])
// Approved routes already have a toggle. Keep a separate remove button
// only for manually added routes and routes no longer in the current map.
const manualRoutes = computed(() => routing.value.routes.filter((route) => !approvedSubnets.value.includes(route)))
const detectedTailnetDomain = computed(() => suggestedRoutes.value?.domain ?? '')

function isValidIpv4(addr: string): boolean {
  const parts = addr.split('.')
  return parts.length === 4 && parts.every((p) => /^(0|[1-9]\d{0,2})$/.test(p) && Number(p) <= 255)
}

function isValidIpv6(addr: string): boolean {
  if (!addr || addr.includes(':::')) return false
  const halves = addr.split('::')
  if (halves.length > 2) return false

  const parseGroups = (part: string, allowIpv4Tail: boolean): number | null => {
    if (!part) return 0
    const segments = part.split(':')
    let count = 0
    for (let i = 0; i < segments.length; i += 1) {
      const seg = segments[i]!
      if (!seg) return null
      if (allowIpv4Tail && i === segments.length - 1 && seg.includes('.')) {
        if (!isValidIpv4(seg)) return null
        count += 2
      } else {
        if (!/^[0-9a-fA-F]{1,4}$/.test(seg)) return null
        count += 1
      }
    }
    return count
  }

  if (halves.length === 1) {
    return parseGroups(halves[0]!, true) === 8
  }
  const left = parseGroups(halves[0]!, false)
  const right = parseGroups(halves[1]!, true)
  return left !== null && right !== null && left + right <= 7
}

function isValidIpOrCidr(raw: string): boolean {
  const text = raw.trim()
  if (!text) return false
  const slash = text.indexOf('/')
  const addr = slash >= 0 ? text.slice(0, slash) : text
  const prefixStr = slash >= 0 ? text.slice(slash + 1) : null
  if (addr.includes(':')) {
    if (!isValidIpv6(addr)) return false
    if (prefixStr !== null) {
      if (!/^\d{1,3}$/.test(prefixStr)) return false
      const bits = Number(prefixStr)
      if (bits < 0 || bits > 128) return false
    }
    return true
  }
  if (addr.includes('.')) {
    if (!isValidIpv4(addr)) return false
    if (prefixStr !== null) {
      if (!/^\d{1,2}$/.test(prefixStr)) return false
      const bits = Number(prefixStr)
      if (bits < 0 || bits > 32) return false
    }
    return true
  }
  return false
}

function normalizeTailnetDomainInput(raw: string): string {
  let s = raw.trim().toLowerCase()
  while (s.startsWith('+.') || s.startsWith('*.') || s.startsWith('.')) {
    s = s.startsWith('+.') || s.startsWith('*.') ? s.slice(2) : s.slice(1)
  }
  while (s.endsWith('.')) {
    s = s.slice(0, -1)
  }
  return s
}

function isValidTailnetDomain(domain: string): boolean {
  if (!domain || domain.length > 253) return false
  return domain
    .split('.')
    .every(
      (label) =>
        label.length > 0 &&
        label.length <= 63 &&
        !label.startsWith('-') &&
        !label.endsWith('-') &&
        /^[a-z0-9-]+$/.test(label),
    )
}

async function patchRouting(patch: Partial<TailscaleRoutingSettings>) {
  const next: TailscaleRoutingSettings = {
    ...routing.value,
    ...patch,
  }
  if (next.enabled && !next.node_name.trim() && selectedEntry.value) {
    next.node_name = selectedEntry.value.name
  }
  if (liveStatus.value?.phase === 'online' && next.enabled && next.node_name === selectedEntry.value?.name) {
    previousHints.value = routingHints(liveStatus.value)
  }
  const saved = await save({ tailscale_routing: next })
  // A reload can leave the device authorized but waiting for new traffic.
  if (saved && mode.value === 'outbound') void refreshStatus(true)
  return saved
}

/** Managed routing needs a node to bind; without one the toggle stays off and explains why (R7). */
const routingUnavailable = computed(() => !allNodes.value.length && !routing.value.enabled)

async function toggleRoutingEnabled(on: boolean) {
  const nodeName = routing.value.node_name.trim() || selectedEntry.value?.name || ''
  if (on && !nodeName) return
  await patchRouting({ enabled: on, node_name: nodeName })
}

async function toggleSubnetRoute(cidr: string) {
  const exists = routing.value.routes.includes(cidr)
  const routes = exists
    ? routing.value.routes.filter((item) => item !== cidr)
    : [...routing.value.routes, cidr]
  await patchRouting({ routes })
}

async function addCustomRoutes() {
  const items = routeInput.value
    .split(/[\s,，;；]+/)
    .map((s) => s.trim())
    .filter(Boolean)
  if (!items.length) return
  const bad = items.find((item) => !isValidIpOrCidr(item))
  if (bad) {
    routeError.value = tr('无法识别「{0}」，请输入合法 IP 或网段（如 100.64.0.21 或 10.10.0.0/24）', { 0: bad })
    return
  }
  routeError.value = ''
  const nextRoutes = [...routing.value.routes]
  for (const item of items) {
    if (!nextRoutes.includes(item)) nextRoutes.push(item)
  }
  const saved = await patchRouting({ routes: nextRoutes })
  if (!saved) {
    routeError.value = store.lastRunError.value ?? tr('分流网段未能保存，请稍后重试。')
    return
  }
  routeInput.value = ''
}

async function removeCustomRoute(item: string) {
  await patchRouting({ routes: routing.value.routes.filter((r) => r !== item) })
}

async function commitTailnetDomain() {
  domainFocused.value = false
  const raw = domainDraft.value.trim()
  const clean = raw ? normalizeTailnetDomainInput(raw) : ''
  if (raw && !isValidTailnetDomain(clean)) {
    domainError.value = tr('Tailnet 域名后缀格式无效，例如 tail12345.ts.net')
    return
  }
  domainError.value = ''
  if (clean === routing.value.tailnet_domain) {
    domainDraft.value = clean
    return
  }
  const saved = await patchRouting({ tailnet_domain: clean })
  if (!saved) {
    domainError.value = store.lastRunError.value ?? tr('Tailnet 域名后缀未能保存，请稍后重试。')
    return
  }
  domainDraft.value = clean
}

const routingPreview = computed(() => {
  const st = routingState.value
  if (routing.value.enabled && st && (st.injected_rules.length > 0 || st.injected_dns_policies.length > 0)) {
    return {
      rules: st.injected_rules,
      dns: st.injected_dns_policies,
      live: true,
    }
  }
  const nodeLabel = routing.value.node_name.trim() || selectedEntry.value?.name || 'Tailscale'
  const rules: string[] = []
  const dns: string[] = []
  const domain = routing.value.tailnet_domain.trim().replace(/^\.+|\.+$/g, '')
  if (routing.value.magic_dns) {
    rules.push(`DOMAIN-SUFFIX,ts.net,${nodeLabel}`)
    dns.push(`+.ts.net -> tailscale://${nodeLabel}`)
    if (domain && domain.toLowerCase() !== 'ts.net') {
      rules.push(`DOMAIN-SUFFIX,${domain},${nodeLabel}`)
      dns.push(`+.${domain} -> tailscale://${nodeLabel}`)
    }
  }
  if (routing.value.scope === 'network') {
    rules.push(`IP-CIDR,100.64.0.0/10,${nodeLabel},no-resolve`)
    rules.push(`IP-CIDR6,fd7a:115c:a1e0::/48,${nodeLabel},no-resolve`)
  }
  for (const route of routing.value.routes) {
    const kind = route.includes(':') ? 'IP-CIDR6' : 'IP-CIDR'
    const cidr = route.includes('/') ? route : `${route}${route.includes(':') ? '/128' : '/32'}`
    const line = `${kind},${cidr},${nodeLabel},no-resolve`
    if (!rules.includes(line)) rules.push(line)
  }
  return { rules, dns, live: false }
})

const routingStatusBanner = computed<{ tone: 'good' | 'warn' | 'poor' | 'neutral'; text: string; action?: 'enable-node' | 'overlay' | 'standalone' | 'dns' | 'clear-bypass' | 'rule-mode' } | null>(() => {
  if (!routing.value.enabled) return null
  const st = routingState.value
  if (!st) return null
  if (st.status === 'inactive_node_missing') {
    switch (st.missing_reason) {
      case 'node_disabled':
        return { tone: 'warn', text: tr('托管规则暂未生效：绑定的 Tailscale 节点已停用。'), action: 'enable-node' }
      case 'overlay_disabled':
        return { tone: 'warn', text: tr('托管规则暂未生效：当前订阅尚未开启自建节点叠加。'), action: 'overlay' }
      case 'no_profile':
        return { tone: 'warn', text: tr('托管规则暂未生效：尚未启用任何订阅或纯自建配置。'), action: 'standalone' }
      case 'no_node_selected':
        return { tone: 'warn', text: tr('托管规则暂未生效：请选择要绑定的 Tailscale 节点。') }
      default:
        return { tone: 'warn', text: tr('托管规则暂未生效：当前配置中未找到绑定的节点。') }
    }
  }
  if (st.status === 'inactive_node_incompatible') {
    return { tone: 'poor', text: tr('绑定节点名称包含逗号或换行等特殊字符，无法生成分流规则，请修改节点名称。') }
  }
  if (snap.value.mode === 'direct' || snap.value.mode === 'global') {
    return {
      tone: 'warn',
      text:
        snap.value.mode === 'direct'
          ? tr('当前为直连模式，托管 Tailnet 分流规则与 MagicDNS 已被绕过，请切换为规则模式以使其生效。')
          : tr('当前为全局模式，托管 Tailnet 分流规则与 MagicDNS 已被绕过，请切换为规则模式以使其生效。'),
      action: 'rule-mode',
    }
  }
  if (st.status === 'conflict_with_bypass') {
    return {
      tone: 'warn',
      text: tr('托管分流已注入，但与官方客户端共存绕过规则存在重叠范围。'),
      action: coexistenceEditable.value ? 'clear-bypass' : undefined,
    }
  }
  if (st.status === 'inactive_magic_dns_incompatible') {
    return { tone: 'warn', text: tr('节点名称包含特殊 URI 字符，MagicDNS 上游暂未注入，请简化节点名称。') }
  }
  if (st.status === 'inactive_dns_disabled' || st.dns_disabled) {
    return {
      tone: 'warn',
      text: tr('当前有效配置未启用 DNS 模块，MagicDNS 解析策略暂无法生效。'),
      action: 'dns',
    }
  }
  if (st.status === 'active') {
    return {
      tone: 'good',
      text: tr('托管分流已生效 · {0} 条规则 · {1} 条 DNS 策略', {
        0: st.injected_rules.length,
        1: st.injected_dns_policies.length,
      }),
    }
  }
  return null
})

async function runRoutingFix(action: 'enable-node' | 'overlay' | 'standalone' | 'dns' | 'clear-bypass' | 'rule-mode') {
  if (action === 'enable-node') {
    const target = customTsNodes.value.find((n) => n.name === routing.value.node_name) ?? selectedEntry.value?.customNode
    if (target) await enableCustomNode(target)
  } else if (action === 'overlay') {
    await store.setCustomNodesOverlay(true)
  } else if (action === 'standalone') {
    await store.useCustomProfile()
  } else if (action === 'dns') {
    store.openSettings('dns')
  } else if (action === 'clear-bypass') {
    await applyCoexistence('')
  } else if (action === 'rule-mode') {
    await store.setMode('rule')
  }
}

// ── Peer topology search/filter, exit node toggle, and in-place connectivity ping (R4).
const peerQuery = ref('')
type PeerFilter = 'all' | 'online' | 'exit' | 'routes'
const peerFilter = ref<PeerFilter>('all')
const peerFilterOptions = computed(() => [
  { id: 'all' as const, label: tr('全部') },
  { id: 'online' as const, label: tr('在线') },
  { id: 'exit' as const, label: tr('出口'), accessibleLabel: tr('出口节点') },
  { id: 'routes' as const, label: tr('子网路由') },
])

const filteredPeers = computed<TailscalePeerStatus[]>(() => {
  const peers = liveStatus.value?.peers ?? []
  const needle = peerQuery.value.trim().toLowerCase()
  return peers.filter((peer) => {
    if (peerFilter.value === 'online' && !peer.online) return false
    if (peerFilter.value === 'exit' && !peer.is_exit_node) return false
    if (peerFilter.value === 'routes' && !peer.advertised_routes.length) return false
    if (!needle) return true
    const haystack = [peer.name, peer.dns_name, ...peer.ips, ...peer.advertised_routes].join(' ').toLowerCase()
    return haystack.includes(needle)
  })
})

const exitNodeBusy = ref('')
async function togglePeerExitNode(peer: TailscalePeerStatus) {
  const custom = selectedEntry.value?.customNode
  if (!custom || exitNodeBusy.value) return
  const parsed = parseCustomNodeYaml(custom.raw_yaml)
  if (!parsed || !parsed.form) {
    store.toast(tr('当前节点配置无法自动修改出口节点，请点击编辑手动调整'), 'error')
    return
  }
  const currentExit = parsed.form.exit_node.trim().toLowerCase()
  const isSame =
    peer.is_active_exit ||
    currentExit === peer.name.toLowerCase() ||
    peer.ips.some((ip) => ip.toLowerCase() === currentExit)
  parsed.form.exit_node = isSame ? '' : peer.name
  const nextYaml = serializeCustomNodeForm(parsed.form, parsed.extraLines, parsed.extraNested)
  exitNodeBusy.value = peer.name
  try {
    const saved = await store.saveCustomNode({
      id: custom.id,
      name: custom.name,
      enabled: custom.enabled,
      note: custom.note,
      raw_yaml: nextYaml,
      dialer: custom.dialer,
    })
    if (saved) {
      store.toast(
        isSame ? tr('已取消出口节点') : tr('已将「{0}」设为当前节点出口', { 0: peer.name }),
        'success',
      )
      void refreshStatus(true)
    }
  } finally {
    exitNodeBusy.value = ''
  }
}

const manualPing = ref(false)
const pingInput = ref<HTMLInputElement | null>(null)
const pingTarget = ref('')
const pingBusy = ref(false)
const pingPeer = ref('')
const visiblePingPeer = computed(() =>
  pingPeer.value && filteredPeers.value.some((peer) => peer.name === pingPeer.value) ? pingPeer.value : '',
)
const pingResult = ref<TailscalePingResult | null>(null)
const pingError = ref('')
let pingRevision = 0

async function toggleManualPing() {
  manualPing.value = !manualPing.value
  if (manualPing.value) {
    await nextTick()
    pingInput.value?.focus()
  }
}

function clearPing() {
  pingRevision += 1
  manualPing.value = false
  pingBusy.value = false
  pingPeer.value = ''
  pingTarget.value = ''
  pingResult.value = null
  pingError.value = ''
}

watch([runtimeNodeName, () => snap.value.active_id, () => snap.value.kernel_running, mode], clearPing)

function formatPingError(code: string | null | undefined): string {
  const raw = (code ?? '').trim()
  if (!raw) return tr('连通验证失败，请稍后重试。')
  const normalized = raw.toLowerCase()

  switch (normalized) {
    case 'not_connected':
    case 'tailscale login required in settings or configure auth-key':
      return tr('当前 Tailscale 节点尚未在线，请先完成授权或连接 Tailnet 后重试。')
    case 'peer_not_found':
    case 'target not found in tailnet':
      return tr('未在当前 Tailnet 中找到对应设备，请检查 IP、设备名或 MagicDNS 名称。')
    case 'no authorized tailscale route to target':
      return tr('当前 Tailnet 中没有到达该目标的已授权路由，请检查子网路由或 ACL 权限。')
    case 'peer_offline':
      return tr('目标设备当前离线，无法完成连通验证。')
    case 'peer did not respond to ping':
      return tr('目标设备未响应连通探测，可能已离线或防火墙阻断了探测包。')
    case 'ping_timeout':
    case 'tailscale ping timed out':
      return tr('连通验证超时，目标设备未在限定时间内响应。')
    case 'tailscale session timed out':
      return tr('建立 Tailscale 会话超时，请检查控制服务器、前置代理与网络连接。')
    case 'tailscale dialer-proxy unavailable':
      return tr('所配置的前置代理当前不可用，无法发起 Tailscale 连通验证。')
    case 'invalid_target':
    case 'invalid ping target':
      return tr('请输入有效的 Tailscale IP、设备名或 MagicDNS 域名。')
    case 'kernel_unavailable':
      return tr('请先启动 Rust 内核。')
    case 'controller_unavailable':
      return tr('正在等待 VPN 扩展的控制器就绪…')
    case 'node_unavailable':
      return tr('当前配置中未找到该活跃节点。')
    case 'tailscale network changed':
    case 'tailscale session replaced':
    case 'tailscale session closed':
      return tr('网络或会话状态刚刚变更，请重新发起连通验证。')
    case 'ping_failed':
      return tr('连通验证失败，请检查节点连接与网络状态后重试。')
    default:
      break
  }

  if (normalized.includes('key expired')) {
    return tr('设备密钥已过期，请重新授权或重置设备身份后再验证。')
  }
  if (normalized.includes('dialer-proxy') || normalized.includes('dialer proxy')) {
    return tr('所配置的前置代理当前不可用，无法发起 Tailscale 连通验证。')
  }
  if (normalized.includes('login required') || normalized.includes('auth-key')) {
    return tr('当前 Tailscale 节点尚未在线，请先完成授权或连接 Tailnet 后重试。')
  }
  if (normalized.includes('timed out') || normalized.includes('timeout')) {
    return tr('连通验证超时，请检查对端在线状态与网络连接后重试。')
  }

  return tr('连通验证失败，请检查节点在线状态、网络与控制面连接后重试。')
}

async function runPing(peer?: TailscalePeerStatus) {
  const node = runtimeNodeName.value
  const target = (peer ? peer.ips[0] || peer.name : pingTarget.value).trim()
  if (!node || !snap.value.kernel_running || !isRustEngine.value || pingBusy.value) return
  if (!target) {
    pingError.value = tr('请输入有效的 Tailscale IP、设备名或 MagicDNS 域名。')
    return
  }
  if (!peer) pingTarget.value = target
  pingPeer.value = peer?.name ?? ''
  const currentRev = ++pingRevision
  pingBusy.value = true
  pingError.value = ''
  pingResult.value = null
  try {
    const res = await store.tailscalePing(node, target)
    if (currentRev !== pingRevision) return
    pingResult.value = res
    if (!res.ok) {
      pingError.value = formatPingError(res.error)
    } else {
      void refreshStatus(true)
    }
  } catch (cause) {
    if (currentRev !== pingRevision) return
    const code = cause instanceof Error ? cause.message : String(cause)
    pingError.value = formatPingError(code)
  } finally {
    if (currentRev === pingRevision) {
      pingBusy.value = false
    }
  }
}

// ── Logout & reset device identity (secondary confirmation).
async function confirmLogout() {
  const node = runtimeNodeName.value
  if (!node || logoutBusy.value) return
  const revision = loginRevision
  logoutBusy.value = true
  logoutError.value = ''
  try {
    await store.tailscaleLogout(node)
    if (revision !== loginRevision) return
    loginRevision += 1
    loginBusy.value = false
    login.value = undefined
    loginError.value = ''
    clearPing()
    logoutConfirmOpen.value = false
    void refreshStatus(true)
  } catch (cause) {
    if (revision !== loginRevision) return
    const code = cause instanceof Error ? cause.message : String(cause)
    logoutError.value =
      code === 'kernel_unavailable'
        ? tr('请先启动 Rust 内核。')
        : tr('退出重置失败，请稍后重试。')
  } finally {
    logoutBusy.value = false
  }
}

// ── Official client coexistence (R1).
const bypassScope = ref<'device' | 'network'>(savedBypass.value === 'network' ? 'network' : 'device')
const bypassPeer = ref(savedBypass.value === 'network' ? '' : savedBypass.value)
const bypassError = ref('')
watch(savedBypass, (next) => {
  bypassScope.value = next === 'network' ? 'network' : 'device'
  bypassPeer.value = next === 'network' ? '' : next
})

const bypassOptions = computed(() => [
  { id: 'device' as const, label: tr('单台设备') },
  { id: 'network' as const, label: tr('整个网段') },
])
const bypassAddress = computed(() => bypassPeer.value.trim())
const bypassValid = computed(() => {
  const parts = bypassAddress.value.split('.')
  return (
    parts.length === 4 &&
    parts[0] === '100' &&
    Number(parts[1]) >= 64 &&
    Number(parts[1]) <= 127 &&
    parts.every((part) => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255)
  )
})
const bypassIsNetwork = computed(() => bypassScope.value === 'network')
const bypassDraft = computed(() => (bypassIsNetwork.value ? 'network' : bypassValid.value ? bypassAddress.value : ''))

async function applyCoexistence(value: string) {
  if (busy.value || !coexistenceEditable.value) return
  bypassError.value = ''
  const result = await save({ system_proxy: { ...proxy.value, tailscale_bypass: value } }, { quiet: true })
  if (!result || savedBypass.value !== value) {
    bypassError.value = store.lastRunError.value ?? tr('未能应用。请检查版本和当前配置后重试。')
    return
  }
  store.toast(value ? tr('已应用共存规则') : tr('已移除共存规则'), 'success')
}

function copyPingCommand() {
  void store.copyText(`tailscale ping ${bypassAddress.value}`, tr('已复制验证命令'))
}

function openCoexistenceDocs() {
  void openExternal('https://tailscale.com/kb/1105/other-vpns').catch(() =>
    store.toast(tr('无法打开浏览器'), 'error'),
  )
}

// The selected node and the single next step share the same state as Home.
const builtInStage = computed(() =>
  tailscaleStage({
    engine: isRustEngine.value ? 'rust' : 'mihomo',
    kernelRunning: snap.value.kernel_running,
    controllerReady: snap.value.packet_controller_ready,
    node: selectedEntry.value,
    hasActiveProfile: hasActiveProfile.value,
    phase: liveStatus.value?.phase ?? null,
    loginPending: login.value?.status === 'pending',
    routingEnabled: routing.value.enabled,
  }),
)

/** Readiness steps for a node that is not usable yet; empty once the node is ready (or absent). */
const stageSteps = computed<{ id: string; label: string; state: 'done' | 'current' | 'todo' }[]>(() => {
  const entry = selectedEntry.value
  const stage = builtInStage.value.stage
  if (!entry || stage === 'online' || stage === 'mihomo-ready') return []
  const raw: { id: string; label: string; done: boolean }[] = [
    { id: 'enable', label: tr('启用节点'), done: entry.enabled },
    { id: 'runtime', label: tr('接入当前配置'), done: entry.inRuntime },
  ]
  if (!isRustEngine.value && entry.meta) raw.push({ id: 'key', label: tr('填写入网密钥'), done: entry.meta.hasAuthKey })
  raw.push({ id: 'kernel', label: tr('启动内核'), done: snap.value.kernel_running })
  // Once every prerequisite is met, the Rust authorization card below takes over.
  if (raw.every((step) => step.done)) return []
  let currentSet = false
  return raw.map((step) => {
    if (step.done) return { id: step.id, label: step.label, state: 'done' as const }
    if (!currentSet) {
      currentSet = true
      return { id: step.id, label: step.label, state: 'current' as const }
    }
    return { id: step.id, label: step.label, state: 'todo' as const }
  })
})

const workspaceEl = ref<HTMLElement | null>(null)
function revealSection(testid: string) {
  const target = workspaceEl.value?.querySelector<HTMLElement>(`[data-testid="${testid}"]`)
  if (!target) return
  const reduce = typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true
  target.scrollIntoView?.({ block: 'start', behavior: reduce ? 'auto' : 'smooth' })
  const control = target.querySelector<HTMLElement>('input[type="search"]') ??
    target.querySelector<HTMLElement>('button:not(:disabled), input:not(:disabled)')
  control?.focus({ preventScroll: true })
}

function runPrimary(id: TailscalePrimaryId) {
  const entry = selectedEntry.value
  switch (id) {
    case 'create':
      openCreateNode()
      break
    case 'enable':
      if (entry?.customNode) void enableCustomNode(entry.customNode)
      break
    case 'use-standalone':
      void store.useCustomProfile()
      break
    case 'overlay':
      void store.setCustomNodesOverlay(true)
      break
    case 'edit':
      if (entry?.customNode) openEditNode(entry.customNode)
      break
    case 'start-kernel':
      void store.connect()
      break
    case 'routing':
      revealSection('tailscale-routing-section')
      break
    case 'peers':
      revealSection('tailscale-peers-section')
      break
    case 'refresh':
      void refreshStatus(true)
      break
    case 'check-auth':
      void authorize('check')
      break
    case 'reauthorize':
    case 'connect-tailnet':
    case 'login':
      void authorize('start')
      break
  }
}

function primaryDisabled(id: TailscalePrimaryId): boolean {
  if (id === 'routing' || id === 'peers') return false
  if (id === 'refresh') return statusBusy.value || snap.value.packet_controller_ready === false
  if (id === 'check-auth' || id === 'reauthorize' || id === 'connect-tailnet' || id === 'login') return loginBusy.value
  return busy.value
}

const onlinePeers = computed(() => liveStatus.value?.peers.filter((peer) => peer.online).length ?? 0)
const hasController = computed(() => Boolean(isRustEngine.value && runtimeNodeName.value && snap.value.kernel_running))
const showSelf = computed(() => hasController.value && Boolean(liveStatus.value && liveStatus.value.phase !== 'unregistered'))
const canPing = computed(() => showSelf.value && builtInStage.value.stage !== 'pending-auth')
const deviceHostname = computed(() => {
  const name = liveStatus.value?.self_node.hostname
  return name === selectedEntry.value?.meta?.hostname ? '' : name
})
const deviceAuth = computed(() => {
  const meta = selectedEntry.value?.meta
  if (!meta || liveStatus.value?.phase !== 'online') return ''
  return meta.hasAuthKey ? tr('密钥认证') : tr('浏览器授权')
})
const stageHint = computed(() => {
  const { stage, reason } = builtInStage.value
  if (stage === 'none') {
    return isRustEngine.value
      ? tr('创建设备后，可用浏览器或入网密钥授权。')
      : tr('填写设备名和入网密钥（auth-key）即可接入。')
  }
  if (stage === 'online' || stage === 'mihomo-ready') return ''
  if (stage === 'checking' && (statusBusy.value || statusError.value)) return ''
  if (stage === 'pending-auth' && login.value?.status === 'pending') return tr('请核对登录网站，授权完成后回到这里确认。')
  if (stage === 'authorized') return tr('将使用本机已保存的凭据建立连接。')
  if (stage === 'idle') return ''
  if ((stage === 'key-expired' || stage === 'error') && liveStatus.value?.last_error) return ''
  return reason
})

const nodeMetadata = computed(() => {
  const entry = selectedEntry.value
  if (!entry) return ''
  if (!entry.meta) return tr('来自当前订阅配置')
  const meta = entry.meta
  const viaProxy = liveStatus.value?.self_node.via_dialer_proxy || (entry.customNode && entry.customNode.dialer.kind !== 'direct')
  return [
    meta.hostname || 'billow',
    login.value?.status === 'pending' ? '' : meta.controlHost,
    viaProxy ? tr('经前置代理') : '',
  ].filter(Boolean).join(' · ')
})
</script>

<template>
  <div ref="workspaceEl" class="tail-workspace" data-testid="tailscale-workspace">
    <div class="tail-mode-bar settings-subtabs" role="tablist" :aria-label="tr('Tailscale 使用模式')" data-setting="tailscale" data-testid="tailscale-mode-switch">
      <button
        v-for="opt in modeOptions"
        :key="opt.id"
        type="button"
        role="tab"
        class="settings-subtab"
        :class="{ active: mode === opt.id }"
        :aria-selected="mode === opt.id"
        :data-value="opt.id"
        :disabled="busy"
        @click="mode = opt.id"
      >
        <span class="settings-subtab-label">{{ opt.label }}</span>
      </button>
    </div>

    <div
      v-if="hasCoexistenceConflict"
      class="banner warn tail-conflict-banner"
      role="alert"
      data-testid="tailscale-conflict-banner"
    >
      <Icon name="alert" :size="16" />
      <span class="grow">
        {{ tr('检测到内置 Tailscale 节点与官方客户端共存绕过规则同时生效，可能导致 Tailnet 流量被排除。') }}
      </span>
      <button
        v-if="coexistenceEditable"
        type="button"
        class="btn ghost sm"
        :disabled="busy"
        data-testid="tailscale-clear-conflict"
        @click="applyCoexistence('')"
      >
        {{ tr('清理重叠共存规则') }}
      </button>
    </div>

    <!-- ═══════════════════ Built-in Node Mode ═══════════════════ -->
    <template v-if="mode === 'outbound'">
      <div class="settings-cols">
        <div class="settings-col">
          <SettingsSection :aria-label="tr('内置节点')" data-testid="tailscale-nodes-section">
            <div class="srow tail-node-bar" data-testid="tailscale-overview">
              <div class="tail-node-content">
                <div class="tail-node-head">
                  <div v-if="selectedEntry" class="tail-node-identity" data-testid="tailscale-selected-node">
                    <SelectField
                      v-if="allNodes.length > 1"
                      :model-value="selectedEntry.name"
                      node-names
                      :options="nodeSelectOptions"
                      :sheet="compact"
                      size="sm"
                      :disabled="loginBusy"
                      :label="tr('选择 Tailscale 节点')"
                      data-testid="tailscale-node-select"
                      @update:model-value="selectedName = String($event)"
                    />
                    <span v-else class="srow-title tail-node-name">{{ selectedEntry.name }}</span>
                  </div>
                  <h3 v-else class="tail-node-name">{{ tr('接入 Tailnet') }}</h3>
                  <span
                    class="tail-phase"
                    :class="['tone-' + builtInStage.tone, { 'sr-only': !selectedEntry }]"
                    data-testid="tailscale-overview-badge"
                    role="status"
                  >{{ builtInStage.label }}</span>
                  <div v-if="selectedEntry" class="tail-node-tools">
                    <button
                      v-if="hasController && builtInStage.primary?.id !== 'refresh'"
                      type="button"
                      class="icon-btn sm"
                      :disabled="statusBusy || snap.packet_controller_ready === false"
                      :title="tr('刷新状态')"
                      :aria-label="tr('刷新状态')"
                      data-testid="tailscale-refresh-status"
                      @click="refreshStatus(true)"
                    >
                      <Icon name="refresh" :size="15" :class="{ spin: statusBusy }" />
                    </button>
                    <button
                      v-if="selectedEntry.customNode && builtInStage.primary?.id !== 'edit'"
                      type="button"
                      class="icon-btn sm"
                      :title="tr('编辑节点')"
                      :aria-label="tr('编辑节点')"
                      :disabled="busy || loginBusy"
                      data-testid="tailscale-edit-node"
                      @click="openEditNode(selectedEntry.customNode)"
                    >
                      <Icon name="edit" :size="15" />
                    </button>
                    <button
                      type="button"
                      class="icon-btn sm"
                      :title="tr('新建节点')"
                      :aria-label="tr('新建节点')"
                      :disabled="busy || loginBusy"
                      data-testid="tailscale-create-node"
                      @click="openCreateNode"
                    >
                      <Icon name="plus" :size="17" />
                    </button>
                  </div>
                </div>
                <p v-if="selectedEntry" class="srow-desc">{{ nodeMetadata }}</p>
                <p v-if="stageHint" class="srow-desc">{{ stageHint }}</p>
                <div v-if="login?.status === 'pending'" class="tail-origin-row" data-testid="tailscale-login">
                  <Icon :name="login.origin.startsWith('http:') ? 'alert' : 'lock'" :size="13" />
                  <b class="mono" data-testid="tailscale-login-origin">{{ login.origin }}</b>
                </div>
                <p v-if="login?.status === 'pending' && login.origin.startsWith('http:')" class="small tail-http-warning" data-testid="tailscale-http-warning">
                  {{ tr('HTTP 无法验证服务器身份，仅在可信网络中使用。') }}
                </p>
                <p v-if="loginBusy" class="muted small" role="status">{{ tr('正在联系控制服务器…') }}</p>
                <p v-if="loginError" class="field-error small" role="alert" data-testid="tailscale-login-error">
                  <Icon name="alert" :size="13" /><span>{{ loginError }}</span>
                </p>
                <p v-if="statusError" class="field-error small" role="alert" data-testid="tailscale-status-error">
                  <Icon name="alert" :size="13" /><span>{{ statusError }}</span>
                </p>
                <p v-if="liveStatus?.last_error" class="field-error small" role="alert">
                  <Icon name="alert" :size="13" /><span>{{ liveStatus.last_error }}</span>
                </p>
              </div>

              <div v-if="builtInStage.primary" class="tail-node-actions">
                <button
                  v-if="login?.status === 'pending'"
                  class="btn sm"
                  type="button"
                  data-testid="tailscale-open"
                  :disabled="loginBusy"
                  @click="authorize('open')"
                >
                  <Icon name="external" :size="13" />
                  {{ tr('打开浏览器') }}
                </button>
                <button
                  v-else-if="builtInStage.primary.id === 'check-auth'"
                  class="btn sm"
                  type="button"
                  :disabled="loginBusy"
                  @click="authorize('start')"
                >
                  {{ tr('获取登录地址') }}
                </button>
                <button
                  type="button"
                  class="btn primary sm"
                  :disabled="primaryDisabled(builtInStage.primary.id)"
                  data-testid="tailscale-hero-primary"
                  @click="runPrimary(builtInStage.primary.id)"
                >
                  <span v-if="builtInStage.primary.id === 'refresh' && statusBusy" class="spinner xs" aria-hidden="true" />
                  {{ builtInStage.primary.label }}
                </button>
                <button
                  v-if="builtInStage.detail === 'no-profile'"
                  type="button"
                  class="btn ghost sm"
                  data-testid="tailscale-go-profiles"
                  @click="store.go('profiles')"
                >
                  {{ tr('前往配置页') }}
                </button>
              </div>
            </div>

            <div v-if="!selectedEntry" class="srow srow-info tail-extra" data-testid="tailscale-empty-node">
              <button
                v-if="canQuickAdd"
                type="button"
                class="btn ghost sm"
                :disabled="busy || quickAddBusy"
                data-testid="tailscale-add"
                @click="quickAddNode"
              >
                {{ tr('快速添加默认节点') }}
              </button>
              <details class="tail-template-fold" data-testid="tailscale-manual-setup">
                <summary>{{ tr('手动配置与 YAML 模板') }}</summary>
                <ol class="tail-steps">
                  <li>{{ tr('在配置中添加 Tailscale 节点。') }}</li>
                  <li>{{ tr('启用节点并叠加到当前订阅或使用纯自建配置') }}</li>
                  <li>{{ tr('启动内核并完成授权或入网密钥验证') }}</li>
                  <li>{{ tr('按需开启 Tailnet 分流与 MagicDNS。') }}</li>
                </ol>
                <div class="tail-inline-actions">
                  <button
                    type="button"
                    class="btn ghost sm"
                    data-testid="tailscale-copy-template"
                    @click="copyTemplate"
                  >
                    <Icon name="copy" :size="14" />
                    <span>{{ tr('复制节点模板') }}</span>
                  </button>
                </div>
                <pre class="tail-template mono">{{ NODE_TEMPLATE }}</pre>
                <p class="tail-note"><Icon name="lock" :size="13" /> {{ tr('请勿分享填好密钥的配置。') }}</p>
              </details>
            </div>
            <details v-else-if="stageSteps.length" class="tail-extra tail-step-fold" data-testid="tailscale-stage-checklist">
              <summary>{{ tr('接入进度') }}</summary>
              <ol class="tail-stage-steps">
                <li
                  v-for="step in stageSteps"
                  :key="step.id"
                  :class="step.state"
                  :data-step="step.id"
                  :aria-current="step.state === 'current' ? 'step' : undefined"
                >
                  <Icon v-if="step.state === 'done'" name="check" :size="13" />
                  <span>{{ step.label }}</span>
                </li>
              </ol>
            </details>
          </SettingsSection>

          <SettingsSection v-if="showSelf && liveStatus" :aria-label="tr('本机设备状态')" data-testid="tailscale-self-status">
            <div class="tail-self-grid">
              <div v-if="liveStatus.self_node.ips.length" class="tail-kv">
                <span class="tail-kv-label">{{ tr('Tailnet 地址') }}</span>
                <span class="tail-kv-val tail-chips">
                  <button
                    v-for="ip in liveStatus.self_node.ips"
                    :key="ip"
                    type="button"
                    class="tail-address mono"
                    :title="tr('复制 IP')"
                    :aria-label="tr('复制 IP') + ' ' + ip"
                    data-testid="tailscale-self-ip"
                    @click="store.copyText(ip, tr('已复制 Tailnet 地址'))"
                  >
                    <span>{{ ip }}</span>
                    <Icon name="copy" :size="11" />
                  </button>
                </span>
              </div>

              <div v-if="liveStatus.self_node.dns_name" class="tail-kv">
                <span class="tail-kv-label">MagicDNS</span>
                <span class="tail-kv-val tail-chips">
                  <button
                    type="button"
                    class="tail-address mono"
                    data-testid="tailscale-self-dns"
                    :title="tr('复制 MagicDNS 域名')"
                    :aria-label="tr('复制 MagicDNS 域名') + ' ' + cleanDnsName(liveStatus.self_node.dns_name)"
                    @click="store.copyText(cleanDnsName(liveStatus.self_node.dns_name), tr('已复制 MagicDNS 域名'))"
                  >
                    <span>{{ cleanDnsName(liveStatus.self_node.dns_name) }}</span>
                    <Icon name="copy" :size="11" />
                  </button>
                </span>
              </div>

              <div v-if="liveStatus.exit_node.active_peer_name || liveStatus.exit_node.configured" class="tail-kv">
                <span class="tail-kv-label">{{ tr('活动出口节点') }}</span>
                <span class="tail-kv-val">
                  <template v-if="liveStatus.exit_node.active_peer_name">
                    <span class="mono">{{ liveStatus.exit_node.active_peer_name }}</span>
                    <span v-if="liveStatus.exit_node.allow_lan_access" class="tail-pill tone-neutral">
                      {{ tr('允许局域网') }}
                    </span>
                  </template>
                  <span v-else-if="liveStatus.exit_node.configured" class="muted mono">
                    {{ liveStatus.exit_node.configured }}
                  </span>
                </span>
              </div>

              <div v-if="liveStatus.self_node.key_expiry" class="tail-kv">
                <span class="tail-kv-label">{{ tr('密钥到期') }}</span>
                <span class="tail-kv-val mono">{{ liveStatus.self_node.key_expiry }}</span>
              </div>
            </div>
            <div class="srow tail-device-options">
              <details v-if="deviceHostname || deviceAuth || liveStatus.self_node.tailnet || liveStatus.self_node.home_derp_id != null" class="tail-device-fold">
                <summary>{{ tr('设备详情') }}</summary>
                <div class="tail-self-grid">
                  <div v-if="deviceHostname" class="tail-kv">
                    <span class="tail-kv-label">{{ tr('设备主机名') }}</span>
                    <span class="tail-kv-val mono">{{ deviceHostname }}</span>
                  </div>

                  <div v-if="deviceAuth" class="tail-kv">
                    <span class="tail-kv-label">{{ tr('认证方式') }}</span>
                    <span class="tail-kv-val">{{ deviceAuth }}</span>
                  </div>

                  <div v-if="liveStatus.self_node.tailnet" class="tail-kv">
                    <span class="tail-kv-label">Tailnet</span>
                    <span class="tail-kv-val mono">{{ liveStatus.self_node.tailnet }}</span>
                  </div>

                  <div v-if="liveStatus.self_node.home_derp_id != null" class="tail-kv">
                    <span class="tail-kv-label">{{ tr('主 DERP 区域') }}</span>
                    <span class="tail-kv-val">
                      {{ liveStatus.self_node.home_derp_name || liveStatus.self_node.home_derp_code || `#${liveStatus.self_node.home_derp_id}` }}
                      <span v-if="liveStatus.self_node.home_derp_code" class="muted mono small">
                        ({{ liveStatus.self_node.home_derp_code.toUpperCase() }})
                      </span>
                    </span>
                  </div>
                </div>
              </details>
              <div class="tail-inline-actions">
                <button
                  type="button"
                  class="btn ghost sm tail-danger-text"
                  :disabled="logoutBusy || loginBusy || snap.packet_controller_ready === false"
                  data-testid="tailscale-logout-open"
                  @click="logoutError = ''; logoutConfirmOpen = true"
                >
                  {{ tr('退出重置') }}
                </button>
              </div>
            </div>
          </SettingsSection>
        </div>
        <div class="settings-col">
          <SettingsSection
            data-setting="tailscale-routing"
            data-testid="tailscale-routing-section"
          >
            <SettingsRow
              :title="tr('托管 Tailnet 分流与 MagicDNS')"
              :description="routingUnavailable
                ? tr('需要先新建一个 Tailscale 节点。')
                : routingStatusBanner ? undefined : tr('运行时将流量和域名解析交给绑定节点，不改动订阅或自定义规则。')"
              :disabled="routingUnavailable"
              data-testid="tailscale-routing-row"
            >
              <Toggle
                :model-value="routing.enabled"
                :disabled="routingUnavailable"
                :busy="busy"
                :label="tr('启用托管 Tailnet 分流')"
                data-testid="tailscale-routing-toggle"
                @update:model-value="toggleRoutingEnabled"
              />
            </SettingsRow>

            <!-- Runtime injection diagnostic banner -->
            <div
              v-if="routingStatusBanner"
              class="srow srow-info tail-routing-status"
              :class="'tone-' + routingStatusBanner.tone"
              :role="routingStatusBanner.tone === 'good' ? 'status' : 'alert'"
              data-testid="tailscale-routing-status"
            >
              <div class="srow-main">
                <span class="small">{{ routingStatusBanner.text }}</span>
              </div>
              <button
                v-if="routingStatusBanner.action"
                type="button"
                class="btn sm"
                :class="routingStatusBanner.tone === 'warn' ? 'tonal' : 'ghost'"
                :disabled="busy"
                data-testid="tailscale-routing-fix"
                @click="runRoutingFix(routingStatusBanner.action)"
              >
                {{
                  routingStatusBanner.action === 'enable-node'
                    ? tr('启用节点')
                    : routingStatusBanner.action === 'overlay'
                      ? tr('叠加到当前订阅')
                      : routingStatusBanner.action === 'standalone'
                        ? tr('使用纯自建模式')
                        : routingStatusBanner.action === 'dns'
                          ? tr('前往 DNS 设置')
                          : routingStatusBanner.action === 'rule-mode'
                            ? tr('切换为规则模式')
                            : tr('清理重叠共存规则')
                }}
              </button>
            </div>

            <template v-if="routing.enabled">
              <SettingsRow
                v-if="routingBindOptions.length > 1 || (routingBindOptions.length && !routing.node_name)"
                :title="tr('绑定节点')"
                :stacked="compact && routing.node_name.length > 16"
              >
                <SelectField
                  :model-value="routing.node_name"
                  node-names
                  :options="routingBindOptions"
                  :sheet="compact"
                  size="sm"
                  :disabled="busy"
                  :label="tr('绑定节点')"
                  data-testid="tailscale-routing-node"
                  @update:model-value="patchRouting({ node_name: String($event) })"
                />
              </SettingsRow>

              <SettingsRow
                :title="tr('目标流量范围')"
                :description="
                  routing.scope === 'network'
                    ? tr('路由整个 Tailnet 地址段（100.64.0.0/10 与 fd7a:115c:a1e0::/48）')
                    : tr('仅路由下方指定的 IP 或子网，避免与运营商 CGNAT 地址冲突')
                "
                :stacked="compact"
              >
                <Segmented
                  :model-value="routing.scope"
                  :options="routingScopeOptions"
                  size="sm"
                  :disabled="busy"
                  :label="tr('目标流量范围')"
                  data-testid="tailscale-routing-scope"
                  @update:model-value="patchRouting({ scope: $event as TailscaleRoutingScope })"
                />
              </SettingsRow>

              <!-- Approved Peer Subnets Quick-Toggle (R3) -->
              <div v-if="approvedSubnets.length" class="srow srow-info tail-subnets-row" data-testid="tailscale-approved-subnets">
                <div class="srow-main">
                  <span class="srow-title">{{ liveStatus?.phase === 'online' ? tr('已批准的子网') : tr('上次连接时的子网') }}</span>
                  <div class="tail-chips tail-mt-6">
                    <button
                      v-for="cidr in approvedSubnets"
                      :key="cidr"
                      type="button"
                      class="tail-subnet-chip mono"
                      :class="{ active: routing.routes.includes(cidr) }"
                      :aria-pressed="routing.routes.includes(cidr)"
                      :disabled="busy"
                      :data-subnet="cidr"
                      data-testid="tailscale-subnet-chip"
                      @click="toggleSubnetRoute(cidr)"
                    >
                      <Icon :name="routing.routes.includes(cidr) ? 'check' : 'plus'" :size="12" />
                      <span>{{ cidr }}</span>
                    </button>
                  </div>
                </div>
              </div>

              <!-- Custom IP / CIDR Routes -->
              <div class="srow srow-info tail-routes-editor">
                <div class="srow-main">
                  <span class="srow-title">
                    {{ routing.scope === 'custom' ? tr('指定 Tailscale IP / 子网') : tr('附加子网路由（可选）') }}
                  </span>
                  <div v-if="manualRoutes.length" class="tail-chips tail-mt-6" data-testid="tailscale-route-chips">
                    <span v-for="item in manualRoutes" :key="item" class="tail-route-entry mono">
                      <span>{{ item }}</span>
                      <button
                        type="button"
                        class="icon-btn xs"
                        :disabled="busy"
                        :aria-label="tr('移除 {0}', { 0: item })"
                        :data-remove-route="item"
                        @click="removeCustomRoute(item)"
                      >
                        <Icon name="x" :size="11" />
                      </button>
                    </span>
                  </div>
                  <form class="tail-inline-form tail-mt-8" @submit.prevent="addCustomRoutes">
                    <input
                      v-model="routeInput"
                      class="input sm mono"
                      spellcheck="false"
                      autocomplete="off"
                      :disabled="busy"
                      placeholder="10.10.0.0/24"
                      :aria-label="tr('添加 Tailnet IP 或子网')"
                      :aria-invalid="routeError ? 'true' : undefined"
                      :aria-describedby="routeError ? 'tailscale-route-error' : undefined"
                      data-testid="tailscale-route-input"
                      @input="routeError = ''"
                    />
                    <button
                      type="submit"
                      class="btn sm"
                      :disabled="busy || !routeInput.trim()"
                      data-testid="tailscale-route-add"
                    >
                      {{ tr('添加') }}
                    </button>
                  </form>
                  <p v-if="routeError" id="tailscale-route-error" class="field-error small tail-mt-6" role="alert" data-testid="tailscale-route-error">
                    <Icon name="alert" :size="13" /><span>{{ routeError }}</span>
                  </p>
                </div>
              </div>

              <SettingsRow
                :title="tr('托管 MagicDNS 解析')"
                :description="tr('通过绑定节点解析并访问 ts.net 和下方域名。')"
              >
                <Toggle
                  :model-value="routing.magic_dns"
                  :busy="busy"
                  :label="tr('托管 MagicDNS 解析')"
                  data-testid="tailscale-routing-magicdns"
                  @update:model-value="patchRouting({ magic_dns: $event })"
                />
              </SettingsRow>

              <SettingsRow
                v-if="routing.magic_dns"
                nested
                :title="tr('Tailnet 域名后缀（可选）')"
                stacked
              >
                <div class="tail-domain-control">
                  <div class="inline-field full-width">
                    <input
                      v-model="domainDraft"
                      class="input sm mono srow-input full"
                      spellcheck="false"
                      autocomplete="off"
                      :disabled="busy"
                      :placeholder="detectedTailnetDomain || 'tail12345.ts.net'"
                      :aria-label="tr('Tailnet 自定义后缀域名')"
                      :aria-invalid="domainError ? 'true' : undefined"
                      :aria-describedby="domainError ? 'tailscale-domain-error' : undefined"
                      data-testid="tailscale-routing-domain"
                      @focus="domainFocused = true"
                      @input="domainError = ''"
                      @blur="commitTailnetDomain"
                      @keydown.enter.prevent="commitTailnetDomain"
                    />
                    <button
                      v-if="domainError"
                      type="button"
                      class="btn sm"
                      :disabled="busy"
                      data-testid="tailscale-domain-retry"
                      @mousedown.prevent
                      @click="commitTailnetDomain"
                    >
                      {{ tr('重试') }}
                    </button>
                  </div>
                  <button
                    v-if="detectedTailnetDomain && detectedTailnetDomain !== routing.tailnet_domain"
                    type="button"
                    class="tail-detected-domain small"
                    :disabled="busy"
                    data-testid="tailscale-fill-domain"
                    @mousedown.prevent
                    @click="domainDraft = detectedTailnetDomain; commitTailnetDomain()"
                  >
                    {{ tr('填入 {0}', { 0: detectedTailnetDomain }) }}
                  </button>
                  <p
                    v-if="domainError"
                    id="tailscale-domain-error"
                    class="field-error small tail-mt-6"
                    role="alert"
                    data-testid="tailscale-domain-error"
                  >
                    <Icon name="alert" :size="13" /><span>{{ domainError }}</span>
                  </p>
                </div>
              </SettingsRow>

              <!-- Reversible rules & DNS policy preview -->
              <div class="srow srow-info tail-preview-block" data-testid="tailscale-routing-preview">
                <details v-if="routingPreview.rules.length || routingPreview.dns.length" class="tail-preview-inner">
                  <summary>{{ routingPreview.live ? tr('已注入的规则与 DNS 策略') : tr('规则与 DNS 策略预览') }}</summary>
                  <div v-if="routingPreview.rules.length" class="tail-preview-group">
                    <span class="tail-preview-label">rules</span>
                    <code v-for="line in routingPreview.rules" :key="line" class="mono tail-preview-line">{{ line }}</code>
                  </div>
                  <div v-if="routingPreview.dns.length" class="tail-preview-group">
                    <span class="tail-preview-label">dns.nameserver-policy</span>
                    <code v-for="line in routingPreview.dns" :key="line" class="mono tail-preview-line">{{ line }}</code>
                  </div>
                </details>
                <p v-else class="field-error small" role="alert">
                  {{ tr('请至少添加一条 IP / 子网路由或开启 MagicDNS。') }}
                </p>
              </div>
            </template>
          </SettingsSection>

          <!-- 4D. Rust Peer Topology & In-Place Connectivity Verification (R4) -->
          <SettingsSection
            v-if="isRustEngine"
            :title="liveStatus?.peers.length ? tr('{0}/{1} 台设备在线', { 0: onlinePeers, 1: liveStatus.peers.length }) : tr('Tailnet 设备')"
            data-setting="tailscale-peers"
            data-testid="tailscale-peers-section"
          >
            <template v-if="canPing" #action>
              <button
                type="button"
                class="btn ghost sm tail-ping-toggle"
                data-testid="tailscale-manual-ping"
                :aria-expanded="manualPing"
                :disabled="pingBusy && !visiblePingPeer"
                @click="toggleManualPing"
              >
                {{ manualPing ? tr('收起') : tr('手动测通') }}
              </button>
            </template>
            <div
              v-if="canPing && (manualPing || (!visiblePingPeer && (pingError || pingResult)))"
              class="srow srow-info tail-ping-wrap"
              data-testid="tailscale-ping-box"
            >
              <div class="srow-main">
                <form v-if="manualPing" class="tail-inline-form" @submit.prevent="runPing()">
                  <input
                    ref="pingInput"
                    v-model="pingTarget"
                    class="input sm"
                    spellcheck="false"
                    autocomplete="off"
                    :disabled="!snap.kernel_running || !runtimeNodeName || pingBusy"
                    :placeholder="tr('IP、设备名或域名')"
                    :aria-label="tr('连通验证目标')"
                    data-testid="tailscale-ping-input"
                  />
                  <button
                    type="submit"
                    class="btn tonal sm"
                    :disabled="!snap.kernel_running || !runtimeNodeName || pingBusy || !pingTarget.trim()"
                    data-testid="tailscale-ping-submit"
                  >
                    <span v-if="pingBusy && !visiblePingPeer" class="spinner xs" aria-hidden="true" />
                    <span>{{ pingBusy && !visiblePingPeer ? tr('验证中…') : tr('连通验证') }}</span>
                  </button>
                </form>
                <TailscalePingFeedback v-if="!visiblePingPeer" :result="pingResult" :error="pingError" />
              </div>
            </div>

            <!-- Peer list toolbar & rows -->
            <template v-if="liveStatus && liveStatus.peers.length">
              <div class="srow srow-info tail-peer-toolbar">
                <label class="search tail-peer-search">
                  <Icon name="search" :size="14" />
                  <input
                    v-model="peerQuery"
                    type="search"
                    :placeholder="tr('搜索设备、地址或子网')"
                    :aria-label="tr('搜索 Peer 设备')"
                    data-testid="tailscale-peer-search"
                  />
                  <button
                    v-if="peerQuery"
                    type="button"
                    class="icon-btn xs"
                    :aria-label="tr('清空搜索')"
                    @click.prevent="peerQuery = ''"
                  >
                    <Icon name="x" :size="12" />
                  </button>
                </label>
                <div class="tail-peer-chips" role="group" :aria-label="tr('筛选 Peer')" data-testid="tailscale-peer-filter">
                  <button
                    v-for="opt in peerFilterOptions"
                    :key="opt.id"
                    type="button"
                    class="chip-btn"
                    :class="{ active: peerFilter === opt.id }"
                    :aria-pressed="peerFilter === opt.id"
                    :data-value="opt.id"
                    @click="peerFilter = opt.id"
                  >{{ opt.label }}</button>
                </div>
              </div>

              <div v-if="!filteredPeers.length" class="srow srow-info">
                <span class="muted small">{{ tr('当前筛选条件下没有匹配的设备。') }}</span>
              </div>

              <TailscalePeerRow
                v-for="peer in filteredPeers"
                :key="peer.name"
                :peer="peer"
                :query="peerQuery"
                :routes="routing.routes"
                :routing-enabled="routing.enabled"
                :editable="Boolean(selectedEntry?.customNode)"
                :busy="busy"
                :changing-exit="Boolean(exitNodeBusy)"
                :ping-busy="pingBusy"
                :pinging="pingBusy && visiblePingPeer === peer.name"
                @ping="runPing(peer)"
                @toggle-exit="togglePeerExitNode(peer)"
                @toggle-route="toggleSubnetRoute"
              >
                <template v-if="visiblePingPeer === peer.name && pingResult?.ok && peer.online" #path>
                  <TailscalePingFeedback :result="pingResult" :address="peer.ips[0]" error="" />
                </template>
                <TailscalePingFeedback v-if="visiblePingPeer === peer.name && pingError" :result="null" :error="pingError" />
              </TailscalePeerRow>
            </template>

            <div v-else class="srow srow-info">
              <span class="muted small">
                {{ liveStatus?.phase === 'online' ? tr('当前 Tailnet 中暂无其他设备。') : tr('连接 Tailnet 后可查看设备和传输路径。') }}
              </span>
            </div>
          </SettingsSection>
        </div>
      </div>
    </template>

    <!-- ═══════════════════ Official Client Coexistence Mode ═══════════════════ -->
    <template v-else>
      <SettingsSection
        :aria-label="server ? tr('软路由官方客户端共存') : tr('官方客户端共存')"
        data-setting="tailscale-coexistence"
        data-testid="tailscale-coexistence-section"
      >
        <div v-if="!coexistenceEditable" class="srow srow-info tail-platform-guide" data-testid="tailscale-platform-guide">
          <div class="srow-main">
            <span class="srow-title">{{ tr('当前平台受系统单 VPN 隧道限制') }}</span>
            <p class="srow-desc tail-guide-text">
              {{
                mobile
                  ? tr('手机同时只能使用一个 VPN。先断开 Billow，再打开 Tailscale 并登录。返回 Billow 前先断开 Tailscale。')
                  : tr('此版本使用 macOS 系统 VPN。若两个隧道冲突，请断开 Billow 后再连接 Tailscale，或使用桌面 TUN 版本。')
              }}
            </p>
            <div class="tail-inline-actions tail-mt-8">
              <button type="button" class="btn primary sm" @click="mode = 'outbound'">
                {{ tr('改用内置节点模式') }}
              </button>
              <button type="button" class="btn ghost sm" @click="openCoexistenceDocs">
                {{ tr('查看官方共存说明') }}
              </button>
            </div>
          </div>
        </div>

        <template v-else>
          <SettingsRow
            :title="tr('选择绕过 Billow 的范围')"
            :description="server
              ? tr('规则作用于服务器。请先在运行 Billow 的主机上确认能访问目标设备。')
              : tr('先登录官方客户端，确认目标在线。所选流量由官方客户端接管。')"
            :stacked="compact"
          >
            <Segmented
              v-model="bypassScope"
              :options="bypassOptions"
              size="sm"
              :disabled="busy"
              :label="tr('绕过范围')"
              data-testid="tailscale-bypass-scope"
            />
          </SettingsRow>

          <div v-if="!bypassIsNetwork" class="srow srow-info">
            <div class="srow-main">
              <input
                v-model="bypassPeer"
                class="input mono srow-input full"
                data-testid="tailscale-peer"
                autocomplete="off"
                spellcheck="false"
                :aria-label="tr('目标设备的 Tailscale IPv4')"
                :aria-invalid="Boolean(bypassAddress && !bypassValid)"
                :disabled="busy"
                :placeholder="tr('目标设备 IPv4，例如 100.80.12.34')"
              />
              <p v-if="bypassAddress && !bypassValid" class="field-error small tail-mt-6" role="alert">
                {{ tr('请输入 100.64.0.0 至 100.127.255.255 之间的单个 IPv4 地址。') }}
              </p>
            </div>
          </div>

          <div class="srow srow-info">
            <div class="tail-preview-inner" aria-live="polite" data-testid="tailscale-bypass-preview">
              <div class="tail-preview-row">
                <b>TUN</b>
                <span class="mono">
                  {{
                    bypassIsNetwork
                      ? '100.64.0.0/10 · fd7a:115c:a1e0::/48'
                      : bypassValid
                        ? `${bypassAddress}/32`
                        : tr('仅此 IP')
                  }}
                </span>
              </div>
              <div v-if="!server" class="tail-preview-row">
                <b>{{ tr('系统代理') }}</b>
                <span v-if="proxy.mode === 'pac'">{{ tr('PAC 脚本需手动配置') }}</span>
                <span v-else-if="bypassIsNetwork">
                  {{ isWindows ? '100.64.* – 100.127.* · *.ts.net' : tr('同上，另含 *.ts.net') }}
                </span>
                <span v-else>{{ bypassValid ? bypassAddress : tr('仅此 IP') }}</span>
              </div>
            </div>
          </div>

          <div class="srow srow-info tail-coexist-notes">
            <div class="srow-main tail-notes-stack">
              <p v-if="bypassIsNetwork" class="muted small">
                {{ tr('该范围也包含运营商共享地址。若有冲突，请改用单台设备。') }}
              </p>
              <p v-if="snap.settings.kill_switch" class="banner warn small">
                {{ tr('排除的流量可能绕过 Kill Switch 保护。') }}
              </p>
              <p v-if="!snap.settings.tun.auto_route" class="muted small">
                {{ tr('自动路由已关闭，请同步检查主机路由表。') }}
              </p>
              <p v-if="savedBypass" class="tail-ok-text small" role="status">
                {{ tr('已保存：{0}。移除后保留原有绕过列表和路由。', { 0: savedBypass === 'network' ? tr('整个 Tailnet 网段') : savedBypass }) }}
              </p>
              <p v-if="!snap.tun && (server || !snap.system_proxy || proxy.mode === 'pac')" class="muted small">
                {{ tr('规则将在启用相应接管方式后生效。') }}
              </p>
              <p v-if="bypassError" class="field-error small" role="alert">{{ bypassError }}</p>
            </div>
          </div>

          <div class="srow tail-coexist-actions">
            <div class="tail-inline-actions">
              <button
                v-if="!savedBypass || bypassDraft !== savedBypass"
                class="btn primary sm"
                type="button"
                data-testid="tailscale-apply"
                :disabled="busy || !bypassDraft"
                @click="applyCoexistence(bypassDraft)"
              >
                {{ tr('应用规则') }}
              </button>
              <button
                v-if="savedBypass"
                class="btn ghost sm"
                type="button"
                data-testid="tailscale-remove"
                :disabled="busy"
                @click="applyCoexistence('')"
              >
                {{ tr('移除共存规则') }}
              </button>
              <button
                v-if="!bypassIsNetwork && bypassValid"
                class="btn ghost sm mono"
                type="button"
                @click="copyPingCommand"
              >
                <Icon name="copy" :size="13" />
                <span>tailscale ping {{ bypassAddress }}</span>
              </button>
              <button class="btn ghost sm" type="button" @click="openCoexistenceDocs">
                {{ tr('查看官方共存说明') }}
              </button>
            </div>
          </div>
        </template>
      </SettingsSection>
    </template>

    <!-- 5. In-Place Zero-YAML Custom Node Editor -->
    <CustomNodeEditModal
      :open="editorOpen"
      :node="editingNode"
      :compact="compact"
      initial-protocol="tailscale"
      :exit-node-peers="availableExitPeers"
      @close="editorOpen = false"
      @saved="onNodeSaved"
    />

    <!-- 6. Logout & Reset Device Identity Secondary Confirmation Modal -->
    <Modal
      :open="logoutConfirmOpen"
      :title="tr('退出并重置设备身份')"
      :subtitle="runtimeNodeName"
      :before-close="() => !logoutBusy"
      @close="logoutConfirmOpen = false"
    >
      <div class="tail-logout-body" data-testid="tailscale-logout-modal">
        <p>
          {{ tr('将断开此节点并删除本地设备密钥。再次连接需要重新授权。') }}
        </p>
        <p class="muted small">
          {{ tr('控制服务器会保留设备记录。其他节点和订阅不受影响。') }}
        </p>
        <p v-if="logoutError" class="field-error small" role="alert">{{ logoutError }}</p>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" :disabled="logoutBusy" @click="logoutConfirmOpen = false">
          {{ tr('取消') }}
        </button>
        <button
          type="button"
          class="btn danger"
          :disabled="logoutBusy"
          data-testid="tailscale-logout-confirm"
          @click="confirmLogout"
        >
          {{ logoutBusy ? tr('正在重置…') : tr('确认退出并重置') }}
        </button>
      </template>
    </Modal>
  </div>
</template>

<style scoped>
.tail-peer-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
</style>

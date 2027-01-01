<script setup lang="ts">import { t, tr } from './lib/i18n'

import { computed, defineAsyncComponent, nextTick, onBeforeUnmount, onMounted, provide, ref, watch } from 'vue'
import AddProfileDialog from './components/AddProfileDialog.vue'
import CommandPalette from './components/CommandPalette.vue'
import ConfigViewer from './components/ConfigViewer.vue'
import HotkeySection from './components/HotkeySection.vue'
import BrandMark from './components/BrandMark.vue'
import DnsImpactNotice from './components/DnsImpactNotice.vue'
import Icon from './components/Icon.vue'
import Modal from './components/Modal.vue'
import Segmented from './components/Segmented.vue'
import TitleBar from './components/TitleBar.vue'
import Toggle from './components/Toggle.vue'
import WebLoginGate from './components/WebLoginGate.vue'
import {
  createBackend,
  createWebBackend,
  hasUrlDemoOverride,
  inTauri,
  logoutWebServer,
  probeWebServer,
  type Backend,
} from './lib/backend'
import type { Mode, WebServerStatus } from './lib/types'
import { WEB_SESSION } from './lib/webSession'
import { getPlatformSurfaceBg, paletteFaviconDataUrl } from './lib/palettes'
import { formatSpeed } from './lib/format'
import { pickPrimaryGroup, resolveTakeoverBadge } from './lib/homeTelemetry'
import { inReturnTarget, isPage, PAGES, placeKey, resolveTarget, samePlace, SHORTCUT_PAGES, type NavTarget, type PageId, type Place } from './lib/navigation'
import { createStore, setNativeSystemDark, STORE, type SettingsTab, type Toast } from './lib/store'
import { closeTopLayer as dismissTopLayer, layerDepth, onLayerChange, registerLayer } from './lib/ui/focus'
import { groupChoice } from './lib/ui/groupChoice'
import { haptic } from './lib/ui/haptics'
import { useHotkeys } from './lib/ui/hotkeys'
import { installInsets, onNativeSystemDark, readNativeSystemDark, syncSystemBars } from './lib/ui/insets'
import { detectPlatform } from './lib/ui/platform'
import { detectChrome, isWindowDecorated, type WindowChrome } from './lib/ui/windowChrome'
import { getShortcut, pageShortcutCombo, SHORTCUTS, shortcutBindings, shortcutKeyLabel } from './lib/ui/shortcuts'
import ActivityView from './views/ActivityView.vue'
import AppsView from './views/AppsView.vue'
import DiagnosticsView from './views/DiagnosticsView.vue'
import HomeView from './views/HomeView.vue'
import ProfilesView from './views/ProfilesView.vue'
import ProxiesView from './views/ProxiesView.vue'
import RulesView from './views/RulesView.vue'
import SettingsView from './views/SettingsView.vue'

const props = defineProps<{ backend?: Backend; width?: number; chrome?: WindowChrome }>()
/** Custom title bar on Windows (undecorated) and macOS (overlay traffic lights). */
const chrome = ref<WindowChrome>(props.chrome !== undefined ? props.chrome : detectChrome())

const store = createStore(props.backend ?? createBackend())
provide(STORE, store)

// ── Standalone billow-server Web Panel detection & session gate ──
const needsWebProbe = !props.backend && !inTauri() && !hasUrlDemoOverride()
const webProbing = ref(needsWebProbe)
const webUnavailable = ref(false)
const webServerStatus = ref<WebServerStatus | null>(null)
const isWebServerMode = computed(() => webServerStatus.value !== null)
const webAuthRequired = computed(() => Boolean(webServerStatus.value?.auth_required))
const webAuthenticated = ref(false)
const webAuthReason = ref<string | null>(null)
const webLoggingOut = ref(false)
const showLoginGate = computed(() => isWebServerMode.value && webAuthRequired.value && !webAuthenticated.value)
const canWebLogout = computed(() => isWebServerMode.value && webAuthRequired.value && webAuthenticated.value)

function handleWebUnauthorized() {
  if (unmounted || !isWebServerMode.value) return
  if (webAuthRequired.value && !webAuthenticated.value) return
  releaseTray?.()
  releaseTray = null
  paletteOpen.value = false
  helpOpen.value = false
  store.stop()
  store.loaded.value = false
  if (webServerStatus.value) {
    webServerStatus.value = { ...webServerStatus.value, auth_required: true, authenticated: false }
  }
  webAuthReason.value = tr('登录状态已失效，请重新登录')
  webAuthenticated.value = false
}

async function handleWebLogout() {
  if (webLoggingOut.value) return
  webLoggingOut.value = true
  try {
    await logoutWebServer()
  } catch {
    store.toast(tr('退出登录失败，请检查网络后重试'), 'error')
    return
  } finally {
    webLoggingOut.value = false
  }
  if (unmounted) return
  releaseTray?.()
  releaseTray = null
  paletteOpen.value = false
  helpOpen.value = false
  store.stop()
  store.loaded.value = false
  if (webServerStatus.value) {
    webServerStatus.value = { ...webServerStatus.value, auth_required: true, authenticated: false }
  }
  webAuthReason.value = null
  webAuthenticated.value = false
}

provide(WEB_SESSION, {
  isServerMode: isWebServerMode,
  canLogout: canWebLogout,
  loggingOut: webLoggingOut,
  logout: handleWebLogout,
})

// Diagnostics dialogs are their own chunks and load the first time they open (R9).
const DnsQueryDialog = defineAsyncComponent(() => import('./components/DnsQueryDialog.vue'))
const NetworkCheckDialog = defineAsyncComponent(() => import('./components/NetworkCheckDialog.vue'))
const BandwidthTestDialog = defineAsyncComponent(() => import('./components/BandwidthTestDialog.vue'))
const ExitIpSheet = defineAsyncComponent(() => import('./components/ExitIpSheet.vue'))
const McpConfirmModal = defineAsyncComponent(() => import('./components/McpConfirmModal.vue'))
/** The DNS dialog stays mounted after its first open so it can animate closed and keep its state. */
const dnsQueryMounted = ref(false)
watch(
  () => store.dnsQueryOpen.value,
  (open) => {
    if (open) dnsQueryMounted.value = true
  },
  { immediate: true },
)

const width = ref(props.width ?? (typeof window !== 'undefined' ? window.innerWidth : 1024))
const height = ref(typeof window !== 'undefined' ? window.innerHeight : 768)
// Runtime UI platform resolves synchronously on frame 1 (native bridge/user-agent,
// URL preview flags), then follows the authoritative backend flags. Shell layout
// must use it instead of waiting for the async snapshot platform.
const uiPlatform = computed(() =>
  detectPlatform({
    isIos: store.isIos.value,
    isAndroid: store.isAndroid.value,
    isMac: store.isMac.value,
    isWindows: store.isWindows.value,
    isLinux: store.isLinux.value,
  }),
)
const mobileUiPlatform = computed(() => uiPlatform.value === 'android' || uiPlatform.value === 'ios')
const isAndroid = computed(() => uiPlatform.value === 'android')
const isIosUi = computed(() => uiPlatform.value === 'ios')
// Phones stay in the compact shell even when rotated to landscape (short side < 540px),
// while landscape tablets (width >= 760 and short side >= 540) use the wide sidebar shell (R3).
const compact = computed(() =>
  width.value < 760 || (mobileUiPlatform.value && Math.min(width.value, height.value) < 540),
)
// These surfaces already announce the connection state.
store.setConnectStatusVisible(() =>
  !compact.value || store.page.value === 'home' || (store.page.value === 'settings' && store.settingsTab.value === 'kernel'),
)
const SIDEBAR_STORAGE_KEY = 'billow.sidebarCollapsed'
function readSidebarCollapsed(): boolean {
  try {
    return typeof localStorage !== 'undefined' && localStorage.getItem(SIDEBAR_STORAGE_KEY) === '1'
  } catch {
    return false
  }
}
const sidebarCollapsed = ref(readSidebarCollapsed())
function toggleSidebar() {
  sidebarCollapsed.value = !sidebarCollapsed.value
  try {
    localStorage?.setItem(SIDEBAR_STORAGE_KEY, sidebarCollapsed.value ? '1' : '0')
  } catch {
    /* ignore storage quota errors */
  }
}
const snap = computed(() => store.snapshot.value)
const sideLanOn = computed(() => snap.value.settings.allow_lan ?? snap.value.config_values.allow_lan ?? false)
const sideTakeover = computed(() =>
  resolveTakeoverBadge({
    connected: snap.value.connected,
    kernelRunning: snap.value.kernel_running,
    serverMode: isWebServerMode.value,
    lanOn: sideLanOn.value,
    isIos: store.isIos.value,
    isAndroid: store.isAndroid.value,
    packetTunnel: snap.value.packet_tunnel,
    vpn: snap.value.vpn,
    systemProxy: snap.value.system_proxy,
    tun: snap.value.tun,
    mode: snap.value.mode,
  }),
)
const sideBareKernel = computed(() => snap.value.kernel_running && !sideTakeover.value.takenOver)
const sideStatusWord = computed(() => {
  if (store.restarting.value) return tr('重启中')
  if (store.connecting.value) return snap.value.connected ? tr('断开中…') : tr('连接中…')
  if (sideBareKernel.value) return tr('仅内核运行')
  return snap.value.connected ? tr('已连接') : tr('未连接')
})
const activeProfileName = computed(
  () => store.current.value?.name ?? (snap.value.custom_profile_active ? t('customNodes.standaloneActive') : null),
)
const sidePrimaryGroup = computed(() =>
  pickPrimaryGroup(store.nodeCatalog.value, snap.value.mode, store.homePinnedGroups.value),
)
const sideExitNode = computed(() => {
  if (snap.value.mode === 'direct') return tr('直连出站')
  const group = sidePrimaryGroup.value
  if (!group) return null
  const choice = groupChoice(group, {
    index: store.nodeIndex.value,
    results: store.testResults.value,
    times: store.testTimes.value,
    connected: snap.value.connected,
  })
  return choice.exit || choice.name || group.now || group.name
})
const sideSecondaryLine = computed(
  () => sideExitNode.value ?? activeProfileName.value ?? tr('还没有配置'),
)
const sideShowRates = computed(() => !sidebarCollapsed.value && snap.value.connected)
const sideDownText = computed(() => formatSpeed(snap.value.download))
const sideUpText = computed(() => formatSpeed(snap.value.upload))
const sideShowTakeoverControls = computed(
  () => !store.isAndroid.value && !store.isIos.value && !snap.value.packet_tunnel,
)
const sideModeOptions = computed<{ id: Mode; label: string }[]>(() => [
  { id: 'rule', label: tr('规则') },
  { id: 'global', label: tr('全局') },
  { id: 'direct', label: tr('直连') },
])
/** Full status digest for tooltips and screen readers. */
const sideStatusDigest = computed(() => {
  const parts = [sideStatusWord.value, sideSecondaryLine.value]
  if (snap.value.connected || snap.value.kernel_running) parts.push(sideTakeover.value.modeAndTakeover)
  return parts.join(' · ')
})
/** The collapsed rail hides the speeds too, so its tooltip adds them. */
const sideStatusTitle = computed(() =>
  sidebarCollapsed.value && snap.value.connected
    ? `${sideStatusDigest.value} · ↓ ${sideDownText.value} ↑ ${sideUpText.value}`
    : sideStatusDigest.value,
)

// ── Sidebar quick-control popover (R10) ──
const sideStatusEl = ref<HTMLElement | null>(null)
const sideQuickEl = ref<HTMLElement | null>(null)
const sideQuickOpen = ref(false)
const sideQuickStyle = ref<Record<string, string>>({})
let sideQuickPinned = false
let sideQuickTriggerEl: HTMLElement | null = null
let sideQuickHoverTimer: ReturnType<typeof setTimeout> | null = null
let releaseSideQuickLayer: (() => void) | null = null

function clearSideQuickHoverTimer() {
  if (sideQuickHoverTimer !== null) {
    clearTimeout(sideQuickHoverTimer)
    sideQuickHoverTimer = null
  }
}

function updateSideQuickPosition() {
  const rect = sideStatusEl.value?.getBoundingClientRect()
  if (!rect || (rect.width === 0 && rect.height === 0)) {
    sideQuickStyle.value = {
      left: sidebarCollapsed.value ? '76px' : '222px',
      bottom: '16px',
    }
    return
  }
  const popoverWidth = 248
  const left = Math.min(rect.right + 10, Math.max(8, window.innerWidth - popoverWidth - 8))
  const bottom = Math.max(12, Math.min(window.innerHeight - 160, window.innerHeight - rect.bottom))
  sideQuickStyle.value = {
    left: `${Math.round(left)}px`,
    bottom: `${Math.round(bottom)}px`,
  }
}

function onSideQuickPointerDown(event: PointerEvent) {
  if (!sideQuickOpen.value) return
  const target = event.target
  if (target instanceof Node) {
    if (sideQuickEl.value?.contains(target) || sideStatusEl.value?.contains(target)) return
  }
  closeSideQuick()
}

function onSideQuickKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && sideQuickOpen.value) {
    event.preventDefault()
    event.stopPropagation()
    closeSideQuick(true)
  }
}

function openSideQuick(options: { trigger?: HTMLElement | null; pinned?: boolean } = {}) {
  clearSideQuickHoverTimer()
  if (options.trigger) sideQuickTriggerEl = options.trigger
  if (options.pinned) sideQuickPinned = true
  if (!sideQuickOpen.value) {
    sideQuickOpen.value = true
    releaseSideQuickLayer?.()
    releaseSideQuickLayer = registerLayer(() => closeSideQuick(true))
    document.addEventListener('pointerdown', onSideQuickPointerDown, true)
    document.addEventListener('keydown', onSideQuickKeydown, true)
  }
  updateSideQuickPosition()
  void nextTick(updateSideQuickPosition)
}

function closeSideQuick(restoreFocus = false) {
  clearSideQuickHoverTimer()
  sideQuickPinned = false
  if (!sideQuickOpen.value) return
  sideQuickOpen.value = false
  releaseSideQuickLayer?.()
  releaseSideQuickLayer = null
  document.removeEventListener('pointerdown', onSideQuickPointerDown, true)
  document.removeEventListener('keydown', onSideQuickKeydown, true)
  if (restoreFocus && sideQuickTriggerEl?.isConnected) {
    sideQuickTriggerEl.focus({ preventScroll: true })
  }
  sideQuickTriggerEl = null
}

function toggleSideQuick(trigger: HTMLElement | null) {
  if (sideQuickOpen.value && sideQuickPinned) {
    closeSideQuick()
    return
  }
  openSideQuick({ trigger, pinned: true })
}

function onSideStatusMouseEnter() {
  if (!sidebarCollapsed.value) return
  clearSideQuickHoverTimer()
  if (!sideQuickOpen.value) openSideQuick({ pinned: false })
}

function scheduleSideQuickHoverClose() {
  if (!sidebarCollapsed.value || sideQuickPinned || !sideQuickOpen.value) return
  clearSideQuickHoverTimer()
  sideQuickHoverTimer = setTimeout(() => {
    sideQuickHoverTimer = null
    if (!sideQuickPinned) closeSideQuick()
  }, 180)
}

watch(
  [() => store.page.value, compact, sidebarCollapsed],
  ([page, isCompact]) => {
    if (page === 'home' || isCompact) closeSideQuick()
    else if (sideQuickOpen.value) void nextTick(updateSideQuickPosition)
  },
)

const views = {
  home: HomeView,
  proxies: ProxiesView,
  profiles: ProfilesView,
  rules: RulesView,
  activity: ActivityView,
  diagnostics: DiagnosticsView,
  settings: SettingsView,
  apps: AppsView,
} as const
const view = computed(() => views[store.page.value])
const mobilePages = PAGES.filter((page) => page.mobile)
/** The five main pages, then diagnostics and settings at the bottom. */
const mainPages = PAGES.filter((page) => page.group === 'main')
const footPages = PAGES.filter((page) => page.group === 'foot')
const settingsPage = PAGES.find((page) => page.id === 'settings')!
const settingsKey = shortcutKeyLabel(getShortcut('settings').combo)
const settingsUpdate = computed(() => {
  if (store.page.value === 'settings' || !store.appUpdate.needsAction.value) return ''
  return store.appUpdate.status.value === 'ready' ? tr('重启') : tr('更新')
})
const settingsNavLabel = computed(() =>
  sidebarCollapsed.value && settingsUpdate.value ? [settingsPage.label, settingsUpdate.value].join(' · ') : settingsPage.label,
)

function pageKeyLabel(id: PageId): string | null {
  if (id === 'settings') return settingsKey
  const combo = pageShortcutCombo(SHORTCUT_PAGES.indexOf(id))
  return combo ? shortcutKeyLabel(combo) : null
}

/** Nav tooltip: the page name with its keycap. */
function navTitle(item: { id: PageId; label: string }): string {
  const key = pageKeyLabel(item.id)
  const label = item.id === 'settings' ? settingsNavLabel.value : item.label
  return `${label}${key ? ` (${key})` : ''}`
}
/** Phones reach these from Settings (Activity from Home as well), so Settings is the current tab there. */
const TOOL_PAGES: readonly PageId[] = PAGES.filter((page) => !page.mobile).map((page) => page.id)

function isTabCurrent(id: PageId): boolean {
  return store.page.value === id || (id === 'settings' && TOOL_PAGES.includes(store.page.value))
}

const hasConnectionReturn = computed(
  () => Boolean(store.connectionReturn.value && inReturnTarget(store.connectionReturn.value.targetPage, store.place.value)),
)
const hasRuleReturn = computed(
  () => Boolean(store.ruleReturn.value && inReturnTarget(store.ruleReturn.value.targetPage, store.place.value)),
)
/** Phones reach tool pages from Settings, so they get a visible way back besides the system gesture. */
const showBack = computed(
  () => compact.value && (TOOL_PAGES.includes(store.page.value) || hasConnectionReturn.value || hasRuleReturn.value),
)
provide('mobileBackBar', showBack)
const mobileBackActions = ref<HTMLElement | null>(null)
provide('mobileBackActions', mobileBackActions)
/** Desktop shows a contextual return bar only when drilling from connection detail or rules into another page (R4, R5). */
const showDesktopConnectionReturn = computed(() => !compact.value && hasConnectionReturn.value)
const showDesktopRuleReturn = computed(() => !compact.value && !hasConnectionReturn.value && hasRuleReturn.value)
/** The step a back press returns to; mirrors the top of the non-reactive page stack. */
const backStep = ref<BackStep | null>(null)
const backTo = computed(() => backStep.value?.page ?? null)
const backLabel = computed(() => {
  if (hasConnectionReturn.value) return tr('返回连接')
  if (hasRuleReturn.value) return tr('返回规则')
  return PAGES.find((page) => page.id === backTo.value)?.label ?? tr('设置')
})
const backTitle = computed(() => PAGES.find((page) => page.id === store.page.value)?.label ?? '')
/**
 * Phone main pages (and the settings root) open with a large title; once it
 * scrolls away a compact title bar takes over, like a UINavigationBar.
 * Secondary pages keep their own back bar instead.
 */
const largeTitlePage = computed(() => {
  if (!compact.value || showBack.value) return false
  const page = store.page.value
  // The sticky proxy search owns this space. A second title would cover the field.
  if (page === 'proxies') return false
  if (page === 'settings') return store.settingsTab.value === 'home'
  return mobilePages.some((item) => item.id === page)
})
const largeTitleLabel = computed(() => PAGES.find((page) => page.id === store.page.value)?.label ?? '')
const titleCollapsed = computed(() => largeTitlePage.value && pastLargeTitle.value)

/** The connection list and the rule list bring back their own state, wherever they are in the stack. */
function returnStep(): BackStep | null {
  if (hasConnectionReturn.value) return resolveTarget('connections')
  if (hasRuleReturn.value) return resolveTarget('rules')
  return backStep.value
}

function goBack() {
  const previous = returnStep()
  if (store.isIos.value) {
    const target = previous ?? (showBack.value ? { page: 'settings' as const, tab: 'home' as const } : null)
    if (target === null) return
    const index = pageStack.map((step) => sameStep(step, target)).lastIndexOf(true)
    const step = index >= 0 ? pageStack[index] : undefined
    restoreStep(step ?? target, () => {
      pageStack.splice(index < 0 ? 0 : index)
    })
    return
  }
  if (historyReady && previous && guardActive && layerDepth() === 0) {
    window.history.back()
    return
  }
  const top = pageStack.at(-1)
  const matchTop = Boolean(previous && top && sameStep(top, previous))
  restoreStep(matchTop ? top! : (previous ?? { page: 'settings', tab: 'home' }), matchTop ? () => { pageStack.pop() } : undefined)
}
provide('connectionBack', goBack)
provide('ruleBack', goBack)

// ── System bars & theme-color meta follow the effective theme, palette & platform ──
// Android reports the OS night mode natively: its WebView keeps a stale prefers-color-scheme.
const nativeDark = typeof window !== 'undefined' ? readNativeSystemDark() : null
const prefersDark = ref(nativeDark ?? (typeof window !== 'undefined' && window.matchMedia?.('(prefers-color-scheme: dark)').matches === true))
const darkTheme = computed(() => store.theme.value === 'dark' || (store.theme.value === 'system' && prefersDark.value))
watch(
  [darkTheme, store.palette, store.theme, uiPlatform],
  ([dark, palette, theme, platform]) => {
    const content = getPlatformSurfaceBg(platform, dark)
    syncSystemBars(dark, content, theme === 'system')
    document.querySelectorAll('meta[name="theme-color"]').forEach((metaEl) => {
      metaEl.setAttribute('content', content)
    })
    const faviconHref = paletteFaviconDataUrl(palette, dark)
    let iconLink = document.head?.querySelector<HTMLLinkElement>('link[rel="icon"]')
    if (!iconLink && document.head) {
      iconLink = document.createElement('link')
      iconLink.setAttribute('rel', 'icon')
      document.head.appendChild(iconLink)
    }
    if (iconLink) {
      iconLink.setAttribute('type', 'image/svg+xml')
      iconLink.setAttribute('href', faviconHref)
    }
  },
  { immediate: true },
)
let darkQuery: MediaQueryList | null = null
let nativeSchemeKnown = nativeDark !== null
let releaseNativeScheme: (() => void) | null = null
function onSchemeChange(event: MediaQueryListEvent) {
  if (!nativeSchemeKnown) prefersDark.value = event.matches
}
function onNativeScheme(dark: boolean) {
  nativeSchemeKnown = true
  prefersDark.value = dark
  setNativeSystemDark(dark)
}

const installBusy = ref(false)
const paletteOpen = ref(false)
const helpOpen = ref(false)

async function onConfirmInstall() {
  if (installBusy.value) return
  installBusy.value = true
  try {
    await store.confirmInstall()
  } finally {
    installBusy.value = false
  }
}
const paletteKey = shortcutKeyLabel(getShortcut('palette').combo)
const sidebarKey = shortcutKeyLabel(getShortcut('sidebar').combo)
provide('openShortcuts', () => {
  helpOpen.value = true
})

function onToastMouseLeave(id: number, event: MouseEvent) {
  const el = event.currentTarget as HTMLElement | null
  if (el && document.activeElement && el.contains(document.activeElement)) return
  store.resumeToast(id)
}

function onToastFocusOut(id: number, event: FocusEvent) {
  const el = event.currentTarget as HTMLElement | null
  const next = event.relatedTarget as Node | null
  if (el && next && el.contains(next)) return
  if (el?.matches?.(':hover')) return
  store.resumeToast(id)
}

function runToastAction(item: Toast) {
  const action = item.action
  store.dismissToast(item.id)
  action?.onClick()
}

const zoomEvents = ['touchstart', 'touchmove', 'gesturestart', 'gesturechange'] as const

function preventMobileZoom(event: Event) {
  if ((!compact.value && !mobileUiPlatform.value) || !event.cancelable) return
  if ('touches' in event && (event as TouchEvent).touches.length < 2) return
  event.preventDefault()
}

// ── Command palette ──
watch(
  [compact, uiPlatform],
  ([small, platform]) => {
    const ios = platform === 'ios'
    const android = platform === 'android'
    document.documentElement.classList.toggle('compact', small)
    document.documentElement.setAttribute('data-platform', platform)
    document.documentElement.toggleAttribute('data-ios', ios)
    document.documentElement.toggleAttribute('data-ios-compact', small && ios)
    document.documentElement.toggleAttribute('data-mobile-gestures', small || ios || android)
  },
  { immediate: true },
)

function onPaletteNavigate(target: string) {
  paletteOpen.value = false
  if (isPage(target)) store.openPage(target)
  else store.go(resolveTarget(target))
}

/** Tray menu targets: a page, one of the former page names, troubleshooting or the add-profile dialog. */
function onTrayNavigate(target: string) {
  if (target === 'add-profile') store.adding.value = true
  else store.go(resolveTarget(target))
}

async function onPaletteSettings(tab: string, focus?: string) {
  paletteOpen.value = false
  if (tab === 'tailscale' && !store.tailscaleFeatureEnabled.value) {
    await store.setTailscaleFeatureEnabled(true, { silent: true })
    store.toast(tr('已开启 Tailscale 并进入设置'), 'info')
  }
  store.openSettings(tab as SettingsTab, focus)
}

function onPaletteProfile(id: string) {
  paletteOpen.value = false
  const target = snap.value.profiles.find((item) => item.id === id)
  if (!target) return
  if (target.current) {
    store.go('profiles')
    return
  }
  if (!store.busy[`enable:${id}`]) void store.enable(id)
}

function onPaletteGroup(group: string) {
  paletteOpen.value = false
  store.go('proxies', group)
}

function onPaletteNode(group: string, node: string) {
  paletteOpen.value = false
  const targetGroup = snap.value.node_catalog.find((item) => item.name === group)
  if (targetGroup?.now === node) {
    store.go('proxies', group)
    return
  }
  void store.selectNode(group, node).then((res) => {
    if (res) store.toast(tr('已切换「{0}」至 {1}', { 0: group, 1: node }), 'success')
  })
}

function onPaletteAction(id: string) {
  paletteOpen.value = false
  switch (id) {
    case 'connect':
      void store.connect()
      break
    case 'disconnect':
      void store.disconnect()
      break
    case 'test-all':
      void store.testAll()
      break
    case 'refresh-profiles':
      void store.refreshAll()
      break
    case 'add-profile':
      store.adding.value = true
      break
    case 'mode-rule':
      void store.setMode('rule')
      break
    case 'mode-global':
      void store.setMode('global')
      break
    case 'mode-direct':
      void store.setMode('direct')
      break
    case 'toggle-system-proxy':
      void store.setSystemProxy(!snap.value.system_proxy)
      break
    case 'toggle-tun':
      void store.setTun(!snap.value.tun)
      break
    case 'toggle-sidebar':
      if (!compact.value) toggleSidebar()
      break
    case 'copy-proxy-env':
      void store.copyProxyEnv()
      break
    case 'toggle-theme':
      store.cycleTheme()
      break
    case 'cycle-palette':
      store.cyclePalette()
      break
    case 'open-logs':
      store.go('logs')
      break
    case 'open-config':
      store.openConfig()
      break
    case 'flush-fakeip':
      void store.flushCache('fakeip')
      break
    case 'flush-dns':
      void store.flushCache('dns')
      break
    case 'dns-query':
      // Opens after the palette has released focus, like the shortcut sheet.
      void nextTick(() => {
        store.openDnsQuery()
      })
      break
    case 'traffic-stats':
      store.openTrafficStats()
      break
    case 'traffic-day':
    case 'traffic-week':
    case 'traffic-month':
      store.openTrafficStats(id.slice('traffic-'.length))
      break
    case 'service-check':
      void nextTick(() => {
        store.openNetworkCheck('services')
      })
      break
    case 'leak-test':
      void nextTick(() => {
        store.openNetworkCheck('leak')
      })
      break
    case 'bandwidth-test':
      void nextTick(() => {
        store.openBandwidthTest()
      })
      break
    case 'bandwidth-start':
      void nextTick(() => {
        store.openBandwidthTest({ start: true })
      })
      break
    case 'troubleshooting':
      store.openTroubleshooting({ start: true })
      break
    case 'visual-rules':
      store.openRulesAction('custom')
      break
    case 'override-library':
      store.openProfilesAction('override-library')
      break
    case 'snapshots':
      store.openProfilesAction('snapshots')
      break
    case 'custom-nodes':
      store.openProfilesAction('custom-nodes')
      break
    case 'composite-profile':
      store.openProfilesAction('composite')
      break
    case 'rule-matcher':
    case 'open-rule-matcher':
      store.openRulesMatcher()
      break
    case 'test-active-group': {
      const visible = snap.value.node_catalog.filter((group) => !group.hidden)
      const manual = visible.filter((group) => group.kind === 'manual')
      const target =
        snap.value.mode === 'global'
          ? (visible.find((group) => group.name === 'GLOBAL') ?? manual[0])
          : (manual.find((group) => Boolean(group.now)) ?? manual[0] ?? visible[0])
      if (target) void store.testGroup(target.name)
      else void store.testAll()
      break
    }
    case 'query-exit-ip':
      // Opens the in-place sheet over the current page; never jumps to Home (R7).
      void nextTick(() => {
        store.openExitIpSheet()
      })
      break
    case 'open-shortcuts':
      void nextTick(() => {
        helpOpen.value = true
      })
      break
  }
}

// ── Shortcuts ──
/** Every dialog, palette and menu registers in the shared layer stack. */
function layerOpen(): boolean {
  return layerDepth() > 0
}

function currentSearch(): HTMLInputElement | null {
  return document.querySelector<HTMLInputElement>('.main [data-page-search]')
}

function focusSearch() {
  const input = currentSearch()
  if (!input) return
  input.focus({ preventScroll: true })
  input.select?.()
}

/** Escape clears the focused search field; overlays and menus own their own Escape. */
function clearSearch() {
  const element = document.activeElement
  if (!(element instanceof HTMLInputElement)) return
  if (element.type !== 'search' && !element.hasAttribute('data-page-search')) return
  if (!element.value) return
  element.value = ''
  element.dispatchEvent(new Event('input', { bubbles: true }))
}

const paletteCombo = getShortcut('palette').combo
useHotkeys(
  shortcutBindings(
    {
      palette: () => {
        paletteOpen.value = !paletteOpen.value
      },
      sidebar: () => {
        if (!compact.value) toggleSidebar()
      },
      settings: () => store.openPage('settings'),
      search: focusSearch,
      escape: clearSearch,
      help: () => {
        helpOpen.value = true
      },
    },
    { allowInInput: ['escape'] },
  )
    .concat(
      SHORTCUT_PAGES.flatMap((id, index) => {
        const combo = pageShortcutCombo(index)
        return combo ? [{ combo, handler: () => store.openPage(id), allowInInput: true }] : []
      }),
    )
    .map((binding) => ({
      ...binding,
      allowInOverlay: binding.combo === paletteCombo,
      when:
        binding.combo === paletteCombo
          ? () => !webProbing.value && !webUnavailable.value && !showLoginGate.value && (!layerOpen() || (paletteOpen.value && layerDepth() === 1))
          : () => !webProbing.value && !webUnavailable.value && !showLoginGate.value && !layerOpen(),
    })),
)

// ── Scroll memory (R25) ──
const mainEl = ref<HTMLElement | null>(null)
const mainScrolled = ref(false)
/** The page's large title has scrolled away; phones then show the small centered title bar. */
const pastLargeTitle = ref(false)
const LARGE_TITLE_HEIGHT = 44
const scrollPositions = new Map<string, number>()

function syncScrollState() {
  const top = mainEl.value?.scrollTop ?? 0
  mainScrolled.value = top > 8
  pastLargeTitle.value = top > LARGE_TITLE_HEIGHT
}

function onMainScroll() {
  syncScrollState()
}

function scrollMainToTop(smooth = true) {
  const main = mainEl.value
  if (!main || main.scrollTop <= 0) return
  const reduceMotion =
    typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true
  if (smooth && !reduceMotion && typeof main.scrollTo === 'function') {
    main.scrollTo({ top: 0, behavior: 'smooth' })
  } else {
    main.scrollTop = 0
  }
}

async function restorePageScroll(place: Place) {
  await nextTick()
  if (!samePlace(store.place.value, place)) return
  const main = mainEl.value
  if (!main) return
  // A group target owns the landing position on the proxy page (D2). If the
  // requested group does not exist, fall back to the top instead of the old offset.
  if (place.page === 'proxies' && store.focusGroup.value) {
    const target = document.querySelector(`[data-group-card="${CSS.escape(store.focusGroup.value)}"]`)
    if (target) {
      syncScrollState()
      return
    }
    main.scrollTop = 0
    syncScrollState()
    return
  }
  main.scrollTop = scrollPositions.get(placeKey(place)) ?? 0
  syncScrollState()
}

watch(store.place, (next, prev) => {
  if (samePlace(next, prev)) return
  if (mainEl.value) scrollPositions.set(placeKey(prev), mainEl.value.scrollTop)
  void restorePageScroll(next)
})

function onResize() {
  const nextWidth = props.width ?? window.innerWidth
  // A soft keyboard can shrink a tablet's height without rotating it. Keep
  // the current layout and focused input until the viewport width changes.
  if (nextWidth === width.value) return
  width.value = nextWidth
  height.value = window.innerHeight
  // Width changes invalidate saved offsets of inactive pages while preserving the active scroll position.
  scrollPositions.clear()
}

// ── Android back bridge (R30) ──
// Tauri Android forwards hardware back to the WebView history. The app keeps one
// sentinel entry above the current URL while it has something back should do (an
// open layer or an earlier page). Each pop consumes the sentinel and the popstate
// handler decides from the shared layer stack and an explicit page stack:
//   - layer open: dismiss the topmost layer and re-arm the sentinel, no navigation;
//   - otherwise: move to the previous app page, re-arming the sentinel while more
//     pages remain;
//   - neither: leave the sentinel consumed so the platform handles the next back.
// `popstate.state` is deliberately ignored: it describes the entry we landed on,
// not the guard we popped.
interface BillowHistoryState {
  billow: 'base' | 'guard'
}

/** One place back can return to: a page with its tab, or Settings with the sub-page that was open (phone). */
interface BackStep {
  page: PageId
  tab?: Place['tab'] | SettingsTab
}

function currentStep(): BackStep {
  return store.page.value === 'settings' ? { page: 'settings', tab: store.settingsTab.value } : store.place.value
}

/** A Settings step stands for the page, whichever sub-page it was on. */
function sameStep(a: BackStep, b: BackStep): boolean {
  return a.page === b.page && (a.page === 'settings' || a.tab === b.tab)
}

let historyReady = false
let ignoreHistory = false
let guardActive = false
let releaseLayerWatch: (() => void) | null = null
let releaseInsets: (() => void) | null = null
let releaseTray: (() => void) | null = null
let unmounted = false
const MAX_PAGE_HISTORY = 100
const pageStack: BackStep[] = []

function rememberStep(step: BackStep) {
  if (pageStack.length === MAX_PAGE_HISTORY) pageStack.shift()
  pageStack.push(step)
}

function pushHistory(state: BillowHistoryState) {
  try {
    window.history?.pushState(state, '')
  } catch {
    /* webview without history support */
  }
}

function replaceHistory(state: BillowHistoryState) {
  try {
    window.history?.replaceState(state, '')
  } catch {
    /* webview without history support */
  }
}

/** Keep exactly one sentinel above the current URL while the app can go back. */
function ensureGuard() {
  if (!historyReady || guardActive || store.isIos.value) return
  guardActive = true
  pushHistory({ billow: 'guard' })
}

/** Go to an earlier step without recording it as a new one; commit stack & tab only after leave guards allow it. */
function restoreStep(step: BackStep, commitStack?: () => void) {
  const target: NavTarget = step.page === 'settings' ? 'settings' : (step as Place)
  store.go(target, undefined, {
    onCommit() {
      commitStack?.()
      ignoreHistory = true
      // The history watcher clears the flag. An unchanged location never triggers it, and the flag
      // would swallow the next real step. The microtask lets the change happen before waiting for it.
      queueMicrotask(() => void nextTick(() => {
        ignoreHistory = false
      }))
      if (step.page === 'settings') store.settingsTab.value = (step.tab as SettingsTab | undefined) ?? 'home'
      backStep.value = pageStack.at(-1) ?? null
    },
  })
}

let here = currentStep()
let seenJumps = store.tabJumps.value
/**
 * Record where the user came from. Pages always count, and so do links into
 * another tab of the same page; choosing a tab does not. On phones the settings
 * list counts too, because it drills into sub-pages. Arriving on a sub-page from
 * a tab bar page puts the settings list in between; the pages behind Settings
 * (diagnostics, activity, …) get the user back directly.
 */
watch([store.place, store.settingsTab, store.tabJumps], () => {
  const prev = here
  here = currentStep()
  const jumped = store.tabJumps.value !== seenJumps
  seenJumps = store.tabJumps.value
  if (prev.page === here.page && prev.tab === here.tab) return
  if (ignoreHistory) {
    ignoreHistory = false
  } else if (historyReady) {
    const drills = compact.value && here.page === 'settings' && here.tab !== 'home'
    if (prev.page !== here.page) {
      rememberStep(prev)
      if (drills && !TOOL_PAGES.includes(prev.page)) rememberStep({ page: 'settings', tab: 'home' })
    } else if (here.page === 'settings' ? drills && prev.tab === 'home' : jumped) {
      rememberStep(prev)
    }
    if (pageStack.length > 0) ensureGuard()
  }
  backStep.value = pageStack.at(-1) ?? null
})

/** Phone settings sub-page back: return to the step that opened it, else the settings list. */
function settingsBack() {
  const top = pageStack.at(-1)
  if (!top || (top.page !== 'settings' && !TOOL_PAGES.includes(top.page))) {
    restoreStep({ page: 'settings', tab: 'home' })
    return
  }
  if (!store.isIos.value && historyReady && guardActive) {
    window.history.back()
    return
  }
  pageStack.pop()
  restoreStep(top)
}
/** Name of the page a settings sub-page goes back to. */
provide('settingsBackLabel', computed(() => {
  const from = PAGES.find((page) => page.id === backTo.value)
  return from && TOOL_PAGES.includes(from.id) ? from.label : tr('设置')
}))

/** Re-tapping Settings pops to its list and drops the steps recorded inside it. */
function popToSettingsRoot() {
  while (pageStack.length > 0) {
    const { page } = pageStack.at(-1)!
    if (page !== 'settings' && !TOOL_PAGES.includes(page)) break
    pageStack.pop()
  }
  restoreStep({ page: 'settings', tab: 'home' })
}
provide('settingsBack', settingsBack)

const iosSwipeProgress = ref(0)

function hasIosBackDestination(): boolean {
  if (layerDepth() > 0) return true
  if (store.page.value === 'settings' && store.settingsTab.value !== 'home') return true
  return hasConnectionReturn.value || hasRuleReturn.value || backTo.value !== null || showBack.value
}

function onIosBackProgress(event: Event) {
  if (!historyReady || !store.isIos.value || !hasIosBackDestination()) {
    iosSwipeProgress.value = 0
    return
  }
  const detail = (event as CustomEvent<{ progress?: number }>).detail
  const progress = Number(detail?.progress ?? 0)
  iosSwipeProgress.value = Number.isFinite(progress) ? Math.max(0, Math.min(1, progress)) : 0
}

function onIosBackCancel() {
  iosSwipeProgress.value = 0
}

function onIosBack() {
  iosSwipeProgress.value = 0
  if (!historyReady || !store.isIos.value) return
  if (layerDepth() > 0) {
    haptic('light')
    dismissTopLayer()
  } else if (store.page.value === 'settings' && store.settingsTab.value !== 'home') {
    haptic('light')
    settingsBack()
  } else {
    const hasDestination = hasConnectionReturn.value || hasRuleReturn.value || backTo.value !== null || showBack.value
    if (hasDestination) haptic('light')
    goBack()
  }
}

function selectMobileTab(id: PageId) {
  if (isTabCurrent(id)) {
    // Native UITabBarController convention: tapping the active tab pops to its root or scrolls to top.
    if (id === 'settings' && (TOOL_PAGES.includes(store.page.value) || store.settingsTab.value !== 'home')) {
      if (store.isIos.value) haptic('light')
      const samePage = store.page.value === 'settings'
      popToSettingsRoot()
      if (samePage) scrollMainToTop(true)
      return
    }
    if ((mainEl.value?.scrollTop ?? 0) > 0) {
      if (store.isIos.value) haptic('light')
      scrollMainToTop(true)
    }
    return
  }
  if (store.isIos.value) haptic('selection')
  store.openPage(id)
}

/** Layer depth is the single source of truth; never infer it from popstate state. */
function handleLayerDepth(depth: number) {
  if (depth > 0) ensureGuard()
}

function onPopState() {
  if (!historyReady) return
  // The sentinel (or, when exhausted, the base entry) was popped.
  guardActive = false
  if (layerDepth() > 0) {
    // Re-arm before closing when more app history exists (or another layer sits
    // underneath), so a second back is routed by the app rather than a page entry.
    if (pageStack.length > 0 || layerDepth() > 1) ensureGuard()
    dismissTopLayer()
    return
  }
  const previous = pageStack.at(-1)
  if (previous) {
    restoreStep(previous, () => {
      pageStack.pop()
    })
    if (pageStack.length > 0 || layerDepth() > 0) ensureGuard()
    return
  }
  // Nothing app-owned is left; let the system handle the next back.
}

function initHistory() {
  if (typeof window === 'undefined' || !window.history) return
  replaceHistory({ billow: 'base' })
  historyReady = true
  // Do not arm a sentinel at the root: with no pages or layers, back belongs to
  // the platform. Navigation and layer opens arm it through ensureGuard().
  if (pageStack.length > 0 || layerDepth() > 0) ensureGuard()
}

/**
 * Suppress WebView browser chrome menus (`Back / Reload`) on non-editable surfaces
 * while preserving native Cut/Copy/Paste inside inputs, CodeMirror, or selected text.
 */
function onGlobalContextMenu(event: MouseEvent) {
  if (event.defaultPrevented) return
  const target = event.target
  if (target instanceof Element) {
    if (target.closest('input, textarea, [contenteditable="true"], .cm-editor')) return
  }
  const selected = typeof window !== 'undefined' ? window.getSelection?.()?.toString().trim() : ''
  if (selected) return
  event.preventDefault()
}

async function startStoreSession() {
  releaseTray?.()
  releaseTray = null
  void store.backend.onTrayNavigate?.(onTrayNavigate).then((stop) => {
    if (unmounted) stop()
    else releaseTray = stop
  })
  await store.start()
  if (!unmounted && !historyReady) initHistory()
}

async function activateWebBackend() {
  const webBackend = createWebBackend({
    onUnauthorized: handleWebUnauthorized,
  })
  store.setBackend(webBackend)
  await startStoreSession()
}

async function onWebLoginSuccess() {
  webAuthReason.value = null
  if (webServerStatus.value) {
    webServerStatus.value = { ...webServerStatus.value, authenticated: true }
  }
  webAuthenticated.value = true
  await activateWebBackend()
}

onMounted(async () => {
  if (chrome.value === 'windows') {
    void isWindowDecorated().then((decorated) => {
      if (!unmounted && decorated) chrome.value = null
    })
  }
  releaseInsets = installInsets()
  darkQuery = window.matchMedia?.('(prefers-color-scheme: dark)') ?? null
  darkQuery?.addEventListener?.('change', onSchemeChange)
  releaseNativeScheme = onNativeSystemDark(onNativeScheme)
  if (nativeDark !== null) setNativeSystemDark(nativeDark)
  window.addEventListener('resize', onResize)
  window.addEventListener('popstate', onPopState)
  document.addEventListener('contextmenu', onGlobalContextMenu)
  for (const event of zoomEvents) document.addEventListener(event, preventMobileZoom, { capture: true, passive: false })
  window.addEventListener('billow-ios-back', onIosBack)
  window.addEventListener('billow-ios-back-progress', onIosBackProgress)
  window.addEventListener('billow-ios-back-cancel', onIosBackCancel)
  releaseLayerWatch = onLayerChange(handleLayerDepth)

  if (needsWebProbe) return connectWebPanel()
  await startStoreSession()
})

async function connectWebPanel() {
  webProbing.value = true
  webUnavailable.value = false
  const status = await probeWebServer()
  if (unmounted) return
  webProbing.value = false
  if (!status) {
    if (document.querySelector('meta[name="billow-server"]')) {
      webUnavailable.value = true
      return
    }
    await startStoreSession()
    return
  }
  webServerStatus.value = status
  chrome.value = null
  webAuthenticated.value = !status.auth_required || status.authenticated
  if (webAuthenticated.value) await activateWebBackend()
}

onBeforeUnmount(() => {
  closeSideQuick()
  window.removeEventListener('resize', onResize)
  window.removeEventListener('popstate', onPopState)
  document.removeEventListener('contextmenu', onGlobalContextMenu)
  for (const event of zoomEvents) document.removeEventListener(event, preventMobileZoom, true)
  window.removeEventListener('billow-ios-back', onIosBack)
  window.removeEventListener('billow-ios-back-progress', onIosBackProgress)
  window.removeEventListener('billow-ios-back-cancel', onIosBackCancel)
  document.documentElement.classList.remove('compact')
  document.documentElement.removeAttribute('data-platform')
  document.documentElement.removeAttribute('data-mobile-gestures')
  document.documentElement.removeAttribute('data-ios')
  document.documentElement.removeAttribute('data-ios-compact')
  releaseLayerWatch?.()
  releaseLayerWatch = null
  releaseInsets?.()
  releaseInsets = null
  unmounted = true
  releaseTray?.()
  releaseTray = null
  darkQuery?.removeEventListener?.('change', onSchemeChange)
  releaseNativeScheme?.()
  releaseNativeScheme = null
  if (nativeSchemeKnown) setNativeSystemDark(null)
  store.stop()
})

defineExpose({ store })
</script>

<template>
  <div v-if="webProbing" class="web-probe-screen" role="status" aria-busy="true" data-testid="web-probe-loading">
    <span class="spinner" aria-hidden="true" />
    <span class="sr-only">{{ tr('正在连接服务…') }}</span>
  </div>
  <div v-else-if="webUnavailable" class="web-probe-screen web-unavailable" role="alert">
    <Icon name="alert" :size="24" />
    <p>{{ tr('无法连接到服务器，请检查网络或服务状态') }}</p>
    <button type="button" class="btn primary" data-testid="web-retry" @click="connectWebPanel">{{ tr('重试') }}</button>
  </div>
  <WebLoginGate
    v-else-if="showLoginGate"
    :server-status="webServerStatus"
    :reason="webAuthReason"
    @authenticated="onWebLoginSuccess"
  />
  <div
    v-else
    class="shell"
    :class="[
      {
        compact,
        'is-scrolled': compact && mainScrolled,
        'title-collapsed': titleCollapsed,
        'sidebar-collapsed': !compact && sidebarCollapsed,
        'web-server-mode': isWebServerMode,
      },
      chrome && !isWebServerMode ? `chrome chrome-${chrome}` : null,
    ]"
  >
    <div v-if="compact" class="mobile-status-veil" aria-hidden="true" />
    <!-- Collapsed large title: the page's h1 stays the accessible heading. -->
    <div
      v-if="largeTitlePage"
      class="mobile-nav-bar"
      :class="{ visible: titleCollapsed }"
      data-testid="mobile-nav-bar"
      aria-hidden="true"
      @click="scrollMainToTop(true)"
    >
      <span class="mobile-nav-bar-title">{{ largeTitleLabel }}</span>
    </div>
    <div
      v-if="compact && iosSwipeProgress > 0"
      class="ios-edge-back"
      :class="{ ready: iosSwipeProgress >= 0.66 }"
      :style="{ '--swipe-p': String(iosSwipeProgress) }"
      data-testid="ios-edge-back"
      aria-hidden="true"
    >
      <Icon name="chevron-left" :size="18" :stroke="2.4" />
    </div>
    <aside v-if="!compact" class="sidebar" :class="{ collapsed: sidebarCollapsed }">
      <!-- macOS: the traffic lights sit here; the strip still moves the window. -->
      <div v-if="chrome === 'macos'" class="sidebar-drag" data-tauri-drag-region />
      <div class="brand" :data-tauri-drag-region="chrome ? '' : undefined">
        <BrandMark />
        <span class="brand-name">Billow</span>
        <div class="brand-actions" @mousedown.stop>
          <button
            type="button"
            class="icon-btn sm sidebar-toggle"
            :aria-expanded="!sidebarCollapsed"
            :aria-label="sidebarCollapsed ? tr('展开侧边栏') : tr('收起侧边栏')"
            :title="`${sidebarCollapsed ? tr('展开侧边栏') : tr('收起侧边栏')} (${sidebarKey})`"
            data-testid="sidebar-toggle"
            @click="toggleSidebar"
          >
            <Icon :name="sidebarCollapsed ? 'panel-left-open' : 'panel-left-close'" :size="16" />
          </button>
        </div>
      </div>
      <button
        type="button"
        class="side-search"
        :title="sidebarCollapsed ? tr('搜索与命令 ({0})', { 0: paletteKey }) : tr('搜索页面、设置与快捷动作')"
        :aria-label="tr('搜索与命令')"
        data-testid="open-palette"
        @click="paletteOpen = true"
      >
        <Icon name="search" :size="15" />
        <span class="side-search-label">{{ tr('搜索') }}</span>
        <kbd class="palette-kbd" aria-hidden="true">{{ paletteKey }}</kbd>
      </button>
      <nav class="nav" :aria-label="tr('主导航')">
        <button
          v-for="item in mainPages"
          :key="item.id"
          type="button"
          class="nav-item"
          :class="{ active: store.page.value === item.id }"
          :aria-current="store.page.value === item.id ? 'page' : undefined"
          :aria-label="sidebarCollapsed ? item.label : undefined"
          :title="navTitle(item)"
          :data-page="item.id"
          @click="store.openPage(item.id)"
        >
          <Icon navigation :name="item.icon" :size="18" :stroke="store.page.value === item.id ? 2.0 : 1.75" />
          <span class="nav-item-label">{{ item.label }}</span>
        </button>
      </nav>
      <div class="side-foot">
        <nav class="nav-foot" :aria-label="tr('诊断与设置')">
          <button
            v-for="item in footPages"
            :key="item.id"
            type="button"
            class="nav-item"
            :class="{ active: store.page.value === item.id }"
            :aria-current="store.page.value === item.id ? 'page' : undefined"
            :aria-label="sidebarCollapsed ? (item.id === 'settings' ? settingsNavLabel : item.label) : undefined"
            :title="navTitle(item)"
            :data-page="item.id"
            @click="store.openPage(item.id)"
          >
            <Icon navigation :name="item.icon" :size="18" :stroke="store.page.value === item.id ? 2.0 : 1.75" />
            <span class="nav-item-label">{{ item.label }}</span>
            <span v-if="item.id === 'settings' && settingsUpdate" class="plain-tag nav-update-tag">{{ settingsUpdate }}</span>
          </button>
        </nav>
        <button
          v-if="canWebLogout"
          type="button"
          class="nav-item side-logout"
          :disabled="webLoggingOut"
          :aria-label="sidebarCollapsed ? tr('退出登录') : undefined"
          :title="tr('退出登录')"
          data-testid="sidebar-web-logout"
          @click="handleWebLogout"
        >
          <Icon navigation name="log-out" :size="18" />
          <span class="nav-item-label">{{ tr('退出登录') }}</span>
        </button>
        <!-- Home shows all of this itself. -->
        <div
          v-if="store.page.value !== 'home'"
          ref="sideStatusEl"
          class="side-status"
          :class="{
            on: snap.connected && !store.connecting.value,
            bare: sideBareKernel && !store.connecting.value,
            pending: store.connecting.value || store.restarting.value,
            'quick-open': sideQuickOpen,
          }"
          :role="!store.hasProfiles.value && sidebarCollapsed ? 'status' : undefined"
          :aria-label="!store.hasProfiles.value && sidebarCollapsed ? sideStatusTitle : undefined"
          :title="sidebarCollapsed ? sideStatusTitle : undefined"
          data-testid="side-status"
          @mouseenter="onSideStatusMouseEnter"
          @mouseleave="scheduleSideQuickHoverClose"
        >
          <div class="side-status-top">
            <div
              class="side-status-body"
              role="button"
              tabindex="0"
              :aria-label="`${sideStatusDigest} · ${tr('返回首页')}`"
              :title="sideStatusDigest"
              data-testid="side-status-body"
              @click="store.go('home')"
              @keydown.enter.prevent="store.go('home')"
              @keydown.space.prevent="store.go('home')"
            >
              <div class="side-status-head">
                <span>{{ sideStatusWord }}</span>
              </div>
              <div
                class="side-profile-name ellipsis"
                :title="sideSecondaryLine"
                data-testid="side-exit-node"
              >{{ sideSecondaryLine }}</div>
            </div>
            <button
              v-if="sidebarCollapsed"
              type="button"
              class="side-power side-collapsed-trigger"
              :aria-expanded="sideQuickOpen"
              aria-haspopup="dialog"
              :aria-label="`${sideStatusTitle} · ${tr('快捷控制')}`"
              :title="sideStatusTitle"
              data-testid="side-collapsed-trigger"
              @click="toggleSideQuick($event.currentTarget as HTMLElement)"
            >
              <span v-if="store.connecting.value" class="spinner sm" />
              <Icon v-else navigation name="power" :size="16" :stroke="2.2" />
            </button>
            <button
              v-else-if="store.hasProfiles.value"
              type="button"
              class="side-power"
              :disabled="store.connecting.value"
              :aria-label="snap.connected ? tr('断开') : t('action.connect')"
              :title="snap.connected ? tr('断开') : t('action.connect')"
              data-testid="side-power"
              @click="store.toggleConnection()"
            >
              <span v-if="store.connecting.value" class="spinner sm" />
              <Icon v-else navigation name="power" :size="15" :stroke="2.2" />
            </button>
          </div>
          <div v-if="!sidebarCollapsed" class="side-status-meta" data-testid="side-status-meta">
            <button
              type="button"
              class="side-status-link side-status-route"
              :class="{ active: sideQuickOpen }"
              :aria-expanded="sideQuickOpen"
              aria-haspopup="dialog"
              :aria-label="`${sideTakeover.modeAndTakeover} · ${tr('快捷控制')}`"
              :title="tr('切换出站模式与流量接管')"
              data-testid="side-status-route"
              @click="toggleSideQuick($event.currentTarget as HTMLElement)"
            >
              <span class="side-status-route-row">
                <span class="side-status-mode ellipsis" :class="{ warn: sideBareKernel }">{{ sideTakeover.modeAndTakeover }}</span>
                <Icon name="sliders" :size="12" class="side-status-quick-icon" />
              </span>
            </button>
            <button
              v-if="sideShowRates"
              type="button"
              class="side-status-link side-status-rates"
              :title="tr('点击查看实时连接')"
              :aria-label="tr('查看实时速率与连接')"
              data-testid="side-status-rates"
              @click="store.go('connections')"
            >
              <span class="side-status-rate down">
                <Icon name="down" :size="11" :stroke="2.4" />
                <span class="ellipsis">{{ sideDownText }}</span>
              </span>
              <span class="side-status-rate up">
                <Icon name="up" :size="11" :stroke="2.4" />
                <span class="ellipsis">{{ sideUpText }}</span>
              </span>
            </button>
          </div>
        </div>
      </div>
    </aside>

    <Teleport to="body">
      <div
        v-if="sideQuickOpen && !compact && store.page.value !== 'home'"
        ref="sideQuickEl"
        class="side-quick-popover"
        :style="sideQuickStyle"
        role="dialog"
        :aria-label="tr('快捷控制')"
        data-testid="side-quick-popover"
        @mouseenter="clearSideQuickHoverTimer"
        @mouseleave="scheduleSideQuickHoverClose"
      >
        <div class="side-quick-head">
          <div class="side-quick-head-text">
            <div class="side-quick-status">
              <span
                class="side-quick-dot"
                :class="{
                  on: snap.connected && !store.connecting.value,
                  bare: sideBareKernel && !store.connecting.value,
                  pending: store.connecting.value || store.restarting.value,
                }"
                aria-hidden="true"
              />
              <span>{{ sideStatusWord }}</span>
            </div>
            <div class="side-quick-node ellipsis" :title="sideSecondaryLine">{{ sideSecondaryLine }}</div>
          </div>
          <button
            v-if="store.hasProfiles.value"
            type="button"
            class="side-power side-quick-power"
            :class="{ on: snap.connected && !store.connecting.value }"
            :disabled="store.connecting.value"
            :aria-label="snap.connected ? tr('断开') : t('action.connect')"
            :title="snap.connected ? tr('断开') : t('action.connect')"
            data-testid="side-quick-power"
            @click="store.toggleConnection()"
          >
            <span v-if="store.connecting.value" class="spinner sm" />
            <Icon v-else navigation name="power" :size="15" :stroke="2.2" />
          </button>
        </div>

        <div class="side-quick-section">
          <span class="side-quick-label">{{ tr('出站模式') }}</span>
          <div data-testid="side-quick-mode">
            <Segmented
              :model-value="snap.mode"
              :options="sideModeOptions"
              :label="tr('出站模式')"
              :disabled="Boolean(store.busy.mode)"
              size="sm"
              block
              @update:model-value="store.setMode"
            />
          </div>
        </div>

        <div v-if="sideShowTakeoverControls" class="side-quick-section side-quick-toggles">
          <div v-if="isWebServerMode" class="side-quick-row">
            <span class="side-quick-row-label">{{ tr('局域网共享') }}</span>
            <Toggle
              :model-value="sideLanOn"
              :busy="Boolean(store.busy.settings)"
              :label="tr('局域网共享')"
              data-testid="side-quick-lan"
              @update:model-value="(on) => store.saveSettings({ allow_lan: on })"
            />
          </div>
          <div v-else class="side-quick-row">
            <span class="side-quick-row-label">{{ tr('系统代理') }}</span>
            <Toggle
              :model-value="snap.system_proxy"
              :busy="Boolean(store.busy.proxy)"
              :label="tr('系统代理')"
              data-testid="side-quick-proxy"
              @update:model-value="store.setSystemProxy"
            />
          </div>
          <div class="side-quick-row">
            <span class="side-quick-row-label">TUN</span>
            <Toggle
              :model-value="snap.tun"
              :busy="Boolean(store.busy.tun)"
              :label="tr('TUN 模式')"
              data-testid="side-quick-tun"
              @update:model-value="store.setTun"
            />
          </div>
        </div>

        <div class="side-quick-foot">
          <button
            type="button"
            class="side-quick-link"
            data-testid="side-quick-home"
            @click="closeSideQuick(); store.go('home')"
          >{{ tr('返回首页') }}</button>
          <button
            v-if="sidePrimaryGroup && snap.mode !== 'direct'"
            type="button"
            class="side-quick-link"
            data-testid="side-quick-proxies"
            @click="closeSideQuick(); store.go('proxies', sidePrimaryGroup.name)"
          >{{ tr('切换节点') }}</button>
        </div>
      </div>
    </Teleport>

    <TitleBar v-if="chrome && !isWebServerMode" :chrome="chrome" :brand="compact" />

    <main ref="mainEl" class="main" :data-page="store.page.value" @scroll.passive="onMainScroll">
      <div v-if="showBack" class="back-bar">
        <button
          type="button"
          class="back-btn"
          data-testid="page-back"
          :data-connection-return="hasConnectionReturn ? 'true' : undefined"
          :data-rule-return="hasRuleReturn ? 'true' : undefined"
          @click="goBack"
        >
          <Icon name="chevron-left" :size="19" :stroke="2.2" />
          <span class="ellipsis">{{ backLabel }}</span>
        </button>
        <span v-if="backTitle" class="back-bar-title ellipsis" aria-hidden="true">{{ backTitle }}</span>
        <div id="mobile-back-actions" ref="mobileBackActions" class="back-bar-actions" data-testid="mobile-back-actions" />
      </div>
      <div v-else-if="showDesktopConnectionReturn" class="back-bar context-return-bar">
        <button type="button" class="back-btn" data-testid="connection-return" @click="goBack">
          <Icon name="chevron-left" :size="18" />
          <span>{{ tr('返回连接') }}</span>
        </button>
      </div>
      <div v-else-if="showDesktopRuleReturn" class="back-bar context-return-bar">
        <button type="button" class="back-btn" data-testid="rule-return" @click="goBack">
          <Icon name="chevron-left" :size="18" />
          <span>{{ tr('返回规则') }}</span>
        </button>
      </div>
      <DnsImpactNotice v-if="store.loaded.value && snap.settings.dns_override" />
      <component :is="view" v-if="store.loaded.value" :compact="compact" />
      <div
        v-else
        class="page home app-skeleton"
        role="status"
        aria-busy="true"
        aria-live="polite"
        data-testid="app-loading-skeleton"
      >
        <span class="sr-only">{{ tr('正在加载应用状态') }}</span>
        <div class="sk-card app-skeleton-connect" aria-hidden="true">
          <div class="app-skeleton-row">
            <span class="sk-bar sk-lg sk-w-25" />
            <span class="sk-bar sk-power" />
          </div>
          <div class="app-skeleton-row">
            <div class="sk-lines">
              <span class="sk-bar sk-w-30" />
              <span class="sk-bar sk-w-20" />
            </div>
          </div>
          <div class="app-skeleton-row">
            <span class="sk-bar sk-mode" />
            <span class="sk-bar sk-switches" />
          </div>
        </div>
        <div class="sk-card app-skeleton-usage" aria-hidden="true">
          <div v-for="item in 3" :key="item" class="sk-lines">
            <span class="sk-bar sk-w-45" />
            <span class="sk-bar sk-lg sk-w-80" />
            <span class="sk-bar sk-w-60" />
          </div>
        </div>
        <div class="sk-card app-skeleton-list" aria-hidden="true">
          <div v-for="item in compact ? 3 : 5" :key="item" class="app-skeleton-row">
            <span class="sk-bar sk-w-25" />
            <span class="sk-bar sk-w-20" />
          </div>
        </div>
      </div>
    </main>

    <nav v-if="compact" class="tabbar" :aria-label="tr('主导航')">
      <button
        v-for="item in mobilePages"
        :key="item.id"
        type="button"
        class="tab"
        :class="{ active: isTabCurrent(item.id) }"
        :aria-current="isTabCurrent(item.id) ? 'page' : undefined"
        :data-page="item.id"
        @click="selectMobileTab(item.id)"
      >
        <span class="tab-icon-wrap">
          <Icon navigation :name="item.icon" :size="21" :stroke="isTabCurrent(item.id) ? 2.05 : 1.75" />
        </span>
        <span class="tab-label">{{ item.label }}</span>
      </button>
    </nav>

    <CommandPalette
      :open="paletteOpen"
      :compact="compact"
      :packet-tunnel="store.snapshot.value.packet_tunnel"
      :offline-node-test="snap.offline_node_test"
      :platform="isIosUi ? 'ios' : isAndroid ? 'android' : 'desktop'"
      :os="store.isMac.value ? 'macos' : store.isLinux.value ? 'linux' : store.app.value?.platform === 'windows' ? 'windows' : null"
      :edition="store.app.value?.edition ?? null"
      :debug-logging="(snap.settings.log_level ?? snap.config_values.log_level ?? 'info') === 'debug'"
      :tailscale-enabled="store.tailscaleFeatureEnabled.value"
      :custom-nodes-enabled="store.customNodesFeatureEnabled.value"
      :proxy-sets="store.proxySetsVisible.value"
      :rule-sets="store.ruleSetsVisible.value"
      :connected="store.connected.value"
      :kernel-running="snap.kernel_running"
      :has-profiles="store.hasProfiles.value"
      :server-mode="isWebServerMode"
      :system-proxy="snap.system_proxy"
      :tun="snap.tun"
      :profiles="snap.profiles"
      :node-catalog="snap.node_catalog"
      :current-page="store.page.value"
      :mode="snap.mode"
      :sidebar-collapsed="sidebarCollapsed"
      @navigate="onPaletteNavigate"
      @open-settings="onPaletteSettings"
      @action="onPaletteAction"
      @select-profile="onPaletteProfile"
      @open-group="onPaletteGroup"
      @select-node="onPaletteNode"
      @close="paletteOpen = false"
    />

    <ConfigViewer v-if="store.configView.value" />

    <DnsQueryDialog
      v-if="dnsQueryMounted"
      :open="store.dnsQueryOpen.value"
      :running="snap.kernel_running"
      :query="store.dnsQuery"
      :compare="store.dnsCompareQuery"
      :compact="compact"
      @close="store.dnsQueryOpen.value = false"
    />

    <NetworkCheckDialog
      v-if="store.networkCheck.value"
      @close="store.closeNetworkCheck()"
    />

    <BandwidthTestDialog
      v-if="store.bandwidthTestRequest.value"
      @close="store.closeBandwidthTest()"
    />

    <ExitIpSheet
      v-if="store.exitIpSheetOpen.value"
      @close="store.closeExitIpSheet()"
    />

    <McpConfirmModal v-if="store.mcpPendingConfirms.value.length" />

    <Modal :open="helpOpen" :title="tr('快捷键')" @close="helpOpen = false">
      <div class="shortcut-sheet" :class="{ 'has-global': !isAndroid && !isIosUi }">
        <section class="shortcut-group">
          <header class="shortcut-group-head">
            <h3>{{ tr('应用内') }}</h3>
            <p class="muted small">{{ tr('在应用内生效，输入框会保留自己的按键') }}</p>
          </header>
          <dl class="shortcut-list">
            <div v-for="shortcut in SHORTCUTS" :key="shortcut.id" class="shortcut-row" :title="shortcut.description">
              <dt><kbd class="palette-kbd">{{ shortcutKeyLabel(shortcut.combo) }}</kbd></dt>
              <dd>{{ shortcut.label }}</dd>
            </div>
          </dl>
        </section>
        <HotkeySection v-if="!isWebServerMode && !isAndroid && !isIosUi" />
      </div>
    </Modal>

    <AddProfileDialog :compact="compact" />

    <Modal
      :open="Boolean(snap.pending_url)"
      :title="tr('导入订阅')"
      :subtitle="tr('来自外部链接的订阅，确认后才会添加')"
      :before-close="() => !installBusy"
      @close="store.cancelInstall()"
    >
      <div class="stack-sm">
        <div v-if="snap.pending_name" class="field" data-testid="pending-install-name">
          <span class="muted small">{{ tr('配置名称') }}</span>
          <strong>{{ snap.pending_name }}</strong>
        </div>
        <p class="url-box mono" data-testid="pending-install-url">{{ snap.pending_url }}</p>
        <p v-if="snap.input_error" class="field-error small" role="alert" data-testid="pending-install-error">{{ tr(snap.input_error) }}</p>
      </div>
      <template #footer>
        <button type="button" class="btn ghost" :disabled="installBusy" data-testid="cancel-install" @click="store.cancelInstall()">{{ tr('取消') }}</button>
        <button
          type="button"
          class="btn primary"
          :disabled="installBusy"
          :aria-busy="installBusy || undefined"
          data-testid="confirm-install"
          @click="onConfirmInstall"
        >
          <span v-if="installBusy" class="spinner sm" aria-hidden="true" /> {{ tr('添加') }}
        </button>
      </template>
    </Modal>
  </div>

  <div class="toasts" data-toast-layer aria-live="polite">
    <TransitionGroup name="toast">
      <div
        v-for="item in store.toasts.value"
        :key="item.id"
        class="toast"
        :class="[item.tone, { 'has-action': Boolean(item.action) }]"
        :role="item.tone === 'error' ? 'alert' : 'status'"
        :title="tr('点击关闭')"
        @mouseenter="store.pauseToast(item.id)"
        @mouseleave="onToastMouseLeave(item.id, $event)"
        @focusin="store.pauseToast(item.id)"
        @focusout="onToastFocusOut(item.id, $event)"
        @click="store.dismissToast(item.id)"
      >
        <Icon :name="item.tone === 'error' ? 'alert' : item.tone === 'success' ? 'check' : 'info'" :size="16" />
        <span class="grow">{{ item.text }}</span>
        <button
          v-if="item.action"
          type="button"
          class="toast-action"
          data-testid="toast-action"
          @click.stop="runToastAction(item)"
        >
          {{ item.action.label }}
        </button>
        <button
          type="button"
          class="toast-close"
          :aria-label="tr('关闭')"
          data-testid="toast-close"
          @click.stop="store.dismissToast(item.id)"
        >
          <Icon name="x" :size="14" />
        </button>
      </div>
    </TransitionGroup>
  </div>
</template>

<style scoped>
.web-probe-screen {
  display: grid;
  place-items: center;
  min-height: 100vh;
  min-height: 100dvh;
  background: var(--bg);
}

.web-unavailable {
  align-content: center;
  gap: 16px;
  padding: 24px;
  text-align: center;
}

.side-logout:hover:not(:disabled) {
  color: var(--poor-ink);
}

.side-status-route-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  min-width: 0;
  width: 100%;
}

.side-status-quick-icon {
  flex: none;
  color: var(--text-3);
  transition: color var(--dur-fast) var(--ease);
}

.side-status-route:is(:hover, .active) .side-status-quick-icon {
  color: var(--accent-ink);
}

.side-status-route.active {
  background: var(--hover);
  color: var(--text);
}

.side-quick-popover {
  position: fixed;
  z-index: var(--z-popover);
  width: 248px;
  padding: 12px;
  border-radius: var(--radius-panel);
  border: 1px solid var(--card-border-subtle);
  background: var(--overlay-surface);
  box-shadow: var(--shadow-lg);
  color: var(--text);
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.side-quick-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  min-width: 0;
}

.side-quick-head-text {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.side-quick-status {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: var(--text-md);
  font-weight: 640;
  line-height: 1.3;
}

.side-quick-dot {
  flex: none;
  width: 8px;
  height: 8px;
  border-radius: var(--radius-pill);
  background: var(--text-4);
}

.side-quick-dot.on {
  background: var(--good);
  box-shadow: 0 0 0 3px var(--good-soft);
}

.side-quick-dot.bare,
.side-quick-dot.pending {
  background: var(--fair);
  box-shadow: 0 0 0 3px var(--fair-soft);
}

.side-quick-node {
  font-size: var(--type-caption);
  color: var(--text-3);
  line-height: 1.3;
}

.side-quick-power.on {
  color: var(--text);
  background: var(--control-track);
}

.side-quick-section {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding-top: 8px;
  border-top: 1px solid var(--separator);
}

.side-quick-label {
  font-size: var(--type-caption);
  color: var(--text-3);
  font-weight: 560;
}

.side-quick-toggles {
  gap: 8px;
}

.side-quick-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.side-quick-row-label {
  font-size: var(--text-md);
  color: var(--text);
  font-weight: 520;
}

.side-quick-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding-top: 8px;
  border-top: 1px solid var(--separator);
}

.side-quick-link {
  padding: 4px 8px;
  border-radius: var(--radius-xs);
  color: var(--accent-ink);
  font-size: var(--text-sm);
  font-weight: 540;
  transition: background var(--dur-fast) var(--ease);
}

.side-quick-link:hover {
  background: var(--accent-soft);
}
</style>

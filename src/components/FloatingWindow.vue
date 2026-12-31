<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import Icon from './Icon.vue'
import { createBackend, inTauri, type Backend } from '../lib/backend'
import { formatSpeed } from '../lib/format'
import { modeShortLabel } from '../lib/homeTelemetry'
import { applyLocale, t, tr } from '../lib/i18n'
import { emptySnapshot, type Mode, type ShellState, type Snapshot } from '../lib/types'

const props = defineProps<{
  backend?: Backend
}>()

const backend = props.backend ?? createBackend()
const snap = ref<Snapshot>(emptySnapshot())
const busy = ref(false)
const menuOpen = ref(false)
const menuPos = ref<{ x: number; y: number }>({ x: 8, y: 8 })
const menuEl = ref<HTMLElement | null>(null)

let unmounted = false
let pollTimer: ReturnType<typeof setTimeout> | null = null
let releaseChange: (() => void) | null = null
let releaseShell: (() => void) | null = null
let activeNativeMenu: { close: () => Promise<void> } | null = null

const hasProfiles = computed(
  () => snap.value.profiles.length > 0 || snap.value.custom_nodes.nodes.some((item) => item.enabled),
)
const bareKernel = computed(
  () => snap.value.kernel_running && !snap.value.connected && !snap.value.system_proxy && !snap.value.tun,
)
const statusTone = computed<'on' | 'bare' | 'off'>(() => {
  if (snap.value.connected) return 'on'
  if (bareKernel.value || snap.value.kernel_running) return 'bare'
  return 'off'
})
const statusLabel = computed(() => {
  if (snap.value.connected) return tr('已连接')
  if (snap.value.kernel_running) return tr('仅内核运行')
  return tr('未连接')
})
const downText = computed(() => formatSpeed(snap.value.connected ? snap.value.download : 0))
const upText = computed(() => formatSpeed(snap.value.connected ? snap.value.upload : 0))
const modeLabel = computed(() => modeShortLabel(snap.value.mode))
const pillTitle = computed(
  () => `${statusLabel.value} · ${modeLabel.value} · ↓ ${downText.value} ↑ ${upText.value}`,
)

function applyShell(shell: ShellState) {
  const root = document.documentElement
  if (shell.theme === 'system') root.removeAttribute('data-theme')
  else root.setAttribute('data-theme', shell.theme)
  if (shell.palette === 'sapphire') root.removeAttribute('data-palette')
  else root.setAttribute('data-palette', shell.palette)
  applyLocale(shell.locale)
}

function schedulePoll() {
  if (unmounted) return
  if (pollTimer !== null) clearTimeout(pollTimer)
  const delay = snap.value.connected || snap.value.kernel_running ? 1000 : 3000
  pollTimer = setTimeout(() => {
    pollTimer = null
    void refreshState()
  }, delay)
}

async function refreshState() {
  if (unmounted) return
  try {
    const next = await backend.state(false, {
      node_catalog: snap.value.node_catalog,
      node_catalog_revision: snap.value.node_catalog_revision,
    })
    if (!unmounted) snap.value = next
  } catch {
    /* keep last known snapshot until next poll */
  } finally {
    schedulePoll()
  }
}

async function runAction(task: () => Promise<Snapshot | void>) {
  if (busy.value) return
  busy.value = true
  try {
    const next = await task()
    if (!unmounted && next) snap.value = next
    if (backend.live) void backend.syncTray().catch(() => undefined)
  } catch {
    /* errors surface in main window / tray */
  } finally {
    if (!unmounted) busy.value = false
  }
}

function toggleConnection() {
  if (!hasProfiles.value) return
  void runAction(() => (snap.value.connected ? backend.disconnect() : backend.connect()))
}

function switchMode(mode: Mode) {
  if (snap.value.mode === mode) return
  void runAction(() => backend.setMode(mode))
}

function toggleSystemProxy() {
  void runAction(() => backend.setSystemProxy(!snap.value.system_proxy))
}

function toggleTun() {
  void runAction(() => backend.setTun(!snap.value.tun))
}

function openMainWindow() {
  void backend.showMainWindow?.().catch(() => undefined)
}

function closeFloatingWindow() {
  void backend.setFloatingWindow?.(false).catch(() => undefined)
}

let tauriWindowModule: typeof import('@tauri-apps/api/window') | null = null

async function startDragging() {
  if (!inTauri()) return
  try {
    const mod = tauriWindowModule ?? (await import('@tauri-apps/api/window'))
    tauriWindowModule = mod
    await mod.getCurrentWindow().startDragging()
  } catch {
    /* compositor may refuse drag initiation */
  }
}

const DRAG_THRESHOLD_PX = 4
let dragOrigin: { x: number; y: number } | null = null
let suppressNextDblClick = false
let suppressDblClickTimer: ReturnType<typeof setTimeout> | null = null

function clearDragOrigin() {
  dragOrigin = null
}

function clearSuppressDblClick() {
  suppressNextDblClick = false
  if (suppressDblClickTimer !== null) {
    clearTimeout(suppressDblClickTimer)
    suppressDblClickTimer = null
  }
}

function onMouseDown(event: MouseEvent) {
  if (menuOpen.value) closeDomMenu()
  if (event.button !== 0) {
    clearDragOrigin()
    return
  }
  if (event.detail === 2) {
    clearDragOrigin()
    suppressNextDblClick = true
    if (suppressDblClickTimer !== null) clearTimeout(suppressDblClickTimer)
    suppressDblClickTimer = setTimeout(() => {
      suppressDblClickTimer = null
      suppressNextDblClick = false
    }, 500)
    openMainWindow()
    return
  }
  if (event.detail === 1) {
    clearSuppressDblClick()
    dragOrigin = { x: event.clientX, y: event.clientY }
    return
  }
  clearDragOrigin()
}

function onWindowMouseMove(event: MouseEvent) {
  if (!dragOrigin) return
  if ((event.buttons & 1) === 0) {
    clearDragOrigin()
    return
  }
  const dx = event.clientX - dragOrigin.x
  const dy = event.clientY - dragOrigin.y
  if (dx * dx + dy * dy < DRAG_THRESHOLD_PX * DRAG_THRESHOLD_PX) return
  clearDragOrigin()
  void startDragging()
}

function onWindowMouseUp() {
  clearDragOrigin()
}

function onWindowBlur() {
  clearDragOrigin()
}

function onDoubleClick() {
  clearDragOrigin()
  closeDomMenu()
  if (suppressNextDblClick) {
    clearSuppressDblClick()
    return
  }
  openMainWindow()
}

function closeDomMenu() {
  menuOpen.value = false
}

function onDocPointerDown(event: PointerEvent) {
  if (!menuOpen.value) return
  const target = event.target
  if (target instanceof Node && menuEl.value?.contains(target)) return
  closeDomMenu()
}

function onDocKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && menuOpen.value) {
    event.preventDefault()
    closeDomMenu()
  }
}

async function openNativeContextMenu(): Promise<boolean> {
  if (!inTauri()) return false
  try {
    const { Menu } = await import('@tauri-apps/api/menu')
    const previous = activeNativeMenu
    activeNativeMenu = null
    if (previous) void previous.close().catch(() => undefined)

    const menu = await Menu.new({
      items: [
        {
          id: 'floating-power',
          text: snap.value.connected ? tr('断开') : t('action.connect'),
          enabled: hasProfiles.value && !busy.value,
          action: () => toggleConnection(),
        },
        { item: 'Separator' },
        {
          id: 'floating-mode-rule',
          text: tr('规则'),
          checked: snap.value.mode === 'rule',
          action: () => switchMode('rule'),
        },
        {
          id: 'floating-mode-global',
          text: tr('全局'),
          checked: snap.value.mode === 'global',
          action: () => switchMode('global'),
        },
        {
          id: 'floating-mode-direct',
          text: tr('直连'),
          checked: snap.value.mode === 'direct',
          action: () => switchMode('direct'),
        },
        { item: 'Separator' },
        {
          id: 'floating-system-proxy',
          text: tr('系统代理'),
          checked: snap.value.system_proxy,
          action: () => toggleSystemProxy(),
        },
        {
          id: 'floating-tun',
          text: 'TUN',
          checked: snap.value.tun,
          action: () => toggleTun(),
        },
        { item: 'Separator' },
        {
          id: 'floating-open-main',
          text: tr('打开主窗口'),
          action: () => openMainWindow(),
        },
        {
          id: 'floating-close',
          text: tr('关闭悬浮窗'),
          action: () => closeFloatingWindow(),
        },
      ],
    })
    activeNativeMenu = menu
    await menu.popup()
    return true
  } catch {
    return false
  }
}

async function onContextMenu(event: MouseEvent) {
  event.preventDefault()
  if (await openNativeContextMenu()) return
  menuPos.value = {
    x: Math.max(4, Math.min(event.clientX, Math.max(4, window.innerWidth - 156))),
    y: Math.max(4, Math.min(event.clientY, Math.max(4, window.innerHeight - 24))),
  }
  menuOpen.value = true
}

function runMenuAction(action: () => void) {
  closeDomMenu()
  action()
}

onMounted(async () => {
  document.documentElement.classList.add('floating-window-root')
  document.addEventListener('pointerdown', onDocPointerDown, true)
  document.addEventListener('keydown', onDocKeydown)
  window.addEventListener('mousemove', onWindowMouseMove)
  window.addEventListener('mouseup', onWindowMouseUp)
  window.addEventListener('blur', onWindowBlur)
  if (inTauri()) {
    void import('@tauri-apps/api/window')
      .then((mod) => {
        if (!unmounted) tauriWindowModule = mod
      })
      .catch(() => undefined)
  }
  try {
    const shell = await backend.shell()
    if (!unmounted) applyShell(shell)
  } catch {
    /* keep default theme/palette */
  }
  void backend.onShellChanged?.((shell) => {
    if (!unmounted) applyShell(shell)
  }).then((stop) => {
    if (unmounted) stop()
    else releaseShell = stop
  })
  void backend.onChange((next) => {
    if (!unmounted) snap.value = next
  }).then((stop) => {
    if (unmounted) stop()
    else releaseChange = stop
  })
  await refreshState()
})

onBeforeUnmount(() => {
  unmounted = true
  if (pollTimer !== null) clearTimeout(pollTimer)
  pollTimer = null
  releaseChange?.()
  releaseChange = null
  releaseShell?.()
  releaseShell = null
  if (activeNativeMenu) {
    void activeNativeMenu.close().catch(() => undefined)
    activeNativeMenu = null
  }
  clearDragOrigin()
  clearSuppressDblClick()
  tauriWindowModule = null
  window.removeEventListener('mousemove', onWindowMouseMove)
  window.removeEventListener('mouseup', onWindowMouseUp)
  window.removeEventListener('blur', onWindowBlur)
  document.removeEventListener('pointerdown', onDocPointerDown, true)
  document.removeEventListener('keydown', onDocKeydown)
  document.documentElement.classList.remove('floating-window-root')
})
</script>

<template>
  <div class="floating-shell" data-testid="floating-window">
    <div
      class="floating-pill"
      :class="statusTone"
      role="status"
      :aria-label="pillTitle"
      :title="pillTitle"
      data-testid="floating-pill"
      @mousedown="onMouseDown"
      @dblclick="onDoubleClick"
      @contextmenu="onContextMenu"
    >
      <span class="floating-dot" :class="statusTone" data-testid="floating-dot" aria-hidden="true" />
      <div class="floating-speeds tabular">
        <span class="floating-rate down" data-testid="floating-down">
          <Icon name="down" :size="10" :stroke="2.5" />
          <span class="ellipsis">{{ downText }}</span>
        </span>
        <span class="floating-rate up" data-testid="floating-up">
          <Icon name="up" :size="10" :stroke="2.5" />
          <span class="ellipsis">{{ upText }}</span>
        </span>
      </div>
      <span class="floating-mode" :class="{ on: snap.connected }" data-testid="floating-mode">{{ modeLabel }}</span>
    </div>

    <div
      v-if="menuOpen"
      ref="menuEl"
      class="floating-menu"
      :style="{ left: `${menuPos.x}px`, top: `${menuPos.y}px` }"
      role="menu"
      :aria-label="tr('悬浮窗快捷菜单')"
      data-testid="floating-context-menu"
    >
      <button
        type="button"
        role="menuitem"
        class="floating-menu-item"
        :disabled="!hasProfiles || busy"
        data-testid="floating-menu-power"
        @click="runMenuAction(toggleConnection)"
      >
        <span>{{ snap.connected ? tr('断开') : t('action.connect') }}</span>
      </button>
      <div class="floating-menu-sep" role="separator" />
      <button
        v-for="mode in (['rule', 'global', 'direct'] as const)"
        :key="mode"
        type="button"
        role="menuitemradio"
        class="floating-menu-item"
        :aria-checked="snap.mode === mode"
        :data-testid="`floating-menu-mode-${mode}`"
        @click="runMenuAction(() => switchMode(mode))"
      >
        <span>{{ modeShortLabel(mode) }}</span>
        <Icon v-if="snap.mode === mode" name="check" :size="12" :stroke="2.4" />
      </button>
      <div class="floating-menu-sep" role="separator" />
      <button
        type="button"
        role="menuitemcheckbox"
        class="floating-menu-item"
        :aria-checked="snap.system_proxy"
        data-testid="floating-menu-proxy"
        @click="runMenuAction(toggleSystemProxy)"
      >
        <span>{{ tr('系统代理') }}</span>
        <Icon v-if="snap.system_proxy" name="check" :size="12" :stroke="2.4" />
      </button>
      <button
        type="button"
        role="menuitemcheckbox"
        class="floating-menu-item"
        :aria-checked="snap.tun"
        data-testid="floating-menu-tun"
        @click="runMenuAction(toggleTun)"
      >
        <span>TUN</span>
        <Icon v-if="snap.tun" name="check" :size="12" :stroke="2.4" />
      </button>
      <div class="floating-menu-sep" role="separator" />
      <button
        type="button"
        role="menuitem"
        class="floating-menu-item"
        data-testid="floating-menu-open-main"
        @click="runMenuAction(openMainWindow)"
      >
        <span>{{ tr('打开主窗口') }}</span>
      </button>
      <button
        type="button"
        role="menuitem"
        class="floating-menu-item danger"
        data-testid="floating-menu-close"
        @click="runMenuAction(closeFloatingWindow)"
      >
        <span>{{ tr('关闭悬浮窗') }}</span>
      </button>
    </div>
  </div>
</template>

<style>
html.floating-window-root,
html.floating-window-root body,
html.floating-window-root #app {
  width: 100%;
  height: 100%;
  margin: 0;
  padding: 0;
  overflow: hidden;
  background: transparent;
}
</style>

<style scoped>
.floating-shell {
  position: relative;
  width: 100%;
  height: 100%;
  padding: 3px;
  box-sizing: border-box;
  display: flex;
  align-items: center;
  justify-content: center;
  user-select: none;
  -webkit-user-select: none;
}

.floating-pill {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  height: 100%;
  min-height: 40px;
  padding: 0 10px;
  border-radius: 14px;
  border: 1px solid var(--card-border-subtle);
  background: var(--overlay-surface);
  color: var(--text);
  box-shadow: var(--card-shadow);
  cursor: grab;
  transition:
    background var(--dur-fast) var(--ease),
    border-color var(--dur-fast) var(--ease);
}

.floating-pill:active {
  cursor: grabbing;
}

.floating-dot {
  flex: none;
  width: 8px;
  height: 8px;
  border-radius: var(--radius-pill);
  background: var(--text-4);
  transition:
    background var(--dur-base) var(--ease),
    box-shadow var(--dur-base) var(--ease);
}

.floating-dot.on {
  background: var(--good);
  box-shadow: 0 0 0 3px var(--good-soft);
}

.floating-dot.bare {
  background: var(--fair);
  box-shadow: 0 0 0 3px var(--fair-soft);
}

.floating-speeds {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 1px;
  line-height: 1.2;
}

.floating-rate {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  min-width: 0;
  font-size: var(--text-xs);
  font-weight: 560;
  color: var(--text);
}

.floating-rate.down .icon {
  color: var(--data-down);
}

.floating-rate.up .icon {
  color: var(--data-up);
}

.floating-mode {
  flex: none;
  padding: 2px 6px;
  border-radius: var(--radius-xs);
  border: 1px solid var(--card-border-subtle);
  background: var(--surface-2);
  color: var(--text-2);
  font-size: max(var(--font-min), 10.5px);
  font-weight: 600;
  line-height: 1.25;
}

.floating-mode.on {
  background: var(--accent-soft);
  border-color: var(--accent-border);
  color: var(--accent-ink);
}

.floating-menu {
  position: fixed;
  z-index: var(--z-menu);
  min-width: 148px;
  padding: 4px;
  border-radius: var(--radius-control);
  border: 1px solid var(--card-border-subtle);
  background: var(--overlay-surface);
  box-shadow: var(--shadow-md);
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.floating-menu-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
  padding: 6px 8px;
  border-radius: var(--radius-xs);
  color: var(--text);
  font-size: var(--text-sm);
  text-align: left;
  transition: background var(--dur-fast) var(--ease), color var(--dur-fast) var(--ease);
}

.floating-menu-item:hover:not(:disabled) {
  background: var(--hover);
}

.floating-menu-item:disabled {
  opacity: 0.5;
}

.floating-menu-item.danger:hover:not(:disabled) {
  color: var(--poor-ink);
  background: var(--poor-soft);
}

.floating-menu-sep {
  height: 1px;
  margin: 2px 4px;
  background: var(--separator);
}
</style>

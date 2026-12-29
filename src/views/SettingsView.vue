<script setup lang="ts">
import { computed, inject, nextTick, onBeforeUnmount, provide, ref, watch } from 'vue'
import EmptyState from '../components/EmptyState.vue'
import HighlightText from '../components/HighlightText.vue'
import Icon from '../components/Icon.vue'
import ScrollTabs from '../components/ScrollTabs.vue'
import { splitQueryTokens } from '../lib/search'
import {
  categoryOf,
  entryById,
  groupedCategories,
  paneOf,
  searchSettings,
  visibleCategories,
  visiblePanes,
  type CategoryId,
  type SettingsCategory,
  type SettingsEntry,
} from '../lib/settings/catalog'
import { tr } from '../lib/i18n'
import { useStore } from '../lib/store'
import { tailscaleSummaryOf } from '../lib/tailscaleStage'
import { WEB_SESSION } from '../lib/webSession'
import { haptic } from '../lib/ui/haptics'
import PaneStack from './settings/PaneStack.vue'
import ToolsView from './ToolsView.vue'

/**
 * Settings shell:
 * - Desktop: aligned header + search, one scrollable row of text-only categories, and
 *   grouped cards without duplicate titles.
 * - Phone: search, a tools area with one-tap shortcuts, then the same
 *   categories in groups with their current values. Sub-pages have one title.
 */
const props = defineProps<{ compact?: boolean }>()
const store = useStore()
const webSession = inject(WEB_SESSION, null)
const snap = computed(() => store.snapshot.value)
const kernel = store.displayedKernel

const platform = computed(() => ({
  server: webSession?.isServerMode.value,
  android: store.isAndroid.value,
  ios: store.isIos.value,
  packetTunnel: store.snapshot.value.packet_tunnel,
  windows:
    store.app.value?.platform === 'windows' || (!webSession?.isServerMode.value && typeof navigator !== 'undefined' && /Windows/i.test(navigator.userAgent)),
  linux: store.isLinux.value,
  mac: store.isMac.value,
  compact: Boolean(props.compact),
  edition: store.app.value?.edition ?? null,
  autostartAvailable: store.app.value ? store.app.value.autostart != null : undefined,
  debugLogging: (snap.value.settings.log_level ?? snap.value.config_values.log_level ?? 'info') === 'debug',
  tailscaleEnabled: store.tailscaleFeatureEnabled.value,
}))
const categories = computed(() => visibleCategories(platform.value))
const groups = computed(() => groupedCategories(platform.value))

/** Live Tailscale stage for the category pill and the phone row (shared stage model, ADR-1). */
const tailscale = computed(() => tailscaleSummaryOf(store, Boolean(webSession?.isServerMode.value)))
function categoryState(id: CategoryId): { label: string; on: boolean; warn: boolean } | null {
  if (id !== 'tailscale' || tailscale.value.kind === 'none') return null
  const { tone, label } = tailscale.value
  return { label, on: tone === 'good', warn: tone === 'warn' || tone === 'poor' }
}

/** Phone root lists the tools area and grouped categories; desktop always shows a category. */
const atRoot = computed(() => props.compact && store.settingsTab.value === 'home')
const atTools = computed(() => props.compact && store.settingsTab.value === 'tools')
const active = computed<SettingsCategory>(() => {
  const cat = categoryOf(store.settingsTab.value)
  if (!cat.when || cat.when(platform.value)) return cat
  return categories.value[0]!
})
const activePanes = computed(() => visiblePanes(active.value, platform.value).map((item) => item.id))
const activeSubPane = computed<CategoryId>(() => {
  const tab = paneOf(store.settingsTab.value as CategoryId).id
  const list = activePanes.value
  return list.includes(tab) ? tab : list[0]!
})

const subpage = computed(() => props.compact && !atRoot.value)
const subSearchOpen = ref(false)
const searchInput = ref<HTMLInputElement | null>(null)
const searchToggle = ref<HTMLButtonElement | null>(null)

function openCategory(id: CategoryId) {
  if (props.compact && store.isIos.value) haptic('light')
  query.value = ''
  subSearchOpen.value = false
  store.settingsFocus.value = null
  store.settingsTab.value = id
  void nextTick(() => setScrollPosition(0))
}

function openTools() {
  if (props.compact && store.isIos.value) haptic('light')
  query.value = ''
  subSearchOpen.value = false
  store.settingsFocus.value = null
  if (store.settingsTab.value !== 'tools') {
    store.settingsTab.value = 'tools'
    void nextTick(() => setScrollPosition(0))
  }
}

/** Tool pages reachable in one tap from the phone root. */
const SHORTCUTS = computed(() => [
  { page: 'connections' as const, label: tr('连接'), icon: 'activity' },
  { page: 'logs' as const, label: tr('日志'), icon: 'terminal' },
  { page: 'rules' as const, label: tr('规则'), icon: 'route' },
  { page: 'resources' as const, label: tr('资源'), icon: 'database' },
])

function openShortcut(page: 'connections' | 'logs' | 'rules' | 'resources') {
  if (store.isIos.value) haptic('light')
  store.go(page)
}

function openTrafficStats() {
  if (store.isIos.value) haptic('light')
  store.openTrafficStats()
}

function openApps() {
  if (store.isIos.value) haptic('light')
  store.go('apps')
}

function toggleSubSearch() {
  if (subSearchOpen.value || searching.value) {
    subSearchOpen.value = false
    query.value = ''
    return
  }
  subSearchOpen.value = true
  void nextTick(() => searchInput.value?.focus({ preventScroll: true }))
}

function onSettingsBack() {
  if (store.isIos.value) haptic('light')
  query.value = ''
  subSearchOpen.value = false
  settingsBack()
}

function selectSubPane(id: CategoryId) {
  store.settingsFocus.value = null
  store.settingsTab.value = id
}

// Show routing state, the installed engine and items that need attention.
function summary(id: CategoryId): string {
  const s = snap.value
  switch (id) {
    case 'proxy': {
      const on: string[] = []
      if (s.system_proxy) on.push(tr('系统代理'))
      if (s.tun) on.push('TUN')
      return on.join(' · ')
    }
    case 'network': {
      const port = tr('端口 {0}', { 0: s.mixed_port ?? s.settings.mixed_port ?? s.config_values.mixed_port ?? 7890 })
      return s.settings.dns_override ? port + ' · DNS' : port
    }
    case 'tailscale':
      return tailscale.value.label
    case 'kernel': {
      const { ready, label, version } = kernel.value
      if (ready === false) return tr('未安装')
      return version ? label + ' ' + version : label
    }
    case 'about':
      if (store.appUpdate.status.value === 'ready') return tr('更新已就绪')
      return store.appUpdate.needsAction.value ? tr('有可用更新') : ''
    default:
      return ''
  }
}

const appSummary = computed(() => {
  const s = snap.value
  if (s.app_mode === 'include') return s.included.length ? tr('仅 {0} 个应用', { 0: s.included.length }) : tr('全部应用')
  return s.excluded.length ? tr('绕过 {0} 个', { 0: s.excluded.length }) : tr('全部应用')
})

// ── Search: every row is indexed, a result jumps to the row and highlights it.
const query = ref('')
const results = computed(() => searchSettings(query.value, platform.value))
const searching = computed(() => query.value.trim().length > 0)
const terms = computed(() => splitQueryTokens(query.value))
// Keep the current form (including any open details and draft values) behind
// search. A cancelled search should take the user back to the same row.
let scrollBeforeSearch = 0
watch(() => subSearchOpen.value || searching.value, (active) => {
  if (active) scrollBeforeSearch = document.querySelector('.main')?.scrollTop ?? 0
  else if (!store.settingsFocus.value) void nextTick(() => setScrollPosition(scrollBeforeSearch))
})
watch(searching, (active) => {
  if (active) setScrollPosition(0)
  else if (subSearchOpen.value) void nextTick(() => setScrollPosition(scrollBeforeSearch))
})

function matchedDescription(entry: SettingsEntry, title: string) {
  const lowerTitle = title.toLowerCase()
  const description = entry.description?.() ?? ''
  const lower = description.toLowerCase()
  return terms.value.some((term) => !lowerTitle.includes(term) && lower.includes(term)) ? description : ''
}

function clearSearch() {
  query.value = ''
  void nextTick(() => searchInput.value?.focus({ preventScroll: true }))
}

function resultTitle(tab: CategoryId): string {
  const category = categoryOf(tab)
  return category.panes.length > 1 ? `${category.label()} · ${paneOf(tab).label()}` : category.label()
}
interface SettingsMatch {
  entry: SettingsEntry
  title: string
  description: string
}
const resultGroups = computed(() => {
  const groups: { id: CategoryId; title: string; entries: SettingsMatch[] }[] = []
  for (const entry of results.value) {
    let group = groups.find((item) => item.id === entry.tab)
    if (!group) {
      group = { id: entry.tab, title: resultTitle(entry.tab), entries: [] }
      groups.push(group)
    }
    const title = entry.title()
    group.entries.push({ entry, title, description: matchedDescription(entry, title) })
  }
  return groups
})
async function pick(entry: SettingsEntry) {
  query.value = ''
  subSearchOpen.value = false
  if (entry.opensNetworkCheck) {
    store.openNetworkCheck(entry.opensNetworkCheck)
    return
  }
  if (!store.tailscaleFeatureEnabled.value && entry.tab === 'tailscale') {
    await store.setTailscaleFeatureEnabled(true, { silent: true })
    store.toast(tr('已开启 Tailscale 并进入设置'), 'info')
  }
  store.settingsTab.value = entry.tab
  store.settingsFocus.value = entry.id
}
function onSearchKey(event: KeyboardEvent) {
  if (event.isComposing) return
  if (event.key === 'Enter' && results.value[0]) {
    event.preventDefault()
    pick(results.value[0])
  } else if (event.key === 'Escape' && (query.value || subSearchOpen.value)) {
    event.preventDefault()
    event.stopPropagation()
    query.value = ''
    if (subSearchOpen.value) {
      subSearchOpen.value = false
      void nextTick(() => searchToggle.value?.focus({ preventScroll: true }))
    }
  }
}

const content = ref<HTMLElement | null>(null)

// Desktop category bar: ScrollTabs scrolls it; arrow keys move focus between categories.
function onNavKeydown(event: KeyboardEvent) {
  const keys = ['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End']
  if (!keys.includes(event.key)) return
  const el = event.currentTarget as HTMLElement | null
  if (!el) return
  const tabs = [...el.querySelectorAll<HTMLButtonElement>('.settings-tab')]
  if (!tabs.length) return
  const currentIndex = tabs.indexOf(document.activeElement as HTMLButtonElement)
  if (currentIndex < 0) return
  event.preventDefault()
  const forward = event.key === 'ArrowDown' || event.key === 'ArrowRight'
  const nextIndex =
    event.key === 'Home'
      ? 0
      : event.key === 'End'
        ? tabs.length - 1
        : (currentIndex + (forward ? 1 : -1) + tabs.length) % tabs.length
  const nextTab = tabs[nextIndex]
  nextTab?.focus()
}

function setScrollPosition(top: number) {
  const main = document.querySelector('.main')
  if (main) main.scrollTop = top
}

function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true
}

function flashRow(target: HTMLElement) {
  let fold = target.closest('details')
  while (fold) {
    if (!fold.open) fold.open = true
    fold = fold.parentElement?.closest('details') ?? null
  }
  target.scrollIntoView?.({ block: 'center', behavior: prefersReducedMotion() ? 'auto' : 'smooth' })
  if (typeof window !== 'undefined' && !window.matchMedia?.('(pointer: coarse)').matches && document.activeElement === searchInput.value) {
    const selector = 'button:not(:disabled), input:not(:disabled), select:not(:disabled), summary, [tabindex="0"]'
    const control = target.matches(selector) ? target : target.querySelector<HTMLElement>(selector)
    control?.focus({ preventScroll: true })
  }
  content.value?.querySelector('.srow-flash')?.classList.remove('srow-flash')
  void target.offsetWidth
  target.classList.add('srow-flash')
  clearTimeout(flashTimer)
  flashTimer = setTimeout(() => target.classList.remove('srow-flash'), 1800)
}

let flashTimer: ReturnType<typeof setTimeout> | undefined
/** Scroll a row into view, unfolding any inner advanced group first, or highlight & explain its prerequisite toggle. */
async function revealSetting(id: string) {
  await nextTick()
  await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()))
  if (store.settingsFocus.value !== id) return
  const target = content.value?.querySelector<HTMLElement>(`[data-setting="${CSS.escape(id)}"]`)
  if (target) {
    flashRow(target)
    store.settingsFocus.value = null
    return
  }
  const entry = entryById(id)
  if (entry?.requires) {
    const prereq = content.value?.querySelector<HTMLElement>(`[data-setting="${CSS.escape(entry.requires.setting)}"]`)
    if (prereq) flashRow(prereq)
    store.toast(entry.requires.hint(), 'info')
  }
  store.settingsFocus.value = null
}
watch(
  () => [store.settingsFocus.value, store.settingsTab.value] as const,
  ([focus, tab]) => {
    if (focus) {
      void revealSetting(focus)
    } else if (
      active.value.layout === 'stack' &&
      tab !== 'home' &&
      tab !== active.value.id &&
      tab !== activePanes.value[0] &&
      activePanes.value.includes(tab as CategoryId)
    ) {
      void nextTick(() => {
        const block = content.value?.querySelector<HTMLElement>(`[data-pane="${CSS.escape(tab)}"]`)
        block?.scrollIntoView?.({ block: 'start', behavior: prefersReducedMotion() ? 'auto' : 'smooth' })
      })
    }
  },
  { immediate: true },
)
onBeforeUnmount(() => clearTimeout(flashTimer))

/**
 * The inline save-error alert is on screen on desktop and on phone category sub-pages.
 * While it is, settings save failures show only there (no duplicate toast); leaving
 * Settings clears it so failures elsewhere never leave a stale alert (R9).
 */
const saveErrorInline = computed(() => !atRoot.value && !atTools.value)
provide('settingsSaveError', store.settingsSaveError)
watch(saveErrorInline, (visible) => {
  store.settingsSaveErrorInline.value = visible
  if (!visible) store.settingsSaveError.value = null
}, { immediate: true })
onBeforeUnmount(() => {
  store.settingsSaveErrorInline.value = false
  store.settingsSaveError.value = null
})

/** Phone sub-pages go back through the app history when possible (App provides it). */
const settingsBack = inject<() => void>('settingsBack', () => (store.settingsTab.value = 'home'))
const backLabel = inject('settingsBackLabel', computed(() => tr('设置')))

/** Tile colours of the phone overview; ids are settings categories and tool pages. */
const CATEGORY_TONES: Record<string, string> = {
  connections: 'accent',
  logs: 'amber',
  rules: 'violet',
  resources: 'cyan',
  general: 'neutral',
  appearance: 'amber',
  proxy: 'accent',
  network: 'cyan',
  nodes: 'violet',
  tailscale: 'good',
  kernel: 'pink',
  backup: 'cyan',
  about: 'neutral',
}
</script>

<template>
  <div class="page settings" :class="{ 'settings-desktop': !compact, 'settings-phone': compact, 'settings-root': atRoot }">
    <header :class="{ 'settings-subhead': subpage, 'page-head': !subpage, 'settings-phone-head': atRoot, 'settings-head': !compact }">
      <template v-if="subpage">
        <button
          type="button"
          class="back-btn"
          data-testid="settings-back"
          :aria-label="atTools ? tr('设置') : backLabel"
          @click="onSettingsBack"
        >
          <Icon name="chevron-left" :size="19" :stroke="2.2" />
          <span class="ellipsis">{{ atTools ? tr('设置') : backLabel }}</span>
        </button>
        <h1 class="ellipsis">{{ atTools ? tr('诊断工具') : active.label() }}</h1>
        <button
          v-if="!atTools"
          ref="searchToggle"
          type="button"
          class="icon-btn sm settings-subhead-search"
          :class="{ active: subSearchOpen || searching }"
          :aria-label="subSearchOpen || searching ? tr('关闭搜索') : tr('搜索设置')"
          :aria-expanded="subSearchOpen || searching"
          data-testid="mobile-subpage-search-toggle"
          @click="toggleSubSearch"
        >
          <Icon :name="subSearchOpen || searching ? 'x' : 'search'" :size="16" />
        </button>
      </template>
      <h1 v-else>{{ tr('设置') }}</h1>
      <label
        v-if="!subpage || (!atTools && (subSearchOpen || searching))"
        class="settings-search search"
        :class="{ 'settings-head-search': !compact, 'settings-sub-search': subpage }"
      >
        <Icon name="search" :size="15" />
        <input
          ref="searchInput"
          v-model="query"
          type="search"
          data-page-search
          :placeholder="tr('搜索设置')"
          :aria-label="tr('搜索设置')"
          data-testid="settings-search"
          autocomplete="off"
          spellcheck="false"
          @keydown="onSearchKey"
        />
        <span v-if="searching" class="page-toolbar-count" aria-live="polite">{{ results.length }}</span>
        <button
          v-if="query"
          type="button"
          class="icon-btn sm"
          :aria-label="tr('清空搜索')"
          data-testid="clear-settings-search"
          @click.prevent="clearSearch"
        >
          <Icon name="x" :size="14" />
        </button>
      </label>
      <button
        v-if="atRoot && webSession?.canLogout.value"
        type="button"
        class="btn ghost sm"
        :disabled="webSession.loggingOut.value"
        data-testid="mobile-web-logout"
        @click="webSession.logout()"
      >
        <Icon name="log-out" :size="15" />
        <span>{{ tr('退出登录') }}</span>
      </button>
    </header>

    <ScrollTabs
      v-if="!compact"
      tag="nav"
      arrows
      class="settings-nav-bar"
      :active="searching ? null : active.id"
      :aria-label="tr('设置分类')"
      data-testid="settings-tabs"
      @keydown="onNavKeydown"
    >
      <template v-for="category in categories" :key="category.id">
        <button
          type="button"
          class="settings-tab"
          :class="{ active: !searching && active.id === category.id }"
          :aria-current="!searching && active.id === category.id ? 'page' : undefined"
          :data-value="category.id"
          :title="category.description(platform)"
          :data-testid="`open-${category.id}`"
          @click="openCategory(category.id)"
        >
          <Icon navigation :name="category.icon" :size="15" />
          <span class="settings-tab-label">{{ category.label() }}</span>
          <span v-if="category.id === 'about' && (searching || active.id !== 'about') && store.appUpdate.needsAction.value" class="settings-update">
            {{ store.appUpdate.status.value === 'ready' ? tr('重启') : tr('更新') }}
          </span>
          <span
            v-else-if="categoryState(category.id) && (searching || active.id !== category.id || tailscale.kind === 'conflict' || tailscale.kind === 'coexist')"
            class="settings-subtab-state"
            :class="{ on: categoryState(category.id)!.on, warn: categoryState(category.id)!.warn }"
            :data-testid="`pane-status-${category.id}`"
          >{{ categoryState(category.id)!.label }}</span>
        </button>
      </template>
      <button
        v-if="store.isAndroid.value"
        type="button"
        class="settings-tab"
        data-testid="open-apps"
        @click="store.go('apps')"
      >
        <span class="settings-tab-label">{{ tr('应用访问控制') }}</span>
      </button>
    </ScrollTabs>

    <ToolsView v-if="atTools" />
    <template v-else-if="atRoot && !searching">
      <section class="sgroup" data-group="tools" :aria-label="tr('工具')">
        <div class="sgroup-card">
          <div class="tool-shortcuts">
            <button
              v-for="item in SHORTCUTS"
              :key="item.page"
              type="button"
              class="tool-shortcut"
              :data-tool="item.page"
              @click="openShortcut(item.page)"
            >
              <span class="cat-icon icon-tile tool-tile" :class="`tone-${CATEGORY_TONES[item.page]}`"><Icon navigation :name="item.icon" :size="20" /></span>
              <span class="tool-shortcut-label">{{ item.label }}</span>
            </button>
          </div>
          <button type="button" class="srow srow-nav srow-cat" data-testid="open-tools" @click="openTools">
            <span class="cat-icon icon-tile tone-accent"><Icon name="activity" :size="17" /></span>
            <div class="srow-main"><span class="srow-title">{{ tr('诊断工具') }}</span></div>
            <Icon name="chevron-right" :size="16" class="srow-chevron" />
          </button>
          <button
            type="button"
            class="srow srow-nav srow-cat"
            data-tool="traffic-stats"
            data-testid="tool-traffic-stats"
            @click="openTrafficStats"
          >
            <span class="cat-icon icon-tile tone-cyan"><Icon name="bar-chart" :size="17" /></span>
            <div class="srow-main"><span class="srow-title">{{ tr('流量统计') }}</span></div>
            <span class="srow-value">{{ store.app.value?.traffic_history ? tr('记录中') : tr('未记录') }}</span>
            <Icon name="chevron-right" :size="16" class="srow-chevron" />
          </button>
        </div>
      </section>
      <section v-for="group in groups" :key="group.id" class="sgroup" :data-group="group.id" :aria-label="group.label">
        <div class="sgroup-card">
          <template v-for="category in group.items" :key="category.id">
            <button
              type="button"
              class="srow srow-nav srow-cat"
              :data-testid="`open-${category.id}`"
              @click="openCategory(category.id)"
            >
              <span class="cat-icon icon-tile" :class="`tone-${CATEGORY_TONES[category.id] ?? 'accent'}`"><Icon navigation :name="category.icon" :size="17" /></span>
              <div class="srow-main">
                <span class="srow-title">{{ category.label() }}</span>
              </div>
              <span
                v-if="summary(category.id)"
                class="srow-value"
                :class="{ 'settings-update': category.id === 'about', 'settings-alert': (category.id === 'kernel' && kernel.ready === false) || categoryState(category.id)?.warn }"
              >{{ summary(category.id) }}</span>
              <Icon name="chevron-right" :size="16" class="srow-chevron" />
            </button>
          </template>
          <button
            v-if="group.id === 'connection' && store.isAndroid.value"
            type="button"
            class="srow srow-nav srow-cat"
            data-testid="open-apps"
            @click="openApps()"
          >
            <span class="cat-icon icon-tile tone-violet"><Icon name="apps" :size="17" /></span>
            <div class="srow-main"><span class="srow-title">{{ tr('应用访问控制') }}</span></div>
            <span class="srow-value">{{ appSummary }}</span>
            <Icon name="chevron-right" :size="16" class="srow-chevron" />
          </button>
        </div>
      </section>
    </template>
    <div v-else ref="content" class="settings-content">
      <p v-if="store.settingsSaveError.value" class="field-error settings-save-error" role="alert" data-testid="settings-save-error">
        <Icon name="alert" :size="14" />
        <span class="grow">{{ store.settingsSaveError.value }}</span>
        <button type="button" class="link-btn" data-testid="settings-save-error-dismiss" @click="store.settingsSaveError.value = null">{{ tr('关闭') }}</button>
      </p>
      <div v-if="searching" class="settings-results" data-testid="settings-results">
        <section v-for="group in resultGroups" :key="group.id" class="sgroup">
          <header class="sgroup-head"><h3>{{ group.title }}</h3></header>
          <div class="sgroup-card">
            <button v-for="{ entry, title, description } in group.entries" :key="entry.id" type="button" class="srow srow-nav" :data-result="entry.id" @click="pick(entry)">
              <span class="srow-main">
                <span class="srow-title"><HighlightText :text="title" :query="query" /></span>
                <span v-if="description" class="srow-desc">
                  <HighlightText :text="description" :query="query" />
                </span>
              </span>
              <Icon name="chevron-right" :size="16" class="srow-chevron" />
            </button>
          </div>
        </section>
        <EmptyState
          v-if="!resultGroups.length"
          compact
          variant="no-match"
          :title="tr('没有找到“{0}”相关的设置', { 0: query.trim() })"
        >
          <template #action>
            <button type="button" class="btn ghost sm" data-testid="reset-settings-search" @click="clearSearch">{{ tr('清空搜索') }}</button>
          </template>
        </EmptyState>
      </div>
      <PaneStack
        v-if="!atRoot"
        v-show="!searching"
        :key="active.id"
        :panes="activePanes"
        :layout="active.layout"
        :active-pane="activeSubPane"
        :compact="compact"
        @select="selectSubPane"
      />
    </div>
  </div>
</template>

<style scoped>
.settings-save-error {
  align-items: center;
  margin: 0 0 var(--space-3);
  padding: 8px 12px;
  border-radius: var(--radius-control);
  background: var(--poor-soft);
}
.settings-subhead-search {
  justify-self: end;
  min-width: var(--touch-min);
  min-height: var(--touch-min);
}
.settings-subhead-search.active {
  color: var(--accent-ink);
  background: var(--accent-soft);
}
</style>

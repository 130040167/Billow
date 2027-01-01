import { inject, onBeforeUnmount, provide, type InjectionKey, type Ref } from 'vue'
import { tr } from './i18n'

/**
 * Where the app can be: a page, plus an in-page tab on the pages that have tabs.
 * Every way in (sidebar, command palette, tray, last page, back stack and links
 * inside pages) goes through `resolveTarget`, which also accepts the names the
 * pages had before they were grouped.
 */

export type PageId = 'home' | 'proxies' | 'profiles' | 'rules' | 'activity' | 'diagnostics' | 'settings' | 'apps'

/** In-page tabs in display order; the first one is the default. */
export const PAGE_TABS = {
  profiles: ['subscriptions', 'overrides', 'providers', 'nodes'],
  rules: ['running', 'custom', 'apps', 'sets'],
  activity: ['connections', 'logs', 'traffic'],
  diagnostics: ['troubleshooting', 'dns-query', 'exit-ip', 'service-check', 'leak-test', 'bandwidth-test'],
} as const satisfies Partial<Record<PageId, readonly string[]>>

export type TabbedPage = keyof typeof PAGE_TABS
export type PageTabId<P extends TabbedPage = TabbedPage> = (typeof PAGE_TABS)[P][number]
export type ProfilesTab = PageTabId<'profiles'>
export type RulesTab = PageTabId<'rules'>
export type ActivityTab = PageTabId<'activity'>
export type DiagnosticsTab = PageTabId<'diagnostics'>
export type PageTabs = { [P in TabbedPage]: PageTabId<P> }

/** `tab` is absent on pages without tabs. */
export interface Place {
  page: PageId
  tab?: PageTabId
}

/** Former pages and tray entries, still used by saved entries, the tray and links. */
export type LegacyTarget =
  | 'nodes'
  | 'connections'
  | 'logs'
  | 'traffic'
  | 'resources'
  | 'proxy-providers'
  | 'rule-providers'
  | 'troubleshooting'

export type NavTarget = PageId | LegacyTarget | Place

const LEGACY_TARGETS: Record<LegacyTarget, Place> = {
  nodes: { page: 'proxies' },
  connections: { page: 'activity', tab: 'connections' },
  logs: { page: 'activity', tab: 'logs' },
  traffic: { page: 'activity', tab: 'traffic' },
  // The resources page was split by kind; its saved entry stands for the rule sets and GEO.
  resources: { page: 'rules', tab: 'sets' },
  'proxy-providers': { page: 'profiles', tab: 'providers' },
  'rule-providers': { page: 'rules', tab: 'sets' },
  troubleshooting: { page: 'diagnostics', tab: 'troubleshooting' },
}

/** `main` and `foot` are the two parts of the sidebar; `null` pages are reached from Settings only. */
export type PageGroup = 'main' | 'foot' | null

export const PAGES: { id: PageId; label: string; icon: string; mobile: boolean; group: PageGroup }[] = [
  { id: 'home', get label() { return tr('首页') }, icon: 'home', mobile: true, group: 'main' },
  { id: 'proxies', get label() { return tr('代理') }, icon: 'globe', mobile: true, group: 'main' },
  { id: 'profiles', get label() { return tr('配置') }, icon: 'layers', mobile: true, group: 'main' },
  // Phones keep four tabs; rules, activity and diagnostics are reached from the top of Settings.
  { id: 'rules', get label() { return tr('规则') }, icon: 'route', mobile: false, group: 'main' },
  { id: 'activity', get label() { return tr('活动') }, icon: 'activity', mobile: false, group: 'main' },
  { id: 'diagnostics', get label() { return tr('诊断') }, icon: 'locate', mobile: false, group: 'foot' },
  { id: 'settings', get label() { return tr('设置') }, icon: 'settings', mobile: true, group: 'foot' },
  // Android only, opened from Settings; never in a nav bar.
  { id: 'apps', get label() { return tr('应用访问控制') }, icon: 'apps', mobile: false, group: null },
]

/** `mod+1` … `mod+6`: the main pages in sidebar order, then diagnostics. Settings has its own shortcut. */
export const SHORTCUT_PAGES: readonly PageId[] = PAGES
  .filter((page) => page.group !== null && page.id !== 'settings')
  .map((page) => page.id)

export function isPage(value: unknown): value is PageId {
  return PAGES.some((page) => page.id === value)
}

export function isTabbedPage(page: PageId): page is TabbedPage {
  return page in PAGE_TABS
}

function isTabOf(page: PageId, tab: unknown): tab is PageTabId {
  return isTabbedPage(page) && (PAGE_TABS[page] as readonly unknown[]).includes(tab)
}

/**
 * The place a target stands for. A page without a (known) tab opens its first
 * tab; anything unknown opens Home, so a saved value can never lead to a blank page.
 */
export function resolveTarget(target: NavTarget | string | null | undefined): Place {
  if (target && typeof target === 'object') {
    if (!isPage(target.page)) return { page: 'home' }
    if (!isTabbedPage(target.page)) return { page: target.page }
    return { page: target.page, tab: isTabOf(target.page, target.tab) ? target.tab : PAGE_TABS[target.page][0] }
  }
  if (typeof target !== 'string') return { page: 'home' }
  if (Object.hasOwn(LEGACY_TARGETS, target)) return { ...LEGACY_TARGETS[target as LegacyTarget] }
  return resolveTarget({ page: target as PageId })
}

export function samePlace(a: Place, b: Place): boolean {
  return a.page === b.page && a.tab === b.tab
}

/** One key per page and tab, e.g. for scroll positions. */
export function placeKey(place: Place): string {
  return place.tab ? `${place.page}:${place.tab}` : place.page
}

/** Pages the connection list and the rule list can drill into and come back from. */
export type ReturnTarget = 'proxies' | 'resources' | 'rules' | 'connections'

/** `resources` covers both places a set can be in; `rules` is the rule page without the sets. */
export function inReturnTarget(target: ReturnTarget, place: Place): boolean {
  const isSet = samePlace(place, LEGACY_TARGETS['proxy-providers']) || samePlace(place, LEGACY_TARGETS['rule-providers'])
  if (target === 'resources') return isSet
  if (target === 'connections') return samePlace(place, LEGACY_TARGETS.connections)
  return place.page === target && !isSet
}

// ── Last page ──

/**
 * The value written to the backend, which accepts only the page names it has
 * always known. Places it has no name for are written as Home, and so are tabs that
 * would read the same as the tray asking for the page itself: the exact place is kept
 * locally, and the tray never asks for Home, so its requests stay unambiguous.
 */
export function entryOf(place: Place): string {
  if (place.page === 'activity') return place.tab === 'traffic' ? 'home' : (place.tab ?? 'connections')
  if (place.page === 'rules') return place.tab === 'sets' ? 'resources' : (place.tab === 'custom' || place.tab === 'apps') ? 'home' : 'rules'
  if (place.page === 'profiles') return samePlace(place, resolveTarget('profiles')) ? 'profiles' : 'home'
  if (place.page === 'diagnostics') return 'home'
  return place.page
}

const PLACES_KEY = 'billow.places'

/** The last place and the last tab of each page. Diagnostics always starts at troubleshooting. */
export interface SavedPlaces {
  last: Place | null
  tabs: Partial<Pick<PageTabs, 'profiles' | 'rules' | 'activity'>>
}

export function readPlaces(): SavedPlaces {
  try {
    const raw = JSON.parse(localStorage.getItem(PLACES_KEY) ?? '{}') as { last?: Place; tabs?: Record<string, unknown> } | null
    const tabs: Record<string, unknown> = {}
    for (const page of ['profiles', 'rules', 'activity'] as const) {
      const tab = raw?.tabs?.[page]
      if (isTabOf(page, tab)) tabs[page] = tab
    }
    return { last: raw?.last && isPage(raw.last.page) ? resolveTarget(raw.last) : null, tabs }
  } catch {
    return { last: null, tabs: {} }
  }
}

export function rememberPlaces(places: SavedPlaces) {
  try {
    localStorage.setItem(PLACES_KEY, JSON.stringify(places))
  } catch {
    /* storage unavailable */
  }
}

/** Marks a start entry that comes from a `billow://open/<page>` link (`PageLinkInbox` in lib.rs). */
const LINKED_ENTRY = 'open:'

/**
 * Where to start. A linked page is opened as asked, also when it is Home, which
 * otherwise stands for places the backend has no name for. Next the backend entry
 * wins, because the tray or an older version may have written it since; the local
 * place says exactly where when both agree.
 */
export function startPlace(entry: string | null | undefined, saved: SavedPlaces): Place {
  if (entry?.startsWith(LINKED_ENTRY)) return resolveTarget(entry.slice(LINKED_ENTRY.length))
  return saved.last && entryOf(saved.last) === entry ? saved.last : resolveTarget(entry)
}

// ── State of a tab while another tab of the same page is open ──

type TabMemory = Map<string, Record<string, unknown>>
const TAB_MEMORY: InjectionKey<TabMemory> = Symbol('tab-memory')

/** Call in a page with tabs: what its tabs keep with `useTabMemory` lives as long as the page. */
export function provideTabMemory() {
  provide(TAB_MEMORY, new Map())
}

/**
 * Keep the given refs (search text, filters, sorting) while the user looks at
 * another tab. Call it right after the refs are created. Outside a page that
 * provides the memory it does nothing.
 */
export function useTabMemory(key: string, state: Record<string, Ref>) {
  const memory = inject(TAB_MEMORY, null)
  if (!memory) return
  for (const [name, value] of Object.entries(memory.get(key) ?? {})) {
    if (state[name]) state[name].value = value
  }
  onBeforeUnmount(() => {
    memory.set(key, Object.fromEntries(Object.entries(state).map(([name, item]) => [name, item.value])))
  })
}

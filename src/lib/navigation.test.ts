import { afterEach, describe, expect, it } from 'vitest'
import {
  entryOf,
  inReturnTarget,
  PAGE_TABS,
  PAGES,
  placeKey,
  readPlaces,
  rememberPlaces,
  resolveTarget,
  samePlace,
  SHORTCUT_PAGES,
  startPlace,
  type PageId,
  type Place,
  type TabbedPage,
} from './navigation'

afterEach(() => localStorage.clear())

/** Every place of the app: each tab of the tabbed pages, and the other pages. */
const PLACES: Place[] = PAGES.flatMap(({ id }) =>
  id in PAGE_TABS ? PAGE_TABS[id as TabbedPage].map((tab) => ({ page: id, tab })) : [{ page: id }],
)
/** The page names `resolve_entry` accepts in src-tauri/src/shell.rs. */
const BACKEND_ENTRIES = ['home', 'proxies', 'profiles', 'connections', 'rules', 'resources', 'logs', 'settings', 'apps']

describe('navigation places', () => {
  it('groups the sidebar into five main pages and two at the bottom, with four phone tabs', () => {
    const ids = (group: string | null) => PAGES.filter((page) => page.group === group).map((page) => page.id)
    expect(ids('main')).toEqual(['home', 'proxies', 'profiles', 'rules', 'activity'])
    expect(ids('foot')).toEqual(['diagnostics', 'settings'])
    expect(PAGES.filter((page) => page.mobile).map((page) => page.id)).toEqual(['home', 'proxies', 'profiles', 'settings'])
    expect(SHORTCUT_PAGES).toEqual(['home', 'proxies', 'profiles', 'rules', 'activity', 'diagnostics'])
  })

  it.each([
    ['nodes', { page: 'proxies' }],
    ['connections', { page: 'activity', tab: 'connections' }],
    ['logs', { page: 'activity', tab: 'logs' }],
    ['traffic', { page: 'activity', tab: 'traffic' }],
    ['resources', { page: 'rules', tab: 'sets' }],
    ['proxy-providers', { page: 'profiles', tab: 'providers' }],
    ['rule-providers', { page: 'rules', tab: 'sets' }],
    ['troubleshooting', { page: 'diagnostics', tab: 'troubleshooting' }],
  ])('maps the former name %s to its new place', (name, place) => {
    expect(resolveTarget(name)).toEqual(place)
  })

  it('opens the first tab when the tab is missing or unknown, and Home for anything unknown', () => {
    expect(resolveTarget('activity')).toEqual({ page: 'activity', tab: 'connections' })
    expect(resolveTarget({ page: 'rules', tab: 'logs' })).toEqual({ page: 'rules', tab: 'running' })
    expect(resolveTarget({ page: 'home', tab: 'logs' })).toEqual({ page: 'home' })
    for (const target of ['nope', '', 'toString', '__proto__', null, undefined, { page: 'nope' as PageId }]) {
      expect(resolveTarget(target)).toEqual({ page: 'home' })
    }
  })

  it('hands out a fresh place, so a caller cannot change the mapping', () => {
    resolveTarget('logs').tab = 'traffic'
    expect(resolveTarget('logs')).toEqual({ page: 'activity', tab: 'logs' })
  })

  it('gives every place its own key', () => {
    expect(new Set(PLACES.map(placeKey)).size).toBe(PLACES.length)
    expect(samePlace({ page: 'activity', tab: 'logs' }, { page: 'activity', tab: 'traffic' })).toBe(false)
  })

  it('counts both set tabs as the resources return target and keeps them apart from the rule list', () => {
    expect(inReturnTarget('resources', resolveTarget('proxy-providers'))).toBe(true)
    expect(inReturnTarget('resources', resolveTarget('rule-providers'))).toBe(true)
    expect(inReturnTarget('resources', resolveTarget('rules'))).toBe(false)
    expect(inReturnTarget('rules', resolveTarget('rule-providers'))).toBe(false)
    expect(inReturnTarget('rules', { page: 'rules', tab: 'custom' })).toBe(true)
  })
})

describe('last place', () => {
  it('only writes entries the backend knows', () => {
    for (const place of PLACES) expect(BACKEND_ENTRIES).toContain(entryOf(place))
  })

  it.each(PLACES.map((place) => [placeKey(place), place] as const))('starts again at %s', (_key, place) => {
    rememberPlaces({ last: place, tabs: {} })
    expect(startPlace(entryOf(place), readPlaces())).toEqual(place)
  })

  it('follows the backend entry when the tray or an older version changed it since', () => {
    const saved = { last: resolveTarget('traffic'), tabs: {} }
    expect(startPlace('logs', saved)).toEqual({ page: 'activity', tab: 'logs' })
    expect(startPlace('connections', { last: null, tabs: {} })).toEqual({ page: 'activity', tab: 'connections' })
    expect(startPlace(null, { last: null, tabs: {} })).toEqual({ page: 'home' })
  })

  it('opens a linked page as asked, whatever place was open last', () => {
    const saved = { last: resolveTarget('diagnostics'), tabs: {} }
    expect(startPlace('home', saved)).toEqual({ page: 'diagnostics', tab: 'troubleshooting' })
    expect(startPlace('open:home', saved)).toEqual({ page: 'home' })
    expect(startPlace('open:profiles', saved)).toEqual({ page: 'profiles', tab: 'subscriptions' })
    expect(startPlace('open:nope', saved)).toEqual({ page: 'home' })
  })

  it('opens the rule list for the tray, whatever tab was open last', () => {
    for (const tab of ['custom', 'sets'] as const) {
      expect(entryOf({ page: 'rules', tab })).not.toBe('rules')
      expect(startPlace('rules', { last: { page: 'rules', tab }, tabs: { rules: tab } })).toEqual(resolveTarget('rules'))
    }
  })

  it('opens the page the tray names, whatever place was open last', () => {
    for (const entry of ['profiles', 'proxies', 'rules', 'connections', 'logs', 'settings']) {
      for (const last of PLACES) expect(startPlace(entry, { last, tabs: {} })).toEqual(resolveTarget(entry))
    }
  })

  it('ignores damaged or outdated saved places', () => {
    localStorage.setItem('billow.places', '{broken')
    expect(readPlaces()).toEqual({ last: null, tabs: {} })
    localStorage.setItem('billow.places', 'null')
    expect(readPlaces()).toEqual({ last: null, tabs: {} })
    localStorage.setItem('billow.places', JSON.stringify({ last: { page: 'gone' }, tabs: { rules: 'gone', activity: 'logs', diagnostics: 'exit-ip' } }))
    expect(readPlaces()).toEqual({ last: null, tabs: { activity: 'logs' } })
  })
})

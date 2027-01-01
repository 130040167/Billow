import { afterEach, describe, expect, it } from 'vitest'
import {
  entryOf,
  PAGE_TABS,
  PAGES,
  readPlaces,
  resolveTarget,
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

  it('opens the first tab when the tab is missing or unknown, and Home for anything unknown', () => {
    expect(resolveTarget('activity')).toEqual({ page: 'activity', tab: 'connections' })
    expect(resolveTarget({ page: 'rules', tab: 'logs' })).toEqual({ page: 'rules', tab: 'running' })
    expect(resolveTarget({ page: 'rules', tab: 'apps' })).toEqual({ page: 'rules', tab: 'apps' })
    expect(resolveTarget({ page: 'home', tab: 'logs' })).toEqual({ page: 'home' })
    for (const target of ['nope', '', 'toString', '__proto__', null, undefined, { page: 'nope' as PageId }]) {
      expect(resolveTarget(target)).toEqual({ page: 'home' })
    }
  })

  it('keeps the top-level primary navigation strictly lean with zero new pages and adds Rules › Apps (R1, R3)', () => {
    expect(PAGES.map((p) => p.id)).toEqual([
      'home',
      'proxies',
      'profiles',
      'rules',
      'activity',
      'diagnostics',
      'settings',
      'apps',
    ])
    expect(PAGE_TABS.rules).toEqual(['running', 'custom', 'apps', 'sets'])
  })
})

describe('last place', () => {
  it('only writes entries the backend knows', () => {
    for (const place of PLACES) expect(BACKEND_ENTRIES).toContain(entryOf(place))
  })

  it('follows the backend entry when the tray or an older version changed it since', () => {
    const saved = { last: resolveTarget('traffic'), tabs: {} }
    expect(startPlace('logs', saved)).toEqual({ page: 'activity', tab: 'logs' })
    expect(startPlace('connections', { last: null, tabs: {} })).toEqual({ page: 'activity', tab: 'connections' })
    expect(startPlace(null, { last: null, tabs: {} })).toEqual({ page: 'home' })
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

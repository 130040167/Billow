import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { DOMWrapper, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import App from '../App.vue'
import { createDemoBackend } from '../lib/demo'
import { PAGES, resolveTarget, type NavTarget } from '../lib/navigation'
import type { Store } from '../lib/store'
import { openPlace } from '../lib/testing'

const mounted: VueWrapper[] = []

async function settle(ms: number) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function mountApp(options: Parameters<typeof createDemoBackend>[0] = {}, width = 1200, backend = createDemoBackend(options)) {
  vi.useFakeTimers()
  const wrapper = mount(App, { props: { backend, width }, attachTo: document.body })
  mounted.push(wrapper)
  await settle(50)
  return { wrapper, backend, store: (wrapper.vm as unknown as { store: Store }).store }
}

async function goBack() {
  window.history.back()
  await settle(30)
}

const tab = (wrapper: VueWrapper, id: string) => wrapper.get(`[data-testid="page-tab-${id}"]`)
const inputValue = (wrapper: VueWrapper, id: string) => (wrapper.get(`[data-testid="${id}"]`).element as HTMLInputElement).value

beforeEach(() => localStorage.clear())
afterEach(() => {
  vi.restoreAllMocks()
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  localStorage.clear()
  vi.useRealTimers()
})

describe('activity page', () => {
  it('holds connections, logs and traffic stats, and keeps the search of each tab', async () => {
    const { wrapper, store } = await mountApp()
    void store.connect()
    await settle(1500)
    await openPlace(wrapper, 'connections')
    await settle(200)
    await wrapper.get('[data-testid="connection-search"]').setValue('github')

    await tab(wrapper, 'logs').trigger('click')
    await settle(200)
    expect(wrapper.find('[data-testid="connection-search"]').exists()).toBe(false)
    const logSearch = wrapper.get('.main [data-page-search]')
    await logSearch.setValue('started')

    await tab(wrapper, 'traffic').trigger('click')
    await vi.dynamicImportSettled()
    await settle(200)
    expect(wrapper.find('.main [data-testid="traffic-stats"]').exists()).toBe(true)
    expect(new DOMWrapper(document.body).find('.modal').exists()).toBe(false)

    await tab(wrapper, 'connections').trigger('click')
    await settle(200)
    expect(inputValue(wrapper, 'connection-search')).toBe('github')
    await tab(wrapper, 'logs').trigger('click')
    await settle(200)
    expect((wrapper.get('.main [data-page-search]').element as HTMLInputElement).value).toBe('started')
  })

  it('finds open connections from a log line even when the list was left on closed ones', async () => {
    const { wrapper, store } = await mountApp()
    void store.connect()
    await settle(1500)
    await openPlace(wrapper, 'connections')
    await settle(200)
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await wrapper.get('[data-testid="connection-tab"] [data-value="closed"]').trigger('click')
    await flushPromises()
    await tab(wrapper, 'logs').trigger('click')
    await settle(200)

    // The demo drops connections at random on each refresh, which could take the only one to this host.
    vi.spyOn(Math, 'random').mockReturnValue(0.5)
    const host = store.snapshot.value.connections[0]!.host
    store.openConnectionSearch(host)
    await settle(200)
    expect(store.isAt('connections')).toBe(true)
    expect(inputValue(wrapper, 'connection-search')).toBe(host)
    expect(wrapper.get('[data-testid="connection-tab"] [aria-checked="true"]').attributes('data-value')).toBe('active')
    const rows = wrapper.findAll('[data-testid="connection-row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.every((row) => row.text().includes(host))).toBe(true)
  })

  it('keeps one header: each tab puts its own search and actions beside the tabs', async () => {
    const { wrapper } = await mountApp()
    const tools = () => wrapper.get('.page-header .activity-tools')
    await openPlace(wrapper, 'connections')
    await settle(200)
    expect(wrapper.findAll('.main h1')).toHaveLength(1)
    await tab(wrapper, 'logs').trigger('click')
    await settle(200)
    expect(tools().find('[data-testid="page-toolbar-more"]').exists()).toBe(true)
    expect(wrapper.findAll('.main h1')).toHaveLength(1)
    await tab(wrapper, 'traffic').trigger('click')
    await vi.dynamicImportSettled()
    await settle(200)
    expect(tools().find('[data-page-search]').exists()).toBe(false)
    expect(wrapper.findAll('.main h1')).toHaveLength(1)
  })

  it('comes back from another page on the tab it was left on', async () => {
    const { wrapper, store } = await mountApp()
    await openPlace(wrapper, 'logs')
    await wrapper.get('.sidebar [data-page="proxies"]').trigger('click')
    await flushPromises()
    await wrapper.get('.sidebar [data-page="activity"]').trigger('click')
    await flushPromises()
    expect(store.isAt('logs')).toBe(true)
    expect(tab(wrapper, 'logs').attributes('aria-selected')).toBe('true')
  })

  it('leaves the page on Back after choosing tabs, but undoes a jump between tabs', async () => {
    const { wrapper, store } = await mountApp()
    await openPlace(wrapper, 'connections')
    await tab(wrapper, 'logs').trigger('click')
    await flushPromises()
    await goBack()
    expect(store.page.value).toBe('home')

    store.go('connections')
    await flushPromises()
    store.openLogSearch('api.github.com')
    await flushPromises()
    expect(store.isAt('logs')).toBe(true)
    expect((wrapper.get('.main [data-page-search]').element as HTMLInputElement).value).toBe('api.github.com')
    await goBack()
    expect(store.isAt('connections')).toBe(true)
    await goBack()
    expect(store.page.value).toBe('home')
  })

  it('remembers the scroll position of each tab', async () => {
    const { wrapper } = await mountApp()
    const main = wrapper.get('.main').element as HTMLElement
    await openPlace(wrapper, 'connections')
    main.scrollTop = 180
    await tab(wrapper, 'logs').trigger('click')
    await flushPromises()
    expect(main.scrollTop).toBe(0)
    main.scrollTop = 60
    await tab(wrapper, 'connections').trigger('click')
    await flushPromises()
    expect(main.scrollTop).toBe(180)
  })
})

describe('leave guards', () => {
  it('asks every registered editor in turn before a tab or page changes', async () => {
    const { wrapper, store } = await mountApp()
    await openPlace(wrapper, 'rules')
    const asked: string[] = []
    const resume: Record<string, () => void> = {}
    const release = ['yaml', 'nodes'].map((name) =>
      store.registerLeaveGuard((proceed) => {
        asked.push(name)
        resume[name] = proceed
        return false
      }),
    )

    // Choosing a tab asks the first editor; staying there changes nothing.
    await wrapper.get('[data-testid="rules-tab-custom"]').trigger('click')
    await flushPromises()
    expect(asked).toEqual(['yaml'])
    expect(store.place.value).toEqual({ page: 'rules', tab: 'running' })

    // Changing the page asks again, and moves only after both let go.
    asked.length = 0
    await wrapper.get('.sidebar [data-page="home"]').trigger('click')
    resume.yaml!()
    await flushPromises()
    expect(asked).toEqual(['yaml', 'nodes'])
    expect(store.page.value).toBe('rules')
    resume.nodes!()
    await flushPromises()
    expect(store.page.value).toBe('home')

    release.forEach((unregister) => unregister())
    store.go('logs')
    await flushPromises()
    expect(store.isAt('logs')).toBe(true)
    expect(asked).toEqual(['yaml', 'nodes'])
  })
})

describe('former entries', () => {
  const FORMER: NavTarget[] = ['nodes', 'connections', 'logs', 'traffic', 'resources', 'proxy-providers', 'rule-providers', 'troubleshooting']

  it.each(FORMER)('the tray target %s opens its new place with content', async (target) => {
    const backend = createDemoBackend()
    let navigate!: (target: string) => void
    backend.onTrayNavigate = async (handler) => {
      navigate = handler
      return () => {}
    }
    const { wrapper, store } = await mountApp({}, 1200, backend)
    navigate(target as string)
    await vi.dynamicImportSettled()
    await settle(100)
    expect(store.place.value).toEqual(resolveTarget(target))
    expect(wrapper.get('.main .page').text()).not.toBe('')
  })

  it.each(['connections', 'logs', 'resources', 'nodes', 'rules', 'diagnostics', 'settings', 'gone', ''])(
    'starts without a blank page from the saved entry "%s"',
    async (entry) => {
      const backend = createDemoBackend()
      const shell = backend.shell.bind(backend)
      backend.shell = async () => ({ ...(await shell()), last_entry: entry })
      const { wrapper, store } = await mountApp({}, 1200, backend)
      await vi.dynamicImportSettled()
      await settle(100)
      expect(store.place.value).toEqual(resolveTarget(entry))
      expect(PAGES.map((page) => page.id)).toContain(store.page.value)
      expect(wrapper.findAll('.main h1')).toHaveLength(1)
    },
  )
})

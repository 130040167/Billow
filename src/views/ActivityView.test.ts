import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import App from '../App.vue'
import { createDemoBackend } from '../lib/demo'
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

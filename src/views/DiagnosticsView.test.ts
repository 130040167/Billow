import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import DiagnosticsView from './DiagnosticsView.vue'

const cleanups: (() => void)[] = []

async function settle(ms = 50) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function mountPage() {
  vi.useFakeTimers()
  const backend = createDemoBackend()
  const store = createStore(backend)
  store.start()
  await settle()
  const wrapper = mount(DiagnosticsView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  return { wrapper, store, backend }
}

afterEach(() => {
  cleanups.splice(0).forEach((cleanup) => cleanup())
  applyLocale('zh-CN')
  document.body.innerHTML = ''
  localStorage.clear()
  vi.restoreAllMocks()
  vi.useRealTimers()
})

describe('Diagnostics page on desktop (R2, R7)', () => {

  it('opens the tool a link names and leaves the page on troubleshooting', async () => {
    const { store } = await mountPage()
    store.setTab('diagnostics', 'dns-query')
    await flushPromises()
    expect(store.dnsQueryOpen.value).toBe(true)
    expect(store.tabs.diagnostics).toBe('troubleshooting')
  })

  it('keeps one main button: connecting while offline, then the check, then the way out of a found cause', async () => {
    const { wrapper, store, backend } = await mountPage()
    await vi.dynamicImportSettled()
    await flushPromises()
    const main = () => wrapper.findAll('.btn.primary').map((button) => button.attributes('data-testid'))
    expect(main()).toEqual(['trouble-connect'])
    void store.connect()
    await settle(1500)
    expect(main()).toEqual(['trouble-start'])
    vi.spyOn(backend, 'dnsQuery').mockRejectedValue(new Error('timeout'))
    vi.spyOn(backend, 'exitIp').mockResolvedValue({ ip: '192.0.2.7', region: '', isp: '', service: '', time_ms: 0 })
    vi.spyOn(backend, 'serviceProbe').mockResolvedValue([])
    await wrapper.get('[data-testid="trouble-start"]').trigger('click')
    await settle(500)
    expect(wrapper.get('[data-testid="trouble-conclusion"]').text()).toContain('连接有问题')
    expect((wrapper.get('[data-testid="trouble-details"]').element as HTMLDetailsElement).open).toBe(false)
    expect(main()).toEqual(['trouble-dns'])
  })
})

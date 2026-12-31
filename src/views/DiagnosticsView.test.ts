import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from '../App.vue'
import BandwidthTestDialog from '../components/BandwidthTestDialog.vue'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE, type Store } from '../lib/store'
import DiagnosticsView from './DiagnosticsView.vue'

const cleanups: (() => void)[] = []

async function settle(ms = 50) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function mountApp(width = 1200) {
  vi.useFakeTimers()
  const backend = createDemoBackend()
  const wrapper = mount(App, { props: { backend, width }, attachTo: document.body })
  cleanups.push(() => wrapper.unmount())
  await settle()
  const store = (wrapper.vm as unknown as { store: Store }).store
  const resize = async (next: number) => {
    await wrapper.setProps({ width: next })
    window.dispatchEvent(new Event('resize'))
    await flushPromises()
  }
  return { wrapper, store, backend, resize }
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

const TOOLS = ['dns-query', 'exit-ip', 'service-check', 'leak-test', 'bandwidth-test']

describe('Diagnostics page on desktop (R2, R7)', () => {
  it('opens from the foot of the sidebar without a standalone desktop apps item, expanded or collapsed', async () => {
    const { wrapper, store } = await mountApp()
    const entries = wrapper.findAll('.nav-foot [data-page]').map((item) => item.attributes('data-page'))
    expect(entries).toEqual(['diagnostics', 'settings'])
    await wrapper.get('[data-testid="sidebar-toggle"]').trigger('click')
    const entry = wrapper.get('.sidebar [data-page="diagnostics"]')
    expect(entry.attributes('aria-label')).toBe('诊断')
    await entry.trigger('click')
    await flushPromises()
    expect(store.page.value).toBe('diagnostics')
    expect(wrapper.get('.main h1').text()).toBe('诊断')
    expect(wrapper.get('.sidebar [aria-current="page"]').attributes('data-page')).toBe('diagnostics')
  })

  it('is reachable from the command palette', async () => {
    const { wrapper, store } = await mountApp()
    await wrapper.get('[data-testid="open-palette"]').trigger('click')
    await flushPromises()
    document.body.querySelector<HTMLElement>('[data-command="page:diagnostics"]')!.click()
    await flushPromises()
    expect(store.page.value).toBe('diagnostics')
  })

  it('troubleshoots on the page and lists the other tools below, each opening as a dialog (R8)', async () => {
    const { wrapper, store } = await mountPage()
    await vi.dynamicImportSettled()
    await flushPromises()
    expect(wrapper.findAll('.grouped-list').map((group) => group.attributes('data-testid'))).toEqual(['diagnostics-troubleshooting', 'tool-grid'])
    expect(wrapper.get('[data-testid="diagnostics-troubleshooting"]').find('[data-testid="troubleshooting"]').exists()).toBe(true)
    expect(wrapper.find('[role="tab"]').exists()).toBe(false)
    expect(document.body.querySelector('.modal')).toBeNull()
    expect(wrapper.findAll('[data-testid="tool-grid"] [data-tool]').map((row) => row.attributes('data-tool'))).toEqual(TOOLS)

    const select = (id: string) => wrapper.get(`[data-testid="tool-${id}"] button`).trigger('click')
    // Offline, DNS lookups still work in part; the rest is greyed out and the answer above says why, once.
    const off = () => TOOLS.filter((id) => wrapper.get(`[data-testid="tool-${id}"] button`).attributes('disabled') !== undefined)
    expect(off()).toEqual(['exit-ip', 'service-check', 'leak-test', 'bandwidth-test'])
    expect(wrapper.text().match(/先连接|未连接|连接后/g)).toEqual(['先连接'])
    await select('dns-query')
    expect(store.dnsQueryOpen.value).toBe(true)
    void store.connect()
    await settle(1500)
    expect(off()).toEqual([])
    await select('exit-ip')
    expect(store.exitIpSheetOpen.value).toBe(true)
    await select('service-check')
    expect(store.networkCheck.value?.tab).toBe('services')
    await select('leak-test')
    expect(store.networkCheck.value?.tab).toBe('leak')
    await select('bandwidth-test')
    expect(store.bandwidthTestRequest.value).not.toBeNull()
  })

  it('opens the tool a link names and leaves the page on troubleshooting', async () => {
    const { store } = await mountPage()
    store.setTab('diagnostics', 'dns-query')
    await flushPromises()
    expect(store.dnsQueryOpen.value).toBe(true)
    expect(store.tabs.diagnostics).toBe('troubleshooting')
  })

  it('opens troubleshooting from the sidebar without starting checks', async () => {
    const { wrapper, store, backend } = await mountApp()
    const probes = (['dnsQuery', 'serviceProbe'] as const).map((name) => vi.spyOn(backend, name))
    await wrapper.get('.sidebar [data-page="diagnostics"]').trigger('click')
    await vi.dynamicImportSettled()
    await flushPromises()
    expect(store.troubleshootingRequest.value).toBeNull()
    expect(document.querySelector('[data-testid="troubleshooting"]')).not.toBeNull()
    for (const probe of probes) expect(probe).not.toHaveBeenCalled()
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

  it('shows the speed test that just finished in its row, keeps its age current and marks it after a node switch', async () => {
    const { wrapper, store, backend } = await mountPage()
    void store.connect()
    await settle(1500)
    const requests = (['bandwidthTest', 'serviceProbe', 'exitIp'] as const).map((name) => vi.spyOn(backend, name))
    await settle(1000)
    for (const request of requests) expect(request).not.toHaveBeenCalled()

    store.openBandwidthTest({ start: true })
    const dialog = mount(BandwidthTestDialog, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => dialog.unmount())
    await settle(1500)
    const bwBtn = () => wrapper.get('[data-testid="tool-bandwidth-test"]').text().replace(/\u00a0/g, ' ')
    expect(bwBtn()).toMatch(/↓ [\d.,]+ ↑ [\d.,]+ Mbps · 刚刚/)
    await settle(3 * 60_000)
    expect(bwBtn()).toContain('3 分钟前')
    // A last result stays open to look at after disconnecting.
    void store.disconnect()
    await settle(1500)
    expect(wrapper.get('[data-testid="tool-bandwidth-test"] button').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-testid="tool-leak-test"] button').attributes('disabled')).toBeDefined()
    void store.connect()
    await settle(1500)
    void store.selectNode('节点选择', '日本 01')
    await settle(800)
    expect(bwBtn()).toContain('可能已过期')
  })

  it('shows the last exit IP with its age and drops both with the connection (R8)', async () => {
    const { wrapper, store } = await mountPage()
    void store.connect()
    await settle(1500)
    store.openExitIpSheet()
    await settle(1500)
    const recent = () => wrapper.get('[data-testid="tool-exit-ip-recent"]').text().replace(/\u00a0/g, ' ')
    expect(recent()).toBe('203.0.113.42 · 刚刚')
    await settle(3 * 60_000)
    expect(recent()).toBe('203.0.113.42 · 3 分钟前')
    void store.disconnect()
    await settle(1500)
    expect(recent()).toBe('当前出口与归属地')
  })
})

describe('Diagnostics across the phone breakpoint (R2)', () => {
  it('stays the same page when the window narrows, with troubleshooting on top and the other tools below', async () => {
    const { wrapper, store, resize } = await mountApp()
    store.openPage('settings')
    await flushPromises()
    store.openPage('diagnostics')
    await flushPromises()

    await resize(390)
    await vi.dynamicImportSettled()
    await flushPromises()
    expect(store.page.value).toBe('diagnostics')
    expect(wrapper.get('.back-bar-title').text()).toBe('诊断')
    expect(wrapper.find('[data-testid="troubleshooting"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-testid="tool-grid"] [data-tool]').map((row) => row.attributes('data-tool'))).toEqual(TOOLS)
    expect(wrapper.findAll('.tabbar [data-page]').map((tab) => tab.attributes('data-page'))).toEqual(['home', 'proxies', 'profiles', 'settings'])
    expect(wrapper.get('.tabbar [aria-current="page"]').attributes('data-page')).toBe('settings')

    await resize(1200)
    expect(store.page.value).toBe('diagnostics')
    expect(wrapper.findAll('[data-testid="tool-grid"] [data-tool]').map((row) => row.attributes('data-tool'))).toEqual(TOOLS)

    // Narrow again: back leads to the settings list it was opened from.
    await resize(390)
    await wrapper.get('[data-testid="page-back"]').trigger('click')
    await flushPromises()
    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('home')
    // And from there to where Settings was opened, not to Diagnostics again.
    window.dispatchEvent(new PopStateEvent('popstate'))
    await flushPromises()
    expect(store.page.value).toBe('home')
  })

  it('leaves other pages and settings where they are', async () => {
    const { store, resize } = await mountApp()
    for (const target of ['home', 'logs'] as const) {
      store.go(target)
      await flushPromises()
      await resize(390)
      expect(store.isAt(target)).toBe(true)
      await resize(1200)
      expect(store.isAt(target)).toBe(true)
    }
    store.openSettings('network')
    await flushPromises()
    await resize(390)
    await resize(1200)
    expect([store.page.value, store.settingsTab.value]).toEqual(['settings', 'network'])
  })

  it('opens with its shortcut in a narrow window and remembers where it came from', async () => {
    const { wrapper, store } = await mountApp(640)
    store.go('proxies')
    await flushPromises()
    document.dispatchEvent(new KeyboardEvent('keydown', { key: '6', ctrlKey: true, bubbles: true, cancelable: true }))
    await flushPromises()
    expect(store.page.value).toBe('diagnostics')
    expect(wrapper.find('[data-testid="tool-grid"]').exists()).toBe(true)
    window.dispatchEvent(new PopStateEvent('popstate'))
    await flushPromises()
    expect(store.page.value).toBe('proxies')
  })
})

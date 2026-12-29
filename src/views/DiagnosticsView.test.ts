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

const TOOLS = ['troubleshoot', 'dns-query', 'exit-ip', 'service-check', 'leak-test', 'bandwidth-test']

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

  it('embeds all six tools inline in the desktop workbench (R7)', async () => {
    const { wrapper, store } = await mountPage()
    expect(wrapper.find('[data-testid="diagnostics-workbench"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-testid="tool-grid"] button').map((row) => row.attributes('data-testid'))).toEqual(
      TOOLS.map((id) => `tool-${id}`),
    )
    // Default tool is inline troubleshooting without popping a modal.
    await vi.dynamicImportSettled()
    await flushPromises()
    expect(wrapper.find('[data-testid="troubleshooting"]').exists()).toBe(true)
    expect(document.body.querySelector('.modal')).toBeNull()

    void store.connect()
    await settle(1500)
    const select = async (id: string) => {
      await wrapper.get(`[data-testid="tool-${id}"]`).trigger('click')
      await vi.dynamicImportSettled()
      await flushPromises()
    }
    await select('dns-query')
    expect(wrapper.find('[data-testid="dns-query-form"]').exists()).toBe(true)
    expect(store.dnsQueryOpen.value).toBe(false)

    await select('exit-ip')
    expect(wrapper.find('[data-testid="exit-ip-sheet"]').exists()).toBe(true)
    expect(store.exitIpSheetOpen.value).toBe(false)

    await select('service-check')
    expect(wrapper.find('[data-testid="network-check-services"]').exists()).toBe(true)

    await select('leak-test')
    expect(wrapper.find('[data-testid="network-check-leak"]').exists()).toBe(true)

    await select('bandwidth-test')
    expect(wrapper.find('[data-testid="bandwidth-test-dialog"]').exists()).toBe(true)
  })

  it('opens the shared troubleshooting panel from Diagnostics without starting checks', async () => {
    const { wrapper, store } = await mountApp()
    await wrapper.get('.sidebar [data-page="diagnostics"]').trigger('click')
    await wrapper.get('[data-testid="tool-troubleshoot"]').trigger('click')
    await vi.dynamicImportSettled()
    await flushPromises()
    expect(store.troubleshootingRequest.value).toBeNull()
    expect(document.querySelector('[data-testid="troubleshooting"]')).not.toBeNull()
  })

  it('shows the speed test that just finished in the rail, keeps its age current and marks it after a node switch', async () => {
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
    void store.selectNode('节点选择', '日本 01')
    await settle(800)
    expect(bwBtn()).toContain('可能已过期')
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
    expect(wrapper.findAll('[data-testid="tool-grid"] [data-tool]').map((row) => row.attributes('data-tool'))).toEqual(TOOLS.slice(1))
    expect(wrapper.findAll('.tabbar [data-page]').map((tab) => tab.attributes('data-page'))).toEqual(['home', 'proxies', 'profiles', 'settings'])
    expect(wrapper.get('.tabbar [aria-current="page"]').attributes('data-page')).toBe('settings')

    await resize(1200)
    expect(store.page.value).toBe('diagnostics')
    expect(wrapper.find('[data-testid="diagnostics-workbench"]').exists()).toBe(true)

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

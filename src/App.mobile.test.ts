import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from './App.vue'
import { createDemoBackend } from './lib/demo'
import type { Store } from './lib/store'
import { emptySnapshot, type Snapshot } from './lib/types'

// Phone layout regressions: grouped settings, one-row tool headers and readable fact lines.

async function settle(ms = 1000) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

const mounted: { unmount: () => void }[] = []

async function mountPhone(options: Parameters<typeof createDemoBackend>[0] = {}) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const wrapper = mount(App, { props: { backend, width: 390 }, attachTo: document.body })
  mounted.push(wrapper)
  await settle(50)
  return { wrapper, backend }
}

type Wrapper = Awaited<ReturnType<typeof mountPhone>>['wrapper']

function storeOf(wrapper: Wrapper) {
  return (wrapper.vm as unknown as { store: Store }).store
}

async function connect(wrapper: Wrapper) {
  await wrapper.find('[data-testid="power"]').trigger('click')
  await settle(1500)
}

afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  localStorage.clear()
  vi.useRealTimers()
})

describe('phone layout', () => {

  it('uses the same destination for an iOS edge swipe and the visible back button', async () => {
    const { wrapper } = await mountPhone({ os: 'ios' })
    const store = storeOf(wrapper)
    const back = async () => {
      window.dispatchEvent(new Event('billow-ios-back'))
      await flushPromises()
    }
    store.go('profiles')
    await flushPromises()
    store.go('resources')
    await flushPromises()
    await wrapper.get('[data-testid="page-back"]').trigger('click')
    const buttonDestination = store.page.value
    expect(buttonDestination).toBe('profiles')
    store.go('resources')
    await flushPromises()
    store.adding.value = true
    await flushPromises()
    await back()
    expect(store.adding.value).toBe(false)
    expect(store.isAt('resources')).toBe(true)
    await back()
    expect(store.page.value).toBe(buttonDestination)

    store.go('settings')
    await flushPromises()
    await wrapper.get('[data-testid="open-kernel"]').trigger('click')
    await back()
    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('home')
  })

  it('starts and stops the embedded Rust VPN from the iOS home screen', async () => {
    const { wrapper, backend } = await mountPhone({ os: 'ios' })
    expect(document.documentElement.hasAttribute('data-ios-compact')).toBe(true)
    let connected = false
    const processConnect = vi.spyOn(backend, 'connect')
    const processDisconnect = vi.spyOn(backend, 'disconnect')
    vi.spyOn(backend, 'iosSelected').mockResolvedValue('rust')
    const prepare = vi.spyOn(backend, 'iosPrepareActive')
      .mockResolvedValue({ version: 'active-profile', engines: ['rust'], files: 1 })
    const vpnConnect = vi.spyOn(backend, 'iosConnect').mockImplementation(async () => { connected = true })
    const vpnDisconnect = vi.spyOn(backend, 'iosDisconnect').mockImplementation(async () => { connected = false })
    vi.spyOn(backend, 'iosEngines').mockImplementation(async () => [{
      engine: 'rust', installed: true, connected, version: 'active-profile', engineVersion: '0.1.3', lastError: null,
    }])

    await connect(wrapper)
    expect(prepare).toHaveBeenCalledWith(undefined, 'rust')
    expect(vpnConnect).toHaveBeenCalledWith('rust', 'active-profile')
    expect(processConnect).not.toHaveBeenCalled()
    expect(wrapper.get('[data-testid="status"]').text()).toBe('已连接')
    expect(wrapper.find('[data-testid="takeover-card"]').exists()).toBe(false)

    const store = storeOf(wrapper)
    expect(store.snapshot.value).toMatchObject({ connected: true, kernel_running: true, vpn: true, running_engine: 'rust' })
    for (const page of ['proxies', 'connections', 'resources'] as const) {
      store.go(page)
      await settle(50)
      expect(wrapper.text()).not.toContain('立即连接')
    }
    store.go('home')
    await settle(50)

    await connect(wrapper)
    expect(vpnDisconnect).toHaveBeenCalledOnce()
    expect(processDisconnect).not.toHaveBeenCalled()
    expect(wrapper.get('[data-testid="status"]').text()).toBe('未连接')

    prepare.mockRejectedValueOnce({ code: 3, domain: 'app.billow.client.ios_vpn', message: 'App Group unavailable' })
    await connect(wrapper)
    expect(wrapper.get('[data-testid="home-failure"]').text()).toContain('App Group unavailable')
    expect(vpnConnect).toHaveBeenCalledTimes(1)
  })

  it('opens an existing iOS VPN session and reloads rules when its controller becomes ready', async () => {
    vi.useFakeTimers()
    const backend = createDemoBackend({ os: 'ios' })
    let packet: Snapshot = { ...emptySnapshot(), platform: 'ios', connected: true, kernel_running: true, vpn: true,
      engine: 'rust', running_engine: 'rust', packet_session_state: 'connected', packet_controller_ready: false, ios_engines: [] }
    vi.spyOn(backend, 'state').mockImplementation(async () => packet)
    const rules = vi.spyOn(backend, 'rules').mockResolvedValue({ rules: [], error: null, disabled: [] })
    const connect = vi.spyOn(backend, 'iosConnect')
    const wrapper = mount(App, { props: { backend, width: 390 }, attachTo: document.body })
    mounted.push(wrapper)
    await settle(50)
    const store = storeOf(wrapper)
    expect(store.connected.value).toBe(true)
    store.go('rules')
    await flushPromises()
    expect(rules).not.toHaveBeenCalled()
    packet = { ...packet, packet_controller_ready: true }
    window.dispatchEvent(new Event('billow-ios-vpn-status'))
    await settle(10)
    expect(rules).toHaveBeenCalledTimes(1)
    expect(connect).not.toHaveBeenCalled()
    expect(wrapper.text()).not.toContain('内核没有运行')
  })

  it('syncs iOS VPN state immediately on native VPN status and foreground events', async () => {
    const postMessage = vi.fn()
    window.webkit = { messageHandlers: { billowNative: { postMessage } } }
    try {
      const { wrapper, backend } = await mountPhone({ os: 'ios' })
      const store = storeOf(wrapper)
      expect(document.documentElement.hasAttribute('data-ios')).toBe(true)
      expect(document.documentElement.hasAttribute('data-ios-compact')).toBe(true)

      let connected = false
      const enginesSpy = vi.spyOn(backend, 'iosEngines').mockImplementation(async () => [{
        engine: 'rust', installed: true, connected, version: 'active-profile', engineVersion: '0.1.4', lastError: null,
      }])
      const stateSpy = vi.spyOn(backend, 'state')
      const beforeEngines = enginesSpy.mock.calls.length
      const beforeState = stateSpy.mock.calls.length

      connected = true
      window.dispatchEvent(new CustomEvent('billow-ios-vpn-status', { detail: { status: 'connected' } }))
      await flushPromises()
      expect(enginesSpy.mock.calls.length).toBeGreaterThan(beforeEngines)
      expect(stateSpy.mock.calls.length).toBeGreaterThan(beforeState)
      expect(store.connected.value).toBe(true)

      connected = false
      window.dispatchEvent(new Event('billow-ios-foreground'))
      await flushPromises()
      expect(store.connected.value).toBe(false)

      // Tab switch emits selection haptic
      postMessage.mockClear()
      await wrapper.find('.tab[data-page="proxies"]').trigger('click')
      await flushPromises()
      expect(postMessage).toHaveBeenCalledWith({ type: 'haptic', style: 'selection' })

      // Mode switch emits selection haptic
      postMessage.mockClear()
      const modePromise = store.setMode('global')
      await settle(500)
      await modePromise
      expect(postMessage).toHaveBeenCalledWith({ type: 'haptic', style: 'selection' })
    } finally {
      delete window.webkit
    }
  })

  it('pops back to Settings root or scrolls to top when re-tapping the active mobile tab', async () => {
    const { wrapper } = await mountPhone({ os: 'ios' })
    const store = storeOf(wrapper)

    // From a Settings sub-page, re-tapping the active Settings tab pops back to Settings root
    store.go('settings')
    await flushPromises()
    await wrapper.get('[data-testid="open-network"]').trigger('click')
    await flushPromises()
    expect(store.settingsTab.value).toBe('network')

    await wrapper.get('.tab[data-page="settings"]').trigger('click')
    await flushPromises()
    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('home')

    // From a tool page owned by the Settings tab, re-tapping Settings returns to Settings root
    store.go('logs')
    await flushPromises()
    await wrapper.get('.tab[data-page="settings"]').trigger('click')
    await flushPromises()
    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('home')

    // Re-tapping an already-scrolled active tab scrolls .main back to top
    const main = wrapper.get('.main').element as HTMLElement
    main.scrollTop = 320
    const scrollToSpy = vi.fn(({ top }: { top?: number }) => {
      main.scrollTop = top ?? 0
    })
    main.scrollTo = scrollToSpy as unknown as HTMLElement['scrollTo']
    await wrapper.get('.tab[data-page="settings"]').trigger('click')
    await flushPromises()
    expect(scrollToSpy).toHaveBeenCalledWith({ top: 0, behavior: 'smooth' })
    expect(main.scrollTop).toBe(0)
  })

  it('reaches connections, rules, logs and diagnostics in one tap from Home shortcuts and returns directly to Home (R7)', async () => {
    const { wrapper } = await mountPhone({ os: 'ios' })
    const store = storeOf(wrapper)

    // Shortcuts bar renders on mobile Home and keeps Settings tool entries intact.
    expect(wrapper.find('[data-testid="home-mobile-shortcuts"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="mobile-shortcut-conn-badge"]').exists()).toBe(false)

    const shortcuts = [
      { testid: 'mobile-shortcut-connections', page: 'activity', tab: 'connections', swipeBack: false },
      { testid: 'mobile-shortcut-rules', page: 'rules', tab: 'running', swipeBack: false },
      { testid: 'mobile-shortcut-logs', page: 'activity', tab: 'logs', swipeBack: false },
      { testid: 'mobile-shortcut-diagnostics', page: 'diagnostics', tab: 'troubleshooting', swipeBack: true },
    ] as const

    for (const item of shortcuts) {
      expect(store.page.value).toBe('home')
      await wrapper.get(`[data-testid="${item.testid}"]`).trigger('click')
      await vi.dynamicImportSettled()
      await settle(50)
      expect(store.place.value).toEqual({ page: item.page, tab: item.tab })
      const backBtn = wrapper.get('[data-testid="page-back"]')
      expect(backBtn.text()).toContain('首页')

      if (item.swipeBack) {
        window.dispatchEvent(new Event('billow-ios-back'))
        await flushPromises()
      } else {
        await backBtn.trigger('click')
        await flushPromises()
      }
      expect(store.page.value).toBe('home')
    }

    // Android compact layout shows the live connection count badge once connected and returns cleanly to Home.
    const android = await mountPhone({ os: 'android' })
    const androidStore = storeOf(android.wrapper)
    expect(android.wrapper.find('[data-testid="home-mobile-shortcuts"]').exists()).toBe(true)
    expect(android.wrapper.find('[data-testid="mobile-shortcut-conn-badge"]').exists()).toBe(false)
    await connect(android.wrapper)
    expect(androidStore.connected.value).toBe(true)
    expect(Number(android.wrapper.get('[data-testid="mobile-shortcut-conn-badge"]').text())).toBeGreaterThan(0)

    await android.wrapper.get('[data-testid="mobile-shortcut-rules"]').trigger('click')
    await vi.dynamicImportSettled()
    await settle(50)
    expect(androidStore.place.value).toEqual({ page: 'rules', tab: 'running' })
    expect(android.wrapper.get('[data-testid="page-back"]').text()).toContain('首页')
    await android.wrapper.get('[data-testid="page-back"]').trigger('click')
    await settle(50)
    expect(androidStore.page.value).toBe('home')
  })
})


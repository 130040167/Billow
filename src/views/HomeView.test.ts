import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import TroubleshootingPanel from '../components/TroubleshootingPanel.vue'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import HomeView from './HomeView.vue'
import ProfilesView from './ProfilesView.vue'

const cleanups: (() => void)[] = []

async function settle(ms = 800) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function mountHome(options: Parameters<typeof createDemoBackend>[0] = {}, compact = false) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const store = createStore(backend)
  const wrapper = mount(HomeView, {
    props: { compact },
    attachTo: document.body,
    global: { provide: { [STORE]: store } },
  })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  store.start()
  await settle(80)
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

describe('Home troubleshooting and subscription recovery', () => {
  it('shows a single import hint and a single action on first launch', async () => {
    const { wrapper } = await mountHome({ profiles: false })
    const welcome = wrapper.get('[data-testid="welcome"]')
    expect(welcome.findAll('p')).toHaveLength(1)
    expect(welcome.get('p').text()).toMatch(/订阅链接.*YAML/)
    expect(welcome.findAll('button').map((button) => button.text())).toEqual(['添加配置'])
  })

  it('names the profile and its usage once, without the port, while preserving custom routes and update details', async () => {
    const { wrapper, store } = await mountHome()
    const status = wrapper.get('[data-testid="home-status"]')
    expect(status.find('.card').exists()).toBe(false)
    expect(status.find('.home-takeover-sub').exists()).toBe(false)
    expect(status.get('[data-testid="toggle-tun"]').attributes('title')).toContain('虚拟网卡')
    const profile = wrapper.get('[data-testid="profile-card"]')
    expect(wrapper.find('[data-testid="copy-proxy-cmd"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('7890')
    expect(profile.get('h2').text()).toBe(store.current.value!.name)
    expect(profile.text().split(store.current.value!.name)).toHaveLength(2)
    expect(profile.get('.home-usage').text()).toMatch(/GB.*GB/)
    expect(profile.text()).not.toContain('到期')
    expect(profile.text()).not.toContain('上次成功')
    expect(profile.get('[data-testid="update-subscription"]').attributes('title')).toContain('上次成功')
    const { settings } = store.snapshot.value
    store.snapshot.value = {
      ...store.snapshot.value,
      settings: { ...settings, system_proxy: { ...settings.system_proxy, mode: 'pac' } },
    }
    await flushPromises()
    expect(status.get('.home-takeover-sub').text()).toContain('PAC')
  })

  it('opens the same checks after a failure and routes to TUN settings without switching it on', async () => {
    const { wrapper, store } = await mountHome()
    // Without a failure Home has no troubleshooting entry; the failure brings its reason and ways out.
    expect(wrapper.text()).not.toContain('连接排障')
    store.lastActionError.value = '启动失败'
    await flushPromises()
    const banner = wrapper.get('[data-testid="home-failure"]')
    expect(banner.text()).toContain('启动失败')
    expect(banner.text()).toContain('查看日志')
    await wrapper.get('[data-testid="failure-troubleshoot"]').trigger('click')
    expect(store.troubleshootingRequest.value?.start).toBe(false)
    const panel = mount(TroubleshootingPanel, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => panel.unmount())
    await flushPromises()
    expect(store.troubleshootingRequest.value).toBeNull()
    expect(document.querySelector('[data-testid="troubleshooting"]')?.textContent).toContain('均未开启')
    document.querySelector<HTMLButtonElement>('[data-testid="trouble-tun"]')!.click()
    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('tun')
    expect(store.snapshot.value.tun).toBe(false)
  })

  it('keeps the selected profile and opens its credentials from an HTTP 401 failure', async () => {
    const { wrapper, store } = await mountHome()
    const profile = store.current.value!
    store.profileUpdates[profile.id] = { state: 'failure', attemptedMs: Date.now() - 1000, reason: '断网' }
    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((item) => item.id === profile.id
        ? { ...item, updated_ms: Date.now(), failure: 'HTTP 401' } : item),
    }
    await flushPromises()
    const card = wrapper.get('[data-testid="profile-card"]')
    expect(card.text()).toContain('上次成功')
    expect(card.text()).toContain('最近尝试')
    expect(card.text()).toContain('仍在使用')
    expect(card.text()).toContain('HTTP 401')
    expect(card.text()).not.toContain('断网')
    await card.get('[data-testid="home-profile-edit"]').trigger('click')
    expect(store.page.value).toBe('profiles')
    const editor = mount(ProfilesView, { global: { provide: { [STORE]: store } } })
    cleanups.push(() => editor.unmount())
    await flushPromises()
    expect(document.querySelector<HTMLInputElement>('[data-testid="profile-edit-url"]')?.value).toBe(profile.source)
    expect(store.current.value?.id).toBe(profile.id)
  })
})

describe('HomeView switch-gated Exit IP & Traffic Stats entries (R4, T9)', () => {
  it('hides traffic stats entries while traffic_history is off and shows a single non-duplicated entry when enabled', async () => {
    const { wrapper, store } = await mountHome({ statistics: false })

    expect(store.connected.value).toBe(false)
    expect(store.app.value?.traffic_history).toBe(false)

    // Recording off + disconnected: no Home traffic stats entry.
    expect(wrapper.find('[data-testid="home-traffic-stats"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="open-traffic-stats"]').exists()).toBe(false)

    // Recording off + connected: still no topbar or chart-header stats entry.
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)
    expect(wrapper.find('[data-testid="home-traffic-stats"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="open-traffic-stats"]').exists()).toBe(false)

    // Recording on + connected: only the chart header entry renders (no topbar duplicate).
    await store.setTrafficRecording(true)
    await flushPromises()
    expect(wrapper.find('[data-testid="home-traffic-stats"]').exists()).toBe(false)
    const chartBtn = wrapper.find('[data-testid="open-traffic-stats"]')
    expect(chartBtn.exists()).toBe(true)
    await chartBtn.trigger('click')
    await flushPromises()
    expect(store.trafficStatsOpen.value).toBe(true)
    store.trafficStatsOpen.value = false
    await flushPromises()

    // Recording on + disconnected: topbar entry appears and opens the dialog.
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(800)
    expect(store.connected.value).toBe(false)
    const topBtn = wrapper.find('[data-testid="home-traffic-stats"]')
    expect(topBtn.exists()).toBe(true)
    expect(topBtn.text()).toContain('流量统计')
    expect(wrapper.find('[data-testid="open-traffic-stats"]').exists()).toBe(false)
    await topBtn.trigger('click')
    await flushPromises()
    expect(store.trafficStatsOpen.value).toBe(true)
  })

  it('keeps the Exit IP row request-free while auto_exit_ip is off and auto-queries only when enabled', async () => {
    const { wrapper, store, backend } = await mountHome({ statistics: false })
    const exitSpy = vi.spyOn(backend, 'exitIp')
    const row = () => wrapper.find('[data-testid="exit-ip-row"]')

    // Offline + auto-query off -> row stays hidden and makes no request.
    expect(store.autoExitIp.value).toBe(false)
    expect(row().exists()).toBe(false)
    expect(exitSpy).not.toHaveBeenCalled()

    // Connect with auto-query off -> still no row and zero background requests.
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)
    expect(row().exists()).toBe(false)
    await settle(800)
    expect(exitSpy).not.toHaveBeenCalled()

    // Enabling auto_exit_ip triggers the lookup while connected.
    await store.setAutoExitIp(true)
    await settle(600)
    expect(exitSpy).toHaveBeenCalledTimes(1)
    expect(row().find('[data-testid="exit-ip-value"]').text()).toBe('203.0.113.42')
    expect(row().find('[data-testid="exit-ip-stale"]').exists()).toBe(false)

    // A failed refresh keeps the previous IP and shows the reason, then recovers.
    exitSpy.mockRejectedValueOnce(new Error('出口 IP 查询超时'))
    void store.queryExitIp({ manual: false })
    await settle(600)
    expect(exitSpy).toHaveBeenCalledTimes(2)
    expect(row().find('[data-testid="exit-ip-error"]').text()).toContain('出口 IP 查询超时')
    expect(row().find('[data-testid="exit-ip-value"]').text()).toBe('203.0.113.42')
    void store.queryExitIp({ manual: false })
    await settle(600)
    expect(exitSpy).toHaveBeenCalledTimes(3)
    expect(row().find('[data-testid="exit-ip-error"]').exists()).toBe(false)

    // Disconnecting keeps the row with an offline note while auto_exit_ip stays enabled.
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(800)
    expect(store.connected.value).toBe(false)
    expect(row().find('[data-testid="exit-ip-offline"]').exists()).toBe(true)

    // Turning auto_exit_ip off hides the row again.
    await store.setAutoExitIp(false)
    await flushPromises()
    expect(row().exists()).toBe(false)
  })

  it('renders localized English labels for Exit IP and Traffic Stats when enabled', async () => {
    const { wrapper, store } = await mountHome({ systemLocale: 'en', statistics: false })
    await store.setTrafficRecording(true)
    await store.setAutoExitIp(true)
    await flushPromises()

    expect(wrapper.find('[data-testid="home-traffic-stats"]').text()).toContain('Traffic stats')
    expect(wrapper.find('[data-testid="exit-ip-row"]').text()).toContain('Exit IP')

    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.find('[data-testid="home-traffic-stats"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="open-traffic-stats"]').exists()).toBe(true)
    const row = wrapper.find('[data-testid="exit-ip-row"]')
    expect(row.exists()).toBe(true)
    expect(row.find('[data-testid="exit-ip-value"]').exists()).toBe(true)
  })
})

describe('HomeView outbound mode labels follow the language (T9)', () => {
  it('relabels the mode segmented control when the language switches', async () => {
    const { wrapper, store } = await mountHome()
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)

    const labels = () =>
      wrapper.findAll('[role="radiogroup"][aria-label] [role="radio"]').map((radio) => radio.text())
    const modeLabels = () => labels().filter((text) => ['规则', '全局', '直连', 'Rules', 'Global', 'Direct'].includes(text))
    expect(modeLabels()).toEqual(['规则', '全局', '直连'])

    applyLocale('en')
    await flushPromises()
    expect(modeLabels()).toEqual(['Rules', 'Global', 'Direct'])
  })
})

describe('HomeView T4 refinements (R1, R3, R4)', () => {
  it('shows standalone custom profile summary instead of empty profile warning in custom-only mode', async () => {
    const { wrapper, store } = await mountHome()
    store.snapshot.value = {
      ...store.snapshot.value,
      active_id: null,
      profiles: [],
      custom_profile_active: true,
      custom_nodes: {
        ...store.snapshot.value.custom_nodes,
        nodes: [
          {
            id: 'c1',
            name: 'HK-Custom',
            enabled: true,
            note: '',
            protocol: 'vless',
            raw_yaml: 'name: HK-Custom',
            dialer: { kind: 'direct' },
          },
        ],
      },
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="home-custom-profile-summary"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-testid="home-custom-profile-summary"] .home-row-sub')).toHaveLength(1)
    expect(wrapper.find('[data-testid="profile-card"]').text()).not.toContain('还没有启用配置')

    const { readFileSync } = await import('node:fs')
    const homeCss = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(homeCss).toMatch(/\.home-chart\s*\{[^}]*border:\s*0;/)
  })

  it('distinguishes bare-kernel state cleanly and avoids duplicating desktop takeover buttons', async () => {
    const { wrapper, store } = await mountHome()
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      system_proxy: false,
      tun: false,
      packet_tunnel: false,
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="status"]').text()).toBe('仅内核运行')
    expect(wrapper.find('[data-testid="takeover-card"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="hero-enable-proxy"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="hero-enable-tun"]').exists()).toBe(false)

    // Android has no desktop takeover card, so Hero retains the VPN action.
    const android = await mountHome({ platform: 'android' }, true)
    android.store.snapshot.value = {
      ...android.store.snapshot.value,
      connected: false,
      kernel_running: true,
      vpn: false,
    }
    await flushPromises()
    expect(android.wrapper.find('[data-testid="status"]').text()).toBe('仅内核运行')
    expect(android.wrapper.find('[data-testid="hero-enable-vpn"]').exists()).toBe(true)
  })

  it('respects pinned pickable groups in Hero primaryGroup, prioritizes GLOBAL in global mode, and uses pin icon', async () => {
    const { wrapper, store } = await mountHome()
    await wrapper.find('[data-testid="pin-group-自动选择"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-testid="hero-node-pill"]').text()).toContain('自动选择')
    expect(wrapper.find('[data-testid="pin-group-自动选择"] svg path').attributes('d')).toContain('M12 17v5')
    expect(store.snapshot.value.node_catalog.some((g) => g.name === '自动选择')).toBe(true)

    // In global mode, GLOBAL takes priority over a pinned rule-mode group.
    store.snapshot.value = {
      ...store.snapshot.value,
      mode: 'global',
      node_catalog: [
        ...store.snapshot.value.node_catalog.filter((g) => g.name !== 'GLOBAL'),
        {
          name: 'GLOBAL',
          kind: 'manual',
          group_type: 'select',
          now: '香港 01',
          sort: 'default',
          pinnable: false,
          fixed: null,
          hidden: false,
          icon: null,
          nodes: [
            { name: '香港 01', node_type: 'ss', tags: [], selected: true, delay_ms: 42, failed: false },
          ],
        },
      ],
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="hero-node-pill"]').text()).toContain('GLOBAL')

    // If GLOBAL is absent in global mode, falls back cleanly to the first pickable (pinned) group.
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: store.snapshot.value.node_catalog.filter((g) => g.name !== 'GLOBAL'),
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="hero-node-pill"]').text()).toContain('自动选择')
  })

  it('falls back to info-node parsed quota when subscription headers omit usage/expire', async () => {
    const { wrapper, store } = await mountHome()
    const active = store.snapshot.value.profiles.find((p) => p.current)!
    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((p) =>
        p.id === active.id ? { ...p, used: null, total: null, expire: null } : p,
      ),
      node_catalog: [
        {
          ...store.snapshot.value.node_catalog[0]!,
          nodes: [
            ...store.snapshot.value.node_catalog[0]!.nodes,
            { name: '剩余流量：88 GB', node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false },
            { name: '套餐到期：2027-06-01', node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false },
          ],
        },
      ],
    }
    await flushPromises()
    const quota = wrapper.find('[data-testid="home-info-quota"]')
    expect(quota.exists()).toBe(true)
    expect(quota.text()).toContain('88 GB')
    // Expiry stays out until its last seven days, also when it comes from an info node.
    vi.setSystemTime(new Date(2027, 4, 20))
    store.snapshot.value = { ...store.snapshot.value }
    await flushPromises()
    expect(wrapper.get('[data-testid="home-info-quota"]').text()).not.toContain('2027-06-01')
    vi.setSystemTime(new Date(2027, 4, 28))
    store.stop()
    await vi.advanceTimersByTimeAsync(86_400_000)
    expect(wrapper.get('[data-testid="home-info-quota"]').text()).toContain('2027-06-01')
  })

  it('brings up expiry and low data only when they need attention', async () => {
    const { wrapper, store } = await mountHome()
    const card = () => wrapper.get('[data-testid="profile-card"]')
    const setProfile = async (patch: object) => {
      store.snapshot.value = {
        ...store.snapshot.value,
        profiles: store.snapshot.value.profiles.map((item) => (item.current ? { ...item, ...patch } : item)),
      }
      await flushPromises()
    }
    const inDays = (days: number) => Math.floor(Date.now() / 1000) + days * 86_400
    await setProfile({ used: 84, total: 100, expire: inDays(8) })
    expect(card().text()).not.toContain('到期')
    expect(card().find('[data-testid="home-quota-low"]').exists()).toBe(false)

    // The countdown reaches its last week while Home stays open, without any state update.
    store.stop()
    await vi.advanceTimersByTimeAsync(86_400_000 + 1000)
    expect(card().text()).toContain('剩 7 天')

    await setProfile({ used: 85 })
    expect(card().get('[data-testid="home-quota-low"]').text()).toBe('流量不足 · 已用 85%')
    await setProfile({ used: 100, expire: inDays(-2) })
    expect(card().get('[data-testid="home-quota-low"]').text()).toBe('流量已用完')
    expect(card().text()).toContain('已过期')
  })

  it('hides desktop drag copy on compact welcome, guards desktop dragleave on children, and gates failure stop button on kernel_running', async () => {
    const mobile = await mountHome({}, true)
    mobile.store.snapshot.value = {
      ...mobile.store.snapshot.value,
      profiles: [],
      active_id: null,
      custom_profile_active: false,
      custom_nodes: { ...mobile.store.snapshot.value.custom_nodes, nodes: [] },
    }
    await flushPromises()
    expect(mobile.wrapper.find('[data-testid="import-hint"]').text()).not.toContain('拖入')

    const desktop = await mountHome({}, false)
    desktop.store.snapshot.value = {
      ...desktop.store.snapshot.value,
      profiles: [],
      active_id: null,
      custom_profile_active: false,
      custom_nodes: { ...desktop.store.snapshot.value.custom_nodes, nodes: [] },
    }
    await flushPromises()
    const welcome = desktop.wrapper.find('[data-testid="welcome"]')
    expect(desktop.wrapper.find('[data-testid="import-hint"]').text()).toContain('拖入')
    await welcome.trigger('dragover')
    expect(welcome.classes()).toContain('over')
    // Leaving into a child node keeps the drag highlight active.
    const child = welcome.find('[data-testid="status"]').element
    await welcome.trigger('dragleave', { relatedTarget: child })
    expect(welcome.classes()).toContain('over')
    await welcome.trigger('dragleave', { relatedTarget: null })
    expect(welcome.classes()).not.toContain('over')

    // Failure banner stop button only renders when kernel_running is true.
    const { wrapper, store } = await mountHome()
    store.lastActionError.value = '端口占用'
    store.snapshot.value = { ...store.snapshot.value, connected: false, kernel_running: false }
    await flushPromises()
    expect(wrapper.find('[data-testid="home-failure"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="stop-failed-session"]').exists()).toBe(false)

    store.snapshot.value = { ...store.snapshot.value, kernel_running: true }
    await flushPromises()
    expect(wrapper.find('[data-testid="stop-failed-session"]').exists()).toBe(true)
  })

  it('shows spinner during iOS checkingVpn, opens the exit IP sheet in place, and supports TrafficChart pointerdown', async () => {
    const ios = await mountHome({}, true)
    ios.store.snapshot.value = {
      ...ios.store.snapshot.value,
      platform: 'ios',
      connected: false,
      packet_session_state: 'unknown',
    }
    await flushPromises()
    expect(ios.wrapper.find('[data-testid="connect-spinner"]').exists()).toBe(true)

    const { wrapper, store } = await mountHome()
    await store.setAutoExitIp(true)
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)

    // The row opens the sheet over Home; a fresh answer is shown without asking again.
    const exitSpy = vi.spyOn(store.backend, 'exitIp')
    await wrapper.find('[data-testid="exit-ip-row"]').trigger('click')
    await settle(300)
    expect(store.exitIpSheetOpen.value).toBe(true)
    expect(store.page.value).toBe('home')
    expect(exitSpy).not.toHaveBeenCalled()

    // TrafficChart supports pointerdown for touch inspection.
    store.trafficSamples.value = 10
    store.traffic.value = {
      up: [100, 200, 300, 400, 500, 600],
      down: [1000, 2000, 3000, 4000, 5000, 6000],
    }
    await flushPromises()
    const chart = wrapper.find('.chart')
    vi.spyOn(chart.element, 'getBoundingClientRect').mockReturnValue({
      left: 0,
      width: 200,
      top: 0,
      height: 80,
      right: 200,
      bottom: 80,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    } as DOMRect)
    await chart.trigger('pointerdown', { clientX: 100, pointerType: 'touch' })
    await flushPromises()
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(true)

    // Lifting the finger (touch pointerleave) keeps the readout visible until tapping outside or pointercancel.
    await chart.trigger('pointerleave', { pointerType: 'touch' })
    await flushPromises()
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(true)

    document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'touch' }))
    await flushPromises()
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(false)

    // Touch pointercancel clears readout immediately, as does mouse pointerleave.
    await chart.trigger('pointerdown', { clientX: 100, pointerType: 'touch' })
    await flushPromises()
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(true)
    await chart.trigger('pointercancel', { pointerType: 'touch' })
    await flushPromises()
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(false)

    await chart.trigger('pointermove', { clientX: 100, pointerType: 'mouse' })
    await flushPromises()
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(true)
    await chart.trigger('pointerleave', { pointerType: 'mouse' })
    await flushPromises()
    expect(wrapper.find('[data-testid="chart-tooltip"]').exists()).toBe(false)
  })
})

describe('HomeView competitive parity upgrades (R5, R6, R7)', () => {
  it('persists pinned groups through the store backend and reacts to store updates', async () => {
    const { wrapper, store, backend } = await mountHome()
    const persistSpy = vi.spyOn(backend, 'setHomePinnedGroups')

    await wrapper.find('[data-testid="pin-group-自动选择"]').trigger('click')
    await flushPromises()
    expect(store.homePinnedGroups.value).toEqual(['自动选择'])
    expect(persistSpy).toHaveBeenCalledWith(['自动选择'])

    // External state update (e.g. backup restore / sync) updates HomeView immediately.
    store.setHomePinnedGroups(['流媒体'])
    await flushPromises()
    expect(wrapper.find('[data-testid="pin-group-自动选择"]').attributes('aria-pressed')).toBe('false')
    expect(wrapper.find('[data-testid="pin-group-流媒体"]').attributes('aria-pressed')).toBe('true')
  })

  it('renders Wi-Fi scene active badge and WebDAV sync conflict banner with deep-link actions', async () => {
    const { wrapper, store } = await mountHome()

    expect(wrapper.find('[data-testid="home-wifi-scene-badge"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="home-sync-conflict"]').exists()).toBe(false)

    // Activate Wi-Fi scene status.
    store.wifiScene.value = {
      ...store.wifiScene.value,
      enabled: true,
      active: true,
      active_ssid: 'HomeRouter-5G',
      action: 'direct',
    }
    await flushPromises()
    const badge = wrapper.find('[data-testid="home-wifi-scene-badge"]')
    expect(badge.exists()).toBe(true)
    expect(badge.text()).toContain('Wi-Fi 场景已生效')
    expect(badge.text()).toContain('HomeRouter-5G')
    await badge.trigger('click')
    // The focused row decides the settings tab (catalog-owned), so only page and focus are asserted here.
    expect(store.page.value).toBe('settings')
    expect(store.settingsFocus.value).toBe('wifi-scene')

    // Trigger WebDAV sync conflict.
    store.go('home')
    store.syncStatus.value = {
      ...store.syncStatus.value,
      enabled: true,
      phase: 'conflict',
      conflict: {
        detected_ms: Date.now(),
        local_hash: 'aaa',
        remote_rev: 4,
        remote_file: 'billow-sync-r000004.json',
        remote_device: 'MacBook-Pro',
        remote_updated_ms: Date.now(),
        remote_encrypted: true,
        remote_hash: 'bbb',
      },
    }
    await flushPromises()
    const conflict = wrapper.find('[data-testid="home-sync-conflict"]')
    expect(conflict.exists()).toBe(true)
    expect(conflict.text()).toContain('MacBook-Pro')
    await conflict.find('[data-testid="home-sync-conflict-open"]').trigger('click')
    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('backup')
    expect(store.settingsFocus.value).toBe('webdav-auto-sync')
  })
})

describe('HomeView one-screen layout (R3)', () => {
  it('keeps status, power, node, mode and live rates in the connect card with two-step switching', async () => {
    const { wrapper, store, backend } = await mountHome({ statistics: false })
    const card = () => wrapper.find('[data-testid="home-status"]')

    expect(card().find('[data-testid="status"]').text()).toBe('未连接')
    for (const id of ['power', 'hero-node-pill', 'mode-segmented']) {
      expect(card().find(`[data-testid="${id}"]`).exists()).toBe(true)
    }
    // Desktop removes the redundant top-right profile pill; switching lives once inside profile-card (R2).
    expect(wrapper.find('[data-testid="mobile-profile-trigger"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="home-profile-switch"]').exists()).toBe(true)
    // The sidebar already carries the brand on desktop, so the page is titled by its place.
    expect(wrapper.find('.large-title-header h1').text()).toBe('首页')

    // Mode: one tap on a segment; direct mode keeps the one-tap return to rule mode.
    const segment = (id: string) => card().find(`[data-testid="mode-segmented"] [data-value="${id}"]`)
    expect(segment('rule').attributes('aria-checked')).toBe('true')
    await segment('global').trigger('click')
    await settle(300)
    expect(store.snapshot.value.mode).toBe('global')
    await segment('direct').trigger('click')
    await settle(300)
    expect(store.snapshot.value.mode).toBe('direct')
    await wrapper.find('[data-testid="home-switch-rule"]').trigger('click')
    await settle(300)
    expect(store.snapshot.value.mode).toBe('rule')

    // Node: tap the node row, then a node in the picker.
    await card().find('[data-testid="hero-node-pill"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="home-node-picker"]')).not.toBeNull()

    // Connecting shows rates at once, with no "collecting" placeholder.
    const exitSpy = vi.spyOn(backend, 'exitIp')
    store.trafficSamples.value = 0
    await card().find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)
    const rates = card().find('[data-testid="rates"]')
    expect(rates.exists()).toBe(true)
    expect(rates.text()).not.toContain('本次')
    expect(card().find('[data-testid="traffic-card"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="chart-collecting"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('正在采集流量')
    expect(wrapper.find('[data-testid="runtime-uptime"]').exists()).toBe(true)
    expect(exitSpy).not.toHaveBeenCalled()

    // Disconnect is the same single control.
    await card().find('[data-testid="power"]').trigger('click')
    await settle(800)
    expect(store.connected.value).toBe(false)
  })

  it('orders Bento bands by template: dual top cards, full-width group tiles, then adaptive data strip with no blank-hole columns or reordering hooks', async () => {
    const { wrapper } = await mountHome({}, true)
    const grid = wrapper.find('.home-grid')
    const order = grid.findAll(':scope > *').map((el) => el.attributes('data-testid') ?? (el.classes().includes('home-info') ? 'home-info' : el.classes()[0]))
    expect(order).toEqual(['home-status', 'groups-card', 'home-info'])
    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(css).not.toMatch(/display:\s*contents/)
    expect(css).not.toMatch(/(^|[;{\s])order:/m)
    // Precision full-width Bento cockpit: Hero Cockpit -> Balanced auto-fit metric strip -> Multi-column proxy groups.
    expect(css).toMatch(/\n\.home-grid\s*\{[^}]*display:\s*flex;[^}]*flex-direction:\s*column;/s)
    expect(css).toMatch(/@container main \(min-width: 680px\)\s*\{\s*\.shell:not\(\.compact\) \.home-grid\s*\{[^}]*grid-template-columns:/s)
    expect(css).toMatch(/\.home-info-grid\s*\{[^}]*grid-template-columns:\s*repeat\(auto-fit,\s*minmax\(220px,\s*1fr\)\);[^}]*align-items:\s*stretch;/s)
    // Pure silky wave without dashed gridlines.
    expect(css).toMatch(/\.home-chart \.chart-grid\s*\{\s*display:\s*none;/s)
  })

  it('lists one row of three secondary groups on Home without repeating primaryNode and expands the rest in place', async () => {
    const { wrapper, store } = await mountHome()
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: Array.from({ length: 8 }, (_, index) => ({ ...base, name: `组 ${index + 1}` })),
    }
    await flushPromises()
    // 组 1 is shown in hero-node-pill; desktop Bento grid lists 6 secondary groups (2 balanced 3-col rows) and expands the rest in place.
    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('组 1')
    const rows = () => wrapper.findAll('[data-testid="groups-card"] .group-row')
    expect(rows()).toHaveLength(6)
    expect(rows().map((r) => r.attributes('data-group'))).not.toContain('组 1')
    const expand = wrapper.find('[data-testid="home-groups-expand"]')
    expect(expand.text()).toContain('1')
    await expand.trigger('click')
    expect(rows()).toHaveLength(7)
  })
})

describe('HomeView exit IP details and today usage (R3, R7, R9)', () => {
  it('keeps the exit IP row to region and carrier, adding the flag only while details are on', async () => {
    const { wrapper, store } = await mountHome({ statistics: false })
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    await store.setAutoExitIp(true)
    await settle(600)
    const row = () => wrapper.find('[data-testid="exit-ip-row"]')
    expect(row().find('[data-testid="exit-ip-value"]').text()).toBe('203.0.113.42')
    expect(row().find('[data-testid="exit-ip-region"]').exists()).toBe(true)
    expect(row().find('[data-testid="exit-ip-flag"]').exists()).toBe(false)

    await store.setExitIpDetails(true)
    await settle(600)
    expect(row().find('[data-testid="exit-ip-flag"] .flag-emoji').attributes('aria-label')).toBe('🇭🇰')

    // A missing country code leaves only the basic line.
    store.exitIp.value = { ...store.exitIp.value!, country_code: undefined }
    await flushPromises()
    expect(row().find('[data-testid="exit-ip-flag"]').exists()).toBe(false)

    await store.setExitIpDetails(false)
    await settle(100)
    expect(row().find('[data-testid="exit-ip-flag"]').exists()).toBe(false)
  })

  it('renders no today usage card and reads nothing until the Home card is turned on', async () => {
    const { wrapper, store, backend } = await mountHome({ statistics: false })
    const history = vi.spyOn(backend, 'trafficHistory')
    await settle(100)
    expect(wrapper.find('[data-testid="today-usage-card"]').exists()).toBe(false)
    expect(history).not.toHaveBeenCalled()

    // History off: the card explains where its numbers come from.
    await store.setHomeTodayUsage(true)
    await settle(100)
    expect(history).toHaveBeenCalledWith('today', null, null)
    expect(wrapper.find('[data-testid="today-usage-off"]').exists()).toBe(true)

    history.mockResolvedValue({
      enabled: true,
      retention_days: 90,
      today: '2026-12-12',
      from: '2026-12-12',
      to: '2026-12-12',
      entries: [
        { date: '2026-12-12', profile: 'A', group: 'G', node: 'N', direct: false, upload: 100, download: 650 },
        { date: '2026-12-12', profile: 'A', group: '', node: '', direct: true, upload: 50, download: 200 },
      ],
    })
    await store.setTrafficRecording(true)
    await settle(100)
    const card = wrapper.find('[data-testid="today-usage-card"]')
    expect(card.find('[data-testid="today-usage-download"]').text()).toBe('850 B')
    expect(card.find('[data-testid="today-usage-upload"]').text()).toBe('150 B')
    expect(card.find('[data-testid="today-usage-share"]').text()).toContain('代理 75% · 直连 25%')
    await card.find('[data-testid="today-usage-open"]').trigger('click')
    expect(store.trafficStatsOpen.value).toBe(true)

    await store.setHomeTodayUsage(false)
    await settle(100)
    expect(wrapper.find('[data-testid="today-usage-card"]').exists()).toBe(false)
  })
})

describe('HomeView Native Control Center & strict deduplication (R3, R6)', () => {
  it('unifies hero status, power, mode and desktop takeover into one Control Center panel, pairs node+live traffic in one telemetry card, and keeps tools, runtime figures and exit IP off Home', async () => {
    const { wrapper, store, backend } = await mountHome({ statistics: false }, false)
    const exitSpy = vi.spyOn(backend, 'exitIp')

    // 1. Unified Control Center houses status, power, mode selector, and desktop System Proxy/TUN switches in one panel.
    const statusStack = wrapper.find('[data-testid="home-status"]')
    const controlCenter = statusStack.find('[data-testid="home-hero"]')
    expect(controlCenter.classes()).toContain('home-control-center')
    expect(controlCenter.find('[data-testid="status"]').exists()).toBe(true)
    expect(controlCenter.find('[data-testid="power"]').exists()).toBe(true)
    expect(controlCenter.find('[data-testid="control-card"]').exists()).toBe(true)
    expect(controlCenter.find('[data-testid="mode-card"]').exists()).toBe(true)
    expect(controlCenter.find('[data-testid="takeover-card"]').exists()).toBe(true)

    // 2. Unified Exit & Live Telemetry card houses exit-first ChainPath node picker and live rates/wave together.
    const telemetry = statusStack.find('[data-testid="home-telemetry"]')
    expect(telemetry.exists()).toBe(true)
    expect(telemetry.find('[data-testid="hero-node-pill"] .chain-box').exists()).toBe(true)

    // 3. Nothing else: no tool cards, runtime figures, mode explanation or exit IP, before or after connecting.
    const onlyConnection = () => {
      expect(statusStack.element.children).toHaveLength(2)
      expect(wrapper.find('[data-testid="exit-ip-row"]').exists()).toBe(false)
      expect(wrapper.text()).not.toMatch(/活动连接|网络检测|带宽测速|DNS 查询|连接排障|按配置中的规则分流|峰值|本次|128 MB|1\.19\.17/)
    }
    // Zero layout shift between disconnected and connected: no .setup class reordering takeover switches (R2).
    expect(statusStack.classes()).not.toContain('setup')
    expect(telemetry.find('[data-testid="telemetry-idle"]').exists()).toBe(false)
    onlyConnection()
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)
    expect(telemetry.find('[data-testid="rates"]').exists()).toBe(true)
    expect(statusStack.classes()).not.toContain('setup')
    expect(telemetry.find('[data-testid="traffic-card"]').exists()).toBe(true)
    onlyConnection()
    expect(exitSpy).not.toHaveBeenCalled()

    // home.css abolishes wispy --hero-glow washes, scrolling backdrop-filter overhead, and setup display:contents jump,
    // honors >=44pt mobile touch targets, uses subtle 1px card borders (--card-border-subtle) with zero outer shadows (R1/R5).
    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(css).not.toContain('var(--hero-glow)')
    expect(css).not.toContain('backdrop-filter')
    expect(css).not.toContain('.home-connect.setup')
    expect(css).not.toMatch(/\.home-connect[^{]*\.home-control-center[^{]*\{[^}]*display:\s*contents/)
    expect(css).toMatch(/\.compact \.home-power\s*\{[^}]*min-height:\s*var\(--touch-min\)/s)
    expect(css).toMatch(/\n\.home-power\s*\{[^}]*min-height:\s*36px/s)
    expect(css).not.toContain('--card-shadow')
    expect(css).toMatch(/\.home-connect\s*\{[^}]*border:\s*1px solid var\(--card-border-subtle\);/s)
    // The status line has its room before connecting, so the switches below never move.
    expect(css).toMatch(/\.home-connect-top\s*\{[^}]*min-height:\s*38px/s)
    expect(controlCenter.find('.home-takeover-cell > .home-takeover-head').exists()).toBe(true)
    expect(controlCenter.find('.home-takeover-cell > .home-takeover-sub').exists()).toBe(false)
  })

  it('leaves no untranslated text on an English phone Home, disconnected or connected', async () => {
    const { wrapper } = await mountHome({ systemLocale: 'en' }, true)
    const stripDemoNames = (text: string) => text.replace(/节点选择|香港 \d+/g, '')
    const card = wrapper.get('[data-testid="home-hero"]')
    expect(card.text()).not.toMatch(/[\u4e00-\u9fff]/)
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(card.text()).not.toMatch(/[\u4e00-\u9fff]/)
    expect(stripDemoNames(wrapper.get('[data-testid="home-telemetry"]').text())).not.toMatch(/[\u4e00-\u9fff]/)
  })

  it('makes today-usage-card a full-row non-nested button when stats are available', async () => {
    const { wrapper, store, backend } = await mountHome()
    vi.spyOn(backend, 'trafficHistory').mockResolvedValue({
      enabled: true,
      retention_days: 90,
      today: '2026-12-12',
      from: '2026-12-12',
      to: '2026-12-12',
      entries: [
        { date: '2026-12-12', profile: 'A', group: 'G', node: 'N', direct: false, upload: 120, download: 480 },
      ],
    })
    await store.setTrafficRecording(true)
    await store.setHomeTodayUsage(true)
    await settle(100)

    const card = wrapper.find('[data-testid="today-usage-card"]')
    expect(card.element.tagName).toBe('BUTTON')
    expect(card.findAll('button')).toHaveLength(0)

    // Clicking the title text inside the row body (not just the chevron) opens TrafficStatsDialog.
    await card.find('.home-row-title').trigger('click')
    await flushPromises()
    expect(store.trafficStatsOpen.value).toBe(true)
  })

  it('makes profile-card body navigate to profiles while keeping nested update action isolated', async () => {
    const { wrapper, store, backend } = await mountHome()
    const updateSpy = vi.spyOn(backend, 'update')
    const activeId = store.current.value!.id

    // Clicking nested update-subscription runs update without navigating away to profiles.
    const profileCard = wrapper.find('[data-testid="profile-card"]')
    await profileCard.find('[data-testid="update-subscription"]').trigger('click')
    await settle(300)
    expect(updateSpy).toHaveBeenCalledWith(activeId)
    expect(store.page.value).toBe('home')

    // Clicking the profile-card row body / title opens the quick profile switcher sheet,
    // while the trailing manage button navigates to the Profiles page.
    await profileCard.find('.home-row-title').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="home-profile-sheet"]')).not.toBeNull()
    await profileCard.find('[data-testid="home-profile-manage"]').trigger('click')
    await flushPromises()
    expect(store.page.value).toBe('profiles')

    // Standalone custom profile branch renders as a full-row <button> navigating to profiles.
    store.go('home')
    store.snapshot.value = {
      ...store.snapshot.value,
      active_id: null,
      profiles: [],
      custom_profile_active: true,
    }
    await flushPromises()
    const customCard = wrapper.find('[data-testid="profile-card"]')
    expect(customCard.element.tagName).toBe('BUTTON')
    expect(customCard.findAll('button')).toHaveLength(0)
    await customCard.trigger('click')
    await flushPromises()
    expect(store.page.value).toBe('profiles')
  })
})

describe('HomeView unified modern flagship layout across desktop and mobile (R3, R9)', () => {
  function sevenGroups(store: Awaited<ReturnType<typeof mountHome>>['store']) {
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: Array.from({ length: 7 }, (_, index) => ({ ...base, name: `组 ${index + 1}` })),
    }
  }

  it('renders the unified focal control center and adjacent telemetry card on Android and iOS without home-soft split', async () => {
    for (const platform of ['android', 'ios'] as const) {
      const { wrapper, store } = await mountHome(platform === 'android' ? { platform: 'android' } : {}, true)
      if (platform === 'ios') {
        store.snapshot.value = {
          ...store.snapshot.value,
          platform: 'ios',
          packet_tunnel: true,
        }
        await flushPromises()
      }
      expect(wrapper.find('.page.home').classes()).not.toContain('home-soft')
      expect(wrapper.find('[data-testid="home-soft-node"]').exists()).toBe(false)

      const hero = wrapper.find('[data-testid="home-hero"]')
      const power = hero.find('[data-testid="power"]')
      expect(hero.classes()).toContain('home-control-center')
      expect(power.exists()).toBe(true)
      expect(power.classes()).toContain('off')
      expect(hero.find('[data-testid="status"]').text()).toBe('未连接')
      expect(hero.find('[data-testid="mode-segmented"]').exists()).toBe(true)

      // Unified telemetry card owns the single hero-node-pill before & after connect; live rates appear on connect.
      const telemetry = wrapper.find('[data-testid="home-telemetry"]')
      expect(telemetry.exists()).toBe(true)
      expect(telemetry.find('[data-testid="hero-node-pill"]').exists()).toBe(true)
      expect(wrapper.findAll('[data-testid="hero-node-pill"]')).toHaveLength(1)
      expect(telemetry.find('[data-testid="rates"]').exists()).toBe(false)

      // One tap connects and reveals live rates + smooth sqrt chart inside the same telemetry card.
      await power.trigger('click')
      await settle(1500)
      expect(store.connected.value).toBe(true)
      expect(wrapper.find('[data-testid="power"]').classes()).toContain('on')
      expect(wrapper.find('[data-testid="runtime-uptime"]').exists()).toBe(true)
      expect(telemetry.find('[data-testid="hero-node-pill"]').exists()).toBe(true)
      expect(telemetry.find('[data-testid="rates"]').exists()).toBe(true)
      expect(telemetry.find('[data-testid="traffic-card"] .chart-wrap').attributes('data-scale')).toBe('sqrt')
    }
  })

  it('plots post-connect samples on the unified smooth sqrt scale across both desktop and mobile', async () => {
    for (const [opts, compact] of [
      [{}, false],
      [{ platform: 'android' as const }, true],
    ] as const) {
      const { wrapper, store } = await mountHome(opts, compact)
      await wrapper.find('[data-testid="power"]').trigger('click')
      await settle(1500)
      store.traffic.value = {
        up: [...Array(56).fill(0), 10, 20, 30, 40],
        down: [...Array(56).fill(0), 100, 200, 300, 400],
      }
      store.trafficSamples.value = 4
      await flushPromises()
      const chart = wrapper.find('[data-testid="traffic-card"] .chart-wrap')
      expect(chart.attributes('data-scale')).toBe('sqrt')
      expect(chart.classes()).toContain('soft')
      const d = wrapper.find('[data-testid="traffic-card"] .chart-line.down').attributes('d')!
      // Fixed 60-slot axis; the 4 samples sit at the right edge, the rest on the lifted baseline.
      const ys = (d.match(/[MC][^MC]*/g) ?? []).map((segment) => Number(segment.trim().split(/[\s,]+/).pop()))
      expect(ys).toHaveLength(60)
      expect(new Set(ys.slice(0, 54).map((y) => y.toFixed(1))).size).toBe(1)
      expect(ys[59]!).toBeLessThan(ys[0]!)
      expect(wrapper.find('[data-testid="traffic-card"]').text()).not.toContain('峰值')
    }
  })

  it('draws the live rate right after connecting and flattens to a quiet line when truly idle on both desktop and mobile', async () => {
    for (const [opts, compact] of [
      [{}, false],
      [{ platform: 'android' as const }, true],
    ] as const) {
      const { wrapper, store } = await mountHome(opts, compact)
      await wrapper.find('[data-testid="power"]').trigger('click')
      await settle(1500)
      store.snapshot.value = { ...store.snapshot.value, download: 432_000, upload: 41_000 }
      store.traffic.value = { up: Array(60).fill(0), down: Array(60).fill(0) }
      store.trafficSamples.value = 0
      await flushPromises()
      const chart = wrapper.find('[data-testid="traffic-card"] .chart-wrap')
      expect(chart.classes()).not.toContain('idle')

      // Real idle: 0 B/s now and nothing collected. The rates beside it already say so.
      store.snapshot.value = { ...store.snapshot.value, download: 0, upload: 0 }
      await flushPromises()
      expect(chart.classes()).toContain('idle')
    }
  })

  it('keeps 18 groups focused to three clean unified rows on compact mobile, truncates long names and marks every group', async () => {
    const { wrapper, store } = await mountHome({ platform: 'android' }, true)
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    const longNode = '🇭🇰 香港|relay-01->exit-02 专线节点名称特别长的一个节点 01'
    const longGroup = 'DEMO 一个特别特别长的代理组名称用于测试截断'
    const icon = 'data:image/svg+xml;base64,PHN2Zz48L3N2Zz4='
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: Array.from({ length: 18 }, (_, index) => ({
        ...base,
        name: index === 1 ? longGroup : `组 ${index + 1}`,
        now: index <= 1 ? longNode : base.now,
        nodes: index <= 1 ? [...base.nodes, { ...base.nodes[0]!, name: longNode }] : base.nodes,
        icon: index < 3 ? icon : null,
      })),
    }
    await flushPromises()

    expect(wrapper.find('[data-testid="home-group-list"]').classes()).not.toContain('home-group-rail')
    const rows = wrapper.findAll('[data-testid="groups-card"] .group-row')
    expect(rows).toHaveLength(3)
    // Primary group (组 1) is in hero-node-pill; secondary rows start at index 1 without duplication (R2).
    for (const row of rows) expect(row.find('.group-mark').exists()).toBe(true)
    // Long names stay whole in the DOM (title for the full text) and are cut by CSS ellipsis.
    expect(rows[0]!.find('.group-row-name').attributes('title')).toBe(longGroup)
    expect(rows[0]!.find('[data-testid="home-group-now"] .chain-exit').text()).toContain('relay-01->exit-02')
    const pill = wrapper.find('[data-testid="hero-node-pill"]')
    expect(pill.get('.home-node-name .chain-exit').text()).toBe(longNode)
    expect(pill.get('[data-testid="chain-path"]').attributes('title')).toContain('🇭🇰')
    // FlagText renders the bundled vector flag inline instead of a hand-drawn RegionFlag.
    expect(pill.find('.region-flag').exists()).toBe(false)
    expect(pill.get('.flag-emoji').attributes('aria-label')).toBe('🇭🇰')

    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(css).toMatch(/\.group-row-name\s*\{[^}]*text-overflow:\s*ellipsis;[^}]*white-space:\s*nowrap;/s)
    expect(css).toMatch(/\.home-groups \.group-row-now \.chain-exit\s*\{[^}]*text-overflow:\s*ellipsis;/s)
    expect(css).toMatch(/\.home-node-name \.chain-exit\s*\{[^}]*text-overflow:\s*ellipsis;/s)
    expect(css).toMatch(/\.home-node-text\s*\{[^}]*min-width:\s*0;/s)
  })

  it('keeps compact mobile proxy groups clean (pinned first, max 3, no pin/type/empty-delay clutter) and opens NodePickerModal', async () => {
    const { wrapper, store } = await mountHome({ platform: 'android' }, true)
    store.setHomePinnedGroups(['组 6'])
    sevenGroups(store)
    await flushPromises()

    const card = wrapper.find('[data-testid="groups-card"]')
    expect(card.find('[data-testid="home-group-list"]').classes()).not.toContain('home-group-rail')
    // Pinned group (组 6) is promoted to primaryNode without repeating in the group list below (R2).
    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('组 6')
    const rows = card.findAll('.group-row')
    expect(rows).toHaveLength(3)
    expect(rows.map((row) => row.attributes('data-group'))).toEqual(['组 1', '组 2', '组 3'])
    for (const row of rows) {
      expect(row.find('[data-testid="home-group-now"]').exists()).toBe(true)
      expect(row.find('.group-pin-btn').exists()).toBe(false)
      expect(row.find('[data-testid="home-group-type"]').exists()).toBe(false)
    }
    // Disconnected: no "—" placeholder delay.
    expect(card.findAll('[data-testid="home-group-delay"]')).toHaveLength(0)
    expect(card.text()).not.toContain('—')
    expect(wrapper.find('[data-testid="home-groups-expand"]').exists()).toBe(false)
    expect(card.text()).toContain('查看全部')

    // Fixed groups keep their hook; tapping a row opens the node picker.
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: store.snapshot.value.node_catalog.map((group) =>
        group.name === '组 1' ? { ...group, fixed: group.now } : group,
      ),
    }
    await flushPromises()
    expect(card.find('[data-group="组 1"] [data-testid="home-group-fixed"]').exists()).toBe(true)

    await card.find('[data-group="组 2"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="home-node-picker"]')).not.toBeNull()

    // Connected: 测速 stays in the section header; compact keeps at most three focused groups.
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(card.find('[data-testid="home-test-all"]').text()).toContain('测速')
    expect(card.findAll('.group-row').length).toBeLessThanOrEqual(3)
    expect(card.findAll('[data-testid="home-group-delay"]').every((delay) => delay.text() !== '—')).toBe(true)
  })

  it('keeps one desktop row of group tiles, pins, and expand bar alongside the unified smooth sqrt TrafficChart', async () => {
    const { wrapper, store } = await mountHome()
    expect(wrapper.find('.page.home').classes()).not.toContain('home-soft')
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: Array.from({ length: 8 }, (_, index) => ({ ...base, name: `组 ${index + 1}` })),
    }
    await flushPromises()
    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('组 1')
    expect(wrapper.findAll('[data-testid="groups-card"] .group-row')).toHaveLength(6)
    expect(wrapper.find('[data-testid="home-group-list"]').classes()).toContain('home-group-grid')
    expect(wrapper.find('[data-testid="home-group-list"]').classes()).not.toContain('home-group-rail')
    expect(wrapper.find('[data-testid="pin-group-组 2"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="home-groups-expand"]').exists()).toBe(true)
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.find('[data-testid="traffic-card"] .chart-wrap').attributes('data-scale')).toBe('sqrt')
    expect(wrapper.find('[data-testid="home-soft-node"]').exists()).toBe(false)
  })

  it('does not repeat group.name underneath .group-row-name on compact Home when an auto group has empty now', async () => {
    const { wrapper, store } = await mountHome({ platform: 'android' }, true)
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: false,
      node_catalog: [
        { ...base, name: '节点选择', now: '香港 01' },
        {
          ...base,
          name: '自动选择',
          kind: 'auto',
          group_type: 'url-test',
          pinnable: true,
          now: '',
        },
        {
          ...base,
          name: '故障转移',
          kind: 'auto',
          group_type: 'fallback',
          pinnable: true,
          now: '',
        },
      ],
    }
    await flushPromises()

    // 节点选择 is rendered once in hero-node-pill; secondary groups render in groups-card without empty placeholders.
    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('节点选择')
    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('香港 01')
    const card = wrapper.find('[data-testid="groups-card"]')
    expect(card.find('[data-group="节点选择"]').exists()).toBe(false)

    for (const emptyName of ['自动选择', '故障转移']) {
      const row = card.find(`[data-group="${emptyName}"]`)
      expect(row.find('.group-row-name').text()).toBe(emptyName)
      expect(row.find('.group-row-now').exists()).toBe(false)
      expect(row.find('[data-testid="home-group-now"]').exists()).toBe(false)
      expect(row.text().split(emptyName).length - 1).toBe(1)
      expect(row.text()).not.toContain('—')
    }
  })

  it('omits the empty current node (no "—" placeholder) on desktop Home while disconnected (R2)', async () => {
    const { wrapper, store } = await mountHome()
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: false,
      node_catalog: [
        { ...base, name: '节点选择', now: '香港 01' },
        {
          ...base,
          name: '自动选择',
          kind: 'auto',
          group_type: 'url-test',
          pinnable: true,
          now: '',
        },
        {
          ...base,
          name: '故障转移',
          kind: 'auto',
          group_type: 'fallback',
          pinnable: true,
          now: '',
        },
      ],
    }
    await flushPromises()

    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('节点选择')
    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('香港 01')
    const card = wrapper.find('[data-testid="groups-card"]')
    expect(card.find('[data-group="节点选择"]').exists()).toBe(false)

    for (const emptyName of ['自动选择', '故障转移']) {
      const row = card.find(`[data-group="${emptyName}"]`)
      expect(row.find('.group-row-name').text()).toBe(emptyName)
      expect(row.find('.group-row-now').exists()).toBe(false)
      expect(row.find('[data-testid="home-group-now"]').exists()).toBe(false)
      expect(row.text()).not.toContain('—')
    }
  })

  it('removes home-mobile-soft.css and mobileSoft branches while enforcing unified flagship home.css and >=44px compact touch-target invariants', async () => {
    const { existsSync, readFileSync } = await import('node:fs')
    expect(existsSync(`${process.cwd()}/src/styles/views/home-mobile-soft.css`)).toBe(false)

    const vue = readFileSync(`${process.cwd()}/src/views/HomeView.vue`, 'utf8')
    expect(vue).not.toContain('home-mobile-soft.css')
    expect(vue).not.toContain('mobileSoft')
    expect(vue).not.toContain('home-soft')

    const homeCss = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(homeCss).not.toContain('var(--hero-glow)')
    expect(homeCss).not.toContain('backdrop-filter')
    expect(homeCss).not.toContain('148px')
    expect(homeCss).toMatch(/\.compact \.home-power\s*\{[^}]*min-height:\s*var\(--touch-min\)/s)
    expect(homeCss).not.toContain('.home-hero-band::before')
    expect(homeCss).toMatch(/\.home-control-center\.on:not\(\.bare\)\s+\.home-status-dot\s*\{[^}]*background:\s*var\(--good\)/)
    expect(homeCss).toMatch(/\.home-power\.on \.connect-glyph\s*\{[^}]*color:\s*var\(--good\)/)
    expect(homeCss).toMatch(/@media \(prefers-reduced-motion: reduce\)/)

    // Compact mobile interactive controls meet >=44pt (var(--touch-min)) hit targets.
    expect(homeCss).toMatch(/\.compact \.home-pill\s*\{[^}]*min-width:\s*var\(--touch-min\);[^}]*min-height:\s*var\(--touch-min\)/s)
    expect(homeCss).toMatch(/\.compact \.home-scene-badge\s*\{[^}]*min-width:\s*var\(--touch-min\);[^}]*min-height:\s*var\(--touch-min\)/s)
    expect(homeCss).toMatch(/\.compact \.home-section-actions \.link-btn\s*\{[^}]*min-width:\s*var\(--touch-min\);[^}]*min-height:\s*var\(--touch-min\)/s)
    expect(homeCss).toMatch(/\.compact \.home-update[^{]*\{[^}]*min-width:\s*var\(--touch-min\);[^}]*min-height:\s*var\(--touch-min\)/s)
    expect(homeCss).toMatch(/\.compact \.home-profile \.home-row-trailing \.icon-btn\s*\{[^}]*width:\s*var\(--touch-min\);[^}]*height:\s*var\(--touch-min\)/s)
    expect(homeCss).toMatch(/\.compact \.home-node-note \.link-btn\s*\{[^}]*min-width:\s*var\(--touch-min\);[^}]*min-height:\s*var\(--touch-min\)/s)
  })
})

describe('HomeView restrained Tailscale linkage (R7)', () => {
  it('renders nothing and never polls tailscaleStatus when Tailscale is unconfigured', async () => {
    const { wrapper, backend } = await mountHome()
    const statusSpy = vi.spyOn(backend, 'tailscaleStatus')
    await settle(200)
    expect(wrapper.find('[data-testid="home-tailscale-row"]').exists()).toBe(false)
    expect(statusSpy).not.toHaveBeenCalled()
  })

  it('shows lightweight status entry for enabled built-in node or coexistence bypass and opens Tailscale workspace on click', async () => {
    const { wrapper, store, backend } = await mountHome()
    const statusSpy = vi.spyOn(backend, 'tailscaleStatus')

    // Official coexistence rule active -> shows 共存中 entry.
    const saveCoexist = store.saveSettings({
      system_proxy: { ...store.snapshot.value.settings.system_proxy, tailscale_bypass: '100.80.12.34' },
    })
    await settle(600)
    await saveCoexist
    expect(wrapper.get('[data-testid="home-tailscale-badge"]').text()).toBe('共存中')
    expect(wrapper.get('[data-testid="home-tailscale-summary"]').text()).toContain('100.80.12.34')

    // Click navigates straight to Settings -> Tailscale sub-tab.
    await wrapper.get('[data-testid="home-tailscale-row"]').trigger('click')
    expect(store.page.value).toBe('settings')
    expect(store.settingsTab.value).toBe('tailscale')
    store.go('home')

    // Clear bypass and add enabled Tailscale built-in node with cached online Rust status.
    const clearCoexist = store.saveSettings({
      system_proxy: { ...store.snapshot.value.settings.system_proxy, tailscale_bypass: '' },
    })
    await settle(600)
    await clearCoexist
    const setRust = store.setEngine('rust')
    await settle(600)
    await setRust
    const importNode = store.importCustomNodes('name: Office\ntype: tailscale\nhostname: billow\nudp: true')
    await settle(600)
    await importNode
    store.snapshot.value = { ...store.snapshot.value, running_engine: 'rust', kernel_running: true }
    store.tailscaleStatuses.value = {
      Office: {
        phase: 'online',
        self_node: {
          hostname: 'billow',
          dns_name: 'billow.taildemo.ts.net.',
          tailnet: 'taildemo.ts.net',
          ips: ['100.64.0.10'],
          home_derp_id: 20,
          home_derp_code: 'hkg',
          home_derp_name: 'Hong Kong',
          key_expiry: null,
          via_dialer_proxy: false,
        },
        exit_node: { configured: null, active_peer_name: null, active_peer_ip: null, allow_lan_access: false },
        peers: [
          {
            name: 'office-nas',
            dns_name: 'office-nas.taildemo.ts.net.',
            ips: ['100.64.0.21'],
            online: true,
            path: 'lan',
            active_endpoint: '192.168.1.20:41641',
            rtt_ms: 4,
            derp_region: 20,
            advertised_routes: [],
            is_exit_node: false,
            is_active_exit: false,
          },
        ],
        last_error: null,
      },
    }
    await settle(100)
    expect(wrapper.get('[data-testid="home-tailscale-badge"]').text()).toBe('已在线')
    expect(wrapper.get('[data-testid="home-tailscale-summary"]').text()).toContain('100.64.0.10')
    expect(wrapper.get('[data-testid="home-tailscale-summary"]').text()).toContain('1/1 台设备在线')
    // Zero background polling from HomeView.
    expect(statusSpy).not.toHaveBeenCalled()
  })

  it('trusts conflict_with_bypass and deduplicates suffixed custom Tailscale nodes in Home summary', async () => {
    const { wrapper, store } = await mountHome()

    // Set single-device bypass + enabled custom node without overlay (conflict_with_bypass = false).
    const saveCoexist = store.saveSettings({
      system_proxy: { ...store.snapshot.value.settings.system_proxy, tailscale_bypass: '100.80.12.34' },
    })
    await settle(600)
    await saveCoexist
    const importNode = store.importCustomNodes('name: Office\ntype: tailscale\nhostname: billow\nudp: true')
    await settle(600)
    await importNode

    // Suffixed runtime catalog entry for the same custom node must not double-count as "+1".
    const baseGroup = store.snapshot.value.node_catalog[0]!
    store.snapshot.value = {
      ...store.snapshot.value,
      kernel_running: false,
      tailscale_routing_state: {
        ...store.snapshot.value.tailscale_routing_state,
        conflict_with_bypass: false,
      },
      node_catalog: [
        {
          ...baseGroup,
          nodes: [
            ...baseGroup.nodes,
            { name: 'Office · 自建', node_type: 'tailscale', tags: [], selected: false, delay_ms: null, failed: false },
          ],
        },
      ],
    }
    await settle(100)

    expect(wrapper.get('[data-testid="home-tailscale-badge"]').text()).not.toBe('规则冲突')
    expect(wrapper.get('[data-testid="home-tailscale-summary"]').text()).toContain('Office')
    expect(wrapper.get('[data-testid="home-tailscale-summary"]').text()).not.toContain('+1')

    // When backend marks conflict_with_bypass=true alongside bypass, HomeView surfaces 规则冲突.
    store.snapshot.value = {
      ...store.snapshot.value,
      tailscale_routing_state: {
        ...store.snapshot.value.tailscale_routing_state,
        conflict_with_bypass: true,
      },
    }
    await settle(100)
    expect(wrapper.get('[data-testid="home-tailscale-badge"]').text()).toBe('规则冲突')
  })

  it('follows the shared stage model: never 已配置 while the kernel is stopped, 已接入 once Mihomo runs (ADR-1)', async () => {
    const { wrapper, store } = await mountHome()
    const importNode = store.importCustomNodes(
      'name: Office\ntype: tailscale\nhostname: billow\nauth-key: tskey-auth-demo\nudp: true',
    )
    await settle(600)
    await importNode
    const baseGroup = store.snapshot.value.node_catalog[0]!
    store.snapshot.value = {
      ...store.snapshot.value,
      running_engine: null,
      kernel_running: false,
      node_catalog: [
        {
          ...baseGroup,
          nodes: [
            ...baseGroup.nodes,
            { name: 'Office · 自建', node_type: 'tailscale', tags: [], selected: false, delay_ms: null, failed: false },
          ],
        },
      ],
    }
    await settle(100)

    const badge = wrapper.get('[data-testid="home-tailscale-badge"]')
    expect(badge.text()).toBe('内核未运行')
    expect(badge.text()).not.toBe('已配置')
    expect(badge.classes()).not.toContain('ok')
    expect(wrapper.get('[data-testid="home-tailscale-summary"]').text()).toBe('Office · 启动内核')

    store.snapshot.value = { ...store.snapshot.value, kernel_running: true }
    await settle(100)
    expect(wrapper.get('[data-testid="home-tailscale-badge"]').text()).toBe('已接入')
    expect(wrapper.get('[data-testid="home-tailscale-badge"]').classes()).toContain('ok')
    expect(wrapper.text()).not.toContain('已配置')
  })

  it('names the missing auth key for a Mihomo node saved with browser auth instead of claiming it is configured', async () => {
    const { wrapper, store } = await mountHome()
    const importNode = store.importCustomNodes('name: Lab\ntype: tailscale\nhostname: lab\nudp: true')
    await settle(600)
    await importNode
    const baseGroup = store.snapshot.value.node_catalog[0]!
    store.snapshot.value = {
      ...store.snapshot.value,
      running_engine: null,
      kernel_running: true,
      node_catalog: [
        {
          ...baseGroup,
          nodes: [
            ...baseGroup.nodes,
            { name: 'Lab', node_type: 'tailscale', tags: [], selected: false, delay_ms: null, failed: false },
          ],
        },
      ],
    }
    await settle(100)
    expect(wrapper.get('[data-testid="home-tailscale-badge"]').text()).toBe('待填写密钥')
    expect(wrapper.get('[data-testid="home-tailscale-badge"]').classes()).toContain('warn')
    expect(wrapper.get('[data-testid="home-tailscale-summary"]').text()).toBe('Lab · 填写入网密钥')
  })

  it('hides home-tailscale-row when the Tailscale feature toggle is disabled (R8)', async () => {
    const { wrapper, store } = await mountHome()
    const saveBypass = store.saveSettings({
      system_proxy: { ...store.snapshot.value.settings.system_proxy, tailscale_bypass: '100.80.12.34' },
    })
    await settle(600)
    await saveBypass
    expect(wrapper.find('[data-testid="home-tailscale-row"]').exists()).toBe(true)

    const disableP = store.setTailscaleFeatureEnabled(false, { silent: true })
    await settle(600)
    await disableP
    expect(wrapper.find('[data-testid="home-tailscale-row"]').exists()).toBe(false)
  })
})

describe('HomeView R2 upgrades: live connections, session totals, quick retest and mobile short-screen flow', () => {
  it('shows modes as plain text and keeps row actions in the DOM until hover or focus', async () => {
    const { wrapper } = await mountHome()
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.find('[data-testid="mode-segmented"] svg').exists()).toBe(false)
    const row = wrapper.get('[data-group="流媒体"]')
    for (const id of ['home-test-group-流媒体', 'pin-group-流媒体']) {
      expect(row.get(`[data-testid="${id}"]`).classes()).toContain('home-reveal')
      expect(row.get(`[data-testid="${id}"]`).attributes('aria-label')).toBeTruthy()
    }
    // Phones test from the node picker and update from the profile sheet instead.
    for (const id of ['home-test-group-流媒体', 'home-retest-primary', 'update-subscription']) {
      expect(wrapper.get(`[data-testid="${id}"]`).classes()).toContain('touch-elsewhere')
    }
    await row.trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="home-node-picker"]')).not.toBeNull()

    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(css).toMatch(/\n\.home-reveal\s*\{[^}]*opacity:\s*0;/)
    expect(css).toMatch(/:has\(:focus-visible\) \.home-reveal/)
    expect(css).toMatch(/@media \(hover: none\) \{\s*\.home-reveal\s*\{\s*opacity:\s*1;/)
  })

  it('says how traffic is taken over once: by the switches while it is, in words only when it is not', async () => {
    const { wrapper, store } = await mountHome()
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.get('[data-testid="hero-eyebrow"]').classes()).toContain('sr-only')
    expect(wrapper.get('[data-testid="runtime-uptime"]').text()).not.toBe('')
    store.snapshot.value = { ...store.snapshot.value, connected: false, system_proxy: false, tun: false }
    await flushPromises()
    expect(wrapper.get('[data-testid="hero-eyebrow"]').classes()).not.toContain('sr-only')
    expect(wrapper.get('[data-testid="takeover-hint"]').text()).toContain('未接管系统流量')
    // Stop sits below the switches, so they keep their place.
    expect(wrapper.get('[data-testid="takeover-card"] ~ [data-testid="hero-bare-actions"] [data-testid="stop-bare-kernel"]').text()).toBe('停止')
  })

  it('shows clickable active connections count and session cumulative traffic only when connected and non-zero', async () => {
    const { wrapper, store } = await mountHome()

    // Disconnected: live meta hidden.
    expect(wrapper.find('[data-testid="home-active-connections"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="home-session-total"]').exists()).toBe(false)

    // Connected with zero cumulative traffic: shows active connections, omits session total.
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    store.snapshot.value = {
      ...store.snapshot.value,
      connection_total: 14,
      download_total: 0,
      upload_total: 0,
    }
    await flushPromises()

    const connBtn = wrapper.get('[data-testid="home-active-connections"]')
    expect(connBtn.text()).toContain('14')
    expect(wrapper.find('[data-testid="home-session-total"]').exists()).toBe(false)

    // Non-zero cumulative traffic appears cleanly inline.
    store.snapshot.value = {
      ...store.snapshot.value,
      download_total: 1024 * 1024 * 12,
      upload_total: 1024 * 512,
    }
    await flushPromises()
    const total = wrapper.get('[data-testid="home-session-total"]')
    expect(total.text()).toContain('12')
    expect(total.text()).toContain('512')
    expect(total.element.parentElement).toBe(connBtn.element.parentElement)

    // Clicking active connections jumps straight to ConnectionsView.
    await connBtn.trigger('click')
    expect(store.page.value).toBe('connections')
  })

  it('retests current exit node and individual secondary groups in place without opening NodePickerModal', async () => {
    const { wrapper, store } = await mountHome()
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)

    const testNodeSpy = vi.spyOn(store, 'testNode').mockResolvedValue(undefined as never)
    const testGroupSpy = vi.spyOn(store, 'testGroup').mockResolvedValue(undefined as never)

    await wrapper.get('[data-testid="home-retest-primary"]').trigger('click')
    await flushPromises()
    expect(testNodeSpy).toHaveBeenCalledTimes(1)
    expect(document.querySelector('[data-testid="home-node-picker"]')).toBeNull()

    const secondaryGroupBtn = wrapper.find('[data-testid^="home-test-group-"]')
    expect(secondaryGroupBtn.exists()).toBe(true)
    const groupName = secondaryGroupBtn.attributes('data-testid')!.replace('home-test-group-', '')
    await secondaryGroupBtn.trigger('click')
    await flushPromises()
    expect(testGroupSpy).toHaveBeenCalledWith(groupName)
    expect(document.querySelector('[data-testid="home-node-picker"]')).toBeNull()
  })

  it('shows freshly measured offline probe latency on Home after disconnected quick retest without showing idle placeholders', async () => {
    const { wrapper, store, backend } = await mountHome()
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: false,
      kernel_running: false,
      offline_node_test: true,
    }
    await flushPromises()

    // Initial disconnected state: quick retest buttons are available, but no stale/placeholder latency is rendered.
    expect(wrapper.find('[data-testid="home-retest-primary"]').exists()).toBe(true)
    expect(wrapper.find('.home-node-delay').exists()).toBe(false)
    expect(wrapper.find('[data-testid="home-group-delay"]').exists()).toBe(false)

    // Mock offline probe completing with a TCPing latency on the primary exit node.
    const primaryTarget = store.nodeIndex.value.resolve(store.snapshot.value.node_catalog[0]!.name).at(-1) ?? store.snapshot.value.node_catalog[0]!.now
    vi.spyOn(backend, 'testNode').mockImplementation(async (node) => {
      store.snapshot.value = {
        ...store.snapshot.value,
        nodes_error: null,
        node_catalog: store.snapshot.value.node_catalog.map((group) => ({
          ...group,
          nodes: group.nodes.map((item) =>
            item.name === node ? { ...item, delay_ms: 46, delay_kind: 'tcping', failed: false } : item,
          ),
        })),
      }
      return store.snapshot.value
    })

    await wrapper.get('[data-testid="home-retest-primary"]').trigger('click')
    await settle(100)

    const primaryDelay = wrapper.find('.home-node-delay')
    expect(primaryDelay.exists()).toBe(true)
    expect(primaryDelay.text()).toContain('46 ms')
    expect(primaryDelay.text()).toContain('TCP')
    expect(store.testTimes.value[primaryTarget]).toBeTypeOf('number')

    // Secondary manual group offline probe also surfaces its measured latency.
    const secondaryGroupName = '流媒体'
    const secondaryBtn = wrapper.get(`[data-testid="home-test-group-${secondaryGroupName}"]`)
    vi.spyOn(backend, 'testGroup').mockImplementation(async (groupName) => {
      store.snapshot.value = {
        ...store.snapshot.value,
        nodes_error: null,
        node_catalog: store.snapshot.value.node_catalog.map((group) =>
          group.name === groupName
            ? {
                ...group,
                nodes: group.nodes.map((item) => ({ ...item, delay_ms: 72, delay_kind: 'http', failed: false })),
              }
            : group,
        ),
      }
      return store.snapshot.value
    })
    await secondaryBtn.trigger('click')
    await settle(100)

    const secondaryDelay = wrapper.find(`[data-group="${secondaryGroupName}"] [data-testid="home-group-delay"]`)
    expect(secondaryDelay.exists()).toBe(true)
    expect(secondaryDelay.text()).toContain('72 ms')
  })

  it('avoids absolute-positioning chart header over live rates on short mobile viewports and keeps single profile switcher on desktop', async () => {
    const { readFileSync } = await import('node:fs')
    const homeCss = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    const shortBlock = homeCss.slice(homeCss.indexOf('@media (max-height: 800px)'))
    const endOfShort = shortBlock.indexOf('\n}\n')
    expect(shortBlock.slice(0, endOfShort)).not.toContain('position: absolute')
    expect(shortBlock.slice(0, endOfShort)).not.toContain('opacity: 0')

    // Desktop opens profile sheet from single profile-card switcher; compact keeps header pill.
    const desktop = await mountHome({}, false)
    expect(desktop.wrapper.find('[data-testid="mobile-profile-trigger"]').exists()).toBe(false)
    await desktop.wrapper.get('[data-testid="home-profile-switch"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="home-profile-sheet"]')).not.toBeNull()

    const mobile = await mountHome({}, true)
    expect(mobile.wrapper.find('[data-testid="mobile-profile-trigger"]').exists()).toBe(true)
    expect(mobile.wrapper.find('[data-testid="home-profile-switch"]').exists()).toBe(false)
  })

  it('names the profile once on phones, also when it reports no usage', async () => {
    const { wrapper, store } = await mountHome({}, true)
    const name = store.snapshot.value.profiles.find((item) => item.current)!.name
    const title = () => wrapper.get('[data-testid="profile-card"] h2')
    const visibleTitle = () => {
      const copy = title().element.cloneNode(true) as HTMLElement
      copy.querySelectorAll('.sr-only').forEach((node) => node.remove())
      return copy.textContent!.trim()
    }
    expect(wrapper.get('[data-testid="mobile-profile-trigger"]').text()).toContain(name)
    expect(visibleTitle()).toBe('订阅用量')

    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((item) =>
        item.current ? { ...item, kind: 'local', used: null, total: null, expire: null } : item,
      ),
    }
    await flushPromises()
    expect(visibleTitle()).toBe('当前配置')
    // Screen readers still hear which profile the card is about.
    expect(title().text()).toContain(name)
  })
})

describe('HomeView Bento Modular Cockpit (R1, R5, R7)', () => {
  it('places a single profile switcher in the page header on desktop and removes duplicate switch controls from profile-card', async () => {
    const { wrapper, store } = await mountHome()
    const headerSwitch = wrapper.find('.home-title [data-testid="home-profile-switch"]')
    expect(headerSwitch.exists()).toBe(true)
    expect(headerSwitch.text()).toContain(store.current.value!.name)
    expect(wrapper.findAll('[data-testid="home-profile-switch"]')).toHaveLength(1)
    expect(wrapper.find('[data-testid="profile-card"] [data-testid="home-profile-switch"]').exists()).toBe(false)

    await headerSwitch.trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="home-profile-sheet"]')).not.toBeNull()
  })

  it('decouples top Bento cards with fixed side-by-side takeover tiles and inline space-between telemetry meta + stats link', async () => {
    const { wrapper, store } = await mountHome({ statistics: true })
    const status = wrapper.get('[data-testid="home-status"]')
    const heroCard = status.get('[data-testid="home-hero"]')
    const telemetryCard = status.get('[data-testid="home-telemetry"]')

    expect(heroCard.classes()).toContain('home-hero-card')
    expect(telemetryCard.classes()).toContain('home-telemetry-card')

    // Horizontal side-by-side takeover tiles stay in place and show clear active state.
    const proxyTile = heroCard.get('[data-testid="takeover-tile-proxy"]')
    const tunTile = heroCard.get('[data-testid="takeover-tile-tun"]')
    expect(proxyTile.text()).toContain('未开启')
    expect(tunTile.text()).toContain('未开启')

    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)
    expect(proxyTile.classes()).toContain('active')
    expect(proxyTile.text()).toContain('已开启')

    // Telemetry meta places active connections + session totals and "查看统计" on the exact same row.
    const meta = telemetryCard.get('[data-testid="home-live-meta"]')
    const statsBtn = meta.get('[data-testid="open-traffic-stats"]')
    expect(meta.find('[data-testid="home-active-connections"]').exists()).toBe(true)
    expect(telemetryCard.find('[data-testid="traffic-card"] [data-testid="open-traffic-stats"]').exists()).toBe(false)
    await statsBtn.trigger('click')
    await flushPromises()
    expect(store.trafficStatsOpen.value).toBe(true)
  })

  it('renders two-row proxy group Bento tiles with fixed hover action slot (zero name squeezing) and full-width exit node line', async () => {
    const { wrapper } = await mountHome()
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)

    const grid = wrapper.get('[data-testid="home-group-list"]')
    expect(grid.classes()).toContain('home-group-grid')
    expect(grid.classes()).toContain('card')

    const tile = grid.get('[data-group="流媒体"]')
    expect(tile.classes()).toContain('group-tile')
    const top = tile.get('.group-tile-top')
    const slot = top.get('.group-tile-slot')
    expect(top.find('.group-row-name').text()).toBe('流媒体')
    expect(slot.find('[data-testid="home-test-group-流媒体"]').exists()).toBe(true)
    expect(slot.find('[data-testid="pin-group-流媒体"]').exists()).toBe(true)
    // Exit node sits on its own full-width second row outside .group-tile-top.
    expect(top.find('[data-testid="home-group-now"]').exists()).toBe(false)
    expect(tile.find('.group-row-now [data-testid="home-group-now"]').exists()).toBe(true)

    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    // Fixed slot swaps delay for absolute-positioned actions without changing slot width or squeezing group-row-name.
    expect(css).toMatch(/\.shell:not\(\.compact\) \.group-row\.has-actions \.group-tile-slot\s*\{[^}]*min-width:\s*54px;/s)
    expect(css).toMatch(/@media \(hover: hover\)\s*\{\s*\.compact \.group-row\.has-actions \.group-tile-slot\s*\{[^}]*min-width:\s*24px;/s)
    expect(css).toMatch(/\.group-tile-actions\s*\{[^}]*position:\s*absolute;/s)
    // Hover/focus/busy delay fade applies across both wide desktop and narrow compact pointer windows, while touch keeps delay visible.
    expect(css).toMatch(/\n\.group-row\.has-actions:hover \.home-group-delay,\s*\.group-row\.has-actions:focus-visible \.home-group-delay,\s*\.group-row\.has-actions:has\(:focus-visible\) \.home-group-delay,\s*\.group-row\.has-actions:has\(\.home-reveal\[aria-busy='true'\]\) \.home-group-delay\s*\{\s*opacity:\s*0;\s*\}/s)
    expect(css).toMatch(/@media \(hover: none\)\s*\{[^@]*\.group-row\.has-actions:hover \.home-group-delay,[^}]*opacity:\s*1;/s)
    expect(css).toMatch(/\.home-groups \.group-row-now \.chain-box\s*\{[^}]*text-align:\s*left;/s)
  })

  it('guards narrow-window compact group rows against action/delay overlap and lets disabled today-usage note wrap across full Bento card width', async () => {
    // Narrow compact window: has-actions only when test button exists (connected / offline_node_test).
    const compact = await mountHome({}, true)
    compact.store.snapshot.value = {
      ...compact.store.snapshot.value,
      connected: false,
      kernel_running: false,
      offline_node_test: false,
    }
    await flushPromises()
    const compactRowNoActions = compact.wrapper.get('[data-group="流媒体"]')
    expect(compactRowNoActions.classes()).not.toContain('has-actions')
    expect(compactRowNoActions.find('.group-tile-actions').exists()).toBe(false)

    await compact.wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    const compactRowConnected = compact.wrapper.get('[data-group="流媒体"]')
    expect(compactRowConnected.classes()).toContain('has-actions')
    expect(compactRowConnected.find('[data-testid="home-test-group-流媒体"]').exists()).toBe(true)

    // Desktop today-usage-card with recording disabled uses full-width wrapping second row for today-usage-off.
    const desktop = await mountHome({ statistics: false }, false)
    await desktop.store.setHomeTodayUsage(true)
    await settle(150)
    const card = desktop.wrapper.get('[data-testid="today-usage-card"]')
    expect(card.classes()).toContain('home-data-card-note')
    const note = card.get('[data-testid="today-usage-off"]')
    expect(note.classes()).toContain('home-data-note')
    expect(card.find('[data-testid="today-usage-enable"]').exists()).toBe(true)

    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(css).toMatch(/\.home-row-sub\.home-data-note\s*\{[^}]*white-space:\s*normal;/s)
    expect(css).toMatch(/\.shell:not\(\.compact\) \.home-data-card-note > \.home-data-note\s*\{[^}]*grid-column:\s*1 \/ -1;[^}]*grid-row:\s*2;/s)
  })

  it('renders bottom data cards as equal-height Bento strip on desktop and single inset card on compact mobile', async () => {
    const desktop = await mountHome({ statistics: true }, false)
    await desktop.store.setAutoExitIp(true)
    await desktop.store.setHomeTodayUsage(true)
    await settle(150)
    const desktopGrid = desktop.wrapper.get('.home-info-grid')
    expect(desktopGrid.classes()).not.toContain('card')
    const desktopCards = desktopGrid.findAll(':scope > .home-info-card')
    // When today-usage-card is enabled, it owns the Traffic Stats click entry so no duplicate home-traffic-stats card renders.
    expect(desktopCards.map((card) => card.attributes('data-testid'))).toEqual([
      'profile-card',
      'today-usage-card',
      'exit-ip-row',
    ])

    await desktop.store.setHomeTodayUsage(false)
    await settle(100)
    expect(desktopGrid.findAll(':scope > .home-info-card').map((card) => card.attributes('data-testid'))).toEqual([
      'profile-card',
      'exit-ip-row',
      'home-traffic-stats',
    ])

    const mobile = await mountHome({ statistics: true }, true)
    await mobile.store.setAutoExitIp(true)
    await settle(100)
    expect(mobile.wrapper.get('[data-testid="home-group-list"]').classes()).toContain('card')
    expect(mobile.wrapper.get('.home-info-grid').classes()).toContain('card')
  })

  it('leaves zero untranslated Chinese text on English desktop Home across disconnected and connected states', async () => {
    const { wrapper, store } = await mountHome({ systemLocale: 'en', statistics: true }, false)
    const stripDemoNames = (text: string) => text.replace(/节点选择|香港 \d+/g, '')
    expect(wrapper.get('.home-title h1').text()).toBe('Home')
    const switchAria = wrapper.get('[data-testid="home-profile-switch"]').attributes('aria-label') ?? ''
    expect(switchAria.replace(store.current.value!.name, '')).not.toMatch(/[\u4e00-\u9fff]/)
    expect(wrapper.get('[data-testid="home-hero"]').text()).not.toMatch(/[\u4e00-\u9fff]/)
    expect(wrapper.get('[data-testid="home-telemetry"] .home-node-kicker').text()).toContain('Current exit')
    expect(stripDemoNames(wrapper.get('[data-testid="home-telemetry"]').text())).not.toMatch(/[\u4e00-\u9fff]/)
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.get('[data-testid="home-hero"]').text()).not.toMatch(/[\u4e00-\u9fff]/)
    expect(wrapper.get('[data-testid="home-live-meta"]').text()).not.toMatch(/[\u4e00-\u9fff]/)
  })
})

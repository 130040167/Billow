import { flushPromises, mount, type DOMWrapper } from '@vue/test-utils'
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
  it('shows only the import guide without a profile: paste, file and, on phones, scan', async () => {
    const { wrapper, store } = await mountHome({ profiles: false })
    const welcome = wrapper.get('[data-testid="welcome"]')
    expect(wrapper.find('.home-grid').exists()).toBe(false)
    expect(wrapper.find('.page-header').exists()).toBe(false)
    expect(welcome.findAll('p')).toHaveLength(1)
    expect(welcome.get('p').text()).toMatch(/订阅链接.*YAML/)
    expect(welcome.findAll('button').map((button) => button.text())).toEqual(['粘贴链接', '选择文件'])
    expect(welcome.findAll('.btn.primary')).toHaveLength(1)
    await welcome.get('[data-testid="power"]').trigger('click')
    expect(store.adding.value).toBe(true)

    const phone = await mountHome({ profiles: false, platform: 'android' }, true)
    expect(phone.wrapper.get('[data-testid="welcome"]').findAll('button').map((button) => button.text())).toEqual(['粘贴链接', '选择文件', '扫码'])
  })

  it('imports a chosen file from the guide and turns it on', async () => {
    const { wrapper, store } = await mountHome({ profiles: false })
    const input = wrapper.get<HTMLInputElement>('[data-testid="welcome-file-input"]')
    const file = new File(['proxies: []'], '办公室.yaml')
    Object.defineProperty(input.element, 'files', { value: [file] })
    await input.trigger('change')
    await settle(1500)
    expect(store.snapshot.value.profiles.map((item) => item.name)).toEqual(['办公室'])
    expect(store.current.value?.name).toBe('办公室')
    expect(wrapper.find('[data-testid="welcome"]').exists()).toBe(false)
  })

  it('names the profile and its data once, without the port, while preserving custom routes and update details', async () => {
    const { wrapper, store } = await mountHome()
    const status = wrapper.get('[data-testid="home-status"]')
    expect(status.find('.home-takeover-sub').exists()).toBe(false)
    expect(status.get('[data-testid="toggle-tun"]').attributes('title')).toContain('虚拟网卡')
    expect(wrapper.find('[data-testid="copy-proxy-cmd"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('7890')
    const visible = wrapper.element.cloneNode(true) as HTMLElement
    visible.querySelectorAll('.sr-only').forEach((node) => node.remove())
    expect(visible.textContent!.split(store.current.value!.name)).toHaveLength(2)
    const plan = wrapper.get('[data-testid="profile-card"]')
    expect(plan.text()).toContain('订阅余量')
    expect(plan.get('[data-testid="home-plan-value"]').text()).toMatch(/^[\d.]+ GB$/)
    expect(plan.get('[data-testid="home-plan-note"]').text()).toMatch(/^\d+月\d+日到期$/)
    // The size of the plan is one hover or one tap away; updating lives on the page the item opens.
    expect(plan.attributes('title')).toMatch(/^已用 .+ \/ 200 GB（\d+%）$/)
    expect(wrapper.find('[data-testid="update-subscription"]').exists()).toBe(false)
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
    const card = wrapper.get('[data-testid="home-profile-failure"]')
    expect(card.text()).toContain('订阅更新失败')
    expect(card.text()).toContain('上次成功')
    expect(card.find('[title*="最近尝试"]').exists()).toBe(true)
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
  it('shows one statistics entry only while recording is on, connected or not', async () => {
    const { wrapper, store } = await mountHome({ statistics: false })

    expect(store.connected.value).toBe(false)
    expect(store.app.value?.traffic_history).toBe(false)

    const entry = () => wrapper.find('[data-testid="home-traffic-stats"]')
    expect(entry().exists()).toBe(false)
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)
    expect(entry().exists()).toBe(false)

    await store.setTrafficRecording(true)
    await flushPromises()
    expect(entry().text()).toContain('流量统计')
    await entry().trigger('click')
    await flushPromises()
    expect(store.isAt('traffic')).toBe(true)
    store.go('home')

    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(800)
    expect(store.connected.value).toBe(false)
    expect(entry().exists()).toBe(true)

    // Today's usage opens the same statistics, so the extra entry goes.
    await store.setHomeTodayUsage(true)
    await settle(100)
    expect(entry().exists()).toBe(false)
    expect(wrapper.find('[data-testid="today-usage-card"]').exists()).toBe(true)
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
    expect(wrapper.find('[data-testid="home-traffic-stats"]').text()).toContain('Traffic stats')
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
    const card = wrapper.get('[data-testid="profile-card"]')
    expect(card.get('[data-testid="home-custom-profile-summary"]').text()).toBe('1')
    expect(card.text()).toContain('自建节点')
    expect(wrapper.text()).not.toContain('还没有启用配置')
    await card.trigger('click')
    expect(store.page.value).toBe('profiles')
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
    expect(wrapper.get('[data-testid="home-plan-value"]').text()).toBe('88 GB')
    const note = () => wrapper.get('[data-testid="home-plan-note"]')
    vi.setSystemTime(new Date(2027, 4, 20))
    store.snapshot.value = { ...store.snapshot.value }
    store.stop()
    await vi.advanceTimersByTimeAsync(86_400_000)
    expect(note().text()).toBe('6月1日到期')
    expect(note().classes()).not.toContain('warn')
  })

  it('counts the days left with today included, as the profiles page does, when an info node names the last day', async () => {
    const noteAt = async (now: Date) => {
      vi.useFakeTimers({ now })
      const { wrapper, store } = await mountHome()
      store.stop()
      store.snapshot.value = {
        ...store.snapshot.value,
        profiles: store.snapshot.value.profiles.map((item) => (item.current ? { ...item, used: null, total: null, expire: null } : item)),
        node_catalog: store.snapshot.value.node_catalog.map((group, index) => index ? group : {
          ...group,
          nodes: [...group.nodes, { name: '套餐到期：2027-06-01', node_type: 'ss', tags: [], selected: false, delay_ms: null, failed: false }],
        }),
      }
      vi.setSystemTime(now)
      await flushPromises()
      return wrapper.get('[data-testid="home-plan-note"]')
    }
    const cases: [Date, string, string][] = [
      [new Date(2027, 4, 25, 12), '6月1日到期', ''],
      [new Date(2027, 4, 26, 12), '剩 7 天到期', 'warn'],
      [new Date(2027, 4, 31, 0), '剩 2 天到期', 'warn'],
      [new Date(2027, 4, 31, 12), '剩 2 天到期', 'warn'],
      [new Date(2027, 5, 1, 0), '1 天内到期', 'warn'],
      [new Date(2027, 5, 1, 23, 59), '1 天内到期', 'warn'],
      [new Date(2027, 5, 2, 0), '已过期', 'danger'],
    ]
    for (const [now, text, tone] of cases) {
      const note = await noteAt(now)
      expect(note.text(), now.toString()).toBe(text)
      expect(note.classes().filter((name) => name === 'warn' || name === 'danger')).toEqual(tone ? [tone] : [])
      cleanups.splice(0).forEach((cleanup) => cleanup())
    }

    // At midnight after the last day an open page turns by itself.
    const open = await noteAt(new Date(2027, 5, 1, 23, 59))
    await vi.advanceTimersByTimeAsync(60_000)
    expect(open.text()).toBe('已过期')
  })

  it('judges a header expiry by its exact moment', async () => {
    const { wrapper, store } = await mountHome()
    store.stop()
    vi.setSystemTime(new Date(2027, 4, 31, 12))
    const noteFor = async (expire: Date) => {
      store.snapshot.value = {
        ...store.snapshot.value,
        profiles: store.snapshot.value.profiles.map((item) => (item.current ? { ...item, used: null, total: null, expire: expire.getTime() / 1000 } : item)),
      }
      await flushPromises()
      return wrapper.get('[data-testid="home-plan-note"]').text()
    }
    expect(await noteFor(new Date(2027, 5, 1, 12, 1))).toBe('剩 2 天到期')
    expect(await noteFor(new Date(2027, 5, 1, 11))).toBe('1 天内到期')
    expect(await noteFor(new Date(2027, 4, 31, 11, 59))).toBe('已过期')
  })

  it('colors the plan only when data or time runs out', async () => {
    const { wrapper, store } = await mountHome()
    const note = () => wrapper.get('[data-testid="home-plan-note"]')
    const setProfile = async (patch: object) => {
      store.snapshot.value = {
        ...store.snapshot.value,
        profiles: store.snapshot.value.profiles.map((item) => (item.current ? { ...item, ...patch } : item)),
      }
      await flushPromises()
    }
    const inDays = (days: number) => Math.floor(Date.now() / 1000) + days * 86_400
    await setProfile({ used: 84, total: 100, expire: inDays(8) })
    expect(note().text()).toMatch(/^\d+月\d+日到期$/)
    expect(note().classes()).not.toContain('warn')

    // The countdown reaches its last week while Home stays open, without any state update.
    store.stop()
    await vi.advanceTimersByTimeAsync(86_400_000 + 1000)
    expect(note().text()).toBe('剩 7 天到期')
    expect(note().classes()).toContain('warn')

    await setProfile({ used: 85 })
    expect(note().text()).toBe('流量不足 · 已用 85%，剩 7 天到期')
    await setProfile({ used: 100, expire: inDays(-2) })
    expect(note().text()).toBe('流量已用完，已过期')
    expect(note().classes()).toContain('danger')

    // Without a date the line gives the size of the plan.
    await setProfile({ used: 50, expire: null })
    expect(note().text()).toBe('共 100 B')

    // Nothing reported: the item takes no room.
    await setProfile({ used: null, total: null, expire: null })
    expect(wrapper.find('[data-testid="profile-card"]').exists()).toBe(false)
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
    // A state, not a problem: it shares the status line and opens no notice row.
    expect(badge.element.closest('.home-status-line')).not.toBeNull()
    expect(wrapper.find('.home-notices').exists()).toBe(false)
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
    expect(wrapper.find('[data-testid="mobile-profile-trigger"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="home-profile-switch"]').exists()).toBe(true)
    // The sidebar already carries the brand on desktop, so the page is titled by its place.
    expect(wrapper.find('.page-header h1').text()).toBe('首页')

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

  it('keeps one order on every width: connection, usage, groups', async () => {
    for (const compact of [false, true]) {
      const { wrapper } = await mountHome({}, compact)
      const order = wrapper.findAll('.home-grid > *').map((el) => el.attributes('data-testid') ?? el.classes().at(-1))
      expect(order).toEqual(['home-status', 'home-info', 'groups-card'])
    }
    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(css).not.toMatch(/display:\s*contents/)
    expect(css).not.toMatch(/(^|[;{\s])order:/m)
  })

  it('opens the two most severe notices above the connection and folds the rest into one row', async () => {
    const { wrapper, store } = await mountHome()
    expect(wrapper.find('.home-notices').exists()).toBe(false)
    const profile = store.current.value!
    const rows = () => wrapper.findAll('.home-notice').map((row) => row.attributes('data-testid'))
    const more = () => wrapper.find('[data-testid="home-notices-more"]')

    store.syncStatus.value = { ...store.syncStatus.value, phase: 'conflict' }
    store.snapshot.value = {
      ...store.snapshot.value,
      failure_hint: 'port',
      profiles: store.snapshot.value.profiles.map((item) =>
        item.id === profile.id ? { ...item, override_error: 'YAML 第 3 行有误' } : item),
    }
    await flushPromises()
    expect(rows()).toEqual(['home-override-error', 'home-sync-conflict'])
    expect(more().exists()).toBe(false)

    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((item) => (item.id === profile.id ? { ...item, failure: 'HTTP 401' } : item)),
    }
    store.lastActionError.value = '端口 7890 已被占用'
    store.killSwitchBlock.value = { blocking: true, reason: null }
    await flushPromises()
    const notices = wrapper.get('.home-notices')
    expect(notices.element.compareDocumentPosition(wrapper.get('.home-grid').element) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    // Kill Switch and the failed connection are never folded.
    expect(rows()).toEqual(['kill-switch-banner', 'home-failure'])
    expect(more().text()).toBe('另有 3 项')
    expect(more().attributes('aria-expanded')).toBe('false')

    await more().trigger('click')
    expect(rows()).toEqual(['kill-switch-banner', 'home-failure', 'home-profile-failure', 'home-override-error', 'home-sync-conflict'])
    expect(more().text()).toBe('收起')
    for (const row of notices.findAll('.home-notice')) {
      expect(row.get('strong').text()).not.toBe('')
      expect(row.findAll('.home-notice-actions button').length).toBeGreaterThan(0)
    }
    await notices.get('[data-testid="failure-open-settings"]').trigger('click')
    expect(store.settingsFocus.value).toBe('mixed-port')
    store.go('home')
    await notices.get('[data-testid="home-override-fix"]').trigger('click')
    expect(store.overrideRequest.value?.id).toBe(profile.id)

    await more().trigger('click')
    expect(rows()).toHaveLength(2)

    // Once two or fewer are left nothing is folded, and a later one folds again.
    await more().trigger('click')
    const conflict = store.syncStatus.value
    store.killSwitchBlock.value = { blocking: false, reason: null }
    store.lastActionError.value = null
    store.syncStatus.value = { ...conflict, phase: 'idle' }
    await flushPromises()
    expect(rows()).toEqual(['home-profile-failure', 'home-override-error'])
    expect(more().exists()).toBe(false)
    store.syncStatus.value = conflict
    await flushPromises()
    expect(rows()).toEqual(['home-profile-failure', 'home-override-error'])
    expect(more().text()).toBe('另有 1 项')
  })

  it('lists six groups besides the current one on every width and expands the rest in place', async () => {
    for (const compact of [false, true]) {
      const { wrapper, store } = await mountHome({}, compact)
      const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
      store.snapshot.value = {
        ...store.snapshot.value,
        node_catalog: Array.from({ length: 8 }, (_, index) => ({ ...base, name: `组 ${index + 1}` })),
      }
      await flushPromises()
      expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('组 1')
      const rows = () => wrapper.findAll('[data-testid="groups-card"] .group-row')
      expect(rows()).toHaveLength(6)
      expect(rows().map((r) => r.attributes('data-group'))).not.toContain('组 1')
      const expand = wrapper.find('[data-testid="home-groups-expand"]')
      expect(expand.text()).toContain('1')
      await expand.trigger('click')
      expect(rows()).toHaveLength(7)
    }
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
    expect(card.find('[data-testid="today-usage-total"]').text()).toBe('1,000 B')
    expect(card.attributes('title')).toBe('↓ 850 B  ↑ 150 B')
    expect(card.find('[data-testid="today-usage-share"]').text()).toBe('代理占 75%')
    await card.trigger('click')
    expect(store.trafficStatsOpen.value).toBe(true)

    await store.setHomeTodayUsage(false)
    await settle(100)
    expect(wrapper.find('[data-testid="today-usage-card"]').exists()).toBe(false)
  })
})

describe('HomeView connection block (R3)', () => {
  it('keeps status, node, mode and switches in place, with the speed below them only while connected', async () => {
    const { wrapper, store, backend } = await mountHome({ statistics: false }, false)
    const exitSpy = vi.spyOn(backend, 'exitIp')
    const block = wrapper.get('[data-testid="home-status"]')
    const controls = block.get('[data-testid="home-hero"]')
    const telemetry = () => block.find('[data-testid="home-telemetry"]')
    // The same parts in the same order before and after connecting, so nothing below the pointer moves.
    const parts = () => [...controls.element.children].map((el) => el.className)
    const before = parts()
    expect(before).toHaveLength(3)
    for (const id of ['status', 'power', 'hero-node-pill', 'mode-card', 'takeover-card']) {
      expect(controls.find(`[data-testid="${id}"]`).exists()).toBe(true)
    }
    const onlyConnection = () => {
      expect(wrapper.find('[data-testid="exit-ip-row"]').exists()).toBe(false)
      expect(wrapper.text()).not.toMatch(/网络检测|带宽测速|DNS 查询|连接排障|按配置中的规则分流|峰值|128 MB|1\.19\.17/)
    }
    expect(telemetry().exists()).toBe(false)
    expect(block.element.children).toHaveLength(1)
    onlyConnection()

    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)
    expect(parts()).toEqual(before)
    expect([...block.element.children]).toEqual([controls.element, telemetry().element])
    expect(telemetry().find('[data-testid="rates"]').text()).toMatch(/^下载.+上传/)
    expect(telemetry().findAll('.chart-line')).toHaveLength(1)
    onlyConnection()
    expect(exitSpy).not.toHaveBeenCalled()

    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    // The line under the status is one line high, empty or not, and never wraps its items.
    expect(css).toMatch(/\n\.home-status-line\s*\{[^}]*\n  height:\s*20px/)
    expect(css).not.toMatch(/\n\.home-status-line\s*\{[^}]*flex-wrap/)
    expect(css).not.toMatch(/backdrop-filter/)
  })

  it('opens the settings from the name of a switch and only switches with the switch itself', async () => {
    const { wrapper, store } = await mountHome()
    for (const [tile, link, label, tab] of [
      ['takeover-tile-proxy', 'proxy-settings-link', '系统代理', 'proxy'],
      ['takeover-tile-tun', 'tun-settings-link', 'TUN', 'tun'],
    ] as const) {
      const [name, toggle, ...rest] = [...wrapper.get(`[data-testid="${tile}"]`).element.children] as HTMLButtonElement[]
      expect(rest).toEqual([])
      // Two buttons side by side, so the keyboard reaches each on its own.
      expect([name!.tagName, toggle!.tagName, toggle!.getAttribute('role')]).toEqual(['BUTTON', 'BUTTON', 'switch'])
      expect(name!.textContent!.trim()).toBe(label)
      expect(name!.getAttribute('aria-label')).toContain(label)
      const before = [store.snapshot.value.system_proxy, store.snapshot.value.tun]
      await wrapper.get(`[data-testid="${link}"]`).trigger('click')
      expect(store.page.value).toBe('settings')
      expect(store.settingsTab.value).toBe(tab)
      expect([store.snapshot.value.system_proxy, store.snapshot.value.tun]).toEqual(before)
      store.go('home')
    }
    await wrapper.get('[data-testid="toggle-tun"]').trigger('click')
    await settle(800)
    expect(store.snapshot.value.tun).toBe(true)
    expect(store.page.value).toBe('home')
  })

  it('says on Android only that traffic is not covered, with the full state for screen readers', async () => {
    const { wrapper, store } = await mountHome({ platform: 'android' }, true)
    store.stop()
    store.snapshot.value = { ...store.snapshot.value, kernel_running: true, connected: false, vpn: false }
    await flushPromises()
    const line = wrapper.get('[data-testid="hero-eyebrow"]')
    expect(line.text()).toBe('VPN 未开启 · 未接管设备流量')
    expect(line.get('.sr-only').text()).toBe('VPN 未开启 ·')
  })

  it('leaves no untranslated text on an English phone Home, disconnected or connected', async () => {
    const { wrapper } = await mountHome({ systemLocale: 'en' }, true)
    const stripDemoNames = (text: string) => text.replace(/节点选择|香港 \d+/g, '')
    const card = wrapper.get('[data-testid="home-hero"]')
    expect(stripDemoNames(card.text())).not.toMatch(/[\u4e00-\u9fff]/)
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(stripDemoNames(card.text())).not.toMatch(/[\u4e00-\u9fff]/)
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

    await card.find('.home-info-label').trigger('click')
    await flushPromises()
    expect(store.trafficStatsOpen.value).toBe(true)
  })

  it('opens the profiles page, where the subscription is updated, from the plan', async () => {
    const { wrapper, store } = await mountHome()
    const plan = wrapper.get('[data-testid="profile-card"]')
    expect(plan.element.tagName).toBe('BUTTON')
    expect(plan.findAll('button')).toHaveLength(0)
    await plan.trigger('click')
    expect(store.page.value).toBe('profiles')
  })
})

describe('HomeView across desktop and mobile (R3)', () => {
  function sevenGroups(store: Awaited<ReturnType<typeof mountHome>>['store']) {
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: Array.from({ length: 7 }, (_, index) => ({ ...base, name: `组 ${index + 1}` })),
    }
  }

  it('connects with one tap on Android and iOS and shows the live speed in the same block', async () => {
    for (const platform of ['android', 'ios'] as const) {
      const { wrapper, store } = await mountHome({ platform: platform === 'android' ? 'android' : 'desktop' }, true)
      // The demo backend has no iOS, so its snapshot is turned into one after each step.
      const asPlatform = async () => {
        if (platform !== 'ios') return
        store.snapshot.value = { ...store.snapshot.value, platform: 'ios', packet_tunnel: true }
        await flushPromises()
      }
      await asPlatform()
      expect(wrapper.find('.page.home').classes()).not.toContain('home-soft')
      expect(wrapper.find('[data-testid="home-soft-node"]').exists()).toBe(false)

      const hero = wrapper.find('[data-testid="home-hero"]')
      const power = hero.find('[data-testid="power"]')
      expect(power.exists()).toBe(true)
      expect(power.classes()).toContain('off')
      expect(hero.find('[data-testid="status"]').text()).toBe('未连接')
      expect(hero.find('[data-testid="mode-segmented"]').exists()).toBe(true)

      const telemetry = () => wrapper.find('[data-testid="home-telemetry"]')
      expect(telemetry().exists()).toBe(false)
      expect(wrapper.find('[data-testid="takeover-card"]').exists()).toBe(false)
      expect(wrapper.findAll('[data-testid="hero-node-pill"]')).toHaveLength(1)

      await power.trigger('click')
      await settle(1500)
      await asPlatform()
      expect(store.connected.value).toBe(true)
      expect(wrapper.find('[data-testid="power"]').classes()).toContain('on')
      expect(wrapper.find('[data-testid="runtime-uptime"]').exists()).toBe(true)
      expect(telemetry().find('[data-testid="rates"]').exists()).toBe(true)
      expect(telemetry().find('[data-testid="traffic-card"] .chart-line').exists()).toBe(true)
    }
  })

  it('plots post-connect samples over the whole width on both desktop and mobile', async () => {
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
      const d = wrapper.find('[data-testid="traffic-card"] .chart-line').attributes('d')!
      // The first seconds already span the whole chart instead of a stub in the corner.
      const xs = (d.match(/[MC][^MC]*/g) ?? []).map((segment) => Number(segment.slice(1).trim().split(/[\s,]+/).at(-2)))
      expect(xs).toHaveLength(8)
      expect(xs[0]).toBe(0)
      expect(xs.at(-1)).toBe(600)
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

  it('keeps 18 groups to six one-line rows on phones and truncates long names', async () => {
    const { wrapper, store } = await mountHome({ platform: 'android' }, true)
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    const longNode = '🇭🇰 香港|relay-01->exit-02 专线节点名称特别长的一个节点 01'
    const longGroup = 'DEMO 一个特别特别长的代理组名称用于测试截断'
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: Array.from({ length: 18 }, (_, index) => ({
        ...base,
        name: index === 1 ? longGroup : `组 ${index + 1}`,
        now: index <= 1 ? longNode : base.now,
        nodes: index <= 1 ? [...base.nodes, { ...base.nodes[0]!, name: longNode }] : base.nodes,
      })),
    }
    await flushPromises()

    const rows = wrapper.findAll('[data-testid="groups-card"] .group-row')
    expect(rows).toHaveLength(6)
    // Primary group (组 1) is in hero-node-pill; secondary rows start at index 1 without duplication (R2).
    for (const row of rows) {
      expect(row.find('.group-mark').exists()).toBe(false)
      expect(row.find('.list-row-subtitle').exists()).toBe(false)
    }
    // Long names stay whole in the DOM (title for the full text) and are cut by CSS ellipsis.
    expect(rows[0]!.find('.list-row-title').attributes('title')).toBe(longGroup)
    expect(rows[0]!.find('[data-testid="home-group-now"] .chain-exit').text()).toContain('relay-01->exit-02')
    const pill = wrapper.find('[data-testid="hero-node-pill"]')
    expect(pill.get('.home-node-name .chain-exit').text()).toBe(longNode)
    expect(pill.get('[data-testid="chain-path"]').attributes('title')).toContain('🇭🇰')
    // FlagText renders the bundled vector flag inline instead of a hand-drawn RegionFlag.
    expect(pill.find('.region-flag').exists()).toBe(false)
    expect(pill.get('.flag-emoji').attributes('aria-label')).toBe('🇭🇰')
  })

  it('keeps compact mobile proxy groups clean (pinned first, no pin/type/empty-delay clutter) and opens NodePickerModal', async () => {
    const { wrapper, store } = await mountHome({ platform: 'android' }, true)
    store.setHomePinnedGroups(['组 6'])
    sevenGroups(store)
    await flushPromises()

    const card = wrapper.find('[data-testid="groups-card"]')
    // Pinned group (组 6) is promoted to primaryNode without repeating in the group list below (R2).
    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('组 6')
    const rows = card.findAll('.group-row')
    expect(rows.map((row) => row.attributes('data-group'))).toEqual(['组 1', '组 2', '组 3', '组 4', '组 5', '组 7'])
    for (const row of rows) {
      expect(row.find('[data-testid="home-group-now"]').exists()).toBe(true)
      expect(row.find('.group-pin-btn').exists()).toBe(false)
    }
    // Disconnected: no "—" placeholder delay.
    expect(card.findAll('[data-testid="home-group-delay"]')).toHaveLength(0)
    expect(card.text()).not.toContain('—')
    expect(wrapper.find('[data-testid="home-groups-expand"]').exists()).toBe(false)
    expect(card.get('[data-testid="home-all-groups"]').text()).toBe('全部')

    // Fixed groups keep their hook; tapping a row opens the node picker.
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: store.snapshot.value.node_catalog.map((group) =>
        group.name === '组 1' ? { ...group, fixed: group.now } : group,
      ),
    }
    await flushPromises()
    expect(card.find('[data-group="组 1"] [data-testid="home-group-fixed"]').exists()).toBe(true)

    await card.find('[data-group="组 2"] .list-row-hit').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="home-node-picker"]')).not.toBeNull()

    // Connected: 测速 stays in the section header.
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(card.find('[data-testid="home-test-all"]').text()).toContain('测速')
    expect(card.findAll('[data-testid="home-group-delay"]').every((delay) => delay.text() !== '—')).toBe(true)
  })

  it('lists six desktop groups with pins and an expand row', async () => {
    const { wrapper, store } = await mountHome()
    const base = store.snapshot.value.node_catalog.find((group) => group.kind === 'manual' && !group.hidden)!
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: Array.from({ length: 8 }, (_, index) => ({ ...base, name: `组 ${index + 1}` })),
    }
    await flushPromises()
    expect(wrapper.get('[data-testid="hero-node-pill"]').text()).toContain('组 1')
    expect(wrapper.findAll('[data-testid="groups-card"] .group-row')).toHaveLength(6)
    expect(wrapper.find('[data-testid="pin-group-组 2"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="home-groups-expand"]').exists()).toBe(true)
  })

  it('does not repeat group.name in its row on compact Home when an auto group has empty now', async () => {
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
      expect(row.find('.list-row-title').text()).toBe(emptyName)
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
      expect(row.find('.list-row-title').text()).toBe(emptyName)
      expect(row.find('[data-testid="home-group-now"]').exists()).toBe(false)
      expect(row.text()).not.toContain('—')
    }
  })

  it('gives the controls of phones and touch tablets a full touch target', async () => {
    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(css).toMatch(/\.compact \.home-profile-switch\s*\{[^}]*min-height:\s*var\(--touch-min\)/)
    const start = css.indexOf('@media (hover: none), (max-width: 759px) {')
    expect(start).toBeGreaterThan(-1)
    const touch = css.slice(start, css.indexOf('\n}\n', start))
    // Disconnect is as high as it can be tapped, without an invisible edge.
    expect(touch).toMatch(/\.home-power\s*\{[^}]*height:\s*var\(--touch-min\)/)
    expect(touch).toMatch(/\.home-takeover-label::after\s*\{[^}]*inset:\s*calc\(\(100% - var\(--touch-min\)\) \/ 2\)/)
    expect(touch).toMatch(/\.home-rates\s*\{[^}]*min-height:\s*var\(--touch-min\)/)
    for (const target of ['.icon-btn', '.link-btn', '.home-lan > .link-btn', '.list-row-reveal', '.grouped-list-action > .link-btn', '.toggle::before']) {
      expect(touch).toContain(target)
    }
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

describe('HomeView quick actions: speed area, retest, pin and the group menu', () => {
  it('shows modes as plain text and keeps row actions in the DOM until hover or focus', async () => {
    const { wrapper } = await mountHome()
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.find('[data-testid="mode-segmented"] svg').exists()).toBe(false)
    const row = wrapper.get('[data-group="流媒体"]')
    for (const id of ['home-test-group-流媒体', 'pin-group-流媒体']) {
      expect(row.get('.list-row-reveal').find(`[data-testid="${id}"]`).exists()).toBe(true)
      expect(row.get(`[data-testid="${id}"]`).attributes('aria-label')).toBeTruthy()
    }
    expect(wrapper.get('[data-testid="home-retest-primary"]').classes()).toContain('home-reveal')
    await row.get('.list-row-hit').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="home-node-picker"]')).not.toBeNull()

    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    expect(css).toMatch(/\n\.home-reveal,\n[^{]*\{[^}]*opacity:\s*0;/)
    expect(css).toMatch(/\.home-node-row:is\(:hover, :focus-within\) :is\(\.home-reveal, \.home-more\)/)
  })

  it('keeps test and pin of the current node off touch screens and clear of its name elsewhere', async () => {
    const { wrapper, store } = await mountHome()
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    store.toggleHomePinnedGroup('节点选择')
    await flushPromises()
    const row = wrapper.get('.home-node-row')
    expect(row.findAll('.home-node-actions > .icon-btn').map((button) => button.attributes('data-testid')))
      .toEqual(['home-retest-primary', 'pin-group-节点选择'])
    // Their distance from the edge assumes this slot, so it is there without a delay too.
    expect(row.find('.home-node-slot').exists()).toBe(true)
    // A tablet has the wide layout but no hover: the menu button is its keyboard and screen reader entry.
    const more = row.get('[data-testid="home-primary-more"]')
    vi.spyOn(more.element, 'getBoundingClientRect').mockReturnValue(new DOMRect(300, 200, 40, 40))
    await more.trigger('click')
    expect(document.querySelector('[role="menu"]')?.getAttribute('aria-label')).toBe('节点选择')
    expect(inBody('home-group-menu-pin')!.textContent).toContain('取消置顶')
    const menu = wrapper.findAllComponents({ name: 'ContextMenu' }).find((item) => item.props('open'))!
    expect(menu.props()).toMatchObject({ x: 300, y: 244 })

    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8').replace(/\r\n/g, '\n')
    expect(css).toMatch(/@media \(hover: none\) \{[^@]*\n  \.home-node-actions \{\s*display: none;/)
    expect(css).toMatch(/\.home-node-row:has\(> \.home-node-actions > :nth-child\(2\)\) \.home-node-text \{\s*margin-right: calc\(var\(--icon-btn-sm\) \* 2/)
    expect(css).toMatch(/\.home-node-actions \{[^}]*right: calc\(var\(--node-slot\) \+ 30px\)/)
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
    // Stop shares the status line, so the switches keep their place.
    expect(wrapper.get('.home-status-line [data-testid="stop-bare-kernel"]').text()).toBe('停止')
  })

  it('opens the connections from anywhere in the speed area, by pointer and by keyboard', async () => {
    const { wrapper, store } = await mountHome()
    expect(wrapper.find('[data-testid="home-active-connections"]').exists()).toBe(false)
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)

    // The count and the traffic of this session are on the page it opens.
    expect(wrapper.get('[data-testid="home-status"]').text()).not.toMatch(/个连接|已用/)
    const go = vi.spyOn(store, 'go')
    const button = wrapper.get('[data-testid="home-active-connections"]')
    expect(button.element.tagName).toBe('BUTTON')
    expect(button.text()).toContain('查看实时连接')
    for (const target of [button, wrapper.get('[data-testid="traffic-card"] .chart')]) {
      go.mockClear()
      await target.trigger('click')
      expect(go.mock.calls).toEqual([['connections']])
      expect(store.isAt('connections')).toBe(true)
      store.go('home')
    }
  })

  /** A finger held on an element, then lifted; the browser sends the click last. */
  async function hold(el: Pick<DOMWrapper<Element>, 'element' | 'trigger'>, ms: number, move = 0) {
    await el.trigger('pointerdown', { button: 0, pointerType: 'touch', clientX: 40, clientY: 60 })
    if (move) await el.trigger('pointermove', { pointerType: 'touch', clientX: 40, clientY: 60 + move })
    await settle(ms)
    await el.trigger('pointerup', { pointerType: 'touch' })
    const lift = new Event('touchend', { bubbles: true, cancelable: true })
    el.element.dispatchEvent(lift)
    // A prevented touchend sends no emulated mouse events.
    if (!lift.defaultPrevented) await el.trigger('click')
    await flushPromises()
  }
  const inBody = <T extends HTMLElement>(id: string) => document.querySelector<T>(`[data-testid="${id}"]`)

  it('opens test and pin with a long press on a group row, and the node picker with a tap', async () => {
    for (const compact of [true, false]) {
      const { wrapper, store } = await mountHome({}, compact)
      await wrapper.get('[data-testid="power"]').trigger('click')
      await settle(1500)
      const testGroup = vi.spyOn(store, 'testGroup').mockResolvedValue(undefined as never)
      const hit = () => wrapper.get('[data-group="流媒体"] .list-row-hit')

      await hold(hit(), 600)
      expect(document.querySelector('[role="menu"]')?.getAttribute('aria-label')).toBe('流媒体')
      expect(inBody('home-node-picker')).toBeNull()
      inBody('home-group-menu-test')!.click()
      await flushPromises()
      expect(testGroup).toHaveBeenCalledWith('流媒体')
      expect(document.querySelector('[role="menu"]')).toBeNull()

      await hold(hit(), 600)
      expect(inBody('home-group-menu-pin')!.textContent).toContain('置顶')
      inBody('home-group-menu-pin')!.click()
      await flushPromises()
      expect(store.homePinnedGroups.value).toEqual(['流媒体'])

      // Pinned, it is the current node above the list, where the same press unpins it.
      await hold(wrapper.get('[data-testid="hero-node-pill"]'), 600)
      expect(inBody('home-group-menu-pin')!.textContent).toContain('取消置顶')
      inBody('home-group-menu-pin')!.click()
      await flushPromises()
      expect(store.homePinnedGroups.value).toEqual([])

      // Scrolling and a tap are no long press.
      await hold(hit(), 600, 30)
      expect(document.querySelector('[role="menu"]')).toBeNull()
      expect(inBody('home-node-picker')).not.toBeNull()
      cleanups.splice(0).forEach((cleanup) => cleanup())
      localStorage.clear()
    }
  })

  it('gives phones a button with the same menu for the keyboard and screen readers', async () => {
    const { wrapper, store } = await mountHome({ platform: 'android' }, true)
    store.snapshot.value = { ...store.snapshot.value, offline_node_test: false }
    await flushPromises()
    for (const [id, group] of [['home-group-more-流媒体', '流媒体'], ['home-primary-more', '节点选择']] as const) {
      const more = wrapper.get(`[data-testid="${id}"]`)
      expect(more.attributes('aria-label')).toBe(`${group} · 更多操作`)
      expect(more.attributes('aria-expanded')).toBe('false')
      await more.trigger('click')
      expect(more.attributes('aria-expanded')).toBe('true')
      expect(document.querySelector('[role="menu"]')?.getAttribute('aria-label')).toBe(group)
      // Without a kernel the menu says why it cannot test.
      expect(inBody('home-group-menu-test')!.getAttribute('aria-disabled')).toBe('true')
      expect(inBody('home-group-menu-test')!.textContent).toContain('未连接')
      document.querySelector('[role="menu"]')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
      await flushPromises()
      expect(document.querySelector('[role="menu"]')).toBeNull()
    }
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
    const name = store.current.value!.name
    const mentions = () => {
      const copy = wrapper.element.cloneNode(true) as HTMLElement
      copy.querySelectorAll('.sr-only').forEach((node) => node.remove())
      return copy.textContent!.split(name).length - 1
    }
    expect(wrapper.get('[data-testid="mobile-profile-trigger"]').text()).toBe(name)
    expect(mentions()).toBe(1)
    // Screen readers still hear which profile the figure is about.
    expect(wrapper.get('[data-testid="profile-card"]').text()).toContain(name)

    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((item) =>
        item.current ? { ...item, kind: 'local', used: null, total: null, expire: null } : item,
      ),
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="profile-card"]').exists()).toBe(false)
    expect(mentions()).toBe(1)
  })
})

describe('HomeView header and usage (R1, R3)', () => {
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

  it('offers to turn recording on from the usage item, and sums up what is recorded', async () => {
    const { wrapper, store } = await mountHome({ statistics: false }, false)
    await store.setHomeTodayUsage(true)
    await settle(150)
    expect(wrapper.find('[data-testid="today-usage-card"]').exists()).toBe(false)
    const enable = wrapper.get('[data-testid="today-usage-enable"]')
    expect(enable.get('[data-testid="today-usage-off"]').text()).toBe('开启后开始统计')
    await enable.trigger('click')
    await settle(150)
    expect(store.app.value?.traffic_history).toBe(true)
    expect(wrapper.find('[data-testid="today-usage-card"]').exists()).toBe(true)
  })

  it('shows only usage items that are on and have data, and drops the block when none is left', async () => {
    const { wrapper, store } = await mountHome({ statistics: true }, false)
    const labels = () => wrapper.findAll('.home-info > .home-info-item > .home-info-label').map((label) => {
      const copy = label.element.cloneNode(true) as HTMLElement
      copy.querySelectorAll('.sr-only').forEach((node) => node.remove())
      return copy.textContent
    })
    await store.setAutoExitIp(true)
    await store.setHomeTodayUsage(true)
    await settle(150)
    expect(labels()).toEqual(['订阅余量', '今日用量', '出口 IP'])
    await store.setHomeTodayUsage(false)
    await settle(100)
    expect(labels()).toEqual(['订阅余量', '出口 IP', '流量统计'])

    await store.setAutoExitIp(false)
    await store.setTrafficRecording(false)
    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((item) => ({ ...item, used: null, total: null, expire: null })),
    }
    await flushPromises()
    expect(wrapper.find('.home-info').exists()).toBe(false)
  })

  it('leaves zero untranslated Chinese text on English desktop Home across disconnected and connected states', async () => {
    const { wrapper, store } = await mountHome({ systemLocale: 'en', statistics: true }, false)
    const stripDemoNames = (text: string) => text.replace(/节点选择|香港 \d+/g, '')
    expect(wrapper.get('.home-title h1').text()).toBe('Home')
    const switchAria = wrapper.get('[data-testid="home-profile-switch"]').attributes('aria-label') ?? ''
    expect(switchAria.replace(store.current.value!.name, '')).not.toMatch(/[\u4e00-\u9fff]/)
    expect(stripDemoNames(wrapper.get('[data-testid="home-hero"]').text())).not.toMatch(/[\u4e00-\u9fff]/)
    expect(wrapper.get('.home-node-kicker').text()).toContain('Current node')
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(stripDemoNames(wrapper.get('[data-testid="home-hero"]').text())).not.toMatch(/[\u4e00-\u9fff]/)
    expect(wrapper.get('[data-testid="home-telemetry"]').text()).not.toMatch(/[\u4e00-\u9fff]/)
  })
})

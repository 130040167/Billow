import { flushPromises, mount, type DOMWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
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

describe('HomeView T4 refinements (R1, R3, R4)', () => {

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
})

describe('HomeView one-screen layout (R3)', () => {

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
})

describe('HomeView across desktop and mobile (R3)', () => {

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
})

describe('HomeView quick actions: speed area, retest, pin and the group menu', () => {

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
})

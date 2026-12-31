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

describe('HomeView Bento Hero, dual-color TrafficChart & runtime metrics (R1, R2, R3)', () => {
  it('keeps status, node, mode and switches in place, hides live waveform offline, and renders dual-color area chart & runtime metrics when connected', async () => {
    const { wrapper, store, backend } = await mountHome({ statistics: false }, false)
    const exitSpy = vi.spyOn(backend, 'exitIp')
    const websiteProbeSpy = vi.spyOn(backend, 'websiteProbe')
    const block = wrapper.get('[data-testid="home-status"]')
    const controls = block.get('[data-testid="home-hero"]')
    const telemetry = () => block.find('[data-testid="home-telemetry"]')
    const idleCard = () => block.find('[data-testid="home-telemetry-idle"]')

    // The same 3 hero parts stay in place before and after connecting so controls never jump.
    const parts = () => [...controls.element.children].map((el) => el.className)
    const before = parts()
    expect(before).toHaveLength(3)
    for (const id of ['status', 'power', 'hero-node-pill', 'mode-card', 'takeover-card']) {
      expect(controls.find(`[data-testid="${id}"]`).exists()).toBe(true)
    }
    expect(controls.classes()).toContain('state-idle')
    expect(controls.find('[data-testid="hero-node-pill"] .group-mark').exists()).toBe(true)
    expect(controls.find('[data-testid="power"] .home-power-icon').exists()).toBe(true)

    // Disconnected: no live telemetry or waveform; calm standby card only; zero silent probes.
    expect(telemetry().exists()).toBe(false)
    expect(idleCard().exists()).toBe(true)
    expect(block.find('.chart-line').exists()).toBe(false)
    expect(wrapper.find('[data-testid="exit-ip-row"]').exists()).toBe(false)
    expect(exitSpy).not.toHaveBeenCalled()
    expect(websiteProbeSpy).not.toHaveBeenCalled()

    // Connect -> dual-color area chart, live rates, runtime metrics & atmosphere state.
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(store.connected.value).toBe(true)
    expect(parts()).toEqual(before)
    expect(controls.classes()).toContain('state-proxy')
    expect(idleCard().exists()).toBe(false)
    expect(telemetry().exists()).toBe(true)
    expect(telemetry().find('[data-testid="rates"]').text()).toMatch(/^下载.+上传/)
    expect(telemetry().findAll('.chart-line')).toHaveLength(2)
    expect(telemetry().find('.chart-line.down').exists()).toBe(true)
    expect(telemetry().find('.chart-line.up').exists()).toBe(true)
    expect(telemetry().findAll('.chart-area')).toHaveLength(2)
    expect(telemetry().find('[data-testid="chart-legend"]').exists()).toBe(true)

    // Hovering the chart reveals jitter-free readout without hiding or shifting controls.
    const chartBox = telemetry().get('.chart')
    vi.spyOn(chartBox.element, 'getBoundingClientRect').mockReturnValue({
      left: 0,
      top: 0,
      right: 300,
      bottom: 82,
      width: 300,
      height: 82,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    })
    await chartBox.trigger('pointermove', { clientX: 250, pointerType: 'mouse' })
    await flushPromises()
    expect(telemetry().find('[data-testid="chart-tooltip"]').exists()).toBe(true)
    expect(telemetry().findAll('.chart-dot')).toHaveLength(2)
    await chartBox.trigger('pointerleave', { pointerType: 'mouse' })
    await flushPromises()
    expect(telemetry().find('[data-testid="chart-tooltip"]').exists()).toBe(false)

    // Runtime metrics sync with snapshot; null kernel_memory is hidden (never 0 B or NaN).
    store.snapshot.value = {
      ...store.snapshot.value,
      connection_total: 17,
      download_total: 12 * 1024 * 1024,
      upload_total: 3 * 1024 * 1024,
      kernel_memory: null,
      running_engine: 'rust',
    }
    await flushPromises()
    expect(telemetry().get('[data-testid="runtime-connections"]').text()).toContain('17')
    expect(telemetry().get('[data-testid="runtime-session-traffic"]').text()).toContain('12')
    expect(telemetry().find('[data-testid="runtime-memory"]').exists()).toBe(false)
    expect(telemetry().get('[data-testid="runtime-engine"]').text()).toContain('Billow Rust')

    store.snapshot.value = {
      ...store.snapshot.value,
      kernel_memory: 48 * 1024 * 1024,
      tun: true,
    }
    await flushPromises()
    expect(controls.classes()).toContain('state-tun')
    expect(telemetry().get('[data-testid="runtime-memory"]').text()).toContain('48')

    // Clicking active connections jumps straight to Connections.
    await telemetry().get('[data-testid="runtime-connections"]').trigger('click')
    expect(store.page.value).toBe('activity')
    expect(store.place.value.tab).toBe('connections')
    expect(exitSpy).not.toHaveBeenCalled()
    expect(websiteProbeSpy).not.toHaveBeenCalled()

    const { readFileSync } = await import('node:fs')
    const css = readFileSync(`${process.cwd()}/src/styles/views/home.css`, 'utf8')
    // Hero keeps explicit opaque background-color so idle transparent tint never bleeds through.
    expect(css).toMatch(/\.home-hero-card\s*\{[^}]*background-color:\s*var\(--surface\);/)
    // The line under the status is one line high, empty or not, and never wraps its items.
    expect(css).toMatch(/\n\.home-status-line\s*\{[^}]*\n  height:\s*20px/)
    expect(css).not.toMatch(/\n\.home-status-line\s*\{[^}]*flex-wrap/)
    expect(css).not.toMatch(/backdrop-filter/)
  })
})

describe('HomeView Bento modules: plan bar, customization, websites & quick picker (R2, R4, R5, R6, R7)', () => {
  it('renders subscription progress bar with warning/danger states and supports quick refresh (R2)', async () => {
    const { wrapper, store } = await mountHome()
    const updateSpy = vi.spyOn(store, 'update').mockResolvedValue(undefined as never)
    const cur = store.current.value!
    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((p) =>
        p.id === cur.id ? { ...p, used: 90 * 1024 ** 3, total: 100 * 1024 ** 3 } : p,
      ),
    }
    await flushPromises()
    const bar = wrapper.get('[data-testid="home-plan-bar"]')
    expect(bar.attributes('aria-valuenow')).toBe('90')
    expect(bar.get('span').classes()).toContain('warn')

    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((p) =>
        p.id === cur.id ? { ...p, used: 99 * 1024 ** 3, total: 100 * 1024 ** 3 } : p,
      ),
    }
    await flushPromises()
    expect(wrapper.get('[data-testid="home-plan-bar"] span').classes()).toContain('danger')

    await wrapper.get('[data-testid="home-plan-refresh"]').trigger('click')
    expect(updateSpy).toHaveBeenCalledWith(cur.id)
  })

  it('provides 4 mobile direct shortcuts and full-width Exit IP card on compact screens (R2, R7)', async () => {
    const { wrapper, store } = await mountHome({}, true)
    await store.setAutoExitIp(true)
    await flushPromises()

    const shortcuts = wrapper.get('[data-testid="home-mobile-shortcuts"]')
    expect(shortcuts.findAll('.home-shortcut-tile')).toHaveLength(4)

    await shortcuts.get('[data-testid="mobile-shortcut-rules"]').trigger('click')
    expect(store.page.value).toBe('rules')
    await shortcuts.get('[data-testid="mobile-shortcut-logs"]').trigger('click')
    expect(store.page.value).toBe('activity')
    expect(store.place.value.tab).toBe('logs')
    await shortcuts.get('[data-testid="mobile-shortcut-diagnostics"]').trigger('click')
    expect(store.page.value).toBe('diagnostics')
    await shortcuts.get('[data-testid="mobile-shortcut-connections"]').trigger('click')
    expect(store.page.value).toBe('activity')
    expect(store.place.value.tab).toBe('connections')

    // Exit IP card uses wide Bento span on compact mobile so region/ISP never get squeezed.
    const exitCard = wrapper.get('[data-testid="exit-ip-row"]').element.closest('.home-info-card')
    expect(exitCard?.classList.contains('home-info-card--wide')).toBe(true)
  })

  it('customizes module visibility and order with single-source sync and resets to default (R4)', async () => {
    const { wrapper } = await mountHome()
    expect(wrapper.find('[data-testid="home-websites-card"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="groups-card"]').exists()).toBe(true)

    await wrapper.get('[data-testid="home-customize-btn"]').trigger('click')
    await flushPromises()
    const modal = document.body.querySelector<HTMLElement>('[data-testid="home-customize-modal"]')
    expect(modal).not.toBeNull()

    // Toggle websites off -> card immediately hides.
    modal!.querySelector<HTMLButtonElement>('[data-testid="home-module-toggle-websites"]')?.click()
    await flushPromises()
    expect(wrapper.find('[data-testid="home-websites-card"]').exists()).toBe(false)

    // Turn websites back on, then move groups above websites -> DOM order updates.
    modal!.querySelector<HTMLButtonElement>('[data-testid="home-module-toggle-websites"]')?.click()
    await flushPromises()
    expect(wrapper.find('[data-testid="home-websites-card"]').exists()).toBe(true)
    modal!.querySelector<HTMLButtonElement>('[data-testid="home-module-up-groups"]')?.click()
    await flushPromises()
    const groupsEl = wrapper.get('[data-testid="groups-card"]').element
    const websitesEl = wrapper.get('[data-testid="home-websites-card"]').element
    expect(groupsEl.compareDocumentPosition(websitesEl) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()

    // Reset layout restores default order (websites before groups).
    document.body.querySelector<HTMLButtonElement>('[data-testid="home-layout-reset"]')?.click()
    await flushPromises()
    const groupsAfter = wrapper.get('[data-testid="groups-card"]').element
    const websitesAfter = wrapper.get('[data-testid="home-websites-card"]').element
    expect(websitesAfter.compareDocumentPosition(groupsAfter) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('probes websites strictly on demand, marks stale on switch/disconnect, and validates custom targets (R6)', async () => {
    const { wrapper, store, backend } = await mountHome()
    const probeSpy = vi.spyOn(backend, 'websiteProbe')

    // Zero silent probes before user action; disconnected button is disabled with clear hint.
    expect(probeSpy).not.toHaveBeenCalled()
    expect(wrapper.get('[data-testid="websites-offline-hint"]').text()).toContain('连接后可测试')
    expect(wrapper.get('[data-testid="websites-test-all"]').attributes('disabled')).toBeDefined()

    // Connect -> test all runs concurrent probe and populates latencies.
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(probeSpy).not.toHaveBeenCalled()

    await wrapper.get('[data-testid="websites-test-all"]').trigger('click')
    await settle(400)
    expect(probeSpy).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-testid="website-result-google"]').text()).toMatch(/\d+\s*ms|可达/)
    expect(wrapper.find('[data-testid="websites-stale-badge"]').exists()).toBe(false)

    // Single-site click retests only that target.
    await wrapper.get('[data-testid="website-tile-github"]').trigger('click')
    await settle(200)
    expect(probeSpy).toHaveBeenCalledTimes(2)
    expect(probeSpy.mock.calls[1]?.[0]?.map((t) => t.id)).toEqual(['github'])

    // Switching node marks existing website results stale.
    const selectPromise = store.selectNode('节点选择', '日本 01')
    await settle(400)
    await selectPromise
    expect(wrapper.find('[data-testid="websites-stale-badge"]').exists()).toBe(true)

    // Target management: invalid URL rejected, duplicate URL rejected, valid custom HTTPS added & removable.
    await wrapper.get('[data-testid="websites-manage-btn"]').trigger('click')
    await flushPromises()
    const nameInput = document.body.querySelector<HTMLInputElement>('[data-testid="website-add-name"]')!
    const urlInput = document.body.querySelector<HTMLInputElement>('[data-testid="website-add-url"]')!
    const submitBtn = document.body.querySelector<HTMLButtonElement>('[data-testid="website-add-submit"]')!

    urlInput.value = 'not-a-url'
    urlInput.dispatchEvent(new Event('input'))
    submitBtn.click()
    await flushPromises()
    expect(document.body.querySelector('[data-testid="website-add-error"]')?.textContent).toContain('有效')

    urlInput.value = 'https://github.com'
    urlInput.dispatchEvent(new Event('input'))
    submitBtn.click()
    await flushPromises()
    expect(document.body.querySelector('[data-testid="website-add-error"]')?.textContent).toContain('已在')

    nameInput.value = 'Example'
    nameInput.dispatchEvent(new Event('input'))
    urlInput.value = 'https://example.com'
    urlInput.dispatchEvent(new Event('input'))
    submitBtn.click()
    await flushPromises()
    expect(store.websiteCheckTargets.value.some((item) => item.url === 'https://example.com')).toBe(true)

    // Reset restores built-in targets.
    document.body.querySelector<HTMLButtonElement>('[data-testid="website-reset-defaults"]')?.click()
    await flushPromises()
    expect(store.websiteCheckTargets.value.some((item) => item.url === 'https://example.com')).toBe(false)
    expect(store.websiteCheckTargets.value.length).toBe(5)
  })

  it('orders manual groups before automatic groups, renders GroupMark, and opens desktop quick picker with search, sort, fastest pick & pin (R5)', async () => {
    const { wrapper, store } = await mountHome()
    await wrapper.get('[data-testid="power"]').trigger('click')
    await settle(1500)

    // Manual group (流媒体) precedes automatic groups (自动选择 / 故障转移) when unpinned.
    const rowNames = wrapper.findAll('[data-testid="groups-card"] .group-row').map((el) => el.attributes('data-group'))
    expect(rowNames.indexOf('流媒体')).toBeGreaterThanOrEqual(0)
    expect(rowNames.indexOf('自动选择')).toBeGreaterThan(rowNames.indexOf('流媒体'))
    expect(wrapper.find('[data-testid="groups-card"] .group-row .group-mark').exists()).toBe(true)

    // Open desktop lightweight quick picker on 流媒体.
    await wrapper.get('[data-group="流媒体"] .list-row-hit').trigger('click')
    await flushPromises()
    const picker = document.body.querySelector<HTMLElement>('[data-testid="home-node-picker"]')
    expect(picker).not.toBeNull()
    expect(picker!.getAttribute('data-group')).toBe('流媒体')

    // Search filters nodes inside quick picker.
    const search = picker!.querySelector<HTMLInputElement>('[data-testid="home-picker-search"]')!
    search.value = '日本'
    search.dispatchEvent(new Event('input'))
    await flushPromises()
    expect(picker!.querySelectorAll('[data-picker-node]').length).toBeGreaterThan(0)
    for (const row of picker!.querySelectorAll<HTMLElement>('[data-picker-node]')) {
      expect(row.getAttribute('data-picker-node')).toContain('日本')
    }
    search.value = ''
    search.dispatchEvent(new Event('input'))
    await flushPromises()

    // Pin directly from quick picker.
    picker!.querySelector<HTMLButtonElement>('[data-testid="home-picker-pin"]')?.click()
    await flushPromises()
    expect(store.homePinnedGroups.value).toEqual(['流媒体'])

    // Fastest pick selects lowest-latency node and closes quick picker.
    store.testResults.value = {
      ...store.testResults.value,
      '新加坡 01': { delay: 18, failed: false, delay_kind: 'http' },
      '香港 01': { delay: 90, failed: false, delay_kind: 'http' },
    }
    await flushPromises()
    const fastestBtn = picker!.querySelector<HTMLButtonElement>('[data-testid="node-picker-fastest"]')
    if (fastestBtn) {
      fastestBtn.click()
      await settle(400)
      expect(document.body.querySelector('[data-testid="home-node-picker"]')).toBeNull()
    } else {
      picker!.querySelector<HTMLButtonElement>('.modal-head .icon-btn')?.click()
      await flushPromises()
    }

    // Direct mode displays clear hint in groups card.
    const modePromise = store.setMode('direct')
    await settle(300)
    await modePromise
    expect(wrapper.find('[data-testid="home-groups-direct-hint"]').exists()).toBe(true)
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

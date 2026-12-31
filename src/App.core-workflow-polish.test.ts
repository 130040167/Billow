import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from './App.vue'
import { createDemoBackend } from './lib/demo'
import { locale } from './lib/i18n'
import type { Store } from './lib/store'
import type { Snapshot } from './lib/types'
import { applyInsets } from './lib/ui/insets'

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

async function settle(ms = 1000) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

const mounted: { unmount: () => void }[] = []

async function mountApp(options: Parameters<typeof createDemoBackend>[0] = {}, width = 1200) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const wrapper = mount(App, { props: { backend, width }, attachTo: document.body })
  mounted.push(wrapper)
  await settle(50)
  return { wrapper, backend }
}

type Wrapper = Awaited<ReturnType<typeof mountApp>>['wrapper']

function storeOf(wrapper: Wrapper) {
  return (wrapper.vm as unknown as { store: Store }).store
}

function body() {
  return new DOMWrapper(document.body)
}

async function connect(wrapper: Wrapper) {
  await wrapper.find('[data-testid="power"]').trigger('click')
  await settle(1500)
}

/** Open a ··· menu and hand back one of its entries. */
async function menuItem(trigger: string, item: string) {
  await body().get(`[data-testid="${trigger}"]`).trigger('click')
  await flushPromises()
  return body().get(`[role="menu"] [data-testid="${item}"]`)
}

async function openPage(wrapper: Wrapper, page: string) {
  const desktopBtn = wrapper.find(`.sidebar [data-page="${page}"]`)
  if (desktopBtn.exists()) {
    await desktopBtn.trigger('click')
  } else {
    storeOf(wrapper).go(page as Parameters<Store['go']>[0])
  }
  await settle(100)
}

afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  applyInsets({ top: 0, right: 0, bottom: 0, left: 0, ime: 0 })
  document.documentElement.removeAttribute('data-theme')
  locale.value = 'zh-CN'
  localStorage.clear()
  vi.useRealTimers()
})

describe('Core workflow polish (R1–R2)', () => {
  describe('R1: Home in-place NodePickerModal', () => {

    it('locks switching against duplicate clicks and close, keeps modal open with inline retry on failure', async () => {
      const { wrapper, backend } = await mountApp()
      await connect(wrapper)
      const origSelect = backend.selectNode.bind(backend)
      const gate = deferred<Snapshot>()
      const selectSpy = vi
        .spyOn(backend, 'selectNode')
        .mockImplementationOnce(() => gate.promise)
        .mockImplementationOnce((group, node) => origSelect(group, node))

      const initialNow = storeOf(wrapper).snapshot.value.node_catalog.find((g) => g.name === '节点选择')!.now
      await wrapper.find('[data-testid="hero-node-pill"]').trigger('click')
      await flushPromises()

      const targetName = '日本 01'
      const targetBtn = () => body().find(`[data-testid="picker-node-${targetName}"]`)
      const otherBtn = () => body().find('[data-testid="picker-node-美国 01"]')

      // Click target, then rapidly click again & another node & try to close via close button
      await targetBtn().trigger('click')
      await targetBtn().trigger('click')
      if (otherBtn().exists()) await otherBtn().trigger('click')
      await body().find('.modal-head .icon-btn').trigger('click')
      await flushPromises()

      expect(selectSpy).toHaveBeenCalledTimes(1)
      expect(selectSpy).toHaveBeenCalledWith('节点选择', targetName)
      expect(body().find('[data-testid="home-node-picker"]').exists()).toBe(true)
      expect(targetBtn().attributes('aria-busy')).toBe('true')
      expect(body().find('[data-testid="node-picker-switching"]').text()).toContain('切换中')

      // Fail the switch
      gate.reject(new Error('controller rejected node switch'))
      await settle(100)

      // Modal stays open, original node remains active, inline error + retry under failed row
      expect(body().find('[data-testid="home-node-picker"]').exists()).toBe(true)
      expect(storeOf(wrapper).snapshot.value.node_catalog.find((g) => g.name === '节点选择')!.now).toBe(initialNow)
      expect(body().find('[data-testid="node-picker-error"]').text()).toContain('controller rejected node switch')
      expect(body().find('[data-testid="node-picker-retry"]').exists()).toBe(true)

      // Retry succeeds and closes modal
      await body().find('[data-testid="node-picker-retry"]').trigger('click')
      await settle(400)
      expect(selectSpy).toHaveBeenCalledTimes(2)
      expect(body().find('[data-testid="home-node-picker"]').exists()).toBe(false)
      expect(storeOf(wrapper).snapshot.value.node_catalog.find((g) => g.name === '节点选择')!.now).toBe(targetName)
    })

    it('supports pinning and unfixing an automatic group, keeps testing available offline, and disables pin controls when disconnected', async () => {
      const { wrapper, backend } = await mountApp()
      await connect(wrapper)
      const unfixSpy = vi.spyOn(backend, 'unfixGroup')

      // Pin a node in 自动选择
      await wrapper.find('[data-testid="groups-card"] [data-group="自动选择"] .list-row-hit').trigger('click')
      await flushPromises()
      await body().find('[data-testid="picker-node-日本 01"]').trigger('click')
      await settle(400)
      expect(body().find('[data-testid="home-node-picker"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="groups-card"] [data-group="自动选择"] [data-testid="home-group-fixed"]').exists()).toBe(true)

      // Reopen while disconnected -> test, unfix, and auto-group node rows are disabled with explicit titles
      const selectSpy = vi.spyOn(backend, 'selectNode')
      await wrapper.find('[data-testid="power"]').trigger('click')
      await settle(1200)
      await wrapper.find('[data-testid="groups-card"] [data-group="自动选择"] .list-row-hit').trigger('click')
      await flushPromises()
      expect(body().find('[data-testid="node-picker-test"]').attributes('disabled')).toBeUndefined()
      expect(body().find('[data-testid="node-picker-test"]').attributes('title')).toContain('测试该组延迟')
      expect(body().find('[data-testid="node-picker-unfix"]').attributes('disabled')).toBeDefined()
      expect(body().find('[data-testid="node-picker-offline-hint"]').text()).toContain('未连接时可测速')
      expect(body().find('[data-testid="node-picker-offline-hint"]').text()).toContain('固定节点或恢复自动仍需连接')
      const offlineAutoRow = body().find('[data-testid="picker-node-香港 01"]')
      expect(offlineAutoRow.attributes('disabled')).toBeDefined()
      expect(offlineAutoRow.attributes('title')).toContain('内核没有运行，连接后才能固定节点')
      await offlineAutoRow.trigger('click')
      await flushPromises()
      expect(selectSpy).not.toHaveBeenCalled()

      // Close, reconnect, reopen and click 恢复自动
      await body().find('.modal-head .icon-btn').trigger('click')
      await flushPromises()
      await connect(wrapper)
      await wrapper.find('[data-testid="groups-card"] [data-group="自动选择"] .list-row-hit').trigger('click')
      await flushPromises()
      expect(body().find('[data-testid="node-picker-unfix"]').attributes('disabled')).toBeUndefined()
      await body().find('[data-testid="node-picker-unfix"]').trigger('click')
      await settle(400)
      expect(unfixSpy).toHaveBeenCalledWith('自动选择')
      expect(body().find('[data-testid="home-node-picker"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="groups-card"] [data-group="自动选择"] [data-testid="home-group-fixed"]').exists()).toBe(false)
    })
  })
})

describe('Core workflow polish (R3–R4)', () => {

  describe('R4: ProfilesView quick-import auto-enable, update-all label reset, card keyboard/context menu, and instant filter', () => {
    it('auto-enables the first subscription added via Add Profile modal when none is active, without preempting an active profile', async () => {
      // First profile (no active_id): Add Profile modal auto-enables it; duplicate quick-import bar stays removed (R2)
      const emptyApp = await mountApp({ profiles: false })
      const enableSpyEmpty = vi.spyOn(emptyApp.backend, 'enable')
      await openPage(emptyApp.wrapper, 'profiles')
      expect(emptyApp.wrapper.find('.quick-import').exists()).toBe(false)
      await emptyApp.wrapper.get('[data-testid="add-profile"]').trigger('click')
      await flushPromises()
      const formEmpty = body().get('[data-testid="add-url"]')
      await formEmpty.get('input').setValue('https://first.example.com/sub.yaml')
      await formEmpty.trigger('submit')
      await settle(1000)
      expect(enableSpyEmpty).toHaveBeenCalledTimes(1)
      expect(storeOf(emptyApp.wrapper).snapshot.value.active_id).toBeTruthy()

      // Existing active profile: adding a subscription does not preempt active_id
      const filledApp = await mountApp()
      const enableSpyFilled = vi.spyOn(filledApp.backend, 'enable')
      const prevActive = storeOf(filledApp.wrapper).snapshot.value.active_id
      await openPage(filledApp.wrapper, 'profiles')
      expect(filledApp.wrapper.find('.quick-import').exists()).toBe(false)
      await filledApp.wrapper.get('[data-testid="add-profile"]').trigger('click')
      await flushPromises()
      const formFilled = body().get('[data-testid="add-url"]')
      await formFilled.get('input').setValue('https://second.example.com/sub.yaml')
      await formFilled.trigger('submit')
      await settle(800)
      expect(enableSpyFilled).not.toHaveBeenCalled()
      expect(storeOf(filledApp.wrapper).snapshot.value.active_id).toBe(prevActive)
    })

    it('runs update-all from the top bar, disables it while running and keeps retry-failed afterwards', async () => {
      const { wrapper } = await mountApp({ failRefreshId: 'p2' })
      await openPage(wrapper, 'profiles')
      const toggleMenu = async () => {
        await wrapper.get('[data-testid="profiles-more-trigger"]').trigger('click')
        await flushPromises()
      }
      // R4 promotes 全部更新 to a first-class top bar button.
      const updateAll = () => wrapper.get('[data-testid="update-all-profiles"]')

      expect(updateAll().text()).toBe('全部更新')
      await updateAll().trigger('click')
      await settle(50)
      expect(updateAll().text()).toContain('正在更新 1/2')
      expect(updateAll().attributes('disabled')).toBeDefined()

      await settle(2200)
      expect(wrapper.get('[data-testid="profiles-refresh-banner"]').text()).toContain('1 个订阅失败')
      expect(wrapper.find('[data-testid="refresh-banner-retry"]').exists()).toBe(true)
      await toggleMenu()
      expect(wrapper.find('[data-testid="retry-failed-profiles"]').exists()).toBe(true)
      expect(updateAll().text()).toBe('全部更新')
      expect(updateAll().attributes('disabled')).toBeUndefined()
    })
  })
})

describe('T3: Home takeover, profile sheet search/refresh, group pinning & NodePickerModal enhancements (R1–R2)', () => {

  it('R3/R4: supports cancelling in-flight latency test, retesting timed-out nodes, and gating Home traffic stats entry', async () => {
    const { wrapper, backend } = await mountApp({ statistics: false })
    const store = storeOf(wrapper)

    // Traffic stats entry stays hidden on Home while traffic_history is off (disconnected and connected).
    expect(store.app.value?.traffic_history).toBe(false)
    expect(wrapper.find('[data-testid="home-traffic-stats"]').exists()).toBe(false)
    await connect(wrapper)
    expect(wrapper.find('[data-testid="home-traffic-stats"]').exists()).toBe(false)

    // Turning traffic_history on reveals exactly one traffic stats entry on Home (no duplicate).
    await store.setTrafficRecording(true)
    await flushPromises()
    expect(wrapper.findAll('[data-testid="home-traffic-stats"]')).toHaveLength(1)

    // Proxies page: in-flight node test exposes cancel button without blocking interaction,
    // and timed-out nodes expose retest-failed calling backend.testFailedNodes().
    store.go('proxies')
    await settle(60)

    let resolveTest!: (v: typeof store.snapshot.value) => void
    const testAllSpy = vi.spyOn(backend, 'testAll').mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveTest = resolve
        }),
    )
    const cancelSpy = vi.spyOn(backend, 'cancelNodeTest').mockResolvedValue(true)
    const retestFailedSpy = vi.spyOn(backend, 'testFailedNodes')

    await wrapper.get('[data-testid="test-all"]').trigger('click')
    await flushPromises()
    expect(testAllSpy).toHaveBeenCalledTimes(1)
    const cancelBtn = wrapper.find('[data-testid="cancel-node-test"]')
    expect(cancelBtn.exists()).toBe(true)

    await cancelBtn.trigger('click')
    await flushPromises()
    expect(cancelSpy).toHaveBeenCalledTimes(1)
    resolveTest(store.snapshot.value)
    await settle(60)

    // Inject a timed-out leaf node delay and verify retest-failed inside proxies-more menu calls testFailedNodes.
    store.snapshot.value = {
      ...store.snapshot.value,
      node_catalog: store.snapshot.value.node_catalog.map((g) => ({
        ...g,
        nodes: g.nodes.map((n) => (n.name === '新加坡 01' ? { ...n, failed: true, delay_ms: null } : n)),
      })),
    }
    await flushPromises()
    const retestBtn = await menuItem('proxies-more-trigger', 'retest-failed')
    expect(retestBtn.get('.menu-badge').text()).toBe('1')
    await retestBtn.trigger('click')
    await settle(800)
    expect(retestFailedSpy).toHaveBeenCalledTimes(1)
  })
})

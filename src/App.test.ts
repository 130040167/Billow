import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import App from './App.vue'
import FloatingWindow from './components/FloatingWindow.vue'
import { isFloatingWindowUrl } from './main'
import { createDemoBackend } from './lib/demo'
import type { Store } from './lib/store'
import { openPlace } from './lib/testing'
import type { LogLine } from './lib/types'

async function settle(ms = 1000) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

const mounted: { unmount: () => void }[] = []

// The YAML editor is a lazy chunk; load it once so fake timers do not race the import.
beforeAll(async () => {
  await import('./lib/yaml/editor')
}, 20_000)

async function mountApp(options: Parameters<typeof createDemoBackend>[0] = {}, width = 1200) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const wrapper = mount(App, { props: { backend, width }, attachTo: document.body })
  mounted.push(wrapper)
  await settle(50)
  return { wrapper, backend }
}

/** Mount a backend that a test has already wrapped with its own state. */
async function mountWith(backend: ReturnType<typeof createDemoBackend>, width = 1200) {
  vi.useFakeTimers()
  const wrapper = mount(App, { props: { backend, width }, attachTo: document.body })
  mounted.push(wrapper)
  await settle(50)
  return wrapper
}

/** The CodeMirror view of the open YAML dialog, once its lazy chunk has mounted. */
async function editorView() {
  const { EditorView } = await import('@codemirror/view')
  for (let attempt = 0; attempt < 50; attempt += 1) {
    await flushPromises()
    const editors = document.body.querySelectorAll<HTMLElement>('.cm-editor')
    const element = editors[editors.length - 1]
    const view = element ? EditorView.findFromDOM(element) : null
    if (view) return view
    await vi.advanceTimersByTimeAsync(20)
  }
  throw new Error('editor did not mount')
}

async function openPage(
  wrapper: Awaited<ReturnType<typeof mountApp>>['wrapper'],
  page: string,
) {
  await openPlace(wrapper, page)
}

function stubClipboard(ok = true) {
  const writeText = ok
    ? vi.fn(async (_text: string) => undefined)
    : vi.fn(async (_text: string) => {
        throw new Error('denied')
      })
  Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true })
  return writeText
}

function storeOf(wrapper: Awaited<ReturnType<typeof mountApp>>['wrapper']) {
  return (wrapper.vm as unknown as { store: Store }).store
}

function press(target: EventTarget, key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...init })
  target.dispatchEvent(event)
  return event
}

/** Open a ··· menu and hand back one of its entries. */
async function menuItem(trigger: string, item: string) {
  const page = new DOMWrapper(document.body)
  await page.get(`[data-testid="${trigger}"]`).trigger('click')
  await flushPromises()
  return page.get(`[role="menu"] [data-testid="${item}"]`)
}

async function pickSelect(
  wrapper: Awaited<ReturnType<typeof mountApp>>['wrapper'],
  selector: string,
  value: string,
) {
  await wrapper.find(selector).trigger('click')
  await flushPromises()
  const option = document.body.querySelector<HTMLElement>(
    `[data-testid="select-popover"] [data-option-value="${value}"]`,
  )
  expect(option).not.toBeNull()
  option!.click()
  await flushPromises()
}

/** Drive the real WebView history the way a back button does. */
async function goBack() {
  window.history.back()
  await settle(20)
}

afterEach(() => {
  while (mounted.length) {
    try {
      mounted.pop()?.unmount()
    } catch {
      /* already unmounted */
    }
  }
  vi.useRealTimers()
  localStorage.clear()
  document.body.innerHTML = ''
})

describe('App', () => {

  it('connects from the power button and shows live rates', async () => {
    const { wrapper } = await mountApp()
    expect(wrapper.find('[data-testid="status"]').text()).toBe('未连接')
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('已连接')
    expect(wrapper.find('[data-testid="rates"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="toggle-proxy"]').attributes('aria-checked')).toBe('true')
    expect(wrapper.find('[data-testid="toggle-tun"]').attributes('aria-checked')).toBe('false')
  })

  it('shows a TUN-only session as connected and keeps traffic when system proxy is off', async () => {
    const { wrapper, backend } = await mountApp()
    const proxy = vi.spyOn(backend, 'setSystemProxy')
    await wrapper.find('[data-testid="toggle-tun"]').trigger('click')
    await settle(1000)
    expect(proxy).not.toHaveBeenCalled()
    expect(wrapper.find('[data-testid="status"]').text()).toBe('已连接')
    expect(wrapper.find('[data-testid="toggle-proxy"]').attributes('aria-checked')).toBe('false')
    expect(wrapper.find('[data-testid="rates"]').exists()).toBe(true)
    await wrapper.find('[data-testid="toggle-proxy"]').trigger('click')
    await settle(500)
    await wrapper.find('[data-testid="toggle-proxy"]').trigger('click')
    await settle(500)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('已连接')
    expect(wrapper.find('[data-testid="toggle-tun"]').attributes('aria-checked')).toBe('true')
    expect(wrapper.find('[data-testid="rates"]').exists()).toBe(true)
    await wrapper.find('[data-testid="toggle-tun"]').trigger('click')
    await settle(1000)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('仅内核运行')
    await wrapper.find('[data-testid="stop-bare-kernel"]').trigger('click')
    await settle(1000)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('未连接')
  })

  it('R35: restarts the kernel from settings and keeps TUN and the outbound mode', async () => {
    const { wrapper, backend } = await mountApp()
    const store = (wrapper.vm as unknown as { store: Store }).store
    const restart = vi.spyOn(backend, 'restartKernel')
    store.openSettings('kernel')
    await flushPromises()
    // Not connected: the button is disabled and nothing reaches the backend.
    expect(wrapper.find('[data-testid="restart-kernel"]').attributes('disabled')).toBeDefined()

    store.go('home')
    await flushPromises()
    await wrapper.find('[data-testid="toggle-tun"]').trigger('click')
    await settle(1000)
    void store.setMode('global')
    await settle(300)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('已连接')

    store.openSettings('kernel')
    await flushPromises()
    const button = wrapper.find('[data-testid="restart-kernel"]')
    expect(button.attributes('disabled')).toBeUndefined()
    const confirmButton = () => document.body.querySelector<HTMLElement>('[data-testid="confirm-restart-kernel"]')
    // Cancelling the confirmation leaves the kernel alone.
    await button.trigger('click')
    await flushPromises()
    expect(confirmButton()).not.toBeNull()
    document.body.querySelector<HTMLElement>('[data-testid="cancel-restart-kernel"]')!.click()
    await settle(300)
    expect(confirmButton()).toBeNull()
    expect(restart).not.toHaveBeenCalled()
    expect(store.snapshot.value.connected).toBe(true)
    expect(store.restarting.value).toBe(false)

    await button.trigger('click')
    await flushPromises()
    confirmButton()!.click()
    await flushPromises()
    expect(confirmButton()).toBeNull()
    store.go('home')
    await settle(100)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('重启中')
    expect(wrapper.find('[data-testid="power"]').text()).toContain('重启中')
    await settle(1500)
    expect(restart).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('已连接')
    expect(wrapper.find('[data-testid="toggle-tun"]').attributes('aria-checked')).toBe('true')
    expect(store.snapshot.value.mode).toBe('global')
    expect(document.body.textContent).toContain('内核已重启')
  })

  it('switches outbound mode', async () => {
    const { wrapper } = await mountApp()
    await wrapper.find('[data-testid="mode-segmented"] [data-value="global"]').trigger('click')
    await settle(300)
    expect(wrapper.find('[data-testid="mode-segmented"] [data-value="global"]').attributes('aria-checked')).toBe('true')
  })

  it('lists the current profile first, the rest in user order, and switches on click', async () => {
    const { wrapper } = await mountApp()
    await wrapper.find('.sidebar [data-page="profiles"]').trigger('click')
    await flushPromises()
    const cards = wrapper.findAll('[data-profile]')
    expect(cards[0].attributes('data-profile')).toBe('p1')
    expect(cards[0].classes()).toContain('current')
    await cards[1].trigger('click')
    await settle(800)
    expect(wrapper.find('[data-profile="p2"]').classes()).toContain('current')
    expect(wrapper.findAll('[data-profile]').map((c) => c.attributes('data-profile'))).toEqual(['p2', 'p1', 'p3'])
  })

  async function openProfiles(wrapper: Awaited<ReturnType<typeof mountApp>>['wrapper']) {
    await wrapper.find('.sidebar [data-page="profiles"]').trigger('click')
    await flushPromises()
  }

  async function openProfileMenu(wrapper: Awaited<ReturnType<typeof mountApp>>['wrapper'], id = 'p1') {
    await wrapper.find(`[data-profile="${id}"] [aria-label="更多操作"]`).trigger('click')
    await flushPromises()
    await nextTick()
    await flushPromises()
  }

  /** Dialogs are teleported to <body>, so their controls are outside the wrapper. */
  function bodyClick(selector: string) {
    const element = document.body.querySelector<HTMLElement>(selector)
    if (!element) throw new Error(`missing ${selector}`)
    element.click()
  }

  it('shows update-all progress, keeps partial failures after a page switch, and retries', async () => {
    const { wrapper, backend } = await mountApp({ failRefreshId: 'p2' })
    await openProfiles(wrapper)
    const banner = () => wrapper.get('[data-testid="profiles-refresh-banner"]')
    await wrapper.get('[data-testid="profiles-more-trigger"]').trigger('click')
    await flushPromises()
    const updateAll = wrapper.get('[data-testid="update-all-profiles"]')
    expect(updateAll.text()).toBe('全部更新')

    await updateAll.trigger('click')
    await settle(50)
    expect(banner().text()).toContain('0/2')
    expect(banner().find('[role="progressbar"]').exists()).toBe(true)
    expect(wrapper.find('[data-profile="p1"] [data-update-state]').attributes('data-update-state')).toBe('updating')

    // Leaving the page mid-run must not lose progress or results.
    await wrapper.find('.sidebar [data-page="home"]').trigger('click')
    await settle(2200)
    await openProfiles(wrapper)
    expect(banner().text()).toContain('更新完成：1/2')
    expect(banner().text()).toContain('1 个订阅失败')
    expect(wrapper.find('[data-profile="p1"] [data-update-state]').attributes('data-update-state')).toBe('success')
    expect(wrapper.find('[data-profile="p1"] [data-update-state]').text()).toContain('已更新')
    const failed = wrapper.find('[data-profile="p2"] [data-update-state]')
    expect(failed.attributes('data-update-state')).toBe('failure')
    expect(failed.text()).toContain('订阅没有取回')
    expect(wrapper.find('[data-profile="p1"]').find('[data-testid="retry-update"]').exists()).toBe(false)

    // Retrying the failed card succeeds once the source is reachable again.
    const readState = backend.state
    backend.refresh = vi.fn(async () => {
      const snap = await readState()
      return {
        ...snap,
        profiles: snap.profiles.map((item) =>
          item.id === 'p2'
            ? { ...item, failure: null, updated_ms: Date.now(), last_success_ms: Date.now() }
            : item,
        ),
      }
    })
    await wrapper.find('[data-profile="p2"] [data-testid="retry-update"]').trigger('click')
    await settle(1000)
    expect(backend.refresh).toHaveBeenCalledWith('p2')
    expect(wrapper.find('[data-profile="p2"] [data-update-state]').attributes('data-update-state')).toBe('success')
    expect(wrapper.find('[data-profile="p2"] [data-testid="retry-update"]').exists()).toBe(false)
    expect(wrapper.find('[data-profile="p2"]').text()).not.toContain('订阅没有取回')
  })

  it('guards unsaved editor changes and keeps text and caret when cancelling', async () => {
    const { wrapper } = await mountApp()
    await openProfiles(wrapper)
    await openProfileMenu(wrapper, 'p1')
    await wrapper.find('[data-profile="p1"] [data-menu-item="content"]').trigger('click')
    const view = await editorView()
    expect(view.state.doc.toString()).toContain('proxies')
    view.dispatch({ changes: { from: view.state.doc.length, insert: '\n# draft' }, selection: { anchor: 2, head: 5 } })
    await nextTick()
    expect(document.body.textContent).toContain('未保存')

    bodyClick('[data-testid="cancel-editor"]')
    await flushPromises()
    expect(document.body.textContent).toContain('放弃未保存的修改')
    expect(document.body.querySelector('.cm-editor')).not.toBeNull()

    bodyClick('[data-testid="keep-editing"]')
    await flushPromises()
    await nextTick()
    expect(document.body.textContent).not.toContain('放弃未保存的修改')
    const kept = await editorView()
    expect(kept).toBe(view)
    expect(kept.state.doc.toString()).toContain('# draft')
    expect(kept.state.selection.main.from).toBe(2)
    expect(kept.state.selection.main.to).toBe(5)
    expect(document.body.textContent).toContain('未保存')

    // Escape goes through the Modal close guard as well.
    press(document, 'Escape')
    await flushPromises()
    expect(document.body.textContent).toContain('放弃未保存的修改')
    bodyClick('[data-testid="keep-editing"]')
    await flushPromises()
    await nextTick()
    expect(document.body.querySelector('.cm-editor')).not.toBeNull()

    bodyClick('[data-testid="cancel-editor"]')
    await flushPromises()
    bodyClick('[data-testid="discard-edits"]')
    await flushPromises()
    await nextTick()
    expect(document.body.querySelector('.cm-editor')).toBeNull()
    expect(document.activeElement).toBe(
      wrapper.find('[data-profile="p1"] [aria-label="更多操作"]').element,
    )
  })

  it('shows a save failure under the editor and keeps the dialog open', async () => {
    const { wrapper, backend } = await mountApp()
    const originalSave = backend.saveContent
    backend.saveContent = vi.fn(async (id: string) => {
      const snapshot = await originalSave(id, '')
      return { ...snapshot, input_error: '配置无法应用' }
    })
    await openProfiles(wrapper)
    await openProfileMenu(wrapper, 'p1')
    await wrapper.find('[data-profile="p1"] [data-menu-item="content"]').trigger('click')
    await editorView()

    bodyClick('.modal-foot .btn.primary')
    await settle(200)
    const error = document.body.querySelector('.editor-error')
    expect(error?.textContent).toContain('配置无法应用')
    expect(document.body.querySelector('.cm-editor')).not.toBeNull()
    expect(document.body.querySelector('.editor-error')?.getAttribute('role')).toBe('alert')
  })

  it('keeps Android access control in Settings with bypass and allowlist modes', async () => {
    const { wrapper, backend } = await mountApp({ platform: 'android' }, 390)
    const save = vi.spyOn(backend, 'setAppRules')
    // Home carries neither desktop takeover switches nor the per-app entry.
    expect(wrapper.find('[data-testid="toggle-proxy"]').exists()).toBe(false)
    expect(wrapper.find('.home [data-testid="open-apps"]').exists()).toBe(false)

    await wrapper.find('.tabbar [data-page="settings"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="open-apps"]').text()).toContain('绕过 1 个')
    await wrapper.find('[data-testid="open-apps"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('.main').attributes('data-page')).toBe('apps')
    expect(wrapper.find('[data-testid="page-back"]').text()).toBe('设置')

    expect(wrapper.find('.back-bar-actions [data-testid="page-toolbar-more"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="apps-summary"]').text()).not.toContain('重连')
    // Selected apps lead; system apps stay hidden until asked for.
    const rows = () => wrapper.findAll('.app-row').map((row) => row.attributes('data-app'))
    expect(rows()[0]).toBe('com.tencent.mm')
    expect(rows()).not.toContain('com.android.systemui')
    await wrapper.find('[data-testid="apps-system"]').trigger('click')
    expect(rows()).toContain('com.android.systemui')

    // Taps batch into one save; the row under the finger does not move.
    await wrapper.find('.app-row[data-app="org.telegram.messenger"]').trigger('click')
    await wrapper.find('.app-row[data-app="tv.danmaku.bili"]').trigger('click')
    const order = rows()
    expect(wrapper.get('.back-bar-actions [data-testid="apps-saving"]').text()).toContain('正在保存')
    expect(save).not.toHaveBeenCalled()
    await settle(800)
    expect(save).toHaveBeenCalledTimes(1)
    expect(save).toHaveBeenLastCalledWith('exclude', ['com.tencent.mm', 'org.telegram.messenger', 'tv.danmaku.bili'])
    expect(rows()).toEqual(order)
    expect(wrapper.find('[data-testid="apps-summary"]').text()).toContain('3 个应用绕过 VPN')
    // The backend still has to confirm the change after the debounce fires.
    expect(wrapper.get('[data-testid="apps-saving"]').text()).toContain('正在保存')
    await settle(200)
    expect(wrapper.get('[data-testid="apps-saving"]').text()).toContain('已保存')
    await settle(2100)
    expect(wrapper.find('[data-testid="apps-saving"]').exists()).toBe(false)
    await wrapper.get('[data-testid="apps-selected-filter"]').trigger('click')

    // R7: switching the mode tab previews the allowlist draft without restarting VPN until applied.
    const callsBeforeSwitch = save.mock.calls.length
    await wrapper.find('[data-testid="apps-mode"] [data-value="include"]').trigger('click')
    await settle(300)
    expect(save).toHaveBeenCalledTimes(callsBeforeSwitch)
    expect(wrapper.find('[data-testid="apps-mode-apply-bar"]').exists()).toBe(true)
    await wrapper.find('[data-testid="apps-mode-apply"]').trigger('click')
    await settle(300)
    expect(save).toHaveBeenLastCalledWith('include', [])
    expect(wrapper.find('[data-testid="apps-summary"]').text()).toContain('所有应用都经过 VPN')
    expect(wrapper.find('[data-testid="apps-selected-filter"]').exists()).toBe(false)
    await wrapper.find('.app-row[data-app="com.android.chrome"]').trigger('click')
    expect(wrapper.find('.app-row[data-app="com.android.chrome"]').attributes('aria-checked')).toBe('true')
    expect(wrapper.find('.app-row[data-app="com.tencent.mm"]').attributes('aria-checked')).toBe('false')
    await settle(800)
    expect(save).toHaveBeenLastCalledWith('include', ['com.android.chrome'])
    expect(storeOf(wrapper).snapshot.value.excluded).toEqual(['com.tencent.mm', 'org.telegram.messenger', 'tv.danmaku.bili'])
  })

  it('preserves edits and mode changes while an earlier app save is in flight', async () => {
    const { wrapper, backend } = await mountApp({ platform: 'android' }, 390)
    const original = backend.setAppRules.bind(backend)
    let finish!: () => void
    const save = vi.spyOn(backend, 'setAppRules').mockImplementationOnce(async (mode, packages) => {
      await new Promise<void>((resolve) => { finish = resolve })
      return original(mode, packages)
    })
    await wrapper.find('.tabbar [data-page="settings"]').trigger('click')
    await wrapper.find('[data-testid="open-apps"]').trigger('click')
    await wrapper.find('.app-row[data-app="org.telegram.messenger"]').trigger('click')
    await settle(750)
    await wrapper.find('.app-row[data-app="tv.danmaku.bili"]').trigger('click')
    await wrapper.find('[data-testid="apps-mode"] [data-value="include"]').trigger('click')
    await settle(20)
    expect(save).toHaveBeenCalledTimes(1)
    finish()
    await settle(1000)
    expect(save).toHaveBeenNthCalledWith(2, 'exclude', ['com.tencent.mm', 'org.telegram.messenger', 'tv.danmaku.bili'])
    // R7: mode preview stayed pending while exclude save completed; confirming now applies include mode.
    expect(wrapper.find('[data-testid="apps-mode-apply-bar"]').exists()).toBe(true)
    await wrapper.find('[data-testid="apps-mode-apply"]').trigger('click')
    await settle(400)
    expect(save).toHaveBeenLastCalledWith('include', [])
    expect(storeOf(wrapper).snapshot.value.app_mode).toBe('include')
    expect(storeOf(wrapper).snapshot.value.excluded).toContain('tv.danmaku.bili')
  })

  it('activates the only imported profile before the first connection', async () => {
    const { wrapper, backend } = await mountApp({ platform: 'android' }, 390)
    const originalEnable = backend.enable.bind(backend)
    let resume = () => {}
    const gate = new Promise<void>((resolve) => { resume = resolve })
    const enable = vi.spyOn(backend, 'enable').mockImplementation(async (id) => {
      await gate
      return originalEnable(id)
    })
    const connect = vi.spyOn(backend, 'connect')
    const store = storeOf(wrapper)
    store.stop()
    const only = { ...store.snapshot.value.profiles[0]!, current: false }
    store.snapshot.value = { ...store.snapshot.value, active_id: null, profiles: [only] }
    await wrapper.find('[data-testid="power"]').trigger('click')
    await nextTick()
    expect(wrapper.find('[role="status"]').text()).toContain('正在初始化内核')
    resume()
    await settle(1500)
    expect(enable).toHaveBeenCalledWith(only.id)
    expect(connect).toHaveBeenCalledOnce()
    expect(store.snapshot.value.connected).toBe(true)
  })

  it('closes an open menu on back, then returns to the previous page on the next back', async () => {
    const { wrapper } = await mountApp()
    await wrapper.find('.sidebar [data-page="profiles"]').trigger('click')
    await flushPromises()
    const more = wrapper.find('[aria-label="更多操作"]')
    await more.trigger('click')
    await flushPromises()
    expect(wrapper.find('[role="menu"]').exists()).toBe(true)
    press(document, 'k', { ctrlKey: true })
    await flushPromises()
    expect(document.body.querySelector('.palette')).toBeNull()

    const moreEl = more.element as HTMLElement
    moreEl.focus()
    press(moreEl, 'Escape')
    await flushPromises()
    expect(wrapper.find('[role="menu"]').exists()).toBe(false)
    expect(document.activeElement).toBe(moreEl)

    await more.trigger('click')
    await flushPromises()
    expect(wrapper.find('[role="menu"]').exists()).toBe(true)
    await goBack()
    expect(wrapper.find('[role="menu"]').exists()).toBe(false)
    expect(wrapper.find('.main').attributes('data-page')).toBe('profiles')

    await goBack()
    expect(wrapper.find('.main').attributes('data-page')).toBe('home')
  })

  it('shows the connect failure with retry and clears it after the retry succeeds', async () => {
    const { wrapper, backend } = await mountApp()
    const original = backend.connect
    let calls = 0
    backend.connect = vi.fn(async () => {
      calls += 1
      if (calls === 1) throw new Error('内核没有启动')
      return original()
    })

    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    const banner = wrapper.find('[data-testid="home-failure"]')
    expect(banner.exists()).toBe(true)
    expect(banner.text()).toContain('内核没有启动')
    expect(banner.text()).toContain('重试')
    expect(banner.text()).toContain('查看日志')
    expect(wrapper.find('[data-testid="status"]').text()).toBe('未连接')

    await wrapper.find('[data-testid="retry"]').trigger('click')
    await settle(1500)
    expect(backend.connect).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-testid="home-failure"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('已连接')
  })

  it('retries the failed mode switch with the same mode', async () => {
    const { wrapper, backend } = await mountApp()
    const original = backend.setMode
    let calls = 0
    backend.setMode = vi.fn(async (mode: Parameters<typeof original>[0]) => {
      calls += 1
      if (calls === 1) throw new Error('模式没有切换')
      return original(mode)
    })

    await wrapper.find('[data-testid="mode-segmented"] [data-value="direct"]').trigger('click')
    await settle(300)
    expect(wrapper.find('[data-testid="home-failure"]').text()).toContain('模式没有切换')
    expect(wrapper.find('[data-testid="home-failure"]').text()).toContain('重试')

    await wrapper.find('[data-testid="retry"]').trigger('click')
    await settle(300)
    expect(backend.setMode).toHaveBeenCalledTimes(2)
    expect(backend.setMode).toHaveBeenLastCalledWith('direct')
    expect(wrapper.find('[data-testid="home-failure"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="mode-segmented"] [data-value="direct"]').attributes('aria-checked')).toBe('true')
  })

  it('offers a retry when disconnecting fails', async () => {
    const { wrapper, backend } = await mountApp()
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('已连接')

    const original = backend.disconnect
    let calls = 0
    backend.disconnect = vi.fn(async () => {
      calls += 1
      if (calls === 1) throw new Error('系统代理没有关闭')
      return original()
    })

    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.find('[data-testid="home-failure"]').text()).toContain('系统代理没有关闭')
    expect(wrapper.find('[data-testid="status"]').text()).toBe('已连接')

    await wrapper.find('[data-testid="retry"]').trigger('click')
    await settle(1500)
    expect(backend.disconnect).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-testid="home-failure"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="status"]').text()).toBe('未连接')
  })

  it('selects a manual node with Space while load-balance rows stay inert', async () => {
    const { wrapper, backend } = await mountApp({ loadBalance: true })
    const store = (wrapper.vm as unknown as { store: Store }).store
    const select = vi.spyOn(backend, 'selectNode')
    // Home only lists groups whose node can be picked: load-balance stays off (R28).
    expect(wrapper.find('[data-testid="groups-card"] [data-group="负载均衡"]').exists()).toBe(false)
    await wrapper.find('.sidebar [data-page="proxies"]').trigger('click')
    await flushPromises()

    const manual = wrapper.find('[data-group-card="节点选择"] [data-node="日本 02"] .node-select')
    expect(manual.element.tagName).toBe('BUTTON')
    press(manual.element, ' ')
    await settle(200)
    expect(select).toHaveBeenCalledWith('节点选择', '日本 02')
    expect(wrapper.find('[data-group-card="节点选择"] [data-node="日本 02"]').classes()).toContain('selected')

    // load-balance spreads connections and never takes a fixed node (R28).
    store.go('proxies', '负载均衡')
    await settle(100)
    const balanced = wrapper.find('[data-group-card="负载均衡"] [data-node="香港 02"] .node-select')
    expect(balanced.attributes('aria-disabled')).toBe('true')
    expect(balanced.attributes('tabindex')).toBe('-1')
    await balanced.trigger('click')
    await settle(100)
    expect(select).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-testid="unfix-group-负载均衡"]').exists()).toBe(false)
  })

  it('fixes a url-test node, keeps it across reconnect, and releases it with 恢复自动', async () => {
    const { wrapper, backend } = await mountApp()
    const select = vi.spyOn(backend, 'selectNode')
    const unfix = vi.spyOn(backend, 'unfixGroup')
    const autoCard = () => wrapper.find('[data-group-card="自动选择"]')
    const openAutoGroup = async () => {
      await wrapper.find('.sidebar [data-page="proxies"]').trigger('click')
      await flushPromises()
      await wrapper.find('[data-group-card="节点选择"] [data-testid="open-auto-自动选择"]').trigger('click')
      await flushPromises()
      if (!autoCard().find('[data-node="日本 01"]').exists()) {
        await autoCard().find('.group-toggle').trigger('click')
        await flushPromises()
      }
    }

    // Kernel down: the pin is refused with the reason and nothing changes.
    await openAutoGroup()
    const offline = autoCard().find('[data-node="日本 01"] .node-select')
    expect(offline.attributes('aria-disabled')).toBeUndefined()
    await offline.trigger('click')
    await settle(200)
    expect(select).toHaveBeenCalledWith('自动选择', '日本 01')
    expect(wrapper.text()).toContain('内核没有运行')
    expect(autoCard().find('[data-testid="group-fixed-自动选择"]').exists()).toBe(false)

    await wrapper.find('.sidebar [data-page="home"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    await openAutoGroup()
    expect(autoCard().find('[data-node="香港 02"]').classes()).toContain('selected')
    await autoCard().find('[data-node="日本 01"] .node-select').trigger('click')
    await settle(200)
    expect(autoCard().find('[data-node="日本 01"]').classes()).toContain('selected')
    expect(autoCard().find('[data-node="香港 02"]').classes()).not.toContain('selected')
    expect(autoCard().find('[data-testid="group-fixed-自动选择"]').text()).toBe('已固定')
    expect(autoCard().get('[data-testid="group-now"]').text()).toContain('日本 01')

    // Home lists url-test / fallback beside select groups and marks the pin (R28).
    await wrapper.find('.sidebar [data-page="home"]').trigger('click')
    await flushPromises()
    const homeTile = (name: string) => wrapper.find(`[data-testid="groups-card"] [data-group="${name}"]`)
    expect(homeTile('自动选择').find('[data-testid="home-group-fixed"]').text()).toBe('已固定')
    expect(homeTile('自动选择').find('[data-testid="home-group-now"]').text()).toContain('日本 01')
    expect(homeTile('故障转移').exists()).toBe(true)
    expect(homeTile('故障转移').find('[data-testid="home-group-fixed"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="hero-node-pill"]').text()).toContain('节点选择')
    expect(wrapper.find('[data-testid="hero-node-pill"]').find('[data-testid="home-group-fixed"]').exists()).toBe(false)
    await homeTile('自动选择').get('.list-row-hit').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('[data-testid="home-node-picker"]')).not.toBeNull()
    await (await menuItem('node-picker-more', 'node-picker-open-proxies')).trigger('click')
    await settle(100)
    expect(autoCard().find('[data-node="日本 01"]').classes()).toContain('selected')

    // Disconnect and connect again: the demo kernel restarts and the pin is replayed.
    await wrapper.find('.sidebar [data-page="home"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    await openAutoGroup()
    expect(autoCard().find('[data-node="日本 01"]').classes()).toContain('selected')
    expect(autoCard().find('[data-testid="group-fixed-自动选择"]').exists()).toBe(true)

    await (await menuItem('group-more-自动选择', 'unfix-group-自动选择')).trigger('click')
    await settle(200)
    expect(unfix).toHaveBeenCalledWith('自动选择')
    expect(autoCard().find('[data-testid="group-fixed-自动选择"]').exists()).toBe(false)
    await autoCard().get('[data-testid="group-more-自动选择"]').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('[role="menu"] [data-testid="group-menu-test-自动选择"]')).not.toBeNull()
    expect(document.body.querySelector('[data-testid="unfix-group-自动选择"]')).toBeNull()
    await autoCard().get('[data-testid="group-more-自动选择"]').trigger('click')
    await flushPromises()
    expect(autoCard().find('[data-node="日本 01"]').classes()).not.toContain('selected')
    expect(autoCard().find('[data-node="香港 02"]').classes()).toContain('selected')

    await wrapper.find('.sidebar [data-page="home"]').trigger('click')
    await flushPromises()
    const homeAuto = wrapper.find('[data-testid="groups-card"] [data-group="自动选择"]')
    expect(homeAuto.exists()).toBe(true)
    expect(homeAuto.find('[data-testid="home-group-fixed"]').exists()).toBe(false)
  })

  it('shows test-all progress and marks only failed nodes as timed out', async () => {
    const { wrapper } = await mountApp()
    const store = (wrapper.vm as unknown as { store: Store }).store
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    await wrapper.find('.sidebar [data-page="proxies"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="test-hint"]').exists()).toBe(false)
    // When the group was last tested is among the facts in its menu.
    const groupFacts = async () => {
      await wrapper.get('[data-testid="group-more-节点选择"]').trigger('click')
      await flushPromises()
      const text = wrapper.get('[data-group-card="节点选择"] [data-menu-info="status"]').text()
      await wrapper.get('[data-testid="group-more-节点选择"]').trigger('click')
      await flushPromises()
      return text
    }
    expect(await groupFacts()).not.toContain('测速')

    await wrapper.find('[data-testid="test-all"]').trigger('click')
    await settle(400)
    const progress = wrapper.find('[data-testid="test-progress"]')
    expect(progress.exists()).toBe(true)
    expect(progress.text()).toMatch(/^已测 \d+\/23$/)
    expect(progress.text()).not.toBe('已测 23/23')
    // Live stream results drive the rows while the test runs.
    expect(Object.keys(store.testResults.value).length).toBeGreaterThan(0)

    await settle(1600)
    // The counter only lives while the run does; a summary toast reports the result.
    expect(wrapper.find('[data-testid="test-progress"]').exists()).toBe(false)
    expect(wrapper.find('.toasts').text()).toMatch(/测速完成：\d+ 个可用/)
    expect(wrapper.find('[data-group-card="节点选择"] [data-node="新加坡 01"] .delay').text()).toBe('超时')
    expect(wrapper.find('[data-group-card="节点选择"] [data-node="香港 01"] .delay').text()).toMatch(/^\d+ ms$/)
    expect(await groupFacts()).toContain('测速')
    // The overlay is dropped so later polled delays are not shadowed by old ones.
    expect(store.testResults.value).toEqual({})
    expect(store.testTimes.value['香港 01']).toBeGreaterThan(0)
  })

  it('lets users keep long-lived connections when switching nodes', async () => {
    const { wrapper, backend } = await mountApp()
    storeOf(wrapper).openSettings('behavior')
    await flushPromises()
    const save = vi.spyOn(backend, 'saveSettings')
    const toggle = wrapper.find('[data-testid="close-on-node-switch"]')
    expect(toggle.attributes('aria-checked')).toBe('true')
    await toggle.trigger('click')
    await settle(400)
    expect(save).toHaveBeenCalledWith(expect.objectContaining({ close_connections_on_switch: false }))
    expect(storeOf(wrapper).snapshot.value.settings.close_connections_on_switch).toBe(false)
  })

  it('closes only the filtered connections after confirming their count', async () => {
    const { wrapper, backend } = await mountApp({ stableConnections: 12 })
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    await openPage(wrapper, 'connections')
    await settle(1100)
    const liveIds = () => storeOf(wrapper).snapshot.value.connections.map((row) => row.id).sort()
    expect(liveIds()).toHaveLength(12)

    await wrapper.find('[data-testid="connection-search"]').setValue('www.')
    await flushPromises()
    const shown = wrapper.findAll('[data-testid="connection-row"]')
    expect(shown).toHaveLength(3)
    await wrapper.get('.conn-toolbar [data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    const button = wrapper.get('[data-testid="disconnect-all"]')
    expect(button.text()).toContain('关闭筛选结果')

    const close = vi.spyOn(backend, 'closeConnections')
    await button.trigger('click')
    await flushPromises()
    expect(document.body.querySelector('.modal')?.textContent).toContain('关闭 3 条连接')
    bodyClick('[data-testid="confirm-disconnect-all"]')
    await settle(200)
    const targets = close.mock.calls[0]![0]!
    expect(targets).toHaveLength(3)
    const remaining = liveIds()
    expect(remaining).toHaveLength(9)
    expect(remaining.some((id) => targets.includes(id))).toBe(false)
    expect(wrapper.findAll('.toast.success').at(-1)?.text()).toContain('已关闭 3 条连接')

    // The emptied filter leaves nothing to close; clearing it offers 全部关闭 again.
    expect(wrapper.findAll('[data-testid="connection-row"]')).toHaveLength(0)
    await wrapper.get('.conn-toolbar [data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="disconnect-all"]').attributes('aria-disabled')).toBe('true')
    await wrapper.get('.conn-toolbar [data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-testid="connection-search"]').setValue('')
    await flushPromises()
    await wrapper.get('.conn-toolbar [data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="disconnect-all"]').text()).toContain('全部关闭')
    await wrapper.get('[data-testid="disconnect-all"]').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('.modal')?.textContent).toContain('关闭 9 条连接')
    bodyClick('[data-testid="confirm-disconnect-all"]')
    await settle(200)
    expect(close).toHaveBeenLastCalledWith(null)
    expect(liveIds()).toHaveLength(0)
    await wrapper.get('.conn-toolbar [data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="disconnect-all"]').attributes('aria-disabled')).toBe('true')
    await wrapper.get('.conn-toolbar [data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()

    // The closed list never offers the bulk close.
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-testid="connection-tab"]').findAll('button')[1]!.trigger('click')
    await flushPromises()
    await wrapper.get('.conn-toolbar [data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="disconnect-all"]').exists()).toBe(false)
  })

  it('shows rule hits, sorts by them and disables a rule temporarily', async () => {
    const { wrapper, backend } = await mountApp()
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    await openPage(wrapper, 'rules')
    await settle(400)

    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    expect(document.body.querySelector('[data-menu-info="rules"]')!.textContent).toContain('命中信息来自内核')
    expect(document.body.querySelector('[data-menu-info="no-hits"]')).toBeNull()
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    expect(wrapper.findAll('[data-rule-hit]').length).toBeGreaterThan(5)
    await wrapper.find('[data-testid="rule-sort-hits"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-rule-hit]')[0].text()).toBe('1,204')

    await wrapper.get('[data-testid="toggle-rule-filters"]').trigger('click')
    await flushPromises()
    await pickSelect(wrapper, '[data-testid="rule-kind-filter"]', 'GEOIP')
    await flushPromises()
    expect(wrapper.findAll('[data-testid="rule-row"]')).toHaveLength(2)
    expect(
      wrapper.findAll('[data-testid="rule-row"]').every((item) => item.text().includes('GEOIP')),
    ).toBe(true)
    await pickSelect(wrapper, '[data-testid="rule-proxy-filter"]', 'DIRECT')
    await flushPromises()
    expect(wrapper.findAll('[data-testid="rule-row"]')).toHaveLength(1)
    await pickSelect(wrapper, '[data-testid="rule-kind-filter"]', 'all')
    await pickSelect(wrapper, '[data-testid="rule-proxy-filter"]', 'all')
    await flushPromises()
    expect(wrapper.findAll('[data-testid="rule-row"]').length).toBeGreaterThan(5)

    const row = wrapper.findAll('[data-testid="rule-row"]')[0]
    const key = row.attributes('data-rule-key')!
    const toggle = vi.spyOn(backend, 'setRuleDisabled')
    await row.find('[data-testid="rule-toggle"]').trigger('click')
    await settle(300)
    expect(toggle).toHaveBeenCalledWith(key, true)

    const disabled = wrapper
      .findAll('[data-testid="rule-row"]')
      .find((item) => item.attributes('data-rule-key') === key)!
    expect(disabled.classes()).toContain('disabled')
    // R1/R6 removes repetitive inline static hint; keeps concise 已禁用 badge with tooltip.
    expect(disabled.find('[data-testid="rule-off-tag"]').text()).toBe('已禁用')
    expect(disabled.find('[data-testid="rule-off-tag"]').attributes('title')).toContain('重启后恢复')
    expect(disabled.find('[data-testid="rule-toggle"]').text()).toBe('启用')

    await wrapper
      .findAll('[data-testid="rule-row"]')
      .find((item) => item.attributes('data-rule-key') === key)!
      .find('[data-testid="rule-toggle"]')
      .trigger('click')
    await settle(300)
    const restored = wrapper
      .findAll('[data-testid="rule-row"]')
      .find((item) => item.attributes('data-rule-key') === key)!
    expect(restored.classes()).not.toContain('disabled')
    expect(toggle).toHaveBeenLastCalledWith(key, false)

    backend.setRuleDisabled = vi.fn(async () => {
      throw new Error('重载失败')
    })
    const other = wrapper.findAll('[data-testid="rule-row"]')[1]
    const otherKey = other.attributes('data-rule-key')!
    await other.find('[data-testid="rule-toggle"]').trigger('click')
    await settle(200)
    const untouched = wrapper
      .findAll('[data-testid="rule-row"]')
      .find((item) => item.attributes('data-rule-key') === otherKey)!
    expect(untouched.classes()).not.toContain('disabled')
    expect(wrapper.findAll('.toast.error').at(-1)?.text()).toContain('规则没有修改：重载失败')
  })

  it('freezes logs while paused, counts new lines and copies the chosen range', async () => {
    const demo = createDemoBackend()
    const read = demo.state
    let logs: LogLine[] = Array.from({ length: 20 }, (_, index) => ({
      level: index % 5 === 0 ? 'error' : 'info',
      message: `line-${index}`,
      time_ms: 1000 + index,
      hint: null,
      hint_kind: null,
    }))
    demo.state = async () => ({ ...(await read.call(demo)), logs: logs.map((line) => ({ ...line })) })
    const wrapper = await mountWith(demo)
    await openPage(wrapper, 'logs')
    await flushPromises()
    expect(wrapper.findAll('.log-line')).toHaveLength(20)

    await wrapper.find('[data-testid="pause-logs"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="log-count"]').text()).toBe('20 条')
    const pausedAt = wrapper.get('[data-testid="log-paused"] time').text()
    expect(wrapper.get('.log-level-filter [data-value="issues"]').text()).toBe('警告与错误 4')

    logs = [...logs, { level: 'error', message: 'new-line', time_ms: 2000, hint: null, hint_kind: null }]
    await storeOf(wrapper).refresh()
    await flushPromises()
    expect(wrapper.find('[data-testid="log-count"]').text()).toBe('20 条')
    expect(wrapper.get('[data-testid="log-paused"] time').text()).toBe(pausedAt)
    expect(wrapper.get('.log-level-filter [data-value="issues"]').text()).toBe('警告与错误 4')
    expect(wrapper.find('[data-testid="log-new"]').text()).toBe('1')
    expect(wrapper.findAll('.log-line')).toHaveLength(20)

    const clipboard = stubClipboard()
    await wrapper.findAll('[data-testid="copy-log-line"]')[0].trigger('click')
    await flushPromises()
    expect(String(clipboard.mock.calls[0]?.[0])).toContain('line-0')

    await (await menuItem('toggle-log-filters', 'log-level-error')).trigger('click')
    await flushPromises()
    const visibleErrors = wrapper.findAll('[data-testid="copy-log-line"]').length
    expect(visibleErrors).toBe(4)
    await wrapper.get('.log-toolbar [data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-testid="copy-logs"]').trigger('click')
    await flushPromises()
    const copied = String(clipboard.mock.calls.at(-1)?.[0])
    expect(copied.split('\n')).toHaveLength(visibleErrors)
    expect(copied.split('\n').every((line) => line.includes('[error]'))).toBe(true)
    expect(copied).not.toContain('new-line')

    await wrapper.find('.log-level-filter [data-value="all"]').trigger('click')
    await wrapper.find('[data-testid="pause-logs"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="log-count"]').text()).toBe('21 条')
    expect(wrapper.find('[data-testid="log-paused"]').exists()).toBe(false)
    expect(wrapper.findAll('.log-line')).toHaveLength(21)
  })

  it('reloads rules when the active profile changes and ignores a late previous response', async () => {
    const { wrapper, backend } = await mountApp()
    const store = storeOf(wrapper)
    store.stop()
    store.snapshot.value = { ...store.snapshot.value, kernel_running: true, active_id: 'first' }
    type Result = Awaited<ReturnType<typeof backend.rules>>
    let finishOld!: (value: Result) => void
    const pending = new Promise<Result>((resolve) => { finishOld = resolve })
    const result = (payload: string): Result => ({ rules: [{ kind: 'Domain', payload, proxy: 'DIRECT', hit_count: null,
      last_hit: null, key: payload, disabled: false }], error: null, disabled: [] })
    const read = vi.spyOn(backend, 'rules').mockReturnValueOnce(pending).mockResolvedValue(result('new.example'))
    await openPage(wrapper, 'rules')
    store.snapshot.value = { ...store.snapshot.value, active_id: 'second' }
    await flushPromises()
    expect(read).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('new.example')
    finishOld(result('old.example'))
    await flushPromises()
    expect(wrapper.text()).not.toContain('old.example')
    store.snapshot.value = { ...store.snapshot.value, upload: 123 }
    await flushPromises()
    expect(read).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('new.example')
  })

  it('preserves kernel port, TUN and DNS input drafts across polling ticks without resetting', async () => {
    const { wrapper, backend } = await mountApp()
    const saveSpy = vi.spyOn(backend, 'saveSettings')
    const body = new DOMWrapper(document.body)
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)

    await openPage(wrapper, 'settings')
    await wrapper.find('[data-testid="settings-tabs"] [data-value="network"]').trigger('click')
    await flushPromises()

    const portInput = wrapper.find('[data-testid="mixed-port-input"]')
    await portInput.trigger('focus')
    await portInput.setValue('7891')
    expect(wrapper.find('[data-testid="save-port"]').exists()).toBe(true)

    // Multiple 1s live-traffic polling ticks must never reset the focused or dirty port input.
    await settle(3500)
    expect((portInput.element as HTMLInputElement).value).toBe('7891')
    expect(wrapper.find('[data-testid="save-port"]').exists()).toBe(true)

    await wrapper.find('[data-testid="save-port"]').trigger('click')
    await settle(600)
    expect(saveSpy).toHaveBeenCalledWith(expect.objectContaining({ mixed_port: 7891 }))
    expect((portInput.element as HTMLInputElement).value).toBe('7891')
    expect(wrapper.find('[data-testid="save-port"]').exists()).toBe(false)

    // A focused TUN field survives polling ticks too, and commits when it loses focus.
    await wrapper.find('[data-testid="settings-tabs"] [data-value="tun"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-testid="tun-settings"] [data-value="gvisor"]').trigger('click')
    const mtuInput = wrapper.find('input[aria-label="MTU"]')
    await mtuInput.trigger('focus')
    await mtuInput.setValue('1420')
    await settle(3500)
    expect((mtuInput.element as HTMLInputElement).value).toBe('1420')
    expect(wrapper.find('[data-testid="tun-settings"] [data-value="gvisor"]').attributes('aria-checked')).toBe('true')
    await mtuInput.trigger('blur')
    await settle(600)
    expect(saveSpy).toHaveBeenCalledWith(
      expect.objectContaining({ tun: expect.objectContaining({ stack: 'gvisor', mtu: 1420 }) }),
    )

    // The DNS server editor keeps its draft while the snapshot keeps refreshing.
    await wrapper.find('[data-testid="settings-tabs"] [data-value="dns"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-testid="dns-enhanced-mode"] [data-value="redir-host"]').trigger('click')
    await settle(600)
    await wrapper.find('[data-testid="open-dns-nameserver"]').trigger('click')
    await flushPromises()
    const nsInput = body.find('[data-testid="dns-nameserver-input"]')
    await nsInput.setValue('https://1.1.1.1/dns-query')
    await settle(3500)
    expect((nsInput.element as HTMLTextAreaElement).value).toBe('https://1.1.1.1/dns-query')
    await body.find('[data-testid="dns-nameserver-save"]').trigger('click')
    await settle(600)
    expect(saveSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        dns: expect.objectContaining({ enhanced_mode: 'redir-host', nameserver: ['https://1.1.1.1/dns-query'] }),
      }),
    )
  })

  it('offers one-click jump to kernel port settings when a port conflict occurs', async () => {
    const conflictMsg =
      '端口 127.0.0.1:7890 已被其他程序占用，内核无法启动。请关闭占用它的程序（例如另一个 Clash / mihomo 客户端），或在设置中更换混合端口后重试。'
    const demo = createDemoBackend()
    const readState = demo.state.bind(demo)
    let conflicted = false
    demo.connect = async () => {
      conflicted = true
      throw new Error(conflictMsg)
    }
    demo.state = async () => {
      const snap = await readState()
      if (!conflicted) return snap
      return {
        ...snap,
        failure_hint: 'port' as const,
        logs: [...snap.logs, { time_ms: Date.now(), level: 'error' as const, message: conflictMsg, hint: 'port' as const, hint_kind: 'mixed' as const }],
      }
    }

    const wrapper = await mountWith(demo)
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)

    expect(wrapper.find('[data-testid="home-failure"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="failure-open-settings"]').text()).toBe('更换端口')

    await openPage(wrapper, 'logs')
    await settle(3200)
    expect(wrapper.find('[data-testid="log-conflict"]').exists()).toBe(true)
    await wrapper.find('[data-testid="logs-open-settings"]').trigger('click')
    await settle(100)
    expect(wrapper.find('.main').attributes('data-page')).toBe('settings')
    const row = wrapper.get('[data-setting="mixed-port"]')
    expect(row.classes()).toContain('srow-flash')
    expect(row.find('[data-testid="mixed-port-input"]').exists()).toBe(true)
  })

  it('saves complete DNS overrides including filter mode, nameserver-policy and custom hosts', async () => {
    const { wrapper, backend } = await mountApp()
    const saveSpy = vi.spyOn(backend, 'saveSettings')
    const body = new DOMWrapper(document.body)
    const lastDns = () => saveSpy.mock.calls.at(-1)![0].dns

    await wrapper.find('.sidebar [data-page="settings"]').trigger('click')
    await flushPromises()
    await wrapper.find('[data-testid="settings-tabs"] [data-value="dns"]').trigger('click')
    await flushPromises()

    // Advanced rows apply one at a time; each save builds on the previous one.
    await wrapper.find('[data-testid="dns-filter-mode"] [data-value="whitelist"]').trigger('click')
    await settle(300)
    const listen = wrapper.find('[data-testid="dns-listen"]')
    await listen.trigger('focus')
    await listen.setValue('127.0.0.1:1053')
    await listen.trigger('blur')
    await settle(300)
    await wrapper.find('[data-testid="dns-prefer-h3"]').trigger('click')
    await settle(300)
    await wrapper.find('[data-testid="dns-cache-algorithm"] [data-value="arc"]').trigger('click')
    await settle(300)
    await wrapper.find('[data-testid="dns-system-hosts"]').trigger('click')
    await settle(300)

    // Policy: CN preset + a custom entry, saved from its dialog.
    await wrapper.find('[data-testid="open-dns-policy"]').trigger('click')
    await flushPromises()
    await body.find('[data-testid="preset-cn-policy"]').trigger('click')
    await body.find('[data-testid="policy-pattern-input"]').setValue('+.corp.local')
    await body.find('[data-testid="policy-servers-input"]').setValue('10.0.0.53')
    await body.find('[data-testid="add-policy-btn"]').trigger('click')
    await body.find('[data-testid="save-dns-policy"]').trigger('click')
    await settle(500)

    // Hosts: one mapping, saved from its dialog.
    await wrapper.find('[data-testid="open-dns-hosts"]').trigger('click')
    await flushPromises()
    await body.find('[data-testid="host-domain-input"]').setValue('router.local')
    await body.find('[data-testid="host-target-input"]').setValue('192.168.1.1')
    await body.find('[data-testid="add-host-btn"]').trigger('click')
    await body.find('[data-testid="save-dns-hosts"]').trigger('click')
    await settle(500)

    expect(lastDns()).toEqual(
      expect.objectContaining({
        listen: '127.0.0.1:1053',
        fake_ip_filter_mode: 'whitelist',
        prefer_h3: true,
        cache_algorithm: 'arc',
        use_system_hosts: false,
        nameserver_policy: {
          'geosite:cn,private': ['https://doh.pub/dns-query', '223.5.5.5'],
          '+.corp.local': ['10.0.0.53'],
        },
        hosts: {
          'router.local': ['192.168.1.1'],
        },
      }),
    )
  })

  it('supports selecting the GLOBAL node after switching outbound mode on Home and Proxies', async () => {
    localStorage.clear()
    const { wrapper, backend } = await mountApp({}, 1280)
    const selectSpy = vi.spyOn(backend, 'selectNode')

    // Rule mode: GLOBAL is hidden from Home groups card
    expect(wrapper.find('[data-testid="groups-card"] [data-group="GLOBAL"]').exists()).toBe(false)

    // Switch to global mode on Home: hero node capsule points to GLOBAL without duplicating it in groups-card (R2).
    await wrapper.find('[data-testid="mode-segmented"] [data-value="global"]').trigger('click')
    await settle(200)
    expect(wrapper.find('[data-testid="hero-node-pill"]').text()).toContain('GLOBAL')
    expect(wrapper.find('[data-testid="groups-card"] [data-group="GLOBAL"]').exists()).toBe(false)

    // Pick a GLOBAL node from Home's in-place node picker
    await wrapper.find('[data-testid="hero-node-pill"]').trigger('click')
    await flushPromises()
    const picker = document.body.querySelector<HTMLElement>('[data-testid="home-node-picker"]')
    expect(picker?.getAttribute('data-group')).toBe('GLOBAL')
    document.body.querySelector<HTMLElement>('[data-testid="picker-node-日本 01"]')?.click()
    await settle(200)
    expect(selectSpy).toHaveBeenCalledWith('GLOBAL', '日本 01')
    expect(wrapper.find('[data-testid="hero-node-pill"]').text()).toContain('日本 01')

    // Navigate to Proxies: GLOBAL leads the list and is automatically expanded
    storeOf(wrapper).go('proxies')
    await flushPromises()
    const cards = wrapper.findAll('[data-group-card]')
    expect(cards[0]?.attributes('data-group-card')).toBe('GLOBAL')
    expect(cards[0]?.classes('open')).toBe(true)

    // Pick another GLOBAL node in Proxies
    await cards[0]!.find('[data-testid="node-select-香港 02"]').trigger('click')
    await settle(200)
    expect(selectSpy).toHaveBeenCalledWith('GLOBAL', '香港 02')
    expect(cards[0]!.get('[data-testid="group-now"]').text()).toContain('香港 02')

    // Switch back to rule mode in Proxies: GLOBAL disappears
    await wrapper.find('.proxies .page-header-actions [data-value="rule"]').trigger('click')
    await settle(200)
    expect(wrapper.find('[data-group-card="GLOBAL"]').exists()).toBe(false)
  })

  it('R10: renders desktop sidebar standalone status card and quick-control popover in expanded and collapsed states', async () => {
    const { wrapper, backend } = await mountApp({ os: 'windows' }, 1280)
    const setModeSpy = vi.spyOn(backend, 'setMode')
    const setProxySpy = vi.spyOn(backend, 'setSystemProxy')
    const setTunSpy = vi.spyOn(backend, 'setTun')

    // Connect on Home, then navigate to Rules so the sidebar status card appears.
    await wrapper.find('[data-testid="power"]').trigger('click')
    await settle(1500)
    expect(wrapper.find('[data-testid="side-status"]').exists()).toBe(false)

    await openPage(wrapper, 'rules')
    await flushPromises()
    const card = wrapper.get('[data-testid="side-status"]')
    expect(card.classes()).toContain('on')
    expect(wrapper.get('[data-testid="side-exit-node"]').text().trim().length).toBeGreaterThan(0)
    expect(wrapper.get('[data-testid="side-status-route"]').text()).toContain('规则')
    expect(wrapper.get('[data-testid="side-status-route"]').text()).toContain('系统代理')
    expect(wrapper.find('[data-testid="side-status-rates"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="side-power"]').exists()).toBe(true)

    // Open quick-control popover from the expanded sidebar status card and switch mode/proxy/TUN.
    await wrapper.get('[data-testid="side-status-route"]').trigger('click')
    await flushPromises()
    const popover = () => document.body.querySelector<HTMLElement>('[data-testid="side-quick-popover"]')
    expect(popover()).not.toBeNull()
    expect(popover()!.querySelector('[data-testid="side-quick-proxy"]')).not.toBeNull()
    expect(popover()!.querySelector('[data-testid="side-quick-tun"]')).not.toBeNull()
    expect(popover()!.querySelector('[data-testid="side-quick-lan"]')).toBeNull()

    popover()!.querySelector<HTMLElement>('[data-testid="side-quick-mode"] [data-value="global"]')!.click()
    await settle(300)
    expect(setModeSpy).toHaveBeenCalledWith('global')
    expect(storeOf(wrapper).snapshot.value.mode).toBe('global')
    expect(wrapper.get('[data-testid="side-status-route"]').text()).toContain('全局')

    popover()!.querySelector<HTMLElement>('[data-testid="side-quick-tun"]')!.click()
    await settle(600)
    expect(setTunSpy).toHaveBeenCalledWith(true)
    expect(storeOf(wrapper).snapshot.value.tun).toBe(true)

    popover()!.querySelector<HTMLElement>('[data-testid="side-quick-proxy"]')!.click()
    await settle(400)
    expect(setProxySpy).toHaveBeenCalledWith(false)
    expect(storeOf(wrapper).snapshot.value.system_proxy).toBe(false)

    // Escape closes the popover cleanly.
    press(document, 'Escape')
    await flushPromises()
    expect(popover()).toBeNull()

    // Collapse the sidebar rail: hovering or clicking the bottom indicator opens the same quick-control popover.
    await wrapper.get('[data-testid="sidebar-toggle"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="side-collapsed-trigger"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="side-status-meta"]').exists()).toBe(false)

    await wrapper.get('[data-testid="side-status"]').trigger('mouseenter')
    await flushPromises()
    expect(popover()).not.toBeNull()
    await wrapper.get('[data-testid="side-status"]').trigger('mouseleave')
    await settle(250)
    expect(popover()).toBeNull()

    // Clicking pins the collapsed popover open and lets the user toggle mode & disconnect.
    await wrapper.get('[data-testid="side-collapsed-trigger"]').trigger('click')
    await flushPromises()
    expect(popover()).not.toBeNull()
    popover()!.querySelector<HTMLElement>('[data-testid="side-quick-mode"] [data-value="direct"]')!.click()
    await settle(300)
    expect(storeOf(wrapper).snapshot.value.mode).toBe('direct')

    // Return to Home: synced with sidebar quick controls.
    popover()!.querySelector<HTMLElement>('[data-testid="side-quick-home"]')!.click()
    await flushPromises()
    expect(popover()).toBeNull()
    expect(wrapper.find('[data-testid="mode-segmented"] [data-value="direct"]').attributes('aria-checked')).toBe('true')
    expect(wrapper.find('[data-testid="toggle-tun"]').attributes('aria-checked')).toBe('true')
    expect(wrapper.find('[data-testid="toggle-proxy"]').attributes('aria-checked')).toBe('false')
  })

  it('R10: shows LAN sharing and TUN toggles in the sidebar quick-control popover under Web Panel mode', async () => {
    vi.useFakeTimers()
    const demo = createDemoBackend({ os: 'linux' })
    const saveSettingsSpy = vi.spyOn(demo, 'saveSettings')
    const setTunSpy = vi.spyOn(demo, 'setTun')
    const originalFetch = globalThis.fetch
    const originalEventSource = globalThis.EventSource
    class StubEventSource {
      addEventListener() {}
      removeEventListener() {}
      close() {}
    }
    vi.stubGlobal('EventSource', StubEventSource as unknown as typeof EventSource)
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url
      if (url.endsWith('/api/auth/status')) {
        return new Response(
          JSON.stringify({ mode: 'server', auth_required: false, authenticated: true, version: '0.1.95' }),
          { status: 200, headers: { 'Content-Type': 'application/json' } },
        )
      }
      if (url.includes('/api/rpc/')) {
        const cmd = url.split('/api/rpc/')[1] ?? ''
        const body = init?.body ? JSON.parse(String(init.body)) : {}
        if (cmd === 'shell_state') {
          return new Response(JSON.stringify({ ...(await demo.shell()), server_mode: true }), { status: 200 })
        }
        if (cmd === 'app_info') return new Response(JSON.stringify(await demo.appInfo()), { status: 200 })
        if (cmd === 'profile_state') return new Response(JSON.stringify(await demo.state()), { status: 200 })
        if (cmd === 'kernel_state') return new Response(JSON.stringify(await demo.kernel()), { status: 200 })
        if (cmd === 'kernel_engines') return new Response(JSON.stringify(await demo.engines()), { status: 200 })
        if (cmd === 'kill_switch_status') return new Response(JSON.stringify(await demo.killSwitchStatus()), { status: 200 })
        if (cmd === 'wifi_scene_status') return new Response(JSON.stringify(await demo.wifiSceneStatus()), { status: 200 })
        if (cmd === 'webdav_sync_status') return new Response(JSON.stringify(await demo.webdavSyncStatus()), { status: 200 })
        if (cmd === 'save_kernel_settings') {
          return new Response(JSON.stringify(await demo.saveSettings(body.settings)), { status: 200 })
        }
        if (cmd === 'set_tun_enabled') {
          return new Response(JSON.stringify(await demo.setTun(Boolean(body.enabled))), { status: 200 })
        }
        return new Response(JSON.stringify({}), { status: 200 })
      }
      return new Response(null, { status: 204 })
    })
    globalThis.fetch = fetchMock as unknown as typeof fetch

    try {
      const wrapper = mount(App, { props: { width: 1280 }, attachTo: document.body })
      mounted.push(wrapper)
      await settle(100)
      await openPage(wrapper, 'rules')
      await flushPromises()
      await wrapper.get('[data-testid="side-status-route"]').trigger('click')
      await flushPromises()

      const popover = document.body.querySelector<HTMLElement>('[data-testid="side-quick-popover"]')
      expect(popover).not.toBeNull()
      expect(popover!.querySelector('[data-testid="side-quick-proxy"]')).toBeNull()
      const lanToggle = popover!.querySelector<HTMLElement>('[data-testid="side-quick-lan"]')
      const tunToggle = popover!.querySelector<HTMLElement>('[data-testid="side-quick-tun"]')
      expect(lanToggle).not.toBeNull()
      expect(tunToggle).not.toBeNull()

      lanToggle!.click()
      await settle(400)
      expect(saveSettingsSpy).toHaveBeenCalledWith(expect.objectContaining({ allow_lan: true }))

      tunToggle!.click()
      await settle(400)
      expect(setTunSpy).toHaveBeenCalledWith(true)
    } finally {
      globalThis.fetch = originalFetch
      vi.stubGlobal('EventSource', originalEventSource)
    }
  })

  it('R10: exposes the floating status window toggle only on Windows/Linux with Wayland notice', async () => {
    // Windows: toggle visible and invokes setFloatingWindow.
    const win = await mountApp({ os: 'windows' }, 1280)
    const setFloatingSpy = vi.spyOn(win.backend, 'setFloatingWindow')
    storeOf(win.wrapper).openSettings('general')
    await flushPromises()
    expect(win.wrapper.find('[data-testid="floating-window-setting"]').exists()).toBe(true)
    expect(win.wrapper.find('[data-testid="floating-window-limited-note"]').exists()).toBe(false)
    expect(win.wrapper.get('[data-testid="floating-window-toggle"]').attributes('aria-checked')).toBe('false')

    await win.wrapper.get('[data-testid="floating-window-toggle"]').trigger('click')
    await settle(200)
    expect(setFloatingSpy).toHaveBeenCalledWith(true)
    expect(win.wrapper.get('[data-testid="floating-window-toggle"]').attributes('aria-checked')).toBe('true')

    // Linux Wayland: shows compositor limitation note.
    const linux = await mountApp({ os: 'linux' }, 1280)
    const linuxStore = storeOf(linux.wrapper)
    linuxStore.app.value = { ...linuxStore.app.value!, floating_window_limited: true }
    linuxStore.openSettings('general')
    await flushPromises()
    expect(linux.wrapper.find('[data-testid="floating-window-setting"]').exists()).toBe(true)
    expect(linux.wrapper.get('[data-testid="floating-window-limited-note"]').text()).toContain('Wayland')

    // macOS: hidden (uses native menu bar speed toggle instead).
    const mac = await mountApp({ os: 'macos' }, 1280)
    storeOf(mac.wrapper).openSettings('general')
    await flushPromises()
    expect(mac.wrapper.find('[data-testid="floating-window-setting"]').exists()).toBe(false)
    expect(mac.wrapper.find('[data-testid="tray-speed-setting"]').exists()).toBe(true)
  })

  it('R10: detects ?window=floating and runs FloatingWindow with live rates, double-click and right-click controls', async () => {
    expect(isFloatingWindowUrl('?window=floating')).toBe(true)
    expect(isFloatingWindowUrl('?demo=desktop&window=floating')).toBe(true)
    expect(isFloatingWindowUrl('?window=main')).toBe(false)
    expect(isFloatingWindowUrl('')).toBe(false)

    vi.useFakeTimers()
    const backend = createDemoBackend({ os: 'windows' })
    const showMainSpy = vi.spyOn(backend, 'showMainWindow')
    const setFloatingSpy = vi.spyOn(backend, 'setFloatingWindow')
    const setModeSpy = vi.spyOn(backend, 'setMode')
    const setProxySpy = vi.spyOn(backend, 'setSystemProxy')
    const setTunSpy = vi.spyOn(backend, 'setTun')

    const wrapper = mount(FloatingWindow, { props: { backend }, attachTo: document.body })
    mounted.push(wrapper)
    await settle(100)

    expect(wrapper.get('[data-testid="floating-dot"]').classes()).toContain('off')
    expect(wrapper.get('[data-testid="floating-mode"]').text()).toBe('规则')
    expect(wrapper.get('[data-testid="floating-down"]').text()).toBe('0 B/s')

    // Double-clicking the floating pill brings up the main window.
    await wrapper.get('[data-testid="floating-pill"]').trigger('dblclick')
    await flushPromises()
    expect(showMainSpy).toHaveBeenCalledTimes(1)

    // Right-clicking opens the quick-control context menu.
    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    expect(wrapper.find('[data-testid="floating-context-menu"]').exists()).toBe(true)

    // Connect from context menu and check live status dot & speeds.
    await wrapper.get('[data-testid="floating-menu-power"]').trigger('click')
    await settle(1500)
    expect(wrapper.get('[data-testid="floating-dot"]').classes()).toContain('on')

    // Switch mode, toggle proxy & TUN, then close floating window from context menu.
    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-mode-global"]').trigger('click')
    await settle(300)
    expect(setModeSpy).toHaveBeenCalledWith('global')
    expect(wrapper.get('[data-testid="floating-mode"]').text()).toBe('全局')

    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-tun"]').trigger('click')
    await settle(400)
    expect(setTunSpy).toHaveBeenCalledWith(true)

    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-proxy"]').trigger('click')
    await settle(400)
    expect(setProxySpy).toHaveBeenCalledWith(false)

    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-close"]').trigger('click')
    await settle(200)
    expect(setFloatingSpy).toHaveBeenCalledWith(false)
  })

  it('R10: FloatingWindow defers OS drag until movement threshold so double-click opens main window once', async () => {
    await import('@tauri-apps/api/window')
    vi.useFakeTimers()
    const invoke = vi.fn(async () => undefined)
    const hadTauri = '__TAURI_INTERNALS__' in window
    const prevTauri = (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__
    ;(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
      metadata: { currentWindow: { label: 'floating' } },
      invoke,
    }

    try {
      const backend = createDemoBackend({ os: 'windows' })
      const showMainSpy = vi.spyOn(backend, 'showMainWindow')
      const wrapper = mount(FloatingWindow, { props: { backend }, attachTo: document.body })
      mounted.push(wrapper)
      await settle(100)

      const pill = wrapper.get('[data-testid="floating-pill"]')

      // Plain single click (even with tiny < 4px jitter) must not start OS window dragging.
      await pill.trigger('mousedown', { button: 0, detail: 1, clientX: 20, clientY: 20 })
      window.dispatchEvent(new MouseEvent('mousemove', { clientX: 22, clientY: 21, buttons: 1 }))
      window.dispatchEvent(new MouseEvent('mouseup', { button: 0 }))
      await flushPromises()
      expect(invoke).not.toHaveBeenCalled()
      expect(showMainSpy).not.toHaveBeenCalled()

      // Full native double-click sequence: first press never enters OS drag, second press + dblclick opens main window once.
      await pill.trigger('mousedown', { button: 0, detail: 1, clientX: 20, clientY: 20 })
      window.dispatchEvent(new MouseEvent('mouseup', { button: 0 }))
      await pill.trigger('mousedown', { button: 0, detail: 2, clientX: 20, clientY: 20 })
      window.dispatchEvent(new MouseEvent('mousemove', { clientX: 30, clientY: 20, buttons: 1 }))
      window.dispatchEvent(new MouseEvent('mouseup', { button: 0 }))
      await pill.trigger('dblclick')
      await flushPromises()
      expect(invoke).not.toHaveBeenCalled()
      expect(showMainSpy).toHaveBeenCalledTimes(1)

      // Window blur or released button clears pending drag state without starting a drag.
      await pill.trigger('mousedown', { button: 0, detail: 1, clientX: 20, clientY: 20 })
      window.dispatchEvent(new Event('blur'))
      window.dispatchEvent(new MouseEvent('mousemove', { clientX: 40, clientY: 20, buttons: 1 }))
      await flushPromises()
      expect(invoke).not.toHaveBeenCalled()

      await pill.trigger('mousedown', { button: 0, detail: 1, clientX: 20, clientY: 20 })
      window.dispatchEvent(new MouseEvent('mousemove', { clientX: 40, clientY: 20, buttons: 0 }))
      await flushPromises()
      expect(invoke).not.toHaveBeenCalled()

      // Holding primary button and moving >= 4px initiates OS window dragging once.
      await pill.trigger('mousedown', { button: 0, detail: 1, clientX: 20, clientY: 20 })
      window.dispatchEvent(new MouseEvent('mousemove', { clientX: 25, clientY: 20, buttons: 1 }))
      window.dispatchEvent(new MouseEvent('mousemove', { clientX: 45, clientY: 25, buttons: 1 }))
      await flushPromises()
      expect(invoke).toHaveBeenCalledTimes(1)
      expect(invoke).toHaveBeenCalledWith(
        'plugin:window|start_dragging',
        { label: 'floating' },
        undefined,
      )
    } finally {
      if (hadTauri) {
        ;(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = prevTauri
      } else {
        delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__
      }
    }
  })

  it('R10: FloatingWindow calls syncTray after live right-click control mutations', async () => {
    vi.useFakeTimers()
    const base = createDemoBackend({ os: 'windows' })
    const liveBackend = { ...base, live: true }
    const syncTraySpy = vi.spyOn(liveBackend, 'syncTray')

    const wrapper = mount(FloatingWindow, { props: { backend: liveBackend }, attachTo: document.body })
    mounted.push(wrapper)
    await settle(100)

    // Connect
    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-power"]').trigger('click')
    await settle(1500)
    expect(syncTraySpy).toHaveBeenCalledTimes(1)

    // Switch outbound mode
    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-mode-global"]').trigger('click')
    await settle(300)
    expect(syncTraySpy).toHaveBeenCalledTimes(2)

    // Toggle TUN
    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-tun"]').trigger('click')
    await settle(400)
    expect(syncTraySpy).toHaveBeenCalledTimes(3)

    // Toggle system proxy
    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-proxy"]').trigger('click')
    await settle(400)
    expect(syncTraySpy).toHaveBeenCalledTimes(4)

    // Disconnect
    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-power"]').trigger('click')
    await settle(1500)
    expect(syncTraySpy).toHaveBeenCalledTimes(5)

    // Rejected action should not spuriously sync tray
    liveBackend.setMode = vi.fn(async () => {
      throw new Error('mode failed')
    })
    await wrapper.get('[data-testid="floating-pill"]').trigger('contextmenu')
    await flushPromises()
    await wrapper.get('[data-testid="floating-menu-mode-direct"]').trigger('click')
    await settle(200)
    expect(syncTraySpy).toHaveBeenCalledTimes(5)
  })
})

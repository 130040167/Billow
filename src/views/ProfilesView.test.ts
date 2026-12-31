import { flushPromises, mount } from '@vue/test-utils'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE } from '../lib/store'
import { registerLayer } from '../lib/ui/focus'
import { useHotkeys } from '../lib/ui/hotkeys'
import ProfilesView from './ProfilesView.vue'

const cleanups: (() => void)[] = []

afterEach(() => {
  cleanups.splice(0).forEach((cleanup) => cleanup())
  document.body.innerHTML = ''
  document.documentElement.classList.remove('compact')
  localStorage.clear()
  vi.restoreAllMocks()
  vi.useRealTimers()
})

async function settle(ms = 400) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function mountProfiles() {
  vi.useFakeTimers()
  const backend = createDemoBackend()
  const store = createStore(backend)
  const wrapper = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  store.start()
  await settle(200)
  const profile = store.snapshot.value.profiles.find((item) => item.kind === 'subscription')!
  return { wrapper, store, backend, profile }
}

async function openMenu(id: string) {
  document.querySelector<HTMLElement>(`[data-menu-trigger="${id}"]`)!.click()
  await flushPromises()
}

function menuItem(id: string) {
  return document.querySelector<HTMLElement>(`[role="menu"] [data-menu-item="${id}"]`)
}

function menuInfo(id: string) {
  return document.querySelector<HTMLElement>(`[role="menu"] [data-menu-info="${id}"]`)?.textContent?.trim()
}

describe('subscription failure recovery', () => {
  it('explains an invalid initial import and opens its editor without enabling it', async () => {
    const { wrapper, store } = await mountProfiles()
    const originalId = store.snapshot.value.active_id
    store.snapshot.value = {
      ...store.snapshot.value,
      profiles: store.snapshot.value.profiles.map((item) => item.id === 'p2'
        ? { ...item, failure: '配置无法应用', updated_ms: Date.now(), last_success_ms: null, proxy_count: 0 }
        : item),
    }
    await flushPromises()
    const card = wrapper.get('[data-profile="p2"]')
    expect(card.text()).toContain('尚无可用版本')
    await openMenu('p2')
    expect(menuInfo('success')).toBe('上次成功 从未')
    expect(menuInfo('attempt')).toContain('最近尝试')
    await openMenu('p2')
    await card.get('[data-testid="recovery-edit"]').trigger('click')
    expect(document.querySelector('[data-testid="profile-edit-url"]')).not.toBeNull()
    expect(store.snapshot.value.active_id).toBe(originalId)
  })

  it('keeps the previous selection on reload failure and sends only the failed ID on retry', async () => {
    const { wrapper, store, backend, profile } = await mountProfiles()
    const before = store.snapshot.value
    const content = await backend.content(profile.id)
    const failed = {
      ...before,
      profiles: before.profiles.map((item) => item.id === profile.id
        ? { ...item, failure: '内核重载失败', updated_ms: Date.now() }
        : item),
    }
    const refresh = vi.spyOn(backend, 'refresh').mockResolvedValue(failed)
    await store.updateAll()
    await flushPromises()
    expect(store.snapshot.value.active_id).toBe(before.active_id)
    expect(store.current.value?.last_success_ms).toBe(profile.last_success_ms)
    expect(await backend.content(profile.id)).toBe(content)
    const card = wrapper.get(`[data-profile="${profile.id}"]`)
    expect(card.text()).toContain('仍在使用上次成功的配置')
    expect(card.get('[data-testid="recovery-logs"]').text()).toContain('重载日志')
    refresh.mockClear().mockResolvedValue({
      ...before,
      profiles: before.profiles.map((item) => item.id === profile.id ? { ...item, updated_ms: Date.now(), last_success_ms: Date.now() } : item),
    })
    await wrapper.get('[data-testid="refresh-banner-retry"]').trigger('click')
    await flushPromises()
    expect(refresh).toHaveBeenCalledExactlyOnceWith(profile.id)
    expect(card.text()).not.toContain('重载失败')
    expect(card.text()).toContain('已更新')
  })

  it('does not let a slower failed request replace the result for a corrected address', async () => {
    const { wrapper, store, backend, profile } = await mountProfiles()
    const initial = store.snapshot.value
    let finish!: (value: typeof initial) => void
    const refresh = vi.spyOn(backend, 'refresh').mockReturnValueOnce(new Promise((resolve) => { finish = resolve }))
    const pending = store.update(profile.id)
    await flushPromises()
    const corrected = {
      ...initial, profiles: initial.profiles.map((item) => item.id === profile.id
        ? { ...item, source: 'https://corrected.test', last_success_ms: Date.now(), updated_ms: Date.now() }
        : item),
    }
    store.snapshot.value = corrected
    refresh.mockResolvedValueOnce(corrected)
    await store.update(profile.id)
    finish({ ...initial, profiles: initial.profiles.map((item) => ({ ...item, failure: 'HTTP 401' })) })
    await pending
    await flushPromises()
    expect(store.current.value?.source).toBe('https://corrected.test')
    expect(store.current.value?.last_success_ms).toBe(Date.now())
    expect(wrapper.get(`[data-profile="${profile.id}"]`).text()).toContain('已更新')
    expect(wrapper.text()).not.toContain('HTTP 401')
  })
})

describe('ProfilesView subscription auto test and timeout hiding (R6, R9)', () => {
  it('adds nothing to the cards or menus while the options are off', async () => {
    const { wrapper, profile } = await mountProfiles()
    expect(profile.auto_test ?? false).toBe(false)
    expect(wrapper.find('[data-testid="profile-auto-tag"]').exists()).toBe(false)
    await openMenu(profile.id)
    expect(menuItem('edit')).not.toBeNull()
    expect(menuItem('restore-hidden')).toBeNull()
  })

  it('saves the auto test, hiding and threshold from the edit dialog and offers the restore entry', async () => {
    const { store, backend, profile } = await mountProfiles()
    const save = vi.spyOn(backend, 'setProfileAutoOptions')
    await openMenu(profile.id)
    menuItem('edit')!.click()
    await flushPromises()

    const advanced = document.querySelector<HTMLDetailsElement>('[data-testid="profile-advanced"]')!
    expect(advanced.open).toBe(false)
    // The after-update options sit in the 「更新」 group, visible without unfolding 「高级」.
    const updateGroup = document.querySelector('[data-testid="profile-edit-update"]')!
    expect(updateGroup.querySelector('[data-testid="profile-auto-test"]')).not.toBeNull()
    expect(advanced.querySelector('[data-testid="profile-auto-test"]')).toBeNull()
    const autoTest = document.querySelector<HTMLButtonElement>('[data-testid="profile-auto-test"]')!
    const autoHide = () => document.querySelector<HTMLButtonElement>('[data-testid="profile-auto-hide"]')!
    expect(autoTest.getAttribute('aria-checked')).toBe('false')
    // Hiding depends on the automatic test.
    expect(autoHide().disabled).toBe(true)
    expect(document.querySelector('[data-testid="profile-hide-threshold-row"]')).toBeNull()

    autoTest.click()
    await flushPromises()
    expect(autoHide().disabled).toBe(false)
    autoHide().click()
    await flushPromises()
    expect(document.querySelector('[data-testid="profile-hide-threshold-row"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="field-state-auto"]')).toBeNull()

    document.querySelector<HTMLButtonElement>('[data-testid="save-profile-edit"]')!.click()
    await settle(400)
    expect(save).toHaveBeenCalledWith(profile.id, true, true, 3)
    const saved = store.snapshot.value.profiles.find((item) => item.id === profile.id)!
    expect(saved.auto_test).toBe(true)
    expect(saved.auto_hide_timeouts).toBe(true)
    expect(saved.hide_threshold).toBe(3)
    expect(document.querySelector('[data-testid="profile-advanced"]')).toBeNull()

    const restore = vi.spyOn(backend, 'restoreAutoHidden')
    await openMenu(profile.id)
    menuItem('restore-hidden')!.click()
    await settle(200)
    expect(restore).toHaveBeenCalledWith(profile.id)

    // Reopening shows the stored options; turning the test off also turns hiding off.
    await openMenu(profile.id)
    menuItem('edit')!.click()
    await flushPromises()
    expect(document.querySelector<HTMLButtonElement>('[data-testid="profile-auto-test"]')!.getAttribute('aria-checked')).toBe('true')
    expect(document.querySelector<HTMLButtonElement>('[data-testid="profile-auto-hide"]')!.getAttribute('aria-checked')).toBe('true')
    expect(document.querySelector<HTMLDetailsElement>('[data-testid="profile-advanced"]')!.open).toBe(false)
    document.querySelector<HTMLButtonElement>('[data-testid="profile-auto-test"]')!.click()
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="save-profile-edit"]')!.click()
    await settle(400)
    expect(save).toHaveBeenLastCalledWith(profile.id, false, false, 3)
  })
})

describe('ProfilesView subscription cards, entries and edit groups (R5, R8)', () => {
  it('names a failed update once with an inline retry, and keeps the expiry warning throughout', async () => {
    const { wrapper, store, backend } = await mountProfiles()
    const expiring = store.snapshot.value.profiles.find((item) => item.id === 'p2')!
    const card = () => wrapper.find('[data-profile="p2"]')
    expect(card().find('[data-testid="profile-status"]').exists()).toBe(false)
    const expiry = () => card().get('[data-testid="profile-expiry"]')
    expect(expiry().attributes('data-status')).toBe('expiring')
    expect(expiry().classes()).toContain('text-warn')
    expect(expiry().text()).toMatch(/到期 · 剩 \d+ 天/)
    expect(card().text()).not.toContain('即将到期')
    expect(expiring.expire).toBeTruthy()

    // An unreachable source turns the card to 更新失败 with an inline retry.
    const original = backend.refresh
    let fail!: (error: Error) => void
    backend.refresh = vi.fn(() => new Promise<never>((_, reject) => { fail = reject }))
    void store.update('p2')
    await flushPromises()
    // A refresh does not displace the expiry warning or add a second progress label.
    expect(expiry().classes()).toContain('text-warn')
    expect(card().text().match(/更新中/g)).toHaveLength(1)
    expect(card().find('[data-testid="profile-status"]').attributes('data-status')).toBe('updating')
    expect(card().find('[data-testid="profile-status"]').classes()).not.toContain('tag')
    fail(new Error('订阅没有取回'))
    await settle(1500)
    expect(card().find('[data-testid="profile-status"]').attributes('data-status')).toBe('failed')
    expect(card().find('[data-testid="profile-status"]').element.closest('[role="alert"]')!.textContent).toContain('订阅没有取回')
    expect(card().text().match(/更新失败/g)).toHaveLength(1)
    expect(expiry().classes()).toContain('text-warn')
    expect(card().find('[data-testid="profile-status"]').text()).toBe('更新失败')
    backend.refresh = vi.fn(original)
    await card().find('[data-testid="retry-update"]').trigger('click')
    expect(backend.refresh).toHaveBeenCalledWith('p2')
    await settle(1500)
  })

  it('promotes update-all to the header alongside ··· and 添加, promotes 覆写 to a top-level tab, and keeps snapshots in ··· (R4)', async () => {
    const { wrapper, store } = await mountProfiles()
    expect(wrapper.findAll('.page-header-actions button').map((item) => item.attributes('data-testid'))).toEqual(['update-all-profiles', 'profiles-more-trigger', 'add-profile'])
    expect(wrapper.findAll('.page-header .btn.primary').map((item) => item.attributes('data-testid'))).toEqual(['add-profile'])
    expect(wrapper.find('[data-testid="profiles-tab-subscriptions"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="profiles-tab-overrides"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="profiles-tab-custom"]').exists()).toBe(false)
    const more = wrapper.get('[data-testid="profiles-more-trigger"]')

    expect(wrapper.find('[data-testid="profiles-more-badge"]').exists()).toBe(false)
    await more.trigger('click')
    await flushPromises()
    const entries = Array.from(document.querySelectorAll<HTMLElement>('[role="menu"] [role="menuitem"]')).map((el) => el.dataset.testid)
    // Overrides live in the 覆写 tab, custom rules live in RulesView; ··· keeps low-frequency snapshots & retries.
    expect(entries).toEqual(['open-snapshots'])

    document.querySelector<HTMLElement>('[data-testid="open-snapshots"]')!.click()
    await vi.dynamicImportSettled()
    await settle(200)
    expect(document.querySelector('[data-testid="snapshots-modal"]')).not.toBeNull()

    // An override needing confirmation marks the 覆写 tab with a quiet dot instead of hiding in ···.
    store.snapshot.value = {
      ...store.snapshot.value,
      override_library: [{ id: 'ov-warn', name: 'Remote JS', enabled: false, global: true, needs_script_confirmation: true }] as never,
    }
    await flushPromises()
    expect(wrapper.get('[data-testid="profiles-tab-overrides"]').attributes('title')).toBe('1 条覆写需要处理')

    // Visual rule warnings still surface the top warning banner and jump straight to Rules -> Custom Rules.
    store.snapshot.value = { ...store.snapshot.value, visual_rule_warnings: [{ rule_id: 'vr-1', policy: 'Gone', reason: '目标策略不存在' }] }
    await flushPromises()
    expect(wrapper.find('[data-testid="profiles-visual-rule-warnings"]').exists()).toBe(true)
  })

  it('runs update-all directly from the top header and reports progress (R4)', async () => {
    const { wrapper, store, backend } = await mountProfiles()
    const refresh = vi.spyOn(backend, 'refresh')
    await wrapper.get('[data-testid="update-all-profiles"]').trigger('click')
    await flushPromises()
    expect(store.busy.refreshAll).toBe(true)
    expect(wrapper.find('[data-testid="profiles-refresh-progress"]').exists()).toBe(true)
    await settle(4000)
    expect(refresh.mock.calls.map(([id]) => id)).toEqual(expect.arrayContaining(['p1', 'p2']))
  })

  it('keeps a healthy card to its name, usage and expiry, with source, nodes, schedule, overrides and rules in ··· (R4)', async () => {
    const { wrapper, store } = await mountProfiles()
    const task = store.saveOverride('p1', '+rules:\n  - DOMAIN-SUFFIX,example.com,DIRECT\n')
    await settle(300)
    await task
    const vrTask = store.saveVisualRules([
      { id: 'vr-p1', enabled: true, scope: { kind: 'profile', profile_id: 'p1' }, rule_type: 'DOMAIN-SUFFIX', value: 'demo.test', policy: 'DIRECT', no_resolve: false, note: '' },
    ])
    await settle(250)
    await vrTask
    store.snapshot.value = {
      ...store.snapshot.value,
      override_library: [{ id: 'lib-1', name: 'DNS', enabled: true, global: false }] as never,
      profiles: store.snapshot.value.profiles.map((item) => (item.id === 'p1' ? { ...item, override_ids: ['lib-1'], interval_hours: 48 } : item)),
    }
    await flushPromises()
    const card = wrapper.get('[data-profile="p1"]')
    // Up to 3 lines of text and 1 usage bar: header, usage+expiry, updated+override link.
    expect(card.get('.profile-name').text()).toBe('星河云使用中')
    expect(card.get('.usage-text').text()).toMatch(/^86\.4 GB \/ 200 GB\s*\d{4}\/\d\d\/\d\d 到期$/)
    expect(card.element.children).toHaveLength(3)
    expect(card.get('[data-testid="profile-override-count"]').text()).toBe('1 项覆写')
    expect(card.get('[role="progressbar"]').attributes('aria-valuetext')).toBe('剩余 114 GB')
    expect(card.find('.profile-kind').exists()).toBe(false)

    // One visible mark for the profile in use, plus aria-current.
    expect(card.attributes('aria-current')).toBe('true')
    expect(wrapper.text().match(/使用中/g)).toHaveLength(1)
    expect(card.findAll('.tag')).toHaveLength(0)

    await openMenu('p1')
    expect(menuInfo('source')).toBe('来源：sub.example.com')
    expect(menuInfo('success')).toMatch(/^上次成功 /)
    // The last attempt only differs from the last success after a failure.
    expect(menuInfo('attempt')).toBeUndefined()
    expect(menuInfo('remaining')).toBe('剩余 114 GB')
    expect(menuInfo('nodes')).toBe('节点数：19')
    expect(menuInfo('interval')).toBe('自动更新：每 2 天')
    expect(menuInfo('override')).toBe('已设置本配置覆写')
    expect(menuInfo('override-library')).toBe('关联覆写库：1 条')
    expect(menuInfo('rules')).toBe('生效分流规则：1 条')
    const menu = document.querySelector('[role="menu"]')!
    const info = document.getElementById(menu.getAttribute('aria-describedby')!)!
    expect((info.nextElementSibling as HTMLElement).dataset.menuItem).toBe('update')
    expect(info.querySelector('button')).toBeNull()
    await openMenu('p1')

    await card.trigger('contextmenu', { clientX: 40, clientY: 40 })
    await flushPromises()
    expect(document.querySelector('[data-testid="context-menu"] [data-menu-info="nodes"]')?.textContent).toBe('节点数：19')
  })

  it('updates a single subscription from its menu, on phones too', async () => {
    const { store, backend, profile } = await mountProfiles()
    const refresh = vi.spyOn(backend, 'refresh')
    await openMenu(profile.id)
    menuItem('update')!.click()
    await flushPromises()
    expect(refresh).toHaveBeenCalledExactlyOnceWith(profile.id)
    await settle(1500)
    const local = store.snapshot.value.profiles.find((item) => item.kind === 'local')!
    await openMenu(local.id)
    expect(menuItem('update')).toBeNull()
    expect(menuInfo('source')).toBe('来源：本地文件')
  })

  it('spells out a quota from 85% and offers a way out of every failure', async () => {
    const { wrapper, store } = await mountProfiles()
    const change = async (id: string, patch: object) => {
      store.snapshot.value = {
        ...store.snapshot.value,
        profiles: store.snapshot.value.profiles.map((item) => (item.id === id ? { ...item, ...patch } : item)),
      }
      await flushPromises()
    }
    const card = (id: string) => wrapper.get(`[data-profile="${id}"]`)
    await change('p1', { used: 84.9, total: 100 })
    expect(card('p1').find('[data-testid="profile-quota-low"]').exists()).toBe(false)
    await change('p1', { used: 85, total: 100 })
    expect(card('p1').get('[data-testid="profile-quota-low"]').text()).toBe('流量不足 · 已用 85%')
    // The distant expiry gives way on the card and moves to the menu.
    expect(card('p1').find('[data-testid="profile-expiry"]').exists()).toBe(false)
    await openMenu('p1')
    expect(menuInfo('expiry')).toMatch(/到期$/)
    await openMenu('p1')
    await change('p1', { used: 100, total: 100 })
    expect(card('p1').get('[data-testid="profile-quota-low"]').text()).toBe('流量已用完')
    // An expiry within seven days is shown next to it.
    await change('p2', { used: 90, total: 100 })
    expect(card('p2').get('[data-testid="profile-quota-low"]').text()).toContain('90%')
    expect(card('p2').get('[data-testid="profile-expiry"]').attributes('data-status')).toBe('expiring')

    await change('p3', { failure: '配置无法应用' })
    expect(card('p3').get('[role="alert"]').text()).toContain('配置无法应用')
    expect(card('p3').get('[role="alert"] button').text()).toBe('编辑配置文件')
    await card('p3').get('[role="alert"] button').trigger('click')
    await settle(100)
    expect(document.querySelector('[role="dialog"] h2')?.textContent).toContain('编辑 · ')
  })

  it('marks the edge a dragged card will land on', async () => {
    const { wrapper, store } = await mountProfiles()
    const dataTransfer = {
      types: ['application/x-billow-reorder'],
      setData: () => {},
      getData: () => '',
      effectAllowed: 'move',
      dropEffect: 'none',
    }
    const card = (id: string) => wrapper.get(`[data-profile="${id}"]`)
    // The active profile stays on top and takes no part in the order.
    expect(card('p1').attributes('draggable')).toBe('false')
    expect(card('p2').attributes('draggable')).toBe('true')
    await card('p2').trigger('dragstart', { dataTransfer })
    expect(card('p2').classes()).toContain('dragging')
    await card('p2').trigger('dragover', { dataTransfer })
    expect(dataTransfer.dropEffect).toBe('move')
    expect(card('p2').classes().some((name) => name.startsWith('drop-'))).toBe(false)
    await card('p1').trigger('dragover', { dataTransfer })
    expect(card('p1').classes().some((name) => name.startsWith('drop-'))).toBe(false)
    await card('p3').trigger('dragover', { dataTransfer })
    expect(dataTransfer.dropEffect).toBe('move')
    expect(card('p3').classes()).toContain('drop-after')
    await wrapper.get('.page.profiles').trigger('dragover', { dataTransfer })
    expect(wrapper.find('.drop-after').exists()).toBe(false)
    await card('p3').trigger('drop', { dataTransfer })
    await settle(200)
    // Moving forward lands past the target, moving back lands before it.
    expect(store.snapshot.value.profiles.map((item) => item.id)).toEqual(['p1', 'p3', 'p2'])
    await card('p2').trigger('dragstart', { dataTransfer })
    await card('p3').trigger('dragover', { dataTransfer })
    expect(dataTransfer.dropEffect).toBe('move')
    expect(card('p3').classes()).toContain('drop-before')
    await card('p2').trigger('dragend')
    expect(wrapper.find('.dragging, .drop-before').exists()).toBe(false)
  })

  it('keeps a move cursor effect while reordering override library and bound lists', async () => {
    const { store } = await mountProfiles()
    const current = store.current.value!
    const saveFirst = store.saveOverrideItem({ name: 'First', global: false, content: '' })
    await settle(100)
    await saveFirst
    const saveSecond = store.saveOverrideItem({ name: 'Second', global: false, content: '' })
    await settle(100)
    await saveSecond
    const ids = store.snapshot.value.override_library.map((item) => item.id)
    const bind = store.setProfileOverrides(current.id, ids)
    await settle(100)
    await bind
    store.setTab('profiles', 'overrides')
    await flushPromises()
    await vi.dynamicImportSettled()
    await settle(100)

    const fireDrag = (element: Element, type: string, dataTransfer: object) => {
      const event = new Event(type, { bubbles: true, cancelable: true })
      Object.defineProperty(event, 'dataTransfer', { value: dataTransfer })
      element.dispatchEvent(event)
      return event
    }
    const makeDataTransfer = (initial = 'none') => {
      const data = new Map<string, string>()
      return {
        types: ['application/x-billow-reorder'],
        effectAllowed: 'move',
        dropEffect: initial,
        setData: (kind: string, value: string) => data.set(kind, value),
        getData: (kind: string) => data.get(kind) ?? '',
      }
    }

    const [firstId, secondId] = ids as [string, string]
    const first = document.querySelector<HTMLElement>(`[data-testid="override-item-${firstId}"]`)!
    const second = document.querySelector<HTMLElement>(`[data-testid="override-item-${secondId}"]`)!
    const libraryDt = makeDataTransfer()
    fireDrag(first, 'dragstart', libraryDt)
    const libraryOver = fireDrag(second, 'dragover', libraryDt)
    expect(libraryOver.defaultPrevented).toBe(true)
    expect(libraryDt.dropEffect).toBe('move')
    await flushPromises()
    expect(second.classList.contains('drag-over')).toBe(true)
    fireDrag(second, 'drop', libraryDt)
    await settle(100)
    fireDrag(first, 'dragend', libraryDt)
    expect(store.snapshot.value.override_library.map((item) => item.id)).toEqual([secondId, firstId])

    const boundFirst = document.querySelector<HTMLElement>(`[data-testid="bound-override-${firstId}"]`)!
    const boundSecond = document.querySelector<HTMLElement>(`[data-testid="bound-override-${secondId}"]`)!
    const boundDt = makeDataTransfer()
    fireDrag(boundFirst, 'dragstart', boundDt)
    const boundOver = fireDrag(boundSecond, 'dragover', boundDt)
    expect(boundOver.defaultPrevented).toBe(true)
    expect(boundDt.dropEffect).toBe('move')
    await flushPromises()
    expect(boundSecond.classList.contains('drag-over')).toBe(true)
    fireDrag(boundSecond, 'drop', boundDt)
    await settle(100)
    fireDrag(boundFirst, 'dragend', boundDt)
    const updated = store.snapshot.value.profiles.find((item) => item.id === current.id)!
    expect(updated.override_ids).toEqual([secondId, firstId])
  })

  it('closes the right-click menu when its profile disappears in the background', async () => {
    const { wrapper, store } = await mountProfiles()
    const before = store.snapshot.value
    const [kept, gone] = before.profiles
    await wrapper.get(`[data-profile="${gone!.id}"]`).trigger('contextmenu', { clientX: 40, clientY: 40 })
    await flushPromises()
    expect(document.querySelector('[data-testid="context-menu"]')).not.toBeNull()

    // Another profile's change leaves the menu alone.
    store.snapshot.value = { ...before, profiles: before.profiles.map((item) => ({ ...item })) }
    await flushPromises()
    expect(document.querySelector('[data-testid="context-menu"]')).not.toBeNull()

    store.snapshot.value = { ...before, profiles: before.profiles.filter((item) => item.id !== gone!.id) }
    await flushPromises()
    expect(document.querySelector('[data-testid="context-menu"]')).toBeNull()
    expect(wrapper.find('.page-header').exists()).toBe(true)
    expect(wrapper.find(`[data-profile="${kept!.id}"]`).exists()).toBe(true)
    expect(wrapper.find(`[data-profile="${gone!.id}"]`).exists()).toBe(false)

    // Coming back later does not reopen it.
    store.snapshot.value = { ...before }
    await flushPromises()
    expect(wrapper.find(`[data-profile="${gone!.id}"]`).exists()).toBe(true)
    expect(document.querySelector('[data-testid="context-menu"]')).toBeNull()
  })

  it('says the same facts in English', async () => {
    try {
      const { wrapper } = await mountProfiles()
      applyLocale('en')
      await flushPromises()
      await openMenu('p1')
      expect(menuInfo('nodes')).toBe('Nodes: 19')
      expect(menuInfo('interval')).toBe('Auto update: Every 12 hours')
      expect(document.querySelector('[data-testid="menu-info"]')!.textContent).not.toMatch(/[\u4e00-\u9fff]/)
      await openMenu('p1')
      await wrapper.get('[data-testid="profiles-more-trigger"]').trigger('click')
      await flushPromises()
      expect(document.querySelector('[role="menu"]')!.textContent).not.toMatch(/[\u4e00-\u9fff]/)
    } finally {
      applyLocale('zh-CN')
    }
  })

  it('puts the active profile first in a group of its own and enables another one with a click (R5)', async () => {
    const { wrapper, store } = await mountProfiles()
    const base = store.snapshot.value
    store.snapshot.value = { ...base, profiles: [base.profiles[1]!, base.profiles[2]!, base.profiles[0]!] }
    await flushPromises()
    const groups = () => wrapper.findAll('.grouped-list').map((group) => group.findAll('[data-profile]').map((el) => el.attributes('data-profile')))
    expect(groups()).toEqual([['p1'], ['p2', 'p3']])
    expect(wrapper.get('[data-testid="profiles-current"] .profile-active-tag').text()).toBe('使用中')
    expect(wrapper.get('[data-testid="profiles-others"] h2').text()).toBe('其他配置')
    expect(wrapper.find('[data-profile="p1"] .list-row-hit').exists()).toBe(false)

    const enable = vi.spyOn(store, 'enable').mockResolvedValue(undefined as never)
    await wrapper.get('[data-profile="p2"] button.list-row-hit').trigger('click')
    expect(enable).toHaveBeenCalledExactlyOnceWith('p2')
    // Its other controls do not enable it.
    await openMenu('p2')
    expect(enable).toHaveBeenCalledTimes(1)
    await openMenu('p2')
    await wrapper.get('[data-profile="p1"]').trigger('click')
    expect(enable).toHaveBeenCalledTimes(1)

    expect(store.customNodesVisible.value).toBe(true)
    expect(wrapper.find('[data-testid="profiles-tab-custom"]').exists()).toBe(false)
  })

  it('names the card menu entries so own override and linked library are distinguishable, matching page-level names', async () => {
    const { profile } = await mountProfiles()
    await openMenu(profile.id)
    expect(menuItem('override')?.textContent).toContain('编辑本配置覆写')
    expect(menuItem('override-library')?.textContent).toContain('关联覆写库')
    expect(menuItem('visual-rules')?.textContent?.trim()).toContain('分流规则')
    expect(menuItem('visual-rules')?.textContent).not.toContain('可视化')
    expect(menuItem('snapshots')?.textContent).toContain('快照')
    expect(menuItem('snapshots')?.textContent).not.toContain('配置快照')

    menuItem('override-library')!.click()
    await vi.dynamicImportSettled()
    await settle(200)
    expect(document.querySelector('[data-testid="override-library-modal"]')).not.toBeNull()
  })

  it('compact header keeps tabs, ··· and 添加 on one row, with update-all and snapshots in ···', async () => {
    vi.useFakeTimers()
    document.documentElement.classList.add('compact')
    const backend = createDemoBackend()
    const store = createStore(backend)
    const wrapper = mount(ProfilesView, { props: { compact: true }, attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    store.start()
    await settle(200)
    const add = wrapper.get('[data-testid="add-profile"]')
    expect(add.classes()).toContain('primary')
    expect(add.text()).toBe('')
    expect(add.attributes('aria-label')).toBe('添加')
    expect(wrapper.findAll('.page-header-actions button').map((item) => item.attributes('data-testid'))).toEqual(['profiles-more-trigger', 'add-profile'])
    expect(wrapper.find('[data-testid="profiles-tab-subscriptions"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="profiles-tab-overrides"]').exists()).toBe(true)
    // One button per card (excluding optional override count link when bound): everything else is in its menu.
    expect(wrapper.findAll('[data-profile="p1"] button')).toHaveLength(1)
    await wrapper.get('[data-testid="profiles-more-trigger"]').trigger('click')
    await flushPromises()
    const refreshAll = vi.spyOn(store, 'refreshAll').mockResolvedValue(undefined as never)
    document.querySelector<HTMLElement>('[data-testid="update-all-profiles"]')!.click()
    await flushPromises()
    expect(refreshAll).toHaveBeenCalledTimes(1)
    await wrapper.get('[data-testid="profiles-more-trigger"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="open-override-library"]')).toBeNull()
    expect(document.querySelector('[data-testid="open-visual-rules"]')).toBeNull()
    expect(document.querySelector('[data-testid="open-snapshots"]')).not.toBeNull()
  })

  it.each([false, true])('a non-current local profile keeps the switch in its menu, with a plain-text hover cue on desktop only (compact=%s)', async (compact) => {
    vi.useFakeTimers()
    if (compact) document.documentElement.classList.add('compact')
    const backend = createDemoBackend()
    const store = createStore(backend)
    const wrapper = mount(ProfilesView, { props: { compact }, attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    store.start()
    await settle(200)
    const local = store.snapshot.value.profiles.find((item) => item.kind === 'local' && !item.current)!
    expect(local).toBeTruthy()
    const row = wrapper.get(`[data-profile="${local.id}"]`)
    expect(row.get('.list-row-title').text()).toBe(local.name)
    expect(row.findAll('.tag')).toHaveLength(0)
    const hint = row.find('[data-testid="profile-switch-hint"]')
    expect(hint.exists()).toBe(!compact)
    if (!compact) expect(hint.text()).toBe('启用')
    await openMenu(local.id)
    expect(menuItem('enable')).not.toBeNull()
    await openMenu(local.id)
    const current = store.snapshot.value.profiles.find((item) => item.current)!
    const currentName = wrapper.get(`[data-profile="${current.id}"] .profile-name`)
    expect(currentName.find('.profile-active-tag').text()).toBe('使用中')
    expect(currentName.find('[data-testid="profile-switch-hint"]').exists()).toBe(false)
  })

  it('groups the edit dialog into 基本信息 / 更新 / 高级 with one error style', async () => {
    const { profile } = await mountProfiles()
    await openMenu(profile.id)
    menuItem('edit')!.click()
    await flushPromises()

    const basic = document.querySelector('[data-testid="profile-edit-basic"]')!
    const update = document.querySelector('[data-testid="profile-edit-update"]')!
    const advanced = document.querySelector<HTMLDetailsElement>('[data-testid="profile-advanced"]')!
    expect(basic.querySelector('[data-testid="profile-edit-name"]')).not.toBeNull()
    expect(basic.querySelector('[data-testid="profile-edit-url"]')).not.toBeNull()
    expect(update.querySelector('[data-testid="profile-interval-field"]')).not.toBeNull()
    expect(update.querySelector('[data-testid="profile-auto-test"]')).not.toBeNull()
    expect(advanced.querySelector('[data-testid="age-field"]')).not.toBeNull()
    expect(advanced.querySelector('[data-testid="profile-user-agent"]')).not.toBeNull()
    // Every field uses the same anatomy: caption label, control, caption help.
    expect(document.querySelectorAll('#profile-edit-form .pf-field .pf-label').length).toBe(4)

    const name = document.querySelector<HTMLInputElement>('[data-testid="profile-edit-name"]')!
    name.value = ''
    name.dispatchEvent(new Event('input', { bubbles: true }))
    const url = document.querySelector<HTMLInputElement>('[data-testid="profile-edit-url"]')!
    url.value = 'ftp://bad'
    url.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="save-profile-edit"]')!.click()
    await settle(100)
    const nameError = document.querySelector('[data-testid="field-error-name"]')!
    const urlError = document.querySelector('[data-testid="field-error-url"]')!
    for (const error of [nameError, urlError]) {
      expect(error.classList.contains('pf-error')).toBe(true)
      expect(error.getAttribute('role')).toBe('alert')
    }
    expect(name.getAttribute('aria-invalid')).toBe('true')

  })

  it.each(['HTTP://nas:8080/sub?sig=A%2FB+Cd', 'http://[fd7a:115c:a1e0::42]/sub'])(
    'saves a self-hosted subscription without rewriting the link %s', async (source) => {
      const { store, profile } = await mountProfiles()
      await openMenu(profile.id)
      menuItem('edit')!.click()
      await flushPromises()
      const input = document.querySelector<HTMLInputElement>('[data-testid="profile-edit-url"]')!
      input.value = source
      input.dispatchEvent(new Event('input', { bubbles: true }))
      await flushPromises()
      document.querySelector<HTMLButtonElement>('[data-testid="save-profile-edit"]')!.click()
      await settle()
      expect(document.querySelector('[data-testid="field-error-url"]')).toBeNull()
      expect(store.snapshot.value.profiles.find(item => item.id === profile.id)?.source).toBe(source)
    },
  )

  it('shows only the basic group when editing a local file', async () => {
    const { store } = await mountProfiles()
    const local = store.snapshot.value.profiles.find((item) => item.kind === 'local')!
    await openMenu(local.id)
    menuItem('edit')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="profile-edit-basic"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="profile-edit-url"]')).toBeNull()
    expect(document.querySelector('[data-testid="profile-edit-update"]')).toBeNull()
    expect(document.querySelector('[data-testid="profile-advanced"]')).toBeNull()
  })

  it('uses medium detent for the edit form, tall detent for YAML/override editors, and a quota section on subscription cards', async () => {
    const { wrapper, profile } = await mountProfiles()
    const card = wrapper.get(`[data-profile="${profile.id}"]`)
    expect(card.find('.usage .usage-bar').exists()).toBe(true)
    expect(card.find('.usage .usage-text').exists()).toBe(true)

    await openMenu(profile.id)
    menuItem('edit')!.click()
    await flushPromises()
    expect(document.querySelector('[role="dialog"]')?.getAttribute('data-detent')).toBe('medium')
    document.querySelector<HTMLButtonElement>('[role="dialog"] .modal-head .icon-btn')!.click()
    await flushPromises()

    await openMenu(profile.id)
    menuItem('override')!.click()
    await settle(100)
    expect(document.querySelector('[role="dialog"]')?.getAttribute('data-detent')).toBe('tall')
  })

  it('gives phones full-size row actions and marks the active profile without gradient or shadow (R1)', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/views/ProfilesView.vue'), 'utf8')
    const sharedCss = readFileSync(resolve(process.cwd(), 'src/styles/views/profiles.css'), 'utf8')
    for (const text of [source, sharedCss]) expect(text).not.toContain('var(--hero-glow)')
    expect(sharedCss).not.toMatch(/\n\.profile[^{}]*\{[^}]*box-shadow/)
    expect(sharedCss).toMatch(/\.compact \.profile :is\(\.profile-actions, \.list-row-actions\) \.icon-btn\s*\{[^}]*width:\s*var\(--touch-min\);[^}]*height:\s*var\(--touch-min\);/)
  })
})

describe('ProfilesView R3/R8 competitive parity: clipboard banner, menu actions, full pipeline preview, composite profiles and manual snapshots', () => {
  it.each(['prompt', 'denied', 'unsupported'] as const)('skips clipboard reads on entry when clipboard permission is %s', async (state) => {
    const query = vi.spyOn(navigator.permissions, 'query')
    if (state === 'unsupported') query.mockRejectedValue(new TypeError('Unknown permission'))
    else query.mockResolvedValue({ state } as PermissionStatus)
    const readText = vi.spyOn(navigator.clipboard, 'readText').mockResolvedValue('https://example.org/feed')

    const { wrapper } = await mountProfiles()
    expect(readText).not.toHaveBeenCalled()
    expect(wrapper.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(false)
  })

  it('detects a clipboard node link once with prior permission, redacts the preview and ignores read errors', async () => {
    vi.useFakeTimers()
    vi.spyOn(navigator.permissions, 'query').mockResolvedValue({ state: 'granted' } as PermissionStatus)
    const readText = vi.spyOn(navigator.clipboard, 'readText').mockResolvedValue('vless://secret-uuid-42@edge.example.com:443?security=tls#HK-01')

    const backend = createDemoBackend()
    const store = createStore(backend)
    const wrapper = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    store.start()
    await settle(200)

    expect(readText).toHaveBeenCalledTimes(1)
    const banner = wrapper.find('[data-testid="profiles-clipboard-banner"]')
    expect(banner.exists()).toBe(true)
    const preview = wrapper.get('[data-testid="profiles-clipboard-preview"]').text()
    expect(preview).toContain('edge.example.com')
    expect(preview).not.toContain('secret-uuid-42')

    // Zero polling
    await settle(30_000)
    expect(readText).toHaveBeenCalledTimes(1)

    // One-click import opens CustomNodeImportModal and clears banner
    await wrapper.get('[data-testid="profiles-clipboard-import"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(false)
    expect(document.querySelector('[role="dialog"]')).not.toBeNull()

    // Remounting with same store & same clipboard content does not re-show dismissed banner
    wrapper.unmount()
    const wrapper2 = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => wrapper2.unmount())
    await flushPromises()
    expect(wrapper2.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(false)

    // Permission denied silently skips
    readText.mockRejectedValue(new DOMException('Denied', 'NotAllowedError'))
    const wrapper3 = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => wrapper3.unmount())
    await flushPromises()
    expect(wrapper3.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(false)
  })

  it('duplicates a profile without switching active state, exports YAML, and shares remote subscription QR with risk confirmation and masking', async () => {
    const { store, backend, profile } = await mountProfiles()
    const activeBefore = store.snapshot.value.active_id
    const countBefore = store.snapshot.value.profiles.length
    const dupSpy = vi.spyOn(backend, 'duplicateProfile')
    const exportSpy = vi.spyOn(backend, 'exportProfileYaml')

    // Duplicate profile (inside folded Export & share submenu)
    await openMenu(profile.id)
    expect(menuItem('duplicate')).toBeNull()
    expect(menuItem('export-yaml')).toBeNull()
    expect(menuItem('share-qr')).toBeNull()
    expect(menuItem('export-share')).not.toBeNull()
    menuItem('export-share')!.click()
    await flushPromises()
    expect(menuItem('duplicate')).not.toBeNull()
    expect(menuItem('export-yaml')).not.toBeNull()
    expect(menuItem('share-qr')).not.toBeNull()
    menuItem('duplicate')!.click()
    await settle(300)
    expect(dupSpy).toHaveBeenCalledWith(profile.id)
    expect(store.snapshot.value.profiles.length).toBe(countBefore + 1)
    expect(store.snapshot.value.active_id).toBe(activeBefore)

    // Export YAML
    await openMenu(profile.id)
    menuItem('export-share')!.click()
    await flushPromises()
    menuItem('export-yaml')!.click()
    await settle(300)
    expect(exportSpy).toHaveBeenCalledWith(profile.id)

    // Local profile does NOT offer subscription QR share
    const local = store.snapshot.value.profiles.find((p) => p.kind === 'local')!
    await openMenu(local.id)
    menuItem('export-share')!.click()
    await flushPromises()
    expect(menuItem('share-qr')).toBeNull()
    expect(menuItem('duplicate')).not.toBeNull()
    expect(menuItem('export-yaml')).not.toBeNull()
    // Close local menu
    document.querySelector<HTMLElement>(`[data-menu-trigger="${local.id}"]`)!.click()
    await flushPromises()

    // Remote subscription QR share requires explicit risk confirmation & masks token by default
    await openMenu(profile.id)
    menuItem('export-share')!.click()
    await flushPromises()
    menuItem('share-qr')!.click()
    await flushPromises()

    expect(document.querySelector('[data-testid="sub-qr-warning"]')).not.toBeNull()
    const maskedUrl = document.querySelector('[data-testid="sub-qr-url"]')!.textContent ?? ''
    expect(maskedUrl).not.toContain('token=demo')
    expect(document.querySelector('[data-testid="sub-share-qr-svg"]')).toBeNull()

    // Toggle secret visibility
    document.querySelector<HTMLButtonElement>('[data-testid="sub-qr-toggle-secret"]')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="sub-qr-url"]')!.textContent).toContain('token=demo')

    // Confirm showing QR renders the SVG
    document.querySelector<HTMLButtonElement>('[data-testid="confirm-show-sub-qr"]')!.click()
    await vi.dynamicImportSettled()
    await settle(200)
    expect(document.querySelector('[data-testid="sub-share-qr-svg"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="sub-qr-url"]')!.textContent).toBe(maskedUrl)
    expect(document.querySelector('[data-testid="sub-qr-toggle-secret"]')!.getAttribute('aria-pressed')).toBe('false')
    expect(document.querySelector('[data-testid="sub-qr-warning"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="confirm-show-sub-qr"]')).toBeNull()
  })

  it('consumes store.profilesActionRequest to open modals and composite editor directly', async () => {
    const { store } = await mountProfiles()

    store.openProfilesAction('snapshots')
    await vi.dynamicImportSettled()
    await settle(200)
    expect(store.profilesActionRequest.value).toBeNull()
    expect(document.querySelector('[data-testid="snapshots-modal"]')).not.toBeNull()
    document.querySelector<HTMLButtonElement>('[role="dialog"] .modal-head .icon-btn')!.click()
    await flushPromises()

    store.openProfilesAction('composite')
    await flushPromises()
    expect(store.profilesActionRequest.value).toBeNull()
    expect(document.querySelector('[data-testid="composite-modal-form"]')).not.toBeNull()
  })

  it.each([
    ['override-library', '[data-testid="override-library-workspace"]'],
    ['snapshots', '[data-testid="snapshots-modal"]'],
    ['custom-nodes', '[role="dialog"]'],
    ['composite', '[data-testid="composite-modal-form"]'],
  ] as const)('opens %s when the request is already waiting before the page mounts (palette from another page)', async (action, selector) => {
    vi.useFakeTimers()
    const store = createStore(createDemoBackend())
    store.start()
    await settle(200)
    store.openProfilesAction(action)
    const wrapper = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await vi.dynamicImportSettled()
    await settle(200)
    expect(store.profilesActionRequest.value).toBeNull()
    expect(document.querySelector(selector)).not.toBeNull()
  })

  it('routes legacy visual-rules profilesActionRequest directly to Rules page custom tab (R4)', async () => {
    vi.useFakeTimers()
    const store = createStore(createDemoBackend())
    store.start()
    await settle(200)
    store.openProfilesAction('visual-rules', 'p2')
    const wrapper = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()
    expect(store.profilesActionRequest.value).toBeNull()
    expect(store.page.value).toBe('rules')
    expect(store.rulesActionRequest.value?.tab).toBe('custom')
    expect(store.rulesActionRequest.value?.profileId).toBe('p2')
  })

  it('runs full override pipeline preview inside the inline override editor with stage switching and truncation notice', async () => {
    const { backend, profile } = await mountProfiles()
    const pipelineSpy = vi.spyOn(backend, 'previewFullOverridePipeline')

    await openMenu(profile.id)
    menuItem('override')!.click()
    await settle(150)

    const btn = document.querySelector<HTMLButtonElement>('[data-testid="override-full-pipeline-preview"]')!
    expect(btn).not.toBeNull()
    btn.click()
    await settle(300)

    expect(pipelineSpy).toHaveBeenCalledWith(profile.id, '')
    expect(document.querySelector('[data-testid="full-pipeline-preview-panel"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="pipeline-stage-raw"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="pipeline-stage-global_overrides"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="pipeline-stage-visual_rules"]')).not.toBeNull()

    // Switch stage tab
    document.querySelector<HTMLButtonElement>('[data-testid="pipeline-stage-raw"]')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="pipeline-stage-yaml"]')!.textContent).toContain('mixed-port')

    // Verify truncation banner displays when backend reports truncated stage
    pipelineSpy.mockResolvedValueOnce({
      profile_id: profile.id,
      profile_name: profile.name,
      stages: [
        {
          stage: 'raw',
          label: '原始订阅',
          steps: [],
          counts: { proxies: 100, proxy_groups: 5, rules: 20000, lines: 25000 },
          changed_keys: [],
          added_lines: 0,
          removed_lines: 0,
          yaml_preview: 'mixed-port: 7890\n# truncated',
          truncated: true,
          total_lines: 25000,
          error: null,
        },
      ],
      final_yaml: 'mixed-port: 7890\n# truncated',
      final_truncated: true,
      final_total_lines: 25000,
      logs: [],
      visual_rule_warnings: [],
      error_stage: null,
      error: null,
    })
    btn.click()
    await settle(200)
    const truncBanner = document.querySelector('[data-testid="pipeline-truncated-banner"]')
    expect(truncBanner).not.toBeNull()
    expect(truncBanner!.textContent).toContain('25000')
  })

  it('supports editing composite profile sources, resynthesizing, and showing missing member warnings', async () => {
    const { wrapper, store, backend } = await mountProfiles()
    const createTask = store.saveCompositeProfile({
      name: '主力组合',
      config: {
        member_ids: ['p1', 'p2'],
        include_custom_nodes: false,
        include_keywords: [],
        exclude_keywords: [],
        dedup: 'prefix_source',
        auto_resync: true,
      },
    })
    await settle(200)
    await createTask

    const composite = store.snapshot.value.profiles.find((p) => p.kind === 'composite')!
    expect(composite).toBeDefined()
    const card = () => wrapper.get(`[data-profile="${composite.id}"]`)
    await openMenu(composite.id)
    expect(menuInfo('source')).toBe('来源：组合配置')
    expect(menuItem('resync-composite')).not.toBeNull()
    await openMenu(composite.id)

    // Resync button on card, and the same action in its menu
    const resyncSpy = vi.spyOn(backend, 'resyncCompositeProfile')
    await card().get(`[data-testid="resync-composite-${composite.id}"]`).trigger('click')
    await settle(200)
    expect(resyncSpy).toHaveBeenCalledWith(composite.id)

    // Removing a member surfaces missing-members warning without destroying composite
    const removeTask = store.remove('p2')
    await settle(200)
    await removeTask
    expect(card().find('[data-testid="composite-missing-members"]').exists()).toBe(true)
    expect(card().get('[data-testid="composite-missing-members"]').text()).toContain('p2')

    // Edit composite sources cleans up missing member & updates keywords
    await card().get(`[data-testid="edit-composite-missing-${composite.id}"]`).trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="composite-modal-missing"]')).not.toBeNull()

    const incInput = document.querySelector<HTMLInputElement>('[data-testid="composite-modal-include"]')!
    incInput.value = '香港'
    incInput.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()

    document.querySelector<HTMLButtonElement>('[data-testid="composite-modal-save"]')!.click()
    await settle(300)
    const updated = store.snapshot.value.profiles.find((p) => p.id === composite.id)!
    expect(updated.composite?.member_ids).toEqual(['p1'])
    expect(updated.composite?.include_keywords).toEqual(['香港'])
    expect(updated.composite?.missing_members ?? []).toEqual([])
  })

  it('creates a manual snapshot checkpoint with custom note in SnapshotsModal and supports diff & rollback', async () => {
    const { wrapper, store, backend, profile } = await mountProfiles()
    const originalContent = await backend.content(profile.id)
    const createSpy = vi.spyOn(backend, 'createManualSnapshot')

    await wrapper.get('[data-testid="profiles-more-trigger"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-testid="open-snapshots"]').trigger('click')
    await vi.dynamicImportSettled()
    await settle(200)

    // Open checkpoint composer & submit custom note
    document.querySelector<HTMLButtonElement>('[data-testid="snapshots-create-checkpoint-toggle"]')!.click()
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="snapshot-checkpoint-add-note"]')!.click()
    await flushPromises()
    const noteInput = document.querySelector<HTMLInputElement>('[data-testid="snapshot-checkpoint-note"]')!
    noteInput.value = '修改分流规则前'
    noteInput.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()

    document.querySelector<HTMLButtonElement>('[data-testid="snapshot-checkpoint-submit"]')!.click()
    await settle(250)

    expect(createSpy).toHaveBeenCalledWith('profile', profile.id, '修改分流规则前')
    const snapEl = document.querySelector<HTMLElement>('[data-snapshot-id]')!
    expect(snapEl).not.toBeNull()
    expect(snapEl.textContent).toContain('手动检查点')
    expect(snapEl.textContent).toContain('修改分流规则前')

    const snapId = snapEl.dataset.snapshotId!

    // Modify profile content, then inspect diff and rollback to manual checkpoint
    const saveTask = store.saveContent(profile.id, `${originalContent}\n# edited-after-checkpoint\n`)
    await settle(250)
    await saveTask

    document.querySelector<HTMLButtonElement>(`[data-testid="snapshot-diff-${snapId}"]`)!.click()
    await settle(150)
    expect(document.querySelector('[data-testid="snapshot-diff-view"]')!.textContent).toContain('# edited-after-checkpoint')

    document.querySelector<HTMLButtonElement>(`[data-testid="snapshot-more-${snapId}"]`)!.click()
    await flushPromises()
    document.querySelector<HTMLButtonElement>(`[data-testid="snapshot-rollback-${snapId}"]`)!.click()
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="confirm-rollback-snapshot"]')!.click()
    await settle(300)

    expect(await backend.content(profile.id)).toBe(originalContent)
  })
})

describe('ProfilesView R9: grouped card menu, ContextMenu parity, pointer modality, and mobile sheet', () => {
  it('groups card actions with folded export/share submenu, inline reorder row, and zero removed actions across Menu and ContextMenu', async () => {
    const { wrapper, profile } = await mountProfiles()

    // Pointer click opens Menu in pointer nav mode with 3 clear group headings
    const trigger = document.querySelector<HTMLElement>(`[data-menu-trigger="${profile.id}"]`)!
    trigger.dispatchEvent(new MouseEvent('mousedown', { bubbles: true }))
    trigger.click()
    await flushPromises()

    const menu = document.querySelector<HTMLElement>('[role="menu"]')!
    expect(menu.getAttribute('data-nav-mode')).toBe('pointer')
    expect(Array.from(menu.querySelectorAll('.menu-group-label')).map((el) => el.textContent?.trim())).toEqual([
      '编辑与配置',
      '规则与快照',
      '管理与分享',
    ])

    // Top layer keeps core actions, inline reorder row, and folded export-share trigger
    expect(menuItem('edit')).not.toBeNull()
    expect(menuItem('content')).not.toBeNull()
    expect(menuItem('override')).not.toBeNull()
    expect(menuItem('override-library')).not.toBeNull()
    expect(menuItem('visual-rules')).not.toBeNull()
    expect(menuItem('snapshots')).not.toBeNull()
    expect(menuItem('effective')).not.toBeNull()
    expect(menuItem('copy')).not.toBeNull()
    expect(menuItem('export-share')).not.toBeNull()
    expect(menu.querySelector('[data-menu-group="reorder"]')).toBeNull()
    expect(menuItem('remove')).not.toBeNull()
    expect(menuItem('export-yaml')).toBeNull()
    expect(menuItem('duplicate')).toBeNull()
    expect(menuItem('share-qr')).toBeNull()

    // Keyboard ArrowDown switches into keyboard mode and Escape closes cleanly
    menu.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }))
    await flushPromises()
    expect(menu.getAttribute('data-nav-mode')).toBe('keyboard')
    menu.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await flushPromises()

    // Right-click ContextMenu shares the exact same grouped & folded structure in pointer mode
    const card = wrapper.get(`[data-profile="${profile.id}"]`)
    await card.trigger('contextmenu', { clientX: 120, clientY: 160 })
    await flushPromises()

    const ctx = document.querySelector<HTMLElement>('[data-testid="context-menu"]')!
    expect(ctx).not.toBeNull()
    expect(ctx.getAttribute('data-nav-mode')).toBe('pointer')
    expect(Array.from(ctx.querySelectorAll('.menu-group-label')).map((el) => el.textContent?.trim())).toEqual([
      '编辑与配置',
      '规则与快照',
      '管理与分享',
    ])
    ctx.querySelector<HTMLButtonElement>('[data-menu-item="export-share"]')!.click()
    await flushPromises()
    expect(ctx.querySelector('[data-menu-item="export-yaml"]')).not.toBeNull()
    expect(ctx.querySelector('[data-menu-item="duplicate"]')).not.toBeNull()
    expect(ctx.querySelector('[data-menu-item="share-qr"]')).not.toBeNull()

    // The active profile is always first; the others can be moved.
    await openMenu('p2')
    expect(document.querySelector('[role="menu"] [data-menu-group="reorder"]')).not.toBeNull()
    expect(menuItem('move-up')!.getAttribute('aria-disabled') ?? String((menuItem('move-up') as HTMLButtonElement).disabled)).toBe('true')
    expect(menuItem('move-down')).not.toBeNull()
  })

  it('adapts grouped profile actions and expandable export/share submenu to mobile bottom sheet', async () => {
    document.documentElement.classList.add('compact')
    const { profile } = await mountProfiles()

    await openMenu(profile.id)
    const sheet = document.querySelector<HTMLElement>('[role="menu"].sheet')!
    expect(sheet).not.toBeNull()
    expect(Array.from(sheet.querySelectorAll('.menu-group-label')).map((el) => el.textContent?.trim())).toEqual([
      '编辑与配置',
      '规则与快照',
      '管理与分享',
    ])
    expect(sheet.querySelector('[data-menu-item="export-yaml"]')).toBeNull()

    sheet.querySelector<HTMLButtonElement>('[data-menu-item="export-share"]')!.click()
    await flushPromises()
    expect(sheet.querySelector('[data-menu-item="export-yaml"]')).not.toBeNull()
    expect(sheet.querySelector('[data-menu-item="duplicate"]')).not.toBeNull()
    expect(sheet.querySelector('[data-menu-item="share-qr"]')).not.toBeNull()
  })
})

describe('empty profiles page (R1)', () => {
  it('offers one add action in the empty state, without repeating it in the header', async () => {
    vi.useFakeTimers()
    const store = createStore(createDemoBackend({ profiles: false }))
    const wrapper = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    store.start()
    await settle(200)
    expect(store.snapshot.value.profiles).toHaveLength(0)

    expect(wrapper.find('.page-header [data-testid="add-profile"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-testid="add-profile"]')).toHaveLength(1)
    const primaries = wrapper.findAll('.btn.primary')
    expect(primaries).toHaveLength(1)
    expect(primaries[0]!.text()).toContain('添加配置')

    await wrapper.get('[data-testid="add-profile"]').trigger('click')
    expect(store.adding.value).toBe(true)
  })

  it('keeps the header add as the solid primary once profiles exist', async () => {
    const { wrapper } = await mountProfiles()
    expect(wrapper.get('[data-testid="add-profile"]').classes()).toContain('primary')
  })
})

describe('ProfilesView R4 & R8 upgrades: type filter, single-banner priority, WKWebView clipboard focus refresh, auto-enable custom nodes & flat modal groups', () => {
  it('offers the type filter only past six profiles or when one needs attention, and resets it when it goes', async () => {
    const { wrapper, store } = await mountProfiles()
    const trigger = () => wrapper.find('[data-testid="profile-type-filter"]')
    const ids = () => wrapper.findAll('[data-profile]').map((el) => el.attributes('data-profile'))
    const choose = async (id: string) => {
      await trigger().trigger('click')
      await flushPromises()
      document.querySelector<HTMLElement>(`[data-testid="profile-filter-${id}"]`)!.click()
      await flushPromises()
    }
    expect(ids()).toHaveLength(3)
    expect(trigger().exists()).toBe(false)

    const before = store.snapshot.value
    const extra = Array.from({ length: 4 }, (_, index) => ({ ...before.profiles[1]!, id: `x${index}`, name: `X${index}` }))
    store.snapshot.value = { ...before, profiles: [...before.profiles, ...extra.slice(1)] }
    await flushPromises()
    expect(trigger().exists()).toBe(false)
    store.snapshot.value = { ...before, profiles: [...before.profiles, ...extra] }
    await flushPromises()
    expect(trigger().text()).toBe('筛选')

    await choose('local')
    expect(ids()).toHaveLength(1)
    expect(wrapper.get('.page-header-count').text()).toBe('1 / 7')
    // The button names the active filter and takes the focus back.
    expect(trigger().text()).toBe('本地')
    expect(document.activeElement).toBe(trigger().element)
    await choose('subscription')
    expect(ids()).toHaveLength(6)
    await choose('all')
    expect(ids()).toHaveLength(7)

    // One failure is reason enough on a short list; once it is gone nothing stays hidden.
    store.snapshot.value = {
      ...before,
      profiles: before.profiles.map((p) => (p.id === 'p2' ? { ...p, failure: 'HTTP 502' } : p)),
    }
    await flushPromises()
    await choose('failed')
    expect(ids()).toEqual(['p2'])
    store.snapshot.value = before
    await flushPromises()
    expect(trigger().exists()).toBe(false)
    expect(ids()).toHaveLength(3)
  })

  it('shows only one top notification banner at a time by priority and reveals lower priority on dismiss', async () => {
    vi.useFakeTimers()
    vi.spyOn(navigator.permissions, 'query').mockResolvedValue({ state: 'granted' } as PermissionStatus)
    vi.spyOn(navigator.clipboard, 'readText').mockResolvedValue('https://priority.example.com/sub.yaml')

    const backend = createDemoBackend()
    const store = createStore(backend)
    const wrapper = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    store.start()
    await settle(200)

    // Clipboard banner alone is visible first
    expect(wrapper.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(true)

    // Higher-priority visual rule warning replaces it so banners never stack
    store.snapshot.value = {
      ...store.snapshot.value,
      visual_rule_warnings: [{ rule_id: 'vr-1', policy: 'Missing', reason: '目标策略不存在' }],
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="profiles-visual-rule-warnings"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(false)

    // Dismissing the warning reveals the queued clipboard banner
    await wrapper.get('[data-testid="profiles-vr-warning-dismiss"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="profiles-visual-rule-warnings"]').exists()).toBe(false)
    expect(wrapper.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(true)
  })

  it('re-checks WKWebView native clipboard on window focus and auto-enables custom nodes when importing node links', async () => {
    const win = window as unknown as Record<string, unknown>
    win.__TAURI_INTERNALS__ = {}
    cleanups.push(() => {
      delete win.__TAURI_INTERNALS__
    })
    vi.spyOn(navigator, 'permissions', 'get').mockReturnValue(undefined as unknown as Permissions)

    vi.useFakeTimers()
    const backend = createDemoBackend()
    const nativeRead = vi.spyOn(backend, 'readSystemClipboard').mockResolvedValue('')
    const store = createStore(backend)
    const wrapper = mount(ProfilesView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    store.start()
    await settle(200)

    const disableTask = store.setCustomNodesFeatureEnabled(false)
    await settle(300)
    await disableTask
    expect(store.customNodesVisible.value).toBe(false)
    expect(wrapper.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(false)

    // User copies a vless:// link outside the app and focuses back to Billow
    nativeRead.mockResolvedValue('vless://uuid-focus-test@focus.example.com:443?security=tls#FocusNode')
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(wrapper.find('[data-testid="profiles-clipboard-banner"]').exists()).toBe(true)

    await wrapper.get('[data-testid="profiles-clipboard-import"]').trigger('click')
    await settle(200)
    expect(store.customNodesFeatureEnabled.value).toBe(true)
    expect(document.querySelector('[role="dialog"]')).not.toBeNull()
  })

  it('keeps modal form sections flat without nested .pf-card bordered boxes (R1, R4)', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/views/ProfilesView.vue'), 'utf8')
    expect(source).toMatch(/\.pf-card\s*\{[^}]*border:\s*0;[^}]*background:\s*transparent;/)
    expect(source).not.toMatch(/\.profiles-clipboard-banner\s*\{[^}]*box-shadow:/)
  })

  it('hides the search bar for <= 4 healthy profiles, expands on `/` key, and shows automatically for 5+ profiles (R6)', async () => {
    const { wrapper, store } = await mountProfiles()
    expect(store.snapshot.value.profiles).toHaveLength(3)
    expect(wrapper.find('[data-testid="profile-search"]').exists()).toBe(false)

    // Pressing `/` expands and focuses the search bar
    window.dispatchEvent(new KeyboardEvent('keydown', { key: '/', bubbles: true, cancelable: true }))
    await flushPromises()
    const input = wrapper.find<HTMLInputElement>('[data-testid="profile-search"]')
    expect(input.exists()).toBe(true)
    expect(document.activeElement).toBe(input.element)

    // Blurring an empty search bar collapses it again
    input.element.blur()
    await flushPromises()
    expect(wrapper.find('[data-testid="profile-search"]').exists()).toBe(false)

    // Adding profiles past 4 shows search bar automatically
    const base = store.snapshot.value
    store.snapshot.value = {
      ...base,
      profiles: [
        ...base.profiles,
        { ...base.profiles[1]!, id: 'p4', name: 'Sub Four' },
        { ...base.profiles[1]!, id: 'p5', name: 'Sub Five' },
      ],
    }
    await flushPromises()
    expect(wrapper.find('[data-testid="profile-search"]').exists()).toBe(true)
  })

  it('renders fallback pseudo-node quota on the active profile card when HTTP header quota is absent (R6)', async () => {
    const { wrapper, store } = await mountProfiles()
    const base = store.snapshot.value
    const active = base.profiles.find((p) => p.current)!
    store.snapshot.value = {
      ...base,
      profiles: base.profiles.map((p) =>
        p.id === active.id ? { ...p, used: null, total: null, expire: null } : p,
      ),
      node_catalog: [
        {
          name: '节点选择',
          kind: 'manual',
          group_type: 'select',
          now: 'HK 01',
          fixed: null,
          pinnable: true,
          sort: 'default',
          icon: null,
          hidden: false,
          nodes: [
            { name: '【VIP】170 GB | 200 GB', node_type: 'ss', delay_ms: null, failed: false, selected: false, tags: [] },
            { name: '套餐到期：2030-06-15', node_type: 'ss', delay_ms: null, failed: false, selected: false, tags: [] },
            { name: 'HK 01', node_type: 'ss', delay_ms: 42, failed: false, selected: true, tags: [] },
          ],
        },
      ],
    }
    await flushPromises()

    const card = wrapper.get(`[data-profile="${active.id}"]`)
    const infoQuota = card.find('[data-testid="profile-info-quota"]')
    expect(infoQuota.exists()).toBe(true)
    expect(infoQuota.get('[role="progressbar"]').attributes('aria-valuenow')).toBe('85')
    expect(infoQuota.text()).toContain('170 GB')
    expect(infoQuota.text()).toContain('200 GB')
    expect(infoQuota.get('[data-testid="profile-quota-low"]').text()).toBe('流量不足 · 已用 85%')
  })

  it('embeds OverrideLibraryModal in the 覆写 tab, jumps via card override count, and guards unsaved edits on tab switch & page leave (R4, R6)', async () => {
    const { wrapper, store } = await mountProfiles()
    store.snapshot.value = {
      ...store.snapshot.value,
      override_library: [{ id: 'lib-1', name: 'DNS Override', enabled: true, global: false, source_kind: 'local', kind: 'yaml', content: '', url: '', user_agent: '', interval_hours: 0, updated_ms: 0, content_sha256: '', needs_script_confirmation: false, failure: null }] as never,
      profiles: store.snapshot.value.profiles.map((p) => (p.id === 'p1' ? { ...p, override_ids: ['lib-1'] } : p)),
    }
    await flushPromises()

    // Clicking the card override count jumps directly to 覆写 tab targeting p1
    await wrapper.get('[data-profile="p1"] [data-testid="profile-override-count"]').trigger('click')
    await vi.dynamicImportSettled()
    await settle(100)
    expect(wrapper.get('[data-testid="profiles-tab-overrides"]').attributes('aria-selected')).toBe('true')
    expect(document.querySelector('[data-testid="override-library-workspace"]')).not.toBeNull()
    expect(document.querySelector('[role="dialog"]')).toBeNull()

    // Start creating an override and type a draft name -> dirty
    document.querySelector<HTMLButtonElement>('[data-testid="add-local-override"]')!.click()
    await flushPromises()
    const nameInput = document.querySelector<HTMLInputElement>('[data-testid="override-item-name"]')!
    nameInput.value = 'Unsaved Draft'
    nameInput.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()

    // Switching back to Subscriptions tab is intercepted by discard modal
    await wrapper.get('[data-testid="profiles-tab-subscriptions"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="discard-override-item"]')).not.toBeNull()
    expect(wrapper.get('[data-testid="profiles-tab-overrides"]').attributes('aria-selected')).toBe('true')

    // Cancelling discard keeps user on 覆写 tab with draft intact
    document.querySelector<HTMLButtonElement>('[role="dialog"] .modal-foot .btn.ghost')!.click()
    await flushPromises()
    expect(document.querySelector<HTMLInputElement>('[data-testid="override-item-name"]')?.value).toBe('Unsaved Draft')

    // Navigating away via store.go('home') is also intercepted by store.registerLeaveGuard
    store.page.value = 'profiles'
    store.go('home')
    await flushPromises()
    expect(store.page.value).toBe('profiles')
    expect(document.querySelector('[data-testid="discard-override-item"]')).not.toBeNull()

    // Confirming discard completes navigation to home
    document.querySelector<HTMLButtonElement>('[data-testid="discard-override-item"]')!.click()
    await flushPromises()
    expect(store.page.value).toBe('home')
  })

  it.each(['override', 'edit'] as const)('asks before a jump from elsewhere drops unsaved work in the %s dialog (R5)', async (kind) => {
    const { wrapper, store } = await mountProfiles()
    store.page.value = 'profiles'
    await openMenu('p1')
    menuItem(kind)!.click()
    await settle(100)
    // Nothing typed yet: leaving is free, so the guard must only react to changes.
    if (kind === 'override') wrapper.findComponent({ name: 'YamlEditor' }).vm.$emit('update:modelValue', '+rules: []')
    else {
      const name = document.querySelector<HTMLInputElement>('[data-testid="profile-edit-name"]')!
      name.value = '新名字'
      name.dispatchEvent(new Event('input', { bubbles: true }))
    }
    await flushPromises()
    const [keep, discard] = kind === 'override' ? ['keep-editing', 'discard-edits'] : ['keep-profile-edit', 'discard-profile-edit']

    store.go('home')
    await flushPromises()
    expect(store.page.value).toBe('profiles')
    document.querySelector<HTMLElement>(`[data-testid="${keep}"]`)!.click()
    await flushPromises()
    expect(store.page.value).toBe('profiles')

    store.setTab('profiles', 'overrides')
    await flushPromises()
    expect(store.tabs.profiles).toBe('subscriptions')
    document.querySelector<HTMLElement>(`[data-testid="${discard}"]`)!.click()
    await flushPromises()
    expect(store.tabs.profiles).toBe('overrides')
  })

  it('intercepts `/` in capture phase ahead of document useHotkeys and respects global overlays (R6)', async () => {
    const { wrapper } = await mountProfiles()
    expect(wrapper.find('[data-testid="profile-search"]').exists()).toBe(false)

    // Mount a document-level useHotkeys listener matching App.vue's `/` search binding
    const docSearchHandler = vi.fn()
    const HotkeyHost = defineComponent({
      setup() {
        useHotkeys([{ combo: '/', handler: docSearchHandler }])
        return () => h('div')
      },
    })
    const hostWrapper = mount(HotkeyHost, { attachTo: document.body })
    cleanups.push(() => hostWrapper.unmount())

    // When a global overlay (e.g. command palette / shortcut help) is open, `/` must not expand Profiles search
    const releaseLayer = registerLayer(() => {})
    cleanups.push(releaseLayer)
    document.body.dispatchEvent(new KeyboardEvent('keydown', { key: '/', bubbles: true, cancelable: true }))
    await flushPromises()
    expect(wrapper.find('[data-testid="profile-search"]').exists()).toBe(false)
    expect(docSearchHandler).not.toHaveBeenCalled()
    releaseLayer()

    // With no overlay open, `/` dispatched from document.body must be caught before document useHotkeys
    document.body.dispatchEvent(new KeyboardEvent('keydown', { key: '/', bubbles: true, cancelable: true }))
    await flushPromises()
    const input = wrapper.find<HTMLInputElement>('[data-testid="profile-search"]')
    expect(input.exists()).toBe(true)
    expect(document.activeElement).toBe(input.element)
    expect(docSearchHandler).not.toHaveBeenCalled()
  })

  it('attaches scoped attribute on embedded OverrideLibraryModal workspace for :deep() header/footer styling (R4)', async () => {
    const { wrapper } = await mountProfiles()
    await wrapper.get('[data-testid="profiles-tab-overrides"]').trigger('click')
    await vi.dynamicImportSettled()
    await settle(100)

    document.querySelector<HTMLButtonElement>('[data-testid="add-local-override"]')!.click()
    await flushPromises()

    const workspace = document.querySelector<HTMLElement>('[data-testid="override-library-workspace"]')!
    expect(workspace).not.toBeNull()
    const scopeAttr = Array.from(workspace.attributes).find((attr) => attr.name.startsWith('data-v-'))?.name
    expect(scopeAttr).toBeTruthy()
    expect(workspace.querySelector('.ov-embed-head')?.matches(`[${scopeAttr}] .ov-embed-head`)).toBe(true)
    expect(workspace.querySelector('.ov-embed-title')?.matches(`[${scopeAttr}] .ov-embed-title`)).toBe(true)
    expect(workspace.querySelector('.ov-embed-footer')?.matches(`[${scopeAttr}] .ov-embed-footer`)).toBe(true)
  })
})

import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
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
})

describe('ProfilesView R3/R8 competitive parity: clipboard banner, menu actions, full pipeline preview, composite profiles and manual snapshots', () => {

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
    // The file can end up outside Downloads, so the message says where it is.
    expect(store.toasts.value.map((toast) => toast.text).join()).toMatch(/已导出到 .*billow-profile-.*\.yaml/)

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

describe('ProfilesView R4 & R8 upgrades: type filter, single-banner priority, WKWebView clipboard focus refresh, auto-enable custom nodes & flat modal groups', () => {

  it('embeds OverrideLibraryModal in the 覆写 tab, jumps there from the card menu, and guards unsaved edits on tab switch & page leave (R4, R6)', async () => {
    const { wrapper, store } = await mountProfiles()
    store.snapshot.value = {
      ...store.snapshot.value,
      override_library: [{ id: 'lib-1', name: 'DNS Override', enabled: true, global: false, source_kind: 'local', kind: 'yaml', content: '', url: '', user_agent: '', interval_hours: 0, updated_ms: 0, content_sha256: '', needs_script_confirmation: false, failure: null }] as never,
      profiles: store.snapshot.value.profiles.map((p) => (p.id === 'p1' ? { ...p, override_ids: ['lib-1'] } : p)),
    }
    await flushPromises()

    // The card menu jumps directly to the 覆写 tab targeting p1
    await openMenu('p1')
    menuItem('override-library')!.click()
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
})

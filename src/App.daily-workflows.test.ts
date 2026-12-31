import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from './App.vue'
import { createDemoBackend } from './lib/demo'
import type { Store } from './lib/store'
import { openPlace } from './lib/testing'
import type { Snapshot } from './lib/types'
import { applyInsets } from './lib/ui/insets'

// Regression coverage for docs/requirements/2026-11-18-ui-ux-daily-workflows.md (R1–R5).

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

async function openPage(wrapper: Wrapper, page: string) {
  await openPlace(wrapper, page)
}

afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  applyInsets({ top: 0, right: 0, bottom: 0, left: 0, ime: 0 })
  document.documentElement.removeAttribute('data-theme')
  localStorage.clear()
  vi.useRealTimers()
})

describe('Daily UI/UX workflows (R1–R5)', () => {
  describe('R1: Home profile switcher progress, actual active state, and in-place retry', () => {
    it('keeps the sheet open with 正在启用 while switching, blocks concurrent switches, and updates active marker on completion', async () => {
      const { wrapper, backend } = await mountApp()
      const origEnable = backend.enable.bind(backend)
      const gate = deferred<Snapshot>()
      const enableSpy = vi.spyOn(backend, 'enable').mockImplementationOnce(() => gate.promise)

      expect(storeOf(wrapper).current.value?.id).toBe('p1')
      // R2: desktop Home uses a single profile switch entry inside the profile card.
      expect(wrapper.find('[data-testid="mobile-profile-trigger"]').exists()).toBe(false)
      await wrapper.find('[data-testid="home-profile-switch"]').trigger('click')
      await flushPromises()

      const rowA = () => body().find('[data-testid="sheet-profile-p1"]')
      const rowB = () => body().find('[data-testid="sheet-profile-p2"]')
      const rowC = () => body().find('[data-testid="sheet-profile-p3"]')

      expect(rowA().attributes('aria-current')).toBe('true')
      expect(rowA().text()).toContain('使用中')

      // Select B, then rapidly click B and C while B is still enabling.
      await rowB().trigger('click')
      await rowB().trigger('click')
      await rowC().trigger('click')
      await flushPromises()

      expect(enableSpy).toHaveBeenCalledTimes(1)
      expect(enableSpy).toHaveBeenCalledWith('p2')
      expect(body().find('[data-testid="home-profile-sheet"]').exists()).toBe(true)
      // A retains current marker while B shows 正在启用.
      expect(rowA().attributes('aria-current')).toBe('true')
      expect(rowA().text()).toContain('使用中')
      expect(rowB().attributes('aria-busy')).toBe('true')
      expect(rowB().find('[data-testid="sheet-enabling"]').text()).toContain('正在启用')
      expect(rowC().find('[data-testid="sheet-enabling"]').exists()).toBe(false)

      // Finish enabling B.
      const enablingPromise = origEnable('p2')
      await settle(700)
      gate.resolve(await enablingPromise)
      await settle(100)

      expect(body().find('[data-testid="home-profile-sheet"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="profile-card"]').text()).toContain('备用机场')

      // Reopen sheet: B is now the current item; clicking B again does not re-enable or show waiting state.
      enableSpy.mockClear()
      await wrapper.find('[data-testid="home-profile-switch"]').trigger('click')
      await flushPromises()
      expect(rowB().attributes('aria-current')).toBe('true')
      expect(rowB().text()).toContain('使用中')
      expect(rowA().attributes('aria-current')).toBeUndefined()

      await rowB().trigger('click')
      await flushPromises()
      expect(enableSpy).not.toHaveBeenCalled()
      expect(body().find('[data-testid="sheet-enabling"]').exists()).toBe(false)
    })

    it('keeps A marked current when B fails to enable, shows the reason on B, and retries B in place', async () => {
      const { wrapper, backend } = await mountApp()
      const origEnable = backend.enable.bind(backend)
      const origState = backend.state.bind(backend)
      let failB = true
      const enableSpy = vi.spyOn(backend, 'enable').mockImplementation(async (id) => {
        if (id === 'p2' && failB) {
          const snap = await origState()
          return {
            ...snap,
            active_id: 'p1',
            failure: '配置无法应用：YAML 端口冲突',
            profiles: snap.profiles.map((p) =>
              p.id === 'p2' ? { ...p, current: false, failure: '配置无法应用：YAML 端口冲突' } : p,
            ),
          }
        }
        return origEnable(id)
      })

      await wrapper.find('[data-testid="home-profile-switch"]').trigger('click')
      await flushPromises()
      await body().find('[data-testid="sheet-profile-p2"]').trigger('click')
      await settle(100)

      // Sheet stays open, A stays current, B displays reason + retry action.
      expect(body().find('[data-testid="home-profile-sheet"]').exists()).toBe(true)
      expect(body().find('[data-testid="sheet-profile-p1"]').attributes('aria-current')).toBe('true')
      expect(body().find('[data-testid="sheet-profile-p2"]').attributes('aria-current')).toBeUndefined()
      const err = body().find('[data-testid="sheet-error-p2"]')
      expect(err.exists()).toBe(true)
      expect(err.text()).toContain('配置无法应用：YAML 端口冲突')

      // Fix failure condition and retry B directly in place.
      failB = false
      await body().find('[data-testid="sheet-retry-p2"]').trigger('click')
      await settle(700)

      expect(enableSpy).toHaveBeenCalledTimes(2)
      expect(body().find('[data-testid="home-profile-sheet"]').exists()).toBe(false)
      expect(storeOf(wrapper).current.value?.id).toBe('p2')
      expect(wrapper.find('[data-testid="profile-card"]').text()).toContain('备用机场')
    })
  })

  describe('R2: Subscription edit pre-validation, input retention, and partial-save retry', () => {
    async function openProfileEdit(wrapper: Wrapper, id = 'p1') {
      await openPage(wrapper, 'profiles')
      await wrapper.find(`[data-menu-trigger="${id}"]`).trigger('click')
      await flushPromises()
      const item = Array.from(document.body.querySelectorAll<HTMLElement>('[role="menuitem"]')).find((el) =>
        el.textContent?.includes('编辑信息'),
      )!
      item.click()
      await flushPromises()
    }

    it('distinguishes saved, failed, and pending fields after partial save, retries only remaining diffs, and deduplicates concurrent submits', async () => {
      const { wrapper, backend } = await mountApp()
      const origSetSource = backend.setSource.bind(backend)
      let failSource = true
      const sourceGate = deferred<void>()

      const renameSpy = vi.spyOn(backend, 'rename')
      const sourceSpy = vi.spyOn(backend, 'setSource').mockImplementation(async (id, url) => {
        if (failSource) {
          await sourceGate.promise
          throw new Error('订阅源写入磁盘失败')
        }
        return origSetSource(id, url)
      })
      const intervalSpy = vi.spyOn(backend, 'setInterval')

      await openProfileEdit(wrapper, 'p1')
      await body().find('[data-testid="profile-edit-name"]').setValue('星河云旗舰')
      await body().find('[data-testid="profile-edit-url"]').setValue('https://new.example.com/api/sub')
      // Change interval from 12h to 24h (每天).
      await body().find('[data-testid="profile-interval-field"] .select-trigger').trigger('click')
      await flushPromises()
      const dailyOption = Array.from(document.body.querySelectorAll<HTMLElement>('.select-option')).find((el) =>
        el.textContent?.includes('每天'),
      )!
      dailyOption.click()
      await flushPromises()

      // Trigger save and immediately spam click + Enter while in progress.
      const saveBtn = body().find('[data-testid="save-profile-edit"]')
      await saveBtn.trigger('click')
      await saveBtn.trigger('click')
      await body().find('.modal form').trigger('submit')
      await settle(200)

      // Only one save round started: rename ran once, setSource ran once and is waiting.
      expect(renameSpy).toHaveBeenCalledTimes(1)
      expect(sourceSpy).toHaveBeenCalledTimes(1)
      expect(intervalSpy).not.toHaveBeenCalled()

      sourceGate.resolve()
      await settle(200)

      // Modal stays open; name is 已保存, url is 保存失败 with reason, interval is 待保存; no overall success toast yet.
      expect(body().find('.modal').exists()).toBe(true)
      expect(body().find('[data-testid="field-state-name"]').text()).toContain('已保存')
      expect(body().find('[data-testid="field-state-url"]').text()).toContain('保存失败')
      expect(body().find('[data-testid="field-error-url"]').text()).toContain('订阅源写入磁盘失败')
      expect(body().find('[data-testid="field-state-interval"]').text()).toContain('待保存')
      const summary = body().find('[data-testid="edit-save-summary"]').text()
      expect(summary).toContain('已保存：名称')
      expect(summary).toContain('保存失败：订阅链接')
      expect(summary).toContain('待保存：自动更新')
      expect(storeOf(wrapper).toasts.value.some((t) => t.tone === 'success' && t.text.includes('已保存'))).toBe(false)

      // Fix failure condition and save again: only url and pending interval are submitted!
      failSource = false
      renameSpy.mockClear()
      sourceSpy.mockClear()
      intervalSpy.mockClear()

      await body().find('[data-testid="save-profile-edit"]').trigger('click')
      await settle(400)

      expect(renameSpy).not.toHaveBeenCalled()
      expect(sourceSpy).toHaveBeenCalledTimes(1)
      expect(sourceSpy).toHaveBeenCalledWith('p1', 'https://new.example.com/api/sub')
      expect(intervalSpy).toHaveBeenCalledTimes(1)
      expect(intervalSpy).toHaveBeenCalledWith('p1', 24)
      expect(body().find('.modal').exists()).toBe(false)
      expect(storeOf(wrapper).toasts.value.some((t) => t.tone === 'success' && t.text === '已保存')).toBe(true)

      // Reopen configuration: every field matches the last successfully saved value.
      await openProfileEdit(wrapper, 'p1')
      expect((body().find('[data-testid="profile-edit-name"]').element as HTMLInputElement).value).toBe('星河云旗舰')
      expect((body().find('[data-testid="profile-edit-url"]').element as HTMLInputElement).value).toBe(
        'https://new.example.com/api/sub',
      )
      expect(body().find('[data-testid="profile-interval-field"] .select-trigger').text()).toContain('每天')
    })
  })

  describe('R3: Mixed port inline validation and in-place correction', () => {
    it('retains invalid port values (65536, 0, decimals), shows valid range 1–65535 while keeping current port active, and saves valid bounds and clear', async () => {
      const { wrapper, backend } = await mountApp()
      const saveSpy = vi.spyOn(backend, 'saveSettings')

      await openPage(wrapper, 'settings')
      await wrapper.find('[data-testid="settings-tabs"] [data-value="network"]').trigger('click')
      await flushPromises()

      // First save 7890 explicitly as the saved port override.
      const portInput = () => wrapper.find('[data-testid="mixed-port-input"]')
      await portInput().setValue('7890')
      await wrapper.find('[data-testid="save-port"]').trigger('click')
      await settle(400)
      expect(storeOf(wrapper).snapshot.value.settings.mixed_port).toBe(7890)
      saveSpy.mockClear()

      // Submit 65536: input keeps 65536, inline error explains 1–65535, active port remains 7890.
      await portInput().setValue('65536')
      await wrapper.find('[data-testid="save-port"]').trigger('click')
      await flushPromises()
      expect((portInput().element as HTMLInputElement).value).toBe('65536')
      expect(portInput().attributes('aria-invalid')).toBe('true')
      expect(wrapper.find('[data-testid="mixed-port-error"]').text()).toContain('1–65535')
      expect(wrapper.find('[data-testid="mixed-port-effective"]').text()).toContain('7890')
      expect(storeOf(wrapper).snapshot.value.mixed_port).toBe(7890)
      expect(saveSpy).not.toHaveBeenCalled()

      // Fix directly to 7891 and save: error disappears, re-entering settings still shows 7891.
      await portInput().setValue('7891')
      await wrapper.find('[data-testid="save-port"]').trigger('click')
      await settle(400)
      expect(wrapper.find('[data-testid="mixed-port-error"]').exists()).toBe(false)
      expect(storeOf(wrapper).snapshot.value.settings.mixed_port).toBe(7891)

      await openPage(wrapper, 'home')
      await openPage(wrapper, 'settings')
      await wrapper.find('[data-testid="settings-tabs"] [data-value="network"]').trigger('click')
      await flushPromises()
      expect((portInput().element as HTMLInputElement).value).toBe('7891')

      // Reject 0 and decimals in place.
      for (const bad of ['0', '7890.5', '7890.0']) {
        await portInput().setValue(bad)
        await portInput().trigger('keydown', { key: 'Enter' })
        await flushPromises()
        expect((portInput().element as HTMLInputElement).value).toBe(bad)
        expect(wrapper.find('[data-testid="mixed-port-error"]').text()).toContain('1–65535')
        expect(storeOf(wrapper).snapshot.value.settings.mixed_port).toBe(7891)
      }

      // Boundary values 1 and 65535 succeed.
      for (const bound of [1, 65535]) {
        await portInput().setValue(String(bound))
        await wrapper.find('[data-testid="save-port"]').trigger('click')
        await settle(400)
        expect(wrapper.find('[data-testid="mixed-port-error"]').exists()).toBe(false)
        expect(storeOf(wrapper).snapshot.value.settings.mixed_port).toBe(bound)
      }

      // Clearing and saving cancels the port override and restores the inherited value (7890).
      await portInput().setValue('')
      await wrapper.find('[data-testid="save-port"]').trigger('click')
      await settle(400)
      expect(wrapper.find('[data-testid="mixed-port-error"]').exists()).toBe(false)
      expect(storeOf(wrapper).snapshot.value.settings.mixed_port).toBeNull()
      expect(storeOf(wrapper).snapshot.value.mixed_port).toBe(7890)
    })
  })
})

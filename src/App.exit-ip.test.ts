import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import App from './App.vue'
import { createDemoBackend } from './lib/demo'
import type { Store } from './lib/store'
import { applyInsets } from './lib/ui/insets'

// Regression coverage for docs/requirements/2026-11-19-competitor-parity.md R40/R47.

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
  await settle(80)
  return { wrapper, backend }
}

type Wrapper = Awaited<ReturnType<typeof mountApp>>['wrapper']

function storeOf(wrapper: Wrapper) {
  return (wrapper.vm as unknown as { store: Store }).store
}

async function connect(wrapper: Wrapper) {
  await wrapper.find('[data-testid="power"]').trigger('click')
  await settle(1500)
}

afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  applyInsets({ top: 0, right: 0, bottom: 0, left: 0, ime: 0 })
  document.body.innerHTML = ''
  localStorage.clear()
  vi.useRealTimers()
})

describe('Exit IP lookup (R40)', () => {

  it('shows the entry once enabled and automatically queries on connect', async () => {
    const { wrapper, backend } = await mountApp()
    const store = storeOf(wrapper)
    const exitSpy = vi.spyOn(backend, 'exitIp')

    await store.setAutoExitIp(true)
    await flushPromises()
    const card = () => wrapper.find('[data-testid="exit-ip-row"]')
    expect(card().exists()).toBe(true)
    expect(card().find('[data-testid="exit-ip-offline"]').text()).toContain('连接后才能查询')
    expect(exitSpy).not.toHaveBeenCalled()

    await connect(wrapper)
    await settle(600)

    expect(exitSpy).toHaveBeenCalledTimes(1)
    expect(card().find('[data-testid="exit-ip-value"]').text()).toBe('203.0.113.42')
    expect(card().find('[data-testid="exit-ip-region"]').text()).toBe('Hong Kong')
    expect(card().find('[data-testid="exit-ip-region"]').attributes('title')).toContain('地区')
    expect(card().find('[data-testid="exit-ip-isp"]').text()).toContain('AS15169 Google LLC')
    expect(card().find('[data-testid="exit-ip-stale"]').exists()).toBe(false)
    expect(card().find('[data-testid="exit-ip-query"]').exists()).toBe(false)
    // Source and time, copy and re-query live in the sheet the row opens.
    await card().trigger('click')
    await vi.dynamicImportSettled()
    await settle(500)
    expect(exitSpy).toHaveBeenCalledTimes(1)
    const meta = document.querySelector('[data-testid="exit-ip-sheet-meta"]')?.textContent ?? ''
    expect(meta).toContain('ip.sb')
    expect(meta).toMatch(/\d{2}:\d{2}:\d{2}/)
    ;(document.querySelector('[data-testid="exit-ip-sheet-refresh"]') as HTMLButtonElement).click()
    await settle(600)
    expect(exitSpy).toHaveBeenCalledTimes(2)
  })

  it('marks a stale result after a switch and clears it on refresh, keeping the old answer on failure', async () => {
    const { wrapper, backend } = await mountApp()
    const store = storeOf(wrapper)
    await store.setAutoExitIp(true)
    await flushPromises()
    const exitSpy = vi.spyOn(backend, 'exitIp')
    await connect(wrapper)
    await settle(600)
    expect(store.exitIp.value?.ip).toBe('203.0.113.42')

    const switchAndFail = async (switchAway: () => void) => {
      exitSpy.mockRejectedValueOnce(new Error('出口 IP 查询超时'))
      switchAway()
      await settle(800)
      expect(wrapper.find('[data-testid="exit-ip-stale"]').exists()).toBe(true)
      expect(wrapper.find('[data-testid="exit-ip-value"]').text()).toBe('203.0.113.42')
      expect(wrapper.find('[data-testid="exit-ip-error"]').text()).toContain('出口 IP 查询超时')
      // Opening the row re-queries an outdated answer.
      await wrapper.find('[data-testid="exit-ip-row"]').trigger('click')
      await settle(600)
      store.closeExitIpSheet()
      await flushPromises()
      expect(wrapper.find('[data-testid="exit-ip-stale"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="exit-ip-error"]').exists()).toBe(false)
      expect(wrapper.find('[data-testid="exit-ip-value"]').text()).toBe('203.0.113.42')
    }

    await switchAndFail(() => void store.selectNode('节点选择', '日本 01'))
    await switchAndFail(() => void store.setMode('global'))
    await switchAndFail(() => void store.enable('p2'))
  })
})

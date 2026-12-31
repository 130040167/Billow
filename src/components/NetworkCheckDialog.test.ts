import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import NetworkCheckDialog from './NetworkCheckDialog.vue'
import { createDemoBackend } from '../lib/demo'
import { applyLocale } from '../lib/i18n'
import { createStore, STORE, type Store } from '../lib/store'
import type { ServiceProbeResult } from '../lib/types'

const mounted: { unmount: () => void }[] = []
const stores: Store[] = []

afterEach(() => {
  mounted.splice(0).forEach((wrapper) => wrapper.unmount())
  stores.splice(0).forEach((store) => store.stop())
  document.body.innerHTML = ''
  localStorage.clear()
  applyLocale('zh-CN')
  vi.useRealTimers()
})

const body = () => document.body

async function settle(ms = 0) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function setup(options: Parameters<typeof createDemoBackend>[0] = {}, connect = true) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const store = createStore(backend)
  stores.push(store)
  void store.start()
  await settle(50)
  if (connect) {
    void store.connect()
    await settle(800)
    expect(store.snapshot.value.connected).toBe(true)
  }
  return { backend, store }
}

function open(store: Store) {
  const wrapper = mount(NetworkCheckDialog, {
    attachTo: document.body,
    global: { provide: { [STORE]: store } },
  })
  mounted.push(wrapper)
  return wrapper
}

describe('NetworkCheckDialog (R1, R2)', () => {
  it('checks every built-in service through the current exit and shows each verdict with its region', async () => {
    const { backend, store } = await setup()
    const probe = vi.spyOn(backend, 'serviceProbe')
    store.openNetworkCheck('services')
    open(store)
    await settle(600)

    expect(probe).toHaveBeenCalledTimes(1)
    expect(probe).toHaveBeenCalledWith(null, null, expect.any(Number))
    const rows = body().querySelectorAll('[data-service]')
    expect([...rows].map((row) => row.getAttribute('data-service'))).toEqual([
      'chatgpt', 'claude', 'gemini', 'netflix', 'youtube_premium', 'disney_plus', 'spotify', 'tiktok', 'steam',
    ])
    const categories = [...body().querySelectorAll('[data-category]')].map((el) => el.getAttribute('data-category'))
    expect(categories).toEqual(['ai', 'streaming', 'gaming'])
    const chatgpt = body().querySelector('[data-service="chatgpt"]')!
    expect(chatgpt.getAttribute('data-status')).toBe('unavailable')
    expect(chatgpt.textContent).toContain('不可用')
    expect(chatgpt.textContent).toContain('HK')
    expect(chatgpt.textContent).toContain('该地区不提供服务')
    expect(chatgpt.querySelector('[data-testid="service-latency"]')!.textContent).toMatch(/\d+ ms/)
    expect(body().querySelector('[data-service="netflix"]')!.textContent).toContain('受限')
    expect(body().querySelector('[data-service="tiktok"]')!.textContent).toContain('检测失败')
    expect(body().querySelector('[data-service="tiktok"]')!.textContent).toContain('请求超时')
    expect(body().querySelector('[data-service="spotify"]')!.textContent).toContain('可用')
  })

  it('cancels a running check and lets the user run it again', async () => {
    const { backend, store } = await setup()
    const cancel = vi.spyOn(backend, 'cancelServiceProbe')
    store.openNetworkCheck('services')
    open(store)
    await settle(50)
    const stop = body().querySelector<HTMLButtonElement>('[data-testid="network-check-cancel"]')!
    stop.click()
    await settle(600)
    expect(cancel).toHaveBeenCalled()
    const rows = [...body().querySelectorAll('[data-service]')]
    expect(rows.length).toBeGreaterThan(0)
    expect(rows.every((row) => row.getAttribute('data-status') === 'cancelled')).toBe(true)
    expect(rows[0]!.textContent).toContain('已取消')
    expect(body().querySelector('[data-testid="network-check-summary"] strong')!.textContent).toBe('已取消，未完成')
    expect(body().querySelector('[data-testid="network-check-run-services"]')!.textContent).toContain('重新检测')
  })
})

describe('single rechecks, saved results and node comparison (R7)', () => {
  const $ = <T extends HTMLElement = HTMLElement>(id: string) => body().querySelector<T>(`[data-testid="${id}"]`)
  const service = (id: string) => body().querySelector(`[data-service="${id}"]`)!
  const verdict = (id: string, status: ServiceProbeResult['status'], reason: string | null = null): ServiceProbeResult =>
    ({ id, name: id, status, reason, region: null, elapsed_ms: 10 })
  async function press(id: string, ms = 0) {
    $(id)!.click()
    await settle(ms)
  }

  it('rechecks every failed service and nothing else', async () => {
    const { backend, store } = await setup()
    store.openNetworkCheck('services')
    open(store)
    await settle(700)
    const probe = vi.spyOn(backend, 'serviceProbe').mockResolvedValue([verdict('tiktok', 'available')])
    expect($('network-check-retest-failed')!.textContent).toContain('1')
    await press('network-check-retest-failed', 10)
    expect(probe).toHaveBeenCalledTimes(1)
    expect(probe).toHaveBeenCalledWith(null, ['tiktok'], expect.any(Number))
    expect(service('tiktok').getAttribute('data-status')).toBe('available')
    // Nothing failed any more: no button that could send an empty list, which means "all".
    expect($('network-check-retest-failed')).toBeNull()
  })
})

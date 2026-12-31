import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { locale } from '../lib/i18n'
import { createStore, STORE, type Store } from '../lib/store'
import { bandwidthHistory } from '../lib/toolResults'
import BandwidthTestDialog from './BandwidthTestDialog.vue'

const mounted: { unmount: () => void }[] = []
const stores: Store[] = []

beforeEach(() => localStorage.clear())
afterEach(() => {
  mounted.splice(0).forEach((w) => w.unmount())
  stores.splice(0).forEach((s) => s.stop())
  document.body.innerHTML = ''
  locale.value = 'zh-CN'
  vi.useRealTimers()
})

async function settle(ms = 0) {
  await vi.advanceTimersByTimeAsync(ms)
  await flushPromises()
}

async function setup(connect = true, options: Parameters<typeof createDemoBackend>[0] = {}) {
  vi.useFakeTimers()
  const backend = createDemoBackend(options)
  const store = createStore(backend)
  stores.push(store)
  void store.start()
  await settle(50)
  if (connect) {
    void store.connect()
    await settle(800)
  }
  return { backend, store }
}

async function openDialog(store: Store, target?: Parameters<Store['openBandwidthTest']>[0]) {
  store.openBandwidthTest(target)
  const wrapper = mount(BandwidthTestDialog, {
    attachTo: document.body,
    global: { provide: { [STORE]: store } },
  })
  mounted.push(wrapper)
  await settle(50)
  return wrapper
}

const el = <T extends HTMLElement = HTMLElement>(id: string) => document.body.querySelector<T>(`[data-testid="${id}"]`)
const text = (id: string) => el(id)?.textContent?.replace(/\s+/g, ' ').trim() ?? null
async function click(id: string, value?: string) {
  const target = value ? el(id)?.querySelector<HTMLElement>(`[data-value="${value}"]`) : el(id)
  expect(target, id).toBeTruthy()
  target!.click()
  await settle(20)
}

describe('BandwidthTestDialog', () => {

  it('runs all phases, shows every figure and keeps the result', async () => {
    const { backend, store } = await setup()
    const run = vi.spyOn(backend, 'bandwidthTest')
    await openDialog(store)
    const start = el('bandwidth-start')!
    start.focus()
    await click('bandwidth-start')
    // The same button now stops the run, so the focus never drops.
    expect(document.activeElement).toBe(el('bandwidth-stop'))
    expect(text('bandwidth-phase')).toContain('正在测延迟')
    await settle(150)
    expect(text('bandwidth-phase')).toContain('正在测下载 · 2/3')
    expect(text('bandwidth-announcement')).toBe('正在测下载 · 2/3')
    expect(text('bandwidth-download-note')).toBe('实时速率')
    await settle(60)
    expect(el('bandwidth-curve')).not.toBeNull()

    await settle(600)
    expect(run).toHaveBeenCalledWith(expect.objectContaining({ node: null, sourceId: 'cloudflare', downloadOnly: false }))
    expect(el('bandwidth-status')!.dataset.state).toBe('complete')
    // Only outcomes that need attention keep a badge (R9).
    expect(el('bandwidth-status')!.classList).not.toContain('tag')
    for (const id of ['bandwidth-download-rate', 'bandwidth-upload-rate']) expect(text(id)).toMatch(/^[\d.,]+$/)
    expect(text('bandwidth-download-note')).toContain('峰值')
    expect(text('bandwidth-idle')).toBe('46 ms')
    expect(text('bandwidth-jitter')).toBe('3.4 ms')
    expect(text('bandwidth-download-latency')).toBe('89 ms')
    expect(text('bandwidth-upload-latency')).toBe('133 ms')
    expect(text('bandwidth-bytes')).toContain('MB')
    expect(text('bandwidth-finding')).toContain('传输时延迟明显升高')
    expect(text('bandwidth-basis')).toContain('达到流量上限')
    expect(bandwidthHistory.read()).toHaveLength(1)
  })

  /** The backend knows nothing of a run for its first 500 ms, so a cancel in that time hits nothing. */
  function registerLate(backend: ReturnType<typeof createDemoBackend>) {
    const run = backend.bandwidthTest.bind(backend)
    return {
      run: vi.spyOn(backend, 'bandwidthTest').mockImplementation(async (options) => {
        await new Promise((resolve) => setTimeout(resolve, 500))
        return run(options)
      }),
      cancel: vi.spyOn(backend, 'cancelBandwidthTest'),
    }
  }

  it('cancels a run that the backend registers only after the cancel', async () => {
    const { backend, store } = await setup(true, { bandwidth: 'slow' })
    const { cancel } = registerLate(backend)
    await openDialog(store)
    await click('bandwidth-start')
    await settle(80)
    await click('bandwidth-stop')
    expect(text('bandwidth-stop')).toBe('正在取消…')
    expect(await cancel.mock.results[0]!.value).toBe(false)
    await settle(800)
    expect(el('bandwidth-status')!.dataset.state).toBe('cancelled')
    expect(el<HTMLButtonElement>('bandwidth-start')!.disabled).toBe(false)
    expect(bandwidthHistory.read()).toHaveLength(0)
    // One cancel is enough: the backend remembers it until the run arrives.
    await settle(2000)
    expect(cancel).toHaveBeenCalledTimes(1)
  })
})

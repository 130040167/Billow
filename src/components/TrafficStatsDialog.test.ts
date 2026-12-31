import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, provide } from 'vue'
import { createDemoBackend } from '../lib/demo'
import { trafficPreferences } from '../lib/toolResults'
import { createStore, STORE } from '../lib/store'
import type { Backend } from '../lib/backend'
import { type TrafficHistoryEntry, type TrafficHistoryView } from '../lib/types'
import TrafficStatsDialog from './TrafficStatsDialog.vue'

const cleanups: (() => void)[] = []
beforeEach(() => {
  localStorage.clear()
  // The fixtures are written for this grouping; the first-run default has a test of its own.
  trafficPreferences.write({ period: 'day', grouping: 'profile' })
  // The day the fixtures call today. Only the date is fixed; timers stay real.
  vi.useFakeTimers({ toFake: ['Date'], now: new Date(2026, 10, 20, 15, 30) })
})
afterEach(() => {
  cleanups.splice(0).forEach((stop) => stop())
  document.body.innerHTML = ''
  vi.useRealTimers()
})

const ENTRIES: TrafficHistoryEntry[] = [
  { date: '2026-11-20', profile: '配置 A', group: '节点选择', node: '香港 01', direct: false, upload: 10, download: 100 },
  { date: '2026-11-20', profile: '配置 B', group: '自动选择', node: '日本 02', direct: false, upload: 20, download: 200 },
  { date: '2026-11-20', profile: '配置 A', group: '', node: '', direct: true, upload: 5, download: 50 },
]

function view(overrides: Partial<TrafficHistoryView> = {}): TrafficHistoryView {
  return {
    enabled: true,
    retention_days: 90,
    today: '2026-11-20',
    from: '2026-11-20',
    to: '2026-11-20',
    entries: ENTRIES,
    ...overrides,
  }
}

async function setup(
  initial: TrafficHistoryView,
  overrides: Partial<Pick<Backend, 'exportTrafficStats'>> = {},
) {
  const demo = createDemoBackend()
  let current = initial
  const calls: { range: string; from?: string | null; to?: string | null }[] = []
  const cleared = vi.fn()
  const backend: Backend = {
    ...demo,
    async trafficHistory(range, from, to) {
      calls.push({ range, from, to })
      const start = from ?? current.from
      const end = to ?? current.to
      return { ...current, from: start, to: end }
    },
    async setTrafficRecording(enabled) {
      current = { ...current, enabled }
      const info = await demo.appInfo()
      return { ...info, traffic_history: enabled }
    },
    async clearTrafficHistory() {
      cleared()
      current = { ...current, entries: [] }
    },
    ...overrides,
  }
  const store = createStore(backend)
  store.openTrafficStats()
  const Harness = defineComponent({
    setup() {
      provide(STORE, store)
      return () => h('div', { class: 'main' }, h(TrafficStatsDialog))
    },
  })
  const wrapper = mount(Harness, { attachTo: document.body })
  await flushPromises()
  cleanups.push(() => {
    wrapper.unmount()
    store.stop()
  })
  return { wrapper, store, calls, cleared, backend }
}

function find<T extends HTMLElement = HTMLElement>(selector: string): T {
  const element = document.querySelector<T>(selector)
  if (!element) throw new Error(`missing ${selector}`)
  return element
}

async function click(testid: string) {
  find(`[data-testid="${testid}"]`).click()
  await flushPromises()
}

/** Export and clearing sit in the ··· menu (R7). */
async function menu(testid: string) {
  await click('traffic-more')
  await click(testid)
}

describe('TrafficStatsDialog (R43)', () => {

  it('exports CSV with formula and comma escaping and JSON via browser fallback with deferred revoke', async () => {
    vi.useFakeTimers()
    const entries: TrafficHistoryEntry[] = [
      { date: '2026-11-20', profile: '=CMD("calc")', group: '节点,选择', node: '香港 "01"', direct: false, upload: 12, download: 120 },
      { date: '2026-11-20', profile: '+SUM(A1)', group: '-bad', node: '@evil', direct: false, upload: 5, download: 50 },
    ]
    const { wrapper } = await setup(view({ entries }))

    const blobs: Blob[] = []
    const downloads: string[] = []
    const createSpy = vi.spyOn(URL, 'createObjectURL').mockImplementation((blob: Blob | MediaSource) => {
      blobs.push(blob as Blob)
      return `blob:mock-${blobs.length}`
    })
    const revokeSpy = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => undefined)
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
      downloads.push(this.download)
    })

    try {
      await menu('traffic-export-csv')
      expect(blobs).toHaveLength(1)
      expect(downloads[0]).toBe('billow-traffic-2026-11-20.csv')
      // Revocation is deferred so browser downloads do not race the blob URL.
      expect(revokeSpy).not.toHaveBeenCalled()
      await vi.advanceTimersByTimeAsync(1000)
      expect(revokeSpy).toHaveBeenCalledWith('blob:mock-1')
      const csvText = await blobs[0]!.text()
      expect(csvText.startsWith('\uFEFFdate,profile,group,node,direct,download,upload,total')).toBe(true)
      // Formula prefixes and CSV delimiters/quotes must be safely escaped.
      expect(csvText).toContain('"\'=CMD(""calc"")","节点,选择","香港 ""01""",false,120,12,132')
      expect(csvText).toContain("'+SUM(A1),'-bad,'@evil,false,50,5,55")

      await menu('traffic-export-json')
      expect(blobs).toHaveLength(2)
      expect(downloads[1]).toBe('billow-traffic-2026-11-20.json')
      expect(revokeSpy).not.toHaveBeenCalledWith('blob:mock-2')
      // Unmounting flushes pending deferred revocations immediately without leaking timers.
      wrapper.unmount()
      expect(revokeSpy).toHaveBeenCalledWith('blob:mock-2')
      const parsed = JSON.parse(await blobs[1]!.text())
      expect(parsed.from).toBe('2026-11-20')
      expect(parsed.to).toBe('2026-11-20')
      expect(parsed.totals).toEqual({ download: 170, upload: 17, total: 187 })
      expect(parsed.entries).toHaveLength(2)
    } finally {
      createSpy.mockRestore()
      revokeSpy.mockRestore()
      clickSpy.mockRestore()
    }
  })
})

describe('TrafficStatsDialog browsing and drill-down (R1-R3)', () => {
  async function setupDemo(traffic: 'history' | 'busy' = 'history', change: (backend: Backend) => void = () => undefined) {
    const backend = createDemoBackend({ traffic })
    change(backend)
    const store = createStore(backend)
    store.app.value = await backend.appInfo()
    store.openTrafficStats()
    const Harness = defineComponent({
      setup() {
        provide(STORE, store)
        return () => h('div', { class: 'main' }, store.trafficStatsOpen.value ? h(TrafficStatsDialog) : undefined)
      },
    })
    const wrapper = mount(Harness, { attachTo: document.body })
    await flushPromises()
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    return { store, backend }
  }
  const text = (testid: string) => find(`[data-testid="${testid}"]`).textContent!.trim()
  const has = (testid: string) => document.querySelector(`[data-testid="${testid}"]`) !== null
  const bar = (key: string) => find<HTMLButtonElement>(`[data-slot="${key}"]`)

  it('keeps the old period on screen when the next one fails, and retries', async () => {
    let failing = false
    await setupDemo('history', (backend) => {
      const read = backend.trafficHistory
      backend.trafficHistory = async (...args) => {
        if (failing) throw new Error('磁盘忙')
        return read(...args)
      }
    })
    const total = text('traffic-total-all')
    failing = true
    await click('traffic-prev')
    expect(text('traffic-error')).toContain('磁盘忙')
    expect(text('traffic-error')).toContain('仍显示今天的内容')
    expect(text('traffic-total-all')).toBe(total)
    failing = false
    await click('traffic-retry')
    expect(has('traffic-error')).toBe(false)
    expect(text('traffic-period-title')).toBe('昨天')
    expect(text('traffic-total-all')).not.toBe(total)
  })

  it('refreshes the running period without losing the selection, and rolls over at midnight', async () => {
    vi.useFakeTimers({ now: new Date(2026, 10, 20, 23, 59, 30) })
    const reads = vi.fn()
    const { store } = await setupDemo('history', (backend) => {
      const read = backend.trafficHistory
      backend.trafficHistory = async (...args) => {
        reads(...args)
        return read(...args)
      }
    })
    const scroller = find('.main')
    scroller.scrollTop = 120
    bar('9').click()
    await flushPromises()
    reads.mockClear()
    await vi.advanceTimersByTimeAsync(10_000)
    expect(reads).toHaveBeenCalledWith('today', null, null)
    expect(text('traffic-scope')).toBe('09:00 – 10:00')
    expect(scroller.scrollTop).toBe(120)

    await vi.advanceTimersByTimeAsync(30_000)
    expect(store.trafficStats.value?.today).toBe('2026-11-21')
    expect(text('traffic-period-title')).toBe('今天')
    expect(document.querySelector('.traffic-period')!.textContent).toContain('11月21日')
    expect(has('traffic-empty')).toBe(true)

    // A finished period is left alone.
    await click('traffic-prev')
    reads.mockClear()
    await vi.advanceTimersByTimeAsync(30_000)
    expect(reads).not.toHaveBeenCalled()
  })
})

import { DOMWrapper, flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import DiagnosticsView from '../views/DiagnosticsView.vue'

const cleanups: (() => void)[] = []
const body = () => new DOMWrapper(document.body)
const click = async (id: string) => {
  await body().get(`[data-testid="${id}"]`).trigger('click')
  await flushPromises()
}

const check = (id: string) => body().get(`[data-check="${id}"]`)

function setup() {
  const backend = createDemoBackend()
  const store = createStore(backend)
  cleanups.push(() => store.stop())
  store.snapshot.value = {
    ...store.snapshot.value, kernel_running: true, connected: true, connection_total: 7, system_proxy: true, mode: 'rule',
    logs: [{ message: '/home/secret/client', time_ms: 0, level: 'error' }],
  }
  /** The panel is what Diagnostics opens with. */
  const mountTools = async () => {
    const wrapper = mount(DiagnosticsView, {
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => wrapper.unmount())
    await vi.dynamicImportSettled()
    await flushPromises()
    return wrapper
  }
  return { backend, store, mountTools }
}

afterEach(() => {
  cleanups.splice(0).reverse().forEach((cleanup) => cleanup())
  document.body.innerHTML = ''
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('guided connection checks', () => {

  it('does not probe on open, identifies hidden records and clears the search for Connections', async () => {
    const { store, backend, mountTools } = setup()
    const dns = vi.spyOn(backend, 'dnsQuery')
    const service = vi.spyOn(backend, 'serviceProbe')
    const exit = vi.spyOn(backend, 'exitIp')
    store.diagnosticTarget.value = { kind: 'connection-search', query: 'private.test' }
    await mountTools()
    // Nothing is claimed before the first run: one address and one button.
    expect(body().find('[data-testid="trouble-conclusion"]').exists()).toBe(false)
    expect(body().find('[data-check]').exists()).toBe(false)
    expect([dns, service, exit].every((spy) => !spy.mock.calls.length)).toBe(true)
    await click('trouble-start')
    expect(check('records').text()).toContain('筛选或暂停')
    expect(check('kernel').attributes('data-status')).toBe('ok')
    await click('trouble-connections')
    expect(store.diagnosticTarget.value).toBeNull()
    expect(store.isAt('connections')).toBe(true)
  })

  it('finishes every check with one click, summarizes it, copies no details and keeps it across a page jump', async () => {
    const { store, backend, mountTools } = setup()
    const copy = vi.spyOn(store, 'copyText').mockResolvedValue(true)
    const dns = vi.spyOn(backend, 'dnsQuery').mockRejectedValue(new Error('https://secret.test/?token=private'))
    vi.spyOn(backend, 'exitIp').mockResolvedValue({ ip: '192.0.2.7', region: '', isp: '', service: '', time_ms: 0 })
    const service = vi.spyOn(backend, 'serviceProbe').mockResolvedValue([
      { id: 'a', name: 'A', status: 'available', reason: null, region: null, elapsed_ms: 3 },
      { id: 'b', name: 'B', status: 'restricted', reason: 'secret', region: null, elapsed_ms: 5 },
    ])
    const before = store.snapshot.value
    const tools = await mountTools()
    await click('trouble-start')
    expect(dns).toHaveBeenCalledWith('example.com', 'A')
    expect(service).toHaveBeenCalledWith(null, null, expect.any(Number))
    expect(check('dns').attributes('data-status')).toBe('fail')
    expect(check('exit').text()).toContain('192.0.2.7')
    expect(check('services').text()).toContain('1/2 项受限或不可用：B')
    expect(body().get('[data-testid="trouble-conclusion"]').text()).toContain('DNS 设置')
    // Problems come first and each row has at most one action.
    const rows = body().findAll('[data-check]')
    expect(rows.slice(0, 2).map((row) => row.attributes('data-status'))).toEqual(['fail', 'warn'])
    expect(rows.every((row) => row.findAll('button').length <= 1)).toBe(true)

    await click('trouble-more')
    await click('trouble-copy')
    const summary = copy.mock.calls[0]![0]
    expect(summary).toContain('7 个活动连接')
    expect(summary).toContain('DNS 查询失败')
    expect(summary).not.toMatch(/secret|192\.0|private|token|\/home/)
    expect(store.snapshot.value).toBe(before)

    await click('trouble-dns')
    expect(store.page.value).toBe('settings')
    tools.unmount()
    cleanups.pop()
    await mountTools()
    expect(check('services').text()).toContain('B')
    expect(check('dns').text()).toContain('DNS 查询失败')
  })
})

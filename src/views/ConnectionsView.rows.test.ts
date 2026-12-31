import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import type { ConnectionRow } from '../lib/types'
import ConnectionsView from './ConnectionsView.vue'
import RulesView from './RulesView.vue'

const cleanups: (() => void)[] = []

/** Pick one of the ready-made rules, one level down in the row menu. */
async function pickQuickRule(id: string) {
  const item = (name: string) => document.querySelector<HTMLElement>(`[data-testid="context-menu"] [data-menu-item="${name}"]`)
  item('quick-rules')?.click()
  await flushPromises()
  item(id)!.click()
}

afterEach(() => {
  cleanups.splice(0).forEach((stop) => stop())
  document.body.innerHTML = ''
  localStorage.clear()
  vi.restoreAllMocks()
})

/**
 * `store.start()` polls the demo backend a second later. On a busy machine that lands
 * mid-test and replaces the fixture with the demo's own connections, so polls must
 * return the snapshot the test set up.
 */
function pollFixture(backend: ReturnType<typeof createDemoBackend>, store: ReturnType<typeof createStore>) {
  vi.spyOn(backend, 'state').mockImplementation(async () => store.snapshot.value)
}

/** One start for every row: read per row, two of them can straddle a millisecond and swap places in the time order. */
const STARTED = Date.now() - 10_000

function makeConn(id: string, host: string, process = 'curl'): ConnectionRow {
  return {
    id,
    host,
    destination: '93.184.215.14:443',
    source: '127.0.0.1:54321',
    network: 'tcp',
    conn_type: 'HTTP Connect',
    process,
    rule: 'Match',
    rule_payload: '',
    chains: ['香港 01', '节点选择'],
    outbound: '香港 01',
    upload: 1200,
    download: 34000,
    start: new Date(STARTED).toISOString(),
  }
}

describe('Connection summaries and folded paths', () => {
  async function mountRows(connections: ConnectionRow[], total = connections.length) {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      connections,
      connection_total: total,
    }
    pollFixture(backend, store)
    const wrapper = mount(ConnectionsView, {
      attachTo: document.body,
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()
    return { wrapper, store }
  }

  it('names only the exit in a row, and the whole path, app and rule in the details', async () => {
    const { wrapper, store } = await mountRows([
      { ...makeConn('a', 'api.example.com', 'C:\\Apps\\chrome.exe'), rule: 'DomainSuffix', rule_payload: 'example.com' },
    ])
    const chain = wrapper.get('[data-testid="chain-path"]')
    expect(chain.text()).toBe('香港 01')
    expect(chain.attributes('aria-expanded')).toBeUndefined()

    await wrapper.get('[data-connection-id="a"]').trigger('keydown', { key: 'Enter' })
    await flushPromises()
    const inspector = document.querySelector('[data-testid="connection-inspector"]')!
    const steps = [...inspector.querySelectorAll('.detail-step-value')].map((step) => step.textContent!.replace(/\s+/g, ' ').trim())
    expect(steps[0]).toBe('chrome.exe')
    expect(steps[1]).toBe('域名属于 example.com')
    expect([...inspector.querySelectorAll('[data-testid="detail-chain"] .chain-step-name')].map((hop) => hop.textContent)).toEqual(['节点选择', '香港 01'])

    // The second click from the list opens the new-rule form, filled in from this connection.
    document.querySelector<HTMLElement>('[data-testid="new-conn-rule"]')!.click()
    await flushPromises()
    expect(store.page.value).toBe('rules')
    expect(store.tabs.rules).toBe('custom')
    expect(store.rulesActionRequest.value).toMatchObject({ prefill: { rule_type: 'DOMAIN-SUFFIX', value: 'api.example.com', policy: 'DIRECT' } })
  })

  describe('a connection that matched a custom rule (R10)', () => {
    const saved = {
      id: 'vr7', enabled: true, scope: { kind: 'global' as const }, rule_type: 'DOMAIN-SUFFIX' as const,
      value: 'example.com', policy: '节点选择', no_resolve: false, note: '', position: 'prepend' as const,
    }
    const open = async (rules = [saved]) => {
      const mounted = await mountRows([
        { ...makeConn('a', 'api.example.com'), rule: 'DomainSuffix', rule_payload: 'example.com' },
        makeConn('b', 'other.test'),
      ])
      const { wrapper, store } = mounted
      store.snapshot.value = { ...store.snapshot.value, visual_rules: { next_id: 8, rules } }
      const match = vi.spyOn(store.backend, 'matchCustomRule').mockImplementation(async (hit) => (hit.rule_payload === 'example.com' ? 'vr7' : null))
      await wrapper.get('[data-connection-id="a"]').trigger('click')
      await flushPromises()
      return { ...mounted, match }
    }
    const main = () => document.querySelector<HTMLElement>('[data-testid="connection-inspector"] .btn.primary, .modal .btn.primary, .detail-panel .btn.primary')!

    it('edits that rule with the main button, while other connections still start a new one', async () => {
      const { wrapper, store, match } = await open()
      expect(match).toHaveBeenCalledWith({ rule: 'DomainSuffix', rule_payload: 'example.com', policy: '节点选择' })
      expect(main().textContent).toBe('编辑规则')
      // Another rule for the same site is still one menu away.
      document.querySelector<HTMLElement>('[data-testid="conn-detail-actions"]')!.click()
      await flushPromises()
      expect(document.querySelector('[data-testid="context-menu"] [data-menu-item="new-rule"]')).not.toBeNull()
      document.querySelector<HTMLElement>('[data-testid="conn-detail-actions"]')!.click()

      await wrapper.get('[data-connection-id="b"]').trigger('click')
      await flushPromises()
      expect(main().textContent).toBe('新建规则')
      await wrapper.get('[data-connection-id="a"]').trigger('click')
      await flushPromises()
      main().click()
      await flushPromises()
      expect(store.isAt('rules')).toBe(false)
      expect(store.tabs.rules).toBe('custom')
      expect(store.rulesActionRequest.value).toMatchObject({ tab: 'custom', editRuleId: 'vr7' })
    })
  })

  it('stays windowed, searchable and sortable with 10,000 connections', async () => {
    const rows = Array.from({ length: 10_000 }, (_, i) => ({ ...makeConn(`n${i}`, `host-${i}.example.com`), download: i }))
    const { wrapper } = await mountRows(rows)
    const shown = () => wrapper.findAll('[data-testid="connection-row"]')
    expect(shown().length).toBeGreaterThan(5)
    expect(shown().length).toBeLessThan(80)
    expect(shown()[0]!.findAll('td')).toHaveLength(wrapper.findAll('.conn-table th').length)
    // Narrow tables hide columns in CSS; a spacer spanning all of them takes that width from the name again.
    expect(wrapper.findAll('.conn-table .v-spacer td').map((cell) => cell.attributes('colspan'))).toEqual([undefined])
    await wrapper.get('[data-testid="connection-search"]').setValue('host-9876.')
    await flushPromises()
    expect(shown().map((row) => row.attributes('data-connection-id'))).toEqual(['n9876'])
    await wrapper.get('[data-testid="connection-search"]').setValue('')
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await wrapper.get('[data-testid="connection-sort-menu"]').trigger('click')
    await wrapper.get('[data-testid="connection-sort-option-download"]').trigger('click')
    await flushPromises()
    expect(shown()[0]!.attributes('data-connection-id')).toBe('n9999')
  })
})

describe('ConnectionsView quick-add rules, >500 search & export (R1)', () => {

  it('supports mobile row & aggregate card menus, >500 tail search, and CSV/JSON export', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()

    const bigList: ConnectionRow[] = Array.from({ length: 600 }, (_, i) =>
      makeConn(`c-${i}`, i === 599 ? 'tail-599.example.com' : `host-${i}.example.com`, i === 599 ? 'TailApp' : 'Safari'),
    )
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      active_id: 'p1',
      connections: bigList,
      connection_total: 600,
    }
    pollFixture(backend, store)

    const exportSpy = vi.spyOn(backend, 'exportConnections').mockResolvedValue('/tmp/exported.csv')
    const wrapper = mount(ConnectionsView, {
      attachTo: document.body,
      props: { compact: true },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // Search tail item past 500
    await wrapper.get('[data-testid="connection-search"]').setValue('tail-599.example.com')
    await flushPromises()
    expect(wrapper.get('[data-testid="connection-summary"]').text()).toContain('当前筛选 1 / 共 600 条活动连接')
    expect(wrapper.findAll('[data-testid="connection-row"]').length).toBe(1)

    // Export CSV & JSON for filtered view
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="export-connections-csv"]')!.click()
    await flushPromises()
    expect(exportSpy).toHaveBeenCalledTimes(1)
    const [csvName, csvBody] = exportSpy.mock.calls[0]!
    expect(csvName).toMatch(/^billow-connections-active-\d{8}-\d{6}\.csv$/)
    expect(csvBody.startsWith('\uFEFFid,status,host,')).toBe(true)
    expect(csvBody).toContain('tail-599.example.com')
    expect(csvBody).toContain('TailApp')

    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    // Closing the save window is not an export: nothing is announced.
    exportSpy.mockResolvedValueOnce('')
    const announced = store.toasts.value.length
    document.querySelector<HTMLElement>('[data-testid="export-connections-json"]')!.click()
    await flushPromises()
    expect(store.toasts.value).toHaveLength(announced)
    expect(exportSpy).toHaveBeenCalledTimes(2)
    const [jsonName, jsonBody] = exportSpy.mock.calls[1]!
    expect(jsonName).toMatch(/^billow-connections-active-\d{8}-\d{6}\.json$/)
    const parsed = JSON.parse(jsonBody) as Array<{ host: string; process: string; chains: string[] }>
    expect(parsed).toHaveLength(1)
    expect(parsed[0]!.host).toBe('tail-599.example.com')
    expect(parsed[0]!.process).toBe('TailApp')
    expect(parsed[0]!.chains).toEqual(['节点选择', '香港 01'])

    // Mobile aggregate view has action button for quick-add rules
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="connection-view-mode"] [data-value="app"]')!.click()
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="close-conn-filter-sheet"]')!.click()
    await flushPromises()
    await wrapper.get('[data-testid="agg-card-actions"]').trigger('click')
    await flushPromises()
    await pickQuickRule('quick-rule-reject')
    await vi.waitFor(() => {
      expect(
        store.visualRules.value.rules.some((r) => r.rule_type === 'PROCESS-NAME' && r.value === 'TailApp' && r.policy === 'REJECT'),
      ).toBe(true)
    })
  })
})

describe('RulesView enhanced matcher & dual-edition hit counts (R4, R5)', () => {
  it('supports src_ip, network, optional DNS assist with resolution basis, rulesMatcherRequest, and hit sorting', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    await store.connect()
    store.snapshot.value = {
      ...store.snapshot.value,
      running_engine: 'rust',
    }
    pollFixture(backend, store)
    const matchSpy = vi.spyOn(backend, 'matchRule')

    store.openRulesMatcher({ target: 'site.fakeip.test', srcIp: '192.168.1.9', network: 'udp' })
    const wrapper = mount(RulesView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // Consumes rulesMatcherRequest and defaults resolve_dns to false
    expect(wrapper.find('[data-testid="rule-matcher-panel"]').exists()).toBe(true)
    expect(matchSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        target: 'site.fakeip.test',
        src_ip: '192.168.1.9',
        network: 'udp',
        resolve_dns: false,
      }),
    )

    // Enable optional DNS assist and submit -> renders DNS resolution basis and FakeIP fallback tag
    await wrapper.get('[data-testid="rule-match-resolve-dns"]').setValue(true)
    await wrapper.get('[data-testid="rule-match-form"]').trigger('submit')
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="rule-match-dns-basis"]').exists()).toBe(true)
    })
    expect(matchSpy).toHaveBeenLastCalledWith(
      expect.objectContaining({
        target: 'site.fakeip.test',
        resolve_dns: true,
      }),
    )
    expect(wrapper.find('[data-testid="rule-match-fake-ip"]').exists()).toBe(true)

    // Hit count sorting works on Rust edition too
    await vi.waitFor(() => {
      expect(wrapper.find('[data-testid="rule-sort-hits"]').exists()).toBe(true)
    })
    await wrapper.get('[data-testid="rule-sort-hits"]').trigger('click')
    await flushPromises()
    const hits = wrapper.findAll('[data-rule-hit]').map((el) => Number(el.text().replace(/,/g, '')))
    expect(hits.length).toBeGreaterThan(2)
    expect(hits[0]!).toBeGreaterThanOrEqual(hits[1]!)
  })
})

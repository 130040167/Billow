import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import type { ConnectionRow, FullOverridePreview } from '../lib/types'
import ConnectionSpeed from '../components/ConnectionSpeed.vue'
import OverrideLibraryModal from '../components/OverrideLibraryModal.vue'
import VisualRulesModal from '../components/VisualRulesModal.vue'
import LogsView from './LogsView.vue'
import ConnectionsView, { computeConnTableMinWidth, matchesConnectionQuery, parseConnectionQuery } from './ConnectionsView.vue'
import RulesView from './RulesView.vue'

const cleanups: (() => void)[] = []

/** Scope, grouping and the quick filters live behind 筛选, on desktop and phone alike. */
async function openFilters(wrapper: VueWrapper) {
  const toggle = wrapper.get('[data-testid="toggle-conn-filters"]')
  if (toggle.attributes('aria-expanded') !== 'true') await toggle.trigger('click')
  await flushPromises()
}
async function pickFilter(wrapper: VueWrapper, testId: string, value: string) {
  await openFilters(wrapper)
  document.querySelector<HTMLElement>(`[data-testid="${testId}"] [data-value="${value}"]`)!.click()
  await flushPromises()
}
const groupBy = (wrapper: VueWrapper, mode: string) => pickFilter(wrapper, 'connection-view-mode', mode)

/** Pick one of the ready-made rules, one level down in the row menu. */
async function pickQuickRule(id: string) {
  const item = (name: string) => document.querySelector<HTMLElement>(`[data-testid="context-menu"] [data-menu-item="${name}"]`)
  item('quick-rules')?.click()
  await flushPromises()
  item(id)!.click()
}

/** Pick one entry of the ··· menu by test id. */
async function pickMore(wrapper: VueWrapper, testId: string) {
  await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
  await flushPromises()
  document.querySelector<HTMLElement>(`[role="menu"] [data-testid="${testId}"]`)!.click()
  await flushPromises()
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

// The desktop connection tables are virtualized at a fixed pitch. If live content
// (stacked ↓/↑ speeds) can grow a row past it, scrollHeight changes on every poll
// and the list jumps while the user scrolls.
describe('ConnectionsView desktop row pitch', () => {
  const source = readFileSync(join(__dirname, 'ConnectionsView.vue'), 'utf8')

  it('pins every data row and cell to the density row height the script uses', () => {
    const row = /\.conn-table tbody tr:not\(\.v-spacer\) \{([^}]*)\}/.exec(source)?.[1] ?? ''
    const cell = /\.conn-table tbody tr:not\(\.v-spacer\) > td \{([^}]*)\}/.exec(source)?.[1] ?? ''
    expect(source).toContain('const tableRow = () => densityRows.value.connection')
    expect(row).toContain('height: var(--conn-row-h)')
    expect(cell).toContain('height: var(--conn-row-h)')
    expect(cell).toContain('max-height: var(--conn-row-h)')
    expect(cell).toMatch(/padding-top: 0/)
    expect(cell).toMatch(/padding-bottom: 0/)
  })

  it('shows one combined speed on one line, with both directions in its description', () => {
    const both = mount(ConnectionSpeed, { props: { down: 2048, up: 1024 } })
    expect(both.text()).toBe('3.00 KB/s')
    expect(both.attributes('aria-label')).toBe('下载 2.00 KB/s · 上传 1.00 KB/s')
    expect(mount(ConnectionSpeed, { props: { down: 0, up: 0 } }).text()).toBe('—')
  })

  it('pins aggregate cards to the virtual AGG_CARD_ROW height', () => {
    const aggPitch = Number(/const AGG_CARD_ROW = (\d+)/.exec(source)?.[1])
    expect(aggPitch).toBe(62)
    const card = /\.conn-list \.conn\.conn-agg-card \{([^}]*)\}/.exec(source)?.[1] ?? ''
    expect(card).toContain(`height: ${aggPitch}px`)
    expect(card).toContain(`min-height: ${aggPitch}px`)
    expect(card).toContain('overflow: hidden')
  })
})

describe('tool view virtualization pitch & layout alignment', () => {
  const rulesCss = readFileSync(join(__dirname, '../styles/views/rules.css'), 'utf8')
  const settingsCss = readFileSync(join(__dirname, '../styles/views/settings.css'), 'utf8')
  const rulesSource = readFileSync(join(__dirname, 'RulesView.vue'), 'utf8')
  const appsSource = readFileSync(join(__dirname, 'AppsView.vue'), 'utf8')
  const resourcesSource = readFileSync(join(__dirname, 'ResourcesView.vue'), 'utf8')
  const overrideSource = readFileSync(join(__dirname, '../components/OverrideLibraryModal.vue'), 'utf8')

  it('aligns RulesView desktop ROW_HEIGHT (density) and AppsView APP_ROW (72px) with their stylesheets', () => {
    expect(rulesSource).toContain('const ROW_HEIGHT = computed(() => (props.compact ? 76 : densityRows.value.rule))')
    expect(rulesCss).toMatch(/\.compact \.rule-row\s*\{[^}]*min-height:\s*76px;/)
    expect(rulesCss).toMatch(/\.rule-row\s*\{[^}]*height:\s*var\(--rule-row-h\);/)
    expect(appsSource).toMatch(/const APP_ROW = 72\b/)
    expect(settingsCss).toMatch(/\.app-row\s*\{[^}]*height:\s*72px;/)
  })

  it('removes the artificial 52vh nested scroll box from ResourcesView & rules.css and unifies .diff-line grid layout', () => {
    expect(rulesCss).not.toContain('52vh')
    expect(resourcesSource).not.toContain('52vh')
    expect(overrideSource).toMatch(/\.diff-line\s*\{[^}]*display:\s*grid;[^}]*grid-template-columns:\s*18px minmax\(0, 1fr\);/)
  })
})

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

  it('shows incomplete results in both views and distinguishes a missing list from zero traffic', async () => {
    const { wrapper, store } = await mountRows([makeConn('partial', 'example.com')], 23)
    expect(wrapper.get('[data-testid="connection-slice-notice"]').text()).toContain('前 1 条连接，共 23 条')
    await groupBy(wrapper, 'app')
    expect(wrapper.get('[data-testid="aggregate-slice-notice"]').text()).toContain('23')
    store.snapshot.value = { ...store.snapshot.value, connections: [] }
    await flushPromises()
    expect(wrapper.text()).toContain('内核未返回连接明细')
    expect(wrapper.text()).not.toContain('没有当前连接')
    store.snapshot.value = { ...store.snapshot.value, connections_error: '请求超时' }
    await flushPromises()
    expect(wrapper.text()).toContain('请求超时')
    expect(wrapper.text()).not.toContain('内核未返回连接明细')
  })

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

    it.each([
      ['deleted', []],
      ['changed', [{ ...saved, value: 'example.org' }]],
    ])('starts a new rule and says why when it was %s meanwhile', async (_case, rules) => {
      const { store } = await open()
      store.snapshot.value = { ...store.snapshot.value, visual_rules: { next_id: 8, rules } }
      main().click()
      await flushPromises()
      expect(store.rulesActionRequest.value).toMatchObject({ editRuleId: null, prefill: { value: 'api.example.com' } })
      expect(store.toasts.value.map((toast) => toast.text)).toContain('原来的自定义规则已被删除或修改，请新建规则')
    })
  })

  it('looks up the logs of a connection by its domain', async () => {
    const { wrapper, store } = await mountRows([makeConn('a', 'api.example.com')])
    await wrapper.get('[data-connection-id="a"]').trigger('click')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="find-conn-logs"]')!.click()
    await flushPromises()
    expect(store.isAt('logs')).toBe(true)
  })

  it('says why a connection is not in the logs when the kernel level leaves connections out', async () => {
    const { store } = await mountRows([makeConn('a', 'api.example.com')])
    const setLevel = vi.spyOn(store, 'setRuntimeLogLevel').mockResolvedValue(undefined as never)
    const state = store.snapshot.value
    store.snapshot.value = { ...state, logs: [{ time_ms: 1, level: 'warning', message: 'dial error' }], settings: { ...state.settings, log_level: 'warning' } }
    store.openLogSearch('api.example.com')
    const logs = mount(LogsView, { attachTo: document.body, global: { provide: { [STORE]: store } } })
    cleanups.push(() => logs.unmount())
    await flushPromises()
    expect(logs.get('[data-testid="logs-info-empty"]').text()).toContain('内核输出级别为「警告」')
    await logs.get('[data-testid="logs-enable-info"]').trigger('click')
    expect(setLevel).toHaveBeenCalledWith('info')

    store.snapshot.value = { ...store.snapshot.value, settings: { ...state.settings, log_level: 'info' } }
    await flushPromises()
    expect(logs.find('[data-testid="logs-info-empty"]').exists()).toBe(false)
    expect(logs.text()).toContain('没有匹配的日志')
  })

  it('reads local-network and incomplete rules sensibly', async () => {
    const { wrapper } = await mountRows([
      { ...makeConn('lan', '192.168.1.2'), rule: 'GeoIP', rule_payload: 'LAN' },
      { ...makeConn('bare', 'b.example.com'), rule: 'RuleSet', rule_payload: '' },
    ])
    const sentence = async (id: string) => {
      await wrapper.get(`[data-connection-id="${id}"]`).trigger('click')
      await flushPromises()
      return document.querySelectorAll('[data-testid="connection-inspector"] .detail-step-value')[1]!.textContent!.trim()
    }
    expect(await sentence('lan')).toBe('目标是局域网地址')
    expect(await sentence('bare')).toBe('RULE-SET')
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
  it('supports quick-add rules from desktop/mobile rows and aggregate views with duplicate protection', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    const customConnections = [
      makeConn('c1', 'api.openai.com', 'Cursor'),
      // The table sorts newest first. Target the host by id even when it moves.
      { ...makeConn('c2', 'cdn.example.net', 'Chrome'), start: new Date(STARTED + 1).toISOString() },
    ]
    const origAddVisualRule = backend.addVisualRule.bind(backend)
    vi.spyOn(backend, 'addVisualRule').mockImplementation(async (rule, prepend) => {
      const next = await origAddVisualRule(rule, prepend)
      return {
        ...next,
        connected: true,
        kernel_running: true,
        active_id: 'p1',
        connections: customConnections,
        connection_total: customConnections.length,
      }
    })
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      active_id: 'p1',
      node_catalog: [
        {
          name: '节点选择',
          kind: 'manual',
          group_type: 'select',
          now: '香港 01',
          sort: 'default',
          icon: null,
          nodes: [{ name: '香港 01', delay_ms: 40, failed: false, selected: true, node_type: 'vless', tags: [] }],
        },
        {
          name: '流媒体',
          kind: 'manual',
          group_type: 'select',
          now: '香港 01',
          sort: 'default',
          icon: null,
          nodes: [{ name: '香港 01', delay_ms: 40, failed: false, selected: true, node_type: 'vless', tags: [] }],
        },
      ],
      connections: customConnections,
      connection_total: customConnections.length,
    }
    pollFixture(backend, store)

    const wrapper = mount(ConnectionsView, {
      attachTo: document.body,
      props: { compact: false },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    // Desktop row right-click -> quick-add REJECT writes visual rule in place
    await wrapper.get('[data-connection-id="c1"]').trigger('contextmenu')
    await flushPromises()
    await pickQuickRule('quick-rule-reject')
    await vi.waitFor(() => {
      expect(store.visualRules.value.rules.some((r) => r.value === 'openai.com' && r.policy === 'REJECT')).toBe(true)
    })

    // Duplicate rule shows clear feedback without creating a duplicate entry
    const countAfterFirst = store.visualRules.value.rules.length
    await wrapper.get('[data-connection-id="c1"]').trigger('contextmenu')
    await flushPromises()
    await pickQuickRule('quick-rule-reject')
    await flushPromises()
    expect(store.visualRules.value.rules.length).toBe(countAfterFirst)
    const repeated = store.toasts.value.find((t) => t.text.includes('规则已存在，未重复添加'))!
    expect(repeated.action?.label).toBe('编辑已有规则')
    // A rule for every profile covers the one that would be added for this profile only.
    const added = store.visualRules.value.rules.find((r) => r.value === 'openai.com')!
    expect(added.scope.kind).toBe('profile')
    store.snapshot.value = {
      ...store.snapshot.value,
      visual_rules: { ...store.visualRules.value, rules: store.visualRules.value.rules.map((r) => (r.id === added.id ? { ...r, scope: { kind: 'global' } } : r)) },
    }
    await wrapper.get('[data-connection-id="c1"]').trigger('contextmenu')
    await flushPromises()
    await pickQuickRule('quick-rule-direct')
    await flushPromises()
    expect(store.visualRules.value.rules.length).toBe(countAfterFirst)
    const openRules = vi.spyOn(store, 'openRulesAction').mockImplementation(() => {})
    store.toasts.value.find((t) => t.text.includes('规则已存在'))!.action!.onClick()
    // The store's own reference is used by the page as well.
    expect(openRules.mock.calls[0]?.[1]).toEqual({ editRuleId: added.id })
    openRules.mockRestore()

    // Desktop row right-click -> quick-add via proxy group opens picker when multiple groups exist
    await wrapper.get('[data-connection-id="c2"]').trigger('contextmenu')
    await flushPromises()
    await pickQuickRule('quick-rule-proxy')
    await flushPromises()
    expect(document.querySelector('[data-testid="quick-rule-group-modal"]')).not.toBeNull()
    document.querySelector<HTMLButtonElement>('[data-testid="quick-rule-pick-流媒体"]')!.click()
    await vi.waitFor(() => {
      expect(store.visualRules.value.rules.some((r) => r.value === 'example.net' && r.policy === '流媒体')).toBe(true)
    })

    // Switch to 按应用 aggregate view and quick-add PROCESS-NAME DIRECT via context menu
    await groupBy(wrapper, 'app')
    await flushPromises()
    await wrapper.findAll('[data-testid="connection-aggregate-row"]')[0]!.trigger('contextmenu')
    await flushPromises()
    await pickQuickRule('quick-rule-direct')
    await vi.waitFor(() => {
      expect(
        store.visualRules.value.rules.some((r) => r.rule_type === 'PROCESS-NAME' && r.policy === 'DIRECT'),
      ).toBe(true)
    })
  })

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
    document.querySelector<HTMLElement>('[data-testid="export-connections-json"]')!.click()
    await flushPromises()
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

describe('ConnectionsView text-only list (R5)', () => {
  async function mountConnections(rows: ConnectionRow[], compact = false) {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      connections: rows,
      connection_total: rows.length,
    }
    pollFixture(backend, store)
    const wrapper = mount(ConnectionsView, {
      attachTo: document.body,
      props: { compact },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()
    return { wrapper, store }
  }
  const traffic = () => [
    { ...makeConn('a', 'a.example'), download: 2_000, upload: 30 },
    { ...makeConn('b', 'b.example'), download: 1_000, upload: 90, chains: ['DIRECT'], outbound: 'DIRECT' },
    { ...makeConn('c', 'c.example'), download: 3_000, upload: 60, chains: ['REJECT'], outbound: 'REJECT' },
  ]
  type Page = Awaited<ReturnType<typeof mountConnections>>['wrapper']
  const ids = (wrapper: Page) => wrapper.findAll('[data-testid="connection-row"]').map((row) => row.attributes('data-connection-id'))
  async function sortBy(wrapper: Page, key: string) {
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await wrapper.get('[data-testid="connection-sort-menu"]').trigger('click')
    await wrapper.get(`[data-testid="connection-sort-option-${key}"]`).trigger('click')
    await flushPromises()
  }

  const headers = (wrapper: Page) => wrapper.findAll('.conn-table th').map((th) => th.text()).filter(Boolean)

  it('starts with site and app, node, speed and duration, and keeps a table someone already arranged (R5)', async () => {
    const fresh = await mountConnections(traffic())
    expect(headers(fresh.wrapper)).toEqual(['网站与应用', '节点', '速度', '时长'])
    expect(fresh.wrapper.get('[data-connection-id="a"] .cell-host-process').text()).toBe('curl')
    // The protocol is a detail.
    expect(fresh.wrapper.get('[data-connection-id="a"]').text()).not.toContain('TCP')
    await fresh.wrapper.get('[data-connection-id="a"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('.conn-detail-grid')!.textContent).toContain('TCP')
    fresh.wrapper.unmount()

    const saved = { process: true, rule: false, chain: false, endpoints: false, network: true, download: true, upload: false, speed: true, time: false }
    localStorage.setItem('billow:conn-visible-cols', JSON.stringify(saved))
    const kept = await mountConnections(traffic())
    expect(headers(kept.wrapper)).toEqual(['网站', '应用', '协议类型', '下载', '速度'])
    expect(kept.wrapper.find('.cell-host-process').exists()).toBe(true)
    expect(JSON.parse(localStorage.getItem('billow:conn-visible-cols')!)).toEqual(saved)
  })

  it('sorts by optional columns from their headers and picks columns from ··· (R5)', async () => {
    localStorage.setItem('billow:conn-visible-cols', JSON.stringify({ download: true, upload: true }))
    const { wrapper } = await mountConnections(traffic())
    expect(wrapper.find('.conn-table .tag, .conn-table .outbound-pill').exists()).toBe(false)
    expect(wrapper.findAll('[data-testid="conn-cell-download"]')).toHaveLength(3)
    expect(wrapper.findAll('[data-testid="conn-cell-upload"]')).toHaveLength(3)

    // Direct header sort on download & upload
    await wrapper.get('[data-testid="col-sort-download"]').trigger('click')
    expect(ids(wrapper)).toEqual(['c', 'a', 'b'])
    await wrapper.get('[data-testid="col-sort-download"]').trigger('click')
    expect(ids(wrapper)).toEqual(['b', 'a', 'c'])
    await wrapper.get('[data-testid="col-sort-upload"]').trigger('click')
    expect(ids(wrapper)).toEqual(['b', 'c', 'a'])
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    expect(wrapper.get('[data-testid="connection-sort-menu"] .menu-badge').text()).toBe('累计上传 ↓')
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')

    // Column visibility picker toggles columns and persists preference
    await pickMore(wrapper, 'conn-columns-toggle')
    expect(wrapper.find('[data-testid="conn-columns-popover"]').exists()).toBe(true)
    await wrapper.get('[data-testid="conn-col-toggle-upload"]').setValue(false)
    await wrapper.get('[data-testid="conn-col-toggle-endpoints"]').setValue(true)
    await flushPromises()
    const headersAfter = headers(wrapper)
    expect(headersAfter).not.toContain('上传')
    expect(headersAfter).toContain('源/目标 IP')
    expect(JSON.parse(localStorage.getItem('billow:conn-visible-cols') || '{}')).toMatchObject({
      upload: false,
      endpoints: true,
    })

    // Reset visible columns restores defaults
    await wrapper.get('[data-testid="conn-cols-reset-visible"]').trigger('click')
    await flushPromises()
    expect(headers(wrapper)).toEqual(['网站与应用', '节点', '速度', '时长'])
    await wrapper.get('[data-testid="conn-columns-popover"]').trigger('keydown', { key: 'Escape' })
    expect(wrapper.find('[data-testid="conn-columns-popover"]').exists()).toBe(false)
    expect(document.activeElement).toBe(wrapper.get('[data-testid="page-toolbar-more"]').element)

    await wrapper.get('[data-connection-id="c"]').trigger('click')
    await flushPromises()
    const stats = document.querySelector('[data-testid="detail-stats"]')!.textContent
    expect(stats).toContain('下载')
    expect(stats).toContain('上传')

    await groupBy(wrapper, 'app')
    expect(wrapper.find('[data-testid="agg-sort-download"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="agg-sort-upload"]').exists()).toBe(true)
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    expect(wrapper.find('[data-testid="connection-sort-menu"]').exists()).toBe(false)
  })

  it.each([['desktop', false], ['phone', true]])('combines state and outbound, counts the outbound filter and resets it on %s', async (_label, compact) => {
    const { wrapper, store } = await mountConnections(traffic(), compact)
    store.closedConnections.value = traffic().map((row) => ({ ...row, id: `old-${row.id}`, closed_at_ms: Date.now() }))
    await flushPromises()
    // Nothing but the search and 筛选 until it is opened.
    expect(document.querySelectorAll('[role="radiogroup"]')).toHaveLength(0)
    const showClosed = () => pickFilter(wrapper, 'connection-tab', 'closed')
    const pickRoute = async (route: string) => {
      document.querySelector<HTMLElement>(`[data-testid="conn-filter-drawer"] [data-testid="connection-route-filter"] [data-value="${route}"]`)!.click()
      await flushPromises()
    }
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    for (const [route, id] of [['direct', 'b'], ['proxy', 'a'], ['reject', 'c']]) {
      await pickRoute(route!)
      expect(ids(wrapper), route).toEqual([id])
    }
    expect(wrapper.get('[data-testid="conn-quick-filter-badge"]').text()).toBe('1')
    // Closing the panel leaves a visible, removable label; the choice survives a state change.
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="conn-active-chip-route"]').text()).toBe('拦截')
    await showClosed()
    expect(ids(wrapper)).toEqual(['old-c'])
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-testid="conn-quick-filter-badge"]').text()).toBe('2')
    await wrapper.get('[data-testid="conn-active-chip-route"]').trigger('click')
    expect(ids(wrapper)).toHaveLength(3)
    // Looking at closed connections is marked like any other filter, and removed the same way.
    await wrapper.get('[data-testid="conn-active-chip-scope"]').trigger('click')
    expect(ids(wrapper)).toHaveLength(3)
    expect(ids(wrapper)).not.toContain('old-a')
    expect(wrapper.find('[data-testid="conn-quick-filter-badge"]').exists()).toBe(false)

    await openFilters(wrapper)
    await pickRoute('direct')
    document.querySelector<HTMLElement>('[data-testid="reset-conn-quick-filters"]')!.click()
    await flushPromises()
    expect(ids(wrapper)).toHaveLength(3)
  })

  it('reveals the row close button on hover or focus and always without a hover pointer', () => {
    const css = readFileSync(`${process.cwd()}/src/styles/views/activity.css`, 'utf8')
    expect(css).toMatch(/\.conn-table \.conn-close \{\s*opacity: 0;/)
    for (const state of ['.conn-close.armed', 'tr:hover .conn-close', 'tr:focus-within .conn-close', '.conn-close:focus-visible']) {
      expect(css, state).toContain(`.shell:not(.compact) .conn-table ${state}`)
    }
    expect(css).toMatch(/@media \(hover: none\) \{\s*\.shell:not\(\.compact\) \.conn-table \.conn-close \{\s*opacity: 1;/)
  })

  it('sorts phone cards, grouped ones included, from ···', async () => {
    const { wrapper } = await mountConnections(traffic(), true)
    await sortBy(wrapper, 'upload')
    expect(ids(wrapper)).toEqual(['b', 'c', 'a'])
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="connection-view-mode"] [data-value="domain"]')!.click()
    await flushPromises()
    await sortBy(wrapper, 'upload')
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    expect(wrapper.get('[data-testid="connection-sort-menu"] .menu-badge').text()).toBe('累计上传 ↓')
  })

  it('keeps saved column widths including download and upload columns (R5)', async () => {
    localStorage.setItem('billow:cols:connections', JSON.stringify({ host: 300, process: 100, rule: 140, chain: 180, speed: 100, download: 170, upload: 160, time: 60 }))
    const { wrapper } = await mountConnections(traffic())
    const cols = wrapper.findAll('.conn-table colgroup col')
    expect(cols).toHaveLength(wrapper.findAll('.conn-table th').length)
    expect(cols.map((col) => (col.element as HTMLElement).style.width)).toEqual(['300px', '100px', '140px', '180px', '170px', '160px', '100px', '60px', '36px'])
    expect(wrapper.get('.conn-table table').attributes('style')).toContain('--conn-table-w: 1246px')
  })

  it('shows the session totals above the list with the speed in ···, names a pause beside them, and keeps one menu per phone row (R5)', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    store.snapshot.value = {
      ...store.snapshot.value,
      connected: true,
      kernel_running: true,
      connections: traffic(),
      connection_total: 3,
      download: 2048,
      upload: 512,
      download_total: 1048576,
      upload_total: 262144,
    }
    pollFixture(backend, store)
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

    // A plain live list has only this session's totals above it.
    expect(wrapper.get('[data-testid="conn-session-summary"]').text().replace(/\s+/g, ' ')).toBe('本次流量 ↓下载 1.00 MB↑上传 256 KB')
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-menu-info="download"]')).toBeNull()
    expect(document.querySelector('[role="menu"]')!.parentElement!.textContent).toContain('2.00 KB/s')
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')

    await wrapper.get('[data-testid="pause-connections"]').trigger('click')
    expect(wrapper.get('[data-testid="connections-paused-bar"]').text()).toContain('列表已暂停于')
    await wrapper.get('[data-testid="pause-connections"]').trigger('click')
    expect(wrapper.find('[data-testid="connections-paused-bar"]').exists()).toBe(false)

    // Mobile card keeps only a single action menu trigger in top-right (no competing close button)
    const firstCard = wrapper.findAll('[data-testid="connection-row"]')[0]!
    expect(firstCard.find('[data-testid="conn-card-actions"]').exists()).toBe(true)
    expect(firstCard.find('.conn-close').exists()).toBe(false)
    expect(firstCard.text()).not.toContain('TCP')
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="connection-view-mode"] [data-value="app"]')!.click()
    await flushPromises()
    const group = wrapper.get('[data-testid="connection-aggregate-row"]')
    expect(group.find('.conn-close').exists()).toBe(false)
    await group.get('[data-testid="agg-card-actions"]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[data-testid="context-menu"] [data-menu-item="agg-close"]')).not.toBeNull()
  })

  it('supports node & rule aggregation with drill-down, exclude/regex search, multi-select batch close, and wide-screen split inspector (R5)', async () => {
    const origWidth = window.innerWidth
    Object.defineProperty(window, 'innerWidth', { value: 1280, configurable: true, writable: true })
    cleanups.push(() => {
      Object.defineProperty(window, 'innerWidth', { value: origWidth, configurable: true, writable: true })
    })

    const rowsFixture: ConnectionRow[] = [
      { ...makeConn('r1', 'api.google.com', 'Chrome'), rule: 'DomainSuffix', rule_payload: 'google.com', chains: ['日本 01', '节点选择'], outbound: '日本 01', download: 5000 },
      { ...makeConn('r2', 'gstatic.com', 'Chrome'), rule: 'DomainSuffix', rule_payload: 'google.com', chains: ['日本 01', '节点选择'], outbound: '日本 01', download: 3000 },
      { ...makeConn('r3', 'local.lan', 'curl'), rule: 'Match', rule_payload: '', chains: ['DIRECT'], outbound: 'DIRECT', download: 1000 },
    ]
    const { wrapper, store } = await mountConnections(rowsFixture, false)
    const closeSpy = vi.spyOn(store, 'closeConnections').mockResolvedValue(store.snapshot.value)

    // 4-dimension aggregation: node & rule
    await openFilters(wrapper)
    const viewModes = wrapper.findAll('[data-testid="connection-view-mode"] [data-value]').map((el) => el.attributes('data-value'))
    expect(viewModes).toEqual(['details', 'app', 'domain', 'node', 'rule'])

    // Aggregate by node & drill down
    await groupBy(wrapper, 'node')
    const nodeRows = wrapper.findAll('[data-testid="connection-aggregate-row"]')
    expect(nodeRows.map((el) => el.attributes('data-aggregate-key'))).toEqual(['node:日本 01', 'node:DIRECT'])
    await nodeRows[0]!.trigger('click')
    await flushPromises()
    expect(ids(wrapper)).toEqual(['r1', 'r2'])
    expect(wrapper.find('[data-testid="conn-active-chip-node"]').exists()).toBe(true)
    await wrapper.get('[data-testid="conn-active-chip-node"]').trigger('click')
    await flushPromises()
    expect(ids(wrapper)).toHaveLength(3)

    // Aggregate by rule & drill down
    await groupBy(wrapper, 'rule')
    const ruleRows = wrapper.findAll('[data-testid="connection-aggregate-row"]')
    expect(ruleRows).toHaveLength(2)
    await ruleRows[0]!.trigger('click')
    await flushPromises()
    expect(ids(wrapper)).toEqual(['r1', 'r2'])
    expect(wrapper.find('[data-testid="conn-active-chip-rule"]').exists()).toBe(true)
    await wrapper.get('[data-testid="conn-active-chip-rule"]').trigger('click')
    await flushPromises()

    // Search: exclude (-DIRECT) and regex (/google|gstatic/) and safe invalid regex fallback
    await wrapper.get('[data-testid="connection-search"]').setValue('-DIRECT')
    await flushPromises()
    expect(ids(wrapper)).toEqual(['r1', 'r2'])

    await wrapper.get('[data-testid="connection-search"]').setValue('/api\\.google\\.com|local\\.lan/')
    await flushPromises()
    expect(ids(wrapper)).toEqual(['r1', 'r3'])

    await wrapper.get('[data-testid="connection-search"]').setValue('/google|gstatic/ -gstatic')
    await flushPromises()
    expect(ids(wrapper)).toEqual(['r1'])

    await wrapper.get('[data-testid="connection-search"]').setValue('/[unclosed/')
    await flushPromises()
    expect(ids(wrapper)).toEqual([])

    await wrapper.get('[data-testid="connection-search"]').setValue('')
    await flushPromises()

    // Multi-select batch close mode
    await pickMore(wrapper, 'toggle-conn-batch')
    expect(wrapper.find('[data-testid="conn-batch-bar"]').exists()).toBe(true)
    await wrapper.get('[data-testid="select-conn-r1"]').setValue(true)
    await wrapper.get('[data-testid="select-conn-r3"]').setValue(true)
    await flushPromises()
    expect(wrapper.get('[data-testid="conn-batch-count"]').text()).toContain('2')
    await wrapper.get('[data-testid="conn-batch-close"]').trigger('click')
    await flushPromises()
    expect(closeSpy).toHaveBeenCalledWith(['r1', 'r3'])
    await wrapper.get('[data-testid="conn-batch-done"]').trigger('click')
    await flushPromises()

    // With room for both, the details sit beside the list
    await wrapper.get('[data-connection-id="r1"]').trigger('click')
    await flushPromises()
    const splitInspector = wrapper.find('.conn-workspace [data-testid="connection-inspector"]')
    expect(splitInspector.exists()).toBe(true)
    expect(splitInspector.attributes('data-inspector-layout')).toBe('split')

    // Adaptive table emits --conn-min-w so host column never collapses when split inspector or extra cols open
    const tableStyle = wrapper.get('.conn-table table').attributes('style') ?? ''
    const minWMatch = /--conn-min-w:\s*(\d+)px/.exec(tableStyle)
    expect(minWMatch).not.toBeNull()
    // The four default columns fit beside the panel without scrolling sideways.
    expect(Number(minWMatch![1])).toBeLessThanOrEqual(1280 - 284 - 336)

    // The default window has it too
    Object.defineProperty(window, 'innerWidth', { value: 960, configurable: true, writable: true })
    window.dispatchEvent(new Event('resize'))
    await flushPromises()
    expect(wrapper.find('.conn-workspace [data-testid="connection-inspector"]').exists()).toBe(true)

    // Without it they open over the page
    Object.defineProperty(window, 'innerWidth', { value: 900, configurable: true, writable: true })
    window.dispatchEvent(new Event('resize'))
    await flushPromises()
    expect(wrapper.find('.conn-workspace [data-testid="connection-inspector"]').exists()).toBe(false)
    expect(document.body.querySelector('[data-testid="connection-inspector"]')?.getAttribute('data-inspector-layout')).toBe('drawer')
  })

  it('guards host column minimum width, sticky split inspector, stateful regex flags, and scrollable mobile view-mode segmented (R5)', async () => {
    const source = readFileSync(join(__dirname, 'ConnectionsView.vue'), 'utf8')

    // 1. Default adaptive table min-width protects host column (>= 180px) across all widths & column combos
    const defaultCols = {
      process: true,
      rule: true,
      chain: true,
      endpoints: false,
      network: false,
      download: true,
      upload: true,
      speed: true,
      time: true,
    }
    // 1280px split (~673px container): rule 150 + down 82 + up 82 + speed 92 + time 82 + action 38 + host 180 = 706 / 0.81 = 872px
    expect(computeConnTableMinWidth({ containerWidth: 673, batchMode: false, visibleCols: defaultCols })).toBeGreaterThanOrEqual(872)
    expect(computeConnTableMinWidth({ containerWidth: 673, batchMode: true, visibleCols: defaultCols })).toBeGreaterThanOrEqual(914)
    // 1100px split (~500px container, <=656 hides process & rule, chain 26%): (376 + 180) / 0.74 = 752px
    expect(computeConnTableMinWidth({ containerWidth: 500, batchMode: false, visibleCols: defaultCols })).toBeGreaterThanOrEqual(752)
    // The default columns fit the narrowest split pane without sideways scrolling.
    const leanCols = { ...defaultCols, process: false, rule: false, download: false, upload: false }
    expect(computeConnTableMinWidth({ containerWidth: 496, batchMode: false, visibleCols: leanCols })).toBeLessThanOrEqual(496)
    // The default window with the panel open: only the site and its speed are left, without sideways scrolling.
    expect(computeConnTableMinWidth({ containerWidth: 348, batchMode: false, visibleCols: leanCols })).toBeLessThanOrEqual(348)
    // 960px no split (~700px container): exceeds 700px so .table-card scrolls horizontally instead of collapsing host
    expect(computeConnTableMinWidth({ containerWidth: 700, batchMode: false, visibleCols: defaultCols })).toBeGreaterThan(700)
    // 1280px no split (~1020px) with optional endpoints + network enabled: exceeds 1020px so host keeps >= 180px
    expect(
      computeConnTableMinWidth({
        containerWidth: 1020,
        batchMode: false,
        visibleCols: { ...defaultCols, endpoints: true, network: true },
      }),
    ).toBeGreaterThan(1200)
    expect(source).toMatch(/\.conn-table\s+\.resizable-table:not\(\.custom-cols\)\s*\{[^}]*min-width:\s*max\(100%,\s*var\(--conn-min-w,\s*100%\)\)/)

    // 2. The panel is laid over a column of its own and never taller than it, so its buttons stay in view
    const slot = /\.conn-detail-slot > :deep\(\.detail-panel\) \{([^}]*)\}/.exec(source)?.[1] ?? ''
    expect(slot).toContain('position: absolute')
    expect(slot).toContain('max-height: 100%')

    // 3. Regex clauses with stateful /g or /y flags match every row consistently without lastIndex drift
    const globalClauses = parseConnectionQuery('/google/g')
    const stickyClauses = parseConnectionQuery('/google/y')
    expect(globalClauses[0]?.regex?.global).toBe(false)
    expect(stickyClauses[0]?.regex?.sticky).toBe(false)
    for (let i = 0; i < 6; i++) {
      expect(matchesConnectionQuery(`api-${i}.google.com`, globalClauses)).toBe(true)
      expect(matchesConnectionQuery(`edge-${i}.google.com`, stickyClauses)).toBe(true)
    }

    // 4. Mobile filter modal view-mode segmented enables scrollable for 5-item narrow screens
    const { wrapper } = await mountConnections(traffic(), true)
    await wrapper.get('[data-testid="toggle-conn-filters"]').trigger('click')
    await flushPromises()
    const mobileViewMode = document.body.querySelector('[data-testid="connection-view-mode"]')
    expect(mobileViewMode).not.toBeNull()
    expect(mobileViewMode!.classList.contains('scrollable')).toBe(true)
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

describe('VisualRulesModal R4 extensions (no-resolve, 6 new types, position & validation)', () => {
  it('supports RULE-SET no-resolve, validates new rule types inline, and persists before_match position', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()
    const saveSpy = vi.spyOn(store, 'saveVisualRules')

    const wrapper = mount(VisualRulesModal, {
      attachTo: document.body,
      props: { open: true, profileId: 'p1', compact: false },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    document.querySelector<HTMLButtonElement>('[data-testid="visual-rules-add-toggle"]')!.click()
    await flushPromises()

    // Select RULE-SET -> expand advanced options -> no-resolve toggle is available
    const typeTrigger = document.querySelector<HTMLButtonElement>('[data-testid="visual-rule-type"]')!
    typeTrigger.click()
    await flushPromises()
    const pickOption = async (type: string) => {
      const opt = document.querySelector<HTMLElement>(`[role="option"][data-option-value="${type}"]`)
      if (!opt) throw new Error(`missing option ${type}`)
      opt.click()
      await flushPromises()
    }
    await pickOption('RULE-SET')
    document.querySelector<HTMLButtonElement>('[data-testid="visual-rule-advanced-toggle"]')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="visual-rule-no-resolve"]')).not.toBeNull()

    // Switch to DOMAIN-REGEX and test invalid regex rejection
    document.querySelector<HTMLButtonElement>('[data-testid="visual-rule-type"]')!.click()
    await flushPromises()
    await pickOption('DOMAIN-REGEX')
    const valInput = document.querySelector<HTMLInputElement>('[data-testid="visual-rule-value"]')!
    valInput.value = '[unclosed'
    valInput.dispatchEvent(new Event('input', { bubbles: true }))
    document.querySelector<HTMLButtonElement>('[data-testid="visual-rule-add"]')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="visual-rule-error"]')?.textContent).toContain('无效的正则表达式')

    // Valid DOMAIN-REGEX + before_match position
    valInput.value = '^api\\.example\\.com$'
    valInput.dispatchEvent(new Event('input', { bubbles: true }))
    document.querySelector<HTMLButtonElement>('[data-testid="visual-rule-position"] [data-value="before_match"]')!.click()
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-testid="visual-rule-add"]')!.click()
    await flushPromises()

    expect(document.querySelector('[data-testid="visual-rule-position-tag"]')).not.toBeNull()
    document.querySelector<HTMLButtonElement>('[data-testid="visual-rules-save"]')!.click()
    await flushPromises()
    expect(saveSpy).toHaveBeenCalledWith(
      expect.arrayContaining([
        expect.objectContaining({
          rule_type: 'DOMAIN-REGEX',
          value: '^api\\.example\\.com$',
          position: 'before_match',
        }),
      ]),
    )
  })
})

describe('OverrideLibraryModal full pipeline preview (R4)', () => {
  it('renders stage-by-stage diff preview, truncation notice, and stage errors', async () => {
    const backend = createDemoBackend()
    const store = createStore(backend)
    await store.start()

    const mockPreview: FullOverridePreview = {
      profile_id: 'p1',
      profile_name: '星河云',
      stages: [
        {
          stage: 'raw',
          label: '原始订阅',
          steps: [],
          counts: { proxies: 10, proxy_groups: 3, rules: 50, lines: 25000 },
          changed_keys: [],
          added_lines: 0,
          removed_lines: 0,
          yaml_preview: 'mixed-port: 7890\nrules:\n  - MATCH,DIRECT\n',
          truncated: true,
          total_lines: 25000,
          error: null,
        },
        {
          stage: 'visual_rules',
          label: '可视化分流规则',
          steps: [
            {
              source_id: 'vr',
              name: '可视化分流规则',
              kind: 'visual_rules',
              logs: ['injected 1 rule'],
              error: null,
              skipped_reason: null,
            },
          ],
          counts: { proxies: 10, proxy_groups: 3, rules: 51, lines: 25001 },
          changed_keys: ['rules'],
          added_lines: 1,
          removed_lines: 0,
          yaml_preview: 'mixed-port: 7890\nrules:\n  - DOMAIN-SUFFIX,openai.com,DIRECT\n  - MATCH,DIRECT\n',
          truncated: true,
          total_lines: 25001,
          error: null,
        },
      ],
      final_yaml: 'mixed-port: 7890\nrules:\n  - DOMAIN-SUFFIX,openai.com,DIRECT\n  - MATCH,DIRECT\n',
      final_truncated: true,
      final_total_lines: 25001,
      logs: ['injected 1 rule'],
      visual_rule_warnings: [],
      error_stage: null,
      error: null,
    }
    vi.spyOn(backend, 'previewFullOverridePipeline').mockResolvedValue(mockPreview)

    const wrapper = mount(OverrideLibraryModal, {
      attachTo: document.body,
      props: { open: true, profileId: 'p1', compact: false },
      global: { provide: { [STORE]: store } },
    })
    cleanups.push(() => {
      wrapper.unmount()
      store.stop()
    })
    await flushPromises()

    document.querySelector<HTMLButtonElement>('[data-testid="open-full-pipeline-preview"]')!.click()
    await vi.waitFor(() => {
      expect(document.querySelector('[data-testid="full-pipeline-preview-panel"]')).not.toBeNull()
    })

    expect(document.querySelector('[data-testid="full-pipeline-truncated"]')?.textContent).toContain('25001')
    expect(document.querySelector('[data-testid="full-pipeline-diff"]')?.textContent).toContain('openai.com')
    expect(document.querySelector('[data-testid="full-pipeline-steps"]')?.textContent).toContain('injected 1 rule')

    // Switch stage to raw
    document.querySelector<HTMLButtonElement>('[data-testid="pipeline-stage-raw"]')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="full-pipeline-truncated"]')?.textContent).toContain('25000')
  })
})

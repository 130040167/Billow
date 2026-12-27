import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { flushPromises, mount } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createDemoBackend } from '../lib/demo'
import { createStore, STORE } from '../lib/store'
import { DENSITY_ROWS } from '../lib/ui/density'
import type { ConnectionRow, FullOverridePreview } from '../lib/types'
import OverrideLibraryModal from '../components/OverrideLibraryModal.vue'
import VisualRulesModal from '../components/VisualRulesModal.vue'
import ConnectionsView, { computeConnTableMinWidth, matchesConnectionQuery, parseConnectionQuery } from './ConnectionsView.vue'
import RulesView from './RulesView.vue'

const cleanups: (() => void)[] = []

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

  it('keeps the stacked dual speed within the tightest row, at the low-DPI minimum size', () => {
    const speed = readFileSync(join(__dirname, '../components/ConnectionSpeed.vue'), 'utf8')
    const dual = /\.conn-speed-dual \{([^}]*)\}/.exec(speed)?.[1] ?? ''
    expect(dual).toContain('font-size: max(var(--font-min), 11px)')
    const lineHeight = Number(/line-height: ([\d.]+);/.exec(dual)?.[1])
    expect(12 * lineHeight * 2).toBeLessThan(DENSITY_ROWS.compact.connection - 8)
  })

  it('pins aggregate cards to the virtual AGG_CARD_ROW height', () => {
    const aggPitch = Number(/const AGG_CARD_ROW = (\d+)/.exec(source)?.[1])
    expect(aggPitch).toBe(84)
    const card = /\.conn-list \.conn\.conn-agg-card \{([^}]*)\}/.exec(source)?.[1] ?? ''
    expect(card).toContain(`height: ${aggPitch}px`)
    expect(card).toContain(`min-height: ${aggPitch}px`)
    expect(card).toContain('overflow: hidden')
  })
})

describe('tool view virtualization pitch & layout alignment', () => {
  const toolsCss = readFileSync(join(__dirname, '../styles/views/tools.css'), 'utf8')
  const rulesSource = readFileSync(join(__dirname, 'RulesView.vue'), 'utf8')
  const appsSource = readFileSync(join(__dirname, 'AppsView.vue'), 'utf8')
  const resourcesSource = readFileSync(join(__dirname, 'ResourcesView.vue'), 'utf8')
  const overrideSource = readFileSync(join(__dirname, '../components/OverrideLibraryModal.vue'), 'utf8')

  it('aligns RulesView desktop ROW_HEIGHT (density) and AppsView APP_ROW (72px) with tools.css', () => {
    expect(rulesSource).toContain('const ROW_HEIGHT = computed(() => (props.compact ? 76 : densityRows.value.rule))')
    expect(toolsCss).toMatch(/\.compact \.rule-row\s*\{[^}]*min-height:\s*76px;/)
    expect(toolsCss).toMatch(/\.rule-row\s*\{[^}]*height:\s*var\(--rule-row-h\);/)
    expect(appsSource).toMatch(/const APP_ROW = 72\b/)
    expect(toolsCss).toMatch(/\.app-row\s*\{[^}]*height:\s*72px;/)
  })

  it('removes the artificial 52vh nested scroll box from ResourcesView & tools.css and unifies .diff-line grid layout', () => {
    expect(toolsCss).not.toContain('52vh')
    expect(resourcesSource).not.toContain('52vh')
    expect(overrideSource).toMatch(/\.diff-line\s*\{[^}]*display:\s*grid;[^}]*grid-template-columns:\s*18px minmax\(0, 1fr\);/)
  })
})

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
    start: new Date(Date.now() - 10_000).toISOString(),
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
    await wrapper.get('[data-testid="connection-view-mode"] [data-value="app"]').trigger('click')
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

  it('opens the whole two-hop path with the keyboard without opening the connection', async () => {
    const { wrapper } = await mountRows([makeConn('a', 'example.com')])
    const chain = wrapper.get('[data-testid="chain-path"]')
    expect(chain.attributes('aria-label')).toBe('节点选择 → 香港 01')
    expect(chain.find('.chain-count').exists()).toBe(false)
    await chain.trigger('keydown', { key: 'Enter' })
    expect(chain.attributes('aria-expanded')).toBe('true')
    expect(document.querySelector('[data-testid="chain-detail"]')?.textContent).toContain('节点选择')
    await chain.trigger('keydown', { key: ' ' })
    expect(chain.attributes('aria-expanded')).toBe('false')
    expect(document.querySelector('[data-testid="connection-inspector"]')).toBeNull()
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
      { ...makeConn('c2', 'cdn.example.net', 'Chrome'), start: new Date(Date.now() - 9_999).toISOString() },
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
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="quick-rule-reject"]')!.click()
    await vi.waitFor(() => {
      expect(store.visualRules.value.rules.some((r) => r.value === 'openai.com' && r.policy === 'REJECT')).toBe(true)
    })

    // Duplicate rule shows clear feedback without creating a duplicate entry
    const countAfterFirst = store.visualRules.value.rules.length
    await wrapper.get('[data-connection-id="c1"]').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="quick-rule-reject"]')!.click()
    await flushPromises()
    expect(store.visualRules.value.rules.length).toBe(countAfterFirst)
    expect(store.toasts.value.some((t) => t.text.includes('规则已存在，未重复添加'))).toBe(true)

    // Desktop row right-click -> quick-add via proxy group opens picker when multiple groups exist
    await wrapper.get('[data-connection-id="c2"]').trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="quick-rule-proxy"]')!.click()
    await flushPromises()
    expect(document.querySelector('[data-testid="quick-rule-group-modal"]')).not.toBeNull()
    document.querySelector<HTMLButtonElement>('[data-testid="quick-rule-pick-流媒体"]')!.click()
    await vi.waitFor(() => {
      expect(store.visualRules.value.rules.some((r) => r.value === 'example.net' && r.policy === '流媒体')).toBe(true)
    })

    // Switch to 按应用 aggregate view and quick-add PROCESS-NAME DIRECT via context menu
    await wrapper.get('[data-testid="connection-view-mode"] [data-value="app"]').trigger('click')
    await flushPromises()
    await wrapper.findAll('[data-testid="connection-aggregate-row"]')[0]!.trigger('contextmenu')
    await flushPromises()
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="quick-rule-direct"]')!.click()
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
    document.querySelector<HTMLElement>('[data-testid="context-menu"] [data-menu-item="quick-rule-reject"]')!.click()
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

  it('shows download and upload columns by default, supports header sorting and column visibility persistence (R5)', async () => {
    const { wrapper } = await mountConnections(traffic())
    expect(wrapper.findAll('.conn-table th').map((th) => th.text()).filter(Boolean)).toEqual([
      '主机',
      '进程',
      '规则',
      '代理链',
      '下载',
      '上传',
      '速度',
      '时长',
    ])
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
    await wrapper.get('[data-testid="conn-columns-toggle"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-testid="conn-columns-popover"]').exists()).toBe(true)
    await wrapper.get('[data-testid="conn-col-toggle-upload"]').setValue(false)
    await wrapper.get('[data-testid="conn-col-toggle-endpoints"]').setValue(true)
    await flushPromises()
    const headersAfter = wrapper.findAll('.conn-table th').map((th) => th.text()).filter(Boolean)
    expect(headersAfter).not.toContain('上传')
    expect(headersAfter).toContain('源/目标 IP')
    expect(JSON.parse(localStorage.getItem('billow:conn-visible-cols') || '{}')).toMatchObject({
      upload: false,
      endpoints: true,
    })

    // Reset visible columns restores defaults
    await wrapper.get('[data-testid="conn-cols-reset-visible"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('.conn-table th').map((th) => th.text()).filter(Boolean)).toContain('上传')

    await wrapper.get('[data-connection-id="c"]').trigger('click')
    await flushPromises()
    const stats = document.querySelector('[data-testid="detail-stats"]')!.textContent
    expect(stats).toContain('下载')
    expect(stats).toContain('上传')

    await wrapper.get('[data-testid="connection-view-mode"] [data-value="app"]').trigger('click')
    expect(wrapper.find('[data-testid="agg-sort-download"]').exists()).toBe(true)
    expect(wrapper.find('[data-testid="agg-sort-upload"]').exists()).toBe(true)
    await wrapper.get('[data-testid="page-toolbar-more"]').trigger('click')
    expect(wrapper.find('[data-testid="connection-sort-menu"]').exists()).toBe(false)
  })

  it.each([['desktop', false], ['phone', true]])('combines state and outbound in one group on %s', async (_label, compact) => {
    const { wrapper, store } = await mountConnections(traffic().slice(0, 1), compact)
    store.closedConnections.value = traffic().map((row) => ({ ...row, id: `old-${row.id}`, closed_at_ms: Date.now() }))
    await flushPromises()
    const group = wrapper.get('[data-testid="connection-scope"]')
    expect(group.attributes('role')).toBe('group')
    expect(ids(wrapper)).toEqual(['a'])
    await group.get('[data-value="closed"]').trigger('click')
    expect(ids(wrapper)).toHaveLength(3)
    for (const [route, id] of [['reject', 'old-c'], ['direct', 'old-b'], ['proxy', 'old-a']]) {
      await group.get(`[data-value="${route}"]`).trigger('click')
      expect(ids(wrapper), route).toEqual([id])
    }
    await group.get('[data-value="active"]').trigger('click')
    expect(ids(wrapper)).toEqual(['a'])
  })

  it('keeps the outbound filter in force and uncounted labels in the phone scope row while the state changes', async () => {
    const { wrapper, store } = await mountConnections(traffic(), true)
    store.closedConnections.value = traffic().map((row) => ({ ...row, id: `old-${row.id}`, closed_at_ms: Date.now() }))
    await flushPromises()
    const scope = wrapper.get('[data-testid="connection-scope"]')
    // Counts live in the summary line, so all six choices fit one 390px row.
    expect(scope.text()).not.toMatch(/\d/)
    await scope.get('[data-value="reject"]').trigger('click')
    for (const [state, id] of [['closed', 'old-c'], ['active', 'c']]) {
      await scope.get(`[data-value="${state}"]`).trigger('click')
      expect(scope.get('[data-testid="connection-route-filter"] .segment.active').attributes('data-value')).toBe('reject')
      expect(ids(wrapper)).toEqual([id])
    }
    const css = readFileSync(`${process.cwd()}/src/styles/views/tools.css`, 'utf8')
    expect(css).toMatch(/\.compact \.conn-toolbar \.conn-scope\s*\{[^}]*flex:\s*1 1 100%/)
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

  it('displays session summary directly above the table, splits mobile scope into 2 rows, and streamlines mobile card top actions (R5)', async () => {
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

    const summary = wrapper.get('[data-testid="conn-session-summary"]')
    expect(summary.text()).toContain('3 活跃')
    expect(wrapper.get('[data-testid="conn-session-speed"]').text()).toMatch(/↓.*↑/)
    expect(wrapper.get('[data-testid="conn-session-totals"]').text()).toContain('累计')

    // Mobile scope stacks Active/Closed and Route filter cleanly without .conn-scope-sep squeeze
    const scope = wrapper.get('[data-testid="connection-scope"]')
    expect(scope.classes()).toContain('is-compact-scope')
    expect(scope.find('.conn-scope-sep').exists()).toBe(false)

    // Mobile card keeps only a single action menu trigger in top-right (no competing close button)
    const firstCard = wrapper.findAll('[data-testid="connection-row"]')[0]!
    expect(firstCard.find('[data-testid="conn-card-actions"]').exists()).toBe(true)
    expect(firstCard.find('.conn-close').exists()).toBe(false)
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
    const viewModes = wrapper.findAll('[data-testid="connection-view-mode"] [role="radio"]').map((el) => el.attributes('data-value'))
    expect(viewModes).toEqual(['details', 'app', 'domain', 'node', 'rule'])

    // Aggregate by node & drill down
    await wrapper.get('[data-testid="connection-view-mode"] [data-value="node"]').trigger('click')
    await flushPromises()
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
    await wrapper.get('[data-testid="connection-view-mode"] [data-value="rule"]').trigger('click')
    await flushPromises()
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
    await wrapper.get('[data-testid="toggle-conn-batch"]').trigger('click')
    await flushPromises()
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

    // Wide screen (>= 1100px) renders true inline split-pane inspector inside .conn-workspace
    await wrapper.get('[data-connection-id="r1"]').trigger('click')
    await flushPromises()
    const splitInspector = wrapper.find('.conn-workspace [data-testid="connection-inspector"]')
    expect(splitInspector.exists()).toBe(true)
    expect(splitInspector.attributes('data-inspector-layout')).toBe('split')

    // Adaptive table emits --conn-min-w so host column never collapses when split inspector or extra cols open
    const tableStyle = wrapper.get('.conn-table table').attributes('style') ?? ''
    const minWMatch = /--conn-min-w:\s*(\d+)px/.exec(tableStyle)
    expect(minWMatch).not.toBeNull()
    expect(Number(minWMatch![1])).toBeGreaterThanOrEqual(870)

    // Narrow desktop (< 1100px) falls back to overlay drawer
    Object.defineProperty(window, 'innerWidth', { value: 960, configurable: true, writable: true })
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

    // 2. Wide-screen split inspector stays visible via position: sticky (no overflow: hidden ancestor clipping)
    const splitWorkspaceRule = /\.conn-workspace\.is-split\s*\{([^}]*)\}/.exec(source)?.[1] ?? ''
    expect(splitWorkspaceRule).not.toContain('overflow: hidden')
    const splitInspectorRule = /\.conn-workspace\.is-split\s+\.conn-inspector-split\s*\{([^}]*)\}/.exec(source)?.[1] ?? ''
    expect(splitInspectorRule).toContain('position: sticky')
    expect(splitInspectorRule).toContain('align-self: flex-start')
    expect(splitInspectorRule).toContain('max-height: calc(100dvh - 120px)')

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
